//! Closed periods (`docs/build-log/023-closed-periods`): the company's
//! closing date, through which the books are closed to this server's own
//! writes.
//!
//! A move of the closing date is an `event` directive of type
//! [`CLOSING_EVENT_TYPE`], dated the day it is made, naming the date the
//! books are closed through ([`CLOSED_THROUGH`]), or none, the closing date
//! taken off: `2026-12-29 event "openledger-books-closed" "through
//! 2026-11-30"`. It is signed, replicated and verified like every other
//! record, and changes no balance and no entry.
//!
//! Of the moves held, the one with the highest [`CLOSING_ORDER`] says the
//! closing date, and of two with one order, the one with the greater
//! [`crate::access_record::ACCESS_RECORD_NONCE`]: every server folds them to
//! the same date, whatever the order they arrive in. Nothing of a record's
//! envelope or its id is read, which two servers can hold differently for
//! one record typed into a `.bean`.
//!
//! A move that closes the books through a day later than the day after its
//! own is passed over (M-09): a server writes its moves dated its own UTC
//! day, so none of them shuts days to come. A day ahead is taken, for a
//! person whose day is ahead of the server's in UTC. A record dated ahead
//! and closing through that date is taken as any other; an admin's next
//! move comes after it and stands.

use std::collections::BTreeMap;

use chrono::NaiveDate;

use crate::access_record::{is_time, ACCESS_RECORD_NONCE};
use crate::cleared_record::{MARKED_AT, MAXIMUM_ORDER};
use crate::model::{Directive, Event, Metadata};
use crate::reconciliation_record::BY;

/// The `event` type of a move of the closing date:
/// `YYYY-MM-DD event "openledger-books-closed" "…"`.
pub const CLOSING_EVENT_TYPE: &str = "openledger-books-closed";

/// On a move of the closing date: the date the books are closed through,
/// `YYYY-MM-DD`, or empty: the closing date taken off.
pub const CLOSED_THROUGH: &str = "closed-through";

/// On a move of the closing date: where it stands among the others, from
/// the clock an edit's `edit-order` is from. In the record's body, which its
/// id covers.
pub const CLOSING_ORDER: &str = "closing-order";

/// Whether `directive` is a move of the closing date.
pub fn is_closing_record(directive: &Directive) -> bool {
    matches!(directive, Directive::Event(event) if event.event_type == CLOSING_EVENT_TYPE)
}

/// The body of a move: its description and its [`CLOSED_THROUGH`].
pub fn body(closed_through: Option<NaiveDate>) -> (String, Metadata) {
    let description = match closed_through {
        Some(date) => format!("through {date}"),
        None => "open".to_owned(),
    };
    let written = closed_through
        .map(|date| date.to_string())
        .unwrap_or_default();
    let mut fields = Metadata::new();
    fields.insert(CLOSED_THROUGH.to_owned(), written);
    (description, fields)
}

/// Whether a move dated `day` may close the books through `closed_through`:
/// no later than the day after.
pub fn may_close_through(day: NaiveDate, closed_through: NaiveDate) -> bool {
    day.succ_opt()
        .is_some_and(|tomorrow| closed_through <= tomorrow)
}

/// One move of the closing date, as a record says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosingMove {
    /// The date the books are closed through; none: taken off.
    pub closed_through: Option<NaiveDate>,
    /// Where it stands among the moves ([`CLOSING_ORDER`]).
    pub order: u64,
    /// The record's nonce, which tells two moves of one order apart.
    pub record: String,
    /// The user id of who made it; none: the node's operator key, or a
    /// record that doesn't say.
    pub by: Option<String>,
    /// When it was made, in UTC; none: a record typed without it.
    pub at: Option<String>,
    /// The record's own clock (`openledger-lamport`), which tells it from a
    /// change made in the same second (023 unit 3); none: a record without.
    pub clock: Option<u64>,
}

/// A move as history lists it: with the date in force before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosingChange<'a> {
    pub change: &'a ClosingMove,
    /// The closing date before this move; none: every period was open.
    pub previous: Option<NaiveDate>,
}

