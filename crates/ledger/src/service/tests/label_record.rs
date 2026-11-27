//! Label records (`crate::label_record`, docs/build-log/011-web-ui-on-gl-node
//! unit 2): written like the node's access records, indexed, durable.

use super::*;

fn label_fields(nonce: &str) -> Metadata {
    BTreeMap::from([
        ("record".to_owned(), nonce.to_owned()),
        ("by".to_owned(), "operator".to_owned()),
    ])
}

/// The node writes a label record as it writes an access record: stamped, in
/// the DAG's label index (and only there), durable across a restart — the
/// index rebuilt from the file at boot. Setting a label the company had
/// before is a new record, since each carries its own `record` value; one
/// without a `record` value is refused before anything moves.
///
/// Bug-catch: skip the label index on insert and the node finds no label;
/// let a label record through without its `record` value and going back to
/// an earlier label is a duplicate, leaving the newer one current.
#[test]
fn a_label_record_is_written_indexed_and_survives_a_restart() {
    let (mut service, path) = boot_empty();
    service
        .open_account("Assets:Cash".to_owned(), make_date(2024, 1, 1), vec![])
        .expect("an ordinary record beside it");
    let clock = service.lamport_clock;
    let unstamped = BTreeMap::from([("by".to_owned(), "operator".to_owned())]);
    assert!(matches!(
        service.record_label_event_staged(make_date(2024, 1, 2), "Acme", unstamped, |_, _, _| None),
        Err(ServiceError::InvalidInput { .. })
    ));
    assert_eq!(service.lamport_clock, clock, "a refusal moves nothing");

    let date = make_date(2024, 1, 2);
    let mut written = Vec::new();
    for (label, nonce) in [
        ("Acme", "00000000000000000000000000000001"),
        ("Acme Plumbing LLC", "00000000000000000000000000000002"),
        ("Acme", "00000000000000000000000000000003"),
    ] {
        written.push(
            service
                .record_label_event_staged(date, label, label_fields(nonce), |_, _, _| None)
                .expect("recorded"),
        );
    }
    service.persist_or_reload().expect("durable");
    let indexed: Vec<&str> = service
        .dag()
        .label_records()
        .map(|(identifier, _)| identifier)
        .collect();
    let written: Vec<&str> = written.iter().map(String::as_str).collect();
    assert_eq!(indexed, written, "every label record, and only those");
    assert_eq!(
        service.dag().access_records().count(),
        0,
        "not an access record"
    );

    let service = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    let labels: Vec<&str> = service
        .dag()
        .label_records()
        .map(|(_, directive)| match directive {
            Directive::Event(event) => {
                assert!(event.metadata.contains_key(ENVELOPE_KEY_AUTHOR), "stamped");
                event.description.as_str()
            }
            other => panic!("an event, not {other:?}"),
        })
        .collect();
    assert_eq!(labels.len(), 3, "rebuilt from the file at boot: {labels:?}");
    assert_eq!(labels.iter().filter(|label| **label == "Acme").count(), 2);
    remove_ledger_and_journal(&path);
}
