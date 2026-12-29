//! Several changes to entries as one batch, all or none
//! (`docs/build-log/016-void-restore-batches`, unit 3).

use async_graphql::{ComplexObject, Context, InputObject, OneofObject, Result, SimpleObject};
use ledger::read_model::ReadModel;
use ledger::service::{BatchRefusal, BatchedChange, Deletion, LedgerService, ServiceError};
use ledger::validate::ValidationError;

use super::bank_inbox::AccountOpening;
use super::corrections::{
    bank_standing, change, kind_of, mapped_bank_accounts, ChangeKind, DeleteInput, NOT_CONNECTED,
};
use super::mutation::{entry_from, service_error_to_graphql};
use super::query::{clamp_journal_limit, clamp_journal_offset};
use super::scalars::{DateScalar, TransactionIdentifier};
use super::types::name_of;
use super::{inputs, SharedLedger};

/// The most changes one `changeTransactions` makes.
const MAXIMUM_CHANGES: usize = 100;

/// An edit of a batch: as `editTransaction`'s arguments.
#[derive(InputObject, Debug, Clone)]
pub struct EditInput {
    /// The entry's current version.
    #[graphql(name = "txid")]
    pub transaction_identifier: TransactionIdentifier,
    /// The whole entry as it should be.
    pub input: inputs::TransactionInput,
}

/// One change of a `changeTransactions`: exactly one of the five.
#[derive(OneofObject, Debug, Clone)]
pub enum TransactionChange {
    /// As `editTransaction`.
    Edit(EditInput),
    /// As `voidTransactions`: the txid of the entry's current version.
    Void(TransactionIdentifier),
    /// As `deleteTransactions`.
    Delete(DeleteInput),
    /// As `restoreTransactions`: a deleted entry by the txid of any of its
    /// versions, a voided one by its current version.
    Restore(TransactionIdentifier),
    /// A new entry (017), as `appendTransaction` takes one. One the books
    /// already have is passed over (`passedOver`): the same date, payee,
    /// narration and lines (accounts, amounts, costs and prices), whatever its
    /// flag, tags, links and keys, and whoever entered it. An entry edited
    /// since still counts by what it was; a deleted one doesn't. They are
    /// counted: of two new entries alike, into books that have one, one is
    /// entered. An entry that is the same transaction as one another change
    /// of the batch names is refused (`INVALID_INPUT`).
    Add(inputs::TransactionInput),
}

/// A change that keeps a `changeTransactions` from being made.
#[derive(SimpleObject, Debug, Clone)]
pub struct RefusedChange {
    /// Its place in `changes`, from 0. Null: no one change is refused, but
    /// what they come to together (a balance assertion, the room left); and
    /// always null for `undoBatch`, which names the entry in `txid`.
    pub place: Option<i32>,
    /// The txid it names; null with no place, and for a new entry (`add`).
    /// For `undoBatch`, the entry's id (`entryId`).
    #[graphql(name = "txid")]
    pub transaction_identifier: Option<TransactionIdentifier>,
    /// As the call for that change alone would refuse it: `NOT_CURRENT`,
    /// `NO_SUCH_TRANSACTION`, `VOIDED`, `NOT_VOIDABLE`, `NOT_RESTORABLE`,
    /// `BANK_LINE_CHANGED`, `BANK_NOT_CONNECTED`, `TOTAL_PRICE`,
    /// `ACCOUNT_NOT_OPEN`, …; `INVALID_INPUT` for an entry named twice;
    /// `PERIOD_CLOSED` (023, with `closingDate`); and
    /// with no place `BREAKS_BALANCE_ASSERTION`, or what the ledger's limits
    /// answer (`RESOURCE_LIMIT_EXCEEDED`, …). A refusal with no place is said
    /// only once no single change is refused.
    pub code: String,
    pub message: String,
    /// With `NOT_CURRENT` and `NOT_RESTORABLE`, the entry's version now; null
    /// if it was deleted.
    #[graphql(name = "currentTxid")]
    pub current_transaction_identifier: Option<TransactionIdentifier>,
    /// With `BREAKS_BALANCE_ASSERTION`, the account of the `balance` the
    /// batch would break.
    pub assertion_account: Option<String>,
    /// With `BREAKS_BALANCE_ASSERTION`, that `balance`'s date.
    pub assertion_date: Option<DateScalar>,
    /// With `PERIOD_CLOSED` (023), the date the books are closed through.
    pub closing_date: Option<DateScalar>,
    /// With `ACCOUNT_NOT_OPEN` on an edit, each account of the entry not open
    /// on its date, as `classifyBankTransactions` gives them.
    pub not_open: Vec<AccountOpening>,
}

