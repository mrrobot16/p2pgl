//! Editing and deleting entries, as a UI calls them
//! (`docs/build-log/014-corrections`, unit 2).

use std::sync::Arc;

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};
use crate::graphql::broadcast::TransactionBroadcast;
use crate::graphql::{build_schema_with_service, ExecuteAsOperator, SharedLedger};

const OPEN: &str = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
const APPEND: &str = "mutation($input: TransactionInput!) { appendTransaction(input: $input) \
    { txid alreadyExisted } }";
const EDIT: &str = "mutation($txid: TxId!, $input: TransactionInput!) \
    { editTransaction(txid: $txid, input: $input) \
    { txid alreadyExisted narration enteredBy metadata { key value } } }";
const DELETE: &str = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) \
    { txid ok code message currentTxid } }";

async fn send_as(node: &TestNode, key: &str, query: &str, variables: Value) -> Value {
    node.post(key, json!({ "query": query, "variables": variables }))
        .await
        .1
}

async fn send(node: &TestNode, query: &str, variables: Value) -> Value {
    send_as(node, OPERATOR, query, variables).await
}

/// `amount` from `Assets:Bank` to `Expenses:Food`.
fn entry(narration: &str, amount: &str, links: &[&str]) -> Value {
    json!({
        "date": "2026-02-01",
        "narration": narration,
        "links": links,
        "metadata": [{ "key": "ui-id", "value": "e1" }],
        "postings": [
            { "account": "Expenses:Food", "amount": { "number": amount, "currency": "USD" } },
            { "account": "Assets:Bank" },
        ],
    })
}

async fn appended(node: &TestNode, input: Value) -> String {
    let body = send(node, APPEND, json!({ "input": input })).await;
    let identifier = body["data"]["appendTransaction"]["txid"].as_str();
    identifier.unwrap_or_else(|| panic!("{body}")).to_owned()
}

async fn books(node: &TestNode) -> Value {
    let body = send(
        node,
        "{ journal(limit: 10) { narration } account(name: \"Expenses:Food\") \
         { balances { number } } verify { ok } }",
        json!({}),
    )
    .await;
    assert_eq!(body["data"]["verify"]["ok"], true, "{body}");
    let entries = body["data"]["journal"].as_array().expect("a journal");
    let names: Vec<&Value> = entries.iter().map(|entry| &entry["narration"]).collect();
    json!([names, body["data"]["account"]["balances"][0]["number"]])
}

