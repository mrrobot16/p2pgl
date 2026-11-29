//! The UI's own records (`crate::ui_record`, docs/build-log/011-web-ui-on-gl-node
//! unit 5): written like the node's records, indexed, durable, and never one
//! of the node's own types.

use super::*;

fn fields(nonce: &str) -> Metadata {
    BTreeMap::from([
        ("record".to_owned(), nonce.to_owned()),
        ("by".to_owned(), "operator".to_owned()),
        ("ui-label".to_owned(), "Project".to_owned()),
    ])
}

/// A UI record is written stamped, in the DAG's UI record index (and only
/// there), and the index is rebuilt from the file at boot. A type that is
/// not `ui-` (one of the node's own, `openledger-label`) is refused before
/// anything moves, whatever the API above checked.
///
/// Bug-catch: WU-R72 (the UI record index skipped on insert), WU-R77 (the
/// ledger letting a non-`ui-` type through).
#[test]
fn a_ui_record_is_written_indexed_and_survives_a_restart() {
    let (mut service, path) = boot_empty();
    let clock = service.lamport_clock;
    for refused in ["openledger-label", "openledger-account", "dimension"] {
        assert!(
            matches!(
                service.record_ui_event_staged(
                    make_date(2026, 1, 1),
                    refused,
                    "project",
                    fields("00000000000000000000000000000001"),
                    |_, _, _| None,
                ),
                Err(ServiceError::InvalidInput { .. })
            ),
            "{refused}"
        );
    }
    assert_eq!(service.lamport_clock, clock, "a refusal moves nothing");
    let written = service
        .record_ui_event_staged(
            make_date(2026, 1, 1),
            "ui-dimension",
            "project",
            fields("00000000000000000000000000000002"),
            |_, _, _| None,
        )
        .expect("written");
    service.persist_or_reload().expect("durable");
    assert_eq!(service.dag().label_records().count(), 0, "not a label");
    assert_eq!(service.dag().account_metadata_records().count(), 0);

    let service = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    let indexed: Vec<(&str, String)> = service
        .dag()
        .ui_records()
        .map(|(identifier, directive)| match directive {
            Directive::Event(event) => (
                identifier,
                format!("{} {}", event.event_type, event.description),
            ),
            other => panic!("an event, not {other:?}"),
        })
        .collect();
    assert_eq!(
        indexed,
        [(written.as_str(), "ui-dimension project".to_owned())]
    );
    remove_ledger_and_journal(&path);
}
