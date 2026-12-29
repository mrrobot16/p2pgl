//! Editing and deleting entries, and what became of them
//! (`docs/build-log/014-corrections`, units 2 and 3).

use std::sync::Arc;

use async_graphql::{
    ComplexObject, Context, Enum, ErrorExtensions, InputObject, Result, SimpleObject,
};
use ledger::corrections::{is_from_the_bank_feed, Change};
use ledger::model::Directive;
use ledger::read_model::ReadModel;
use ledger::service::{ChangeWriter, Deletion, LedgerService, ServiceError};
use security::signing::{SignableMessage, SignatureProvider};

use super::broadcast::TransactionBroadcast;
use super::mutation::{
    entered_by, entry_from, gossip_after_unlock, now_in_utc, service_error_to_graphql,
};
use super::query::{clamp_journal_limit, clamp_journal_offset, transaction_to_graphql};
use super::scalars::{DateScalar, TransactionIdentifier};
use super::types::{name_of, AppendedTransaction, Transaction};
use super::{inputs, SharedLedger};
use crate::ledger_commit::{
    acquire_write_permit, commit_pending, prepare_or_recover, room_for_changes,
};

/// The most entries one `deleteTransactions` deletes.
const MAXIMUM_DELETIONS: usize = 100;

/// An entry to delete.
#[derive(InputObject, Debug, Clone)]
pub struct DeleteInput {
    /// Its current version.
    #[graphql(name = "txid")]
    pub transaction_identifier: TransactionIdentifier,
    /// For an entry from the bank feed (unit 4a): its bank transaction goes
    /// among the bank inbox's ignored, not back to the waiting ones.
    #[graphql(default)]
    pub exclude_from_inbox: bool,
}

/// What became of the bank transaction of a deleted entry from the bank feed
/// (unit 4a).
#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum BankOutcome {
    /// Back in this server's bank inbox, to be booked again; once it has
    /// room, if it is full.
    InInbox,
    /// Among the bank inbox's ignored (`excludeFromInbox`), on the server
    /// that holds the company's banks, or for an entry booked from a
    /// statement the one that statement was sent to.
    Excluded,
    /// This server holds no bank: the one that does puts it back in its
    /// inbox. For an entry booked from a statement (017 unit 5b): this
    /// server doesn't have its row; the one the statement was sent to puts
    /// it back, whether an upload still has it or not.
    WaitingForBankServer,
    /// The bank withdrew it after it was booked (`Transaction.bankChange`,
    /// unit 4b): it doesn't go back to the inbox.
    RemovedByBank,
}

/// What became of one bank row of a deleted entry (018 unit 3).
#[derive(SimpleObject, Debug, Clone)]
pub struct BankRowOutcome {
    /// The row, by its id in the bank inbox.
    #[graphql(name = "transactionId")]
    pub transaction_identifier: String,
    pub outcome: BankOutcome,
}

/// What became of one entry of a `deleteTransactions`: deleted, or refused
/// with a code, on its own.
#[derive(SimpleObject, Debug, Clone)]
pub struct TransactionDeletion {
    #[graphql(name = "txid")]
    pub transaction_identifier: TransactionIdentifier,
    pub ok: bool,
    /// Why not: `NO_SUCH_TRANSACTION`, `NOT_CURRENT`, `NOT_EDITABLE`,
    /// `BREAKS_BALANCE_ASSERTION`, `PERIOD_CLOSED` (023, with `closingDate`),
    /// `BANK_NOT_CONNECTED` (an entry from the
    /// bank feed, on a server with banks of which none maps its bank's
    /// account: it couldn't go back to the inbox; `excludeFromInbox` deletes
    /// it, and so does the bank having withdrawn it), or a refusal any write
    /// can get (`RESOURCE_LIMIT_EXCEEDED`, …).
    pub code: Option<String>,
    pub message: Option<String>,
    /// With `NOT_CURRENT`, the entry's version now; null if it was deleted.
    #[graphql(name = "currentTxid")]
    pub current_transaction_identifier: Option<TransactionIdentifier>,
    /// For an entry from the bank that was deleted, what became of its bank
    /// row; null for any other. Of an entry with several rows (018 unit 3),
    /// the one of `bankOutcomes` that leaves most to do.
    pub bank_outcome: Option<BankOutcome>,
    /// What became of each bank row of the entry (018 unit 3), in the order
    /// of its links: an entry between two bank accounts has a row on each.
    /// Empty for an entry that isn't from the bank, and for one not deleted.
    /// `bankOutcome` is the one of these that leaves most to do:
    /// `WAITING_FOR_BANK_SERVER`, then `IN_INBOX`, `EXCLUDED`,
    /// `REMOVED_BY_BANK`.
    pub bank_outcomes: Vec<BankRowOutcome>,
    /// With `BREAKS_BALANCE_ASSERTION`, the account of the `balance` it would
    /// break (unit 4c).
    pub assertion_account: Option<String>,
    /// With `BREAKS_BALANCE_ASSERTION`, that `balance`'s date.
    pub assertion_date: Option<DateScalar>,
    /// With `PERIOD_CLOSED` (023), the date the books are closed through.
    pub closing_date: Option<DateScalar>,
}

