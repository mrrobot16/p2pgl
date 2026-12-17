//! Several changes as one batch, as a UI calls them
//! (`docs/build-log/016-void-restore-batches`, unit 3).

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

const OPEN: &str = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
const APPEND: &str = "mutation($input: TransactionInput!) { appendTransaction(input: $input) \
    { txid } }";
const CHANGE: &str = "mutation($changes: [TransactionChange!]!) { \
    changeTransactions(changes: $changes) { alreadyExisted passedOver \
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

const UNDO: &str = "mutation($batch: String!) { undoBatch(batchId: $batch) { alreadyExisted \
    batch { id undoes changeCount changes { entryId kind } } \
    refused { place txid code currentTxid } } }";
const BATCH: &str = "query($batch: String!) { transactionBatch(id: $batch) \
    { undoable undoes undoneBy changes { entryId canUndo } } }";

async fn undoable(node: &TestNode, batch: &str) -> Value {
    let body = send(node, BATCH, json!({ "batch": batch })).await;
    let batch = &body["data"]["transactionBatch"];
    assert!(batch.is_object(), "{body}");
    let changes = batch["changes"].as_array().expect("its changes");
    let can: Vec<&Value> = changes.iter().map(|change| &change["canUndo"]).collect();
    json!([batch["undoable"], batch["undoes"], batch["undoneBy"], can])
}

