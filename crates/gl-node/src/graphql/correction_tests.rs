//! Editing and deleting entries, and their history, as a UI calls them
//! (`docs/build-log/014-corrections`, units 2 and 3).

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
    { txid ok code message currentTxid bankOutcome } }";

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

/// 011 unit 26: an entry says when it was entered, and a retry answers with
/// the first time. On an edited entry it is the edit's, beside who made it,
/// and the first version keeps its own in the history; on a reversal, the
/// change's. A client can't send it.
///
/// Bug-catch: WU-R304 (no time written), WU-R305 (a reversal without one).
#[tokio::test]
async fn an_entry_says_when_it_was_entered() {
    const ENTER: &str = "mutation($input: TransactionInput!) { appendTransaction(input: $input) \
        { txid alreadyExisted enteredAt } }";
    const HISTORY: &str = "query($txid: TxId!) { entryHistory(txid: $txid) \
        { versions { enteredAt } changes { at } } \
        journal(includeCorrected: true) { narration enteredAt } }";
    let node = with_accounts().await;
    let now = || chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let time = |value: &Value| value.as_str().expect("a time").to_owned();
    let lunch = json!({ "input": entry("Lunch", "12.50", &[]) });

    let before = now();
    let body = send(&node, ENTER, lunch.clone()).await;
    let first = body["data"]["appendTransaction"].clone();
    let entered = time(&first["enteredAt"]);
    assert!(before <= entered && entered <= now(), "{body}");
    // Past the second, or a new time would be the same one.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let body = send(&node, ENTER, lunch).await;
    let retry = &body["data"]["appendTransaction"];
    assert_eq!(retry["alreadyExisted"], true, "{body}");
    assert_eq!(retry["txid"], first["txid"]);
    assert_eq!(retry["enteredAt"], first["enteredAt"]);

    let change = json!({ "txid": first["txid"], "input": entry("Dinner", "21.00", &[]) });
    let body = send(&node, EDIT, change).await;
    assert!(body["errors"].is_null(), "{body}");
    let body = send(&node, HISTORY, json!({ "txid": first["txid"] })).await;
    let history = &body["data"]["entryHistory"];
    let edited = &history["changes"][0]["at"];
    assert!(time(edited) > entered, "{body}");
    assert_eq!(
        history["versions"],
        json!([{ "enteredAt": entered }, { "enteredAt": edited }])
    );
    let journal = body["data"]["journal"].as_array().expect("a journal");
    let reversal = journal.iter().find(|row| row["narration"] == "Reversal");
    assert_eq!(reversal.map(|row| &row["enteredAt"]), Some(edited));

    let mut forged = entry("Forged", "1.00", &[]);
    forged["metadata"] = json!([{ "key": "entered-at", "value": "2020-01-01T00:00:00Z" }]);
    let body = send(&node, ENTER, json!({ "input": forged })).await;
    let code = &body["errors"][0]["extensions"]["code"];
    assert_eq!(code, "INVALID_INPUT", "{body}");
}

/// Each entry of a `deleteTransactions` is deleted or refused on its own:
/// one changed since, one that isn't there, a reversal, one named twice. One
/// from the bank feed is deleted, on a server with no bank: the one with the
/// banks puts it back in its inbox (unit 4a). More than 100 are refused whole.
///
/// Bug-catch: CO-R52 (a reversal taken), CO-R53 (a bank entry's outcome not
/// said), CO-R54 (no limit).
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
        .map(|deletion| {
            json!([
                deletion["ok"],
                deletion["code"],
                deletion["currentTxid"],
                deletion["bankOutcome"]
            ])
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            json!([true, null, null, null]),
            json!([false, "NOT_CURRENT", edited, null]),
            json!([false, "NO_SUCH_TRANSACTION", null, null]),
            json!([false, "NOT_EDITABLE", null, null]),
            json!([true, null, null, "WAITING_FOR_BANK_SERVER"]),
            json!([false, "NOT_CURRENT", null, null]),
        ]
    );
    let books = books(&node).await;
    assert_eq!(books[1], "8.00", "{books}");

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

