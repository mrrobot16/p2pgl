//! Access records: who may use the node's API, kept in the ledger itself
//! (`docs/build-log/002-users-and-roles`).
//!
//! A grant or a revocation is an `event` directive of type
//! [`ACCESS_EVENT_TYPE`], so it is signed, replicated, quarantined and verified
//! exactly like every other record, and changes no balance. This crate stores
//! and indexes them ([`crate::dag::LedgerDag::access_records`]) and refuses one
//! typed into the ledger file by hand; what they mean — the access list — is the
//! node's (`gl-node`'s `access_list`).

use crate::model::{Directive, Metadata};

/// The `event` type of an access record: `YYYY-MM-DD event "openledger-access" "grant"`.
pub const ACCESS_EVENT_TYPE: &str = "openledger-access";

/// The field that makes every access record's body unique: 32 random lowercase
/// hex digits. A record's id is a hash of its body, and two revocations of the
/// same person on the same day would otherwise be one record — the second
/// silently dropped, or, on a Format v1 mesh where the author is not in the
/// id, two nodes keeping different copies under one id.
pub const ACCESS_RECORD_NONCE: &str = "record";

/// The metadata key naming the person who entered a record through the API:
/// `entered-by: "u_…"` (`docs/build-log/002-users-and-roles`, step 4). An
/// ordinary body key, not the `openledger-` envelope: it is part of the
/// record's id and covered by its signature, so it cannot be changed without
/// the change showing. The node writes it for a person's writes only; a
/// record without it was entered with the node's operator key, by hand in
/// the `.bean`, or before people had keys. An entry typed into the `.bean`
/// with it is refused (`reconcile`): the node would sign it as theirs.
pub const ENTERED_BY: &str = "entered-by";

/// The metadata key saying when an entry was entered through the API or from
/// the bank, in UTC by the clock of the server it was entered on:
/// `entered-at: "2026-12-15T20:41:40Z"` (011 unit 26). A body key like
/// [`ENTERED_BY`], so it is signed, and no peer on an older build refuses it
/// as it would an unknown `openledger-` key. Being part of the txid, it would
/// make a retry another entry: the node looks for the entry first, whatever
/// its time ([`crate::service::LedgerService::held_entry`]).
pub const ENTERED_AT: &str = "entered-at";

/// How [`ENTERED_AT`] is written.
const ENTERED_AT_FORM: &str = "%Y-%m-%dT%H:%M:%SZ";

/// When the entry `metadata` is of was entered. None without the key, or with
/// one that isn't a time as the node writes it: anyone may type the key into
/// the `.bean`.
pub fn entered_at(metadata: &Metadata) -> Option<&str> {
    metadata
        .get(ENTERED_AT)
        .map(String::as_str)
        .filter(|value| is_time(value))
}

/// Whether `value` is a time as the node writes one.
pub fn is_time(value: &str) -> bool {
    chrono::NaiveDateTime::parse_from_str(value, ENTERED_AT_FORM)
        .is_ok_and(|time| time.format(ENTERED_AT_FORM).to_string() == value)
}

/// Whether the metadata key `key` is the node's to write, which no client may
/// set: who and when, a correction's keys (014), a matched line's (018), and
/// the envelope.
pub fn is_node_key(key: &str) -> bool {
    key == ENTERED_BY
        || key == ENTERED_AT
        || crate::corrections::NODE_KEYS.contains(&key)
        || crate::corrections::BANK_LINE_KEYS.contains(&key)
        || key.starts_with("openledger-")
}

/// Whether `value` is a well-formed [`ACCESS_RECORD_NONCE`].
pub fn is_access_record_nonce(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether `directive` is an access record.
pub fn is_access_record(directive: &Directive) -> bool {
    matches!(directive, Directive::Event(event) if event.event_type == ACCESS_EVENT_TYPE)
}
