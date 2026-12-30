//! An import never writes back what a person deleted, approves again by
//! restoring what an undo took out, and an approval whose note was lost
//! writes nothing twice (`docs/build-log/025-carry-overs-from-0-11`, unit 1).

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

const OPENS: &str = "2026-01-01 open Assets:Bank USD\n\
    2026-01-01 open Expenses:Food\n\n";

const LUNCH: &str = "2026-02-01 * \"Corner Shop\" \"Lunch\"\n\
    \x20 Expenses:Food  12.50 USD\n\
    \x20 Assets:Bank\n\n";

const COFFEE: &str = "2026-02-02 * \"Cafe\" \"Coffee\"\n\
    \x20 Expenses:Food  3 USD\n\
    \x20 Assets:Bank\n\n";

const TEA: &str = "2026-02-03 * \"Cafe\" \"Tea\"\n\
    \x20 Expenses:Food  2 USD\n\
    \x20 Assets:Bank\n\n";

async fn send(node: &TestNode, query: &str, variables: Value) -> Value {
    let body = node
        .post(OPERATOR, json!({ "query": query, "variables": variables }))
        .await
        .1;
    assert!(body["errors"].is_null(), "{body}");
    body["data"].clone()
}

/// `text` sent as one import and finished: the answer's `finishImport`.
async fn imported(node: &TestNode, name: &str, text: &str) -> Value {
    let begin = "mutation($name: String!) { beginImport(name: $name, source: \"bean\") }";
    let begun = send(node, begin, json!({ "name": name })).await;
    let identifier = begun["beginImport"].as_str().expect("an import").to_owned();
    let add = "mutation($id: String!, $text: String!) \
        { addToImport(id: $id, part: 0, text: $text) }";
    send(node, add, json!({ "id": identifier, "text": text })).await;
    let finish = "mutation($id: String!) { finishImport(id: $id) \
        { alreadyExisted refusedTotal import { id } } }";
    let finished = send(node, finish, json!({ "id": identifier })).await;
    finished["finishImport"].clone()
}

/// Where the import's entries stand: by state, each `[place, txid]`.
async fn standing(node: &TestNode, identifier: &str) -> Value {
    let query = "query($id: String!) { stagedImport(id: $id) { \
        waiting: entries(state: WAITING) { entries { place txid } } \
        approved: entries(state: APPROVED) { entries { place txid } } \
        skipped: entries(state: SKIPPED) { entries { place txid } } } }";
    let body = send(node, query, json!({ "id": identifier })).await;
    let import = &body["stagedImport"];
    let of = |state: &str| {
        let entries = import[state]["entries"].as_array().expect("entries");
        let pairs = entries
            .iter()
            .map(|entry| json!([entry["place"], entry["txid"]]));
        Value::Array(pairs.collect())
    };
    json!({ "waiting": of("waiting"), "approved": of("approved"), "skipped": of("skipped") })
}

async fn approve(node: &TestNode, identifier: &str, entries: Option<Vec<i32>>) -> Value {
    let approve = "mutation($id: String!, $entries: [Int!]) { approveImport(id: $id, \
        entries: $entries) { batchId entered refused { place code } } }";
    let sent = json!({ "id": identifier, "entries": entries });
    let approval = send(node, approve, sent).await["approveImport"].clone();
    assert_eq!(approval["refused"], json!([]), "{approval}");
    approval
}

async fn delete(node: &TestNode, transaction_identifier: &Value) {
    let delete = "mutation($txid: TxId!) { deleteTransactions(items: [{ txid: $txid }]) \
        { ok code } }";
    let deleted = send(node, delete, json!({ "txid": transaction_identifier })).await;
    assert_eq!(deleted["deleteTransactions"][0]["ok"], true, "{deleted}");
}

/// The undo made, by its id.
async fn undo(node: &TestNode, batch: &str) -> Option<String> {
    let undo = "mutation($batch: String!) { undoBatch(batchId: $batch) \
        { batch { id } refused { code } } }";
    let undone = send(node, undo, json!({ "batch": batch })).await;
    assert_eq!(undone["undoBatch"]["refused"], json!([]), "{undone}");
    undone["undoBatch"]["batch"]["id"]
        .as_str()
        .map(str::to_owned)
}

/// The journal's narrations, sorted, with the books checked.
async fn narrations(node: &TestNode) -> Vec<String> {
    let body = send(node, "{ journal { narration } verify { ok } }", json!({})).await;
    assert_eq!(body["verify"]["ok"], true, "{body}");
    let journal = body["journal"].as_array().expect("a journal");
    let mut found: Vec<String> = journal
        .iter()
        .filter_map(|entry| entry["narration"].as_str().map(str::to_owned))
        .collect();
    found.sort();
    found
}

