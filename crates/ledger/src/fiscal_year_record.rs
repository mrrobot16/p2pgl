//! Fiscal year records: the company's fiscal year start, kept in the ledger
//! itself (`docs/build-log/011-web-ui-on-gl-node`, unit 7a).
//!
//! A start is an `event` directive of type [`FISCAL_YEAR_EVENT_TYPE`] whose
//! description is the month and day, `MM-DD`: `2026-11-29 event
//! "openledger-fiscal-year" "07-01"`. Signed, replicated and verified like
//! every other record, it changes no balance; the balance sheet reads it to
//! split Retained Earnings from this year's Net Income. This crate stores and
//! indexes them ([`crate::dag::LedgerDag::fiscal_year_records`]); which one is
//! current is the node's.

use crate::model::Directive;

/// The `event` type of a fiscal year record:
/// `YYYY-MM-DD event "openledger-fiscal-year" "MM-DD"`.
pub const FISCAL_YEAR_EVENT_TYPE: &str = "openledger-fiscal-year";

/// Whether `directive` is a fiscal year record.
pub fn is_fiscal_year_record(directive: &Directive) -> bool {
    matches!(directive, Directive::Event(event) if event.event_type == FISCAL_YEAR_EVENT_TYPE)
}
