use async_graphql::{Context, ErrorExtensions, Object, Result};
use std::sync::Arc;

use super::access::{self, AccessChange, AccessRole, GrantedAccess};
use super::broadcast::TransactionBroadcast;
use super::inputs;
use super::query::transaction_to_graphql;
use super::scalars::{DateScalar, TransactionIdentifier};
use super::types::{AppendedTransaction, MetadataEntryInput};
use super::{selection_weight, GossipSender, SharedLedger, HEAVY_RESOLVER_COMPLEXITY};
use crate::account_metadata::Clearing;
use crate::ledger_commit::{
    acquire_write_permit, commit_pending, prepare_or_recover, refuse_if_local_write_cannot_fit,
    LocalWrite,
};

use ledger::model::{Amount, CostSpecification, Flag, Metadata, PriceSpecification};
use ledger::service::{Entered, EntryMetadata, PostingInput, ServiceError, TransactionInput};
use security::signing::{SignableMessage, SignatureProvider};

/// GraphQL mutation root.
///
/// Every mutation runs the same T44 sequence: take the single-writer permit,
/// take the ledger write lock, mutate memory and *prepare* the durable write,
/// drop the lock, run the write + fsync on a blocking thread, then fold the
/// result back in. The lock is therefore held for in-memory work only, and a
/// slow disk delays the next writer rather than every GraphQL reader. See
/// [`crate::ledger_commit`].
pub struct MutationRoot;

