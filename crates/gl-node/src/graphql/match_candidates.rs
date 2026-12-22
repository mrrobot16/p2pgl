//! The entries a row of the bank inbox could be matched to
//! (`docs/build-log/018-match-bank-transactions`, unit 4).
//!
//! A row may be a payment the books have already. Which entries it could
//! be is the match's own rule ([`ledger::corrections::matching_line`]): a
//! line on the row's ledger account, of its amount and currency, that no
//! bank row is on yet, on an entry that isn't voided. So what is offered
//! here is what `matchBankTransactions` would take.
//!
//! Worked out when asked for, and kept nowhere.

use std::collections::HashMap;

use chrono::NaiveDate;
use ledger::corrections::matching_line;
use ledger::model::Amount;
use ledger::read_model::{JournalFilter, ReadModel};
use rust_decimal::Decimal;

use super::possible_duplicates::Waiting;

/// How many entries a row waiting is suggested, at most.
pub(super) const SUGGESTED: usize = 3;

/// How many days from a row's date, either way, a suggested entry may be.
pub(super) const DAYS_APART: i64 = 10;

/// An entry a row can be matched to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Candidate {
    /// The entry's current version.
    pub identifier: String,
    /// Which of its lines the row would be.
    pub place: usize,
}

/// What a line must be for a row to be matched to it.
type Line<'a> = (&'a str, Decimal, &'a str);

fn line_of(row: &Waiting) -> Line<'_> {
    (&row.ledger_account, row.amount.normalize(), &row.currency)
}

fn days_apart(row: &Waiting, date: NaiveDate) -> i64 {
    (date - row.date).num_days().abs()
}

/// For each of `rows` that has one, the entries it is suggested, by the
/// row's id: up to [`SUGGESTED`] it can be matched to, dated within
/// [`DAYS_APART`] days of it, the nearest first, and among those as near, in
/// the journal's order. A row at zero is suggested nothing.
///
/// The books are read once, whatever `rows` holds: the entries dated within
/// the days the rows span and ten either side.
pub(super) fn suggested(
    read_model: &ReadModel,
    rows: &[Waiting],
) -> HashMap<String, Vec<Candidate>> {
    let mut wanted: HashMap<Line<'_>, Vec<&Waiting>> = HashMap::new();
    for row in rows.iter().filter(|row| !row.amount.is_zero()) {
        wanted.entry(line_of(row)).or_default().push(row);
    }
    let dates = wanted.values().flatten().map(|row| row.date);
    let Some((first, last)) = dates.clone().min().zip(dates.max()) else {
        return HashMap::new();
    };
    let days = chrono::Duration::days(DAYS_APART);
    let filter = JournalFilter {
        from: first.checked_sub_signed(days),
        to: last.checked_add_signed(days),
        ..JournalFilter::default()
    };
    let read = read_model.journal_page(&filter, false, usize::MAX, 0);
    let mut nearest: HashMap<&str, Vec<(i64, Candidate)>> = HashMap::new();
    for entry in read.entries {
        let transaction = &entry.transaction;
        // Each kind of line some row is like, looked at once.
        let mut seen: Vec<Line<'_>> = Vec::new();
        for line in &transaction.postings {
            let Some(amount) = &line.amount else {
                continue;
            };
            let like = (
                line.account.as_str(),
                amount.number.normalize(),
                amount.currency.as_str(),
            );
            let Some(alike) = wanted.get(&like) else {
                continue;
            };
            if seen.contains(&like) {
                continue;
            }
            seen.push(like);
            let Some(place) = matching_line(transaction, &line.account, amount) else {
                continue;
            };
            for row in alike {
                let apart = days_apart(row, transaction.date);
                if apart > DAYS_APART {
                    continue;
                }
                // The entries come in the journal's order: among those as
                // near, the first stays first.
                let kept = nearest.entry(row.identifier.as_str()).or_default();
                let at = kept.partition_point(|(other, _)| *other <= apart);
                if at < SUGGESTED {
                    let identifier = entry.transaction_identifier.clone();
                    kept.insert(at, (apart, Candidate { identifier, place }));
                    kept.truncate(SUGGESTED);
                }
            }
        }
    }
    let by_row = nearest.into_iter().map(|(row, kept)| {
        let kept = kept.into_iter().map(|(_, candidate)| candidate);
        (row.to_owned(), kept.collect())
    });
    by_row.collect()
}

/// What narrows the entries a row could be matched to.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Narrowed<'a> {
    /// Dated from here, and to here, each included.
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    /// Found in the entry's payee or narration, whatever the case.
    pub search: Option<&'a str>,
}

/// Every entry `row` can be matched to, of any date, that `narrowed` keeps:
/// the nearest to the row's date first, and among those as near, in the
/// journal's order.
pub(super) fn candidates(
    read_model: &ReadModel,
    row: &Waiting,
    narrowed: &Narrowed<'_>,
) -> Vec<Candidate> {
    let filter = JournalFilter {
        account: Some(&row.ledger_account),
        from: narrowed.from,
        to: narrowed.to,
        ..JournalFilter::default()
    };
    let amount = Amount {
        number: row.amount,
        currency: row.currency.clone(),
    };
    let search = narrowed.search.map(|search| search.trim().to_lowercase());
    let search = search.filter(|search| !search.is_empty());
    let says = |words: &Option<String>, search: &str| {
        let words = words.as_deref().map(str::to_lowercase);
        words.is_some_and(|words| words.contains(search))
    };
    let read = read_model.journal_page(&filter, false, usize::MAX, 0);
    let mut found: Vec<(i64, Candidate)> = Vec::new();
    for entry in read.entries {
        let transaction = &entry.transaction;
        let searched = search.as_deref().is_none_or(|search| {
            says(&transaction.payee, search) || says(&transaction.narration, search)
        });
        if !searched {
            continue;
        }
        let Some(place) = matching_line(transaction, &row.ledger_account, &amount) else {
            continue;
        };
        let identifier = entry.transaction_identifier.clone();
        let apart = days_apart(row, transaction.date);
        found.push((apart, Candidate { identifier, place }));
    }
    // A stable sort: the journal's order among those as near.
    found.sort_by_key(|(apart, _)| *apart);
    found.into_iter().map(|(_, candidate)| candidate).collect()
}
