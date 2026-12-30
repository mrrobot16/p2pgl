//! An account's metadata through the API (`docs/build-log/011-web-ui-on-gl-node`,
//! unit 3): `openAccount`'s `metadata` and `updateAccount`. What the keys
//! mean is the client's; the rules and the fold are
//! [`crate::account_metadata`]'s.

use std::sync::Arc;

use async_graphql::{Context, ErrorExtensions, Result};
use ledger::model::Metadata;
use ledger::service::ServiceError;
use security::signing::{SignableMessage, SignatureProvider};

use super::mutation::{gossip_after_unlock, service_error_to_graphql};
use super::types::MetadataEntryInput;
use super::SharedLedger;
use crate::access_control::{Caller, CallerIdentifier};
use crate::account_metadata::{checked, Clearing, Requested};
use crate::ledger_commit::{
    acquire_write_permit, commit_pending, prepare_or_recover, refuse_if_local_write_cannot_fit,
    LocalWrite,
};

/// `entries` as the metadata to write, or `INVALID_INPUT` saying why not.
pub(super) fn requested(entries: Vec<MetadataEntryInput>, clearing: Clearing) -> Result<Metadata> {
    checked(
        entries
            .into_iter()
            .map(|entry| Requested {
                key: entry.key,
                value: entry.value,
            })
            .collect(),
        clearing,
    )
    .map_err(|message| service_error_to_graphql(ServiceError::InvalidInput { message }))
}

