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
//! A reconciliation is undone (022) by a record of type
//! [`UNDONE_EVENT_TYPE`] that names its id in [`UNDONE`]:
//! `2026-12-28 event "openledger-reconciliation-undone" "Assets:Bank USD, 2
//! reconciliations"`. There is no redo, so an undo stands whatever the order
//! records arrive in.
//!
//! Which lines are reconciled is the fold's
//! ([`crate::cleared_record::ClearedMarks::reconciled_by`]). This module
//! holds the records' words and every reconciliation held, with each
//! account's last statement ([`Statements`]).

use std::collections::{BTreeSet, HashMap};
use std::str::FromStr;

use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::cleared_record::{order_of, MARKED_AT, MAXIMUM_LINES};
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

/// The `event` type of an undo (022):
/// `YYYY-MM-DD event "openledger-reconciliation-undone" "…"`, dated the day
/// it was made.
pub const UNDONE_EVENT_TYPE: &str = "openledger-reconciliation-undone";

/// On an undo (022): the ids of the reconciliations it undoes, the one
/// chosen first, with a space between two.
pub const UNDONE: &str = "undone";

/// On an undo (022): the currency of the statements it undoes.
pub const CURRENCY: &str = "currency";

/// On a reconciliation's record and an undo's: who made it, as `setCleared`
/// writes it (a user id, or `operator`).
pub const BY: &str = "by";

/// The most lines one reconciliation takes, over all its parts.
pub const MAXIMUM_STATEMENT_LINES: usize = 20_000;

/// Whether `directive` is an undo (022).
pub fn is_undo_record(directive: &Directive) -> bool {
    matches!(directive, Directive::Event(event) if event.event_type == UNDONE_EVENT_TYPE)
}

/// What an undo of the reconciliations `undone` of `account` in `currency`
/// says: its description and its keys.
pub fn undo_body(account: &str, currency: &str, undone: &[String]) -> (String, Metadata) {
    let counted = match undone.len() {
        1 => "1 reconciliation".to_owned(),
        count => format!("{count} reconciliations"),
    };
    let description = format!("{account} {currency}, {counted}");
    let mut fields = Metadata::new();
    fields.insert(ACCOUNT.to_owned(), account.to_owned());
    fields.insert(CURRENCY.to_owned(), currency.to_owned());
    fields.insert(UNDONE.to_owned(), undone.join(" "));
    (description, fields)
}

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
    /// Who finished it ([`BY`]): none in a record typed without it (022).
    pub by: Option<String>,
    /// When, in UTC, by the clock of the server it was made on: none in a
    /// record typed without it (022).
    pub at: Option<String>,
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
            by: event.metadata.get(BY).cloned(),
            at: event.metadata.get(MARKED_AT).cloned(),
        })
    }

    /// Whether `other` is this statement as another part of its
    /// reconciliation says it: alike in everything, the balance written
    /// alike too.
    fn is_same(&self, other: &Self) -> bool {
        let scale = |statement: &Self| statement.ending_balance.number.scale();
        self == other && scale(self) == scale(other)
    }

    /// Whether this statement is an account's last rather than `other`: the
    /// later date; of two of one date the higher order; then the lower id,
    /// the higher balance and the balance written with more decimals; then,
    /// of two typed alike but for what else they say (022), the lower
    /// account, currency, who and when: so that every server says the same
    /// of any two.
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
        if written(self) != written(other) {
            return written(self) > written(other);
        }
        let this = (&self.account, &self.ending_balance.currency);
        let that = (&other.account, &other.ending_balance.currency);
        (this, &self.by, &self.at) < (that, &other.by, &other.at)
    }
}

/// A reconciliation held (022): its statement, the lines its records name,
/// and which of its parts are held.
#[derive(Debug, Clone)]
pub struct Held {
    pub statement: Statement,
    /// The lines named by every record of it held, each once, in order. Two
    /// records claiming one part (typed into the `.bean`) both count, as
    /// they do for the lines' marks, whichever arrives first.
    pub names: BTreeSet<String>,
    /// The parts held, counted from 1.
    parts_held: BTreeSet<usize>,
    /// How many parts the reconciliation has, as its records say.
    parts: usize,
}

impl Held {
    /// Whether every part of the reconciliation is held.
    pub fn is_complete(&self) -> bool {
        (1..=self.parts).all(|part| self.parts_held.contains(&part))
    }
}

