//! An entry's and its lines' own metadata (docs/build-log/011-web-ui-on-gl-node
//! unit 4): written with the entry, part of its id, durable.

use super::*;

/// An entry carries its own keys and each line its own, in the body and so
/// in the id: the same body with another `ui-id` is another entry, and the
/// same `ui-id` again is the one already there. The keys survive a restart.
/// A key the node writes (`entered-by`, an envelope key) is refused on the
/// entry and on a line, and so are a key out of Beancount's form and a value
/// with a control character (the body rules, for a library caller the API's
/// own checks do not cover), and metadata for more or fewer lines than the
/// entry has, before anything moves.
///
/// Bug-catch: WU-R60 (a record's own keys let set `entered-by` or an
/// envelope key), WU-R67 (metadata for the wrong number of lines taken),
/// WU-R70 (an entry's keys not held to the body rules).
#[test]
fn an_entry_and_its_lines_carry_their_own_metadata() {
    let (mut service, path) = setup_with_accounts();
    let with = |identifier: &str, line: Metadata| EntryMetadata {
        entry: BTreeMap::from([("ui-id".to_owned(), identifier.to_owned())]),
        postings: vec![line, Metadata::new()],
    };
    let product = BTreeMap::from([("ui-product".to_owned(), "P-104".to_owned())]);

    let clock = service.lamport_clock;
    for refused in [
        EntryMetadata {
            entry: BTreeMap::from([("entered-by".to_owned(), "u_000000000000000b".to_owned())]),
            postings: vec![],
        },
        EntryMetadata {
            entry: Metadata::new(),
            postings: vec![
                BTreeMap::from([("openledger-lamport".to_owned(), "1".to_owned())]),
                Metadata::new(),
            ],
        },
        EntryMetadata {
            entry: Metadata::new(),
            postings: vec![product.clone()],
        },
        EntryMetadata {
            entry: BTreeMap::from([("Ui-name".to_owned(), "x".to_owned())]),
            postings: vec![],
        },
        EntryMetadata {
            entry: Metadata::new(),
            postings: vec![
                BTreeMap::from([("ui-name".to_owned(), "a\u{7}b".to_owned())]),
                Metadata::new(),
            ],
        },
        EntryMetadata {
            entry: Metadata::new(),
            postings: vec![product.clone(), Metadata::new(), Metadata::new()],
        },
    ] {
        assert!(
            matches!(
                service.append_transaction_staged_with(
                    balanced_input(),
                    refused.clone(),
                    Entered::default(),
                    |_, _, _| None
                ),
                Err(ServiceError::InvalidInput { .. })
            ),
            "{refused:?}"
        );
    }
    assert_eq!(service.lamport_clock, clock, "a refusal moves nothing");

    let first = service
        .append_transaction_staged_with(
            balanced_input(),
            with("a", product.clone()),
            Entered::default(),
            |_, _, _| None,
        )
        .expect("written");
    let second = service
        .append_transaction_staged_with(
            balanced_input(),
            with("b", product.clone()),
            Entered::default(),
            |_, _, _| None,
        )
        .expect("written");
    let retry = service
        .append_transaction_staged_with(
            balanced_input(),
            with("a", product.clone()),
            Entered::default(),
            |_, _, _| None,
        )
        .expect("the same entry");
    assert!(!first.already_existed && !second.already_existed);
    assert_ne!(
        first.transaction_identifier, second.transaction_identifier,
        "another ui-id, another entry"
    );
    assert!(retry.already_existed, "the same ui-id is the same entry");
    assert_eq!(retry.transaction_identifier, first.transaction_identifier);
    service.persist_or_reload().expect("durable");

    let service = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    let Some(Directive::Transaction(transaction)) =
        service.get_directive(&first.transaction_identifier)
    else {
        panic!("the entry is there after a restart");
    };
    assert_eq!(
        transaction.metadata.get("ui-id").map(String::as_str),
        Some("a")
    );
    assert_eq!(transaction.postings[0].metadata, product);
    assert!(transaction.postings[1].metadata.is_empty());
    remove_ledger_and_journal(&path);
}

/// `count` client keys, `ui-k000` on.
fn client_keys(count: usize) -> Metadata {
    (0..count)
        .map(|index| (format!("ui-k{index:03}"), "x".to_owned()))
        .collect()
}