/// `updateAccount`: an account record changing `entries` on `name`, dated
/// today, by the caller, with a fresh `record` value, so setting a value the
/// account had before is a new record, not a duplicate of the old one.
pub(super) async fn update_account(
    context: &Context<'_>,
    name: String,
    entries: Vec<MetadataEntryInput>,
) -> Result<bool> {
    if entries.is_empty() {
        return Err(service_error_to_graphql(ServiceError::InvalidInput {
            message: "updateAccount needs at least one metadata key".to_owned(),
        }));
    }
    let changes = requested(entries, Clearing::Allowed)?;
    let ledger = context.data::<SharedLedger>().map_err(|_| {
        async_graphql::Error::new("Ledger service not initialized")
            .extend_with(|_, extension| extension.set("code", "INTERNAL"))
    })?;
    let by = match context.data::<Caller>().map(|caller| &caller.who) {
        Ok(CallerIdentifier::User(user_identifier)) => user_identifier.clone(),
        Ok(CallerIdentifier::Operator) => "operator".to_owned(),
        // As `setLabel`: a request the role check let through always has one.
        Err(_) => {
            return Err(
                async_graphql::Error::new("no authenticated caller for this request")
                    .extend_with(|_, extension| extension.set("code", "FORBIDDEN")),
            )
        }
    };
    let today = chrono::Utc::now().date_naive();
    let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();
    let mut fields = changes;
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
            date: today,
            event_type: ledger::account_record::ACCOUNT_EVENT_TYPE,
            description: &name,
            fields: &fields,
        },
        None,
        signer.as_deref(),
    )
    .map_err(service_error_to_graphql)?;
    let content_identifier = service
        .record_account_event_staged(today, &name, fields, |identifier, parents, lamport| {
            signer.as_ref().and_then(|provider| {
                provider.sign(&SignableMessage {
                    content_identifier: identifier,
                    is_transaction: false,
                    parents,
                    lamport,
                })
            })
        })
        .map_err(service_error_to_graphql)?;
    // M-39: see `append_transaction`.
    let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
        .await
        .map_err(service_error_to_graphql)?;
    // L-18: gossip after the lock is dropped, as every mutation does.
    let to_gossip = service.get_directive(&content_identifier).cloned();
    drop(service);
    commit_pending(ledger, pending, permit)
        .await
        .map_err(service_error_to_graphql)?;
    gossip_after_unlock(context, to_gossip).await;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use crate::graphql::access::test_node::{node, TestNode, OPERATOR};
    use crate::graphql::ExecuteAsOperator;

    const OPEN: &str = "mutation($name: String!, $metadata: [MetadataInput!]) \
        { openAccount(name: $name, date: \"2026-01-01\", metadata: $metadata) }";
    const UPDATE: &str = "mutation($name: String!, $metadata: [MetadataInput!]!) \
        { updateAccount(name: $name, metadata: $metadata) }";
    const ACCOUNTS: &str = "{ accounts { name metadata { key value } } }";
    const GRANT: &str = "mutation($name: String, $role: AccessRole!) \
        { grantAccess(name: $name, role: $role) { key } }";

    fn code(body: &Value) -> Option<&str> {
        body["errors"][0]["extensions"]["code"].as_str()
    }

    fn entries(pairs: &[(&str, &str)]) -> Value {
        pairs
            .iter()
            .map(|(key, value)| json!({ "key": key, "value": value }))
            .collect()
    }

    async fn key_for(node: &TestNode, name: &str, role: &str) -> String {
        let (_, body) = node
            .post(
                OPERATOR,
                json!({ "query": GRANT, "variables": { "name": name, "role": role } }),
            )
            .await;
        body["data"]["grantAccess"]["key"]
            .as_str()
            .unwrap_or_else(|| panic!("a key: {body}"))
            .to_owned()
    }

    async fn send(node: &TestNode, key: &str, query: &str, variables: Value) -> Value {
        node.post(key, json!({ "query": query, "variables": variables }))
            .await
            .1
    }

    async fn metadata_of(node: &TestNode, account: &str) -> Vec<(String, String)> {
        let body = send(node, OPERATOR, ACCOUNTS, json!({})).await;
        body["data"]["accounts"]
            .as_array()
            .unwrap_or_else(|| panic!("accounts: {body}"))
            .iter()
            .find(|entry| entry["name"] == account)
            .unwrap_or_else(|| panic!("{account}: {body}"))["metadata"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|entry| {
                (
                    entry["key"].as_str().expect("key").to_owned(),
                    entry["value"].as_str().expect("value").to_owned(),
                )
            })
            // 023: an `open` says when it was written, a time that differs
            // each run: checked to be one, and left out of what is compared.
            .filter(|(key, value)| {
                let time = key == ledger::access_record::ENTERED_AT;
                assert!(!time || ledger::access_record::is_time(value), "{value}");
                !time
            })
            .collect()
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    /// 011 unit 3, as the UI calls it: an account opened with its `ui-` keys
    /// reads them back, sorted; a writer's `updateAccount` changes one key,
    /// clears another and adds a third, the rest kept. A read key may not
    /// change one; an account never opened is `NO_SUCH_ACCOUNT`; a key that
    /// is not `ui-`, no key at all, or an empty value at open are
    /// `INVALID_INPUT`, and nothing is written.
    ///
    /// Bug-catch: WU-R55 (`openAccount` dropping its metadata), WU-R56
    /// (`accounts` not showing it), WU-R57 (`updateAccount` with no key
    /// writing an empty record).
    #[tokio::test]
    async fn the_ui_opens_an_account_with_metadata_and_changes_it() {
        let node = node(true, None);
        let account = "Assets:Bank:Checking";
        let opened = send(
            &node,
            OPERATOR,
            OPEN,
            json!({ "name": account, "metadata": entries(&[
                ("ui-id", "7c2e5d1a-0b3f-4c1e-9a77-2f6d0c4b8e10"),
                ("ui-name", "Checking"),
                ("ui-category", "BANK"),
            ]) }),
        )
        .await;
        assert_eq!(opened["data"]["openAccount"], true, "{opened}");
        assert_eq!(
            metadata_of(&node, account).await,
            pairs(&[
                ("ui-category", "BANK"),
                ("ui-id", "7c2e5d1a-0b3f-4c1e-9a77-2f6d0c4b8e10"),
                ("ui-name", "Checking"),
            ])
        );

        let writer = key_for(&node, "Bea", "WRITE").await;
        let changed = send(
            &node,
            &writer,
            UPDATE,
            json!({ "name": account, "metadata": entries(&[
                ("ui-name", "Main"),
                ("ui-category", ""),
                ("ui-code", "1000"),
            ]) }),
        )
        .await;
        assert_eq!(changed["data"]["updateAccount"], true, "{changed}");
        let expected = pairs(&[
            ("ui-code", "1000"),
            ("ui-id", "7c2e5d1a-0b3f-4c1e-9a77-2f6d0c4b8e10"),
            ("ui-name", "Main"),
        ]);
        assert_eq!(metadata_of(&node, account).await, expected);

        let reader = key_for(&node, "Cy", "READ").await;
        let refused = send(
            &node,
            &reader,
            UPDATE,
            json!({ "name": account, "metadata": entries(&[("ui-name", "Mine")]) }),
        )
        .await;
        assert_eq!(code(&refused), Some("FORBIDDEN"), "{refused}");
        for (variables, expected_code) in [
            (
                json!({ "name": "Assets:Nowhere", "metadata": entries(&[("ui-name", "x")]) }),
                "NO_SUCH_ACCOUNT",
            ),
            (
                json!({ "name": account, "metadata": entries(&[("note", "x")]) }),
                "INVALID_INPUT",
            ),
            (json!({ "name": account, "metadata": [] }), "INVALID_INPUT"),
        ] {
            let body = send(&node, &writer, UPDATE, variables.clone()).await;
            assert_eq!(code(&body), Some(expected_code), "{variables}: {body}");
        }
        let body = send(
            &node,
            OPERATOR,
            OPEN,
            json!({ "name": "Assets:Savings", "metadata": entries(&[("ui-name", "")]) }),
        )
        .await;
        assert_eq!(code(&body), Some("INVALID_INPUT"), "{body}");
        assert_eq!(
            metadata_of(&node, account).await,
            expected,
            "no refusal wrote anything"
        );
    }

    /// 011 unit 3: metadata typed into the `.bean` by hand is operator input,
    /// as for any record: an `open`'s own keys (a `ui-` one and another
    /// tool's) and a hand-written account record show on `accounts`, the
    /// record's value over the `open`'s.
    ///
    /// Bug-catch: WU-R45 (the account index skipped on insert, so nothing read
    /// at boot shows).
    #[tokio::test]
    async fn metadata_typed_into_the_bean_shows() {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(
            &bean_path,
            "2024-01-01 open Assets:Cash\n  ui-name: \"Till\"\n  note: \"typed by hand\"\n\
             2024-01-02 event \"openledger-account\" \"Assets:Cash\"\n  ui-name: \"Front till\"\n",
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
        let response = schema.execute_as_operator(ACCOUNTS).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        let data = response.data.into_json().unwrap();
        assert_eq!(
            data["accounts"][0],
            json!({
                "name": "Assets:Cash",
                "metadata": [
                    { "key": "note", "value": "typed by hand" },
                    { "key": "ui-name", "value": "Front till" },
                ],
            })
        );
    }

    /// 011 unit 3c, as the UI asked (2026-12-02): bank history older than
    /// an account made today is `ACCOUNT_NOT_OPEN` until a writer's
    /// `openAccountEarlier` opens it earlier; `openedOn` then gives the new
    /// date, the account's own keys are kept, and the history books. A
    /// read key may not; a date on or after the opening is
    /// `OPEN_NOT_EARLIER`, an account never opened `NO_SUCH_ACCOUNT`.
    ///
    /// Bug-catch: WU-R188 (`openAccountEarlier` writing no `entered-by`, so
    /// the earlier `open` names nobody).
    #[tokio::test]
    async fn the_ui_opens_an_account_earlier_for_older_bank_history() {
        const EARLIER: &str = "mutation($name: String!, $date: Date!) \
            { openAccountEarlier(name: $name, date: $date) }";
        const BOOK: &str = r#"mutation { appendTransaction(input: { date: "2026-09-07",
            narration: "Invoice 12", postings: [
            { account: "Assets:Bank", amount: { number: "500", currency: "USD" } },
            { account: "Income:Coding-Services" }] }) { txid } }"#;
        let node = node(true, None);
        let account = "Income:Coding-Services";
        let bank = r#"mutation { openAccount(name: "Assets:Bank", date: "2026-01-01") }"#;
        assert_eq!(
            send(&node, OPERATOR, bank, json!({})).await["data"]["openAccount"],
            true
        );
        let today = "mutation($name: String!, $metadata: [MetadataInput!]) \
            { openAccount(name: $name, date: \"2026-12-02\", metadata: $metadata) }";
        let opened = send(
            &node,
            OPERATOR,
            today,
            json!({ "name": account, "metadata": entries(&[("ui-name", "Coding")]) }),
        )
        .await;
        assert_eq!(opened["data"]["openAccount"], true, "{opened}");
        let refused = send(&node, OPERATOR, BOOK, json!({})).await;
        assert_eq!(code(&refused), Some("ACCOUNT_NOT_OPEN"), "{refused}");

        let reader = key_for(&node, "Cy", "READ").await;
        let earlier = json!({ "name": account, "date": "2026-01-01" });
        let body = send(&node, &reader, EARLIER, earlier.clone()).await;
        assert_eq!(code(&body), Some("FORBIDDEN"), "{body}");
        let writer = key_for(&node, "Bea", "WRITE").await;
        let body = send(&node, &writer, EARLIER, earlier.clone()).await;
        assert_eq!(body["data"]["openAccountEarlier"], true, "{body}");

        let listed = send(&node, OPERATOR, "{ accounts { name openedOn } }", json!({})).await;
        let opened_on = listed["data"]["accounts"]
            .as_array()
            .unwrap_or_else(|| panic!("accounts: {listed}"))
            .iter()
            .find(|entry| entry["name"] == account)
            .unwrap_or_else(|| panic!("{account}: {listed}"))["openedOn"]
            .clone();
        assert_eq!(opened_on, "2026-01-01");
        // The account's own keys are kept; `entered-by` names who opened it
        // last, as when another person reopens a closed account.
        let metadata = metadata_of(&node, account).await;
        assert_eq!(metadata.len(), 2, "{metadata:?}");
        assert_eq!(metadata[0].0, "entered-by");
        assert!(metadata[0].1.starts_with("u_"), "{metadata:?}");
        assert_eq!(metadata[1], pairs(&[("ui-name", "Coding")])[0]);
        let booked = send(&node, OPERATOR, BOOK, json!({})).await;
        assert!(booked["errors"].is_null(), "the history books: {booked}");

        for (variables, expected_code) in [
            (earlier, "OPEN_NOT_EARLIER"),
            (
                json!({ "name": "Income:Nowhere", "date": "2026-01-01" }),
                "NO_SUCH_ACCOUNT",
            ),
        ] {
            let body = send(&node, &writer, EARLIER, variables.clone()).await;
            assert_eq!(code(&body), Some(expected_code), "{variables}: {body}");
        }
    }
}