/// Every move of the closing date held, in order: what they add up to.
#[derive(Debug, Clone, Default)]
pub struct ClosingDates {
    /// By order, then nonce.
    moves: BTreeMap<(u64, String), ClosingMove>,
}

impl ClosingDates {
    /// Take the record `event` if it is a move the rule takes: a date or an
    /// empty [`CLOSED_THROUGH`], no later than the day after its own.
    pub fn take(&mut self, event: &Event) {
        if event.event_type != CLOSING_EVENT_TYPE {
            return;
        }
        let Some(written) = event.metadata.get(CLOSED_THROUGH) else {
            return;
        };
        let closed_through = if written.is_empty() {
            None
        } else {
            match NaiveDate::parse_from_str(written, "%Y-%m-%d") {
                Ok(date) if may_close_through(event.date, date) => Some(date),
                _ => return,
            }
        };
        let order = event.metadata.get(CLOSING_ORDER);
        let order = order.and_then(|order| order.parse::<u64>().ok());
        let order = order.filter(|order| *order <= MAXIMUM_ORDER).unwrap_or(0);
        let record = event.metadata.get(ACCESS_RECORD_NONCE).cloned();
        let record = record.unwrap_or_default();
        let change = ClosingMove {
            closed_through,
            order,
            record: record.clone(),
            by: event.metadata.get(BY).cloned(),
            at: event.metadata.get(MARKED_AT).cloned(),
            clock: event
                .metadata
                .get("openledger-lamport")
                .and_then(|clock| clock.parse().ok()),
        };
        // Two records of one nonce and one order that differ: the later
        // date, then the greater `by`, `at` and clock, so that every server keeps
        // the same move and says the same of it.
        let key = (order, record);
        match self.moves.get(&key) {
            Some(held)
                if (held.closed_through, &held.by, &held.at, held.clock)
                    >= (change.closed_through, &change.by, &change.at, change.clock) => {}
            _ => {
                self.moves.insert(key, change);
            }
        }
    }

    /// The date the books are closed through; none: every period open.
    pub fn closing_date(&self) -> Option<NaiveDate> {
        self.moves
            .values()
            .next_back()
            .and_then(|last| last.closed_through)
    }

    /// The date the books were closed through at `at` (023 unit 2), a time
    /// in UTC as the node writes one, for a change whose record has the
    /// clock `lamport`: of the moves made before it, the one of the highest
    /// order. None: every period was open then. A move that doesn't say
    /// when it was made is no move at any time.
    ///
    /// Times say whole seconds. A move made in the same second as the
    /// change counts as made before it when the change's clock is past the
    /// move record's own (its order when it has none), as it is when the
    /// change's server held the move (023 unit 3), and when the change has
    /// no clock; else after it, as a server's own entry written just
    /// before its close.
    pub fn in_force_at(&self, at: &str, lamport: Option<u64>) -> Option<NaiveDate> {
        let made = |change: &&ClosingMove| {
            let made = change.at.as_deref().filter(|made| is_time(made));
            made.is_some_and(|made| {
                let held_first = |lamport: u64| change.clock.unwrap_or(change.order) < lamport;
                made < at || (made == at && lamport.is_none_or(held_first))
            })
        };
        let made = self.moves.values().rev().find(made);
        made.and_then(|change| change.closed_through)
    }

    /// The latest date [`Self::in_force_at`] can give at `at`, whatever the
    /// change's clock (023 unit 3): that of the move in force before that
    /// second, or of a move made in it. A change dated after it was made in
    /// no closed period.
    pub fn latest_in_force_at(&self, at: &str) -> Option<NaiveDate> {
        let in_that_second = self
            .moves
            .values()
            .filter(|change| change.at.as_deref() == Some(at));
        let in_that_second = in_that_second.filter_map(|change| change.closed_through);
        let before = self.in_force_at(at, Some(0));
        before.into_iter().chain(in_that_second).max()
    }