fn identifier_of(finished: &Value) -> String {
    let identifier = finished["import"]["id"].as_str();
    identifier
        .unwrap_or_else(|| panic!("{finished}"))
        .to_owned()
}

/// 025: an entry a person deleted is never written back by an import: not
/// by the same file sent again, whose import shows it skipped, naming the
/// version deleted, nor by another file with it. An entry an import passed
/// over, deleted later, stays skipped.
///
/// Bug-catch: IM-R136 (a deleted entry not counted as had by an import),
/// IM-R138 (an entry the import wrote, deleted by a person, waiting again),
/// IM-R139 (an entry passed over, deleted later, waiting again).
#[tokio::test]
async fn a_file_imported_again_passes_over_what_was_deleted() {
    let node = node(true, None);
    let file = format!("{OPENS}{LUNCH}{COFFEE}");
    let first = imported(&node, "march.bean", &file).await;
    let first = identifier_of(&first);
    approve(&node, &first, Some(vec![0])).await;
    let lunch = standing(&node, &first).await["approved"][0][1].clone();
    delete(&node, &lunch).await;

    // The same file: the same import, the lunch skipped as deleted.
    let again = imported(&node, "march.bean", &file).await;
    assert_eq!(again["alreadyExisted"], true, "{again}");
    assert_eq!(identifier_of(&again), first);
    let now = standing(&node, &first).await;
    assert_eq!(now["skipped"], json!([[0, lunch]]), "{now}");
    assert_eq!(now["waiting"], json!([[1, null]]), "{now}");
    let approval = approve(&node, &first, None).await;
    assert_eq!(approval["entered"], 1, "the coffee alone: {approval}");
    assert_eq!(narrations(&node).await, ["Coffee"]);

    // Another file with them both and the tea: only the tea waits.
    let wider = imported(&node, "march-and-more.bean", &format!("{file}{TEA}")).await;
    assert_eq!(wider["alreadyExisted"], false, "{wider}");
    let wider = identifier_of(&wider);
    let now = standing(&node, &wider).await;
    assert_eq!(now["waiting"], json!([[2, null]]), "{now}");
    let skipped = now["skipped"].as_array().expect("skipped");
    assert_eq!(skipped.len(), 2, "{now}");
    assert_eq!(skipped[0], json!([0, lunch]), "the lunch as deleted: {now}");
    let coffee = skipped[1][1].clone();
    let approval = approve(&node, &wider, None).await;
    assert_eq!(approval["entered"], 1, "the tea alone: {approval}");

    // The coffee, passed over by it, deleted since: still skipped.
    delete(&node, &coffee).await;
    let now = standing(&node, &wider).await;
    assert_eq!(now["waiting"], json!([]), "{now}");
    assert_eq!(now["skipped"][1], json!([1, coffee]), "{now}");
    assert_eq!(narrations(&node).await, ["Tea"]);
}

/// 025: undo an approval, approve again, undo that undo: approving again
/// restores what the undo took out, never writes a copy, so the undo's undo
/// finds the entries changed since and leaves them: each entry once. An undo
/// of the approval made again makes them wait again too.
///
/// Bug-catch: IM-R137 (approving again by a copy, not a restore), IM-R143
/// (an entry deleted by the import's undo skipped, not waiting).
#[tokio::test]
async fn approving_again_after_an_undo_restores_and_its_undo_leaves_it() {
    let node = node(true, None);
    let finished = imported(&node, "march.bean", &format!("{OPENS}{LUNCH}{COFFEE}")).await;
    let identifier = identifier_of(&finished);
    let first = approve(&node, &identifier, None).await;
    let first = first["batchId"].as_str().expect("a batch").to_owned();
    let undone = undo(&node, &first).await.expect("an undo");
    assert!(narrations(&node).await.is_empty());
    let now = standing(&node, &identifier).await;
    assert_eq!(now["waiting"], json!([[0, null], [1, null]]), "{now}");

    let again = approve(&node, &identifier, None).await;
    assert_eq!(again["entered"], 2, "{again}");
    let again = again["batchId"].as_str().expect("a batch").to_owned();
    assert_eq!(narrations(&node).await, ["Coffee", "Lunch"]);
    let history = "query($txid: TxId!) { entryHistory(txid: $txid) { changes { kind } } }";
    let lunch = standing(&node, &identifier).await["approved"][0][1].clone();
    let body = send(&node, history, json!({ "txid": lunch })).await;
    let kinds = &body["entryHistory"]["changes"];
    assert_eq!(
        kinds,
        &json!([{ "kind": "DELETED" }, { "kind": "RESTORED" }]),
        "restored, not copied: {body}"
    );

    // The undo undone: the entries changed since, listed (NOT_CURRENT, by no
    // place) and left as they are.
    let undo_of_the_undo = "mutation($batch: String!) { undoBatch(batchId: $batch) \
        { batch { id } refused { code place } } }";
    let body = send(&node, undo_of_the_undo, json!({ "batch": undone })).await;
    let changed_since = json!({ "code": "NOT_CURRENT", "place": null });
    assert_eq!(
        body["undoBatch"],
        json!({ "batch": null, "refused": [changed_since, changed_since] }),
        "{body}"
    );
    assert_eq!(narrations(&node).await, ["Coffee", "Lunch"]);

    // The approval made again, undone: they wait again.
    undo(&node, &again).await.expect("an undo");
    assert!(narrations(&node).await.is_empty());
    let now = standing(&node, &identifier).await;
    assert_eq!(now["waiting"], json!([[0, null], [1, null]]), "{now}");
}

