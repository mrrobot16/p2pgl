//! Changes made in a closed period (`docs/build-log/023-closed-periods`,
//! unit 2): what was added, changed or taken away, dated on or before the
//! closing date that was in force when it was written.
//!
//! A change is judged by when its server wrote it (`entered-at` of the
//! version it made, `corrected-at` of a reversal) against the moves of the
//! closing date made before that time; of one made in the same second, the
//! records' clocks say which came first
//! ([`crate::closing_record::ClosingDates::in_force_at`]). Every server
//! holding the same records lists the same changes, whatever the order they
//! came in. A change written without a time, typed into a `.bean`, is never
//! one. Such changes come from a server that was apart when the books were
//! closed, or one still on 0.11.0: this server refuses its own.
//!
//! Nothing is stored: the list is read from the records when asked, and only
//! the entries with a record dated within the closing date in force when it
//! was written have their history read.

use std::collections::BTreeSet;

use chrono::NaiveDate;

use crate::access_record::{is_time, ENTERED_AT, ENTERED_BY};
use crate::corrections::{ChangeKind, CORRECTED_AT};
use crate::dag::LedgerDag;
use crate::model::{Directive, Metadata, Transaction};
use crate::read_model::ReadModel;

/// What a change in a closed period did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExceptionKind {
    /// An entry entered.
    Added,
    /// An entry changed: edited, matched to a bank row or unmatched.
    Edited,
    /// An entry voided.
    Voided,
    /// An entry deleted.
    Deleted,
    /// An entry brought back: restored, or booked again from the bank inbox.
    Restored,
    /// An account opened, or opened earlier.
    AccountOpened,
    /// An account closed.
    AccountClosed,
}

/// One change made in a closed period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exception<'a> {
    pub kind: ExceptionKind,
    /// The record that made it: the version, the reversal, the `open` or
    /// the `close`.
    pub record: &'a str,
    /// The entry it was made to (its first version's txid); none for an
    /// account's.
    pub entry: Option<&'a str>,
    /// The version it made, or for a delete the one it took away; none for
    /// an account's.
    pub version: Option<&'a Transaction>,
    /// That version's txid.
    pub version_identifier: Option<&'a str>,
    /// The account opened or closed; none for an entry's.
    pub account: Option<&'a str>,
    /// The date in the closed period: the version made's when it is in it,
    /// else the one taken away's.
    pub date: NaiveDate,
    /// Who made it; none: the operator key, or a peer that doesn't say.
    pub entered_by: Option<&'a str>,
    /// When it was written, in UTC.
    pub at: &'a str,
    /// The date the books were closed through then.
    pub closing_date: NaiveDate,
}

/// When `metadata`'s record was written, as the node writes a time.
fn written_at(metadata: &Metadata) -> Option<&str> {
    let said = [CORRECTED_AT, ENTERED_AT].into_iter();
    let said = said.filter_map(|key| metadata.get(key).map(String::as_str));
    said.into_iter().find(|at| is_time(at))
}