#[Object]
impl MutationRoot {
    /// Append a balanced journal entry (FR-1, enforces I1–I3).
    ///
    /// Appends are idempotent by economic content (FR-1 AC4), so a body the
    /// ledger already holds records nothing new. Check `alreadyExisted` on the
    /// payload to tell that case apart from a fresh insert (M-10). The content
    /// of an entry changed since is refused, not `alreadyExisted`: it isn't in
    /// the books (014; `NOT_CURRENT`, or `ENTRY_DELETED`).
    // Each mutation costs a durable write and an fsync, so alias batching must
    // be budget-limited like the heavy read resolvers (M-1/M-03). T44 made that
    // write O(directive) on a large ledger rather than a whole-file rewrite, but
    // the fsync — which is what the budget is really about — is unchanged.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn append_transaction(
        &self,
        context: &Context<'_>,
        input: inputs::TransactionInput,
    ) -> Result<AppendedTransaction> {
        let ledger = context.data::<SharedLedger>().map_err(|_| {
            async_graphql::Error::new("Ledger service not initialized")
                .extend_with(|_, extension| extension.set("code", "INTERNAL"))
        })?;

        let (domain_input, own) = entry_from(input)?;
        append_transaction_input(context, ledger, domain_input, own, Some(now_in_utc())).await
    }

    /// Change an entry (014). `txid` is its current version and `input` the
    /// whole entry as it should be, not a patch. Nothing in the `.bean` is
    /// changed: the old version is reversed, on its date, and the corrected
    /// entry added. Kept without being sent: the keys that aren't `ui-`, a
    /// line's too where its account and amount stay, and the cost date and
    /// total price of a line sent back as the API showed it.
    ///
    /// Answers the corrected entry, with its new txid. `alreadyExisted: true`
    /// means nothing was written: the edit changes nothing, or it was made
    /// already (a retry).
    ///
    /// Refused as `appendTransaction` is, and with `NO_SUCH_TRANSACTION`;
    /// `NOT_CURRENT`, the entry was changed since, with `currentTxid` beside
    /// the code (null: deleted); `NOT_EDITABLE`, a reversal;
    /// `BANK_LINE_CHANGED`, an entry from the bank feed whose date, `plaid-`
    /// link or bank line (its first, `bankLine`) is changed, or a `plaid-`
    /// link put on another entry;
    /// `BREAKS_BALANCE_ASSERTION`, a `balance` that is right now would not be,
    /// with `assertionAccount` and `assertionDate` beside the code;
    /// `TOTAL_PRICE`, a total price (`@@`, `totalPrice`) not sent back as it
    /// was. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn edit_transaction(
        &self,
        context: &Context<'_>,
        #[graphql(name = "txid")] transaction_identifier: TransactionIdentifier,
        input: inputs::TransactionInput,
    ) -> Result<AppendedTransaction> {
        super::corrections::edit_transaction(context, transaction_identifier, input).await
    }

    /// Delete entries (014), at most 100, each deleted or refused on its own,
    /// in the order given. Nothing in the `.bean` is removed: each entry is
    /// reversed, on its date. Refused with `NO_SUCH_TRANSACTION`,
    /// `NOT_CURRENT`, `NOT_EDITABLE` or `BREAKS_BALANCE_ASSERTION`, as
    /// `editTransaction`, and an entry from the bank feed with
    /// `BANK_NOT_CONNECTED`. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn delete_transactions(
        &self,
        context: &Context<'_>,
        items: Vec<super::corrections::DeleteInput>,
    ) -> Result<Vec<super::corrections::TransactionDeletion>> {
        super::corrections::delete_transactions(context, items).await
    }

    /// Void entries (016), at most 100, each voided or refused on its own, in
    /// the order given. `txids` are current versions. A voided entry stays in
    /// the books on its date, with its payee, narration, tags, links and keys,
    /// every line at zero with no cost or price: `voided` says so, no balance
    /// or report counts it, and its history says `VOIDED`. In the `.bean` it
    /// is an edit: the old version reversed, and the one at zero added.
    /// `restoreTransactions` brings its amounts back. Refused with
    /// `NO_SUCH_TRANSACTION`, `NOT_CURRENT` (`currentTxid` beside it),
    /// `VOIDED` (it is voided already), `NOT_VOIDABLE` (an entry from the bank
    /// feed: delete it), `NOT_EDITABLE`, `BREAKS_BALANCE_ASSERTION`, or what
    /// entering it now would be refused with (`ACCOUNT_CLOSED`, …). Sent
    /// again with the version it voided, it writes nothing (`alreadyExisted`).
    /// `editTransaction` refuses a voided entry (`VOIDED`). A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn void_transactions(
        &self,
        context: &Context<'_>,
        #[graphql(name = "txids")] transaction_identifiers: Vec<TransactionIdentifier>,
    ) -> Result<Vec<super::corrections::TransactionChangeResult>> {
        super::corrections::void_transactions(context, transaction_identifiers).await
    }

    /// Bring back deleted or voided entries (016), at most 100, each restored
    /// or refused on its own, in the order given.
    /// A deleted entry is named by the txid of any of its versions, and comes
    /// back as it was when it was deleted (voided, if it was). A voided entry
    /// in the books is named by its current version (`NOT_CURRENT` otherwise,
    /// with `currentTxid`), and comes back as it was before the void, costs
    /// and prices too. Either is the same entry (`entryId`) in a
    /// new version, and its history says `RESTORED`. One from the bank feed
    /// leaves the bank inbox again.
    /// A retry writes nothing (`alreadyExisted`) when it names the version the
    /// restore was made from, the one `deletedEntries` gives or the voided
    /// one, while that restore is the entry's last change. With any other
    /// version's txid it is `NOT_RESTORABLE`, or `NOT_CURRENT` while the entry
    /// is voided: nothing is written either way.
    /// Refused with `NO_SUCH_TRANSACTION`, `NOT_RESTORABLE` (it is in the
    /// books and not voided; `currentTxid` says as which version),
    /// `BREAKS_BALANCE_ASSERTION`, or what entering it now would be refused
    /// with (`ACCOUNT_CLOSED`, …). A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn restore_transactions(
        &self,
        context: &Context<'_>,
        #[graphql(name = "txids")] transaction_identifiers: Vec<TransactionIdentifier>,
    ) -> Result<Vec<super::corrections::TransactionChangeResult>> {
        super::corrections::restore_transactions(context, transaction_identifiers).await
    }

    /// Make several changes to entries as one batch, all or none (016 unit
    /// 3): at most 100 edits, voids, deletes, restores and new entries (`add`,
    /// 017), each as its own call would make it, an entry named once. A new
    /// entry the books already have is passed over. An undo deletes the
    /// entries the batch entered. Every record written says
    /// which batch it is of (`TransactionBatch.id`, `EntryChange.batchId`).
    /// If any change would be refused, nothing is written, and `refused` lists
    /// every one with its place and what its own call would say. The balance
    /// assertions are checked on what the changes come to together, so
    /// moving an amount from one entry to another passes; one they break
    /// together is refused with no place, once no single change is refused.
    /// A change that changes nothing, or was made already, is passed over: it
    /// is not refused, and not among the batch's changes; so is a delete of an
    /// entry deleted already as the version sent, which on its own answers
    /// `NOT_CURRENT`. With every change passed over, `batch` is null and
    /// `refused` empty; if one batch made them before, and they are all it
    /// made, it is answered again (`alreadyExisted`). On other servers the batch's records arrive
    /// one by one. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn change_transactions(
        &self,
        context: &Context<'_>,
        changes: Vec<super::batches::TransactionChange>,
    ) -> Result<super::batches::BatchOutcome> {
        super::batches::change_transactions(context, changes).await
    }

    /// Undo a batch (016 unit 4): each entry it changed that is still as the
    /// batch left it goes back to what it was before. An edit is undone by an
    /// edit back, a void and a delete by a restore, a restore of a deleted
    /// entry by a delete that says what the delete before it said
    /// (`excludeFromInbox`), a restore of a voided entry by its void. The
    /// undo is a batch itself (`batch`, with `undoes`), so it can be undone:
    /// the first batch's changes are then made again. An entry changed since
    /// the batch is left as it is, and listed in `refused` (`NOT_CURRENT`,
    /// with `txid` the entry's id and `currentTxid` its version now; `place`
    /// is always null). What is left to undo is made all or none: if a change
    /// of it is refused (`BREAKS_BALANCE_ASSERTION`, `ACCOUNT_CLOSED`,
    /// `BANK_NOT_CONNECTED`, …), nothing is undone, and `batch` is null. With
    /// nothing left to undo, the undo made before is answered again
    /// (`alreadyExisted`), or `batch` is null if there was none, or if it was
    /// undone in its turn: the batch's changes are then in force as that
    /// last batch made them, and it is the one to undo. At any
    /// time: a batch never grows too old to undo. `NO_SUCH_BATCH`: no record
    /// held says it is of that batch. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn undo_batch(
        &self,
        context: &Context<'_>,
        #[graphql(name = "batchId")] batch_identifier: String,
    ) -> Result<super::batches::BatchOutcome> {
        super::batches::undo_batch(context, batch_identifier).await
    }

    /// Begin an import (017 unit 2): a file whose transactions are to be
    /// looked at before they reach the books. `source` says what kind of file:
    /// `bean`, a Beancount file, which the node reads; or
    /// `quickbooks-journal` or `quickbooks-transactions`, a QuickBooks
    /// Online export the app has read, sent as entries (017 unit 3). The
    /// answer is the import's id, for `addToImport` and `finishImport`. An
    /// import begun and
    /// not finished is dropped after a day, or at once with `discardImport`;
    /// at most 10 are being sent at a time. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn begin_import(
        &self,
        context: &Context<'_>,
        name: String,
        source: String,
    ) -> Result<String> {
        super::imports::begin_import(context, name, source).await
    }

    /// Send a part of an import (017 units 2 and 3). A `bean` import's part
    /// is `text`: the parts are joined in the order of their numbers,
    /// exactly as sent, so a cut may fall anywhere, in the middle of a line
    /// too. A part of an import the app read (`quickbooks-journal`,
    /// `quickbooks-transactions`) is `entries`, each as `appendTransaction`
    /// takes one, at most 5,000: they follow one another in the order of
    /// the parts' numbers. An entry a client may not send, or with a name
    /// that is no account or currency, refuses the whole part
    /// (`INVALID_INPUT`, or `INVALID_FLAG`, with the entry's `place` in the
    /// part beside the code), as does the wrong kind of part for the
    /// import. A part sent
    /// again under its number replaces the one before, so a retry is safe.
    /// At most 1,000 parts and 32 MiB in all; a request is at most 2 MiB.
    /// `NO_SUCH_IMPORT`: never begun, finished already, or dropped. A write
    /// key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn add_to_import(
        &self,
        context: &Context<'_>,
        #[graphql(name = "id")] identifier: String,
        part: i32,
        text: Option<String>,
        entries: Option<Vec<inputs::TransactionInput>>,
    ) -> Result<bool> {
        super::imports::add_to_import(context, &identifier, part, text, entries).await
    }

    /// Read an import's file and stage it (017 unit 2): nothing is written to
    /// the books. Its transactions and the accounts it opens are taken; its
    /// balance assertions, prices, notes, closes and options are left out,
    /// and counted (`leftOut`). Every entry is judged as `appendTransaction`
    /// would judge it, with the file's own accounts open; with any refusal
    /// nothing is staged, the import is dropped, and `refused` lists the
    /// first 100, an entry's or a line's with its line in the whole file;
    /// `notOpen` then lists every account an entry is on before it is open.
    /// A bank's link (`plaid-…`, `bankfile-…`) is left off an entry, and
    /// counted in `leftOut` as `bank-link`. A node's own file, which has
    /// corrections'
    /// records, is refused: send the clean download. An entry the books
    /// already have is staged as skipped. At most 50,000 entries, and 50
    /// imports in the list. The same import finished again, or the same
    /// file while its import still has entries waiting, answers that import
    /// (`alreadyExisted`). A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn finish_import(
        &self,
        context: &Context<'_>,
        #[graphql(name = "id")] identifier: String,
    ) -> Result<super::imports::ImportOutcome> {
        super::imports::finish_import(context, &identifier).await
    }

    /// Write an import's waiting entries to the books as one batch, all or
    /// none (017 unit 2): those at `entries`, their places in the import, at
    /// most 2,000; or with none given, the first 2,000 still waiting, by date
    /// and then by place, so the same call again takes the next. The accounts
    /// the file opens that the books lack are opened in the same commit. The
    /// entries are entered by who approves, as `changeTransactions`' `add`
    /// enters them: one the books have by now is skipped. A refusal stops the
    /// whole approval: an entry's with its place in the import, and what
    /// they come to together (`BREAKS_BALANCE_ASSERTION`) with none. The
    /// batch (`batchId`, listed by `transactionBatch`) is undone with
    /// `undoBatch`, which deletes its entries; they then wait again. A write
    /// key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn approve_import(
        &self,
        context: &Context<'_>,
        #[graphql(name = "id")] identifier: String,
        entries: Option<Vec<i32>>,
    ) -> Result<super::imports::ImportApproval> {
        super::imports::approve_import(context, &identifier, entries).await
    }

    /// Drop an import from the review list, or with `entries` those of its
    /// waiting entries (017 unit 2). Nothing is written to the books, and
    /// what was approved stays in them. With no `entries`, an import still
    /// being sent is dropped too. The answer is the import as it is then;
    /// null when the whole import was dropped. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn discard_import(
        &self,
        context: &Context<'_>,
        #[graphql(name = "id")] identifier: String,
        entries: Option<Vec<i32>>,
    ) -> Result<Option<super::imports::StagedImport>> {
        super::imports::discard_import(context, &identifier, entries).await
    }

    /// Open many accounts in one call, all or none (011 unit 27): a chart of
    /// accounts brought from another system. At most 500, each as
    /// `openAccount` takes one, with entries of its own (its opening balance)
    /// written only if this call opens it: at most 500 entries in all. Every
    /// account and entry is checked first, the entries against the books as
    /// they would be with every account of the call open; with any refusal
    /// nothing is written, and `refused` lists each with its account's place,
    /// and the entry's place among that account's. An account the books have
    /// already, open or closed, is skipped with its entries (`skipped`), so
    /// the same call again writes nothing. A name twice in the call is
    /// refused. What doesn't fit in the ledger is refused with no place. An
    /// account can't be un-opened: its name stays taken. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn open_accounts(
        &self,
        context: &Context<'_>,
        accounts: Vec<super::chart::AccountToOpen>,
    ) -> Result<super::chart::AccountsOpened> {
        super::chart::open_accounts(context, accounts).await
    }

    /// Open an account (FR-3 AC1), with its first metadata (011 unit 3):
    /// `ui-` keys of Beancount's key form and at most 100 characters, each
    /// once, a value of at most 1,000 characters with no control character
    /// and not empty. Refused with `INVALID_INPUT` otherwise.
    // Each mutation costs a durable write and an fsync, so alias batching must
    // be budget-limited like the heavy read resolvers (M-1/M-03). T44 made that
    // write O(directive) on a large ledger rather than a whole-file rewrite, but
    // the fsync — which is what the budget is really about — is unchanged.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn open_account(
        &self,
        context: &Context<'_>,
        name: String,
        date: DateScalar,
        currencies: Option<Vec<String>>,
        metadata: Option<Vec<MetadataEntryInput>>,
    ) -> Result<bool> {
        let metadata = super::account::requested(metadata.unwrap_or_default(), Clearing::Refused)?;
        let ledger = context.data::<SharedLedger>().map_err(|_| {
            async_graphql::Error::new("Ledger service not initialized")
                .extend_with(|_, extension| extension.set("code", "INTERNAL"))
        })?;

        let permit = acquire_write_permit(ledger).await;
        let mut service = ledger.write().await;
        let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();
        let entered_by = entered_by(context);
        // 023: when, so a change after the books were closed can be told.
        let entered_at = now_in_utc();
        let currencies = currencies.unwrap_or_default();
        // T77 / L-71: see `append_transaction`.
        if let Err(error) = refuse_if_local_write_cannot_fit(
            &service,
            LocalWrite::Open {
                account: &name,
                date: date.0,
                currencies: &currencies,
                metadata: &metadata,
                entered_at: Some(&entered_at),
            },
            entered_by.as_deref(),
            signer.as_deref(),
        ) {
            drop(service);
            drop(permit);
            return Err(service_error_to_graphql(error));
        }
        let directive_identifier = service
            .open_account_staged_by(
                name,
                date.0,
                currencies,
                metadata,
                ledger::service::Entered {
                    by: entered_by.as_deref(),
                    at: Some(&entered_at),
                },
                |identifier, parents, lamport| {
                    signer.as_ref().and_then(|provider| {
                        provider.sign(&SignableMessage {
                            content_identifier: identifier,
                            is_transaction: false,
                            parents,
                            lamport,
                        })
                    })
                },
            )
            .map_err(service_error_to_graphql)?;
        // M-39: see `append_transaction`.
        let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
            .await
            .map_err(service_error_to_graphql)?;

        // L-18: take the directive out, drop the write lock, THEN gossip —
        // exactly as `append_transaction` does. See [`gossip_after_unlock`].
        //
        // T41 (noticed, not fixed here): unlike `appendTransaction`, this has no
        // `already_existed` signal to suppress a duplicate re-gossip with.
        // `open_account_signing` returns a bare `String`, and its DAG-duplicate
        // arm is reachable — reopening an account after it was closed, with an
        // identical date, currency list and metadata (011 unit 3: the
        // account's own keys are in the id), by the same person (step 4:
        // `entered-by` is in the id; another person's reopen is a new record),
        // hashes to the id the first `open` already has (the content hash
        // strips the envelope, M-10), so the guard
        // above passes and the insert is a duplicate. Giving it the
        // `AppendOutcome` treatment means changing a public service signature
        // and the mutation's `Boolean` payload, which is an API change rather
        // than hygiene; see `duplicate_reopen_is_still_re_gossiped` for the
        // pinned current behaviour.
        let to_gossip = service.get_directive(&directive_identifier).cloned();
        drop(service);
        commit_pending(ledger, pending, permit)
            .await
            .map_err(service_error_to_graphql)?;
        gossip_after_unlock(context, to_gossip).await;
        Ok(true)
    }

    /// Open an account earlier than it was (011 unit 3c), so that it takes
    /// entries from `date` on — bank history older than the account, say.
    /// Writes a second `open` of the account dated `date`, with the
    /// currencies of its first; nothing written before is changed, and the
    /// account's `openedOn` becomes `date`. Refused with `NO_SUCH_ACCOUNT`
    /// for an account never opened, `OPEN_NOT_EARLIER` for a date on or
    /// after its first opening, and `CLOSED_BEFORE_OPENED` when a close of
    /// it is dated before that opening.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn open_account_earlier(
        &self,
        context: &Context<'_>,
        name: String,
        date: DateScalar,
    ) -> Result<bool> {
        let ledger = context.data::<SharedLedger>().map_err(|_| {
            async_graphql::Error::new("Ledger service not initialized")
                .extend_with(|_, extension| extension.set("code", "INTERNAL"))
        })?;

        let permit = acquire_write_permit(ledger).await;
        let mut service = ledger.write().await;
        let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();
        let entered_by = entered_by(context);
        // 023: when, so a change after the books were closed can be told.
        let entered_at = now_in_utc();
        // T77 / L-71: see `append_transaction`. An account never opened has
        // nothing to measure; the service refuses it below.
        if let Some((_, currencies)) = service.accounts().first_opening(&name) {
            if let Err(error) = refuse_if_local_write_cannot_fit(
                &service,
                LocalWrite::Open {
                    account: &name,
                    date: date.0,
                    currencies: &currencies,
                    metadata: &Metadata::new(),
                    entered_at: Some(&entered_at),
                },
                entered_by.as_deref(),
                signer.as_deref(),
            ) {
                drop(service);
                drop(permit);
                return Err(service_error_to_graphql(error));
            }
        }
        let directive_identifier = service
            .open_account_earlier_staged_by(
                name,
                date.0,
                ledger::service::Entered {
                    by: entered_by.as_deref(),
                    at: Some(&entered_at),
                },
                |identifier, parents, lamport| {
                    signer.as_ref().and_then(|provider| {
                        provider.sign(&SignableMessage {
                            content_identifier: identifier,
                            is_transaction: false,
                            parents,
                            lamport,
                        })
                    })
                },
            )
            .map_err(service_error_to_graphql)?;
        // M-39: see `append_transaction`.
        let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
            .await
            .map_err(service_error_to_graphql)?;
        // L-18: gossip after the lock is dropped, as `openAccount` does.
        let to_gossip = service.get_directive(&directive_identifier).cloned();
        drop(service);
        commit_pending(ledger, pending, permit)
            .await
            .map_err(service_error_to_graphql)?;
        gossip_after_unlock(context, to_gossip).await;
        Ok(true)
    }

    /// Give a person access (`docs/build-log/002-users-and-roles`): a new
    /// person when `userId` is left out — `name` then required — or, for
    /// someone on the access list, a new role, expiry and key (their old key
    /// stops working; `name` left out keeps theirs). The payload carries the
    /// key this once: the node keeps only its hash. `expires` is the last day
    /// the key is accepted. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn grant_access(
        &self,
        context: &Context<'_>,
        name: Option<String>,
        role: AccessRole,
        expires: Option<DateScalar>,
        #[graphql(name = "userId")] user_identifier: Option<String>,
    ) -> Result<GrantedAccess> {
        let granted = access::change_access(
            context,
            AccessChange::Grant {
                user_identifier,
                name,
                role,
                expires: expires.map(|date| date.0),
            },
        )
        .await?;
        Ok(granted.expect("a grant returns what it granted"))
    }

    /// End a person's access: their key is refused on every node once the
    /// record reaches it, and so are their sessions; their login on this
    /// server is removed (013). Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn revoke_access(
        &self,
        context: &Context<'_>,
        #[graphql(name = "userId")] user_identifier: String,
    ) -> Result<bool> {
        access::change_access(
            context,
            AccessChange::Revoke {
                user_identifier: user_identifier.clone(),
            },
        )
        .await?;
        super::logins::remove_after_revoke(context, &user_identifier).await;
        Ok(true)
    }

    /// Set up a person's login on this server (`docs/build-log/013-sign-in`):
    /// a setup code, shown this once, for them to set their password with
    /// (`POST /set-password`), lasting 7 days unused. `email` is needed for
    /// a person with no login here yet, and changes it for one who has; it
    /// is trimmed, lowercased and one person's in the company. Their
    /// password and every session end at once, so this is also how a
    /// forgotten password is replaced. The person must be on the access
    /// list. Logins are this server's own: nothing is written to the books.
    /// Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn set_up_login(
        &self,
        context: &Context<'_>,
        #[graphql(name = "userId")] user_identifier: String,
        email: Option<String>,
    ) -> Result<super::logins::LoginSetup> {
        super::logins::set_up_login(context, user_identifier, email).await
    }

    /// Remove a person's login on this server, and its sessions at once;
    /// false when there was none. Their key, if they have one, still works.
    /// Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn remove_login(
        &self,
        context: &Context<'_>,
        #[graphql(name = "userId")] user_identifier: String,
    ) -> Result<bool> {
        super::logins::remove_login(context, user_identifier).await
    }

    /// Cap how long a session lasts on this server, in hours from when it
    /// began (1 to 87,600), or take the cap off with none (013). It bounds
    /// every session, those begun before it included: one with "keep me
    /// signed in", which otherwise has no limit, and one without, which
    /// otherwise ends an hour after its last use or 12 hours after it
    /// began. Answers the cap kept. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn set_session_limit(
        &self,
        context: &Context<'_>,
        hours: Option<i32>,
    ) -> Result<Option<i32>> {
        super::logins::set_session_limit(context, hours).await
    }

    /// Change a person's name; their role, expiry and key stay. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn rename_user(
        &self,
        context: &Context<'_>,
        #[graphql(name = "userId")] user_identifier: String,
        name: String,
    ) -> Result<bool> {
        access::change_access(
            context,
            AccessChange::Rename {
                user_identifier,
                name,
            },
        )
        .await?;
        Ok(true)
    }

    /// Set the company's fiscal year start (011 unit 7a): `MM-DD`, a day every
    /// year has (`02-29` refused), spaces at either end dropped. A record in
    /// the books, so every server of the company splits its balance sheet
    /// alike; there is no way back to none (`01-01` splits by calendar year).
    /// Refused with `INVALID_INPUT`. Returns the start as kept. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn set_fiscal_year_start(&self, context: &Context<'_>, start: String) -> Result<String> {
        super::me::set_fiscal_year_start(context, start).await
    }

    /// Write one of the UI's records (011 unit 5), dated `date` or today
    /// (UTC). `type`: `ui-` then lowercase letters, digits and `-`, at most
    /// 100 characters; `description`: 1 to 1,000 characters, no control
    /// character; `metadata`: `ui-` keys by the account rule (an empty value
    /// allowed: the UI decides what it means). The node adds `by` (the user
    /// id, or `operator`) and a fresh `record` value, so writing the same
    /// record twice is two records. Refused with `INVALID_INPUT`. Returns the
    /// record.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn write_record(
        &self,
        context: &Context<'_>,
        #[graphql(name = "type")] record_type: String,
        description: String,
        date: Option<DateScalar>,
        #[graphql(default)] metadata: Vec<MetadataEntryInput>,
    ) -> Result<super::types::LedgerRecord> {
        super::record::write_record(context, record_type, description, date, metadata).await
    }

    /// Change an account's metadata (011 unit 3): only the keys given change,
    /// and an empty value clears a key. Written as an account record, signed
    /// and replicated. Refused with `INVALID_INPUT` for a key that is not
    /// `ui-` and Beancount's key form, one over 100 characters, a key given
    /// twice, no key at all, or a value over 1,000 characters or with a
    /// control character;
    /// `NO_SUCH_ACCOUNT` for an account never opened. A closed account may
    /// change.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn update_account(
        &self,
        context: &Context<'_>,
        name: String,
        metadata: Vec<MetadataEntryInput>,
    ) -> Result<bool> {
        super::account::update_account(context, name, metadata).await
    }

    /// Set the company's display label (011 unit 2): spaces at either end
    /// dropped, then 1–100 characters with no control or invisible character
    /// (the rule for a person's name), or `INVALID_INPUT`. A record in the
    /// books, so every server of the company shows it. Returns the label as
    /// kept. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn set_label(&self, context: &Context<'_>, label: String) -> Result<String> {
        super::me::set_label(context, label).await
    }

    /// A link token for Plaid Link, which the client app opens to connect a
    /// bank (007). With `itemId`, one that logs the person in again to that
    /// connected bank instead (Plaid's update mode: an expired login,
    /// `ITEM_LOGIN_REQUIRED`), keeping the connection and its history; pass the
    /// public token Link hands back to `connectBank`, which keeps the bank as
    /// it is and clears its `lastNotice`. Only on the node holding
    /// this ledger's bank connections. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn create_plaid_link_token(
        &self,
        context: &Context<'_>,
        #[graphql(name = "itemId")] item_identifier: Option<String>,
    ) -> Result<super::plaid::PlaidLinkToken> {
        super::plaid::create_link_token(context, item_identifier).await
    }

    /// Connect the bank Plaid Link just linked: `publicToken` is what Link
    /// returned. The node keeps the access token Plaid exchanges it for; this
    /// returns the bank's accounts, never the token. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn connect_bank(
        &self,
        context: &Context<'_>,
        public_token: String,
    ) -> Result<super::plaid::ConnectedBank> {
        super::plaid::connect_bank(context, public_token).await
    }

    /// Disconnect a bank: removed at Plaid first, then its token deleted
    /// here. `false` when this ledger has no such bank. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn disconnect_bank(
        &self,
        context: &Context<'_>,
        #[graphql(name = "itemId")] item_identifier: String,
    ) -> Result<bool> {
        super::plaid::disconnect_bank(context, item_identifier).await
    }

    /// Import a bank account's transactions to `ledgerAccount`, an open
    /// account of this ledger, those dated `importFrom` or later (default: the
    /// day the account was opened) (007 step 6). Its earlier transactions
    /// arrive at the next `syncBank`. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn map_bank_account(
        &self,
        context: &Context<'_>,
        #[graphql(name = "itemId")] item_identifier: String,
        #[graphql(name = "accountId")] account_identifier: String,
        ledger_account: String,
        import_from: Option<DateScalar>,
    ) -> Result<super::plaid::ConnectedBank> {
        super::plaid::map_bank_account(
            context,
            item_identifier,
            account_identifier,
            ledger_account,
            import_from.map(|date| date.0),
        )
        .await
    }

    /// Read a connected bank's accounts from Plaid again: accounts the bank
    /// added since it was connected appear (unmapped), known ones keep their
    /// mappings (007 step 6c). Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn refresh_bank_accounts(
        &self,
        context: &Context<'_>,
        #[graphql(name = "itemId")] item_identifier: String,
    ) -> Result<super::plaid::ConnectedBank> {
        super::plaid::refresh_bank_accounts(context, item_identifier).await
    }

    /// Stop importing a bank account: its mapping cleared (007 step 6c).
    /// Refused while its bank syncs. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn unmap_bank_account(
        &self,
        context: &Context<'_>,
        #[graphql(name = "itemId")] item_identifier: String,
        #[graphql(name = "accountId")] account_identifier: String,
    ) -> Result<super::plaid::ConnectedBank> {
        super::plaid::unmap_bank_account(context, item_identifier, account_identifier).await
    }

    /// Connect one of Plaid's sandbox test banks without Link, for demos
    /// (007 step 6c); `ins_109508` is Plaid's "First Platypus Bank". Refused
    /// (`PLAID_SANDBOX_ONLY`) unless `plaid.environment` is `sandbox`. With a
    /// `plaid.webhookUrl`, the bank is given it as it is made, as a bank
    /// connected through Link is. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn connect_sandbox_bank(
        &self,
        context: &Context<'_>,
        #[graphql(default = "ins_109508", name = "institutionId")] institution_identifier: String,
    ) -> Result<super::plaid::ConnectedBank> {
        super::plaid::connect_sandbox_bank(context, institution_identifier).await
    }

    /// Tell Plaid where to send webhooks (`plaid.webhookUrl`) for every bank
    /// this ledger holds: those connected before it was set or since it
    /// changed (007 step 6d). New banks get it through their link token. The
    /// number of banks updated. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn update_bank_webhooks(&self, context: &Context<'_>) -> Result<i32> {
        super::plaid::update_bank_webhooks(context).await
    }

    /// Have Plaid's sandbox send a bank a webhook (007 step 6d), by default
    /// `SYNC_UPDATES_AVAILABLE`, which has the node fetch it (`plaid.webhookImport`).
    /// Sandbox only. Needs `plaid.webhookUrl` (refused, `PLAID_NO_WEBHOOK_URL`,
    /// without one: the bank would have no webhook). Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn fire_sandbox_webhook(
        &self,
        context: &Context<'_>,
        #[graphql(name = "itemId")] item_identifier: String,
        #[graphql(default = "SYNC_UPDATES_AVAILABLE")] webhook_code: String,
    ) -> Result<bool> {
        super::plaid::fire_sandbox_webhook(context, item_identifier, webhook_code).await
    }

    /// Make a sandbox bank need a new login (`ITEM_LOGIN_REQUIRED` at its
    /// next sync), to show logging in again (007 step 6c). Sandbox only.
    /// Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn reset_sandbox_login(
        &self,
        context: &Context<'_>,
        #[graphql(name = "itemId")] item_identifier: String,
    ) -> Result<bool> {
        super::plaid::reset_sandbox_login(context, item_identifier).await
    }

    /// Book transactions waiting in the bank inbox (008), up to 200 a call:
    /// each one entry — the bank's mapped account with its amount, `account`
    /// balancing it — flag `*`, link `^plaid-<id>`, entered by you; it then
    /// leaves the inbox. A statement's row (017 unit 5b) is booked the same
    /// way, to the ledger account it was uploaded for, with the link
    /// `^bankfile-<id>`. Each is booked or refused on its own (`ok`,
    /// `code`). A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn classify_bank_transactions(
        &self,
        context: &Context<'_>,
        items: Vec<super::bank_inbox::ClassifyInput>,
    ) -> Result<Vec<super::bank_inbox::BankBooking>> {
        super::bank_inbox::classify_bank_transactions(context, items).await
    }

    /// Match rows waiting in the bank inbox to entries the books already
    /// have (018), up to 200 a call: a payment entered before the bank
    /// showed it, which booking would enter twice. The entry must have a
    /// line on the row's ledger account, of the row's amount and currency,
    /// that is no bank row's yet (`NO_MATCHING_LINE`); its date may be any.
    /// Nothing of the entry changes but this: its new version (`txid`) has
    /// the row's link, and that line says which row it is and what the
    /// bank said of it, in keys only the node writes (`Posting.metadata`:
    /// `bank-row`, `bank-date`, `bank-description`, `bank-payee`), with
    /// `Posting.bankLine` true. The row leaves the inbox. The
    /// entry then follows a bank entry's rules: the matched line keeps its
    /// account and amount, and the entry can't be voided; deleted, the row
    /// goes back to the inbox. An entry between two bank accounts takes a
    /// row on each of its lines on a bank account (unit 3), and one call may
    /// name it twice by
    /// the same txid. A bank feed's row or a statement's, on the
    /// server that has it. Each is matched or refused on its own (`ok`,
    /// `code`): `NOT_IN_INBOX`, `BANK_TRANSACTION_IGNORED`,
    /// `ALREADY_BOOKED`, `ACCOUNT_NOT_MAPPED`, or what the entry answers:
    /// `NO_SUCH_TRANSACTION`, `NOT_CURRENT` (changed since, or deleted),
    /// `VOIDED`, `NOT_EDITABLE` (the txid of a reversal). A match sent again
    /// answers the entry as it is. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn match_bank_transactions(
        &self,
        context: &Context<'_>,
        items: Vec<super::bank_matching::MatchInput>,
    ) -> Result<Vec<super::bank_inbox::BankBooking>> {
        super::bank_matching::match_bank_transactions(context, items).await
    }

    /// Take matches off entries (018 unit 2), up to 200 a call, each on its
    /// own: the entry's new version (`currentTxid`) has neither the row's
    /// link nor the line's keys, and is otherwise the entry (`entryHistory`
    /// says `UNMATCHED`); the row waits in the bank inbox again, as the
    /// bank sent it, on the server that has it (`bankOutcome`). On any
    /// server of the company. Only a match comes off (`NOT_MATCHED`
    /// otherwise): an entry booked from a row is deleted to send the row
    /// back. An unmatch sent again, while nothing else has changed the
    /// entry, answers the same version; after another change,
    /// `NOT_CURRENT` with the entry's version now. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn unmatch_bank_transactions(
        &self,
        context: &Context<'_>,
        items: Vec<super::bank_matching::UnmatchInput>,
    ) -> Result<Vec<super::bank_matching::BankUnmatch>> {
        super::bank_matching::unmatch_bank_transactions(context, items).await
    }

    /// Mark lines of the books as cleared, shown by the bank, the card or
    /// the lender, or take the mark off (019): up to 1,000 lines a call,
    /// each the entry's current `txid` and the line counted from 0, as
    /// `Transaction.postings` lists them. A mark isn't an edit: the entry
    /// keeps its txid and its history, and the lines that change are
    /// written as one record of marks, on any server of the company. Each
    /// line is answered on its own (`ok`, `code`): `NO_SUCH_TRANSACTION`,
    /// `NOT_CURRENT`, `NO_SUCH_LINE`, `VOIDED`, `NOT_A_CLEARABLE_ACCOUNT`
    /// (only `Assets:` and `Liabilities:` lines are marked), `BANK_LINE` (a
    /// line a bank row is on is always cleared), `GIVEN_TWICE`. A line
    /// already as asked, marking a bank's line, and marking a `RECONCILED`
    /// one, answer `ok` with nothing written. Unmarking a `RECONCILED` line
    /// sets it back (022): it is no longer reconciled and its mark goes too,
    /// so it answers `NOT_CLEARED`, or `CLEARED` when a bank row is on it;
    /// its reconciliation stands. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn set_cleared(
        &self,
        context: &Context<'_>,
        lines: Vec<super::cleared::ClearedLineInput>,
    ) -> Result<Vec<super::cleared::ClearedLine>> {
        super::cleared::set_cleared(context, lines).await
    }

    /// Reconcile an account to a statement of the bank's (020): `account`,
    /// an `Assets:` or a `Liabilities:` account, the statement's date and
    /// its ending balance, in Beancount's sign. The statement takes the
    /// account's lines, in `currency`, that are cleared and not reconciled
    /// yet, of entries dated on or before `statementDate`; a line a bank
    /// row was matched to only if the bank's own date for it (`bank-date`)
    /// is on or before it too; and none of those in `leaveOut` (up to
    /// 1,000, each the entry's current `txid` and the line counted from 0).
    /// When the account's reconciled lines and these come to
    /// `endingBalance`, they are reconciled (`RECONCILED`), in a record of
    /// its own on any server of the company: no entry changes, and none
    /// gets a new txid or a line in its history. Otherwise nothing is written and the
    /// error says why in `code`: `DIFFERENCE_NOT_ZERO` (with `difference`,
    /// the ending balance less what the lines come to);
    /// `STATEMENT_NOT_AFTER_LAST` (with `lastStatementDate`);
    /// `STATEMENT_IN_THE_FUTURE` (dated after tomorrow);
    /// `NO_SUCH_ACCOUNT`; `NOT_A_CLEARABLE_ACCOUNT`; `CURRENCY_NEEDED` (the
    /// account has lines in more than one currency, or none, and the call
    /// names no `currency`); `CURRENCY_NOT_HELD`; `TOO_MANY_LINES` (more
    /// than 20,000: reconcile to an earlier statement first);
    /// `INVALID_INPUT`. A statement no line is on is reconciled like any
    /// other. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn reconcile_account(
        &self,
        context: &Context<'_>,
        account: String,
        currency: Option<String>,
        statement_date: DateScalar,
        ending_balance: super::scalars::DecimalScalar,
        leave_out: Option<Vec<super::reconciliation::StatementLineInput>>,
    ) -> Result<super::reconciliation::Reconciliation> {
        super::reconciliation::reconcile_account(
            context,
            account,
            currency,
            statement_date,
            ending_balance,
            leave_out.unwrap_or_default(),
        )
        .await
    }

    /// Undo a reconciliation (022): `id`, and every later reconciliation of
    /// its account in its currency that isn't undone, all in one record or
    /// none, as QuickBooks Online undoes one. Their lines are no longer
    /// reconciled; their marks stay, so they read `CLEARED` and the
    /// statement can be finished again. The account's last statement is
    /// again the one before. There is no redo. `expected` names the
    /// reconciliations the person was shown (up to 1,000): the chosen one
    /// and every later one. Answers those it undid, the chosen one first,
    /// then from the earliest. Refused, with nothing written:
    /// `NO_SUCH_RECONCILIATION`; `ALREADY_UNDONE`; `UNDO_TAKES_MORE` (it
    /// would undo one `expected` doesn't name, finished meanwhile perhaps on
    /// another server: `undoes` lists every id it would undo);
    /// `INVALID_INPUT` (`expected` names one it wouldn't take, unless that
    /// one is undone already). A reconciliation finished on another server
    /// that this one hadn't heard of stands. An admin key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn undo_reconciliation(
        &self,
        context: &Context<'_>,
        #[graphql(name = "id")] identifier: String,
        expected: Vec<String>,
    ) -> Result<Vec<super::reconciliation::Reconciliation>> {
        super::reconciliation::undo_reconciliation(context, identifier, expected).await
    }

    /// Close the company's books through `date` (023), or take the closing
    /// date off with null, every period then open. Then every write of
    /// this server's own that would add, change or take away something
    /// dated on or before it is refused for every key, with
    /// `PERIOD_CLOSED` and `closingDate`: an entry, an edit from or to such
    /// a date, a void, a delete, a restore, an import, a batch's undo, a
    /// bank row booked or matched, an account opened or closed. Cleared
    /// marks and reconciliations aren't held to it. To change a closed
    /// period, move the date back, change it and close it again. One
    /// record in the books, which every server takes; the latest move
    /// stands. Answers the move made; the date already in force writes
    /// nothing and answers the last move. Refused with
    /// `CLOSING_DATE_IN_THE_FUTURE`: a date after tomorrow, by the
    /// server's clock in UTC. An admin key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn set_closing_date(
        &self,
        context: &Context<'_>,
        date: Option<super::scalars::DateScalar>,
    ) -> Result<super::closing::ClosingDateChange> {
        super::closing::set_closing_date(context, date).await
    }

    /// Ignore transactions waiting in the bank inbox (008), up to 200 a call
    /// — a transfer already entered by hand, a duplicate: each leaves the
    /// inbox with the reason, is never booked and never fetched again. A
    /// write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn ignore_bank_transactions(
        &self,
        context: &Context<'_>,
        items: Vec<super::bank_inbox::IgnoreInput>,
    ) -> Result<Vec<super::bank_inbox::BankBooking>> {
        super::bank_inbox::ignore_bank_transactions(context, items).await
    }

    /// Put the rows a person's app read from a bank statement in the bank
    /// inbox, for `ledgerAccount`, an open account (017 unit 5a). Nothing is
    /// written to the books: each row waits to be booked or ignored, as a
    /// bank feed's does. At most 5,000 rows a call; a longer statement goes
    /// on in further calls with the `uploadId` the first answered (`id`).
    /// Give each call of a statement its `part`, a number of your own: a
    /// call sent again under a number the upload has had takes nothing, so
    /// a retry after a lost answer is safe. A
    /// row another upload of the account has is skipped: by its `bankId`,
    /// where its date, amount and currency are that row's too (021: a row
    /// with a `bankId` the account has under another date or amount is
    /// taken as new, and waits with `possibleDuplicate` naming the row it
    /// met); or, with none, the same date, amount, currency, description and
    /// payee, copy for copy, so two rows alike in one statement are two
    /// payments. Kept on the server it is sent to. `NO_SUCH_UPLOAD`,
    /// `ACCOUNT_NOT_OPEN`, `BANK_INBOX_FULL`; a row that can't be taken
    /// refuses the call, `INVALID_INPUT`, saying which. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn upload_bank_statement(
        &self,
        context: &Context<'_>,
        ledger_account: String,
        name: String,
        rows: Vec<super::statements::StatementRowInput>,
        #[graphql(name = "uploadId")] upload_identifier: Option<String>,
        part: Option<i32>,
    ) -> Result<super::statements::StatementUpload> {
        let going_on = upload_identifier;
        let statement = (ledger_account, name, rows);
        super::statements::upload_bank_statement(context, statement, going_on, part).await
    }

    /// Take a statement's upload back out (017 unit 5a): the rows that are
    /// its alone and still wait leave the inbox, so the statement can be
    /// sent again. A row another upload has too stays; one booked or
    /// ignored since stays as it is, and still counts against a later
    /// upload. The upload is listed no more. The answer is how many rows
    /// left. `NO_SUCH_UPLOAD`. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn remove_statement_upload(
        &self,
        context: &Context<'_>,
        #[graphql(name = "id")] identifier: String,
    ) -> Result<i32> {
        super::statements::remove_statement_upload(context, &identifier).await
    }

    /// Put ignored transactions back in the bank inbox (011, the UI's item
    /// 1), up to 200 a call, to be booked or ignored again. Each is restored
    /// or refused on its own: `NOT_IGNORED`, `NO_DETAILS` (ignored by an older
    /// node, which kept nothing to put back), `BANK_NOT_CONNECTED` (its bank
    /// was disconnected, so it could never be booked), `BANK_INBOX_FULL`. A write
    /// key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn restore_bank_transactions(
        &self,
        context: &Context<'_>,
        #[graphql(name = "transactionIds")] transaction_identifiers: Vec<String>,
    ) -> Result<Vec<super::bank_inbox::BankBooking>> {
        super::bank_inbox::restore_bank_transactions(context, transaction_identifiers).await
    }

    /// Fetch a bank's new posted transactions into the ledger's bank inbox,
    /// writing nothing to the books (008): a bookkeeper books each from there.
    /// Shares the bank's place at Plaid with `syncBank`: each transaction goes
    /// to whichever runs first, never both. Admin only.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn fetch_bank_transactions(
        &self,
        context: &Context<'_>,
        #[graphql(name = "itemId")] item_identifier: String,
    ) -> Result<super::bank_inbox::BankFetch> {
        super::bank_inbox::fetch_bank_transactions(context, item_identifier).await
    }

    /// Import a bank's new posted transactions: one entry each, flagged `!`,
    /// against `plaid.suspenseAccount` (007 step 6). Run it again any time:
    /// what the books hold already is skipped, and so is what the bank inbox
    /// holds (008). Admin only.
    #[graphql(
        complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)",
        name = "syncBank"
    )]
    async fn synchronize_bank(
        &self,
        context: &Context<'_>,
        #[graphql(name = "itemId")] item_identifier: String,
    ) -> Result<super::plaid::BankSynchronize> {
        super::plaid::synchronize_bank(context, item_identifier).await
    }

    /// Close an account (FR-3 AC2).
    // Each mutation costs a durable write and an fsync, so alias batching must
    // be budget-limited like the heavy read resolvers (M-1/M-03). T44 made that
    // write O(directive) on a large ledger rather than a whole-file rewrite, but
    // the fsync — which is what the budget is really about — is unchanged.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn close_account(
        &self,
        context: &Context<'_>,
        name: String,
        date: DateScalar,
    ) -> Result<bool> {
        let ledger = context.data::<SharedLedger>().map_err(|_| {
            async_graphql::Error::new("Ledger service not initialized")
                .extend_with(|_, extension| extension.set("code", "INTERNAL"))
        })?;

        let permit = acquire_write_permit(ledger).await;
        let mut service = ledger.write().await;
        let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();
        let entered_by = entered_by(context);
        // 023: when, so a change after the books were closed can be told.
        let entered_at = now_in_utc();
        // T77 / L-71: see `append_transaction`.
        if let Err(error) = refuse_if_local_write_cannot_fit(
            &service,
            LocalWrite::Close {
                account: &name,
                date: date.0,
                entered_at: Some(&entered_at),
            },
            entered_by.as_deref(),
            signer.as_deref(),
        ) {
            drop(service);
            drop(permit);
            return Err(service_error_to_graphql(error));
        }
        let directive_identifier = service
            .close_account_staged_by(
                name,
                date.0,
                ledger::service::Entered {
                    by: entered_by.as_deref(),
                    at: Some(&entered_at),
                },
                |identifier, parents, lamport| {
                    signer.as_ref().and_then(|provider| {
                        provider.sign(&SignableMessage {
                            content_identifier: identifier,
                            is_transaction: false,
                            parents,
                            lamport,
                        })
                    })
                },
            )
            .map_err(service_error_to_graphql)?;
        // M-39: see `append_transaction`.
        let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
            .await
            .map_err(service_error_to_graphql)?;

        // L-18: see `open_account`.
        let to_gossip = service.get_directive(&directive_identifier).cloned();
        drop(service);
        commit_pending(ledger, pending, permit)
            .await
            .map_err(service_error_to_graphql)?;
        gossip_after_unlock(context, to_gossip).await;
        Ok(true)
    }
}

