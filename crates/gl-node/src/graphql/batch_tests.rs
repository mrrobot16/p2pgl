//! Several changes as one batch, as a UI calls them
//! (`docs/build-log/016-void-restore-batches`, unit 3).

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

const OPEN: &str = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
const APPEND: &str = "mutation($input: TransactionInput!) { appendTransaction(input: $input) \
    { txid } }";
const CHANGE: &str = "mutation($changes: [TransactionChange!]!) { \
    changeTransactions(changes: $changes) { alreadyExisted \
    batch { id by byName at changeCount changes { entryId kind from to applied } } \
    refused { place txid code currentTxid assertionAccount notOpen { account openedOn } } } }";

async fn send_as(node: &TestNode, key: &str, query: &str, variables: Value) -> Value {
    node.post(key, json!({ "query": query, "variables": variables }))
        .await
        .1
}

async fn send(node: &TestNode, query: &str, variables: Value) -> Value {
    send_as(node, OPERATOR, query, variables).await
}

/// `amount` from `Assets:Bank` to `account`.
fn entry(narration: &str, account: &str, amount: &str) -> Value {
    json!({
        "date": "2026-02-01",
        "narration": narration,
        "postings": [
            { "account": account, "amount": { "number": amount, "currency": "USD" } },
            { "account": "Assets:Bank" },
        ],
    })
}

fn food(narration: &str, amount: &str) -> Value {
    entry(narration, "Expenses:Food", amount)
}

async fn appended(node: &TestNode, input: Value) -> String {
    let body = send(node, APPEND, json!({ "input": input })).await;
    let identifier = body["data"]["appendTransaction"]["txid"].as_str();
    identifier.unwrap_or_else(|| panic!("{body}")).to_owned()
}

async fn food_balance(node: &TestNode) -> Value {
    let query = "{ account(name: \"Expenses:Food\") { balances { number } } verify { ok } }";
    let body = send(node, query, json!({})).await;
    assert_eq!(body["data"]["verify"]["ok"], true, "{body}");
    body["data"]["account"]["balances"][0]["number"].clone()
}