/// What a `changeTransactions` did.
#[derive(SimpleObject, Debug, Clone)]
pub struct BatchOutcome {
    /// The batch made. Null: nothing was changed, because a change was
    /// refused (`refused`), or because every change was passed over.
    pub batch: Option<TransactionBatch>,
    /// Every change refused, by place. With any, nothing was changed.
    pub refused: Vec<RefusedChange>,
    /// True: a retry. These changes were made before, from the txids sent,
    /// by one batch, and they are all it made: `batch` is that batch, and
    /// nothing was written. For `undoBatch`: nothing is left to undo, and
    /// `batch` is the undo made before.
    pub already_existed: bool,
    /// The places in `changes` of those passed over, with nothing refused:
    /// an edit to what the entry is, a change made already, a new entry the
    /// books have. Empty for `undoBatch`.
    pub passed_over: Vec<i32>,
}

/// One change a batch made to an entry.
#[derive(SimpleObject, Debug, Clone)]
pub struct BatchChange {
    /// The entry, as `Transaction.entryId`.
    #[graphql(name = "entryId")]
    pub entry_identifier: TransactionIdentifier,
    pub kind: ChangeKind,
    /// The version it was made to; for `ADDED`, the entry's first version.
    pub from: TransactionIdentifier,
    /// The version it made; null for a delete.
    pub to: Option<TransactionIdentifier>,
    /// False: another server changed the same version before the two had
    /// synced, and that change won, as `EntryChange.applied`.
    pub applied: bool,
    /// Whether `undoBatch` would put the entry back (016 unit 4): it is still
    /// as this change left it. False once anyone changed it since, the
    /// batch's own undo included.
    pub can_undo: bool,
}

/// Several changes made as one (016 unit 3): the records that say they are
/// of it, as this server holds them.
#[derive(SimpleObject, Debug, Clone)]
#[graphql(complex)]
pub struct TransactionBatch {
    /// 32 lowercase hex digits, the same on every server.
    #[graphql(name = "id")]
    pub identifier: String,
    /// The user id of who made it; null: a node's operator key.
    pub by: Option<String>,
    /// When, in UTC, by the clock of the server it was made on.
    pub at: String,
    /// How many changes it made, as held here: on another server, fewer
    /// until all its records have arrived.
    pub change_count: i32,
    /// Its changes, in the journal's order: the latest 100.
    pub changes: Vec<BatchChange>,
    /// How many of its changes `undoBatch` would put back now (016 unit 4):
    /// 0 once it is undone, or once every entry was changed since.
    pub undoable: i32,
    /// The batch this one undoes, if it is an undo (`undoBatch`).
    pub undoes: Option<String>,
    /// The latest batch that undoes this one and was not undone in its turn;
    /// null: not undone. After an undo is undone, this is null again and the
    /// batch's changes are in force, made by that last batch: to take them
    /// back, undo it (the batch whose `undoes` is the undo), not this one.
    pub undone_by: Option<String>,
}

#[ComplexObject]
impl TransactionBatch {
    /// The name of the person in `by`, as `Transaction.enteredByName`.
    async fn by_name(&self, context: &Context<'_>) -> Option<String> {
        name_of(context, self.by.as_ref()?).await
    }
}

/// A page of `transactionBatches`.
#[derive(SimpleObject, Debug, Clone)]
pub struct TransactionBatchPage {
    /// Batches, before `limit` and `offset`.
    pub total: i32,
    pub batches: Vec<TransactionBatch>,
}

