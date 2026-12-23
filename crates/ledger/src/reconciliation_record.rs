//! Reconciliations (`docs/build-log/020-reconcile-an-account`): an account's
//! lines found on a statement of the bank's, adding up to its ending balance.
//!
//! A reconciliation is an `event` directive of type
//! [`RECONCILED_EVENT_TYPE`], dated the statement's date, that names the
//! account, the statement's ending balance and the lines it reconciles:
//! `2026-12-31 event "openledger-reconciled" "Assets:Bank 4210.55 USD, 37
//! lines"`. It is signed, replicated and verified like every other record,
//! changes no balance, and changes no entry.
//!
//! A line has the name a cleared mark gives it
//! ([`crate::cleared_record::line_name`]), so a line whose account or amount
//! an edit changes is no longer the one reconciled, and edited back it is
//! again. A record names up to [`crate::cleared_record::MAXIMUM_LINES`]
//! lines; a reconciliation of more is written as parts ([`parts`]), one
//! record each, with one [`RECONCILIATION`] id.
//!
//! Which lines are reconciled is the fold's
//! ([`crate::cleared_record::ClearedMarks::take_reconciled`]). This module
//! holds the record's words and an account's last statement
//! ([`Statements`]).

use std::collections::HashMap;
use std::str::FromStr;

use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::cleared_record::{order_of, MAXIMUM_LINES};
use crate::model::{Amount, Directive, Event, Metadata};

/// The `event` type of a reconciliation's record:
/// `YYYY-MM-DD event "openledger-reconciled" "…"`, dated the statement's
/// date.
pub const RECONCILED_EVENT_TYPE: &str = "openledger-reconciled";

/// On a reconciliation's record: the reconciliation's id, the same on each
/// of its parts.
pub const RECONCILIATION: &str = "reconciliation";

/// On a reconciliation's record: which part of the reconciliation it is,
/// `2 of 5`.
pub const PART: &str = "part";

/// On a reconciliation's record: the account reconciled.
pub const ACCOUNT: &str = "account";

/// On a reconciliation's record: the statement's ending balance,
/// `4210.55 USD`.
pub const ENDING_BALANCE: &str = "ending-balance";

/// On a reconciliation's record: the names of the lines it reconciles, with
/// a space between two.
pub const RECONCILED: &str = "reconciled";

/// The most lines one reconciliation takes, over all its parts.
pub const MAXIMUM_STATEMENT_LINES: usize = 20_000;

/// Whether `directive` is a reconciliation's record.
pub fn is_reconciliation_record(directive: &Directive) -> bool {
    matches!(directive, Directive::Event(event) if event.event_type == RECONCILED_EVENT_TYPE)
}

/// How many records a reconciliation of `lines` lines is written as: one for
/// each [`MAXIMUM_LINES`] lines, and one for a statement no line is on.
pub fn parts(lines: usize) -> usize {
    lines.div_ceil(MAXIMUM_LINES).max(1)
}

/// What one part of a reconciliation says: its description and its keys.
/// `names` are this part's lines, `lines` how many the reconciliation has
/// in all; `part` counts from 1.
pub fn body(
    reconciliation: &str,
    (part, parts): (usize, usize),
    account: &str,
    ending_balance: &Amount,
    names: &[String],
    lines: usize,
) -> (String, Metadata) {
    let ending_balance = format!("{} {}", ending_balance.number, ending_balance.currency);
    let description = format!("{account} {ending_balance}, {lines} lines");
    let mut fields = Metadata::new();
    fields.insert(RECONCILIATION.to_owned(), reconciliation.to_owned());
    fields.insert(PART.to_owned(), format!("{part} of {parts}"));
    fields.insert(ACCOUNT.to_owned(), account.to_owned());
    fields.insert(ENDING_BALANCE.to_owned(), ending_balance);
    if !names.is_empty() {
        fields.insert(RECONCILED.to_owned(), names.join(" "));
    }
    (description, fields)
}

