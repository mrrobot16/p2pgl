//! Label records: the company's display label, kept in the ledger itself
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 2).
//!
//! A label is an `event` directive of type [`LABEL_EVENT_TYPE`] whose
//! description is the label: `2026-11-25 event "openledger-label" "Acme
//! Plumbing LLC"`. Beancount's `event` is a value that changes over time, so
//! a new label is a new record, signed, replicated and verified like every
//! other, and changes no balance. This crate stores and indexes them
//! ([`crate::dag::LedgerDag::label_records`]); which one is current is the
//! node's (`gl-node`'s `company_label`).

use crate::model::Directive;

/// The `event` type of a label record: `YYYY-MM-DD event "openledger-label" "…"`.
pub const LABEL_EVENT_TYPE: &str = "openledger-label";

/// Whether `directive` is a label record.
pub fn is_label_record(directive: &Directive) -> bool {
    matches!(directive, Directive::Event(event) if event.event_type == LABEL_EVENT_TYPE)
}
