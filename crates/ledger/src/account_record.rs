//! Account records: later changes to an account's metadata, kept in the
//! ledger itself (`docs/build-log/011-web-ui-on-gl-node`, unit 3).
//!
//! An account's first metadata is on its `open`, which is signed and never
//! changes. A later change is an `event` directive of type
//! [`ACCOUNT_EVENT_TYPE`] whose description is the account's name:
//! `2026-11-28 event "openledger-account" "Assets:Bank"`, carrying only the
//! keys it changes. It is signed, replicated and verified like every other
//! record, and changes no balance. This crate stores and indexes the `open`s
//! and the records together ([`crate::dag::LedgerDag::account_metadata_records`]);
//! what an account's metadata is, key by key, is the node's (`gl-node`'s
//! `account_metadata`).

use crate::model::Directive;

/// The `event` type of an account record:
/// `YYYY-MM-DD event "openledger-account" "<account>"`.
pub const ACCOUNT_EVENT_TYPE: &str = "openledger-account";

/// Whether `directive` is an account record.
pub fn is_account_record(directive: &Directive) -> bool {
    matches!(directive, Directive::Event(event) if event.event_type == ACCOUNT_EVENT_TYPE)
}

/// Whether `directive` says something about an account's metadata: an
/// `open`, or an account record.
pub fn is_account_metadata_record(directive: &Directive) -> bool {
    matches!(directive, Directive::Open(_)) || is_account_record(directive)
}