/// 025: a file with two payments alike. The first approved and taken out by
/// an undo, approving all restores it and adds the second beside it, in one
/// batch. Approved one at a time, both are written: the import's own first
/// never passes over the second.
///
/// Bug-catch: IM-R140 (the import's own entries judged as what the books
/// had: the second passed over, and the restore refused beside it).
#[tokio::test]
async fn an_import_with_one_written_and_one_new_alike_restores_one_and_adds_one() {
    let node = node(true, None);
    let finished = imported(&node, "lunches.bean", &format!("{OPENS}{LUNCH}{LUNCH}")).await;
    let identifier = identifier_of(&finished);
    let first = approve(&node, &identifier, Some(vec![0])).await;
    let first = first["batchId"].as_str().expect("a batch").to_owned();
    undo(&node, &first).await.expect("an undo");
    assert!(narrations(&node).await.is_empty());
    let both = approve(&node, &identifier, None).await;
    assert_eq!(both["entered"], 2, "one restored, one added: {both}");
    assert_eq!(narrations(&node).await, ["Lunch", "Lunch"]);
    let now = standing(&node, &identifier).await;
    assert_eq!(now["approved"].as_array().map(Vec::len), Some(2), "{now}");

    let finished = imported(&node, "coffees.bean", &format!("{OPENS}{COFFEE}{COFFEE}")).await;
    let identifier = identifier_of(&finished);
    approve(&node, &identifier, Some(vec![0])).await;
    let second = approve(&node, &identifier, Some(vec![1])).await;
    assert_eq!(second["entered"], 1, "not passed over: {second}");
    let found = narrations(&node).await;
    assert_eq!(found, ["Coffee", "Coffee", "Lunch", "Lunch"]);
}

/// 025: a file with two payments alike, into books that have one (or had
/// one, deleted since): one is skipped for it, and approving the import
/// writes the other, the books' one never counted for both.
///
/// Bug-catch: IM-R144 (what the books had for one place counted again
/// for another, so the import writes neither).
#[tokio::test]
async fn a_file_with_two_alike_into_books_with_one_writes_the_other() {
    let node = node(true, None);
    let finished = imported(&node, "first.bean", &format!("{OPENS}{LUNCH}{COFFEE}")).await;
    let first = identifier_of(&finished);
    approve(&node, &first, None).await;
    let coffee = standing(&node, &first).await["approved"][1][1].clone();
    delete(&node, &coffee).await;

    let file = format!("{OPENS}{LUNCH}{LUNCH}{COFFEE}{COFFEE}");
    let finished = imported(&node, "twice.bean", &file).await;
    let identifier = identifier_of(&finished);
    let now = standing(&node, &identifier).await;
    assert_eq!(now["waiting"], json!([[1, null], [3, null]]), "{now}");
    assert_eq!(now["skipped"][1], json!([2, coffee]), "{now}");
    let approval = approve(&node, &identifier, None).await;
    assert_eq!(approval["entered"], 2, "{approval}");
    assert_eq!(narrations(&node).await, ["Coffee", "Lunch", "Lunch"]);
}