/// The batch `identifier` as the API shows it.
fn shown(read_model: &ReadModel, identifier: &str) -> Option<TransactionBatch> {
    let batch = read_model.batch(identifier)?;
    let first = read_model.transaction(batch.first);
    let by = first.and_then(|record| {
        let metadata = &record.transaction.metadata;
        metadata.get(ledger::access_record::ENTERED_BY).cloned()
    });
    let version = |version: &str| TransactionIdentifier(version.to_owned());
    let unlisted = batch.changes.len().saturating_sub(MAXIMUM_CHANGES);
    let changes = batch.changes.iter().skip(unlisted);
    let undoable = batch.changes.iter();
    let undoable = undoable.filter(|change| read_model.is_as_left_by(change));
    Some(TransactionBatch {
        identifier: identifier.to_owned(),
        by,
        at: batch.at.to_owned(),
        change_count: i32::try_from(batch.changes.len()).unwrap_or(i32::MAX),
        undoable: i32::try_from(undoable.count()).unwrap_or(i32::MAX),
        undoes: batch.undoes.map(str::to_owned),
        undone_by: read_model
            .standing_undos(identifier)
            .first()
            .map(|undo| (*undo).to_owned()),
        changes: changes
            .map(|change| BatchChange {
                entry_identifier: version(read_model.entry_identifier(change.from)),
                kind: kind_of(change.kind),
                from: version(change.from),
                to: change.to.map(version),
                applied: change.applied,
                can_undo: read_model.is_as_left_by(change),
            })
            .collect(),
    })
}

/// `transactionBatch`.
pub(super) async fn transaction_batch(
    context: &Context<'_>,
    identifier: &str,
) -> Option<TransactionBatch> {
    let service = context.data::<SharedLedger>().ok()?.read().await;
    shown(service.read_model(), identifier)
}

/// `transactionBatches`.
pub(super) async fn transaction_batches(
    context: &Context<'_>,
    limit: i32,
    offset: i32,
) -> TransactionBatchPage {
    let Ok(ledger) = context.data::<SharedLedger>() else {
        return TransactionBatchPage {
            total: 0,
            batches: Vec::new(),
        };
    };
    let service = ledger.read().await;
    let read_model = service.read_model();
    let batches = read_model.batches();
    let page = batches
        .iter()
        .skip(clamp_journal_offset(offset))
        .take(clamp_journal_limit(limit).min(MAXIMUM_CHANGES));
    TransactionBatchPage {
        total: i32::try_from(batches.len()).unwrap_or(i32::MAX),
        batches: page
            .filter_map(|(identifier, _)| shown(read_model, identifier))
            .collect(),
    }
}

/// A change as sent, made ready before the books are locked.
enum Prepared {
    Edit {
        input: ledger::service::TransactionInput,
        own: ledger::service::EntryMetadata,
    },
    Void,
    Delete(DeleteInput),
    Restore,
    Add {
        input: ledger::service::TransactionInput,
        own: ledger::service::EntryMetadata,
    },
}

/// What a refusal says of an edit: its date and accounts, for `notOpen`.
pub(super) type Dated = Option<(chrono::NaiveDate, Vec<String>)>;

