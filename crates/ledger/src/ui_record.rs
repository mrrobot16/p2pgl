//! The UI's own records (`docs/build-log/011-web-ui-on-gl-node`, unit 5):
//! dimension definitions and values now; bank rules, recurring templates,
//! reconciliations and cleared marks later.
//!
//! Each is an `event` directive whose type starts with [`UI_RECORD_PREFIX`]:
//! `2026-01-01 event "ui-dimension" "project"`, with `ui-` metadata. It is
//! signed, replicated and verified like every other record, and changes no
//! balance. Which types there are and what each means is the UI's; this crate
//! stores and indexes them ([`crate::dag::LedgerDag::ui_records`]), and the
//! node lists them in one order on every node.

use crate::model::Directive;

/// The prefix of a UI record's `event` type.
pub const UI_RECORD_PREFIX: &str = "ui-";

/// Whether `directive` is one of the UI's records.
pub fn is_ui_record(directive: &Directive) -> bool {
    matches!(directive, Directive::Event(event) if event.event_type.starts_with(UI_RECORD_PREFIX))
}