/// A statement an account was reconciled to, as a record says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    /// The reconciliation's id.
    pub reconciliation: String,
    pub account: String,
    /// The statement's date: the record's.
    pub date: NaiveDate,
    pub ending_balance: Amount,
    /// The record's [`MARK_ORDER`], read as a mark's is.
    pub order: u64,
}

impl Statement {
    /// The statement the record `event` says, if it says one: it names an
    /// account and an ending balance that reads as a number and a currency.
    pub fn of(event: &Event) -> Option<Self> {
        let account = event.metadata.get(ACCOUNT)?.clone();
        let mut said = event.metadata.get(ENDING_BALANCE)?.split_whitespace();
        let number = Decimal::from_str(said.next()?).ok()?;
        // No amount the books take is past the cap (T76), and one that is
        // couldn't be held against what an account's lines come to.
        if !crate::validate::amount_within_cap(number) {
            return None;
        }
        let currency = said.next()?.to_owned();
        if said.next().is_some() {
            return None;
        }
        let reconciliation = event.metadata.get(RECONCILIATION);
        Some(Self {
            reconciliation: reconciliation.cloned().unwrap_or_default(),
            account,
            date: event.date,
            ending_balance: Amount { number, currency },
            order: order_of(event),
        })
    }

    /// Whether this statement is an account's last rather than `other`: the
    /// later date; of two of one date the higher order; then the lower id,
    /// the higher balance and the balance written with more decimals, so
    /// that every server says the same of two records typed alike.
    fn is_after(&self, other: &Self) -> bool {
        let rank = |statement: &Self| (statement.date, statement.order);
        if rank(self) != rank(other) {
            return rank(self) > rank(other);
        }
        if self.reconciliation != other.reconciliation {
            return self.reconciliation < other.reconciliation;
        }
        let written = |statement: &Self| {
            let number = statement.ending_balance.number;
            (number, number.scale())
        };
        written(self) > written(other)
    }
}

/// The last statement of each account, in each currency, that the
/// reconciliations held say. The same whatever the order the records were
/// taken in.
#[derive(Debug, Clone, Default)]
pub struct Statements {
    last: HashMap<(String, String), Statement>,
}

impl Statements {
    /// Take the record `event`. Taking one again, or another part of its
    /// reconciliation, changes nothing.
    pub fn take(&mut self, event: &Event) {
        let Some(statement) = Statement::of(event) else {
            return;
        };
        let currency = statement.ending_balance.currency.clone();
        let place = (statement.account.clone(), currency);
        let held = self.last.get(&place);
        if held.is_none_or(|held| statement.is_after(held)) {
            self.last.insert(place, statement);
        }
    }