/// What became of one entry of a `restoreTransactions` or a
/// `voidTransactions` (016): changed, or refused with a code, on its own.
#[derive(SimpleObject, Debug, Clone)]
pub struct TransactionChangeResult {
    /// The txid sent.
    #[graphql(name = "txid")]
    pub transaction_identifier: TransactionIdentifier,
    pub ok: bool,
    /// Why not: `NO_SUCH_TRANSACTION`, `NOT_RESTORABLE` (a restore of an
    /// entry in the books that isn't voided), `NOT_CURRENT`, `VOIDED` or
    /// `NOT_VOIDABLE` (a void), `NOT_EDITABLE`, `BREAKS_BALANCE_ASSERTION`,
    /// `PERIOD_CLOSED` (023, with `closingDate`), or
    /// a refusal any write can get (`ACCOUNT_CLOSED`,
    /// `RESOURCE_LIMIT_EXCEEDED`, …).
    pub code: Option<String>,
    pub message: Option<String>,
    /// The entry's version now: the one this change made, or with
    /// `NOT_RESTORABLE` and `NOT_CURRENT` the one in the books (null: it was
    /// deleted). Null with any other refusal.
    #[graphql(name = "currentTxid")]
    pub current_transaction_identifier: Option<TransactionIdentifier>,
    /// True: this very change was made before, and nothing was written.
    pub already_existed: bool,
    /// With `BREAKS_BALANCE_ASSERTION`, the account of the `balance` it would
    /// break.
    pub assertion_account: Option<String>,
    /// With `BREAKS_BALANCE_ASSERTION`, that `balance`'s date.
    pub assertion_date: Option<DateScalar>,
    /// With `PERIOD_CLOSED` (023), the date the books are closed through.
    pub closing_date: Option<DateScalar>,
}

/// The most versions, and the most changes, one `entryHistory` lists.
const MAXIMUM_LISTED: usize = 100;

/// What became of an entry.
#[derive(SimpleObject, Debug, Clone)]
pub struct EntryHistory {
    /// The txid of its first version, the same through every edit.
    #[graphql(name = "entryId")]
    pub entry_identifier: TransactionIdentifier,
    /// Null: deleted.
    #[graphql(name = "currentTxid")]
    pub current_transaction_identifier: Option<TransactionIdentifier>,
    /// How many versions it has had.
    pub version_count: i32,
    /// Its versions, oldest first: the latest 100.
    pub versions: Vec<Transaction>,
    /// Who changed it, oldest first: the latest 100 changes.
    pub changes: Vec<EntryChange>,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Edited,
    Deleted,
    /// The deleted entry from the bank feed was booked again from the bank
    /// inbox (unit 4a): `to` is the version booked.
    PostedAgain,
    /// The entry was brought back (016, `restoreTransactions`): a deleted
    /// one as it was deleted, a voided one as it was before the void. `to` is
    /// the version that brought it back, `restores` the one it has again.
    Restored,
    /// The entry was voided (016, `voidTransactions`): `to` is the version at
    /// zero.
    Voided,
    /// The entry was entered by a batch (017, `changeTransactions`' `add`):
    /// `from` and `to` are both its first version. Only in a batch's
    /// `changes`: an entry's history starts at its first version.
    Added,
    /// A bank row was matched to the entry (018, `matchBankTransactions`):
    /// `to` is the version with the row's link, and a line that says which
    /// row it is (its `bank-row` key).
    Matched,
    /// A match was taken off the entry (018): `to` is the version without
    /// the row's link.
    Unmatched,
}