/// 025: entries chosen while the books were read, one restored by hand
/// before the approval holds them for writing: only those that still wait
/// are written, so the one restored is not written again as a copy.
///
/// Bug-catch: IM-R145 (the approval's places taken as chosen, not as they
/// stand once the books are held).
#[tokio::test]
async fn an_entry_restored_before_the_approval_writes_is_left_out() {
    let node = node(true, None);
    let finished = imported(&node, "march.bean", &format!("{OPENS}{LUNCH}{COFFEE}")).await;
    let identifier = identifier_of(&finished);
    let first = approve(&node, &identifier, None).await;
    undo(&node, first["batchId"].as_str().expect("a batch"))
        .await
        .expect("an undo");
    let ledger_file = node.ledger.read().await.file_path().to_owned();
    let store = crate::import_store::ImportStore::beside(&ledger_file);
    let staged = store.load(&identifier).expect("the import");
    let kept = {
        let service = node.ledger.read().await;
        super::imports::still_waiting(service.read_model(), &staged, &[0, 1], vec!["L", "C"])
    };
    assert_eq!(kept, (vec![0, 1], vec!["L", "C"]), "both wait");

    let deleted = "{ deletedEntries { entries { transaction { txid narration } } } }";
    let body = send(&node, deleted, json!({})).await;
    let entries = body["deletedEntries"]["entries"]
        .as_array()
        .expect("entries");
    let lunch = entries
        .iter()
        .find(|entry| entry["transaction"]["narration"] == "Lunch");
    let lunch = lunch.expect("the lunch deleted")["transaction"]["txid"].clone();
    let restore = "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) { ok } }";
    let restored = send(&node, restore, json!({ "txids": [lunch] })).await;
    assert_eq!(restored["restoreTransactions"][0]["ok"], true, "{restored}");

    let kept = {
        let service = node.ledger.read().await;
        super::imports::still_waiting(service.read_model(), &staged, &[0, 1], vec!["L", "C"])
    };
    assert_eq!(kept, (vec![1], vec!["C"]), "the lunch restored is left out");
}

/// 025: a node stopped after an approval's batch is in the books and before
/// it is noted on the import: the import, read again, shows the entries
/// waiting; approving them writes nothing twice, and they are skipped as
/// what the books have.
///
/// Bug-catch: IM-R141 (an entry the books have not passed over, so the
/// approval writes it again).
#[tokio::test]
async fn an_approval_whose_note_was_lost_writes_nothing_twice() {
    let node = node(true, None);
    let finished = imported(&node, "march.bean", &format!("{OPENS}{LUNCH}{COFFEE}")).await;
    let identifier = identifier_of(&finished);
    let note = node
        .directory
        .path()
        .join("imports")
        .join(format!("{identifier}.json"));
    let before = std::fs::read(&note).expect("the import's note");
    approve(&node, &identifier, None).await;
    std::fs::write(&note, before).expect("the note as it was before");

    let now = standing(&node, &identifier).await;
    assert_eq!(now["waiting"], json!([[0, null], [1, null]]), "{now}");
    let again = approve(&node, &identifier, None).await;
    assert_eq!(again["entered"], 0, "{again}");
    assert_eq!(narrations(&node).await, ["Coffee", "Lunch"]);
    let now = standing(&node, &identifier).await;
    let skipped = now["skipped"].as_array().map(Vec::len);
    assert_eq!(skipped, Some(2), "{now}");
}

/// 025: only an import passes over a deleted entry. A person who adds an
/// entry alike to one they deleted writes it: as `changeTransactions` did.
///
/// Bug-catch: VR-R101 (a deleted entry counted as had by every add).
#[tokio::test]
async fn a_person_adding_an_entry_alike_to_a_deleted_one_still_writes_it() {
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in ["Assets:Bank", "Expenses:Food"] {
        send(&node, open, json!({ "name": account })).await;
    }
    let add = "mutation($input: TransactionInput!) { changeTransactions(changes: \
        [{ add: $input }]) { batch { id } refused { code } passedOver } }";
    let lunch = json!({ "input": { "date": "2026-02-01", "payee": "Corner Shop",
        "narration": "Lunch", "postings": [
            { "account": "Expenses:Food", "amount": { "number": "12.50", "currency": "USD" } },
            { "account": "Assets:Bank" } ] } });
    let added = send(&node, add, lunch.clone()).await;
    assert!(
        added["changeTransactions"]["batch"]["id"].is_string(),
        "{added}"
    );
    let journal = send(&node, "{ journal { txid } }", json!({})).await;
    delete(&node, &journal["journal"][0]["txid"]).await;
    assert!(narrations(&node).await.is_empty());

    let again = send(&node, add, lunch).await;
    let outcome = &again["changeTransactions"];
    assert_eq!(outcome["passedOver"], json!([]), "{again}");
    assert!(outcome["batch"]["id"].is_string(), "{again}");
    assert_eq!(narrations(&node).await, ["Lunch"]);
}
