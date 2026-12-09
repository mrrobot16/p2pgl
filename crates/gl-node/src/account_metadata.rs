//! An account's metadata (`docs/build-log/011-web-ui-on-gl-node`, unit 3):
//! what a client writes on an account and what it reads back.
//!
//! An account's first metadata is on its `open`; later changes are account
//! records (`ledger::account_record`), each carrying only the keys it
//! changes. An account's `open`s and its records form one sequence, in the
//! order the access list folds in (lamport, then content id), and for each
//! key the latest value wins, so two people changing different keys at once
//! both keep their change, and every node shows the same metadata however the
//! records reached it. An empty value clears a key.
//!
//! What a key means is the client's (decision 13): the node checks only that
//! a client writes `ui-` keys of Beancount's key form, and their size.

use std::collections::BTreeMap;

use ledger::model::{Directive, Metadata};

/// The prefix of every key a client may write.
pub use ledger::corrections::CLIENT_KEY_PREFIX;

/// The longest key a client may write, in characters: a key is as much of
/// the record as a value is.
pub const MAXIMUM_KEY_CHARS: usize = 100;

/// The longest value a client may write, in characters: an account record is
/// kept by every node forever, so a write key cannot make it large.
pub const MAXIMUM_VALUE_CHARS: usize = 1_000;

/// The prefix of the node's own (envelope) keys, never shown.
const ENVELOPE_KEY_PREFIX: &str = "openledger-";

/// One `open` or account record in fold order: its lamport, its content id,
/// its account, and the keys it says something about.
type Ordered<'a> = (u64, &'a str, &'a str, Vec<(&'a String, &'a String)>);

/// What a client asks to write, as a key and a value.
pub struct Requested {
    pub key: String,
    pub value: String,
}

/// Whether a write may clear keys: an `updateAccount` may (an empty value
/// clears its key), an `openAccount` or `appendTransaction` has nothing to
/// clear.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Clearing {
    Allowed,
    Refused,
}

/// `requested`, checked, as the metadata to write, or why it cannot be
/// written: each key starts with [`CLIENT_KEY_PREFIX`], has something after
/// it, is of Beancount's key form, is at most [`MAXIMUM_KEY_CHARS`]
/// characters, and is given once; each value is at most
/// [`MAXIMUM_VALUE_CHARS`] characters with no control character, and empty
/// only where `clearing` allows it.
pub fn checked(requested: Vec<Requested>, clearing: Clearing) -> Result<Metadata, String> {
    let mut metadata = Metadata::new();
    for Requested { key, value } in requested {
        if !key.starts_with(CLIENT_KEY_PREFIX) || key.len() == CLIENT_KEY_PREFIX.len() {
            return Err(format!(
                "metadata key `{key}` must start with `{CLIENT_KEY_PREFIX}` and name something \
                 after it"
            ));
        }
        if key.chars().count() > MAXIMUM_KEY_CHARS {
            return Err(format!(
                "metadata key `{}…` is longer than {MAXIMUM_KEY_CHARS} characters",
                key.chars().take(20).collect::<String>()
            ));
        }
        ledger::parse::validate_metadata_key(&key)?;
        if value.chars().count() > MAXIMUM_VALUE_CHARS {
            return Err(format!(
                "the value of `{key}` is longer than {MAXIMUM_VALUE_CHARS} characters"
            ));
        }
        if value.chars().any(char::is_control) {
            return Err(format!("the value of `{key}` holds a control character"));
        }
        if value.is_empty() && clearing == Clearing::Refused {
            return Err(format!(
                "the value of `{key}` is empty: a record being written has nothing to clear"
            ));
        }
        if metadata.insert(key.clone(), value).is_some() {
            return Err(format!("metadata key `{key}` is given twice"));
        }
    }
    Ok(metadata)
}