/// A change somebody made to an entry.
#[derive(SimpleObject, Debug, Clone)]
#[graphql(complex)]
pub struct EntryChange {
    pub kind: ChangeKind,
    /// The txid of the version it was made to.
    pub from: TransactionIdentifier,
    /// The txid of the version it made; null for a delete.
    pub to: Option<TransactionIdentifier>,
    /// With `RESTORED`, the txid of the earlier version brought back.
    pub restores: Option<TransactionIdentifier>,
    /// The batch that made it (016 unit 3, `changeTransactions`); null for a
    /// change made on its own.
    #[graphql(name = "batchId")]
    pub batch_identifier: Option<String>,
    /// The batch this change undoes (016 unit 4, `undoBatch`): it was made by
    /// the undo of that batch. Null for any other change.
    pub undoes_batch: Option<String>,
    /// The user id of who made it; null: a node's operator key.
    pub by: Option<String>,
    /// When, in UTC, by the clock of the server it was made on.
    pub at: String,
    /// False: another server changed the same version before the two had
    /// synced, and that change won.
    pub applied: bool,
}

#[ComplexObject]
impl EntryChange {
    /// The name of the person in `by`, as `Transaction.enteredByName`.
    async fn by_name(&self, context: &Context<'_>) -> Option<String> {
        name_of(context, self.by.as_ref()?).await
    }
}

/// A deleted entry.
#[derive(SimpleObject, Debug, Clone)]
pub struct DeletedEntry {
    /// The entry as it was when it was deleted.
    pub transaction: Transaction,
    /// The delete.
    pub change: EntryChange,
}

/// A page of `deletedEntries`.
#[derive(SimpleObject, Debug, Clone)]
pub struct DeletedEntriesPage {
    /// Deleted entries, before `limit` and `offset`.
    pub total: i32,
    pub entries: Vec<DeletedEntry>,
}

/// `entryHistory`.
pub(super) async fn entry_history(
    context: &Context<'_>,
    transaction_identifier: &str,
) -> Option<EntryHistory> {
    let with_postings = context
        .look_ahead()
        .field("versions")
        .field("postings")
        .exists();
    let service = context.data::<SharedLedger>().ok()?.read().await;
    let read_model = service.read_model();
    let history = read_model.history(transaction_identifier)?;
    let unlisted = history.versions.len().saturating_sub(MAXIMUM_LISTED);
    let versions = history.versions.iter().skip(unlisted);
    let versions = versions.filter_map(|version| {
        let version = read_model.transaction(version)?;
        Some(transaction_to_graphql(
            read_model,
            &version.transaction,
            version.transaction_identifier.clone(),
            with_postings,
        ))
    });
    let unlisted_changes = history.changes.len().saturating_sub(MAXIMUM_LISTED);
    let changes = history.changes.iter().skip(unlisted_changes);
    Some(EntryHistory {
        entry_identifier: TransactionIdentifier(history.entry.to_owned()),
        current_transaction_identifier: history
            .current
            .map(|current| TransactionIdentifier(current.to_owned())),
        version_count: i32::try_from(history.versions.len()).unwrap_or(i32::MAX),
        versions: versions.collect(),
        changes: changes.map(|change| shown(read_model, change)).collect(),
    })
}

/// `deletedEntries`.
pub(super) async fn deleted_entries(
    context: &Context<'_>,
    limit: i32,
    offset: i32,
) -> DeletedEntriesPage {
    let with_postings = context
        .look_ahead()
        .field("entries")
        .field("transaction")
        .field("postings")
        .exists();
    let Ok(ledger) = context.data::<SharedLedger>() else {
        return DeletedEntriesPage {
            total: 0,
            entries: Vec::new(),
        };
    };
    let service = ledger.read().await;
    let read_model = service.read_model();
    let deleted = read_model.deleted_entries();
    let page = deleted
        .iter()
        .skip(clamp_journal_offset(offset))
        .take(clamp_journal_limit(limit));
    DeletedEntriesPage {
        total: i32::try_from(deleted.len()).unwrap_or(i32::MAX),
        entries: page
            .map(|entry| DeletedEntry {
                transaction: Transaction {
                    deleted_version: true,
                    ..transaction_to_graphql(
                        read_model,
                        &entry.version.transaction,
                        entry.version.transaction_identifier.clone(),
                        with_postings,
                    )
                },
                change: shown(read_model, &entry.change),
            })
            .collect(),
    }
}