/// Every change made in a closed period that the books hold, the latest
/// written first, then by record.
pub fn exceptions<'a>(read_model: &'a ReadModel, dag: &'a LedgerDag) -> Vec<Exception<'a>> {
    let closing = read_model.closing_dates();
    if closing.closed_span().is_none() {
        return Vec::new();
    }
    // A record could be such a change only when it is dated within the
    // closing date in force when it was written: the version a change made,
    // a reversal (dated as the version it takes away), a first version.
    // Whatever the clock: a change is judged by its reversal's, which its
    // new version's may not match.
    let maybe = |date: NaiveDate, metadata: &Metadata| {
        let latest = written_at(metadata).and_then(|at| closing.latest_in_force_at(at));
        latest.is_some_and(|closed| date <= closed)
    };
    let mut found = Vec::new();

    // Entries: those with a record that could be such a change.
    let entries: BTreeSet<&str> = read_model
        .every_transaction()
        .filter(|held| {
            let transaction = &held.transaction;
            maybe(transaction.date, &transaction.metadata)
        })
        .map(|held| read_model.entry_identifier(&held.transaction_identifier))
        .collect();
    let held = |identifier: &str| {
        read_model
            .transaction(identifier)
            .map(|held| &held.transaction)
    };
    for entry in entries {
        let Some(history) = read_model.history(entry) else {
            continue;
        };
        if let Some(first_version) = held(history.entry) {
            let at = crate::access_record::entered_at(&first_version.metadata);
            let clock = first_version.lamport_clock();
            let closed = at.and_then(|at| Some((at, closing.in_force_at(at, clock)?)));
            if let Some((at, closing_date)) =
                closed.filter(|(_, closed)| first_version.date <= *closed)
            {
                found.push(Exception {
                    kind: ExceptionKind::Added,
                    record: history.entry,
                    entry: Some(history.entry),
                    version: Some(first_version),
                    version_identifier: Some(history.entry),
                    account: None,
                    date: first_version.date,
                    entered_by: first_version.metadata.get(ENTERED_BY).map(String::as_str),
                    at,
                    closing_date,
                });
            }
        }
        for change in history.changes.iter().filter(|change| change.applied) {
            let record = held(change.record);
            let clock = record.and_then(Transaction::lamport_clock);
            let Some(closing_date) = Some(change.at)
                .filter(|at| is_time(at))
                .and_then(|at| closing.in_force_at(at, clock))
            else {
                continue;
            };
            let made = change.to.and_then(|to| Some((to, held(to)?)));
            // A restore and a booking again put back what was already out of
            // the books: only the version they make is judged.
            let putting_back =
                matches!(change.kind, ChangeKind::Restored | ChangeKind::PostedAgain);
            let taken = held(change.from)
                .filter(|_| !putting_back)
                .map(|from| (change.from, from));
            let in_period = |side: Option<(&'a str, &'a Transaction)>| {
                side.filter(|(_, version)| version.date <= closing_date)
            };
            let Some((identifier, version)) = in_period(made).or_else(|| in_period(taken)) else {
                continue;
            };
            let kind = match change.kind {
                ChangeKind::Deleted => ExceptionKind::Deleted,
                ChangeKind::Voided => ExceptionKind::Voided,
                ChangeKind::Restored | ChangeKind::PostedAgain => ExceptionKind::Restored,
                ChangeKind::Added => ExceptionKind::Added,
                ChangeKind::Edited | ChangeKind::Matched | ChangeKind::Unmatched => {
                    ExceptionKind::Edited
                }
            };
            found.push(Exception {
                kind,
                record: change.record,
                entry: Some(history.entry),
                version: Some(version),
                version_identifier: Some(identifier),
                account: None,
                date: version.date,
                entered_by: record
                    .and_then(|record| record.metadata.get(ENTERED_BY))
                    .map(String::as_str),
                at: change.at,
                closing_date,
            });
        }
    }

    // Accounts: each `open` and `close` that says when it was written.
    for identifier in dag.identifiers() {
        let Some(directive) = dag.get(identifier) else {
            continue;
        };
        let (kind, account, date, metadata) = match directive {
            Directive::Open(open) => (
                ExceptionKind::AccountOpened,
                &open.account,
                open.date,
                &open.metadata,
            ),
            Directive::Close(close) => (
                ExceptionKind::AccountClosed,
                &close.account,
                close.date,
                &close.metadata,
            ),
            _ => continue,
        };
        let Some(at) = crate::access_record::entered_at(metadata) else {
            continue;
        };
        // Its own clock, which tells it from a move of the same second.
        let clock = directive.lamport_clock();
        let Some(closing_date) = closing
            .in_force_at(at, clock)
            .filter(|closed| date <= *closed)
        else {
            continue;
        };
        found.push(Exception {
            kind,
            record: identifier,
            entry: None,
            version: None,
            version_identifier: None,
            account: Some(account),
            date,
            entered_by: metadata.get(ENTERED_BY).map(String::as_str),
            at,
            closing_date,
        });
    }
    found.sort_by(|one, other| (other.at, other.record).cmp(&(one.at, one.record)));
    found
}