async fn with_accounts() -> TestNode {
    let node = node(true, None);
    for account in ["Assets:Bank", "Expenses:Food"] {
        let body = send(&node, OPEN, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    node
}

/// A bookkeeper edits an entry and the books have it, entered by them; a
/// retry writes nothing; the old version is refused with the current one
/// beside the code, null once deleted. Entering the deleted entry's very
/// content again is refused. A read key may do neither.
///
/// Bug-catch: CO-R50 (no `currentTxid` beside the code), CO-R51 (a late retry
/// of a deleted entry answered as if it were there).
#[tokio::test]
async fn a_bookkeeper_edits_and_deletes_an_entry() {
    let node = with_accounts().await;
    let mut keys = Vec::new();
    for role in ["WRITE", "READ"] {
        let grant = "mutation($role: AccessRole!) { grantAccess(name: \"P\", role: $role) \
            { userId key } }";
        let body = send(&node, grant, json!({ "role": role })).await;
        keys.push(body["data"]["grantAccess"].clone());
    }
    let key = |index: usize| keys[index]["key"].as_str().expect("a key");
    let old = appended(&node, entry("Lunch", "12.50", &[])).await;

    let change = json!({ "txid": old, "input": entry("Dinner", "21.00", &[]) });
    let refused = send_as(&node, key(1), EDIT, change.clone()).await;
    assert!(refused["data"].is_null(), "a read key: {refused}");
    let body = send_as(&node, key(0), EDIT, change.clone()).await;
    let edited = &body["data"]["editTransaction"];
    assert_eq!(edited["alreadyExisted"], false, "{body}");
    assert_eq!(edited["enteredBy"], keys[0]["userId"], "{body}");
    assert_eq!(books(&node).await, json!([["Dinner"], "21.00"]));
    let retried = send_as(&node, key(0), EDIT, change).await;
    let retried = &retried["data"]["editTransaction"];
    assert_eq!(retried["alreadyExisted"], true, "{retried}");
    assert_eq!(retried["txid"], edited["txid"]);

    let stale = json!({ "txid": old, "input": entry("Supper", "9.00", &[]) });
    let body = send(&node, EDIT, stale.clone()).await;
    let extensions = &body["errors"][0]["extensions"];
    assert_eq!(extensions["code"], "NOT_CURRENT", "{body}");
    assert_eq!(extensions["currentTxid"], edited["txid"], "{body}");

    let items = json!({ "items": [{ "txid": edited["txid"] }] });
    let refused = send_as(&node, key(1), DELETE, items.clone()).await;
    assert!(refused["data"].is_null(), "a read key: {refused}");
    let body = send_as(&node, key(0), DELETE, items).await;
    let deletion = &body["data"]["deleteTransactions"][0];
    assert_eq!(deletion["ok"], true, "{body}");
    assert_eq!(books(&node).await[0], json!([]));
    let body = send(&node, EDIT, stale).await;
    let extensions = body["errors"][0]["extensions"].as_object();
    let current = extensions.and_then(|extensions| extensions.get("currentTxid"));
    assert_eq!(current, Some(&Value::Null), "{body}");
    let again = json!({ "input": entry("Lunch", "12.50", &[]) });
    let body = send(&node, APPEND, again).await;
    let code = &body["errors"][0]["extensions"]["code"];
    assert_eq!(code, "ENTRY_DELETED", "{body}");
    assert_eq!(books(&node).await[0], json!([]));
}

/// Each entry of a `deleteTransactions` is deleted or refused on its own:
/// one changed since, one that isn't there, a reversal, one from the bank
/// feed (until unit 4), one named twice. More than 100 are refused whole.
///
/// Bug-catch: CO-R52 (a reversal taken), CO-R53 (a bank entry taken), CO-R54
/// (no limit).
#[tokio::test]
async fn each_entry_is_deleted_or_refused_on_its_own() {
    let node = with_accounts().await;
    let gone = appended(&node, entry("Gone", "1.00", &[])).await;
    let kept = appended(&node, entry("Kept", "2.00", &[])).await;
    let bank = appended(&node, entry("Bank", "4.00", &["plaid-t1"])).await;
    let change = json!({ "txid": kept, "input": entry("Edited", "8.00", &[]) });
    let body = send(&node, EDIT, change).await;
    let edited = body["data"]["editTransaction"]["txid"].clone();
    let reversal = {
        let ledger = node.ledger.read().await;
        let reversals = ledger
            .dag()
            .transactions()
            .into_iter()
            .filter(|transaction| {
                transaction
                    .metadata
                    .contains_key(ledger::corrections::REVERSES)
            })
            .map(|reversal| ledger::model::Directive::Transaction(reversal.clone()))
            .collect::<Vec<_>>();
        ledger::hash::compute_content_identifier(&reversals[0])
    };
    let absent = "0".repeat(64);
    let items: Vec<Value> = [&gone, &kept, &absent, &reversal, &bank, &gone]
        .iter()
        .map(|identifier| json!({ "txid": identifier }))
        .collect();
    let body = send(&node, DELETE, json!({ "items": items })).await;
    let outcomes: Vec<Value> = body["data"]["deleteTransactions"]
        .as_array()
        .unwrap_or_else(|| panic!("{body}"))
        .iter()
        .map(|deletion| json!([deletion["ok"], deletion["code"], deletion["currentTxid"]]))
        .collect();
    assert_eq!(
        outcomes,
        [
            json!([true, null, null]),
            json!([false, "NOT_CURRENT", edited]),
            json!([false, "NO_SUCH_TRANSACTION", null]),
            json!([false, "NOT_EDITABLE", null]),
            json!([false, "NOT_EDITABLE", null]),
            json!([false, "NOT_CURRENT", null]),
        ]
    );
    let books = books(&node).await;
    assert_eq!(books[1], "12.00", "{books}");

    let items = vec![json!({ "txid": edited }); 101];
    let body = send(&node, DELETE, json!({ "items": items })).await;
    let code = &body["errors"][0]["extensions"]["code"];
    assert_eq!(code, "INVALID_INPUT", "{body}");
}

fn schema(
    ledger: &SharedLedger,
    gossip: Option<super::GossipSender>,
) -> (super::ApplicationSchema, TransactionBroadcast) {
    let broadcast = TransactionBroadcast::new();
    let schema = build_schema_with_service(
        Arc::clone(ledger),
        broadcast.clone(),
        p2p::node::PeerRegistry::new(),
        Arc::new(security::signing::DisabledSignatureProvider),
        true,
        gossip,
    );
    (schema, broadcast)
}

async fn run(schema: &super::ApplicationSchema, query: &str, variables: Value) -> Value {
    let request = async_graphql::Request::new(query)
        .variables(async_graphql::Variables::from_json(variables));
    let response = schema.execute_as_operator(request).await;
    serde_json::to_value(response).expect("JSON")
}

/// An edit's two records go to peers and to subscribers, the corrected entry
/// first; a retry sends nothing.
///
/// Bug-catch: CO-R55 (a change not sent on).
#[tokio::test]
async fn an_edit_sends_both_records_in_order() {
    let node = with_accounts().await;
    let old = appended(&node, entry("Lunch", "12.50", &[])).await;
    let (sender, mut gossiped) = tokio::sync::mpsc::channel(8);
    let (schema, broadcast) = schema(&node.ledger, Some(sender));
    let mut shown = broadcast.subscribe();
    let change = json!({ "txid": old, "input": entry("Dinner", "21.00", &[]) });
    for _ in 0..2 {
        let body = run(&schema, EDIT, change.clone()).await;
        assert!(
            body["data"]["editTransaction"]["txid"].is_string(),
            "{body}"
        );
    }
    for expected in ["Dinner", "Reversal"] {
        let sent = gossiped.try_recv().expect("sent to peers");
        let ledger::model::Directive::Transaction(sent) = sent else {
            panic!("{sent:?}");
        };
        assert_eq!(sent.narration.as_deref(), Some(expected));
        let shown = shown.try_recv().expect("sent to subscribers");
        assert_eq!(shown.narration.as_deref(), Some(expected));
    }
    assert!(gossiped.try_recv().is_err() && shown.try_recv().is_err());
}

/// Near the ledger's size cap a change that may not fit is refused with
/// nothing of it staged, and one call's deletes are counted together.
///
/// Bug-catch: CO-R56 (the room not looked at), CO-R57 (each delete counted
/// alone).
#[tokio::test]
async fn a_change_that_does_not_fit_stages_nothing() {
    let directory = tempfile::tempdir().expect("a directory");
    let path = directory.path().join("cap.bean");
    let ledger = crate::ledger_commit::near_cap::near_cap_ledger(&path, 8 * 1024);
    let (schema, _) = schema(&ledger, None);
    for account in ["Assets:Bank", "Expenses:Food"] {
        let body = run(&schema, OPEN, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let mut entries = Vec::new();
    for narration in ["One", "Two"] {
        let input = json!({ "input": entry(narration, "1.00", &[]) });
        let body = run(&schema, APPEND, input).await;
        entries.push(body["data"]["appendTransaction"]["txid"].clone());
    }
    // Leave room for one record and not for two.
    let room = ledger.read().await.write_headroom() as usize;
    let filler = json!({ "input": entry(&"x".repeat(room - 2_600), "1.00", &[]) });
    let body = run(&schema, APPEND, filler).await;
    assert!(body["errors"].is_null(), "{body}");
    let before = ledger.read().await.directive_count();
    let change = json!({ "txid": entries[0], "input": entry("Three", "3.00", &[]) });
    let body = run(&schema, EDIT, change).await;
    let code = &body["errors"][0]["extensions"]["code"];
    assert_eq!(code, "RESOURCE_LIMIT_EXCEEDED", "{body}");
    assert_eq!(ledger.read().await.directive_count(), before);

    let items = json!({ "items": [{ "txid": entries[0] }, { "txid": entries[1] }] });
    let body = run(&schema, DELETE, items).await;
    let deletions = &body["data"]["deleteTransactions"];
    assert_eq!(deletions[0]["ok"], true, "{body}");
    assert_eq!(deletions[1]["code"], "RESOURCE_LIMIT_EXCEEDED", "{body}");
    assert_eq!(ledger.read().await.directive_count(), before + 1);
}

/// While the `.bean` can't be read nothing is written, and a retry says so
/// too: the edit waits in memory, not on disk. Once the file is repaired the
/// retry writes it.
///
/// Bug-catch: CO-R66 (a retry that writes nothing answered without a commit).
#[tokio::test]
async fn a_retry_of_an_edit_that_was_not_written_writes_it() {
    let node = with_accounts().await;
    let old = appended(&node, entry("Lunch", "12.50", &[])).await;
    let path = node.directory.path().join("access.bean");
    let good = std::fs::read_to_string(&path).expect("the file");
    std::fs::write(&path, format!("{good}\n2026-02-30 * \"not a day\n")).expect("written");
    let change = json!({ "txid": old, "input": entry("Dinner", "21.00", &[]) });
    for attempt in ["first", "retry"] {
        let body = send(&node, EDIT, change.clone()).await;
        let code = &body["errors"][0]["extensions"]["code"];
        assert_eq!(code, "PARSE_ERROR", "{attempt}: {body}");
    }
    std::fs::write(&path, good).expect("repaired");
    let body = send(&node, EDIT, change).await;
    assert_eq!(
        body["data"]["editTransaction"]["alreadyExisted"], true,
        "{body}"
    );
    let written = std::fs::read_to_string(&path).expect("the file");
    assert!(
        written.contains("Dinner") && written.contains("reverses-txid"),
        "{written}"
    );
}
