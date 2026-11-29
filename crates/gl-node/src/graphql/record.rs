//! The UI's own records through the API (`docs/build-log/011-web-ui-on-gl-node`,
//! unit 5): `writeRecord` and `records`. A record is an `event` whose type
//! starts with `ui-` (`ledger::ui_record`); the node checks its form and
//! size, and lists every record of a type in one order on every node. What a
//! type means and how its records fold is the UI's (decision 13).

use std::sync::Arc;

use async_graphql::{Context, ErrorExtensions, Result};
use ledger::model::Directive;
use ledger::service::ServiceError;
use security::signing::{SignableMessage, SignatureProvider};

use super::account::requested;
use super::mutation::{gossip_after_unlock, service_error_to_graphql};
use super::query::{clamp_journal_limit, clamp_journal_offset, shown_metadata};
use super::scalars::DateScalar;
use super::types::{LedgerRecord, MetadataEntryInput};
use super::SharedLedger;
use crate::access_control::{Caller, CallerIdentifier};
use crate::account_metadata::Clearing;
use crate::ledger_commit::{
    acquire_write_permit, commit_pending, prepare_or_recover, refuse_if_local_write_cannot_fit,
    LocalWrite,
};
use ledger::ui_record::UI_RECORD_PREFIX;

/// The longest record type, in characters.
pub const MAXIMUM_TYPE_CHARS: usize = 100;

/// The longest record description, in characters.
pub const MAXIMUM_DESCRIPTION_CHARS: usize = 1_000;

/// Why `record_type` cannot be a UI record's type, if it cannot: `ui-` then
/// at least one lowercase letter, digit or `-`, at most
/// [`MAXIMUM_TYPE_CHARS`] characters in all.
pub(super) fn type_refusal(record_type: &str) -> Option<String> {
    let well_formed = record_type.chars().count() <= MAXIMUM_TYPE_CHARS
        && record_type
            .strip_prefix(UI_RECORD_PREFIX)
            .is_some_and(|rest| {
                !rest.is_empty()
                    && rest.chars().all(|character| {
                        character.is_ascii_lowercase()
                            || character.is_ascii_digit()
                            || character == '-'
                    })
            });
    (!well_formed).then(|| {
        format!(
            "a record's type must be `{UI_RECORD_PREFIX}` then lowercase letters, digits and `-`, \
             at most {MAXIMUM_TYPE_CHARS} characters"
        )
    })
}

/// Why `description` cannot be a record's description, if it cannot: 1 to
/// [`MAXIMUM_DESCRIPTION_CHARS`] characters, no control character.
pub(super) fn description_refusal(description: &str) -> Option<String> {
    let length = description.chars().count();
    (length == 0 || length > MAXIMUM_DESCRIPTION_CHARS || description.chars().any(char::is_control))
        .then(|| {
            format!(
            "a record's description must be 1 to {MAXIMUM_DESCRIPTION_CHARS} characters with no \
             control character"
        )
        })
}

/// `directive`, stored under `identifier`, as the API shows a UI record; none
/// for anything else.
fn record_to_graphql(identifier: &str, directive: &Directive) -> Option<LedgerRecord> {
    let Directive::Event(event) = directive else {
        return None;
    };
    Some(LedgerRecord {
        identifier: identifier.to_owned(),
        date: DateScalar(event.date),
        record_type: event.event_type.clone(),
        description: event.description.clone(),
        metadata: shown_metadata(&event.metadata),
    })
}

/// `records`: every UI record of `record_type`, in lamport then content-id
/// order, paged. Boot stamps a record typed by hand when it adopts it, so
/// every record here carries a lamport; one without would count as 0, as in
/// `account_metadata::current`.
pub(super) async fn records(
    context: &Context<'_>,
    record_type: String,
    limit: i32,
    offset: i32,
) -> Vec<LedgerRecord> {
    let Ok(ledger) = context.data::<SharedLedger>() else {
        return Vec::new();
    };
    let service = ledger.read().await;
    let mut matching: Vec<(u64, &str, &Directive)> = service
        .dag()
        .ui_records()
        .filter_map(|(identifier, directive)| match directive {
            Directive::Event(event) if event.event_type == record_type => {
                let lamport = event
                    .metadata
                    .get("openledger-lamport")
                    .and_then(|lamport| lamport.parse().ok())
                    .unwrap_or(0);
                Some((lamport, identifier, directive))
            }
            _ => None,
        })
        .collect();
    matching.sort_by(|first, second| (first.0, first.1).cmp(&(second.0, second.1)));
    matching
        .into_iter()
        .skip(clamp_journal_offset(offset))
        .take(clamp_journal_limit(limit))
        .filter_map(|(_, identifier, directive)| record_to_graphql(identifier, directive))
        .collect()
}

