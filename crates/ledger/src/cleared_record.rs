//! Cleared marks (`docs/build-log/019-cleared-marks`): which lines of the
//! books the bank, the card or the lender has shown.
//!
//! A mark is an `event` directive of type [`CLEARED_EVENT_TYPE`] that names
//! the lines it marks ([`CLEARED`]) and those it takes the mark off
//! ([`UNCLEARED`]): `2026-12-23 event "openledger-cleared" "2 marked, 1
//! unmarked"`. It is signed, replicated and verified like every other
//! record, changes no balance, and changes no entry: the entry keeps its
//! txid and gets no new version.
//!
//! A line is named by what it is, not where it is ([`line_name`]): its entry,
//! its account, its amount, and which of the entry's lines alike it is. No
//! version is in the name, so a record means the same on a server that
//! doesn't have the entry yet, and after any edit. A line whose account or
//! amount an edit changes no longer has the name that was marked; edited
//! back, it has it again.
//!
//! Of the records that name one line, the latest says whether it is marked
//! ([`ClearedMarks`]): the one with the highest [`MARK_ORDER`], and of two
//! with one order, the one that takes the mark off. Every server folds them
//! to the same marks, whatever the order they arrive in. Nothing of a
//! record's envelope or its id is read, which two servers can hold
//! differently for one record typed into a `.bean`.

use std::collections::HashMap;

use crate::corrections::{bank_lines, is_voided};
use crate::model::{Amount, Directive, Event, Metadata, Transaction};

/// The `event` type of a record of cleared marks:
/// `YYYY-MM-DD event "openledger-cleared" "…"`.
pub const CLEARED_EVENT_TYPE: &str = "openledger-cleared";

/// On a record of cleared marks: where it stands among the others, from the
/// clock an edit's `edit-order` is from. In the record's body, which its id
/// covers; the envelope's Lamport time isn't covered by a v1 id.
pub const MARK_ORDER: &str = "mark-order";

/// On a record of cleared marks: when it was made, in UTC.
pub const MARKED_AT: &str = "at";

/// On a record of cleared marks: the names of the lines it marks, with a
/// space between two.
pub const CLEARED: &str = "cleared";

/// On a record of cleared marks: the names of the lines it takes the mark
/// off, with a space between two.
pub const UNCLEARED: &str = "uncleared";

/// The most lines one record names.
pub const MAXIMUM_LINES: usize = 1_000;

/// The highest [`MARK_ORDER`] a record can have: the clock's own ceiling.
pub const MAXIMUM_ORDER: u64 = crate::service::LAMPORT_CEILING;

/// Whether `directive` is a record of cleared marks.
pub fn is_cleared_record(directive: &Directive) -> bool {
    matches!(directive, Directive::Event(event) if event.event_type == CLEARED_EVENT_TYPE)
}

/// Whether a line on `account` can be marked: an asset's or a liability's,
/// where a statement exists to clear it against.
pub fn is_clearable_account(account: &str) -> bool {
    let root = account.split(':').next().unwrap_or(account);
    matches!(root, "Assets" | "Liabilities")
}

/// What makes two lines of one entry alike: the account, and the amount
/// written one way (`900.0` and `900.00` are one amount).
fn kind(account: &str, amount: &Amount) -> String {
    let number = amount.number.normalize();
    format!("{number}:{}:{account}", amount.currency)
}

/// The name of a line of the entry `entry_identifier` (its first version's
/// txid): the `alike`th, counted from 1, of its lines on `account` of
/// `amount`. No name holds a space.
pub fn line_name(entry_identifier: &str, alike: usize, account: &str, amount: &Amount) -> String {
    name_of(entry_identifier, alike, &kind(account, amount))
}

/// The name of the `alike`th line of `kind` of the entry `entry_identifier`.
fn name_of(entry_identifier: &str, alike: usize, kind: &str) -> String {
    format!("{entry_identifier}:{alike}:{kind}")
}

/// The name of each line of `entry`, a version of the entry
/// `entry_identifier`. None for a line that has no amount.
pub fn line_names(entry_identifier: &str, entry: &Transaction) -> Vec<Option<String>> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let named = entry.postings.iter().map(|posting| {
        let amount = posting.amount.as_ref()?;
        let kind = kind(&posting.account, amount);
        let alike = seen.entry(kind.clone()).or_default();
        *alike += 1;
        Some(name_of(entry_identifier, *alike, &kind))
    });
    named.collect()
}

/// What a record that marks the lines named in `marked` and takes the mark
/// off those in `unmarked` says of them: its description, and its two keys,
/// one left out where it would name nothing.
pub fn body(marked: &[String], unmarked: &[String]) -> (String, Metadata) {
    let mut fields = Metadata::new();
    for (key, names) in [(CLEARED, marked), (UNCLEARED, unmarked)] {
        if !names.is_empty() {
            fields.insert(key.to_owned(), names.join(" "));
        }
    }
    let description = format!("{} marked, {} unmarked", marked.len(), unmarked.len());
    (description, fields)
}