/// An entry as a client sends it, as the ledger takes it: the fields, and the
/// entry's and its lines' own metadata.
pub(super) fn entry_from(
    input: inputs::TransactionInput,
) -> Result<(TransactionInput, EntryMetadata)> {
    let flag = match input.flag.as_str() {
        "*" => Flag::Complete,
        "!" => Flag::Incomplete,
        other => {
            return Err(async_graphql::Error::new(format!(
                "flag must be \"*\" or \"!\", got \"{other}\""
            ))
            .extend_with(|_, extension| extension.set("code", "INVALID_FLAG")));
        }
    };

    // 011 unit 4: the entry's and its lines' own keys, held to the rule
    // every client write is.
    let own = EntryMetadata {
        entry: super::account::requested(input.metadata, Clearing::Refused)?,
        postings: input
            .postings
            .iter()
            .map(|posting| super::account::requested(posting.metadata.clone(), Clearing::Refused))
            .collect::<Result<_>>()?,
    };
    let domain_input = TransactionInput {
        date: input.date.0,
        flag,
        payee: input.payee,
        narration: input.narration,
        tags: input.tags,
        links: input.links,
        postings: input
            .postings
            .into_iter()
            .map(|posting| PostingInput {
                account: posting.account,
                amount: posting.amount.map(|amount| Amount {
                    number: amount.number.0,
                    currency: amount.currency,
                }),
                cost: posting.cost.map(|cost| CostSpecification {
                    amount: Some(Amount {
                        number: cost.number.0,
                        currency: cost.currency,
                    }),
                    date: None,
                }),
                price: posting.price.map(|price_input| {
                    PriceSpecification::Unit(Amount {
                        number: price_input.number.0,
                        currency: price_input.currency,
                    })
                }),
            })
            .collect(),
    };
    Ok((domain_input, own))
}

