//! Account records (`crate::account_record`, docs/build-log/011-web-ui-on-gl-node
//! unit 3): an `open` with its own metadata, then records changing it,
//! written like the node's other records, indexed, durable.

use super::*;

fn account_fields(nonce: &str, key: &str, value: &str) -> Metadata {
    BTreeMap::from([
        ("record".to_owned(), nonce.to_owned()),
        ("by".to_owned(), "operator".to_owned()),
        (key.to_owned(), value.to_owned()),
    ])
}

/// An `open` carries the account's own metadata beside `entered-by`; an
/// account record changes it, stamped like any record. Both sit in the DAG's
/// account index, which is rebuilt from the file at boot. A record for an
/// account never opened is refused before anything moves; a closed account
/// may still change; an `open` may not set what the node writes.
///
/// Bug-catch: WU-R45 (the account index skipped on insert), WU-R46 (a record
/// for an account never opened let through), WU-R47 (an `open`'s own keys
/// left unchecked, so a bad key reaches the file), WU-R60 (an `open` let set
/// `entered-by` or an envelope key, which the node writes).
#[test]
fn an_account_record_is_written_indexed_and_survives_a_restart() {
    let (mut service, path) = boot_empty();
    let own = BTreeMap::from([("ui-name".to_owned(), "Checking".to_owned())]);
    let opened = service
        .open_account_staged_by(
            "Assets:Bank".to_owned(),
            make_date(2024, 1, 1),
            vec![],
            own,
            Entered {
                by: Some("u_000000000000000a"),
                at: None,
            },
            |_, _, _| None,
        )
        .expect("opened");
    for refused in [
        BTreeMap::from([("entered-by".to_owned(), "u_000000000000000b".to_owned())]),
        BTreeMap::from([("openledger-lamport".to_owned(), "1".to_owned())]),
        BTreeMap::from([("Ui-name".to_owned(), "Checking".to_owned())]),
    ] {
        assert!(
            matches!(
                service.open_account_staged_by(
                    "Assets:Savings".to_owned(),
                    make_date(2024, 1, 1),
                    vec![],
                    refused.clone(),
                    Entered::default(),
                    |_, _, _| None,
                ),
                Err(ServiceError::InvalidInput { .. })
            ),
            "{refused:?}"
        );
    }

    let clock = service.lamport_clock;
    assert!(matches!(
        service.record_account_event_staged(
            make_date(2024, 1, 2),
            "Assets:Nowhere",
            account_fields("00000000000000000000000000000001", "ui-name", "Gone"),
            |_, _, _| None,
        ),
        Err(ServiceError::NoSuchAccount { .. })
    ));
    assert_eq!(service.lamport_clock, clock, "a refusal moves nothing");

    let changed = service
        .record_account_event_staged(
            make_date(2024, 1, 2),
            "Assets:Bank",
            account_fields("00000000000000000000000000000002", "ui-name", "Main"),
            |_, _, _| None,
        )
        .expect("recorded");
    service
        .close_account("Assets:Bank".to_owned(), make_date(2024, 1, 3))
        .expect("closed");
    let after_close = service
        .record_account_event_staged(
            make_date(2024, 1, 4),
            "Assets:Bank",
            account_fields("00000000000000000000000000000003", "ui-code", "1000"),
            |_, _, _| None,
        )
        .expect("a closed account may change");
    service.persist_or_reload().expect("durable");
    let indexed: Vec<&str> = service
        .dag()
        .account_metadata_records()
        .map(|(identifier, _)| identifier)
        .collect();
    assert_eq!(
        indexed,
        [opened.as_str(), changed.as_str(), after_close.as_str()],
        "the open and both records, and nothing else"
    );

    let service = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    let rebuilt: Vec<String> = service
        .dag()
        .account_metadata_records()
        .map(|(_, directive)| match directive {
            Directive::Open(open) => {
                assert_eq!(
                    open.metadata.get("ui-name").map(String::as_str),
                    Some("Checking")
                );
                assert_eq!(
                    open.metadata.get("entered-by").map(String::as_str),
                    Some("u_000000000000000a")
                );
                format!("open {}", open.account)
            }
            Directive::Event(event) => {
                assert!(event.metadata.contains_key(ENVELOPE_KEY_AUTHOR), "stamped");
                format!("record {}", event.description)
            }
            other => panic!("an open or a record, not {other:?}"),
        })
        .collect();
    assert_eq!(
        rebuilt,
        [
            "open Assets:Bank",
            "record Assets:Bank",
            "record Assets:Bank"
        ],
        "rebuilt from the file at boot"
    );
    remove_ledger_and_journal(&path);
}