    /// The last statement `account` was reconciled to in `currency`.
    pub fn last(&self, account: &str, currency: &str) -> Option<&Statement> {
        let place = (account.to_owned(), currency.to_owned());
        self.last.get(&place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleared_record::MARK_ORDER;

    fn amount(number: &str) -> Amount {
        Amount {
            number: Decimal::from_str(number).expect("a number"),
            currency: "USD".to_owned(),
        }
    }

    fn record(date: (i32, u32, u32), order: u64, reconciliation: &str, ending: &str) -> Event {
        let (description, mut metadata) = body(
            reconciliation,
            (1, 1),
            "Assets:Bank",
            &amount(ending),
            &["aa11:1:-900.00:USD:Assets:Bank".to_owned()],
            1,
        );
        metadata.insert(MARK_ORDER.to_owned(), order.to_string());
        Event {
            date: NaiveDate::from_ymd_opt(date.0, date.1, date.2).expect("a date"),
            event_type: RECONCILED_EVENT_TYPE.to_owned(),
            description,
            metadata,
        }
    }

    /// A reconciliation's record says its statement, read back as written; a
    /// record with no account, with a balance that isn't a number and a
    /// currency, or with one past what an amount may be, says none. A reconciliation has one record for each 1,000
    /// lines, and one when it has no line.
    /// Bug-catch: RC-R29 (an ending balance read with whatever follows its
    /// currency), RC-R23 (a reconciliation written as one record however
    /// many its lines), RC-R46 (a statement of a balance past any amount
    /// kept as an account's last).
    #[test]
    fn a_record_says_its_statement() {
        let written = record((2026, 12, 31), 7, "9d3e", "4210.55");
        assert_eq!(written.description, "Assets:Bank 4210.55 USD, 1 lines");
        let statement = Statement::of(&written).expect("a statement");
        assert_eq!(statement.reconciliation, "9d3e");
        assert_eq!(statement.account, "Assets:Bank");
        assert_eq!(statement.date, written.date);
        assert_eq!(statement.ending_balance, amount("4210.55"));
        assert_eq!(statement.order, 7);
        assert_eq!(
            written.metadata.get(PART).map(String::as_str),
            Some("1 of 1")
        );

        for (key, said) in [
            (ENDING_BALANCE, "4210.55"),
            (ENDING_BALANCE, "much USD"),
            (ENDING_BALANCE, "4210.55 USD more"),
            (ENDING_BALANCE, "-79000000000000000000000000000 USD"),
        ] {
            let mut other = written.clone();
            other.metadata.insert(key.to_owned(), said.to_owned());
            assert_eq!(Statement::of(&other), None, "{said}");
        }
        let mut nameless = written.clone();
        nameless.metadata.remove(ACCOUNT);
        assert_eq!(Statement::of(&nameless), None);

        assert_eq!([parts(0), parts(1), parts(1_000)], [1, 1, 1]);
        assert_eq!([parts(1_001), parts(20_000)], [2, 20]);
        let (_, quiet) = body("9d3e", (1, 1), "Assets:Bank", &amount("0"), &[], 0);
        assert!(!quiet.contains_key(RECONCILED));
    }

    /// An account's last statement is the one of the latest date, and of
    /// two of one date the one of the higher order, whatever the order the
    /// records arrive in; a statement in another currency, or of another
    /// account, is no part of it.
    /// Bug-catch: RC-R28 (the statement taken last is an account's last),
    /// RC-R37 (of two statements alike but for their ids, the one taken
    /// last), RC-R39 (of two alike but for how the balance is written, the
    /// one taken first).
    #[test]
    fn the_last_statement_is_the_same_in_every_order_of_arrival() {
        let november = record((2026, 11, 30), 9, "bb", "100.00");
        let december = record((2026, 12, 31), 4, "aa", "250.00");
        let again = record((2026, 12, 31), 6, "cc", "260.00");
        let mut euros = record((2026, 12, 31), 8, "dd", "70.00");
        let balance = "70.00 EUR".to_owned();
        euros.metadata.insert(ENDING_BALANCE.to_owned(), balance);
        let records = [&november, &december, &again, &euros];
        for start in 0..records.len() {
            let mut statements = Statements::default();
            for place in 0..records.len() {
                statements.take(records[(start + place) % records.len()]);
            }
            let last = statements.last("Assets:Bank", "USD").expect("a statement");
            assert_eq!(last.reconciliation, "cc", "from {start}");
            let other = statements.last("Assets:Bank", "EUR").expect("a statement");
            assert_eq!(other.reconciliation, "dd", "from {start}");
            assert!(statements.last("Assets:Cash", "USD").is_none());
        }
        // Two typed alike but for the id: the lower id, either way round.
        let twin = record((2026, 12, 31), 6, "ca", "260.00");
        for pair in [[&again, &twin], [&twin, &again]] {
            let mut statements = Statements::default();
            pair.into_iter().for_each(|event| statements.take(event));
            let last = statements.last("Assets:Bank", "USD").expect("a statement");
            assert_eq!(last.reconciliation, "ca");
        }
        // Two alike but for how the balance is written: the one with more
        // decimals, either way round.
        let coarser = record((2026, 12, 31), 6, "cc", "260.0");
        for pair in [[&again, &coarser], [&coarser, &again]] {
            let mut statements = Statements::default();
            pair.into_iter().for_each(|event| statements.take(event));
            let last = statements.last("Assets:Bank", "USD").expect("a statement");
            assert_eq!(last.ending_balance.number.scale(), 2);
        }
    }
}