/// An undo of a reconciliation (022): who made it and when, as the undo
/// says.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Undone {
    pub at: Option<String>,
    pub by: Option<String>,
    /// The undo's own [`crate::access_record::ACCESS_RECORD_NONCE`].
    record: Option<String>,
}

/// Which part of its reconciliation a record is ([`PART`], `2 of 5`): one of
/// one when it doesn't say, or says it in another way.
fn part_of(event: &Event) -> (usize, usize) {
    let said = event.metadata.get(PART).and_then(|part| {
        let (part, parts) = part.split_once(" of ")?;
        let (part, parts) = (part.parse::<usize>().ok()?, parts.parse::<usize>().ok()?);
        let within = (1..=parts).contains(&part);
        let within = within && parts <= self::parts(MAXIMUM_STATEMENT_LINES);
        within.then_some((part, parts))
    });
    said.unwrap_or((1, 1))
}

/// Every reconciliation the records held say (022), with the undos, and the
/// last statement of each account in each currency (020). The same whatever
/// the order the records were taken in.
#[derive(Debug, Clone, Default)]
pub struct Statements {
    held: Vec<Held>,
    /// Where in `held` each reconciliation id is: one place, unless records
    /// typed into the `.bean` give one id to two statements.
    by_identifier: HashMap<String, Vec<usize>>,
    /// Where in `held` each account's reconciliations in each currency are.
    by_account: HashMap<(String, String), Vec<usize>>,
    /// The undone reconciliations, each with the earliest undo naming it.
    undone: HashMap<String, Undone>,
}

impl Statements {
    /// Take the reconciliation's record `event`. Taking one again changes
    /// nothing.
    pub fn take(&mut self, event: &Event) {
        let Some(statement) = Statement::of(event) else {
            return;
        };
        let (part, parts) = part_of(event);
        let places = self.by_identifier.get(&statement.reconciliation);
        let place = places.into_iter().flatten().copied();
        let mut place = place.filter(|place| self.held[*place].statement.is_same(&statement));
        let place = match place.next() {
            Some(place) => place,
            None => {
                let place = self.held.len();
                let currency = statement.ending_balance.currency.clone();
                let account = (statement.account.clone(), currency);
                self.by_account.entry(account).or_default().push(place);
                let identifier = statement.reconciliation.clone();
                self.by_identifier
                    .entry(identifier)
                    .or_default()
                    .push(place);
                self.held.push(Held {
                    statement,
                    names: BTreeSet::new(),
                    parts_held: BTreeSet::new(),
                    parts,
                });
                place
            }
        };
        let held = &mut self.held[place];
        held.parts = held.parts.max(parts);
        held.parts_held.insert(part);
        let names = event.metadata.get(RECONCILED);
        let names = names.into_iter().flat_map(|names| names.split_whitespace());
        let names = names.take(MAXIMUM_LINES).map(str::to_owned);
        held.names.extend(names);
    }

    /// Take the undo `event` (022): each reconciliation it names is undone,
    /// by the earliest undo naming it (its time, then who, then its record),
    /// whatever the order the undos are taken in.
    pub fn take_undo(&mut self, event: &Event) {
        let Some(undone) = event.metadata.get(UNDONE) else {
            return;
        };
        let undo = Undone {
            at: event.metadata.get(MARKED_AT).cloned(),
            by: event.metadata.get(BY).cloned(),
            record: event
                .metadata
                .get(crate::access_record::ACCESS_RECORD_NONCE)
                .cloned(),
        };
        for reconciliation in undone.split_whitespace().take(MAXIMUM_LINES) {
            let held = self.undone.entry(reconciliation.to_owned());
            let held = held.or_insert_with(|| undo.clone());
            if undo < *held {
                *held = undo.clone();
            }
        }
    }

    /// The undo of the reconciliation `reconciliation`, if one names it.
    pub fn undone(&self, reconciliation: &str) -> Option<&Undone> {
        self.undone.get(reconciliation)
    }

    /// The reconciliation `reconciliation`: of two statements typed with
    /// one id, the one that would be the account's last.
    pub fn held(&self, reconciliation: &str) -> Option<&Held> {
        let places = self.by_identifier.get(reconciliation)?;
        let held = places.iter().map(|place| &self.held[*place]);
        held.reduce(|one, other| {
            if other.statement.is_after(&one.statement) {
                other
            } else {
                one
            }
        })
    }