/// Every account's metadata from `records` (content id, record: its `open`s
/// and account records), by account name: from an `open`, every key but the
/// node's own; from an account record, its `ui-` keys only (its `by` and
/// `record` are its own). In lamport then content-id order, the latest value
/// of each key winning, an `open` with no lamport first; empty values left
/// out.
pub fn current<'a>(
    records: impl IntoIterator<Item = (&'a str, &'a Directive)>,
) -> BTreeMap<String, Metadata> {
    let mut ordered: Vec<Ordered<'a>> = records
        .into_iter()
        .filter_map(|(identifier, directive)| {
            let (account, metadata, keeps): (&str, &Metadata, fn(&str) -> bool) = match directive {
                Directive::Open(open) => (&open.account, &open.metadata, |key| {
                    !key.starts_with(ENVELOPE_KEY_PREFIX)
                }),
                Directive::Event(event)
                    if event.event_type == ledger::account_record::ACCOUNT_EVENT_TYPE =>
                {
                    (&event.description, &event.metadata, |key| {
                        key.starts_with(CLIENT_KEY_PREFIX)
                    })
                }
                _ => return None,
            };
            let lamport = metadata
                .get("openledger-lamport")
                .and_then(|lamport| lamport.parse().ok())
                .unwrap_or(0);
            let keys = metadata.iter().filter(|(key, _)| keeps(key)).collect();
            Some((lamport, identifier, account, keys))
        })
        .collect();
    ordered.sort_by(|first, second| (first.0, first.1).cmp(&(second.0, second.1)));
    let mut accounts: BTreeMap<String, Metadata> = BTreeMap::new();
    for (_, _, account, keys) in ordered {
        let metadata = accounts.entry(account.to_owned()).or_default();
        for (key, value) in keys {
            metadata.insert(key.clone(), value.clone());
        }
    }
    for metadata in accounts.values_mut() {
        metadata.retain(|_, value| !value.is_empty());
    }
    accounts
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger::model::{Event, Open};

    fn date() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 11, 28).expect("a date")
    }

    fn keys(pairs: &[(&str, &str)], lamport: Option<u64>) -> Metadata {
        let mut metadata: Metadata = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        if let Some(lamport) = lamport {
            metadata.insert("openledger-lamport".to_owned(), lamport.to_string());
        }
        metadata
    }

    fn open(account: &str, pairs: &[(&str, &str)], lamport: Option<u64>) -> Directive {
        Directive::Open(Open {
            date: date(),
            account: account.to_owned(),
            currencies: Vec::new(),
            metadata: keys(pairs, lamport),
        })
    }

    fn record(account: &str, pairs: &[(&str, &str)], lamport: u64) -> Directive {
        Directive::Event(Event {
            date: date(),
            event_type: ledger::account_record::ACCOUNT_EVENT_TYPE.to_owned(),
            description: account.to_owned(),
            metadata: keys(pairs, Some(lamport)),
        })
    }

    fn of<'a>(accounts: &'a BTreeMap<String, Metadata>, account: &str) -> Vec<(&'a str, &'a str)> {
        accounts
            .get(account)
            .map(|metadata| {
                metadata
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 011 unit 3: each key's latest value wins, by lamport then content id,
    /// however the records arrived: the same metadata on every node. A record
    /// changing one key keeps the others; an empty value clears its key; an
    /// `open` typed by hand (no lamport) comes first; another account's
    /// records stay its own.
    ///
    /// Bug-catch: WU-R48 (arrival order), WU-R49 (a record replacing every
    /// key, not just its own), WU-R50 (an empty value kept).
    #[test]
    fn each_key_takes_its_latest_value_whatever_the_order() {
        let opened = open(
            "Assets:Bank",
            &[("ui-name", "Checking"), ("ui-category", "BANK")],
            None,
        );
        let renamed = record("Assets:Bank", &[("ui-name", "Main")], 7);
        let older = record("Assets:Bank", &[("ui-name", "Old")], 3);
        let cleared = record("Assets:Bank", &[("ui-category", "")], 8);
        let tie_low = record("Assets:Bank", &[("ui-code", "1000")], 9);
        let tie_high = record("Assets:Bank", &[("ui-code", "2000")], 9);
        let elsewhere = record("Assets:Cash", &[("ui-name", "Till")], 10);
        let records = [
            ("f", &tie_high),
            ("a", &renamed),
            ("e", &tie_low),
            ("b", &older),
            ("c", &opened),
            ("d", &cleared),
            ("g", &elsewhere),
        ];
        for order in [records.to_vec(), records.iter().rev().copied().collect()] {
            let accounts = current(order);
            assert_eq!(
                of(&accounts, "Assets:Bank"),
                [("ui-code", "2000"), ("ui-name", "Main")],
                "the latest name, the cleared category gone, the tie broken by content id"
            );
            assert_eq!(of(&accounts, "Assets:Cash"), [("ui-name", "Till")]);
        }
    }

    /// 011 unit 3: from an `open`, every key but the node's own; from an
    /// account record, its `ui-` keys only (its `by` and `record` are the
    /// record's own).
    ///
    /// Bug-catch: WU-R51 (a record's `by` shown as the account's), WU-R52 (the
    /// envelope shown).
    #[test]
    fn an_open_shows_its_keys_and_a_record_only_its_client_keys() {
        let opened = open(
            "Assets:Bank",
            &[("entered-by", "u_000000000000000a"), ("ui-id", "7c2e")],
            Some(1),
        );
        let changed = record(
            "Assets:Bank",
            &[
                ("by", "u_000000000000000b"),
                ("record", "00ff"),
                ("ui-name", "Main"),
            ],
            2,
        );
        let accounts = current([("a", &opened), ("b", &changed)]);
        assert_eq!(
            of(&accounts, "Assets:Bank"),
            [
                ("entered-by", "u_000000000000000a"),
                ("ui-id", "7c2e"),
                ("ui-name", "Main"),
            ]
        );
    }

    /// 011 unit 3: a client writes `ui-` keys of Beancount's key form, each
    /// once, of at most 100 characters, values of at most 1,000 with no
    /// control character;
    /// an empty value clears a key in an update and is refused at open.
    ///
    /// Bug-catch: WU-R53 (keys not held to `ui-`), WU-R54 (no length cap on a
    /// value), WU-R59 (none on a key).
    #[test]
    fn a_client_writes_only_client_keys_of_a_bounded_size() {
        let asked = |pairs: &[(&str, &str)]| -> Vec<Requested> {
            pairs
                .iter()
                .map(|(key, value)| Requested {
                    key: (*key).to_owned(),
                    value: (*value).to_owned(),
                })
                .collect()
        };
        let long = "x".repeat(MAXIMUM_VALUE_CHARS);
        let written = checked(
            asked(&[("ui-id", "7c2e"), ("ui-name", &long), ("ui-category", "")]),
            Clearing::Allowed,
        )
        .expect("accepted");
        assert_eq!(written.len(), 3);
        let too_long = "x".repeat(MAXIMUM_VALUE_CHARS + 1);
        let long_key = format!("ui-{}", "k".repeat(MAXIMUM_KEY_CHARS - 2));
        for (pairs, clearing, said) in [
            (
                vec![("note", "x")],
                Clearing::Allowed,
                "must start with `ui-`",
            ),
            (
                vec![("ui-", "x")],
                Clearing::Allowed,
                "must start with `ui-`",
            ),
            (
                vec![("openledger-lamport", "1")],
                Clearing::Allowed,
                "must start with `ui-`",
            ),
            (vec![("ui-na me", "x")], Clearing::Allowed, "metadata key"),
            (
                vec![("ui-name", too_long.as_str())],
                Clearing::Allowed,
                "longer than 1000",
            ),
            (
                vec![(long_key.as_str(), "x")],
                Clearing::Allowed,
                "longer than 100 characters",
            ),
            (
                vec![("ui-name", "a\nb")],
                Clearing::Allowed,
                "control character",
            ),
            (
                vec![("ui-name", "a"), ("ui-name", "b")],
                Clearing::Allowed,
                "given twice",
            ),
            (vec![("ui-name", "")], Clearing::Refused, "nothing to clear"),
        ] {
            let refused = checked(asked(&pairs), clearing).expect_err("refused");
            assert!(refused.contains(said), "{pairs:?}: {refused}");
        }
    }
}