/// `writeRecord`: one of the UI's records, dated `date` or today (UTC), by
/// the caller, with a fresh `record` value.
pub(super) async fn write_record(
    context: &Context<'_>,
    record_type: String,
    description: String,
    date: Option<DateScalar>,
    entries: Vec<MetadataEntryInput>,
) -> Result<LedgerRecord> {
    let invalid =
        |message: String| service_error_to_graphql(ServiceError::InvalidInput { message });
    if let Some(message) = type_refusal(&record_type) {
        return Err(invalid(message));
    }
    if let Some(message) = description_refusal(&description) {
        return Err(invalid(message));
    }
    let mut fields = requested(entries, Clearing::Allowed)?;
    let ledger = context.data::<SharedLedger>().map_err(|_| {
        async_graphql::Error::new("Ledger service not initialized")
            .extend_with(|_, extension| extension.set("code", "INTERNAL"))
    })?;
    let by = match context.data::<Caller>().map(|caller| &caller.who) {
        Ok(CallerIdentifier::User(user_identifier)) => user_identifier.clone(),
        Ok(CallerIdentifier::Operator) => "operator".to_owned(),
        Err(_) => {
            return Err(
                async_graphql::Error::new("no authenticated caller for this request")
                    .extend_with(|_, extension| extension.set("code", "FORBIDDEN")),
            )
        }
    };
    let date = date.map_or_else(|| chrono::Utc::now().date_naive(), |date| date.0);
    let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();
    fields.insert("by".to_owned(), by);
    fields.insert(
        ledger::access_record::ACCESS_RECORD_NONCE.to_owned(),
        crate::access_list::new_record_nonce(),
    );

    let permit = acquire_write_permit(ledger).await;
    let mut service = ledger.write().await;
    // T77 / L-71: see `append_transaction`.
    refuse_if_local_write_cannot_fit(
        &service,
        LocalWrite::Event {
            date,
            event_type: &record_type,
            description: &description,
            fields: &fields,
        },
        None,
        signer.as_deref(),
    )
    .map_err(service_error_to_graphql)?;
    let content_identifier = service
        .record_ui_event_staged(
            date,
            &record_type,
            &description,
            fields,
            |identifier, parents, lamport| {
                signer.as_ref().and_then(|provider| {
                    provider.sign(&SignableMessage {
                        content_identifier: identifier,
                        is_transaction: false,
                        parents,
                        lamport,
                    })
                })
            },
        )
        .map_err(service_error_to_graphql)?;
    // M-39: see `append_transaction`.
    let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
        .await
        .map_err(service_error_to_graphql)?;
    let written = service.get_directive(&content_identifier).cloned();
    drop(service);
    commit_pending(ledger, pending, permit)
        .await
        .map_err(service_error_to_graphql)?;
    let record = written
        .as_ref()
        .and_then(|directive| record_to_graphql(&content_identifier, directive));
    // L-18: gossip after the lock is dropped, as every mutation does.
    gossip_after_unlock(context, written).await;
    record.ok_or_else(|| {
        async_graphql::Error::new("the record was written but could not be read back")
            .extend_with(|_, extension| extension.set("code", "INTERNAL"))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use crate::graphql::access::test_node::{node, TestNode, OPERATOR};
    use crate::graphql::ExecuteAsOperator;

    const WRITE: &str = "mutation($type: String!, $description: String!, $date: Date, \
        $metadata: [MetadataInput!]!) { writeRecord(type: $type, description: $description, \
        date: $date, metadata: $metadata) { id date type description metadata { key value } } }";
    const RECORDS: &str = "query($type: String!, $limit: Int!, $offset: Int!) \
        { records(type: $type, limit: $limit, offset: $offset) \
        { id date type description metadata { key value } } }";
    const GRANT: &str = "mutation($name: String, $role: AccessRole!) \
        { grantAccess(name: $name, role: $role) { userId key } }";

    fn entries(pairs: &[(&str, &str)]) -> Value {
        pairs
            .iter()
            .map(|(key, value)| json!({ "key": key, "value": value }))
            .collect()
    }

    fn code(body: &Value) -> Option<&str> {
        body["errors"][0]["extensions"]["code"].as_str()
    }

    async fn person(node: &TestNode, name: &str, role: &str) -> (String, String) {
        let (_, body) = node
            .post(
                OPERATOR,
                json!({ "query": GRANT, "variables": { "name": name, "role": role } }),
            )
            .await;
        let granted = &body["data"]["grantAccess"];
        (
            granted["userId"].as_str().expect("{body}").to_owned(),
            granted["key"].as_str().expect("{body}").to_owned(),
        )
    }

    async fn write(
        node: &TestNode,
        key: &str,
        record_type: &str,
        description: &str,
        metadata: &[(&str, &str)],
    ) -> Value {
        node.post(
            key,
            json!({ "query": WRITE, "variables": {
                "type": record_type, "description": description, "metadata": entries(metadata),
            } }),
        )
        .await
        .1
    }

    async fn listed(node: &TestNode, record_type: &str, limit: u32, offset: u32) -> Vec<Value> {
        let body = node
            .post(
                OPERATOR,
                json!({ "query": RECORDS, "variables": {
                    "type": record_type, "limit": limit, "offset": offset,
                } }),
            )
            .await
            .1;
        body["data"]["records"]
            .as_array()
            .unwrap_or_else(|| panic!("records: {body}"))
            .clone()
    }

    fn value_of<'a>(record: &'a Value, key: &str) -> Option<&'a str> {
        record["metadata"]
            .as_array()?
            .iter()
            .find(|entry| entry["key"] == key)
            .and_then(|entry| entry["value"].as_str())
    }

    /// 011 unit 5, as the UI calls it: a writer defines a dimension, two of
    /// its values and the schema record; `records(type:)` lists each type's
    /// records in order, with the UI's keys and the node's `by` (the writer)
    /// and `record`, and pages them; the same record written twice is two.
    ///
    /// Bug-catch: WU-R72 (the UI record index skipped on insert), WU-R73
    /// (`by` not the writer).
    #[tokio::test]
    async fn the_ui_writes_its_records_and_lists_them_by_type() {
        let node = node(true, None);
        let (writer_identifier, writer) = person(&node, "Bea", "WRITE").await;
        let body = write(
            &node,
            &writer,
            "ui-dimension",
            "project",
            &[("ui-label", "Project"), ("ui-level", "line")],
        )
        .await;
        assert_eq!(
            body["data"]["writeRecord"]["type"], "ui-dimension",
            "{body}"
        );
        for (value, label) in [("P-104", "Kitchen remodel"), ("P-105", "Roof")] {
            let body = write(
                &node,
                &writer,
                "ui-dimension-value",
                value,
                &[("ui-dimension", "project"), ("ui-label", label)],
            )
            .await;
            assert!(body["errors"].is_null(), "{body}");
        }
        let body = write(&node, &writer, "ui-schema", "1", &[]).await;
        assert!(body["errors"].is_null(), "{body}");

        let values = listed(&node, "ui-dimension-value", 100, 0).await;
        let descriptions: Vec<&str> = values
            .iter()
            .map(|record| record["description"].as_str().expect("description"))
            .collect();
        assert_eq!(descriptions, ["P-104", "P-105"]);
        assert_eq!(value_of(&values[0], "ui-label"), Some("Kitchen remodel"));
        assert_eq!(value_of(&values[0], "ui-dimension"), Some("project"));
        assert_eq!(value_of(&values[0], "by"), Some(writer_identifier.as_str()));
        assert!(value_of(&values[0], "record").is_some_and(|nonce| nonce.len() == 32));
        assert_eq!(listed(&node, "ui-dimension", 100, 0).await.len(), 1);
        assert_eq!(listed(&node, "ui-schema", 100, 0).await.len(), 1);
        let second = listed(&node, "ui-dimension-value", 1, 1).await;
        assert_eq!(second.len(), 1);
        assert_eq!(second[0]["description"], "P-105", "paged");

        let again = write(&node, &writer, "ui-schema", "1", &[]).await;
        assert!(again["errors"].is_null(), "{again}");
        let schema = listed(&node, "ui-schema", 100, 0).await;
        assert_eq!(schema.len(), 2, "the same record twice is two");
        assert_ne!(schema[0]["id"], schema[1]["id"]);
    }

    /// 011 unit 5: a record's type is `ui-` then lowercase letters, digits
    /// and `-`, at most 100 characters (never one of the node's own), its
    /// description 1 to 1,000 characters with no control character, its keys
    /// `ui-`; anything else is `INVALID_INPUT`, a read key is `FORBIDDEN`, and
    /// nothing is written.
    ///
    /// Bug-catch: WU-R74 (the type rule loosened), WU-R75 (the description
    /// rule loosened).
    #[tokio::test]
    async fn a_record_is_held_to_its_form() {
        let node = node(true, None);
        let long_type = format!("ui-{}", "a".repeat(98));
        let long_description = "d".repeat(1_001);
        for (record_type, description, metadata) in [
            ("openledger-label", "Acme", vec![]),
            ("ui-", "x", vec![]),
            ("ui-Dimension", "x", vec![]),
            ("ui-dim value", "x", vec![]),
            ("x-dimension", "x", vec![]),
            (long_type.as_str(), "x", vec![]),
            ("ui-dimension", "", vec![]),
            ("ui-dimension", long_description.as_str(), vec![]),
            ("ui-dimension", "a\nb", vec![]),
            ("ui-dimension", "x", vec![("note", "x")]),
        ] {
            let body = write(&node, OPERATOR, record_type, description, &metadata).await;
            assert_eq!(
                code(&body),
                Some("INVALID_INPUT"),
                "{record_type} {description:?}: {body}"
            );
        }
        let (_, reader) = person(&node, "Cy", "READ").await;
        let body = write(&node, &reader, "ui-dimension", "project", &[]).await;
        assert_eq!(code(&body), Some("FORBIDDEN"), "{body}");
        for record_type in ["openledger-label", "ui-dimension", long_type.as_str()] {
            assert!(listed(&node, record_type, 100, 0).await.is_empty());
        }
    }

    /// 011 unit 5: `records` lists in lamport then content-id order, not in
    /// the order the records reached this node: two records already
    /// stamped by another node, the later lamport dated first, list by their
    /// lamports. A record typed into the `.bean` by hand is listed too.
    ///
    /// Bug-catch: WU-R76 (records listed in arrival order).
    #[tokio::test]
    async fn records_are_listed_in_fold_order_whatever_the_arrival() {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(
            &bean_path,
            "2026-01-01 event \"ui-rule\" \"later\"\n  openledger-author: \"peer\"\n  \
             openledger-lamport: \"9\"\n\n\
             2026-01-02 event \"ui-rule\" \"earlier\"\n  openledger-author: \"peer\"\n  \
             openledger-lamport: \"4\"\n\n\
             2026-01-03 event \"ui-rule\" \"typed by hand\"\n  ui-match: \"Home Depot\"\n",
        )
        .unwrap();
        let service =
            ledger::service::LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let ledger: crate::graphql::SharedLedger =
            std::sync::Arc::new(tokio::sync::RwLock::new(service));
        let schema = crate::graphql::build_schema_with_service(
            ledger,
            crate::graphql::broadcast::TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            std::sync::Arc::new(security::signing::DisabledSignatureProvider),
            true,
            None,
        );
        let response = schema
            .execute_as_operator("{ records(type: \"ui-rule\") { description } }")
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        let data = response.data.into_json().unwrap();
        let descriptions: Vec<&str> = data["records"]
            .as_array()
            .expect("records")
            .iter()
            .map(|record| record["description"].as_str().expect("description"))
            .collect();
        assert_eq!(descriptions, ["earlier", "later", "typed by hand"]);
    }
}