/// `changeTransactions`.
pub(super) async fn change_transactions(
    context: &Context<'_>,
    changes: Vec<TransactionChange>,
) -> Result<BatchOutcome> {
    if changes.len() > MAXIMUM_CHANGES {
        return Err(service_error_to_graphql(ServiceError::InvalidInput {
            message: format!(
                "at most {MAXIMUM_CHANGES} changes a call; this one has {}",
                changes.len()
            ),
        }));
    }
    // Each change's txid and what it is; one whose entry is not well formed
    // is refused here, in its place.
    let mut identifiers = Vec::with_capacity(changes.len());
    let mut prepared: Vec<std::result::Result<Prepared, RefusedChange>> = Vec::new();
    let mut dated: Vec<Dated> = Vec::new();
    for (place, change) in changes.into_iter().enumerate() {
        let (identifier, ready, entry) = match change {
            TransactionChange::Void(identifier) => (identifier, Ok(Prepared::Void), None),
            TransactionChange::Restore(identifier) => (identifier, Ok(Prepared::Restore), None),
            TransactionChange::Delete(item) => {
                let identifier = item.transaction_identifier.clone();
                (identifier, Ok(Prepared::Delete(item)), None)
            }
            TransactionChange::Edit(edit) => {
                let accounts = edit.input.postings.iter();
                let accounts = accounts.map(|line| line.account.clone()).collect();
                let entry = Some((edit.input.date.0, accounts));
                let identifier = edit.transaction_identifier;
                match entry_from(edit.input) {
                    Ok((input, own)) => (identifier, Ok(Prepared::Edit { input, own }), entry),
                    Err(error) => {
                        let refused = malformed(place, &identifier, &error);
                        (identifier, Err(refused), entry)
                    }
                }
            }
            // A new entry names no txid.
            TransactionChange::Add(input) => {
                let accounts = input.postings.iter();
                let accounts = accounts.map(|line| line.account.clone()).collect();
                let entry = Some((input.date.0, accounts));
                let identifier = TransactionIdentifier(String::new());
                match entry_from(input) {
                    Ok((input, own)) => (identifier, Ok(Prepared::Add { input, own }), entry),
                    Err(error) => {
                        let refused = malformed(place, &identifier, &error);
                        (identifier, Err(refused), entry)
                    }
                }
            }
        };
        identifiers.push(identifier.0);
        prepared.push(ready);
        dated.push(entry);
    }
    // The banks are asked only for a batch with a delete, as an edit alone
    // never asks them.
    let deletes = prepared
        .iter()
        .any(|change| matches!(change, Ok(Prepared::Delete(_))));
    let (plaid, banks) = if deletes {
        mapped_bank_accounts(context).await?
    } else {
        let plaid = context.data::<std::sync::Arc<crate::plaid::PlaidService>>();
        (plaid.ok(), None)
    };
    let touches_the_inbox = prepared
        .iter()
        .any(|change| matches!(change, Ok(Prepared::Delete(_) | Prepared::Restore)));
    let batch = crate::access_list::new_record_nonce();
    let outcome = change(context, Some(&batch), None, |service, writer| {
        // A delete the bank's side refuses (014 unit 4a), as on its own.
        let bank_changes = plaid.map(|plaid| plaid.bank_changes());
        for (place, change) in prepared.iter_mut().enumerate() {
            let Ok(Prepared::Delete(item)) = change else {
                continue;
            };
            let read_model = service.read_model();
            let standing = bank_standing(read_model, banks.as_ref(), bank_changes.as_deref(), item);
            if standing.not_connected {
                *change = Err(RefusedChange {
                    code: "BANK_NOT_CONNECTED".to_owned(),
                    message: NOT_CONNECTED.to_owned(),
                    ..refused_at(place, &identifiers[place])
                });
            }
        }
        // The changes still to judge, each with its place as sent.
        let mut places = Vec::new();
        let mut refused = Vec::new();
        let mut batched = Vec::new();
        for (place, change) in prepared.into_iter().enumerate() {
            let identifier = identifiers[place].as_str();
            let change = match change {
                Err(refusal) => {
                    refused.push(refusal);
                    continue;
                }
                Ok(Prepared::Edit { input, own }) => BatchedChange::Edit {
                    identifier,
                    input,
                    own,
                },
                Ok(Prepared::Add { input, own }) => BatchedChange::Add { input, own },
                Ok(Prepared::Void) => BatchedChange::Void(identifier),
                Ok(Prepared::Restore) => BatchedChange::Restore(identifier),
                Ok(Prepared::Delete(item)) => BatchedChange::Delete(Deletion {
                    identifier,
                    excluded_from_inbox: item.exclude_from_inbox,
                }),
            };
            places.push(place);
            batched.push(change);
        }
        let says = |service: &LedgerService, refusals: Vec<BatchRefusal>| {
            let refusals = refusals.into_iter();
            let said = refusals.map(|refusal| {
                let place = refusal.place.map(|place| places[place]);
                said(service, place, &identifiers, &dated, refusal.error)
            });
            said.collect::<Vec<RefusedChange>>()
        };
        if !refused.is_empty() {
            // Refused already: the rest are judged, and nothing is staged.
            let others = service.refusals_of_a_batch(batched, writer)?;
            refused.extend(says(service, others));
            refused.sort_by_key(|refusal| refusal.place.unwrap_or(i32::MAX));
            let outcome = BatchOutcome {
                batch: None,
                refused,
                already_existed: false,
                passed_over: Vec::new(),
            };
            return Ok((outcome, Vec::new()));
        }
        let made = service.change_transactions_staged(batched, writer)?;
        let written = made.written.clone();
        let read_model = service.read_model();
        let outcome = BatchOutcome {
            batch: match &made.made_before {
                Some(before) => shown(read_model, before),
                None if written.is_empty() => None,
                None => shown(read_model, &batch),
            },
            already_existed: made.made_before.is_some(),
            passed_over: made
                .passed_over
                .iter()
                .filter_map(|&place| i32::try_from(places[place]).ok())
                .collect(),
            refused: says(service, made.refused),
        };
        Ok((outcome, written))
    })
    .await?;
    // What a delete puts back in this server's bank inbox, and what a restore
    // takes out of it.
    if let (Some(plaid), true) = (plaid, touches_the_inbox && outcome.batch.is_some()) {
        super::bank_returns::put_back_deleted_now(plaid, super::plaid::ledger(context)?).await;
    }
    Ok(outcome)
}

