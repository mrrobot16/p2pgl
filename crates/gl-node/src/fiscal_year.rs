//! The company's fiscal year start (`docs/build-log/011-web-ui-on-gl-node`,
//! unit 7a): `MM-DD`, the day every fiscal year begins, kept as a ledger
//! record (`ledger::fiscal_year_record`) so every node of the company splits
//! its balance sheet alike. The current start is the latest well-formed
//! record, in the order the label and access records fold in (lamport, then
//! content id).

use chrono::{Datelike, NaiveDate};
use ledger::model::Directive;

/// The month and day `start` names, if it is a start a company may have:
/// `MM-DD`, two digits each, a day every year has (`02-29` is not).
fn month_and_day(start: &str) -> Option<(u32, u32)> {
    let (month, day) = start.split_once('-')?;
    // Two ASCII digits each: `u32`'s parse would also take a leading `+`
    // (`+7-01`), which is not `MM-DD` (review).
    let two_digits = |part: &str| part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_digit());
    if !two_digits(month) || !two_digits(day) {
        return None;
    }
    let (month, day): (u32, u32) = (month.parse().ok()?, day.parse().ok()?);
    // 2025 is not a leap year: a day it has, every year has.
    NaiveDate::from_ymd_opt(2025, month, day).map(|_| (month, day))
}

/// `start`, without the spaces at either end, or why a company cannot have
/// it.
pub fn checked(start: &str) -> Result<String, String> {
    let start = start.trim();
    month_and_day(start)
        .map(|_| start.to_owned())
        .ok_or_else(|| {
            "a fiscal year start is `MM-DD`, a day every year has (`02-29` is not)".to_owned()
        })
}

/// The current start among `records` (content id, record): the latest well
/// formed one, in lamport then content-id order; none when there is none.
pub fn current<'a>(records: impl IntoIterator<Item = (&'a str, &'a Directive)>) -> Option<String> {
    records
        .into_iter()
        .filter_map(|(identifier, directive)| {
            let Directive::Event(event) = directive else {
                return None;
            };
            let lamport: u64 = event.metadata.get("openledger-lamport")?.parse().ok()?;
            month_and_day(&event.description).map(|_| (lamport, identifier, &event.description))
        })
        .max_by(|first, second| (first.0, first.1).cmp(&(second.0, second.1)))
        .map(|(_, _, start)| start.clone())
}

/// The first day of the fiscal year that contains `at`, for a company whose
/// years begin on `start`: the latest date with that month and day on or
/// before `at`. None for a start that is not one.
pub fn year_start(start: &str, at: NaiveDate) -> Option<NaiveDate> {
    let (month, day) = month_and_day(start)?;
    let this_year = NaiveDate::from_ymd_opt(at.year(), month, day)?;
    if this_year <= at {
        Some(this_year)
    } else {
        NaiveDate::from_ymd_opt(at.year() - 1, month, day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger::model::{Event, Metadata};

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).expect("a date")
    }

    fn record(lamport: u64, start: &str) -> Directive {
        let mut metadata = Metadata::new();
        metadata.insert("openledger-lamport".to_owned(), lamport.to_string());
        Directive::Event(Event {
            date: date(2026, 11, 29),
            event_type: ledger::fiscal_year_record::FISCAL_YEAR_EVENT_TYPE.to_owned(),
            description: start.to_owned(),
            metadata,
        })
    }

    /// 011 unit 7a: a start is `MM-DD`, a day every year has; the year
    /// containing a date begins on the latest such day on or before it.
    ///
    /// Bug-catch: WU-R84 (`02-29` taken, so the year has no start in three
    /// years of four), WU-R85 (the year containing `at` begun after `at`),
    /// WU-R93 (a sign taken as a digit, `+7-01`).
    #[test]
    fn a_start_is_a_day_every_year_has_and_begins_the_year_on_or_before() {
        for start in ["01-01", "07-01", "12-31", " 04-06 "] {
            assert!(checked(start).is_ok(), "{start:?}");
        }
        for start in [
            "02-29", "13-01", "00-10", "7-1", "07-1", "07/01", "", "07-32", "x", "+7-01", "07-+1",
        ] {
            assert!(checked(start).is_err(), "{start:?}");
        }
        assert_eq!(
            year_start("07-01", date(2026, 3, 31)),
            Some(date(2025, 7, 1))
        );
        assert_eq!(
            year_start("07-01", date(2026, 7, 1)),
            Some(date(2026, 7, 1))
        );
        assert_eq!(
            year_start("07-01", date(2026, 12, 31)),
            Some(date(2026, 7, 1))
        );
        assert_eq!(
            year_start("01-01", date(2024, 2, 29)),
            Some(date(2024, 1, 1))
        );
    }

    /// 011 unit 7a: the current start is the latest by lamport, then content
    /// id, whatever the order the records arrived in; a malformed one is
    /// passed over.
    ///
    /// Bug-catch: WU-R86 (the last to arrive wins).
    #[test]
    fn the_latest_well_formed_start_is_current_whatever_the_order() {
        let early = record(3, "01-01");
        let late = record(8, "07-01");
        let malformed = record(9, "02-29");
        for order in [
            vec![("a", &early), ("b", &late), ("c", &malformed)],
            vec![("c", &malformed), ("b", &late), ("a", &early)],
        ] {
            assert_eq!(current(order).as_deref(), Some("07-01"));
        }
        assert_eq!(current(Vec::new()), None);
    }
}