/// A change's kind as the API names it.
pub(super) fn kind_of(kind: ledger::corrections::ChangeKind) -> ChangeKind {
    match kind {
        ledger::corrections::ChangeKind::Edited => ChangeKind::Edited,
        ledger::corrections::ChangeKind::Deleted => ChangeKind::Deleted,
        ledger::corrections::ChangeKind::PostedAgain => ChangeKind::PostedAgain,
        ledger::corrections::ChangeKind::Restored => ChangeKind::Restored,
        ledger::corrections::ChangeKind::Voided => ChangeKind::Voided,
        ledger::corrections::ChangeKind::Added => ChangeKind::Added,
        ledger::corrections::ChangeKind::Matched => ChangeKind::Matched,
        ledger::corrections::ChangeKind::Unmatched => ChangeKind::Unmatched,
    }
}

/// Why a delete answers `BANK_NOT_CONNECTED`.
pub(super) const NOT_CONNECTED: &str =
    "This entry is from the bank feed, and no bank of this server maps its bank's account now, \
     so it couldn't go back to the bank inbox: map the account again, or delete it with \
     excludeFromInbox";

/// This server's Plaid service, and the bank accounts its banks map, when it
/// has any bank (014 unit 4a).
pub(super) async fn mapped_bank_accounts<'a>(
    context: &'a Context<'_>,
) -> Result<(
    Option<&'a Arc<crate::plaid::PlaidService>>,
    Option<super::bank_returns::BankAccounts>,
)> {
    let plaid = context.data::<Arc<crate::plaid::PlaidService>>().ok();
    let banks = match plaid {
        Some(plaid) => {
            let connections = plaid.connections().await;
            let connections = connections.map_err(super::plaid::failed)?;
            (!connections.is_empty()).then(|| super::bank_returns::bank_accounts(connections))
        }
        None => None,
    };
    Ok((plaid, banks))
}

/// One bank row of an entry to delete (018 unit 3: an entry between two
/// bank accounts has a row on each).
pub(super) struct RowStanding {
    /// Its id in the bank inbox.
    pub identifier: String,
    /// A statement's (017 unit 5b), which needs no bank connected: it goes
    /// back among the statements' rows of the server that has them. Else a
    /// bank feed's.
    pub statement: bool,
    /// The bank withdrew it (unit 4b).
    pub withdrawn: bool,
}

/// What the bank's side says of an entry to delete.
pub(super) struct BankStanding {
    /// A bank feed's row of it couldn't go back to the bank inbox: this
    /// server has banks and none maps the row's account, the bank didn't
    /// withdraw it, and the delete doesn't exclude it.
    pub not_connected: bool,
    /// Its bank rows, in the order of its links.
    pub rows: Vec<RowStanding>,
}

