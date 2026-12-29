//! Reconciliation history through the API (022 unit 2,
//! `docs/build-log/022-reconciliation-history-and-undo`): an account's
//! reconciliations, every account's last statement, and one
//! reconciliation's report: what it said when it was finished, each line it
//! named as the books have it now, and what changed of them since. All of
//! it is read from the records when asked (`ledger::reconciliation_report`).

use async_graphql::{ComplexObject, Context, Enum, Result, SimpleObject};
use ledger::reconciliation_report::{LineChangeKind, ReportLine};

use super::plaid::ledger;
use super::query::shown_metadata;
use super::reconciliation::{at_scale, reconciliation_of, user_of, Reconciliation};
use super::scalars::{DateScalar, DecimalScalar, TransactionIdentifier};
use super::types::{name_of, Amount, ClearedStatus, MetadataEntry};

/// The most rows a page of a report's lines or changes holds.
const MAXIMUM_PAGE: i32 = 1_000;

/// What changed of a line since a reconciliation named it.
#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconciliationChangeKind {
    /// Unmarked after the reconciliation (`setCleared`), which set it back.
    SetBack,
    /// Its entry was edited, and the current version no longer has the
    /// line: its account or its amount changed.
    Edited,
    /// Its entry was deleted.
    Deleted,
    /// Its entry was voided.
    Voided,
    /// Another reconciliation holds the line: one finished on a server
    /// apart, or after this one was undone.
    ReconciledAgain,
}

impl ReconciliationChangeKind {
    fn of(kind: LineChangeKind) -> Self {
        match kind {
            LineChangeKind::SetBack => Self::SetBack,
            LineChangeKind::Edited => Self::Edited,
            LineChangeKind::Deleted => Self::Deleted,
            LineChangeKind::Voided => Self::Voided,
            LineChangeKind::ReconciledAgain => Self::ReconciledAgain,
        }
    }
}

/// A line a reconciliation named, as the books have it now.
#[derive(SimpleObject, Debug, Clone)]
pub struct ReconciledLine {
    /// The entry's id: its first version's txid, the same through every
    /// edit.
    #[graphql(name = "entryId")]
    pub entry_identifier: String,
    /// The entry's current version. Null: deleted, or not on this server.
    #[graphql(name = "txid")]
    pub transaction_identifier: Option<TransactionIdentifier>,
    /// The line's place in that version, counted from 0 as
    /// `Transaction.postings` lists them. Null: not there now.
    pub line: Option<usize>,
    /// False when this server doesn't hold the entry yet: only `amount`
    /// says anything.
    pub held: bool,
    /// The entry's date, payee, narration and keys: its current version's,
    /// or a deleted entry's last version with the line.
    pub date: Option<DateScalar>,
    pub payee: Option<String>,
    pub narration: Option<String>,
    /// The entry's own keys, as `Transaction.metadata` gives them.
    pub metadata: Vec<MetadataEntry>,
    /// The line's amount when it was reconciled.
    pub amount: Amount,
    /// What the line is now.
    pub cleared: ClearedStatus,
}

/// A change of a line since a reconciliation named it.
#[derive(SimpleObject, Debug, Clone)]
#[graphql(complex)]
pub struct ReconciliationChange {
    pub kind: ReconciliationChangeKind,
    #[graphql(name = "entryId")]
    pub entry_identifier: String,
    /// The entry's current version. Null: deleted.
    #[graphql(name = "txid")]
    pub transaction_identifier: Option<TransactionIdentifier>,
    /// The line's place in that version. Null: not there now.
    pub line: Option<usize>,
    /// What it moves the account's next beginning balance by: the line's
    /// amount less, or nothing for `RECONCILED_AGAIN`.
    pub amount: Amount,
    /// The user id of who made it. Null: a node's operator key, or a record
    /// that doesn't say.
    pub entered_by: Option<String>,
    /// When, in UTC, by the clock of the server it was made on. Null: a
    /// record typed into the `.bean` without it.
    pub at: Option<String>,
}

#[ComplexObject]
impl ReconciliationChange {
    /// The name of the person in `enteredBy`, as `Transaction.enteredByName`.
    async fn entered_by_name(&self, context: &Context<'_>) -> Option<String> {
        name_of(context, self.entered_by.as_ref()?).await
    }
}

/// A page of a report's lines.
#[derive(SimpleObject, Debug, Clone)]
pub struct ReconciledLinePage {
    pub rows: Vec<ReconciledLine>,
    /// Every line, before `limit` and `offset`.
    pub total: usize,
}

/// A page of a report's changes.
#[derive(SimpleObject, Debug, Clone)]
pub struct ReconciliationChangePage {
    pub rows: Vec<ReconciliationChange>,
    /// Every change, before `limit` and `offset`.
    pub total: usize,
}

/// One reconciliation's report (`reconciliation(id)`).
#[derive(SimpleObject, Debug, Clone)]
#[graphql(complex)]
pub struct ReconciliationReport {
    /// The reconciliation's id.
    #[graphql(name = "id")]
    pub identifier: String,
    /// The reconciliation, as `reconciliations` lists it.
    pub reconciliation: Reconciliation,
    #[graphql(skip)]
    every_line: Vec<ReconciledLine>,
    #[graphql(skip)]
    every_change: Vec<ReconciliationChange>,
}