    /// When the books were first closed, by the moves that say when, and
    /// the latest date any move closed them through: no change made before
    /// the one or dated after the other is made in a closed period.
    pub fn closed_span(&self) -> Option<(&str, NaiveDate)> {
        let closes = self.moves.values().filter_map(|change| {
            let at = change.at.as_deref().filter(|at| is_time(at))?;
            Some((at, change.closed_through?))
        });
        closes.fold(None, |span, (at, through)| match span {
            None => Some((at, through)),
            Some((first, latest)) => Some((first.min(at), latest.max(through))),
        })
    }

    /// The order a new move must pass: the highest held.
    pub fn highest_order(&self) -> u64 {
        self.moves.keys().next_back().map_or(0, |(order, _)| *order)
    }

    /// Every move, the latest first, each with the date before it.
    pub fn history(&self) -> Vec<ClosingChange<'_>> {
        let mut previous = None;
        let mut listed: Vec<ClosingChange<'_>> = self
            .moves
            .values()
            .map(|change| {
                let listed = ClosingChange { change, previous };
                previous = change.closed_through;
                listed
            })
            .collect();
        listed.reverse();
        listed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("a date")
    }

    /// A move dated `dated`, closing through `through` ("" for none).
    fn move_of(dated: &str, through: &str, order: u64, record: &str) -> Event {
        let mut metadata = Metadata::new();
        metadata.insert(CLOSED_THROUGH.to_owned(), through.to_owned());
        metadata.insert(CLOSING_ORDER.to_owned(), order.to_string());
        metadata.insert(ACCESS_RECORD_NONCE.to_owned(), record.to_owned());
        metadata.insert(BY.to_owned(), format!("user-{order}"));
        Event {
            date: day(dated),
            event_type: CLOSING_EVENT_TYPE.to_owned(),
            description: String::new(),
            metadata,
        }
    }

    /// The closing date, and each move's date with the one before it.
    type Folded = (
        Option<NaiveDate>,
        Vec<(Option<NaiveDate>, Option<NaiveDate>)>,
    );

    /// Every order of arrival of `moves`: the closing date and the history's
    /// dates, the latest first, each with the one before it.
    fn folded_every_way(moves: &[Event]) -> Folded {
        let fold = |order: &[&Event]| {
            let mut dates = ClosingDates::default();
            for event in order {
                dates.take(event);
            }
            let history = dates.history();
            let history = history
                .iter()
                .map(|listed| (listed.change.closed_through, listed.previous));
            (dates.closing_date(), history.collect::<Vec<_>>())
        };
        let forward: Vec<&Event> = moves.iter().collect();
        let first = fold(&forward);
        let mut backward = forward.clone();
        backward.reverse();
        assert_eq!(fold(&backward), first, "backward");
        for start in 0..moves.len() {
            let mut turned = forward.clone();
            turned.rotate_left(start);
            assert_eq!(fold(&turned), first, "from {start}");
        }
        first
    }

    /// Of the moves held, the highest order says the closing date, in every
    /// order of arrival; history lists each move, the latest first, with
    /// the date before it; an empty move takes the date off; and a record
    /// arriving twice is one move.
    ///
    /// Bug-catch: CP-R1 (the closing date the first move held, not the
    /// highest order's): a server that heard November's close last says
    /// October.
    #[test]
    fn the_highest_order_says_the_closing_date_in_every_order_of_arrival() {
        let october = move_of("2026-11-05", "2026-10-31", 10, "a");
        let november = move_of("2026-12-03", "2026-11-30", 20, "b");
        let reopened = move_of("2026-12-10", "2026-10-31", 30, "c");
        let taken_off = move_of("2026-12-11", "", 40, "d");
        let (date, history) = folded_every_way(&[october.clone(), november.clone()]);
        assert_eq!(date, Some(day("2026-11-30")));
        assert_eq!(
            history,
            [
                (Some(day("2026-11-30")), Some(day("2026-10-31"))),
                (Some(day("2026-10-31")), None)
            ]
        );
        let every = [october.clone(), november, reopened, taken_off, october];
        let (date, history) = folded_every_way(&every);
        assert_eq!(date, None);
        assert_eq!(history.len(), 4, "the record held twice is one move");
        assert_eq!(history[0], (None, Some(day("2026-10-31"))));
        assert_eq!(
            history[1],
            (Some(day("2026-10-31")), Some(day("2026-11-30")))
        );
    }

    /// A move closing through more than a day after its own date is passed
    /// over, and one a day ahead is taken; a move with a date that isn't
    /// one, or with no `closed-through`, is no move; of two with one order,
    /// the greater nonce stands.
    ///
    /// Bug-catch: CP-R2 (a move past the day after its own taken): a record
    /// dated today closing through next year shuts every day to come.
    #[test]
    fn a_move_past_the_day_after_its_own_is_passed_over() {
        let today = move_of("2026-12-29", "2026-11-30", 10, "a");
        let ahead = move_of("2026-12-29", "2027-12-31", 20, "b");
        let tomorrow = move_of("2026-12-29", "2026-12-30", 15, "c");
        let garbled = move_of("2026-12-29", "late November", 30, "d");
        let mut unsaid = move_of("2026-12-29", "", 40, "e");
        unsaid.metadata.remove(CLOSED_THROUGH);
        let (date, history) = folded_every_way(&[today.clone(), ahead, garbled, unsaid]);
        assert_eq!(date, Some(day("2026-11-30")));
        assert_eq!(history.len(), 1);
        let (date, _) = folded_every_way(&[today, tomorrow]);
        assert_eq!(date, Some(day("2026-12-30")));
        let lower = move_of("2026-12-29", "2026-10-31", 50, "f");
        let higher = move_of("2026-12-29", "2026-09-30", 50, "g");
        let (date, _) = folded_every_way(&[lower, higher]);
        assert_eq!(date, Some(day("2026-09-30")));
    }

    /// Two records of one order and one nonce that differ, as two typed into
    /// two servers' `.bean` could: the later date stands, and of two alike
    /// in that, the greater `by`, then `at`, in every order of arrival, so
    /// every server's history says the same who and when.
    ///
    /// Bug-catch: CP-R25 (the first of two such records to arrive kept for
    /// who and when).
    #[test]
    fn two_moves_of_one_key_are_one_move_on_every_server() {
        let ana = move_of("2026-12-29", "2026-11-30", 10, "a");
        let mut bo = ana.clone();
        bo.metadata.insert(BY.to_owned(), "user-bo".to_owned());
        let mut later = ana.clone();
        later
            .metadata
            .insert(CLOSED_THROUGH.to_owned(), "2026-12-15".to_owned());
        for (first, second) in [(&ana, &bo), (&bo, &ana)] {
            let mut dates = ClosingDates::default();
            dates.take(first);
            dates.take(second);
            let history = dates.history();
            assert_eq!(history.len(), 1);
            assert_eq!(history[0].change.by.as_deref(), Some("user-bo"));
        }
        let (date, history) = folded_every_way(&[ana, bo, later]);
        assert_eq!(date, Some(day("2026-12-15")));
        assert_eq!(history.len(), 1);
    }

    /// The date in force at a time (023 unit 2): of the moves made at or
    /// before it, the highest order's. A move made in that same second
    /// counts for a change whose clock is past the move's order, or that
    /// has none, and not for one whose clock is below it (023 unit 3). A
    /// move that doesn't say when it was made is no move at any time, and
    /// one taking the date off leaves every period open. The span runs from
    /// the first close that says when to the latest date ever closed
    /// through.
    ///
    /// Bug-catch: CP-R31 (a move without a time in force at every time),
    /// CP-R42 (a move of the same second in force for a change written
    /// before it), CP-R43 (one not in force for a change written after it).
    #[test]
    fn the_date_in_force_at_a_time_is_the_moves_made_by_then() {
        let at = |mut event: Event, at: &str| {
            event.metadata.insert(MARKED_AT.to_owned(), at.to_owned());
            event
        };
        let november = at(
            move_of("2026-12-03", "2026-11-30", 20, "a"),
            "2026-12-03T10:00:00Z",
        );
        let october = at(
            move_of("2026-12-04", "2026-10-31", 30, "b"),
            "2026-12-04T10:00:00Z",
        );
        let open = at(move_of("2026-12-05", "", 40, "c"), "2026-12-05T10:00:00Z");
        let typed = move_of("2026-12-01", "2026-09-30", 10, "d");
        let mut dates = ClosingDates::default();
        for event in [&november, &october, &open, &typed] {
            dates.take(event);
        }
        let november_day = Some(day("2026-11-30"));
        assert_eq!(
            dates.in_force_at("2026-12-02T00:00:00Z", None),
            None,
            "only typed"
        );
        assert_eq!(
            dates.in_force_at("2026-12-03T10:00:00Z", None),
            november_day
        );
        assert_eq!(
            dates.in_force_at("2026-12-04T09:59:59Z", None),
            november_day
        );
        assert_eq!(
            dates.in_force_at("2026-12-04T10:00:00Z", None),
            Some(day("2026-10-31"))
        );
        assert_eq!(
            dates.in_force_at("2026-12-06T00:00:00Z", None),
            None,
            "taken off"
        );
        // In October's second: a change written past its order, after it; one
        // written below it, before it.
        let same_second = "2026-12-04T10:00:00Z";
        assert_eq!(
            dates.in_force_at(same_second, Some(31)),
            Some(day("2026-10-31"))
        );
        assert_eq!(dates.in_force_at(same_second, Some(29)), november_day);
        // At its order, which has no clock of its own: not past it.
        assert_eq!(dates.in_force_at(same_second, Some(30)), november_day);
        assert_eq!(
            dates.closed_span(),
            Some(("2026-12-03T10:00:00Z", day("2026-11-30")))
        );
    }

    /// Of a move and a change of one second (023 unit 3): the move's own
    /// clock is what the change's must pass, not its order, which a typed
    /// move can have pushed past the clocks; and the latest date in force
    /// that second, whatever the change's clock, is the latest of the move
    /// before it and those made in it.
    ///
    /// Bug-catch: CP-R44 (the move's order passed, not its clock), CP-R45
    /// (the latest date in force that second without the moves made in it).
    #[test]
    fn a_move_and_a_change_of_one_second_are_told_apart_by_their_clocks() {
        let made = |mut event: Event, at: &str, clock: u64| {
            event.metadata.insert(MARKED_AT.to_owned(), at.to_owned());
            let clock = clock.to_string();
            event
                .metadata
                .insert("openledger-lamport".to_owned(), clock);
            event
        };
        let second = "2026-12-04T10:00:00Z";
        // A reopening whose order a typed move pushed to 901, at clock 51.
        let mut dates = ClosingDates::default();
        let typed = made(
            move_of("2026-12-01", "2026-11-30", 900, "a"),
            "2026-12-01T00:00:00Z",
            40,
        );
        let reopened = made(move_of("2026-12-04", "2026-10-31", 901, "b"), second, 51);
        dates.take(&typed);
        dates.take(&reopened);
        assert_eq!(dates.in_force_at(second, Some(52)), Some(day("2026-10-31")));
        assert_eq!(dates.in_force_at(second, Some(50)), Some(day("2026-11-30")));

        // Before that second through October; in it, through December 15
        // and then October again: a change of a clock between the two is
        // under December's.
        let mut dates = ClosingDates::default();
        let before = made(
            move_of("2026-12-04", "2026-10-31", 10, "c"),
            "2026-12-04T09:59:55Z",
            10,
        );
        let december = made(move_of("2026-12-16", "2026-12-15", 20, "d"), second, 20);
        let october = made(move_of("2026-12-04", "2026-10-31", 30, "e"), second, 30);
        for event in [&before, &december, &october] {
            dates.take(event);
        }
        assert_eq!(dates.in_force_at(second, Some(25)), Some(day("2026-12-15")));
        assert_eq!(dates.in_force_at(second, Some(0)), Some(day("2026-10-31")));
        assert_eq!(dates.in_force_at(second, None), Some(day("2026-10-31")));
        assert_eq!(dates.latest_in_force_at(second), Some(day("2026-12-15")));
    }
}