/// What the latest record naming a line says of it.
#[derive(Debug, Clone)]
struct Latest {
    order: u64,
    cleared: bool,
}

/// The marks every record of cleared marks held adds up to: for each line
/// named, what the latest record naming it says. The same whatever the order
/// the records were taken in.
#[derive(Debug, Clone, Default)]
pub struct ClearedMarks {
    latest: HashMap<String, Latest>,
}

impl ClearedMarks {
    /// Take the record `event`. Taking one again changes nothing. A record
    /// without a [`MARK_ORDER`], as one typed into the `.bean` has, stands
    /// before every other, and so does one whose order is past
    /// [`MAXIMUM_ORDER`], which no later record could follow. Of two records
    /// of one order naming a line, the one that takes the mark off says; so
    /// a line one record both marks and unmarks is unmarked. Only a record's
    /// first [`MAXIMUM_LINES`] names count, the marked before the unmarked:
    /// no record this node writes has more.
    pub fn take(&mut self, event: &Event) {
        let order = event.metadata.get(MARK_ORDER);
        let order = order.and_then(|order| order.parse::<u64>().ok());
        let order = order.filter(|order| *order <= MAXIMUM_ORDER).unwrap_or(0);
        let mut left = MAXIMUM_LINES;
        for (key, cleared) in [(CLEARED, true), (UNCLEARED, false)] {
            let Some(names) = event.metadata.get(key) else {
                continue;
            };
            for name in names.split_whitespace().take(left) {
                left -= 1;
                let held = self.latest.get(name);
                let cleared = match held {
                    Some(held) if held.order > order => continue,
                    Some(held) if held.order == order => held.cleared && cleared,
                    _ => cleared,
                };
                let latest = Latest { order, cleared };
                self.latest.insert(name.to_owned(), latest);
            }
        }
    }

    /// Whether the latest record naming the line `name` marks it.
    pub fn marks(&self, name: &str) -> bool {
        self.latest.get(name).is_some_and(|latest| latest.cleared)
    }