/// Where the entry `item` deletes stands with this server's banks: `banks`
/// the accounts they map, none on a server with no bank; `bank_changes` what
/// the bank did to booked transactions.
pub(super) fn bank_standing(
    read_model: &ReadModel,
    banks: Option<&super::bank_returns::BankAccounts>,
    bank_changes: Option<&crate::bank_inbox::BankChanges>,
    item: &DeleteInput,
) -> BankStanding {
    use ledger::corrections::{bank_lines, BANK_LINK_PREFIX, STATEMENT_LINK_PREFIX};
    let identifier = item.transaction_identifier.0.as_str();
    let current = read_model.current_version(identifier) == Some(identifier);
    let entry = read_model
        .transaction(identifier)
        .map(|indexed| &indexed.transaction);
    let mut rows = Vec::new();
    let mut nowhere_to_go = false;
    // Each bank's line by the books' one rule (018): its account is what a
    // bank must map for a bank feed's row to go back.
    for line in entry.map(bank_lines).unwrap_or_default() {
        let statement = line.link.strip_prefix(STATEMENT_LINK_PREFIX);
        let of_the_feed = line.link.strip_prefix(BANK_LINK_PREFIX);
        let row = statement.or(of_the_feed).unwrap_or(line.link);
        let withdrawn = of_the_feed.is_some_and(|row| {
            let change = bank_changes.and_then(|changes| changes.get(row));
            change.is_some_and(|change| change.transaction.is_none())
        });
        let account = entry.and_then(|entry| entry.postings.get(line.place));
        let mapped = account.is_some_and(|line| {
            banks.is_some_and(|banks| banks.contains_key(line.account.as_str()))
        });
        if statement.is_none() && !withdrawn && banks.is_some() && !mapped {
            nowhere_to_go = true;
        }
        rows.push(RowStanding {
            identifier: row.to_owned(),
            statement: statement.is_some(),
            withdrawn,
        });
    }
    BankStanding {
        not_connected: current && !item.exclude_from_inbox && nowhere_to_go,
        rows,
    }
}

/// `change` as the API shows it.
pub(super) fn shown(read_model: &ReadModel, change: &Change<'_>) -> EntryChange {
    let identifier = |identifier: &str| TransactionIdentifier(identifier.to_owned());
    let by = read_model.transaction(change.record).and_then(|record| {
        let metadata = &record.transaction.metadata;
        metadata.get(ledger::access_record::ENTERED_BY).cloned()
    });
    EntryChange {
        kind: kind_of(change.kind),
        from: identifier(change.from),
        to: change.to.map(identifier),
        restores: change.restores.map(identifier),
        batch_identifier: change.batch.map(str::to_owned),
        undoes_batch: change.undoes.map(str::to_owned),
        by,
        at: change.at.to_owned(),
        applied: change.applied,
    }
}

/// `editTransaction`.
pub(super) async fn edit_transaction(
    context: &Context<'_>,
    transaction_identifier: TransactionIdentifier,
    input: inputs::TransactionInput,
) -> Result<AppendedTransaction> {
    let (input, own) = entry_from(input)?;
    let (outcome, edited) = change(context, None, None, |service, writer| {
        let outcome =
            service.edit_transaction_staged(&transaction_identifier.0, input, own, writer)?;
        let written = outcome.written.clone();
        let edited = transaction(service, &outcome.transaction_identifier);
        Ok(((outcome, edited), written))
    })
    .await?;
    Ok(AppendedTransaction {
        transaction: edited.ok_or_else(|| {
            async_graphql::Error::new("Entry changed but not found")
                .extend_with(|_, extension| extension.set("code", "INTERNAL"))
        })?,
        already_existed: outcome.written.is_empty(),
    })
}

/// Book `input`, with `own`, as the next version of the deleted entry from
/// the bank feed that `transaction_identifier` is a version of (unit 4a), as
/// `appendTransaction` answers.
pub(super) async fn post_again(
    context: &Context<'_>,
    transaction_identifier: &str,
    input: ledger::service::TransactionInput,
    own: ledger::service::EntryMetadata,
) -> Result<AppendedTransaction> {
    let (outcome, posted) = change(context, None, None, |service, writer| {
        let outcome = service.post_again_staged(transaction_identifier, input, own, writer)?;
        let written = outcome.written.clone();
        let posted = transaction(service, &outcome.transaction_identifier);
        Ok(((outcome, posted), written))
    })
    .await?;
    Ok(AppendedTransaction {
        transaction: posted.ok_or_else(|| {
            async_graphql::Error::new("Entry posted but not found")
                .extend_with(|_, extension| extension.set("code", "INTERNAL"))
        })?,
        already_existed: outcome.written.is_empty(),
    })
}