/// `rows` from `offset`, at most `limit` of them (up to 1,000).
fn page_of<T: Clone>(rows: &[T], limit: i32, offset: i32) -> Vec<T> {
    let limit = limit.clamp(0, MAXIMUM_PAGE) as usize;
    let offset = offset.max(0) as usize;
    rows.iter().skip(offset).take(limit).cloned().collect()
}

#[ComplexObject]
impl ReconciliationReport {
    /// Each line it named, as the books have it now: by the entry's date,
    /// then the entry and the line, those of entries not on this server
    /// last. Pages of up to 1,000.
    async fn lines(
        &self,
        #[graphql(default = 1000)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> ReconciledLinePage {
        ReconciledLinePage {
            rows: page_of(&self.every_line, limit, offset),
            total: self.every_line.len(),
        }
    }

    /// What changed of its lines since it was finished, at most one change
    /// for each line, the first of: set back; its entry deleted, voided or
    /// edited away; reconciled again. In the lines' order; pages of up to
    /// 1,000. `changedSince` is what they add up to.
    async fn changes(
        &self,
        #[graphql(default = 1000)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> ReconciliationChangePage {
        ReconciliationChangePage {
            rows: page_of(&self.every_change, limit, offset),
            total: self.every_change.len(),
        }
    }
}

/// `line` as the API shows it, with the amounts written with the
/// statement's decimals, `scale`.
fn shown_line(line: &ReportLine<'_>, scale: u32) -> ReconciledLine {
    let shown = line.shown.map(|shown| &shown.transaction);
    ReconciledLine {
        entry_identifier: line.entry.to_owned(),
        transaction_identifier: line
            .current
            .map(|current| TransactionIdentifier(current.to_owned())),
        line: line.place,
        held: line.held,
        date: shown.map(|shown| DateScalar(shown.date)),
        payee: shown.and_then(|shown| shown.payee.clone()),
        narration: shown.and_then(|shown| shown.narration.clone()),
        metadata: shown.map_or_else(Vec::new, |shown| shown_metadata(&shown.metadata)),
        amount: Amount {
            number: DecimalScalar(at_scale(line.number, scale)),
            currency: line.currency.to_owned(),
        },
        cleared: ClearedStatus::of(line.status),
    }
}

/// The change of `line`, if one, as the API shows it.
fn shown_change(line: &ReportLine<'_>, scale: u32) -> Option<ReconciliationChange> {
    let change = line.change.as_ref()?;
    Some(ReconciliationChange {
        kind: ReconciliationChangeKind::of(change.kind),
        entry_identifier: line.entry.to_owned(),
        transaction_identifier: line
            .current
            .map(|current| TransactionIdentifier(current.to_owned())),
        line: line.place,
        amount: Amount {
            number: DecimalScalar(at_scale(line.moves_by(), scale)),
            currency: line.currency.to_owned(),
        },
        entered_by: user_of(change.by.as_ref()),
        at: change.at.clone(),
    })
}

/// `reconciliations`: the reconciliations of `account`, in `currency` or
/// every currency, the latest first.
pub(super) async fn reconciliations(
    context: &Context<'_>,
    account: String,
    currency: Option<String>,
) -> Result<Vec<Reconciliation>> {
    let ledger = ledger(context)?;
    let service = ledger.read().await;
    let read_model = service.read_model();
    let held = read_model
        .statements()
        .of_account(&account, currency.as_deref());
    let with_changes = super::reconciliation::reads_changed_since(context, &[]);
    let listed = held.into_iter();
    let listed =
        listed.map(|held| reconciliation_of(read_model, held, "reconciliations", with_changes));
    listed.collect()
}

/// `lastStatements`: each account's last reconciliation in each currency.
pub(super) async fn last_statements(context: &Context<'_>) -> Result<Vec<Reconciliation>> {
    let ledger = ledger(context)?;
    let service = ledger.read().await;
    let read_model = service.read_model();
    let with_changes = super::reconciliation::reads_changed_since(context, &[]);
    let listed = read_model.statements().last_of_each().into_iter();
    let listed =
        listed.map(|held| reconciliation_of(read_model, held, "lastStatements", with_changes));
    listed.collect()
}

/// `reconciliation(id)`: its report, if this server holds it.
pub(super) async fn reconciliation(
    context: &Context<'_>,
    identifier: String,
) -> Result<Option<ReconciliationReport>> {
    let ledger = ledger(context)?;
    let service = ledger.read().await;
    let read_model = service.read_model();
    let Some(held) = read_model.statements().held(&identifier) else {
        return Ok(None);
    };
    let mut reconciliation = reconciliation_of(read_model, held, "reconciliation", false)?;
    let scale = held.statement.ending_balance.number.scale();
    let lines = read_model.reconciliation_report(held);
    let currency = &held.statement.ending_balance.currency;
    let changed =
        super::reconciliation::changed_since_of(&lines, currency, scale, "reconciliation")?;
    reconciliation.changed_since_worked_out = Some(changed);
    let every_line = lines.iter().map(|line| shown_line(line, scale)).collect();
    let every_change = lines
        .iter()
        .filter_map(|line| shown_change(line, scale))
        .collect();
    Ok(Some(ReconciliationReport {
        identifier: held.statement.reconciliation.clone(),
        reconciliation,
        every_line,
        every_change,
    }))
}