/// 011 unit 4's review: a write is held to the key cap counted as it will be
/// stored, the envelope this node stamps included (author, lamport, the
/// signature, the parents of a transaction, the format marker on a v2 node),
/// so a client's own keys can never take a record past what every peer and
/// this node's next boot accept. On each format: an entry, an `open` and an
/// account record at the most keys that fit are written, and still there
/// after a restart; one key more is refused before the clock moves.
///
/// Bug-catch: WU-R68 (a write's keys counted without the envelope), WU-R69
/// (the v2 marker not counted).
#[test]
fn a_write_leaves_room_for_the_envelope_it_will_carry() {
    for format in [crate::hash::RecordFormat::V1, crate::hash::RecordFormat::V2] {
        let path = test_file_path();
        let mut service =
            LedgerService::boot_emitting(path.clone(), "test-node".to_owned(), format).unwrap();
        for account in ["Assets:Cash", "Equity:Opening"] {
            service
                .open_account(account.to_owned(), make_date(2024, 1, 1), vec![])
                .unwrap();
        }
        let marker = usize::from(format == crate::hash::RecordFormat::V2);
        // The cap, less the envelope: author, lamport, signature (and the
        // parents of a transaction), and the marker on v2.
        let entry_room = 100 - 4 - marker;
        let open_room = 100 - 3 - marker;
        // An account record carries `by` and `record` beside its keys.
        let record_room = 100 - 3 - marker - 2;

        let clock = service.lamport_clock;
        let too_many = EntryMetadata {
            entry: client_keys(entry_room + 1),
            postings: vec![],
        };
        assert!(
            matches!(
                service.append_transaction_staged_with(
                    balanced_input(),
                    too_many,
                    Entered::default(),
                    |_, _, _| None
                ),
                Err(ServiceError::ResourceLimitExceeded { .. })
            ),
            "{format:?}: an entry one key over"
        );
        assert!(
            matches!(
                service.open_account_staged_by(
                    "Assets:Over".to_owned(),
                    make_date(2024, 1, 1),
                    vec![],
                    client_keys(open_room + 1),
                    Entered::default(),
                    |_, _, _| None,
                ),
                Err(ServiceError::ResourceLimitExceeded { .. })
            ),
            "{format:?}: an open one key over"
        );
        let mut over = client_keys(record_room + 1);
        over.insert("by".to_owned(), "operator".to_owned());
        over.insert(
            "record".to_owned(),
            "00000000000000000000000000000001".to_owned(),
        );
        assert!(
            matches!(
                service.record_account_event_staged(
                    make_date(2024, 1, 2),
                    "Assets:Cash",
                    over,
                    |_, _, _| None
                ),
                Err(ServiceError::ResourceLimitExceeded { .. })
            ),
            "{format:?}: an account record one key over"
        );
        assert_eq!(
            service.lamport_clock, clock,
            "{format:?}: a refusal moves nothing"
        );

        let entry = service
            .append_transaction_staged_with(
                balanced_input(),
                EntryMetadata {
                    entry: client_keys(entry_room),
                    postings: vec![],
                },
                Entered::default(),
                |_, _, _| None,
            )
            .expect("an entry at the most keys that fit");
        let opened = service
            .open_account_staged_by(
                "Assets:Full".to_owned(),
                make_date(2024, 1, 1),
                vec![],
                client_keys(open_room),
                Entered::default(),
                |_, _, _| None,
            )
            .expect("an open at the most keys that fit");
        let mut fields = client_keys(record_room);
        fields.insert("by".to_owned(), "operator".to_owned());
        fields.insert(
            "record".to_owned(),
            "00000000000000000000000000000002".to_owned(),
        );
        let recorded = service
            .record_account_event_staged(make_date(2024, 1, 2), "Assets:Cash", fields, |_, _, _| {
                None
            })
            .expect("an account record at the most keys that fit");
        service.persist_or_reload().expect("durable");

        let service =
            LedgerService::boot_emitting(path.clone(), "test-node".to_owned(), format).unwrap();
        for identifier in [&entry.transaction_identifier, &opened, &recorded] {
            assert!(
                service.get_directive(identifier).is_some(),
                "{format:?}: {identifier} is served after a restart, not quarantined"
            );
        }
        remove_ledger_and_journal(&path);
    }
}