/// `deleteTransactions`.
pub(super) async fn delete_transactions(
    context: &Context<'_>,
    items: Vec<DeleteInput>,
) -> Result<Vec<TransactionDeletion>> {
    if items.len() > MAXIMUM_DELETIONS {
        return Err(service_error_to_graphql(ServiceError::InvalidInput {
            message: format!(
                "at most {MAXIMUM_DELETIONS} entries a call; this one has {}",
                items.len()
            ),
        }));
    }
    let (plaid, banks) = mapped_bank_accounts(context).await?;
    let (outcomes, standings) = change(context, None, None, |service, writer| {
        let read_model = service.read_model();
        // What the bank withdrew of the books' entries (unit 4b), read as
        // late as can be.
        let bank_changes = plaid.map(|plaid| plaid.bank_changes());
        let standings: Vec<BankStanding> = items
            .iter()
            .map(|item| bank_standing(read_model, banks.as_ref(), bank_changes.as_deref(), item))
            .collect();
        let deletions: Vec<Deletion<'_>> = items
            .iter()
            .zip(&standings)
            .filter(|(_, standing)| !standing.not_connected)
            .map(|(item, _)| Deletion {
                identifier: item.transaction_identifier.0.as_str(),
                excluded_from_inbox: item.exclude_from_inbox,
            })
            .collect();
        let mut staged = service
            .delete_transactions_staged(&deletions, writer)
            .into_iter();
        let mut outcomes: Vec<Option<Result<String, ServiceError>>> = Vec::new();
        for standing in &standings {
            outcomes.push(if standing.not_connected {
                None
            } else {
                staged.next()
            });
        }
        let written = outcomes.iter().flatten().flatten().cloned().collect();
        Ok(((outcomes, standings), written))
    })
    .await?;
    // The rows of the entries deleted, each back in the inbox of the server
    // that has it. An entry may have several (018 unit 3).
    let deleted = outcomes.iter().zip(&standings);
    let deleted = deleted.filter(|(outcome, _)| matches!(outcome, Some(Ok(_))));
    let rows: Vec<&RowStanding> = deleted.flat_map(|(_, standing)| &standing.rows).collect();
    // 017 unit 5b: a statement's row goes back among the statements' rows of
    // the server that has them. Which of them this server now holds, waiting
    // or ignored.
    let mut back_here = std::collections::HashSet::new();
    if rows.iter().any(|row| row.statement) {
        match super::statements::open_statements(context).await {
            Ok(open) => {
                let statements = rows.iter().filter(|row| row.statement);
                let held = statements.filter(|row| open.inbox.contents().holds(&row.identifier));
                back_here.extend(held.map(|row| row.identifier.clone()));
            }
            Err(error) => {
                tracing::warn!(error = %error.message, "the statements' rows could not be read after a delete");
            }
        }
    }
    if let (Some(plaid), true) = (plaid, rows.iter().any(|row| !row.statement)) {
        super::bank_returns::put_back_deleted_now(plaid, super::plaid::ledger(context)?).await;
    }
    let deletions = items.iter().zip(outcomes).zip(&standings);
    let deletions = deletions.map(|((item, outcome), standing)| {
        let Some(outcome) = outcome else {
            return TransactionDeletion {
                transaction_identifier: item.transaction_identifier.clone(),
                ok: false,
                code: Some("BANK_NOT_CONNECTED".to_owned()),
                message: Some(NOT_CONNECTED.to_owned()),
                current_transaction_identifier: None,
                bank_outcome: None,
                bank_outcomes: Vec::new(),
                assertion_account: None,
                assertion_date: None,
                closing_date: None,
            };
        };
        let refusal = outcome.err();
        let excluded = item.exclude_from_inbox;
        let went = |row: &RowStanding| match (row.statement, row.withdrawn) {
            (false, true) => BankOutcome::RemovedByBank,
            // A statement's: where its row is, if this server has it.
            (true, _) => match (back_here.contains(&row.identifier), excluded) {
                (false, _) => BankOutcome::WaitingForBankServer,
                (true, true) => BankOutcome::Excluded,
                (true, false) => BankOutcome::InInbox,
            },
            (false, false) if excluded => BankOutcome::Excluded,
            (false, false) if banks.is_some() => BankOutcome::InInbox,
            (false, false) => BankOutcome::WaitingForBankServer,
        };
        let rows = standing.rows.iter().filter(|_| refusal.is_none());
        let bank_outcomes: Vec<BankRowOutcome> = rows
            .map(|row| BankRowOutcome {
                transaction_identifier: row.identifier.clone(),
                outcome: went(row),
            })
            .collect();
        // Of several rows, the one that leaves most to do.
        let left_to_do = |outcome: &BankOutcome| match outcome {
            BankOutcome::WaitingForBankServer => 3,
            BankOutcome::InInbox => 2,
            BankOutcome::Excluded => 1,
            BankOutcome::RemovedByBank => 0,
        };
        let outcomes = bank_outcomes.iter().map(|row| row.outcome);
        let bank_outcome = outcomes.max_by_key(left_to_do);
        let assertion = match &refusal {
            Some(ServiceError::BreaksBalanceAssertion { account, date }) => {
                Some((account.clone(), DateScalar(*date)))
            }
            _ => None,
        };
        let (assertion_account, assertion_date) = assertion.unzip();
        let closing_date = super::closing::closing_date_of(refusal.as_ref());
        TransactionDeletion {
            transaction_identifier: item.transaction_identifier.clone(),
            ok: refusal.is_none(),
            code: refusal.as_ref().map(|error| error.error_code().to_owned()),
            message: refusal.as_ref().map(ToString::to_string),
            current_transaction_identifier: match refusal {
                Some(ServiceError::NotCurrent { current }) => current.map(TransactionIdentifier),
                _ => None,
            },
            bank_outcome,
            bank_outcomes,
            assertion_account,
            assertion_date,
            closing_date,
        }
    });
    Ok(deletions.collect())
}