/// `undoBatch`.
pub(super) async fn undo_batch(context: &Context<'_>, undone: String) -> Result<BatchOutcome> {
    // The banks are asked only for an undo that would delete: the undo of a
    // restore of a deleted entry.
    let deletes = {
        let ledger = context.data::<SharedLedger>();
        let service =
            ledger.map_err(|_| async_graphql::Error::new("Ledger service not initialized"))?;
        let service = service.read().await;
        let made = service.read_model().batch(&undone);
        let mut changes = made.iter().flat_map(|made| made.changes.iter());
        changes.any(|change| change.to == Some(change.record))
    };
    let (plaid, banks) = if deletes {
        mapped_bank_accounts(context).await?
    } else {
        let plaid = context.data::<std::sync::Arc<crate::plaid::PlaidService>>();
        (plaid.ok(), None)
    };
    let batch = crate::access_list::new_record_nonce();
    let outcome = change(context, Some(&batch), Some(&undone), |service, writer| {
        // A delete the undo would make follows the bank as one on its own.
        let bank_changes = plaid.map(|plaid| plaid.bank_changes());
        let banks = banks.as_ref();
        let may_delete = |read_model: &ReadModel, identifier: &str, excluded: bool| {
            let item = DeleteInput {
                transaction_identifier: TransactionIdentifier(identifier.to_owned()),
                exclude_from_inbox: excluded,
            };
            !bank_standing(read_model, banks, bank_changes.as_deref(), &item).not_connected
        };
        // Judged on a copy of what the bank's side needs: the books are
        // borrowed for the undo itself.
        let asked: Vec<(String, bool, bool)> = {
            let read_model = service.read_model();
            let made = read_model.batch(&undone);
            let restores = made.iter().flat_map(|made| made.changes.iter());
            restores
                .filter_map(|change| change.to.filter(|made| *made == change.record))
                .flat_map(|made| {
                    [true, false].map(|excluded| {
                        (
                            made.to_owned(),
                            excluded,
                            may_delete(read_model, made, excluded),
                        )
                    })
                })
                .collect()
        };
        let allowed = |identifier: &str, excluded: bool| {
            let known = asked
                .iter()
                .find(|(asked, with, _)| asked == identifier && *with == excluded);
            known.is_none_or(|(_, _, may)| *may)
        };
        let made = service.undo_batch_staged(&undone, &allowed, writer)?;
        let written = made.outcome.written.clone();
        let read_model = service.read_model();
        // With nothing left to undo, the undo made before is answered again:
        // one that stands. If every undo of the batch was undone in its
        // turn, the batch's changes are in force again, and it isn't undone.
        let standing = read_model.standing_undos(&undone);
        let before = standing.first().copied();
        let before = before.filter(|_| written.is_empty() && made.undone.is_empty());
        let answered = match before {
            Some(before) => shown(read_model, before),
            None if written.is_empty() => None,
            None => shown(read_model, &batch),
        };
        // What the undos that stand put back is not "changed since".
        let undos = standing.iter().filter(|_| before.is_some());
        let undos = undos.filter_map(|undo| read_model.batch(undo));
        let put_back: Vec<&str> = undos
            .flat_map(|undo| undo.changes.into_iter())
            .map(|change| read_model.entry_identifier(change.from))
            .collect();
        let entry = |entry: &str| Some(TransactionIdentifier(entry.to_owned()));
        let left = made.changed_since.iter();
        let left = left.filter(|(entry, _)| !put_back.contains(&entry.as_str()));
        let mut refused: Vec<RefusedChange> = left
            .map(|(changed, current)| {
                let since = ServiceError::NotCurrent {
                    current: current.clone(),
                };
                RefusedChange {
                    place: None,
                    transaction_identifier: entry(changed),
                    code: since.error_code().to_owned(),
                    message: since.to_string(),
                    current_transaction_identifier: current.clone().map(TransactionIdentifier),
                    assertion_account: None,
                    assertion_date: None,
                    closing_date: None,
                    not_open: Vec::new(),
                }
            })
            .collect();
        for refusal in made.outcome.refused {
            let named = refusal.place.and_then(|place| made.undone.get(place));
            let named: Vec<String> = named.into_iter().cloned().collect();
            let place = named.first().map(|_| 0);
            let mut said = said(service, place, &named, &[None], refusal.error);
            said.place = None;
            refused.push(said);
        }
        let outcome = BatchOutcome {
            batch: answered,
            already_existed: before.is_some(),
            passed_over: Vec::new(),
            refused,
        };
        Ok((outcome, written))
    })
    .await?;
    if let (Some(plaid), true) = (plaid, outcome.batch.is_some() && !outcome.already_existed) {
        super::bank_returns::put_back_deleted_now(plaid, super::plaid::ledger(context)?).await;
    }
    Ok(outcome)
}

