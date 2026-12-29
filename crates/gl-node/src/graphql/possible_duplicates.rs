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

use ledger::corrections::{bank_row, BANK_LINK_PREFIX, STATEMENT_LINK_PREFIX};
use ledger::read_model::{IndexedTransaction, JournalFilter, ReadModel};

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
    /// The uploads a statement's row is of (021). A bank feed's row has
    /// none.
    pub uploads: Vec<String>,
    /// The row whose bank id a statement's row has while it says another
    /// date or amount (021).
    pub met: Option<String>,
}

impl Waiting {
    /// Whether no upload has both this row and a row of `uploads`: two
    /// rows of one upload are as many payments, and two of two uploads may
    /// be one payment sent twice.
    fn is_apart_from(&self, uploads: &[String]) -> bool {
        !self.uploads.iter().any(|upload| uploads.contains(upload))
    }
}

/// What a row looks like.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct LooksLike {
    /// An entry in the books.
    pub entry: Option<String>,
    /// Another row waiting: of the other kind, or a statement's row of
    /// another upload than a statement's row (021).
    pub row: Option<String>,
}

type Alike<'a> = (&'a str, chrono::NaiveDate, rust_decimal::Decimal, &'a str);

/// A line of an entry in the books that a row may be alike: its entry,
/// whether it is a bank feed's row's, and for each statement's row it is,
/// the uploads of that row; none for a row this server's statements don't
/// have.
struct Line<'a> {
    entry: &'a str,
    feed: bool,
    statements: Vec<Option<&'a Vec<String>>>,
}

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
/// Since 021, for a statement's row: an entry booked from, or matched to,
/// a statement's row of another upload is the same payment come twice too,
/// and so is a statement's row among `waiting`, alike, of another upload
/// (`remembered` says which uploads each of this server's rows is of). And
/// where nothing alike was found for it, the row it met
/// ([`Waiting::met`]): that row while it waits, or the entry that has its
/// link, a voided one aside. Not beside anything alike: the two would be
/// two payments.
///
/// A line a row was matched to is compared by the bank's own date for
/// the row, not by its entry's (021), for rows of either kind, and is found
/// whatever its entry's date.
///
/// The books are read once for the days of the page, whatever it holds;
/// the entries a row was matched to are gone through beside; and the books
/// are read once more when a row of the page met a row that waits no more.
pub(super) fn looks_like<'a>(
    read_model: &'a ReadModel,
    page: &'a [Waiting],
    waiting: &'a [Waiting],
    remembered: &'a HashMap<String, Vec<String>>,
) -> HashMap<String, LooksLike> {
    let mut found: HashMap<String, LooksLike> = HashMap::new();
    let page = page.iter().filter(|row| !row.amount.is_zero());
    let page: Vec<&Waiting> = page.collect();
    // The other rows waiting, by what each is.
    let mut rows: HashMap<Alike<'_>, Vec<&Waiting>> = HashMap::new();
    let mut waits: HashSet<&str> = HashSet::new();
    for row in waiting {
        rows.entry(alike(row)).or_default().push(row);
        waits.insert(row.identifier.as_str());
    }
    // The books: the entries dated within the days the page's rows span,
    // for their lines on its accounts; and the entries a row was matched
    // to, whatever their dates, for the lines the rows are on.
    let accounts: HashSet<&str> = page.iter().map(|row| row.ledger_account.as_str()).collect();
    let dates = page.iter().map(|row| row.date);
    let span = dates.clone().min().zip(dates.max());
    let mut entries: HashMap<Alike<'_>, Vec<Line<'_>>> = HashMap::new();
    // The lines of `entry` a row may be alike: every line but one a row was
    // matched to, or only those (`matched`). A matched line is the bank's
    // row, of the bank's own date for it (021): a cheque typed on the 9th
    // and matched to a row of the 11th is the payment of the 11th.
    let mut read = |entry: &'a IndexedTransaction, matched: bool| {
        let transaction = &entry.transaction;
        // Which of its lines are a bank's, by the books' one rule (018
        // unit 3): the first of an entry booked from a row, and any line
        // a row was matched to.
        let bank = ledger::corrections::bank_lines(transaction);
        let of = |place: usize, prefix: &str| {
            let mut lines = bank.iter().filter(|line| line.place == place);
            lines.any(|line| line.link.starts_with(prefix))
        };
        // The statement's rows the line is of, each with its uploads.
        // One this server doesn't have has none: an entry booked from
        // it is no row of its own, but the payment a row here may be.
        let of_rows = |place: usize| -> Vec<Option<&Vec<String>>> {
            let lines = bank.iter().filter(|line| line.place == place);
            let rows = lines.filter_map(|line| line.link.strip_prefix(STATEMENT_LINK_PREFIX));
            rows.map(|row| remembered.get(row)).collect()
        };
        for (place, line) in transaction.postings.iter().enumerate() {
            let Some(account) = accounts.get(line.account.as_str()) else {
                continue;
            };
            let Some(amount) = &line.amount else {
                continue;
            };
            let mut its_rows = bank.iter().filter(|line| line.place == place);
            let its_row = its_rows.find(|line| line.matched);
            if its_row.is_some() != matched {
                continue;
            }
            let its_row = its_row.and_then(|line| bank_row(transaction, line));
            let date = its_row.map_or(transaction.date, |row| row.date);
            let what = (
                *account,
                date,
                amount.number.normalize(),
                amount.currency.as_str(),
            );
            // Whether this line is a row's already, of each kind: a row
            // of that kind alike is then another payment.
            let line = Line {
                entry: entry.transaction_identifier.as_str(),
                feed: of(place, BANK_LINK_PREFIX),
                statements: of_rows(place),
            };
            entries.entry(what).or_default().push(line);
        }
    };
    if let Some((from, to)) = span {
        let filter = JournalFilter {
            from: Some(from),
            to: Some(to),
            ..JournalFilter::default()
        };
        let dated = read_model.journal_page(&filter, false, usize::MAX, 0);
        for entry in dated.entries {
            read(entry, false);
        }
        // An entry may be matched to a row of any day: the versions with a
        // matched line are few, and kept apart.
        let matched = read_model.matched_versions();
        for entry in matched.filter(|entry| read_model.counts(&entry.transaction_identifier)) {
            read(entry, true);
        }
    }
    // The rows that rows of the page met and that wait no more: the entries
    // that have their links, in one more read of the books, whatever the
    // entries' dates.
    let met = page.iter().filter_map(|row| row.met.as_deref());
    let met = met.filter(|met| !waits.contains(met));
    let links: HashSet<String> = met
        .map(|met| format!("{STATEMENT_LINK_PREFIX}{met}"))
        .collect();
    let mut booked: HashMap<&str, &str> = HashMap::new();
    if !links.is_empty() {
        let filter = JournalFilter {
            any_link: Some(&links),
            ..JournalFilter::default()
        };
        let read = read_model.journal_page(&filter, false, usize::MAX, 0);
        for entry in read.entries {
            if ledger::corrections::is_voided(&entry.transaction) {
                continue;
            }
            let rows = entry.transaction.links.iter();
            for row in rows.filter_map(|link| link.strip_prefix(STATEMENT_LINK_PREFIX)) {
                booked.insert(row, entry.transaction_identifier.as_str());
            }
        }
    }
    for row in page {
        let what = alike(row);
        let entry = entries.get(&what).and_then(|alike| {
            let mut others = alike.iter();
            let other = others.find(|line| {
                if row.statement {
                    // Another payment only where the line is a row's here,
                    // of an upload this row is of too.
                    let mut theirs = line.statements.iter();
                    theirs.all(|uploads| uploads.is_none_or(|uploads| row.is_apart_from(uploads)))
                } else {
                    !line.feed
                }
            });
            other.map(|line| line.entry.to_owned())
        });
        let other = rows.get(&what).and_then(|alike| {
            let mut others = alike.iter();
            let other = others.find(|other| {
                // Of the other kind; or two statements' rows of no upload
                // in common. Two of a bank feed's are two payments.
                let both_statements = row.statement && other.statement;
                let another = other.identifier != row.identifier;
                other.statement != row.statement
                    || (both_statements && another && row.is_apart_from(&other.uploads))
            });
            other.map(|other| other.identifier.clone())
        });
        // The row whose bank id it has, where nothing is alike: itself
        // while it waits, the entry booked from it afterwards. Not beside
        // something alike, which would be another payment's.
        let met = row
            .met
            .as_deref()
            .filter(|_| entry.is_none() && other.is_none());
        let still_waits = |met: &&str| waits.contains(*met);
        let other = other.or_else(|| met.filter(still_waits).map(str::to_owned));
        let its_entry = || booked.get(met?).map(|entry| (*entry).to_owned());
        let entry = entry.or_else(its_entry);
        if entry.is_some() || other.is_some() {
            let looks = LooksLike { entry, row: other };
            found.insert(row.identifier.clone(), looks);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use rust_decimal_macros::dec;

    use super::*;

    fn row(
        identifier: &str,
        upload: Option<&str>,
        account: &str,
        day: u32,
        amount: rust_decimal::Decimal,
    ) -> Waiting {
        Waiting {
            identifier: identifier.to_owned(),
            statement: upload.is_some(),
            ledger_account: account.to_owned(),
            date: chrono::NaiveDate::from_ymd_opt(2026, 3, day).expect("a date"),
            amount,
            currency: "USD".to_owned(),
            uploads: upload.into_iter().map(str::to_owned).collect(),
            met: None,
        }
    }

    /// 021 changes nothing for a bank feed's rows. Two of them alike, both
    /// waiting, are two payments, marked for neither. One alike the bank's
    /// line of an entry booked from the feed is another payment; one alike
    /// the other side of that entry, a transfer, is marked with it. And a
    /// statement's row alike is the same payment come twice, each way.
    ///
    /// Bug-catch: SR-R12 (two of a bank feed's rows alike marked for each
    /// other), IM-R125 (a transfer's other side not marked).
    #[test]
    fn a_bank_feeds_rows_are_marked_as_before() {
        let books = "2026-01-01 open Assets:Checking USD\n\
            2026-01-01 open Assets:Savings USD\n\n\
            2026-03-09 * \"To savings\" ^plaid-t1\n  \
            Assets:Checking  -500.00 USD\n  \
            Assets:Savings  500.00 USD\n";
        let directives = ledger::parse::parse_file(books).expect("the books");
        let read_model = ReadModel::build(&directives);
        let remembered = HashMap::new();
        let mut rows = vec![
            row("t2", None, "Assets:Savings", 9, dec!(500)),
            row("t3", None, "Assets:Checking", 9, dec!(-500)),
            row("t4", None, "Assets:Cash", 10, dec!(-4.50)),
            row("t5", None, "Assets:Cash", 10, dec!(-4.5)),
        ];
        let looks = looks_like(&read_model, &rows, &rows, &remembered);
        let marked: Vec<&String> = looks.keys().collect();
        assert_eq!(marked, ["t2"], "{looks:?}");
        assert!(looks["t2"].entry.is_some() && looks["t2"].row.is_none());

        // A statement's row alike the two coffees: each of the three is
        // marked, the feed's with the statement's and not with each other.
        rows.push(row("s1", Some("a"), "Assets:Cash", 10, dec!(-4.50)));
        let looks = looks_like(&read_model, &rows, &rows, &remembered);
        let named = |identifier: &str| looks.get(identifier).and_then(|looks| looks.row.clone());
        assert_eq!(named("t4").as_deref(), Some("s1"));
        assert_eq!(named("t5").as_deref(), Some("s1"));
        assert_eq!(named("s1").as_deref(), Some("t4"));
        assert_eq!(looks.len(), 4, "{looks:?}");
    }
    /// 021: a statement's row against the bank's lines of the books. A line
    /// a row was matched to is the payment of the bank's own day for that
    /// row: a row of that day in another upload is marked with the entry,
    /// one in the matched row's own upload is another payment, and a row of
    /// the entry's own day is none of its. The entry is found though it is
    /// dated two months before every row of the page, and a bank feed's
    /// row of the bank's day is marked with it as well. A row alike
    /// something is not also marked with the row it met. A row that met a row since
    /// booked is marked with the entry that has that row's link, unless the
    /// entry is voided; one that met a row still waiting, with that row.
    ///
    /// Bug-catch: SR-R13 (a matched line compared by its entry's date),
    /// SR-R14 (the books read for the days of the page's rows alone), SR-R9
    /// (the row met not named once booked), SR-R15 (a voided entry named
    /// for the row a row met), SR-R8 (the row met not named while it
    /// waits), SR-R7 (an entry booked from another upload's row not named),
    /// SR-R18 (a row marked with what is alike and with the row it met).
    #[test]
    fn a_statements_row_is_held_against_the_banks_lines_of_the_books() {
        let books = "2026-01-01 open Assets:Checking USD\n\
            2026-01-01 open Expenses:Rent USD\n\n\
            2026-01-15 * \"Cheque 7\" ^bankfile-r1\n  \
            Expenses:Rent  60.00 USD\n  \
            Assets:Checking  -60.00 USD\n    \
            bank-row: \"bankfile-r1\"\n    \
            bank-date: \"2026-03-12\"\n\n\
            2026-02-01 * \"Fee\" ^bankfile-m2\n  \
            Assets:Checking  -1.00 USD\n  \
            Expenses:Rent  1.00 USD\n\n\
            2026-02-02 * \"Fee, voided\" ^bankfile-m3\n  \
            voided: \"true\"\n  \
            Assets:Checking  0.00 USD\n  \
            Expenses:Rent  0.00 USD\n";
        let directives = ledger::parse::parse_file(books).expect("the books");
        let read_model = ReadModel::build(&directives);
        let journal = read_model.journal_page(&JournalFilter::default(), false, usize::MAX, 0);
        let entry = |narration: &str| {
            let mut entries = journal.entries.iter();
            let found =
                entries.find(|entry| entry.transaction.narration.as_deref() == Some(narration));
            found.map(|entry| entry.transaction_identifier.clone())
        };
        assert!(entry("Cheque 7").is_some() && entry("Fee").is_some());
        let of_a = vec!["a".to_owned()];
        let remembered: HashMap<String, Vec<String>> = ["r1", "m2", "m3"]
            .into_iter()
            .map(|row| (row.to_owned(), of_a.clone()))
            .collect();
        const CHECKING: &str = "Assets:Checking";

        // A page of the bank's day alone: the entry is of two months
        // before it. A bank feed's row of that day is held against it too.
        let page = vec![
            row("s2", Some("b"), CHECKING, 12, dec!(-60)),
            row("s3", Some("a"), CHECKING, 12, dec!(-60.00)),
        ];
        let looks = looks_like(&read_model, &page, &page, &remembered);
        assert_eq!(looks.len(), 2, "{looks:?}");
        assert_eq!(looks["s2"].entry, entry("Cheque 7"));
        let feed = vec![row("t9", None, CHECKING, 12, dec!(-60))];
        let looks_to_the_feed = looks_like(&read_model, &feed, &feed, &remembered);
        assert_eq!(looks_to_the_feed["t9"].entry, entry("Cheque 7"));
        // Its like in the other upload, and no entry: the cheque's line is
        // a row of its own upload.
        assert_eq!(looks["s3"].entry, None);
        assert_eq!(looks["s3"].row.as_deref(), Some("s2"));

        let met = |identifier: &str, day: u32, amount, met: &str| Waiting {
            met: Some(met.to_owned()),
            ..row(identifier, Some("c"), CHECKING, day, amount)
        };
        let page = vec![
            row("s2", Some("b"), CHECKING, 12, dec!(-60)),
            row("s4", Some("b"), CHECKING, 5, dec!(-60)),
            // Alike the fee's entry, and of an id that met the cheque's
            // row: marked with the fee alone, not with both.
            Waiting {
                met: Some("s2".to_owned()),
                date: chrono::NaiveDate::from_ymd_opt(2026, 2, 1).expect("a date"),
                ..row("s9", Some("c"), CHECKING, 1, dec!(-1))
            },
            met("s5", 20, dec!(-9), "m2"),
            met("s6", 21, dec!(-8), "m3"),
            met("s7", 22, dec!(-7), "s2"),
            met("s8", 23, dec!(-6), "gone"),
        ];
        let looks = looks_like(&read_model, &page, &page, &remembered);
        let marked = |identifier: &str| looks.get(identifier).cloned().unwrap_or_default();
        assert_eq!(marked("s4"), LooksLike::default());
        let fee = LooksLike {
            entry: entry("Fee"),
            row: None,
        };
        assert_eq!(marked("s5"), fee);
        assert_eq!(marked("s6"), LooksLike::default());
        let waits = LooksLike {
            entry: None,
            row: Some("s2".to_owned()),
        };
        assert_eq!(marked("s7"), waits);
        assert_eq!(marked("s8"), LooksLike::default());
        assert_eq!(marked("s9"), fee);
    }
}