/// The journal shows an edited entry under the same entry id, where it was,
/// and its register row keeps its id; with `includeCorrected` the old version
/// and the reversal too. Any of their txids finds the entry's history, with who
/// changed it, and a deleted entry is in the deleted list, the latest first. A
/// read key reads them all.
///
/// Bug-catch: CO-R77 (a row's id changed by an edit), CO-R78 (an old version
/// called current), CO-R79 (the earliest deleted first), CO-R80
/// (`includeCorrected` not passed on).
#[tokio::test]
async fn an_entrys_history_is_kept() {
    const HISTORY: &str = "query($txid: TxId!) { entryHistory(txid: $txid) { entryId currentTxid \
        versionCount versions { txid entryId current narration postings { account } } \
        changes { kind from to by byName at applied } } }";
    let node = with_accounts().await;
    let mut keys = Vec::new();
    for (name, role) in [("Ana", "WRITE"), ("Rob", "READ")] {
        let grant = "mutation($name: String!, $role: AccessRole!) \
            { grantAccess(name: $name, role: $role) { userId key } }";
        let body = send(&node, grant, json!({ "name": name, "role": role })).await;
        keys.push(body["data"]["grantAccess"].clone());
    }
    let key = |index: usize| keys[index]["key"].as_str().expect("a key");
    let without_identifier = |narration: &str, amount: &str| {
        let mut entry = entry(narration, amount, &[]);
        entry["metadata"] = json!([]);
        entry
    };
    let old = appended(&node, without_identifier("Lunch", "12.50")).await;
    let other = appended(&node, without_identifier("Taxi", "3.00")).await;
    let listed = async |include_corrected: bool| {
        let query = "query($all: Boolean!) { \
            journalPage(includeCorrected: $all) { total entries { txid entryId current } } \
            journal(includeCorrected: $all) { txid } \
            register(account: \"Expenses:Food\", oldestFirst: true) { id } }";
        let body = send_as(&node, key(1), query, json!({ "all": include_corrected })).await;
        let page = &body["data"]["journalPage"];
        let entries = page["entries"].as_array().expect("entries").clone();
        assert_eq!(page["total"], entries.len(), "{body}");
        let journal = body["data"]["journal"].as_array().expect("a journal");
        assert_eq!(journal.len(), entries.len(), "{body}");
        (entries, body["data"]["register"].clone())
    };
    let rows = listed(false).await.1;
    assert_eq!(rows[0]["id"], format!("{old}:0"));

    let change = json!({ "txid": old, "input": without_identifier("Dinner", "21.00") });
    let body = send_as(&node, key(0), EDIT, change).await;
    let edited = body["data"]["editTransaction"]["txid"].clone();
    let shown = |identifier: &Value, entry: &str, current: bool| json!({ "txid": identifier, "entryId": entry, "current": current });
    let (entries, rows_after) = listed(false).await;
    assert_eq!(rows_after, rows);
    let current = [
        shown(&edited, &old, true),
        shown(&json!(other), &other, true),
    ];
    assert_eq!(entries, current);
    let (entries, _) = listed(true).await;
    assert_eq!(entries.len(), 4);
    let reversal = entries[2]["txid"].clone();
    assert_eq!(entries[0], shown(&json!(old), &old, false));
    assert_eq!(entries[1], current[0]);
    assert_eq!(entries[2], shown(&reversal, &old, false));
    assert_eq!(entries[3], current[1]);

    for identifier in [&json!(old), &edited, &reversal] {
        let body = send_as(&node, key(1), HISTORY, json!({ "txid": identifier })).await;
        let history = &body["data"]["entryHistory"];
        assert_eq!(history["entryId"], old, "{body}");
        assert_eq!(history["currentTxid"], edited, "{body}");
        assert_eq!(history["versionCount"], 2, "{body}");
        let versions = history["versions"].as_array().expect("versions");
        let names: Vec<&Value> = versions
            .iter()
            .map(|version| &version["narration"])
            .collect();
        assert_eq!(names, ["Lunch", "Dinner"], "{body}");
        assert_eq!(versions[0]["postings"][1]["account"], "Assets:Bank");
        let mut changes = history["changes"].clone();
        let at = changes[0]["at"].take();
        let at = chrono::DateTime::parse_from_rfc3339(at.as_str().expect("a time"));
        assert!(at.is_ok(), "{body}");
        assert_eq!(
            changes,
            json!([{ "kind": "EDITED", "from": old, "to": edited, "by": keys[0]["userId"],
                "byName": "Ana", "at": null, "applied": true }])
        );
    }
    let body = send(&node, HISTORY, json!({ "txid": "0".repeat(64) })).await;
    assert_eq!(body, json!({ "data": { "entryHistory": null } }));

    // Their times are whole seconds, and the two must differ.
    send_as(
        &node,
        key(0),
        DELETE,
        json!({ "items": [{ "txid": edited }] }),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    send(&node, DELETE, json!({ "items": [{ "txid": other }] })).await;
    let query = "query($limit: Int!, $offset: Int!) \
        { deletedEntries(limit: $limit, offset: $offset) { total entries \
        { transaction { narration entryId current postings { account } } \
        change { kind from to byName applied } } } }";
    let mut deleted = Vec::new();
    for offset in 0..3 {
        let page = json!({ "limit": 1, "offset": offset });
        let body = send_as(&node, key(1), query, page).await;
        let page = &body["data"]["deletedEntries"];
        assert_eq!(page["total"], 2, "{body}");
        deleted.extend(page["entries"].as_array().expect("entries").clone());
    }
    let expected = |narration: &str, entry: &str, from: &Value, by: Value| {
        json!({ "transaction": { "narration": narration, "entryId": entry, "current": false,
            "postings": [{ "account": "Expenses:Food" }, { "account": "Assets:Bank" }] },
            "change": { "kind": "DELETED", "from": from, "to": null, "byName": by,
            "applied": true } })
    };
    assert_eq!(
        deleted,
        [
            expected("Taxi", &other, &json!(other), Value::Null),
            expected("Dinner", &old, &edited, json!("Ana")),
        ]
    );
    let body = send(&node, HISTORY, json!({ "txid": old })).await;
    assert_eq!(body["data"]["entryHistory"]["currentTxid"], Value::Null);
}

/// An entry's history lists its latest 100 versions and changes, and how many
/// versions there are.
///
/// Bug-catch: CO-R81 (every version listed), CO-R82 (every change listed).
#[tokio::test]
async fn a_history_lists_the_latest_hundred() {
    let node = with_accounts().await;
    let mut version = json!(appended(&node, entry("0", "1.00", &[])).await);
    for edit in 1..=101 {
        let input = entry(&edit.to_string(), "1.00", &[]);
        let body = send(&node, EDIT, json!({ "txid": version, "input": input })).await;
        version = body["data"]["editTransaction"]["txid"].clone();
    }
    let query = "query($txid: TxId!) { entryHistory(txid: $txid) { versionCount \
        versions { txid narration } changes { to } } }";
    let body = send(&node, query, json!({ "txid": version })).await;
    let history = &body["data"]["entryHistory"];
    assert_eq!(history["versionCount"], 102, "{body}");
    let listed = |of: &str| history[of].as_array().expect("a list").clone();
    let (versions, changes) = (listed("versions"), listed("changes"));
    assert_eq!((versions.len(), changes.len()), (100, 100));
    assert_eq!(versions[0]["narration"], "2", "{body}");
    assert_eq!(versions[99]["txid"], version, "{body}");
    assert_eq!(changes[99]["to"], version, "{body}");
}

/// What the form needs to say before Save (014 unit 4c, the UI's review): a
/// line's price is marked as a total (`@@`) or not, and a change that would
/// break a `balance` names its account and date as fields, on an edit (in the
/// error's extensions) and on a delete.
///
/// Bug-catch: CO-R150 (a total price shown as a unit price), CO-R151 (the
/// edit's assertion not given), CO-R152 (the delete's), VR-R16 (a restore's),
/// VR-R68 (a batch's).
#[tokio::test]
async fn a_total_price_and_a_broken_assertion_are_said_as_fields() {
    let directory = tempfile::tempdir().expect("a directory");
    let path = directory.path().join("ledger.bean");
    std::fs::write(
        &path,
        "2024-01-01 open Assets:Cash\n2024-01-01 open Assets:Euros\n\
         2024-01-01 open Expenses:Food\n\
         \n2024-03-01 * \"Bought\"\n  Assets:Euros  100 EUR @@ 110 USD\n  Assets:Cash  -110 USD\n\
         \n2024-03-01 * \"Changed\"\n  Assets:Euros  10 EUR @ 1.1 USD\n  Assets:Cash  -11 USD\n\
         \n2024-03-02 * \"Lunch\"\n  Expenses:Food  10 USD\n  Assets:Cash  -10 USD\n\
         \n2024-03-03 balance Assets:Cash  -131 USD\n",
    )
    .expect("written");
    let service =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    let ledger: SharedLedger = Arc::new(tokio::sync::RwLock::new(service));
    let (schema, _) = schema(&ledger, None);
    let body = run(
        &schema,
        "{ journal { txid narration postings { totalPrice } } }",
        json!({}),
    )
    .await;
    let entries = body["data"]["journal"].as_array();
    let entries = entries.unwrap_or_else(|| panic!("{body}"));
    let mut marked: Vec<Value> = entries
        .iter()
        .map(|entry| json!([entry["narration"], entry["postings"]]))
        .collect();
    marked.sort_by_key(ToString::to_string);
    let line = |total: bool| json!({ "totalPrice": total });
    assert_eq!(
        marked,
        [
            json!(["Bought", [line(true), line(false)]]),
            json!(["Changed", [line(false), line(false)]]),
            json!(["Lunch", [line(false), line(false)]]),
        ]
    );
    let lunch = entries.iter().find(|entry| entry["narration"] == "Lunch");
    let lunch = lunch.expect("lunch")["txid"].clone();
    let more = json!({
        "date": "2024-03-02",
        "narration": "Lunch",
        "postings": [
            { "account": "Expenses:Food", "amount": { "number": "20", "currency": "USD" } },
            { "account": "Assets:Cash" },
        ],
    });
    let body = run(&schema, EDIT, json!({ "txid": lunch, "input": more })).await;
    let extensions = &body["errors"][0]["extensions"];
    let said = json!([
        extensions["code"],
        extensions["assertionAccount"],
        extensions["assertionDate"]
    ]);
    let assertion = json!(["BREAKS_BALANCE_ASSERTION", "Assets:Cash", "2024-03-03"]);
    assert_eq!(said, assertion, "{body}");
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) \
        { ok code assertionAccount assertionDate } }";
    let body = run(&schema, delete, json!({ "items": [{ "txid": lunch }] })).await;
    let deletion = &body["data"]["deleteTransactions"][0];
    let said = json!([
        deletion["code"],
        deletion["assertionAccount"],
        deletion["assertionDate"]
    ]);
    assert_eq!(said, assertion, "{body}");
    assert_eq!(deletion["ok"], false);

    // 016 unit 1: and on a restore. An entry that makes the `balance` wrong
    // can be deleted, and then not restored.
    let extra = json!({ "date": "2024-03-02", "narration": "Extra", "postings": [
        { "account": "Expenses:Food", "amount": { "number": "5", "currency": "USD" } },
        { "account": "Assets:Cash" },
    ] });
    let body = run(&schema, APPEND, json!({ "input": extra })).await;
    let extra = body["data"]["appendTransaction"]["txid"].clone();
    assert!(extra.is_string(), "{body}");
    let body = run(&schema, delete, json!({ "items": [{ "txid": extra }] })).await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    let restore = "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) \
        { ok code assertionAccount assertionDate } }";
    let body = run(&schema, restore, json!({ "txids": [extra] })).await;
    let restored = &body["data"]["restoreTransactions"][0];
    let said = json!([
        restored["code"],
        restored["assertionAccount"],
        restored["assertionDate"]
    ]);
    assert_eq!(said, assertion, "{body}");
    assert_eq!(restored["ok"], false);

    // 016 unit 3: and on a batch, with no place: it is what the batch comes
    // to that would break it.
    let change = "mutation($changes: [TransactionChange!]!) { \
        changeTransactions(changes: $changes) { batch { id } \
        refused { place txid code assertionAccount assertionDate } } }";
    let changes = json!({ "changes": [{ "delete": { "txid": lunch } }] });
    let body = run(&schema, change, changes).await;
    let outcome = &body["data"]["changeTransactions"];
    assert_eq!(outcome["batch"], Value::Null, "{body}");
    let refused = json!([{ "place": null, "txid": null, "code": "BREAKS_BALANCE_ASSERTION",
        "assertionAccount": "Assets:Cash", "assertionDate": "2024-03-03" }]);
    assert_eq!(outcome["refused"], refused, "{body}");
}