/// 016 unit 4: a bookkeeper undoes a batch. Each entry still as the batch
/// left it goes back, in one batch that says which it undoes; one edited
/// since is left and named with its version now. The batch then says it is
/// undone, with nothing left to undo, and the entries' histories name the
/// undo. Asked again, the same undo is answered and nothing is written.
/// Undone in its turn, the first batch's changes are made again. A batch
/// with nothing left and never undone answers no batch; an unknown one is
/// refused; and a read key may not.
///
/// Bug-catch: VR-R82 (an undo asked again not answered with the first),
/// VR-R83 (what the undo put back said to have changed since), VR-R84 (an
/// entry changed since not named), VR-R85 (a batch's count of what can be
/// undone), VR-R86 (a change not said to be undoable), VR-R87 (a batch not
/// said to be undone), VR-R88 (a history's change without the batch it
/// undoes), VR-R92 (a batch whose undo was undone said to be undone still).
#[tokio::test]
async fn a_bookkeeper_undoes_a_batch() {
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
    let changes = json!({ "changes": [
        { "edit": { "txid": lunch, "input": food("Lunch", "13.00") } },
        { "void": dinner },
        { "delete": { "txid": gone } },
        { "restore": back },
    ] });
    let body = send_as(&node, key(0), CHANGE, changes).await;
    let made = &body["data"]["changeTransactions"]["batch"];
    let first = made["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{body}"))
        .to_owned();
    let edited = made["changes"].as_array().expect("its changes").iter();
    let edited = edited
        .clone()
        .find(|change| change["entryId"] == lunch.as_str());
    let edited = edited.expect("the edit")["to"]
        .as_str()
        .expect("a version")
        .to_owned();
    assert_eq!(food_balance(&node).await, "20.00");
    let every = json!([true, true, true, true]);
    assert_eq!(undoable(&node, &first).await, json!([4, null, null, every]));

    // Someone edits one of them since.
    let edit = "mutation($txid: TxId!, $input: TransactionInput!) \
        { editTransaction(txid: $txid, input: $input) { txid } }";
    let later = json!({ "txid": edited, "input": food("Lunch", "14.00") });
    let body = send(&node, edit, later).await;
    let later = body["data"]["editTransaction"]["txid"].clone();
    assert!(later.is_string(), "{body}");
    let rest = json!([false, true, true, true]);
    assert_eq!(undoable(&node, &first).await, json!([3, null, null, rest]));

    let refused = send_as(&node, key(1), UNDO, json!({ "batch": first })).await;
    assert!(refused["data"].is_null(), "a read key: {refused}");
    let body = send_as(&node, key(0), UNDO, json!({ "batch": first })).await;
    let outcome = &body["data"]["undoBatch"];
    assert_eq!(outcome["alreadyExisted"], false, "{body}");
    let undo = outcome["batch"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{body}"));
    let undo = undo.to_owned();
    assert_eq!(outcome["batch"]["undoes"], first.as_str());
    let undone = json!([
        { "entryId": dinner, "kind": "RESTORED" },
        { "entryId": gone, "kind": "RESTORED" },
        { "entryId": back, "kind": "DELETED" },
    ]);
    assert_eq!(outcome["batch"]["changes"], undone, "{body}");
    let left = json!([{ "place": null, "txid": lunch, "code": "NOT_CURRENT",
        "currentTxid": later }]);
    assert_eq!(outcome["refused"], left, "{body}");
    assert_eq!(food_balance(&node).await, "39.00");
    let none = json!([false, false, false, false]);
    assert_eq!(undoable(&node, &first).await, json!([0, null, undo, none]));
    let all = json!([true, true, true]);
    assert_eq!(undoable(&node, &undo).await, json!([3, first, null, all]));
    let history = "query($txid: TxId!) { entryHistory(txid: $txid) \
        { changes { kind batchId undoesBatch } } }";
    let body = send(&node, history, json!({ "txid": dinner })).await;
    let changes = json!([
        { "kind": "VOIDED", "batchId": first, "undoesBatch": null },
        { "kind": "RESTORED", "batchId": undo, "undoesBatch": first },
    ]);
    assert_eq!(body["data"]["entryHistory"]["changes"], changes, "{body}");

    // Asked again: that undo, nothing written, and the one left still named.
    let body = send_as(&node, key(0), UNDO, json!({ "batch": first })).await;
    let again = &body["data"]["undoBatch"];
    assert_eq!(again["alreadyExisted"], true, "{body}");
    assert_eq!(again["batch"]["id"], undo.as_str());
    assert_eq!(again["refused"], left, "{body}");
    assert_eq!(food_balance(&node).await, "39.00");

    // The undo undone: the batch's changes again, but for the one left.
    let body = send_as(&node, key(0), UNDO, json!({ "batch": undo })).await;
    let redone = &body["data"]["undoBatch"];
    assert_eq!(redone["batch"]["undoes"], undo.as_str(), "{body}");
    assert_eq!(redone["refused"], json!([]), "{body}");
    assert_eq!(food_balance(&node).await, "21.00");
    let redo = redone["batch"]["id"].as_str().expect("an id").to_owned();
    // The first batch's changes are in force again: it is not undone, and
    // asking to undo it answers no batch. The redo is the one to undo.
    assert_eq!(undoable(&node, &first).await, json!([0, null, null, none]));
    assert_eq!(
        undoable(&node, &undo).await,
        json!([0, first, redo, json!([false, false, false])])
    );
    let body = send_as(&node, key(0), UNDO, json!({ "batch": first })).await;
    let again = &body["data"]["undoBatch"];
    assert_eq!(
        json!([again["batch"], again["alreadyExisted"]]),
        json!([null, false]),
        "{body}"
    );
    assert_eq!(again["refused"].as_array().map(Vec::len), Some(4), "{body}");
    assert_eq!(food_balance(&node).await, "21.00");

    // Nothing left of a batch that was never undone: no batch is answered.
    let extra = appended(&node, food("Extra", "1.00")).await;
    let changes = json!({ "changes": [{ "void": extra }] });
    let body = send_as(&node, key(0), CHANGE, changes).await;
    let made = &body["data"]["changeTransactions"]["batch"];
    let second = made["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{body}"))
        .to_owned();
    let zero = made["changes"][0]["to"].clone();
    let body = send(&node, delete, json!({ "items": [{ "txid": zero }] })).await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    let body = send_as(&node, key(0), UNDO, json!({ "batch": second })).await;
    let nothing = &body["data"]["undoBatch"];
    assert_eq!(
        json!([nothing["batch"], nothing["alreadyExisted"]]),
        json!([null, false]),
        "{body}"
    );
    let named = json!([{ "place": null, "txid": extra, "code": "NOT_CURRENT",
        "currentTxid": null }]);
    assert_eq!(nothing["refused"], named, "{body}");

    let unknown = json!({ "batch": "00000000000000000000000000000000" });
    let body = send_as(&node, key(0), UNDO, unknown).await;
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "NO_SUCH_BATCH",
        "{body}"
    );
    for (index, allowed) in [(0, true), (1, false)] {
        let body = send_as(&node, key(index), "{ me { allowedFields } }", json!({})).await;
        let fields = body["data"]["me"]["allowedFields"].as_array();
        let fields = fields.unwrap_or_else(|| panic!("{body}"));
        assert_eq!(fields.contains(&json!("undoBatch")), allowed, "{body}");
    }
}