    /// The reconciliations of `account` in `currency` that no undo names.
    fn standing(&self, account: &str, currency: &str) -> impl Iterator<Item = &Held> {
        let place = (account.to_owned(), currency.to_owned());
        let places = self.by_account.get(&place).into_iter().flatten();
        let held = places.map(|place| &self.held[*place]);
        held.filter(|held| !self.undone.contains_key(&held.statement.reconciliation))
    }

    /// The last statement `account` was reconciled to in `currency`: of
    /// its reconciliations that aren't undone (022), the latest (020).
    pub fn last(&self, account: &str, currency: &str) -> Option<&Statement> {
        self.last_held(account, currency)
            .map(|held| &held.statement)
    }

    /// The last reconciliation of `account` in `currency` (022), as
    /// [`Self::last`] says its statement.
    pub fn last_held(&self, account: &str, currency: &str) -> Option<&Held> {
        let standing = self.standing(account, currency);
        standing.reduce(|one, other| {
            if other.statement.is_after(&one.statement) {
                other
            } else {
                one
            }
        })
    }

    /// Whether `held` is the one its id names in its account and currency
    /// (022): of two statements of one account typed with one id, the one
    /// that would be the account's last, as [`Self::last`] says it. Each
    /// account counts apart, as 020's last statement does: every record
    /// typed without an id has the id "", in whatever account.
    fn names_itself(&self, held: &Held) -> bool {
        let statement = &held.statement;
        let places = self.by_identifier.get(&statement.reconciliation);
        let alike = places.into_iter().flatten().map(|place| &self.held[*place]);
        let mut alike = alike.filter(|other| {
            let other = &other.statement;
            other.account == statement.account
                && other.ending_balance.currency == statement.ending_balance.currency
        });
        !alike.any(|other| other.statement.is_after(statement))
    }

    /// The reconciliations of `account` (022) in `currency`, or in every
    /// currency: undone ones too, the latest first, by the rule that says
    /// an account's last.
    pub fn of_account(&self, account: &str, currency: Option<&str>) -> Vec<&Held> {
        let places = self.by_account.iter().filter(|((named, held), _)| {
            named == account && currency.is_none_or(|currency| currency == held)
        });
        let held = places.flat_map(|(_, places)| places.iter().map(|place| &self.held[*place]));
        let mut held: Vec<&Held> = held.filter(|held| self.names_itself(held)).collect();
        held.sort_by(|one, other| latest_first(&one.statement, &other.statement));
        held
    }

    /// Each account's last reconciliation in each currency (022), undone
    /// ones passed over: by account, then currency.
    pub fn last_of_each(&self) -> Vec<&Held> {
        let mut accounts: Vec<&(String, String)> = self.by_account.keys().collect();
        accounts.sort();
        let last = accounts.into_iter();
        let last = last.filter_map(|(account, currency)| self.last_held(account, currency));
        last.collect()
    }