const RESTORE: &str = "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) \
    { txid ok code currentTxid alreadyExisted } }";

/// 016 unit 1: a bookkeeper restores a deleted entry. It is in the books
/// again as it was, the same entry in a new version entered by them, and its
/// history says who restored it. Each entry is restored or refused on its
/// own: one in the books says as which version. A retry writes nothing, more
/// than 100 are refused whole, and a read key may not.
///
/// Bug-catch: VR-R9 (no limit), VR-R10 (`NOT_RESTORABLE` without the version in
/// the books), VR-R11 (a retry not said to be one).
#[tokio::test]
async fn a_bookkeeper_restores_a_deleted_entry() {
    let node = with_accounts().await;
    let mut keys = Vec::new();
    for role in ["WRITE", "READ"] {
        let grant = "mutation($role: AccessRole!) { grantAccess(name: \"Ana\", role: $role) \
            { userId key } }";
        let body = send(&node, grant, json!({ "role": role })).await;
        keys.push(body["data"]["grantAccess"].clone());
    }
    let key = |index: usize| keys[index]["key"].as_str().expect("a key");
    let gone = appended(&node, entry("Lunch", "12.50", &[])).await;
    let kept = appended(&node, entry("Kept", "2.00", &[])).await;
    let items = json!({ "items": [{ "txid": gone }] });
    let body = send(&node, DELETE, items).await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    assert_eq!(books(&node).await, json!([["Kept"], "2.00"]));

    let absent = "0".repeat(64);
    let sent = json!({ "txids": [gone, kept, absent] });
    let refused = send_as(&node, key(1), RESTORE, sent.clone()).await;
    assert!(refused["data"].is_null(), "a read key: {refused}");
    let body = send_as(&node, key(0), RESTORE, sent).await;
    let results = body["data"]["restoreTransactions"].as_array();
    let results = results.unwrap_or_else(|| panic!("{body}"));
    let back = results[0]["currentTxid"].as_str().expect("a version");
    assert_ne!(back, gone);
    let results: Vec<Value> = results
        .iter()
        .map(|result| {
            json!([
                result["ok"],
                result["code"],
                result["currentTxid"],
                result["alreadyExisted"]
            ])
        })
        .collect();
    assert_eq!(
        results,
        [
            json!([true, null, back, false]),
            json!([false, "NOT_RESTORABLE", kept, false]),
            json!([false, "NO_SUCH_TRANSACTION", null, false]),
        ]
    );
    assert_eq!(books(&node).await[1], "14.50");

    let query = "query($txid: TxId!) { transaction(txid: $txid) { entryId current narration \
        enteredBy metadata { key value } } deletedEntries { total } \
        entryHistory(txid: $txid) { currentTxid changes { kind from to byName applied } } }";
    let body = send(&node, query, json!({ "txid": back })).await;
    let restored = &body["data"]["transaction"];
    assert_eq!(restored["entryId"], gone.as_str(), "{body}");
    assert_eq!(restored["current"], true);
    assert_eq!(restored["narration"], "Lunch");
    assert_eq!(restored["enteredBy"], keys[0]["userId"]);
    let keys = restored["metadata"].as_array().expect("its keys");
    let own = json!({ "key": "ui-id", "value": "e1" });
    assert!(keys.contains(&own), "{body}");
    assert_eq!(body["data"]["deletedEntries"]["total"], 0);
    let history = &body["data"]["entryHistory"];
    assert_eq!(history["currentTxid"], back);
    let restore = json!({ "kind": "RESTORED", "from": gone, "to": back, "byName": "Ana",
        "applied": true });
    assert_eq!(history["changes"][1], restore, "{body}");
    assert_eq!(history["changes"][0]["kind"], "DELETED");
    assert_eq!(history["changes"][0]["applied"], true);

    let body = send_as(&node, key(0), RESTORE, json!({ "txids": [gone] })).await;
    let retried = &body["data"]["restoreTransactions"][0];
    assert_eq!(retried["alreadyExisted"], true, "{body}");
    assert_eq!(retried["currentTxid"], back);
    assert_eq!(books(&node).await[1], "14.50");

    let body = send(&node, RESTORE, json!({ "txids": vec![gone; 101] })).await;
    let code = &body["errors"][0]["extensions"]["code"];
    assert_eq!(code, "INVALID_INPUT", "{body}");

    for (index, allowed) in [(0, true), (1, false)] {
        let body = send_as(&node, key(index), "{ me { allowedFields } }", json!({})).await;
        let fields = body["data"]["me"]["allowedFields"].as_array();
        let fields = fields.unwrap_or_else(|| panic!("{body}"));
        let listed = fields.contains(&json!("restoreTransactions"));
        assert_eq!(listed, allowed, "{body}");
    }
}