/// A bookkeeper edits, voids, deletes and restores four entries as one batch:
/// the books have all four changes, the batch is listed with who made it and
/// what it changed, each entry's history names it, and the same request sent
/// again answers that batch and writes nothing. A batch with any change
/// refused changes nothing and says every refusal with its place, an
/// account not open yet and an entry not well formed among them. A change
/// that changes nothing is passed over. Several entries are read in one
/// call. A read key may not change any.
///
/// Bug-catch: VR-R58 (no limit on a batch), VR-R59 (a refusal without its
/// place as sent), VR-R60 (an account not open not named), VR-R61 (a retry
/// not answered with its batch), VR-R62 (a history's change without its
/// batch), VR-R63 (a malformed entry fails the whole request), VR-R64 (no
/// limit on the entries read at once), VR-R73 (a change not said to have
/// counted), VR-R54 (the rest of a batch made
/// beside a change refused before the books were asked).
#[tokio::test]
async fn a_bookkeeper_changes_several_entries_as_one_batch() {
    let node = node(true, None);
    for account in ["Assets:Bank", "Expenses:Food"] {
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
    let lunch = appended(&node, food("Lunch", "12.50")).await;
    let dinner = appended(&node, food("Dinner", "20.00")).await;
    let gone = appended(&node, food("Gone", "5.00")).await;
    let back = appended(&node, food("Back", "7.00")).await;
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) { ok } }";
    let body = send(&node, delete, json!({ "items": [{ "txid": back }] })).await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    assert_eq!(food_balance(&node).await, "37.50");

    let changes = json!({ "changes": [
        { "edit": { "txid": lunch, "input": food("Lunch", "13.00") } },
        { "void": dinner },
        { "delete": { "txid": gone } },
        { "restore": back },
    ] });
    let refused = send_as(&node, key(1), CHANGE, changes.clone()).await;
    assert!(refused["data"].is_null(), "a read key: {refused}");
    let body = send_as(&node, key(0), CHANGE, changes.clone()).await;
    let outcome = &body["data"]["changeTransactions"];
    assert_eq!(outcome["refused"], json!([]), "{body}");
    assert_eq!(outcome["alreadyExisted"], false);
    let batch = &outcome["batch"];
    let identifier = batch["id"].as_str().expect("an id").to_owned();
    assert_eq!(identifier.len(), 32, "{body}");
    assert_eq!(batch["by"], keys[0]["userId"]);
    assert_eq!(batch["byName"], "Ana");
    assert_eq!(batch["changeCount"], 4);
    let made = batch["changes"].as_array().expect("its changes");
    let kind_of = |entry: &str| {
        let change = made.iter().find(|change| change["entryId"] == entry);
        change.map(|change| change["kind"].clone())
    };
    let kinds = [&lunch, &dinner, &gone, &back].map(|entry| kind_of(entry));
    let all = ["EDITED", "VOIDED", "DELETED", "RESTORED"].map(|kind| Some(json!(kind)));
    assert_eq!(kinds, all, "{body}");
    assert!(
        made.iter().all(|change| change["applied"] == true),
        "{body}"
    );
    assert_eq!(food_balance(&node).await, "20.00");
    let edited = made
        .iter()
        .find(|change| change["entryId"] == lunch.as_str());
    let edited = edited.expect("the edit")["to"].as_str().expect("a version");

    let listed = "query($id: String!, $txid: TxId!, $txids: [TxId!]!) { \
        transactionBatches { total batches { id changeCount byName } } \
        transactionBatch(id: $id) { id at changes { kind } } \
        missing: transactionBatch(id: \"00000000000000000000000000000000\") { id } \
        entryHistory(txid: $txid) { changes { kind batchId } } \
        transactions(txids: $txids) { txid narration postings { account } } }";
    let absent = "0".repeat(64);
    let variables = json!({ "id": identifier, "txid": lunch, "txids": [lunch, absent, edited] });
    let body = send_as(&node, key(1), listed, variables).await;
    let data = &body["data"];
    let page = json!({ "total": 1, "batches": [
        { "id": identifier, "changeCount": 4, "byName": "Ana" }] });
    assert_eq!(data["transactionBatches"], page, "{body}");
    assert_eq!(data["transactionBatch"]["id"], identifier.as_str());
    assert_eq!(data["transactionBatch"]["at"], batch["at"]);
    assert_eq!(data["missing"], Value::Null);
    let change = json!([{ "kind": "EDITED", "batchId": identifier }]);
    assert_eq!(data["entryHistory"]["changes"], change, "{body}");
    let read = data["transactions"].as_array().expect("three answers");
    assert_eq!(read[0]["txid"], lunch.as_str(), "{body}");
    assert_eq!(read[0]["postings"].as_array().map(Vec::len), Some(2));
    assert_eq!(read[1], Value::Null);
    assert_eq!(read[2]["txid"], edited);
    let many = json!({ "id": identifier, "txid": lunch, "txids": vec![lunch.clone(); 101] });
    let body = send(&node, listed, many).await;
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "INVALID_INPUT",
        "{body}"
    );

    // The same request again: that batch, and nothing written.
    let body = send_as(&node, key(0), CHANGE, changes).await;
    let retried = &body["data"]["changeTransactions"];
    assert_eq!(retried["alreadyExisted"], true, "{body}");
    assert_eq!(retried["batch"]["id"], identifier.as_str());
    assert_eq!(retried["refused"], json!([]));
    // The entry as it is: passed over.
    let same = json!({ "changes": [
        { "edit": { "txid": edited, "input": food("Lunch", "13.00") } }] });
    let body = send_as(&node, key(0), CHANGE, same).await;
    let passed = &body["data"]["changeTransactions"];
    assert_eq!(
        json!([passed["batch"], passed["refused"], passed["alreadyExisted"]]),
        json!([null, [], false]),
        "{body}"
    );

    // Refused: an edit from an old version, an account not open, an entry
    // not well formed. The one good change isn't made.
    let mut flagged = food("Flagged", "1.00");
    flagged["flag"] = json!("?");
    let extra = appended(&node, food("Extra", "1.00")).await;
    let changes = json!({ "changes": [
        { "void": extra },
        { "edit": { "txid": lunch, "input": food("Lunch", "15.00") } },
        { "restore": back },
        { "edit": { "txid": gone, "input": flagged.clone() } },
        { "edit": { "txid": dinner, "input": entry("Dinner", "Expenses:Nowhere", "20.00") } },
    ] });
    let body = send_as(&node, key(0), CHANGE, changes).await;
    let outcome = &body["data"]["changeTransactions"];
    assert_eq!(outcome["batch"], Value::Null, "{body}");
    let refused: Vec<Value> = outcome["refused"]
        .as_array()
        .unwrap_or_else(|| panic!("{body}"))
        .iter()
        .map(|refusal| json!([refusal["place"], refusal["txid"], refusal["code"]]))
        .collect();
    assert_eq!(
        refused,
        [
            json!([1, lunch, "NOT_CURRENT"]),
            json!([3, gone, "INVALID_FLAG"]),
            json!([4, dinner, "NOT_CURRENT"]),
        ],
        "{body}"
    );
    assert_eq!(outcome["refused"][0]["currentTxid"], edited, "{body}");
    assert_eq!(food_balance(&node).await, "21.00");
    let body = send(&node, "{ transactionBatches { total } }", json!({})).await;
    assert_eq!(body["data"]["transactionBatches"]["total"], 1, "{body}");

    // Only an entry not well formed is refused: the good change isn't made.
    let changes = json!({ "changes": [
        { "void": extra },
        { "edit": { "txid": gone, "input": flagged } },
    ] });
    let body = send_as(&node, key(0), CHANGE, changes).await;
    let outcome = &body["data"]["changeTransactions"];
    assert_eq!(outcome["batch"], Value::Null, "{body}");
    assert_eq!(outcome["refused"][0]["place"], 1, "{body}");
    assert_eq!(food_balance(&node).await, "21.00");

    // An account that isn't open is named with the refusal.
    let nowhere = entry("Lunch", "Expenses:Nowhere", "13.00");
    let changes = json!({ "changes": [{ "edit": { "txid": edited, "input": nowhere } }] });
    let body = send_as(&node, key(0), CHANGE, changes).await;
    let refusal = &body["data"]["changeTransactions"]["refused"][0];
    assert_eq!(refusal["code"], "ACCOUNT_NOT_OPEN", "{body}");
    let unopened = json!([{ "account": "Expenses:Nowhere", "openedOn": null }]);
    assert_eq!(refusal["notOpen"], unopened, "{body}");

    let changes = json!({ "changes": vec![json!({ "void": lunch }); 101] });
    let body = send(&node, CHANGE, changes).await;
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "INVALID_INPUT",
        "{body}"
    );
    for (index, allowed) in [(0, true), (1, false)] {
        let body = send_as(&node, key(index), "{ me { allowedFields } }", json!({})).await;
        let fields = body["data"]["me"]["allowedFields"].as_array();
        let fields = fields.unwrap_or_else(|| panic!("{body}"));
        let listed = fields.contains(&json!("changeTransactions"));
        assert_eq!(listed, allowed, "{body}");
    }
}