/// `restoreTransactions`.
pub(super) async fn restore_transactions(
    context: &Context<'_>,
    identifiers: Vec<TransactionIdentifier>,
) -> Result<Vec<TransactionChangeResult>> {
    if identifiers.len() > MAXIMUM_DELETIONS {
        return Err(service_error_to_graphql(ServiceError::InvalidInput {
            message: format!(
                "at most {MAXIMUM_DELETIONS} entries a call; this one has {}",
                identifiers.len()
            ),
        }));
    }
    let (outcomes, from_the_bank) = change(context, None, None, |service, writer| {
        let sent: Vec<&str> = identifiers
            .iter()
            .map(|identifier| identifier.0.as_str())
            .collect();
        let outcomes = service.restore_transactions_staged(&sent, writer);
        let restored = outcomes.iter().flatten();
        let written: Vec<String> = restored
            .flat_map(|outcome| outcome.written.iter().cloned())
            .collect();
        let read_model = service.read_model();
        let from_the_bank = written.iter().any(|identifier| {
            let record = read_model.transaction(identifier);
            record.is_some_and(|record| is_from_the_bank_feed(&record.transaction))
        });
        Ok(((outcomes, from_the_bank), written))
    })
    .await?;
    // Its bank transaction leaves this server's bank inbox, if it has one.
    let plaid = context.data::<Arc<crate::plaid::PlaidService>>().ok();
    if let (Some(plaid), true) = (plaid, from_the_bank) {
        super::bank_returns::put_back_deleted_now(plaid, super::plaid::ledger(context)?).await;
    }
    let results = identifiers.into_iter().zip(outcomes);
    Ok(results
        .map(|(identifier, outcome)| change_result(identifier, outcome))
        .collect())
}

/// `voidTransactions`.
pub(super) async fn void_transactions(
    context: &Context<'_>,
    identifiers: Vec<TransactionIdentifier>,
) -> Result<Vec<TransactionChangeResult>> {
    if identifiers.len() > MAXIMUM_DELETIONS {
        return Err(service_error_to_graphql(ServiceError::InvalidInput {
            message: format!(
                "at most {MAXIMUM_DELETIONS} entries a call; this one has {}",
                identifiers.len()
            ),
        }));
    }
    let outcomes = change(context, None, None, |service, writer| {
        let sent: Vec<&str> = identifiers
            .iter()
            .map(|identifier| identifier.0.as_str())
            .collect();
        let outcomes = service.void_transactions_staged(&sent, writer);
        let voided = outcomes.iter().flatten();
        let written: Vec<String> = voided
            .flat_map(|outcome| outcome.written.iter().cloned())
            .collect();
        Ok((outcomes, written))
    })
    .await?;
    let results = identifiers.into_iter().zip(outcomes);
    Ok(results
        .map(|(identifier, outcome)| change_result(identifier, outcome))
        .collect())
}