const VOID: &str = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) \
    { txid ok code currentTxid alreadyExisted } }";

/// Every report of February 2026, and an account's balance, a query each:
/// together they are too heavy for one.
const REPORTS: [&str; 7] = [
    r#"{ trialBalance(at: "2026-02-28") { rows { account debits { number } credits { number } } } }"#,
    r#"{ balanceSheet(at: "2026-02-28") { assets { account } liabilities { account }
        equity { account } } }"#,
    r#"{ incomeStatement(from: "2026-02-01", to: "2026-02-28") {
        income { account } expenses { account balances { number } } } }"#,
    r#"{ groupedIncomeStatement(from: "2026-02-01", to: "2026-02-28", groupBy: { payee: true }) {
        groups { value expenses { account } } } }"#,
    r#"{ groupedIncomeStatement(from: "2026-02-01", to: "2026-02-28",
        groupBy: { key: "ui-dim-project" }) { groups { value expenses { account } } } }"#,
    r#"{ cashFlowStatements(periods: [{ from: "2026-02-01", to: "2026-02-28" }]) {
        operating { account } investing { account } financing { account } } }"#,
    r#"{ account(name: "Liabilities:Card") { balances { number } } verify { ok } }"#,
];

async fn reports(node: &TestNode) -> Value {
    let mut answers = Vec::new();
    for query in REPORTS {
        let body = send(node, query, json!({})).await;
        assert!(body["errors"].is_null(), "{body}");
        answers.push(body["data"].clone());
    }
    Value::Array(answers)
}