/// The time, as a record carries it.
pub(super) fn now_in_utc() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Who entered a write (`docs/build-log/002-users-and-roles`, step 4): a
/// person's user id, stamped as `entered-by`; none for the operator, whose
/// writes stay exactly the records they were before people had keys.
pub(super) fn entered_by(context: &Context<'_>) -> Option<String> {
    match context
        .data::<crate::access_control::Caller>()
        .map(|caller| &caller.who)
    {
        Ok(crate::access_control::CallerIdentifier::User(user_identifier)) => {
            Some(user_identifier.clone())
        }
        _ => None,
    }
}

/// Convert a `ServiceError` into a client-facing GraphQL error.
///
/// `Io` errors can embed filesystem paths and OS details (L3), so they are
/// collapsed to a generic message and the underlying error is logged
/// server-side only. Other variants carry no sensitive data and are surfaced
/// as-is to help API callers correct their request. The machine-readable `code`
/// is preserved in every case.
pub(super) fn service_error_to_graphql(error: ServiceError) -> async_graphql::Error {
    let code = error.error_code();
    let message = match &error {
        ServiceError::Io(io_error) => {
            tracing::error!(%io_error, "ledger I/O error serving mutation");
            "internal storage error".to_owned()
        }
        _ => error.to_string(),
    };
    async_graphql::Error::new(message).extend_with(|_, extension| {
        extension.set("code", code);
        // 014: what to load instead; null for an entry deleted since.
        if let ServiceError::NotCurrent { current } = &error {
            extension.set("currentTxid", current.clone());
        }
        // 014 unit 4c: the assertion it would break.
        if let ServiceError::BreaksBalanceAssertion { account, date } = &error {
            extension.set("assertionAccount", account.clone());
            extension.set("assertionDate", date.to_string());
        }
        // 023: the date the books are closed through.
        if let ServiceError::PeriodClosed { closing_date, .. } = &error {
            extension.set("closingDate", closing_date.to_string());
        }
    })
}