/// A refusal of the change at `place`, which names `identifier`, with no code
/// yet.
fn refused_at(place: usize, identifier: &str) -> RefusedChange {
    RefusedChange {
        place: i32::try_from(place).ok(),
        transaction_identifier: named(identifier),
        code: String::new(),
        message: String::new(),
        current_transaction_identifier: None,
        assertion_account: None,
        assertion_date: None,
        closing_date: None,
        not_open: Vec::new(),
    }
}

/// The txid a change names; none for a new entry.
fn named(identifier: &str) -> Option<TransactionIdentifier> {
    (!identifier.is_empty()).then(|| TransactionIdentifier(identifier.to_owned()))
}

/// The refusal of an edit whose entry `entry_from` refused, with its code.
fn malformed(
    place: usize,
    identifier: &TransactionIdentifier,
    error: &async_graphql::Error,
) -> RefusedChange {
    let code = error.extensions.as_ref();
    let code = code.and_then(|extensions| match extensions.get("code") {
        Some(async_graphql::Value::String(code)) => Some(code.clone()),
        _ => None,
    });
    RefusedChange {
        code: code.unwrap_or_else(|| "INVALID_INPUT".to_owned()),
        message: error.message.clone(),
        ..refused_at(place, &identifier.0)
    }
}

/// The ledger's refusal as the API says it: of the change at `place`, or of
/// the batch as a whole.
pub(super) fn said(
    service: &LedgerService,
    place: Option<usize>,
    identifiers: &[String],
    dated: &[Dated],
    error: ServiceError,
) -> RefusedChange {
    let message = match &error {
        ServiceError::Io(io_error) => {
            tracing::error!(%io_error, "ledger I/O error judging a batch");
            "internal storage error".to_owned()
        }
        _ => error.to_string(),
    };
    let mut refused = RefusedChange {
        place: place.and_then(|place| i32::try_from(place).ok()),
        transaction_identifier: place.and_then(|place| named(&identifiers[place])),
        code: error.error_code().to_owned(),
        message,
        current_transaction_identifier: None,
        assertion_account: None,
        assertion_date: None,
        closing_date: None,
        not_open: Vec::new(),
    };
    let entry = place.and_then(|place| dated[place].as_ref());
    match error {
        ServiceError::NotCurrent { current } => {
            refused.current_transaction_identifier = current.map(TransactionIdentifier);
        }
        ServiceError::NotRestorable { current } => {
            refused.current_transaction_identifier = Some(TransactionIdentifier(current));
        }
        ServiceError::BreaksBalanceAssertion { account, date } => {
            refused.assertion_account = Some(account);
            refused.assertion_date = Some(DateScalar(date));
        }
        ServiceError::PeriodClosed { closing_date, .. } => {
            refused.closing_date = Some(DateScalar(closing_date));
        }
        ServiceError::Validation(ValidationError::AccountNotOpen { .. }) => {
            if let Some((date, accounts)) = entry {
                refused.not_open = not_open(service, *date, accounts);
            }
        }
        _ => {}
    }
    refused
}

/// Each of `accounts` not yet open on `date`, in order, each once, with its
/// first `open`, as `classifyBankTransactions` names them.
fn not_open(
    service: &LedgerService,
    date: chrono::NaiveDate,
    accounts: &[String],
) -> Vec<AccountOpening> {
    let state = service.accounts();
    let mut not_open: Vec<AccountOpening> = Vec::new();
    for account in accounts {
        let not_yet_open = matches!(
            state.check_account_open(account, date),
            Err(ValidationError::AccountNotOpen { .. })
        );
        if !not_yet_open || not_open.iter().any(|known| known.account == *account) {
            continue;
        }
        not_open.push(AccountOpening {
            account: account.clone(),
            opened_on: state
                .first_opening(account)
                .map(|(opened_on, _)| DateScalar(opened_on)),
        });
    }
    not_open
}