/// 017 unit 1: a batch enters new entries. Each is in the books entered by
/// who sent the batch, and the batch lists it as added; one the books
/// already have is passed over. An entry not well formed, or on an account
/// that isn't open, refuses the batch in its place, with no txid to name.
/// The batch's undo deletes the entries it entered.
///
/// Bug-catch: VR-R98 (an entered entry listed as an edit), VR-R106 (the
/// places passed over as handed on, not as sent).
#[tokio::test]
async fn a_batch_enters_new_entries() {
    let node = node(true, None);
    for account in ["Assets:Bank", "Expenses:Food"] {
        let body = send(&node, OPEN, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let grant = "mutation { grantAccess(name: \"Ana\", role: WRITE) { userId key } }";
    let ana = send(&node, grant, json!({})).await["data"]["grantAccess"].clone();
    let key = ana["key"].as_str().expect("a key");
    appended(&node, food("Held", "5.00")).await;

    let mut flagged = food("Flagged", "1.00");
    flagged["flag"] = json!("?");
    let wrong = json!({ "changes": [
        { "add": food("Lunch", "12.50") },
        { "add": flagged },
        { "add": entry("Nowhere", "Expenses:Nowhere", "2.00") },
    ] });
    let body = send_as(&node, key, CHANGE, wrong).await;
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
            json!([1, null, "INVALID_FLAG"]),
            json!([2, null, "ACCOUNT_NOT_OPEN"]),
        ],
        "{body}"
    );
    let unopened = json!([{ "account": "Expenses:Nowhere", "openedOn": null }]);
    assert_eq!(outcome["refused"][1]["notOpen"], unopened, "{body}");
    assert_eq!(food_balance(&node).await, "5.00");

    let changes = json!({ "changes": [
        { "add": food("Lunch", "12.50") },
        { "add": food("Held", "5.00") },
        { "add": food("Dinner", "20.00") },
    ] });
    let body = send_as(&node, key, CHANGE, changes).await;
    let outcome = &body["data"]["changeTransactions"];
    assert_eq!(outcome["refused"], json!([]), "{body}");
    assert_eq!(outcome["passedOver"], json!([1]), "{body}");
    let batch = &outcome["batch"];
    assert_eq!(batch["changeCount"], 2, "{body}");
    let made = batch["changes"].as_array().expect("its changes");
    for change in made {
        assert_eq!(change["kind"], "ADDED", "{body}");
        assert_eq!(change["from"], change["to"], "{body}");
        assert_eq!(change["from"], change["entryId"], "{body}");
    }
    assert_eq!(food_balance(&node).await, "37.50");
    let read = "query($txids: [TxId!]!) { transactions(txids: $txids) \
        { narration enteredBy enteredAt current } }";
    let entered: Vec<&Value> = made.iter().map(|change| &change["to"]).collect();
    let body = send(&node, read, json!({ "txids": entered })).await;
    for entry in body["data"]["transactions"]
        .as_array()
        .expect("two entries")
    {
        assert_eq!(entry["enteredBy"], ana["userId"], "{body}");
        assert!(
            entry["enteredAt"].is_string() && entry["current"] == true,
            "{body}"
        );
    }

    let undone = batch["id"].as_str().expect("an id");
    let body = send_as(&node, key, UNDO, json!({ "batch": undone })).await;
    let undo = &body["data"]["undoBatch"];
    assert_eq!(undo["refused"], json!([]), "{body}");
    let kinds: Vec<&Value> = undo["batch"]["changes"]
        .as_array()
        .expect("its changes")
        .iter()
        .map(|change| &change["kind"])
        .collect();
    assert_eq!(kinds, ["DELETED", "DELETED"], "{body}");
    assert_eq!(food_balance(&node).await, "5.00");
}
