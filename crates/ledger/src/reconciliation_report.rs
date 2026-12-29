//! What a reconciliation's report says (022 unit 2,
//! `docs/build-log/022-reconciliation-history-and-undo`): each line it
//! named, as the books have it now, and what changed of it since. Nothing
//! of it is stored: it is worked out from the records when asked.
//!
//! A line's name holds its entry and its amount
//! ([`crate::cleared_record::line_name`]), so a line is found again in its
//! entry's current version by its name, and its amount is the name's.

use std::collections::HashMap;

use rust_decimal::Decimal;

use crate::cleared_record::{amount_named, line_names, LineStatus};
use crate::read_model::{IndexedTransaction, OutOfRange, ReadModel};
use crate::reconciliation_record::Held;

/// What changed of a line since a reconciliation named it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineChangeKind {
    /// A record of marks set it back after the reconciliation.
    SetBack,
    /// Its entry's current version no longer has it: an edit changed its
    /// account or its amount.
    Edited,
    /// Its entry is deleted.
    Deleted,
    /// Its entry is voided.
    Voided,
    /// Another reconciliation holds it (two servers apart, or after an
    /// undo).
    ReconciledAgain,
}

/// A change of a line, with who made it and when as its record says: a
/// user id, or `operator` for a set-back; none where the record doesn't
/// say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineChange {
    pub kind: LineChangeKind,
    pub by: Option<String>,
    pub at: Option<String>,
}

/// One line a reconciliation named, as the books have it now.
#[derive(Debug, Clone)]
pub struct ReportLine<'a> {
    /// The line's name, as the reconciliation's records hold it.
    pub name: &'a str,
    /// Its entry's id: the first version's txid.
    pub entry: &'a str,
    /// Its amount, from the name.
    pub number: Decimal,
    pub currency: &'a str,
    /// Whether this server holds the entry at all.
    pub held: bool,
    /// The version whose date, payee, narration and keys are shown: the
    /// current one, or for a deleted entry the last that had the line.
    pub shown: Option<&'a IndexedTransaction>,
    /// The entry's current version; none when deleted or not held.
    pub current: Option<&'a str>,
    /// The line's place in the current version; none when it isn't there.
    pub place: Option<usize>,
    /// What the line is now.
    pub status: LineStatus,
    /// What changed of it since, if anything: the first of a set-back, the
    /// entry deleted, voided or edited, and another reconciliation.
    pub change: Option<LineChange>,
}

impl ReportLine<'_> {
    /// What the change moves the account's next beginning balance by: the
    /// line's amount less, unless another reconciliation holds it.
    pub fn moves_by(&self) -> Decimal {
        match self.change.as_ref().map(|change| change.kind) {
            None | Some(LineChangeKind::ReconciledAgain) => Decimal::ZERO,
            Some(_) => -self.number,
        }
    }
}

/// An entry as it is now: its current version, with each of its lines'
/// names and statuses.
struct EntryNow<'a> {
    first: Option<&'a IndexedTransaction>,
    current: Option<&'a IndexedTransaction>,
    lines: Vec<(Option<String>, LineStatus)>,
}

/// Every line `held` names, as the books have it now, by the date of the
/// version shown, then the entry and the name; lines of entries this server
/// doesn't hold last. A name that says no amount the books take
/// ([`amount_named`]) is no line.
pub fn lines<'a>(read_model: &'a ReadModel, held: &'a Held) -> Vec<ReportLine<'a>> {
    let reconciliation = held.statement.reconciliation.as_str();
    let marks = read_model.cleared_marks();
    let mut entries: HashMap<&str, EntryNow<'a>> = HashMap::new();
    let mut lines = Vec::new();
    for name in &held.names {
        let Some((number, currency)) = amount_named(name) else {
            continue;
        };
        let entry = name.split(':').next().unwrap_or_default();
        let now = entries.entry(entry).or_insert_with(|| {
            let first = read_model.transaction(entry);
            let current = read_model.current_version(entry);
            let current = current.and_then(|current| read_model.transaction(current));
            let lines = current.map_or_else(Vec::new, |current| {
                marks.named_lines(entry, &current.transaction)
            });
            EntryNow {
                first,
                current,
                lines,
            }
        });
        let place = now
            .lines
            .iter()
            .position(|(named, _)| named.as_deref() == Some(name.as_str()));
        let status = place.map_or(LineStatus::NotCleared, |place| now.lines[place].1);
        let mut line = ReportLine {
            name,
            entry,
            number,
            currency,
            held: now.first.is_some(),
            shown: now.current.or(now.first),
            current: now
                .current
                .map(|current| current.transaction_identifier.as_str()),
            place,
            status,
            change: None,
        };
        line.change = change_of(read_model, reconciliation, &mut line);
        lines.push(line);
    }
    lines.sort_by(|one, other| {
        let date = |line: &ReportLine<'_>| line.shown.map(|shown| shown.transaction.date);
        let unheld = |line: &ReportLine<'_>| line.shown.is_none();
        let key = |line: &ReportLine<'a>| (unheld(line), date(line), line.entry, line.name);
        key(one).cmp(&key(other))
    });
    lines
}