/// Announce a just-written directive on the gossip topic (R1).
///
/// Takes the directive **by value**, which is the whole point (L-18): the caller
/// must have cloned it out of the service and dropped the ledger write guard
/// before calling, so this function cannot be handed a live borrow of the
/// locked service.
///
/// `GossipSender` is a bounded `mpsc::Sender`, so `send` awaits when the gossip
/// task is behind — a slow or wedged mesh, or a publish backlog. `openAccount`
/// and `closeAccount` used to await it while still holding the write guard,
/// which parks not just the next writer but every *reader* behind the `RwLock`:
/// one full channel turned a single account mutation into a full GraphQL
/// outage. `appendTransaction` already dropped the guard first; all three paths
/// now run the identical sequence.
///
/// The send result is deliberately discarded: a closed channel means the gossip
/// task is gone, the directive is already durably persisted, and anti-entropy
/// will carry it to peers regardless — failing the mutation would be a lie about
/// what was written.
pub(super) async fn gossip_after_unlock(
    context: &Context<'_>,
    directive: Option<ledger::model::Directive>,
) {
    if let (Some(directive), Ok(sender)) = (directive, context.data::<GossipSender>()) {
        let _ = sender.send(directive).await;
    }
}

/// `appendTransaction`'s write path, for an entry already in domain form: the
/// API's own and the ones a bank import makes (`crate::graphql::plaid`, 007),
/// so both are refused, signed, journaled, published and gossiped alike, and
/// carry the caller as `enteredBy`. `entered_at` is the time ([`now_in_utc`]),
/// or none (011 unit 26).
pub(super) async fn append_transaction_input(
    context: &Context<'_>,
    ledger: &SharedLedger,
    domain_input: TransactionInput,
    own: EntryMetadata,
    entered_at: Option<String>,
) -> Result<AppendedTransaction> {
    // T44: single writer from here until the commit is finished.
    let permit = acquire_write_permit(ledger).await;
    let mut service = ledger.write().await;
    let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();
    let entered_by = entered_by(context);
    // T77 / L-71: at the size cap, refuse BEFORE staging — see
    // `refuse_if_local_write_cannot_fit`.
    if let Err(error) = refuse_if_local_write_cannot_fit(
        &service,
        LocalWrite::Transaction(&domain_input, &own, entered_at.as_deref()),
        entered_by.as_deref(),
        signer.as_deref(),
    ) {
        drop(service);
        drop(permit);
        return Err(service_error_to_graphql(error));
    }
    // M-10: the service tells us whether this body was already in the DAG.
    // It is the only party that can — re-checking here would be a
    // get-then-append race — and the answer rides out on `alreadyExisted`.
    let outcome = service
        .append_transaction_staged_with(
            domain_input,
            own,
            Entered {
                by: entered_by.as_deref(),
                at: entered_at.as_deref(),
            },
            |identifier, parents, lamport| {
                signer.as_ref().and_then(|provider| {
                    provider.sign(&SignableMessage {
                        content_identifier: identifier,
                        is_transaction: true,
                        parents,
                        lamport,
                    })
                })
            },
        )
        .map_err(service_error_to_graphql)?;
    let content_identifier = outcome.transaction_identifier;
    // M-39: a failed prepare releases the write lock BEFORE its L-13
    // reload runs, so readers are not queued behind a full-ledger rebuild;
    // the permit rides back out for the commit.
    let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
        .await
        .map_err(service_error_to_graphql)?;

    // Look up the just-inserted transaction to return it.
    let appended_transaction = service
        .get_directive(&content_identifier)
        .and_then(|directive| {
            if let ledger::model::Directive::Transaction(transaction) = directive {
                // M-45: `content_identifier` is this transaction's id; no re-hash.
                Some(transaction_to_graphql(
                    service.read_model(),
                    transaction,
                    content_identifier.clone(),
                    true,
                ))
            } else {
                None
            }
        })
        .ok_or_else(|| {
            async_graphql::Error::new("Transaction inserted but not found")
                .extend_with(|_, extension| extension.set("code", "INTERNAL"))
        })?;

    // T41: a duplicate append records nothing new, so it announces nothing.
    //
    // Both of these used to fire on a body the DAG already held. The
    // broadcast published a "new transaction" event to every subscriber for
    // a transaction that had been there for hours — indistinguishable from a
    // real append, so a client counting the stream over-counts and a client
    // reacting to it acts twice. The gossip send re-announced someone else's
    // directive, envelope and all: under M-10 the stored envelope names
    // whoever inserted the body FIRST, so a squatted transaction was
    // re-broadcast by its victim, with its victim's node as the relay.
    //
    // The write itself is unchanged — `appendTransaction` is still
    // idempotent by economic content (FR-1 AC4) and still returns the txid
    // and `alreadyExisted: true`. Nothing is lost by staying quiet: the
    // directive is already persisted here and already known to the mesh,
    // which is precisely why it was a duplicate.
    let to_gossip = if outcome.already_existed {
        None
    } else {
        service.get_directive(&content_identifier).cloned()
    };
    drop(service);

    // T44: the write and the fsync happen here — no ledger lock held, and
    // on a blocking-pool thread rather than a runtime worker. The caller
    // still awaits the outcome, so a mutation that returns success is still
    // a mutation whose directive is on disk.
    // T44/H-11: `commit_pending` owns the permit from here, so the
    // single-writer slot is released by the commit itself rather than by
    // this frame — which a dropped request future would not run.
    commit_pending(ledger, pending, permit)
        .await
        .map_err(service_error_to_graphql)?;

    if !outcome.already_existed {
        // Publish to subscribers (local + remote appends) only once the
        // write is durable: announcing a transaction that a failed commit
        // then rolled out of memory would be a lie to every subscriber.
        if let Ok(broadcast) = context.data::<TransactionBroadcast>() {
            broadcast.publish(appended_transaction.clone());
        }
        gossip_after_unlock(context, to_gossip).await;
    }

    Ok(AppendedTransaction {
        transaction: appended_transaction,
        already_existed: outcome.already_existed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphql::ExecuteAsOperator;
    use crate::graphql::{build_schema_with_service, SharedLedger};
    use ledger::service::LedgerService;
    use std::io;
    use std::time::Duration;
    use tokio::sync::RwLock;

    /// A schema whose gossip channel is bounded at 1 and **already full**, so
    /// the next `send` inside a mutation will await indefinitely.
    ///
    /// Returns the ledger too, so a test can prove whether the write lock is
    /// still held while that send is parked. The receiver is returned and held
    /// (never read) — dropping it would close the channel and make `send` fail
    /// fast instead of blocking, which is the opposite of what we want to test.
    fn schema_with_a_full_gossip_channel() -> (
        tempfile::TempDir,
        SharedLedger,
        crate::graphql::ApplicationSchema,
        tokio::sync::mpsc::Receiver<ledger::model::Directive>,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(&bean_path, "").unwrap();
        let service = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let ledger: SharedLedger = Arc::new(RwLock::new(service));

        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        // Fill the single slot. Nothing ever drains it.
        sender
            .try_send(ledger::model::Directive::Open(ledger::model::Open {
                date: chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
                account: "Assets:Filler".to_owned(),
                currencies: vec![],
                metadata: Default::default(),
            }))
            .expect("the channel must accept exactly one item");

        let schema = build_schema_with_service(
            Arc::clone(&ledger),
            TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            Arc::new(security::signing::DisabledSignatureProvider),
            true,
            Some(sender),
        );
        (directory, ledger, schema, receiver)
    }

    /// Wait until the mutation running in the background has persisted its
    /// write and parked in the gossip send.
    ///
    /// Succeeds only when the ledger lock is obtainable **and** the directive
    /// count has reached `expected` — i.e. the write landed and the lock was
    /// released around the blocking send. With L-18 unfixed the guard is never
    /// released, so every acquisition times out and this panics.
    async fn wait_until_write_landed_and_lock_free(ledger: &SharedLedger, expected: usize) {
        let mut ever_acquired = false;
        for _ in 0..200 {
            if let Ok(guard) = tokio::time::timeout(Duration::from_millis(25), ledger.write()).await
            {
                ever_acquired = true;
                if guard.directive_count() == expected {
                    return;
                }
            }
            tokio::task::yield_now().await;
        }
        panic!(
            "ledger never reached {expected} directives with the lock free \
             (lock was obtainable at some point: {ever_acquired}) — the mutation \
             is holding the write guard across its gossip send"
        );
    }

    #[tokio::test]
    async fn test_open_account_does_not_hold_the_write_lock_across_gossip() {
        // L-18 regression. `openAccount` used to `await` the bounded gossip
        // send while still holding the ledger write guard, so a wedged mesh (or
        // merely a gossip task slower than the API) parked every subsequent
        // GraphQL reader AND writer behind the `RwLock`. The mutation itself
        // never returns here — the send has nowhere to go — but the ledger must
        // be free the moment the write is persisted.
        let (_directory, ledger, schema, _receiver) = schema_with_a_full_gossip_channel();

        let mutation = tokio::spawn(async move {
            schema
                .execute_as_operator(
                    r#"mutation { openAccount(name: "Assets:Cash", date: "2024-01-01") }"#,
                )
                .await
        });

        // The write must land and the lock must be free while the mutation is
        // still parked in its gossip send.
        wait_until_write_landed_and_lock_free(&ledger, 1).await;

        // A *reader* gets in too — the lock is genuinely released.
        assert!(
            tokio::time::timeout(Duration::from_millis(500), ledger.read())
                .await
                .is_ok(),
            "a reader must not be blocked behind the parked gossip send"
        );
        // And the mutation really is still parked: it is blocked in the gossip
        // send, not merely finished before the test looked.
        assert!(
            !mutation.is_finished(),
            "the gossip send must still be blocked — otherwise this proves nothing"
        );

        mutation.abort();
    }

    #[tokio::test]
    async fn test_close_account_does_not_hold_the_write_lock_across_gossip() {
        // Same shape for the other half of L-18.
        let (_directory, ledger, schema, _receiver) = schema_with_a_full_gossip_channel();

        // Open first, through the service directly, so the gossip slot is still
        // free for the close to block on.
        ledger
            .write()
            .await
            .open_account(
                "Assets:Cash".to_owned(),
                chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
                vec![],
            )
            .unwrap();

        let mutation = tokio::spawn(async move {
            schema
                .execute_as_operator(
                    r#"mutation { closeAccount(name: "Assets:Cash", date: "2024-06-01") }"#,
                )
                .await
        });

        wait_until_write_landed_and_lock_free(&ledger, 2).await;
        assert!(!mutation.is_finished());

        mutation.abort();
    }

    #[tokio::test]
    async fn test_append_transaction_does_not_hold_the_write_lock_across_gossip() {
        // The path that was already correct, pinned so it stays that way — all
        // three mutations now run the identical drop-then-gossip sequence.
        let (_directory, ledger, schema, _receiver) = schema_with_a_full_gossip_channel();
        {
            let mut service = ledger.write().await;
            let date = chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
            service
                .open_account("Assets:Cash".to_owned(), date, vec![])
                .unwrap();
            service
                .open_account("Equity:Opening".to_owned(), date, vec![])
                .unwrap();
        }

        let mutation = tokio::spawn(async move {
            schema
                .execute_as_operator(
                    r#"mutation { appendTransaction(input: {
                        date: "2024-01-15",
                        narration: "Funding",
                        postings: [
                            { account: "Assets:Cash", amount: { number: "100", currency: "USD" } },
                            { account: "Equity:Opening", amount: { number: "-100", currency: "USD" } }
                        ]
                    }) { txid alreadyExisted } }"#,
                )
                .await
        });

        wait_until_write_landed_and_lock_free(&ledger, 3).await;
        assert!(!mutation.is_finished());

        mutation.abort();
    }

    // ─── T41: a duplicate append announces nothing ─────────────────────────

    /// A schema with a DRAINABLE gossip channel and a live broadcast handle, so
    /// a test can count what a mutation actually announced.
    fn schema_with_drainable_gossip() -> (
        tempfile::TempDir,
        SharedLedger,
        crate::graphql::ApplicationSchema,
        TransactionBroadcast,
        tokio::sync::mpsc::Receiver<ledger::model::Directive>,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(&bean_path, "").unwrap();
        let service = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let ledger: SharedLedger = Arc::new(RwLock::new(service));

        let (sender, receiver) = tokio::sync::mpsc::channel(64);
        let broadcast = TransactionBroadcast::new();
        let schema = build_schema_with_service(
            Arc::clone(&ledger),
            broadcast.clone(),
            p2p::node::PeerRegistry::new(),
            Arc::new(security::signing::DisabledSignatureProvider),
            true,
            Some(sender),
        );
        (directory, ledger, schema, broadcast, receiver)
    }

    const FUNDING_MUTATION: &str = r#"mutation { appendTransaction(input: {
        date: "2024-01-15",
        narration: "Funding",
        postings: [
            { account: "Assets:Cash", amount: { number: "100", currency: "USD" } },
            { account: "Equity:Opening", amount: { number: "-100", currency: "USD" } }
        ]
    }) { txid alreadyExisted } }"#;

    /// M-10 follow-up: appending a body the DAG already holds must not publish a
    /// phantom "new transaction" to subscribers, and must not re-gossip the
    /// directive — whose envelope, under M-10, names whoever inserted it first.
    #[tokio::test]
    async fn duplicate_append_neither_broadcasts_nor_re_gossips() {
        let (_directory, ledger, schema, broadcast, mut gossip) = schema_with_drainable_gossip();
        {
            let mut service = ledger.write().await;
            let date = chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
            service
                .open_account("Assets:Cash".to_owned(), date, vec![])
                .unwrap();
            service
                .open_account("Equity:Opening".to_owned(), date, vec![])
                .unwrap();
        }
        // Drain the two `open` announcements so only the appends are counted.
        let mut subscriber = broadcast.subscribe();
        while gossip.try_recv().is_ok() {}

        // First append: real, and it announces.
        let first = schema.execute_as_operator(FUNDING_MUTATION).await;
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert!(
            first.data.to_string().contains("alreadyExisted: false"),
            "the first append must be a fresh insert: {}",
            first.data
        );
        assert!(gossip.try_recv().is_ok(), "a real append must gossip");
        assert!(
            subscriber.try_recv().is_ok(),
            "a real append must reach subscribers"
        );

        // Second append of the identical body: idempotent, and silent.
        let second = schema.execute_as_operator(FUNDING_MUTATION).await;
        assert!(second.errors.is_empty(), "{:?}", second.errors);
        assert!(
            second.data.to_string().contains("alreadyExisted: true"),
            "the second append must report the duplicate: {}",
            second.data
        );
        assert!(
            gossip.try_recv().is_err(),
            "a duplicate append must not re-gossip the directive"
        );
        assert!(
            subscriber.try_recv().is_err(),
            "a duplicate append must not publish a phantom transaction event"
        );

        // And the ledger is unchanged: two opens plus one transaction.
        assert_eq!(ledger.read().await.directive_count(), 3);
    }

    /// The open/close counterpart, pinned as the CURRENT behaviour rather than
    /// fixed: `openAccount` has no duplicate signal to suppress on, and its
    /// DAG-duplicate arm really is reachable by reopening a closed account with
    /// an identical body. See the comment at the `openAccount` gossip site.
    #[tokio::test]
    async fn duplicate_reopen_is_still_re_gossiped() {
        let (_directory, ledger, schema, _broadcast, mut gossip) = schema_with_drainable_gossip();

        let open = r#"mutation { openAccount(name: "Assets:Cash", date: "2024-01-01") }"#;
        assert!(schema.execute_as_operator(open).await.errors.is_empty());
        assert!(schema
            .execute_as_operator(
                r#"mutation { closeAccount(name: "Assets:Cash", date: "2024-06-01") }"#
            )
            .await
            .errors
            .is_empty());
        while gossip.try_recv().is_ok() {}
        let before = ledger.read().await.directive_count();

        // The identical `open` again: accepted (the account is closed now) and
        // a DAG duplicate (the content hash strips the envelope).
        let reopened = schema.execute_as_operator(open).await;
        assert!(reopened.errors.is_empty(), "{:?}", reopened.errors);
        assert_eq!(
            ledger.read().await.directive_count(),
            before,
            "the reopen must really be a DAG duplicate — otherwise this pins nothing"
        );
        assert!(
            gossip.try_recv().is_ok(),
            "current behaviour: the duplicate reopen is still announced"
        );
    }

    // ─── T44: a stalled commit must not block reads ────────────────────────

    /// T44 goal (b): a slow fsync must not block GraphQL **reads**.
    ///
    /// The seam is `LedgerService::set_commit_observer`, which production never
    /// installs: it fires on the blocking thread at the head of
    /// `PendingCommit::commit`, before any I/O, so sleeping in it stands in for
    /// a disk that takes three quarters of a second to acknowledge an fsync.
    /// Everything else in the path is the real production code.
    ///
    /// Three things are asserted together, and the test is worthless without
    /// all three: the commit really is still in flight (otherwise there is no
    /// stall to be blocked by), a reader **and** a writer both get the ledger
    /// lock while it is, and the mutation still reports success with the
    /// directive genuinely on disk — T44 must not turn a durable ack into a
    /// fire-and-forget one.
    // Multi-threaded on purpose: `#[tokio::main]` gives production a
    // multi-threaded runtime, and on a current-thread one a blocking commit
    // parks the *only* worker, so the test could not even observe the stall it
    // is measuring. Two workers reproduce the shape that matters — one thread
    // in the write, another serving reads.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn t44_a_stalled_commit_blocks_neither_reads_nor_the_ledger_lock() {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(&bean_path, "").unwrap();
        let mut service = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        service.set_commit_observer(Arc::new(|_kind, _bytes| {
            std::thread::sleep(Duration::from_millis(750));
        }));
        let ledger: SharedLedger = Arc::new(RwLock::new(service));

        let schema = build_schema_with_service(
            Arc::clone(&ledger),
            TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            Arc::new(security::signing::DisabledSignatureProvider),
            true,
            None,
        );

        let started = std::time::Instant::now();
        let mutation = tokio::spawn(async move {
            schema
                .execute_as_operator(
                    r#"mutation { openAccount(name: "Assets:Cash", date: "2024-01-01") }"#,
                )
                .await
        });

        // Let the mutation reach its commit and park there.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            !mutation.is_finished(),
            "the commit must still be stalled — otherwise this proves nothing"
        );

        // A reader gets in while the fsync is in flight. Before T44 the write
        // guard was held across the write and this timed out.
        let reader = tokio::time::timeout(Duration::from_millis(250), ledger.read()).await;
        assert!(
            reader.is_ok(),
            "a GraphQL read must not queue behind a stalled commit"
        );
        drop(reader);

        // And so does a writer: the ledger lock itself is genuinely free, it is
        // only the single-writer permit that the in-flight commit still holds.
        let writer = tokio::time::timeout(Duration::from_millis(250), ledger.write()).await;
        assert!(
            writer.is_ok(),
            "the ledger write lock must be released across the commit"
        );
        drop(writer);

        assert!(
            !mutation.is_finished(),
            "the stall must still be running when both locks were taken"
        );

        // The caller still awaits durability: success means it is on disk.
        let response = mutation.await.unwrap();
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert!(
            started.elapsed() >= Duration::from_millis(700),
            "the mutation must have waited for the stalled commit, not acked early"
        );
        assert_eq!(ledger.read().await.directive_count(), 1);
        assert!(
            std::fs::read_to_string(&bean_path)
                .unwrap()
                .contains("Assets:Cash"),
            "a successful mutation must be durable, not fire-and-forget"
        );
    }

    #[test]
    fn test_io_error_message_is_generic_and_hides_path() {
        // L3 regression: an I/O error must not surface the on-disk path to the
        // GraphQL caller.
        let secret_path = "/srv/private/ledger.bean.tmp";
        let error = ServiceError::Io(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{secret_path}: permission denied"),
        ));
        let gql = service_error_to_graphql(error);
        assert_eq!(gql.message, "internal storage error");
        assert!(
            !gql.message.contains(secret_path),
            "GraphQL error must not leak the filesystem path"
        );
    }

    #[test]
    fn test_non_io_error_message_is_preserved() {
        // Non-I/O errors carry no sensitive data and stay actionable for callers.
        let error = ServiceError::InvalidInput {
            message: "both cost and price on posting".to_owned(),
        };
        let gql = service_error_to_graphql(error);
        assert_eq!(gql.message, "both cost and price on posting");
    }
}