    /// What undoing the reconciliation `reconciliation` takes (022): it,
    /// then every later reconciliation of its account in its currency that
    /// isn't undone, from the earliest. Empty for an id not held, or one
    /// undone.
    pub fn undo_takes(&self, reconciliation: &str) -> Vec<&Held> {
        let Some(chosen) = self.held(reconciliation) else {
            return Vec::new();
        };
        if self.undone.contains_key(reconciliation) {
            return Vec::new();
        }
        let statement = &chosen.statement;
        let account = (&statement.account, &statement.ending_balance.currency);
        let standing = self.standing(account.0, account.1);
        let mut later: Vec<&Held> = standing
            .filter(|held| held.statement.reconciliation != reconciliation)
            .filter(|held| held.statement.is_after(statement))
            .collect();
        later.sort_by(|one, other| {
            let (one, other) = (&one.statement, &other.statement);
            if one.is_after(other) {
                std::cmp::Ordering::Greater
            } else if other.is_after(one) {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        });
        let mut takes = vec![chosen];
        takes.extend(later);
        takes
    }
}

/// `one` before `other` when it is the later statement (022): the order
/// history lists an account's reconciliations in.
fn latest_first(one: &Statement, other: &Statement) -> std::cmp::Ordering {
    if one.is_after(other) {
        std::cmp::Ordering::Less
    } else if other.is_after(one) {
        std::cmp::Ordering::Greater
    } else {
        std::cmp::Ordering::Equal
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

    /// An undo of `undone`, made `at` by `by`.
    fn undo(undone: &[&str], at: &str, by: &str) -> Event {
        let (description, mut metadata) = undo_body(
            "Assets:Bank",
            "USD",
            &undone
                .iter()
                .map(|identifier| (*identifier).to_owned())
                .collect::<Vec<_>>(),
        );
        metadata.insert(MARKED_AT.to_owned(), at.to_owned());
        metadata.insert(BY.to_owned(), by.to_owned());
        Event {
            date: NaiveDate::from_ymd_opt(2026, 12, 28).expect("a date"),
            event_type: UNDONE_EVENT_TYPE.to_owned(),
            description,
            metadata,
        }
    }

    /// 022 unit 1: in every order the records arrive in, an undone
    /// statement is passed over for an account's last, and of two undos of
    /// one reconciliation the earlier says who and when. Undoing a
    /// reconciliation takes it and every later one that stands, from the
    /// earliest; one undone takes nothing. A reconciliation of two parts is
    /// complete once both are held, and a part taken twice adds no line.
    ///
    /// Bug-catch: RC-R49 (an undone statement an account's last), RC-R65
    /// (the undo taken last says who undid), RC-R66 (an undo that takes the
    /// later ones in the order they arrived).
    #[test]
    fn an_undone_statement_is_passed_over_in_every_order_of_arrival() {
        let november = record((2026, 11, 30), 1, "nov", "100.00");
        let december = record((2026, 12, 31), 2, "dec", "250.00");
        let january = record((2027, 1, 31), 3, "jan", "260.00");
        let later = undo(&["dec", "jan"], "2026-12-28T10:00:00Z", "ana");
        let earlier = undo(&["jan"], "2026-12-27T09:00:00Z", "wes");
        let records = [&november, &december, &january, &later, &earlier];
        for start in 0..records.len() {
            let mut statements = Statements::default();
            for place in 0..records.len() {
                let event = records[(start + place) % records.len()];
                if event.event_type == UNDONE_EVENT_TYPE {
                    statements.take_undo(event);
                } else {
                    statements.take(event);
                }
            }
            let last = statements.last("Assets:Bank", "USD").expect("a statement");
            assert_eq!(last.reconciliation, "nov", "from {start}");
            let undone = statements.undone("jan").expect("undone");
            assert_eq!(undone.by.as_deref(), Some("wes"), "from {start}");
            assert_eq!(
                statements
                    .undone("dec")
                    .and_then(|undone| undone.by.as_deref()),
                Some("ana")
            );
            assert!(statements.undo_takes("dec").is_empty(), "from {start}");
            let takes = statements.undo_takes("nov");
            assert_eq!(takes.len(), 1, "from {start}");
        }

        // Before any undo: November takes December and January, in order.
        for order in [
            [&january, &november, &december],
            [&december, &january, &november],
        ] {
            let mut statements = Statements::default();
            order.into_iter().for_each(|event| statements.take(event));
            let takes = statements.undo_takes("nov");
            let taken: Vec<&str> = takes
                .iter()
                .map(|held| held.statement.reconciliation.as_str())
                .collect();
            assert_eq!(taken, ["nov", "dec", "jan"]);
            assert!(statements.undo_takes("none").is_empty());
        }

        // Two parts: complete once both are held, each line once.
        let part = |place: (usize, usize), name: &str| {
            let (description, mut metadata) = body(
                "big",
                place,
                "Assets:Bank",
                &amount("10.00"),
                &[name.to_owned()],
                2,
            );
            metadata.insert(MARK_ORDER.to_owned(), "5".to_owned());
            Event {
                date: NaiveDate::from_ymd_opt(2026, 12, 31).expect("a date"),
                event_type: RECONCILED_EVENT_TYPE.to_owned(),
                description,
                metadata,
            }
        };
        let first = part((1, 2), "aa:1:4:USD:Assets:Bank");
        let second = part((2, 2), "bb:1:6:USD:Assets:Bank");
        let mut statements = Statements::default();
        statements.take(&first);
        statements.take(&first);
        let held = statements.held("big").expect("held");
        assert!(!held.is_complete());
        assert_eq!(held.names.len(), 1);
        statements.take(&second);
        let held = statements.held("big").expect("held");
        assert!(held.is_complete());
        assert_eq!(held.names.len(), 2);
    }

    /// 022 unit 1: records typed into the `.bean` read alike on every
    /// server, whatever the order they arrive in. Two records claiming one
    /// part of a reconciliation both name its lines, as they do for the
    /// lines' marks; of two reconciliations alike but for who finished
    /// them, the same one is the reconciliation, the account's last and,
    /// in history, the one listed (unit 2), each account counting apart;
    /// and a line named with an amount past the cap is no amount to add up.
    ///
    /// Bug-catch: RC-R67 (a second record of one part left unread), RC-R68
    /// (of two statements alike but for who finished them, the one taken
    /// first), RC-R69 (a line named past the amount cap added up), RC-R88
    /// (two statements typed with one id both listed), RC-R94 (statements
    /// of two accounts typed with one id counted as one).
    #[test]
    fn records_typed_alike_read_alike_in_every_order_of_arrival() {
        let typed = |reconciliation: &str, place: (usize, usize), name: &str, by: &str| {
            let (description, mut metadata) = body(
                reconciliation,
                place,
                "Assets:Bank",
                &amount("10.00"),
                &[name.to_owned()],
                2,
            );
            metadata.insert(MARK_ORDER.to_owned(), "5".to_owned());
            metadata.insert(BY.to_owned(), by.to_owned());
            Event {
                date: NaiveDate::from_ymd_opt(2026, 12, 31).expect("a date"),
                event_type: RECONCILED_EVENT_TYPE.to_owned(),
                description,
                metadata,
            }
        };
        let first = typed("big", (1, 2), "aa:1:4:USD:Assets:Bank", "ana");
        let rival = typed("big", (1, 2), "cc:1:2:USD:Assets:Bank", "ana");
        let second = typed("big", (2, 2), "bb:1:6:USD:Assets:Bank", "ana");
        let orders = [
            [&first, &rival, &second],
            [&first, &second, &rival],
            [&rival, &first, &second],
            [&rival, &second, &first],
            [&second, &first, &rival],
            [&second, &rival, &first],
        ];
        for order in orders {
            let mut statements = Statements::default();
            order.into_iter().for_each(|event| statements.take(event));
            let held = statements.held("big").expect("held");
            let names: Vec<&str> = held.names.iter().map(String::as_str).collect();
            let expected = [
                "aa:1:4:USD:Assets:Bank",
                "bb:1:6:USD:Assets:Bank",
                "cc:1:2:USD:Assets:Bank",
            ];
            assert_eq!(names, expected);
            assert!(held.is_complete());
        }

        let by_ana = typed("twice", (1, 1), "aa:1:4:USD:Assets:Bank", "ana");
        let by_wes = typed("twice", (1, 1), "aa:1:4:USD:Assets:Bank", "wes");
        for order in [[&by_ana, &by_wes], [&by_wes, &by_ana]] {
            let mut statements = Statements::default();
            order.into_iter().for_each(|event| statements.take(event));
            let held = statements.held("twice").expect("held");
            assert_eq!(held.statement.by.as_deref(), Some("ana"));
            let last = statements.last("Assets:Bank", "USD").expect("a statement");
            assert_eq!(last.by.as_deref(), Some("ana"));
            // Listed once: the one the id names.
            let listed = statements.of_account("Assets:Bank", None);
            let listed: Vec<Option<&str>> = listed
                .iter()
                .map(|held| held.statement.by.as_deref())
                .collect();
            assert_eq!(listed, [Some("ana")]);
        }

        // Typed without an id, one statement in each of two accounts: each
        // is its account's, listed, and its last.
        let without_identifier = |account: &str| {
            let mut event = record((2026, 12, 31), 0, "", "10.00");
            event.metadata.remove(RECONCILIATION);
            event
                .metadata
                .insert(ACCOUNT.to_owned(), account.to_owned());
            event
        };
        let (bank, card) = (
            without_identifier("Assets:Bank"),
            without_identifier("Liabilities:Card"),
        );
        for order in [[&bank, &card], [&card, &bank]] {
            let mut statements = Statements::default();
            order.into_iter().for_each(|event| statements.take(event));
            for account in ["Assets:Bank", "Liabilities:Card"] {
                assert_eq!(statements.of_account(account, None).len(), 1, "{account}");
                assert!(statements.last(account, "USD").is_some(), "{account}");
            }
            assert_eq!(statements.last_of_each().len(), 2);
        }

        let past_the_cap = "aa:1:2000000000000000000000:USD:Assets:Bank";
        assert_eq!(crate::cleared_record::amount_named(past_the_cap), None);
        let named = crate::cleared_record::amount_named("aa:1:-900:USD:Assets:Bank");
        assert_eq!(named, Some((Decimal::from(-900), "USD")));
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
