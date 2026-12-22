//! Rows of the bank inbox that look like something the company already has
//! (`docs/build-log/017-imports`, unit 5c).
//!
//! A row waiting to be booked may be a payment the books hold already,
//! entered by hand or brought by an import, or one that waits a second time
//! because it came by the bank feed and by a statement both. The sure
//! duplicates never reach the inbox (a statement's row an upload had, a
//! transaction the feed knows by its id). These are the likely ones: the
//! same ledger account, date and amount. The row is shown, and marked; a
//! person decides.
//!
//! Worked out when the inbox is read, for the rows of the page asked for,
//! and kept nowhere.

use std::collections::{HashMap, HashSet};

use ledger::corrections::{BANK_LINK_PREFIX, STATEMENT_LINK_PREFIX};
use ledger::read_model::{JournalFilter, ReadModel};

/// What the rule needs of a row waiting in the inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Waiting {
    pub identifier: String,
    /// From a statement a person uploaded; else from the bank feed.
    pub statement: bool,
    /// The ledger account it is of: a statement's own, a bank feed's by its
    /// bank account's mapping. A row of none is compared with nothing.
    pub ledger_account: String,
    pub date: chrono::NaiveDate,
    pub amount: rust_decimal::Decimal,
    pub currency: String,
}

/// What a row looks like.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct LooksLike {
    /// An entry in the books.
    pub entry: Option<String>,
    /// Another row waiting, of the other kind.
    pub row: Option<String>,
}

type Alike<'a> = (&'a str, chrono::NaiveDate, rust_decimal::Decimal, &'a str);

fn alike(row: &Waiting) -> Alike<'_> {
    let amount = row.amount.normalize();
    (&row.ledger_account, row.date, amount, &row.currency)
}

/// For each of `page` that looks like something, what: by the row's id.
///
/// An entry in the books with a line on the row's ledger account, of its
/// amount, on its date. Not where that line is the bank's line of an entry
/// booked from a row of the row's own kind, or one a row of that kind was
/// matched to (018): the bank feed gives each
/// transaction once, and a statement's rows alike are as many payments
/// (unit 5a), so two alike of one kind on one account are two payments. The
/// other side of such an entry is another matter: a transfer booked from
/// one account's row is the payment the other account's row is. One booked
/// from the other kind is the same payment come twice, and so is one booked
/// from a statement's row that isn't among `remembered`, the rows this
/// server's statements have (unit 6): another server of the company booked
/// it, from a statement that may be the one uploaded here, or this server
/// no longer has the row. And a row of the
/// other kind among `waiting`, alike. A row at zero looks like nothing.
///
/// The books are read once, whatever the page holds.
pub(super) fn looks_like(
    read_model: &ReadModel,
    page: &[Waiting],
    waiting: &[Waiting],
    remembered: &HashSet<String>,
) -> HashMap<String, LooksLike> {
    let mut found: HashMap<String, LooksLike> = HashMap::new();
    let page = page.iter().filter(|row| !row.amount.is_zero());
    let page: Vec<&Waiting> = page.collect();
    // The other rows waiting, by what each is.
    let mut rows: HashMap<Alike<'_>, Vec<&Waiting>> = HashMap::new();
    for row in waiting {
        rows.entry(alike(row)).or_default().push(row);
    }
    // The books, read once whatever the page holds: the entries dated
    // within the days its rows span, for their lines on its accounts.
    let accounts: HashSet<&str> = page.iter().map(|row| row.ledger_account.as_str()).collect();
    let dates = page.iter().map(|row| row.date);
    let span = dates.clone().min().zip(dates.max());
    let mut entries: HashMap<Alike<'_>, Vec<(&str, bool, bool)>> = HashMap::new();
    if let Some((from, to)) = span {
        let filter = JournalFilter {
            from: Some(from),
            to: Some(to),
            ..JournalFilter::default()
        };
        let read = read_model.journal_page(&filter, false, usize::MAX, 0);
        for entry in read.entries {
            let transaction = &entry.transaction;
            // Which of its lines are a bank's, by the books' one rule (018
            // unit 3): the first of an entry booked from a row, and any line
            // a row was matched to.
            let bank = ledger::corrections::bank_lines(transaction);
            let of = |place: usize, prefix: &str| {
                let mut lines = bank.iter().filter(|line| line.place == place);
                lines.any(|line| line.link.starts_with(prefix))
            };
            // An entry booked from a statement's row this server doesn't
            // have is no row of its own: the payment a row here may be.
            let of_a_row_here = |place: usize| {
                let mut lines = bank.iter().filter(|line| line.place == place);
                lines.any(|line| {
                    let row = line.link.strip_prefix(STATEMENT_LINK_PREFIX);
                    row.is_some_and(|row| remembered.contains(row))
                })
            };
            for (place, line) in transaction.postings.iter().enumerate() {
                let Some(account) = accounts.get(line.account.as_str()) else {
                    continue;
                };
                let Some(amount) = &line.amount else {
                    continue;
                };
                let what = (
                    *account,
                    transaction.date,
                    amount.number.normalize(),
                    amount.currency.as_str(),
                );
                // Whether this line is a row's already, of each kind: a row
                // of that kind alike is then another payment.
                let kinds = (of(place, BANK_LINK_PREFIX), of_a_row_here(place));
                let identifier = entry.transaction_identifier.as_str();
                let entry = (identifier, kinds.0, kinds.1);
                entries.entry(what).or_default().push(entry);
            }
        }
    }
    for row in page {
        let what = alike(row);
        let entry = entries.get(&what).and_then(|alike| {
            let mut others = alike.iter();
            let other = others.find(
                |(_, feed, statement)| {
                    if row.statement {
                        !statement
                    } else {
                        !feed
                    }
                },
            );
            other.map(|(identifier, ..)| (*identifier).to_owned())
        });
        let other = rows.get(&what).and_then(|alike| {
            let mut others = alike.iter();
            let other = others.find(|other| other.statement != row.statement);
            other.map(|other| other.identifier.clone())
        });
        if entry.is_some() || other.is_some() {
            let looks = LooksLike { entry, row: other };
            found.insert(row.identifier.clone(), looks);
        }
    }
    found
}