/// 016 unit 2: a bookkeeper voids an entry. It stays in the journal and the
/// registers on its date, with its payee, at zero and marked `voided`; its
/// history says who voided it. No report has a row, a payee or a project for
/// an entry that is only voided. Restored, it is as it was. A voided entry
/// isn't edited or voided again, one from the bank feed isn't voided, a
/// retry writes nothing, more than 100 are refused whole, and a read key may
/// not.
///
/// Bug-catch: VR-R30 (a voided entry's accounts, payee or project in a
/// report), VR-R31 (no limit on voids), VR-R32 (a register row not marked),
/// VR-R42 (`NOT_CURRENT` without the version now), VR-R44 (a voided row in
/// its register's balance).
#[tokio::test]
async fn a_bookkeeper_voids_an_entry() {
    let node = with_accounts().await;
    for account in ["Expenses:Ghost", "Liabilities:Card"] {
        let body = send(&node, OPEN, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let mut keys = Vec::new();
    for role in ["WRITE", "READ"] {
        let grant = "mutation($role: AccessRole!) { grantAccess(name: \"Ana\", role: $role) \
            { userId key } }";
        let body = send(&node, grant, json!({ "role": role })).await;
        keys.push(body["data"]["grantAccess"].clone());
    }
    let key = |index: usize| keys[index]["key"].as_str().expect("a key");
    appended(&node, entry("Lunch", "12.50", &[])).await;
    let ghost = json!({
        "date": "2026-02-03",
        "payee": "Ghost Co",
        "narration": "Cheque 1042",
        "postings": [
            { "account": "Expenses:Ghost", "amount": { "number": "5.00", "currency": "USD" },
              "metadata": [{ "key": "ui-dim-project", "value": "p-ghost" }] },
            { "account": "Liabilities:Card" },
        ],
    });
    let cheque = appended(&node, ghost).await;
    let bank = appended(&node, entry("Bank", "4.00", &["plaid-t1"])).await;
    let before = reports(&node).await;
    assert!(before.to_string().contains("Expenses:Ghost"), "{before}");

    let sent = json!({ "txids": [cheque, bank] });
    let refused = send_as(&node, key(1), VOID, sent.clone()).await;
    assert!(refused["data"].is_null(), "a read key: {refused}");
    let body = send_as(&node, key(0), VOID, sent).await;
    let results = body["data"]["voidTransactions"].as_array();
    let results = results.unwrap_or_else(|| panic!("{body}"));
    let zero = results[0]["currentTxid"].as_str().expect("a version");
    assert_eq!(results[0]["ok"], true, "{body}");
    assert_eq!(results[1]["code"], "NOT_VOIDABLE", "{body}");

    let reports = reports(&node).await;
    assert_eq!(reports[6]["verify"]["ok"], true);
    let text = reports.to_string();
    for gone in ["Expenses:Ghost", "Liabilities:Card", "Ghost Co", "p-ghost"] {
        assert!(!text.contains(gone), "{gone} in {reports}");
    }
    assert!(text.contains("Expenses:Food"), "{reports}");
    // As an account with no line answers.
    assert_eq!(reports[6]["account"], Value::Null, "{reports}");

    let query = "query($txid: TxId!) { transaction(txid: $txid) { entryId current voided date \
        payee narration enteredBy postings { account amount { number currency } } } \
        journal(limit: 10) { narration voided } \
        register(account: \"Expenses:Ghost\") { txid voided amount { number } balance { number } } \
        entryHistory(txid: $txid) { changes { kind from to byName } \
        versions { voided postings { amount { number } } } } }";
    let body = send(&node, query, json!({ "txid": zero })).await;
    let voided = &body["data"]["transaction"];
    assert_eq!(voided["entryId"], cheque.as_str(), "{body}");
    assert_eq!(
        json!([
            voided["current"],
            voided["voided"],
            voided["date"],
            voided["payee"]
        ]),
        json!([true, true, "2026-02-03", "Ghost Co"])
    );
    assert_eq!(voided["enteredBy"], keys[0]["userId"]);
    let zero_line = |account: &str| {
        json!({ "account": account,
        "amount": { "number": "0", "currency": "USD" } })
    };
    let lines = json!([zero_line("Expenses:Ghost"), zero_line("Liabilities:Card")]);
    assert_eq!(voided["postings"], lines, "{body}");
    let listed = json!({ "narration": "Cheque 1042", "voided": true });
    let journal = body["data"]["journal"].as_array().expect("a journal");
    assert!(journal.contains(&listed), "{body}");
    let row = &body["data"]["register"][0];
    assert_eq!(row["txid"], zero, "{body}");
    assert_eq!(row["voided"], true);
    assert_eq!(row["amount"]["number"], "0");
    assert_eq!(row["balance"], json!([]), "{body}");
    let history = &body["data"]["entryHistory"];
    let change = json!({ "kind": "VOIDED", "from": cheque, "to": zero, "byName": "Ana" });
    assert_eq!(history["changes"], json!([change]), "{body}");
    assert_eq!(history["versions"][0]["voided"], false);
    assert_eq!(
        history["versions"][0]["postings"][0]["amount"]["number"],
        "5.00"
    );

    let body = send_as(&node, key(0), VOID, json!({ "txids": [cheque, zero] })).await;
    let again = &body["data"]["voidTransactions"];
    assert_eq!(again[0]["alreadyExisted"], true, "{body}");
    assert_eq!(again[0]["currentTxid"], zero);
    assert_eq!(again[1]["code"], "VOIDED", "{body}");
    let change = json!({ "txid": zero, "input": entry("Dinner", "21.00", &[]) });
    let body = send(&node, EDIT, change).await;
    assert_eq!(body["errors"][0]["extensions"]["code"], "VOIDED", "{body}");

    let body = send_as(&node, key(0), RESTORE, json!({ "txids": [zero] })).await;
    let restored = &body["data"]["restoreTransactions"][0];
    assert_eq!(restored["ok"], true, "{body}");
    let after = self::reports(&node).await;
    assert_eq!(after, before);
    // The version voided is not the entry any more: its version now is said.
    let body = send_as(&node, key(0), VOID, json!({ "txids": [zero] })).await;
    let stale = &body["data"]["voidTransactions"][0];
    assert_eq!(stale["code"], "NOT_CURRENT", "{body}");
    assert_eq!(stale["currentTxid"], restored["currentTxid"], "{body}");
    let history = "query($txid: TxId!) { entryHistory(txid: $txid) \
        { changes { kind restores } } }";
    let body = send(&node, history, json!({ "txid": cheque })).await;
    let changes = json!([
        { "kind": "VOIDED", "restores": null },
        { "kind": "RESTORED", "restores": cheque },
    ]);
    assert_eq!(body["data"]["entryHistory"]["changes"], changes, "{body}");

    let body = send(&node, VOID, json!({ "txids": vec![cheque; 101] })).await;
    let code = &body["errors"][0]["extensions"]["code"];
    assert_eq!(code, "INVALID_INPUT", "{body}");
}

/// 011 unit 29: `journalPage(voided: true)` and `journal` with it give the
/// voided entries only, in the journal's order and with the filter's total,
/// beside the other filters: here, those of one account. A voided entry
/// restored leaves the list. With `includeCorrected` an entry's old voided
/// versions are listed too.
///
/// Bug-catch: WU-R331 (`voided` ignored), WU-R332 (every entry kept by it).
#[tokio::test]
async fn the_voided_list_is_the_entries_voided() {
    let node = with_accounts().await;
    let lunch = appended(&node, entry("Lunch", "12.50", &[])).await;
    let dinner = appended(&node, entry("Dinner", "30.00", &[])).await;
    appended(&node, entry("Coffee", "4.00", &[])).await;
    let body = send(&node, VOID, json!({ "txids": [lunch, dinner] })).await;
    let voided = body["data"]["voidTransactions"].as_array();
    let voided = voided.unwrap_or_else(|| panic!("{body}")).clone();
    assert!(voided.iter().all(|result| result["ok"] == true), "{body}");

    let listed = "query($account: String, $old: Boolean!) { all: journalPage { total } \
        voided: journalPage(voided: true, account: $account, includeCorrected: $old) \
            { total entries { narration voided current } } \
        journal(voided: true) { narration } }";
    let page = async |variables: Value| {
        let body = send(&node, listed, variables).await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"].clone()
    };
    let none = json!({ "account": null, "old": false });
    let data = page(none.clone()).await;
    let at_zero = |narration: &str| {
        json!({ "narration": narration, "voided": true,
        "current": true })
    };
    let both = json!({ "total": 2, "entries": [at_zero("Lunch"), at_zero("Dinner")] });
    assert_eq!(data["all"]["total"], 3, "{data}");
    assert_eq!(data["voided"], both, "{data}");
    let narrations = json!([{ "narration": "Lunch" }, { "narration": "Dinner" }]);
    assert_eq!(data["journal"], narrations, "{data}");
    // Beside an account's filter: every entry here has a line on the bank,
    // and none on an account that has no entry.
    let of_the_bank = page(json!({ "account": "Assets:Bank", "old": false })).await;
    assert_eq!(of_the_bank["voided"], both, "{of_the_bank}");
    let elsewhere = page(json!({ "account": "Income:Sales", "old": false })).await;
    assert_eq!(elsewhere["voided"]["total"], 0, "{elsewhere}");

    // Restored, Lunch leaves the list; its voided version is an old one.
    let restore = "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) { ok } }";
    let sent = json!({ "txids": [voided[0]["currentTxid"]] });
    let body = send(&node, restore, sent).await;
    assert_eq!(body["data"]["restoreTransactions"][0]["ok"], true, "{body}");
    let data = page(none).await;
    let one = json!({ "total": 1, "entries": [at_zero("Dinner")] });
    assert_eq!(data["voided"], one, "{data}");
    let with_old = page(json!({ "account": null, "old": true })).await;
    let old = json!({ "narration": "Lunch", "voided": true, "current": false });
    let and_the_old = json!({ "total": 2, "entries": [old, at_zero("Dinner")] });
    assert_eq!(with_old["voided"], and_the_old, "{with_old}");
}