    /// The least order a record must have to say, after every record held,
    /// whether the lines `names` are marked: one past the highest order any
    /// record naming one of them has.
    pub fn order_after<'a>(&self, names: impl Iterator<Item = &'a String>) -> u64 {
        let held = names.filter_map(|name| self.latest.get(name));
        let latest = held.map(|held| held.order).max();
        latest.map_or(0, |latest| latest.saturating_add(1))
    }

    /// How many lines some record names.
    pub fn named(&self) -> usize {
        self.latest.len()
    }

    /// Which lines of `entry` are cleared, `entry` being the current version
    /// of the entry `entry_identifier`: none of a voided entry's; a line a
    /// bank row is on (018); and a line on an asset or a liability account
    /// that the latest record naming it marks.
    ///
    /// The one rule for "this line is cleared": every read, and the call
    /// that marks, go by it. It reads a record's names by the account rule
    /// too, so a record naming an expense line, typed into the `.bean` or
    /// sent by a peer, marks nothing.
    pub fn lines(&self, entry_identifier: &str, entry: &Transaction) -> Vec<bool> {
        if is_voided(entry) {
            return vec![false; entry.postings.len()];
        }
        let names = line_names(entry_identifier, entry);
        let marked = names.iter().zip(&entry.postings).map(|(name, posting)| {
            let name = name
                .as_ref()
                .filter(|_| is_clearable_account(&posting.account));
            name.is_some_and(|name| self.marks(name))
        });
        let mut cleared: Vec<bool> = marked.collect();
        for line in bank_lines(entry) {
            if let Some(is_cleared) = cleared.get_mut(line.place) {
                *is_cleared = true;
            }
        }
        cleared
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corrections::{BANK_ROW, VOIDED};
    use crate::model::{Flag, Posting};
    use chrono::NaiveDate;
    use rust_decimal::Decimal;
    use std::str::FromStr;

    const ENTRY: &str = "aa11";

    fn line(account: &str, number: &str) -> Posting {
        Posting {
            account: account.to_owned(),
            amount: Some(Amount {
                number: Decimal::from_str(number).expect("a number"),
                currency: "USD".to_owned(),
            }),
            cost: None,
            price: None,
            metadata: Metadata::new(),
        }
    }

    fn entry(lines: Vec<Posting>) -> Transaction {
        Transaction {
            date: NaiveDate::from_ymd_opt(2026, 3, 1).expect("a date"),
            flag: Flag::Complete,
            payee: None,
            narration: Some("Rent".to_owned()),
            tags: Vec::new(),
            links: Vec::new(),
            postings: lines,
            metadata: Metadata::new(),
        }
    }

    fn rent(number: &str) -> Transaction {
        let other = number.trim_start_matches('-');
        entry(vec![
            line("Expenses:Rent", other),
            line("Assets:Bank", number),
        ])
    }

    fn record(order: Option<u64>, cleared: &[&str], uncleared: &[&str]) -> Event {
        let mut metadata = Metadata::new();
        if let Some(order) = order {
            metadata.insert(MARK_ORDER.to_owned(), order.to_string());
        }
        for (key, names) in [(CLEARED, cleared), (UNCLEARED, uncleared)] {
            if !names.is_empty() {
                metadata.insert(key.to_owned(), names.join(" "));
            }
        }
        Event {
            date: NaiveDate::from_ymd_opt(2026, 12, 23).expect("a date"),
            event_type: CLEARED_EVENT_TYPE.to_owned(),
            description: "marks".to_owned(),
            metadata,
        }
    }

    fn bank_line_name() -> String {
        line_names(ENTRY, &rent("-900.00"))[1]
            .clone()
            .expect("a name")
    }

    /// 019 unit 1: a line's name is its entry, which of the lines alike it
    /// is, its amount written one way, its currency and its account; two
    /// lines alike are told apart by their order, and a line with no amount
    /// has no name.
    ///
    /// Bug-catch: CM-R1 (an amount named as written: `900.0` and `900.00`
    /// two names), CM-R2 (two lines alike given one name).
    #[test]
    fn a_line_is_named_by_what_it_is() {
        assert_eq!(bank_line_name(), "aa11:1:-900:USD:Assets:Bank");
        let other_scale = line_names(ENTRY, &rent("-900.0"));
        assert_eq!(other_scale[1].as_deref(), Some(bank_line_name().as_str()));
        assert!(!bank_line_name().contains(char::is_whitespace));

        let mut twice = entry(vec![
            line("Assets:Bank", "-12.00"),
            line("Assets:Bank", "-12"),
            line("Expenses:Office", "24.00"),
        ]);
        let names = line_names(ENTRY, &twice);
        assert_eq!(names[0].as_deref(), Some("aa11:1:-12:USD:Assets:Bank"));
        assert_eq!(names[1].as_deref(), Some("aa11:2:-12:USD:Assets:Bank"));
        twice.postings[2].amount = None;
        assert_eq!(line_names(ENTRY, &twice)[2], None);

        assert!(is_clearable_account("Assets:Bank"));
        assert!(is_clearable_account("Liabilities:Card"));
        assert!(!is_clearable_account("Expenses:Rent"));
        assert!(!is_clearable_account("Income:Sales"));
        assert!(!is_clearable_account("Equity:Opening"));
        assert!(!is_clearable_account("AssetsOther:Bank"));
    }

    /// 019 unit 1: the records fold to the same marks in every order they
    /// can arrive in. Of those naming one line the highest order wins, and of
    /// two of one order the one that unmarks; one without an order stands
    /// first; one taken twice counts once; and a record that marks and
    /// unmarks a line unmarks it.
    ///
    /// Bug-catch: CM-R3 (the last record to arrive wins), CM-R4 (two records
    /// of one order settled by which arrived last).
    #[test]
    fn the_latest_record_wins_in_every_order_of_arrival() {
        let name = bank_line_name();
        let other = "bb22:1:-75:USD:Assets:Bank";
        let records = [
            record(None, &[other], &[]),
            record(Some(3), &[name.as_str()], &[]),
            record(Some(5), &[], &[name.as_str(), other]),
            record(Some(7), &[], &[name.as_str()]),
            record(Some(7), &[name.as_str()], &[]),
        ];
        // Every order of the five, by Heap's algorithm.
        let mut order: Vec<usize> = (0..records.len()).collect();
        let mut counters = vec![0; order.len()];
        let mut orders = vec![order.clone()];
        let mut place = 0;
        while place < order.len() {
            if counters[place] < place {
                let swapped = if place % 2 == 0 { 0 } else { counters[place] };
                order.swap(swapped, place);
                orders.push(order.clone());
                counters[place] += 1;
                place = 0;
            } else {
                counters[place] = 0;
                place += 1;
            }
        }
        assert_eq!(orders.len(), 120);
        for order in orders {
            let mut marks = ClearedMarks::default();
            for place in &order {
                marks.take(&records[*place]);
            }
            // Order 7 twice, to mark and to unmark: the one that unmarks says.
            assert!(!marks.marks(&name), "{order:?}");
            assert!(!marks.marks(other), "{order:?}");
            assert_eq!(marks.named(), 2);
        }

        let mut marks = ClearedMarks::default();
        marks.take(&records[1]);
        assert!(marks.marks(&name));
        marks.take(&records[1]);
        assert!(marks.marks(&name));
        let both = record(Some(9), &[name.as_str()], &[name.as_str()]);
        marks.take(&both);
        assert!(!marks.marks(&name));
    }

    /// 019 unit 1: the rule. A marked line of an asset account is cleared;
    /// with its amount edited it isn't, and edited back it is again; its
    /// entry's words and other lines change nothing. A voided entry has no
    /// cleared line. A line a bank row is on is cleared with no record, and
    /// so is the first line of an entry booked from the bank. A record
    /// naming an expense line marks nothing.
    ///
    /// Bug-catch: CM-R5 (a voided entry's marked line read as cleared),
    /// CM-R6 (a bank's line not cleared by itself), CM-R7 (an expense line
    /// a record names read as cleared).
    #[test]
    fn a_line_is_cleared_by_the_one_rule() {
        let name = bank_line_name();
        let expense = line_names(ENTRY, &rent("-900.00"))[0]
            .clone()
            .expect("a name");
        let mut marks = ClearedMarks::default();
        marks.take(&record(Some(1), &[name.as_str(), expense.as_str()], &[]));

        let marked = rent("-900.00");
        assert_eq!(marks.lines(ENTRY, &marked), [false, true]);
        assert_eq!(marks.lines("cc33", &marked), [false, false]);
        assert_eq!(marks.lines(ENTRY, &rent("-950.00")), [false, false]);
        assert_eq!(marks.lines(ENTRY, &rent("-900.0")), [false, true]);
        let mut reworded = rent("-900.00");
        reworded.narration = Some("Rent, March".to_owned());
        reworded.postings[0].account = "Expenses:Office".to_owned();
        reworded.postings.push(line("Expenses:Office", "0.00"));
        assert_eq!(marks.lines(ENTRY, &reworded), [false, true, false]);
        let mut moved = rent("-900.00");
        moved.postings[1].account = "Assets:Savings".to_owned();
        assert_eq!(marks.lines(ENTRY, &moved), [false, false]);

        let mut voided = rent("0.00");
        voided.metadata.insert(VOIDED.to_owned(), "true".to_owned());
        let zero = line_names(ENTRY, &voided)[1].clone().expect("a name");
        marks.take(&record(Some(2), &[zero.as_str()], &[]));
        assert_eq!(marks.lines(ENTRY, &voided), [false, false]);

        // The bank's: a matched row's line, and a booked entry's first.
        let none = ClearedMarks::default();
        let mut matched = rent("-900.00");
        matched.links.push("plaid-t1".to_owned());
        matched.postings[1]
            .metadata
            .insert(BANK_ROW.to_owned(), "plaid-t1".to_owned());
        assert_eq!(none.lines(ENTRY, &matched), [false, true]);
        let mut booked = rent("-900.00");
        booked.postings.swap(0, 1);
        booked.links.push("plaid-t2".to_owned());
        assert_eq!(none.lines(ENTRY, &booked), [true, false]);
        assert_eq!(none.lines(ENTRY, &rent("-900.00")), [false, false]);
    }

    /// 019 unit 1: what a record typed into a `.bean`, or sent by a peer,
    /// can't do. An order past the clock's ceiling stands first, as no order
    /// does, so a later record still says; the order a new record needs is
    /// one past the highest held for its lines; and only a record's first
    /// thousand names count.
    ///
    /// Bug-catch: CM-R23 (an order no record can follow taken as it reads),
    /// CM-R24 (every name of a record taken, however many).
    #[test]
    fn a_record_from_outside_is_held_to_the_limits() {
        let name = bank_line_name();
        let mut marks = ClearedMarks::default();
        marks.take(&record(Some(u64::MAX), &[name.as_str()], &[]));
        assert!(marks.marks(&name));
        assert_eq!(marks.order_after([&name].into_iter()), 1);
        marks.take(&record(Some(1), &[], &[name.as_str()]));
        assert!(!marks.marks(&name));
        marks.take(&record(Some(MAXIMUM_ORDER), &[name.as_str()], &[]));
        assert!(marks.marks(&name));
        assert_eq!(marks.order_after([&name].into_iter()), MAXIMUM_ORDER + 1);
        let unnamed = "zz99:1:-1:USD:Assets:Bank".to_owned();
        assert_eq!(marks.order_after([&unnamed].into_iter()), 0);
        assert_eq!(
            marks.order_after([&unnamed, &name].into_iter()),
            MAXIMUM_ORDER + 1
        );

        let many: Vec<String> = (0..=MAXIMUM_LINES)
            .map(|place| format!("bb22:{place}:-1:USD:Assets:Bank"))
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let mut marks = ClearedMarks::default();
        marks.take(&record(Some(1), &many[..600], &many[600..]));
        assert_eq!(marks.named(), MAXIMUM_LINES);
        assert!(marks.marks(many[599]));
        assert!(!marks.marks(many[MAXIMUM_LINES]));
    }
}