/// What became of the entry sent as `identifier`.
fn change_result(
    identifier: TransactionIdentifier,
    outcome: Result<ledger::service::EditOutcome, ServiceError>,
) -> TransactionChangeResult {
    let (made, refusal) = match outcome {
        Ok(made) => (Some(made), None),
        Err(refusal) => (None, Some(refusal)),
    };
    let assertion = match &refusal {
        Some(ServiceError::BreaksBalanceAssertion { account, date }) => {
            Some((account.clone(), DateScalar(*date)))
        }
        _ => None,
    };
    let (assertion_account, assertion_date) = assertion.unzip();
    let closing_date = super::closing::closing_date_of(refusal.as_ref());
    TransactionChangeResult {
        transaction_identifier: identifier,
        ok: refusal.is_none(),
        code: refusal.as_ref().map(|error| error.error_code().to_owned()),
        message: refusal.as_ref().map(ToString::to_string),
        already_existed: made.as_ref().is_some_and(|made| made.written.is_empty()),
        current_transaction_identifier: match (made, refusal) {
            (Some(made), _) => Some(TransactionIdentifier(made.transaction_identifier)),
            (None, Some(ServiceError::NotRestorable { current })) => {
                Some(TransactionIdentifier(current))
            }
            (None, Some(ServiceError::NotCurrent { current })) => {
                current.map(TransactionIdentifier)
            }
            _ => None,
        },
        assertion_account,
        assertion_date,
        closing_date,
    }
}

fn transaction(service: &LedgerService, identifier: &str) -> Option<Transaction> {
    match service.get_directive(identifier)? {
        Directive::Transaction(transaction) => Some(transaction_to_graphql(
            service.read_model(),
            transaction,
            identifier.to_owned(),
            true,
        )),
        _ => None,
    }
}

/// `appendTransaction`'s write path for a change to entries: `stage` it in
/// memory and answer with the records it wrote, then one commit for them all,
/// and only then tell subscribers and peers, in order.
pub(super) async fn change<T>(
    context: &Context<'_>,
    batch: Option<&str>,
    undoes: Option<&str>,
    stage: impl FnOnce(&mut LedgerService, ChangeWriter<'_>) -> Result<(T, Vec<String>), ServiceError>,
) -> Result<T> {
    let ledger = context.data::<SharedLedger>().map_err(|_| {
        async_graphql::Error::new("Ledger service not initialized")
            .extend_with(|_, extension| extension.set("code", "INTERNAL"))
    })?;
    let permit = acquire_write_permit(ledger).await;
    let mut service = ledger.write().await;
    let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();
    let entered_by = entered_by(context);
    let corrected_at = now_in_utc();
    let (answer, written) = {
        let mut fits = room_for_changes(&service);
        let writer = ChangeWriter {
            entered_by: entered_by.as_deref(),
            corrected_at: &corrected_at,
            fits: &mut fits,
            sign: &|identifier, parents, lamport| {
                signer.as_ref()?.sign(&SignableMessage {
                    content_identifier: identifier,
                    is_transaction: true,
                    parents,
                    lamport,
                })
            },
            batch,
            undoes,
        };
        stage(&mut service, writer).map_err(service_error_to_graphql)?
    };
    // With nothing written too: a change staged before whose commit was
    // refused is not durable yet, and its retry must not say it is.
    let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
        .await
        .map_err(service_error_to_graphql)?;
    let records: Vec<(Option<Transaction>, Option<Directive>)> = written
        .iter()
        .map(|identifier| {
            let record = service.get_directive(identifier).cloned();
            (transaction(&service, identifier), record)
        })
        .collect();
    drop(service);
    commit_pending(ledger, pending, permit)
        .await
        .map_err(service_error_to_graphql)?;
    // Every subscriber first: sending to peers may wait.
    let (shown, records): (Vec<_>, Vec<_>) = records.into_iter().unzip();
    if let Ok(broadcast) = context.data::<TransactionBroadcast>() {
        for shown in shown.into_iter().flatten() {
            broadcast.publish(shown);
        }
    }
    for record in records {
        gossip_after_unlock(context, record).await;
    }
    Ok(answer)
}