/// What changed of `line` since the reconciliation `reconciliation` named
/// it, the first that is true: the set-back that took it from it; the
/// entry's current version without the line, which change took it away
/// saying how (a delete, a void, an edit), who and when, and for a deleted
/// entry the version it was made to being the one shown; another
/// reconciliation holding it.
fn change_of<'a>(
    read_model: &'a ReadModel,
    reconciliation: &str,
    line: &mut ReportLine<'a>,
) -> Option<LineChange> {
    let marks = read_model.cleared_marks();
    if let Some(back) = marks.set_back_after(line.name, reconciliation) {
        return Some(LineChange {
            kind: LineChangeKind::SetBack,
            by: back.by.clone(),
            at: back.at.clone(),
        });
    }
    if line.held && line.place.is_none() {
        let current = line
            .current
            .and_then(|current| read_model.transaction(current));
        let Some(away) = taken_away(read_model, line.entry, line.name) else {
            // No change the history holds took it away: say what the
            // entry is now, with no one and no time.
            let kind = match current {
                None => LineChangeKind::Deleted,
                Some(current) if crate::corrections::is_voided(&current.transaction) => {
                    LineChangeKind::Voided
                }
                Some(_) => LineChangeKind::Edited,
            };
            return Some(LineChange {
                kind,
                by: None,
                at: None,
            });
        };
        if current.is_none() {
            line.shown = read_model.transaction(away.from).or(line.shown);
        }
        return Some(LineChange {
            kind: away.kind,
            by: away.by,
            at: away.at,
        });
    }
    let by = marks.reconciled_by(line.name)?;
    if by == reconciliation {
        return None;
    }
    let other = read_model.statements().held(by)?;
    Some(LineChange {
        kind: LineChangeKind::ReconciledAgain,
        by: other.statement.by.clone(),
        at: other.statement.at.clone(),
    })
}

/// The change that took a line away from its entry.
struct TakenAway<'a> {
    /// A delete, a void or an edit.
    kind: LineChangeKind,
    /// The version it was made to, which had the line.
    from: &'a str,
    /// Its record's `entered-by`.
    by: Option<String>,
    /// When, as its server wrote it; none for a record typed without it.
    at: Option<String>,
}

/// The latest change of the entry `entry` that took the line `name` away,
/// of those that led to the entry as it is: from a version with the line to
/// one without, or to none. So an edit of the line's amount followed by a
/// delete of the entry says the edit, and who made it.
fn taken_away<'a>(read_model: &'a ReadModel, entry: &str, name: &str) -> Option<TakenAway<'a>> {
    let history = read_model.history(entry)?;
    let has = |version: &str| {
        let held = read_model.transaction(version);
        held.is_some_and(|held| {
            let names = line_names(entry, &held.transaction);
            names.iter().any(|named| named.as_deref() == Some(name))
        })
    };
    let changes = history.changes.iter().rev().filter(|change| change.applied);
    let mut changes =
        changes.filter(|change| has(change.from) && change.to.is_none_or(|to| !has(to)));
    let change = changes.next()?;
    let kind = match (change.to, change.kind) {
        (None, _) => LineChangeKind::Deleted,
        (Some(_), crate::corrections::ChangeKind::Voided) => LineChangeKind::Voided,
        (Some(_), _) => LineChangeKind::Edited,
    };
    let record = read_model.transaction(change.record);
    let by = record.and_then(|record| {
        let metadata = &record.transaction.metadata;
        metadata.get(crate::access_record::ENTERED_BY).cloned()
    });
    let at = Some(change.at).filter(|at| !at.is_empty());
    Some(TakenAway {
        kind,
        from: change.from,
        by,
        at: at.map(str::to_owned),
    })
}

/// What the changes of `lines` move the account's next beginning balance
/// by, added exactly.
pub fn changed_since(lines: &[ReportLine<'_>]) -> Result<Decimal, OutOfRange> {
    let moves = lines.iter().map(ReportLine::moves_by);
    crate::read_model::exact_total(moves.filter(|moved| !moved.is_zero()))
}
