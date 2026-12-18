//! Importing a Beancount file through the review list, as a UI calls it
//! (`docs/build-log/017-imports`, unit 2).

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

/// An old ledger: three accounts opened, of which the books have two; three
/// entries, of which the books have one; and lines an import leaves out.
const FILE: &str = "option \"title\" \"Old books\"\n\
    2026-01-01 open Assets:Bank USD\n\
    2026-01-01 open Expenses:Food\n\
    2026-01-01 open Expenses:Travel\n\
    \n\
    2026-02-01 * \"Corner Shop\" \"Lunch\"\n\
    \x20 Expenses:Food  12.50 USD\n\
    \x20 Assets:Bank\n\
    \n\
    2026-02-03 * \"Train\"\n\
    \x20 Expenses:Travel  20 USD\n\
    \x20 Assets:Bank\n\
    2026-02-28 balance Assets:Bank  -37.50 USD\n\
    2026-01-15 * \"Held\"\n\
    \x20 Expenses:Food  5 USD\n\
    \x20 Assets:Bank\n";

const IMPORT: &str = "id name source byName waiting approved skipped accounts batches \
    leftOut { kind count }";

async fn send_as(node: &TestNode, key: &str, query: &str, variables: Value) -> Value {
    node.post(key, json!({ "query": query, "variables": variables }))
        .await
        .1
}

/// Send `text` as an import in two parts, the second first, and finish it:
/// the answer's `finishImport`.
async fn imported(node: &TestNode, key: &str, text: &str) -> Value {
    let begin = "mutation { beginImport(name: \"old.bean\", source: \"bean\") }";
    let body = send_as(node, key, begin, json!({})).await;
    let identifier = body["data"]["beginImport"].as_str();
    let identifier = identifier.unwrap_or_else(|| panic!("{body}")).to_owned();
    // Cut in the middle of a line.
    let cut = text.len() / 2 + 3;
    let add = "mutation($id: String!, $part: Int!, $text: String!) \
        { addToImport(id: $id, part: $part, text: $text) }";
    let parts = [
        (1, &text[cut..]),
        (0, "sent before, and replaced"),
        (0, &text[..cut]),
    ];
    for (part, text) in parts {
        let sent = json!({ "id": identifier, "part": part, "text": text });
        let body = send_as(node, key, add, sent).await;
        assert_eq!(body["data"]["addToImport"], true, "{body}");
    }
    let finish = format!(
        "mutation($id: String!) {{ finishImport(id: $id) {{ alreadyExisted refusedTotal \
         refused {{ place line code }} notOpenTotal notOpen {{ account openedOn firstDate }} \
         import {{ {IMPORT} }} }} }}"
    );
    let body = send_as(node, key, &finish, json!({ "id": identifier })).await;
    assert!(body["errors"].is_null(), "{body}");
    body["data"]["finishImport"].clone()
}

async fn food_and_travel(node: &TestNode) -> Value {
    let query = "{ food: account(name: \"Expenses:Food\") { balances { number } } \
        travel: account(name: \"Expenses:Travel\") { balances { number } } verify { ok } }";
    let body = send_as(node, OPERATOR, query, json!({})).await;
    assert_eq!(body["data"]["verify"]["ok"], true, "{body}");
    let number = |account: &str| body["data"][account]["balances"][0]["number"].clone();
    json!([number("food"), number("travel")])
}

/// 017 unit 2: a bookkeeper imports a Beancount file. Sent in parts, in any
/// order and cut anywhere, it is read whole and staged: its entries wait in
/// the review list, the one the books have is skipped, what an import doesn't
/// take is counted, and nothing is in the books. The same file again is the
/// same import. A file with a line that can't be read, or an entry that
/// couldn't be entered, stages nothing and says which lines. Approving some
/// entries, then the rest, writes each lot as a batch, with the account the
/// file opens; undoing a batch makes its entries wait again. Entries and the
/// import are dropped from the list without touching the books. A read key
/// reads the list and may do none of this.
///
/// Bug-catch: IM-R8 (staged entries written to the books), IM-R9 (an entry
/// the books have staged as waiting), IM-R10 (the same file staged twice),
/// IM-R11 (a file half staged), IM-R12 (a refusal without its line), IM-R13
/// (an approval that takes entries not waiting), IM-R14 (an approval not
/// noted on the import), IM-R15 (entries approved for good after their
/// batch is undone), IM-R16 (an import's account not opened with it), IM-R17
/// (no limit on an approval), IM-R18 (the first waiting not by date).
#[tokio::test]
async fn a_bookkeeper_imports_a_beancount_file() {
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in ["Assets:Bank", "Expenses:Food"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let mut keys = Vec::new();
    for role in ["WRITE", "READ"] {
        let grant = "mutation($role: AccessRole!) { grantAccess(name: \"Ana\", role: $role) \
            { userId key } }";
        let body = send_as(&node, OPERATOR, grant, json!({ "role": role })).await;
        keys.push(body["data"]["grantAccess"].clone());
    }
    let key = |index: usize| keys[index]["key"].as_str().expect("a key");
    let held = json!({ "input": { "date": "2026-01-15", "narration": "Held", "postings": [
        { "account": "Expenses:Food", "amount": { "number": "5.00", "currency": "USD" } },
        { "account": "Assets:Bank" } ] } });
    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    let body = send_as(&node, OPERATOR, append, held).await;
    let held = body["data"]["appendTransaction"]["txid"].clone();
    assert!(held.is_string(), "{body}");

    let begin = "mutation { beginImport(name: \"old.bean\", source: \"bean\") }";
    let refused = send_as(&node, key(1), begin, json!({})).await;
    assert!(refused["data"].is_null(), "a read key: {refused}");
    let wrong = "mutation { beginImport(name: \"old.csv\", source: \"csv\") }";
    let body = send_as(&node, key(0), wrong, json!({})).await;
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "INVALID_INPUT",
        "{body}"
    );

    let staged = imported(&node, key(0), FILE).await;
    assert_eq!(staged["refused"], json!([]), "{staged}");
    assert_eq!(staged["alreadyExisted"], false);
    let import = &staged["import"];
    let identifier = import["id"].as_str().expect("an id").to_owned();
    let counts = |import: &Value| json!([import["waiting"], import["approved"], import["skipped"]]);
    assert_eq!(counts(import), json!([2, 0, 1]), "{staged}");
    assert_eq!(import["byName"], "Ana");
    assert_eq!(import["accounts"], json!(["Expenses:Travel"]));
    let left_out = json!([{ "kind": "balance", "count": 1 }, { "kind": "option", "count": 1 }]);
    assert_eq!(import["leftOut"], left_out, "{staged}");
    // Nothing is in the books yet.
    assert_eq!(food_and_travel(&node).await, json!(["5.00", null]));

    let listed = format!(
        "query($id: String!) {{ stagedImports {{ id waiting }} stagedImport(id: $id) {{ {IMPORT} \
         waits: entries(state: WAITING) {{ total entries {{ place line state txid \
         entry {{ date payee narration postings {{ account amount {{ number currency }} }} }} }} }} \
         had: entries(state: SKIPPED) {{ total entries {{ place line txid }} }} }} }}"
    );
    let body = send_as(&node, key(1), &listed, json!({ "id": identifier })).await;
    let data = &body["data"];
    assert_eq!(
        data["stagedImports"],
        json!([{ "id": identifier, "waiting": 2 }]),
        "{body}"
    );
    let waits = &data["stagedImport"]["waits"];
    assert_eq!(waits["total"], 2, "{body}");
    let lunch = json!({ "place": 0, "line": 6, "state": "WAITING", "txid": null, "entry": {
        "date": "2026-02-01", "payee": "Corner Shop", "narration": "Lunch", "postings": [
            { "account": "Expenses:Food", "amount": { "number": "12.50", "currency": "USD" } },
            { "account": "Assets:Bank", "amount": { "number": "-12.50", "currency": "USD" } } ] } });
    assert_eq!(waits["entries"][0], lunch, "{body}");
    assert_eq!(waits["entries"][1]["line"], 10, "{body}");
    let had = json!({ "total": 1, "entries": [{ "place": 2, "line": 14, "txid": held }] });
    assert_eq!(data["stagedImport"]["had"], had, "{body}");

    // The same file again: the same import, and one in the list.
    let again = imported(&node, key(0), FILE).await;
    assert_eq!(again["alreadyExisted"], true, "{again}");
    assert_eq!(again["import"]["id"], identifier.as_str());
    // A line that can't be read, and an entry that couldn't be entered:
    // nothing is staged, and the lines are said.
    let unreadable = format!("{FILE}2026-03-01 * \"Broken\"\n  Expenses:Food  twelve USD\n");
    let refused = imported(&node, key(0), &unreadable).await;
    assert_eq!(refused["import"], Value::Null, "{refused}");
    let line = json!([{ "place": null, "line": 18, "code": "PARSE_ERROR" }]);
    assert_eq!(refused["refused"], line, "{refused}");
    let nowhere =
        format!("{FILE}2026-03-01 * \"Nowhere\"\n  Expenses:Nowhere  1 USD\n  Assets:Bank\n");
    let refused = imported(&node, key(0), &nowhere).await;
    assert_eq!(refused["import"], Value::Null, "{refused}");
    let line = json!([{ "place": 3, "line": 17, "code": "ACCOUNT_NOT_OPEN" }]);
    assert_eq!(refused["refused"], line, "{refused}");
    assert_eq!(refused["refusedTotal"], 1);
    let body = send_as(&node, key(1), "{ stagedImports { id } }", json!({})).await;
    assert_eq!(
        body["data"]["stagedImports"],
        json!([{ "id": identifier }]),
        "{body}"
    );

    // One entry approved, then the rest.
    let approve = format!(
        "mutation($id: String!, $entries: [Int!]) {{ approveImport(id: $id, entries: $entries) \
         {{ batchId entered refused {{ place code }} import {{ {IMPORT} }} }} }}"
    );
    let batch = "query($id: String!) { transactionBatch(id: $id) \
        { id byName changeCount changes { kind } } }";
    let sent = json!({ "id": identifier, "entries": [1] });
    let refused = send_as(&node, key(1), &approve, sent.clone()).await;
    assert!(refused["data"].is_null(), "a read key: {refused}");
    let not_waiting = json!({ "id": identifier, "entries": [2] });
    let body = send_as(&node, key(0), &approve, not_waiting).await;
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "INVALID_INPUT",
        "{body}"
    );
    let body = send_as(&node, key(0), &approve, sent).await;
    let approval = &body["data"]["approveImport"];
    assert_eq!(approval["refused"], json!([]), "{body}");
    let train = approval["batchId"]
        .as_str()
        .unwrap_or_else(|| panic!("{body}"));
    let train = train.to_owned();
    assert_eq!(approval["entered"], 1, "{body}");
    assert_eq!(counts(&approval["import"]), json!([1, 1, 1]), "{body}");
    let entered = json!({ "id": train, "byName": "Ana", "changeCount": 1,
        "changes": [{ "kind": "ADDED" }] });
    let listed_batch = send_as(&node, key(1), batch, json!({ "id": train })).await;
    assert_eq!(
        listed_batch["data"]["transactionBatch"], entered,
        "{listed_batch}"
    );
    assert_eq!(approval["import"]["accounts"], json!([]), "{body}");
    assert_eq!(food_and_travel(&node).await, json!(["5.00", "20"]));

    let body = send_as(&node, key(0), &approve, json!({ "id": identifier })).await;
    let approval = &body["data"]["approveImport"];
    assert_eq!(counts(&approval["import"]), json!([0, 2, 1]), "{body}");
    let lunch = approval["batchId"].as_str().expect("a batch").to_owned();
    assert_eq!(
        approval["import"]["batches"],
        json!([lunch, train]),
        "{body}"
    );
    assert_eq!(food_and_travel(&node).await, json!(["17.50", "20"]));
    // With nothing waiting, nothing is written and no batch made.
    let body = send_as(&node, key(0), &approve, json!({ "id": identifier })).await;
    let nothing = json!([Value::Null, 0]);
    let approval = &body["data"]["approveImport"];
    assert_eq!(
        json!([approval["batchId"], approval["entered"]]),
        nothing,
        "{body}"
    );

    // The first batch undone: its entry waits again.
    let undo = "mutation($batch: String!) { undoBatch(batchId: $batch) { batch { id } } }";
    let body = send_as(&node, key(0), undo, json!({ "batch": train })).await;
    assert!(
        body["data"]["undoBatch"]["batch"]["id"].is_string(),
        "{body}"
    );
    assert_eq!(food_and_travel(&node).await, json!(["17.50", null]));
    let body = send_as(&node, key(1), &listed, json!({ "id": identifier })).await;
    let import = &body["data"]["stagedImport"];
    assert_eq!(counts(import), json!([1, 1, 1]), "{body}");
    assert_eq!(import["waits"]["entries"][0]["place"], 1, "{body}");

    // Dropped from the list, the entry and then the import: the books stay.
    let discard = format!(
        "mutation($id: String!, $entries: [Int!]) {{ discardImport(id: $id, entries: $entries) \
         {{ {IMPORT} }} }}"
    );
    let body = send_as(
        &node,
        key(0),
        &discard,
        json!({ "id": identifier, "entries": [1] }),
    )
    .await;
    assert_eq!(
        counts(&body["data"]["discardImport"]),
        json!([0, 1, 1]),
        "{body}"
    );
    let body = send_as(&node, key(0), &discard, json!({ "id": identifier })).await;
    assert_eq!(body["data"]["discardImport"], Value::Null, "{body}");
    assert!(body["errors"].is_null(), "{body}");
    let body = send_as(&node, key(1), "{ stagedImports { id } }", json!({})).await;
    assert_eq!(body["data"]["stagedImports"], json!([]), "{body}");
    assert_eq!(food_and_travel(&node).await, json!(["17.50", null]));
    let body = send_as(&node, key(0), &approve, json!({ "id": identifier })).await;
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "NO_SUCH_IMPORT",
        "{body}"
    );

    for (index, allowed) in [(0, true), (1, false)] {
        let body = send_as(&node, key(index), "{ me { allowedFields } }", json!({})).await;
        let fields = body["data"]["me"]["allowedFields"].as_array();
        let fields = fields.unwrap_or_else(|| panic!("{body}"));
        for field in [
            "beginImport",
            "addToImport",
            "finishImport",
            "approveImport",
            "discardImport",
        ] {
            assert_eq!(fields.contains(&json!(field)), allowed, "{field}: {body}");
        }
        assert!(fields.contains(&json!("stagedImports")), "{body}");
    }
}

/// A file that opens an account twice, the later date first, with an entry
/// between the two dates.
const TWICE: &str = "2026-01-05 open Expenses:Food\n\
    2026-01-02 open Expenses:Food USD\n\
    2026-01-03 * \"Early\"\n\
    \x20 Expenses:Food  1 USD\n\
    \x20 Assets:Bank\n\
    2026-02-01 * \"Lunch\"\n\
    \x20 Expenses:Food  12.50 USD\n\
    \x20 Assets:Bank\n\
    2026-02-03 * \"Dinner\"\n\
    \x20 Expenses:Food  20 USD\n\
    \x20 Assets:Bank\n";

/// 017 unit 2, calls that come twice and files that aren't plain ones. A
/// node's own file, which has a deleted entry's reversal as an entry, is
/// refused with the line, not entered as two entries. An account the file
/// opens twice is opened once, on the earlier date. `finishImport` again for
/// an import already staged answers that import. Two approvals at once write
/// its entries once, and the import says so: approved, in one batch. The
/// file again once nothing waits is a new import, all skipped. An approval
/// whose note on the import can't be kept stands, and is answered. An import
/// still being sent is dropped with `discardImport`.
///
/// Bug-catch: IM-R34 (a correction's record entered as an entry), IM-R35 (a
/// retried finish finds no import), IM-R36 (two approvals at once lose the
/// first one's marks), IM-R21 (an account opened twice kept twice), IM-R39
/// (a finish doesn't wait its turn, so two at once stage a file twice),
/// IM-R40 (an approval in the books answered as failed when its note can't
/// be kept), IM-R41 (an import dropped during its approval comes back).
#[tokio::test]
async fn an_import_is_staged_and_approved_once_and_a_nodes_own_file_refused() {
    let node = node(true, None);
    let open = "mutation { openAccount(name: \"Assets:Bank\", date: \"2026-01-01\") }";
    let body = send_as(&node, OPERATOR, open, json!({})).await;
    assert_eq!(body["data"]["openAccount"], true, "{body}");

    let own = format!(
        "{TWICE}2026-02-01 * \"Lunch\"\n  reverses-txid: \"{}\"\n  \
         Expenses:Food  -12.50 USD\n  Assets:Bank\n",
        "ab".repeat(32)
    );
    let refused = imported(&node, OPERATOR, &own).await;
    assert_eq!(refused["import"], Value::Null, "{refused}");
    let line = json!([{ "place": 3, "line": 12, "code": "INVALID_INPUT" }]);
    assert_eq!(refused["refused"], line, "{refused}");
    let body = send_as(&node, OPERATOR, "{ stagedImports { id } }", json!({})).await;
    assert_eq!(body["data"]["stagedImports"], json!([]), "{body}");

    let staged = imported(&node, OPERATOR, TWICE).await;
    assert_eq!(staged["refused"], json!([]), "{staged}");
    let import = &staged["import"];
    let identifier = import["id"].as_str().expect("an id").to_owned();
    let counts = |import: &Value| json!([import["waiting"], import["approved"], import["skipped"]]);
    assert_eq!(counts(import), json!([3, 0, 0]), "{staged}");
    assert_eq!(import["accounts"], json!(["Expenses:Food"]), "{staged}");

    // Finished again, its answer lost: the same import.
    let finish = "mutation($id: String!) { finishImport(id: $id) { alreadyExisted \
        import { id waiting } } }";
    let body = send_as(&node, OPERATOR, finish, json!({ "id": identifier })).await;
    let again = json!({ "alreadyExisted": true, "import": { "id": identifier, "waiting": 3 } });
    assert_eq!(body["data"]["finishImport"], again, "{body}");

    // Approved twice at once: written once, and the import says by which.
    let approve = format!(
        "mutation($id: String!) {{ approveImport(id: $id) {{ batchId entered \
         refused {{ place code }} import {{ {IMPORT} }} }} }}"
    );
    let sent = json!({ "id": identifier });
    let (first, second) = tokio::join!(
        send_as(&node, OPERATOR, &approve, sent.clone()),
        send_as(&node, OPERATOR, &approve, sent.clone()),
    );
    let mut batches = Vec::new();
    for body in [&first, &second] {
        let approval = &body["data"]["approveImport"];
        assert_eq!(approval["refused"], json!([]), "{body}");
        batches.extend(approval["batchId"].as_str().map(str::to_owned));
    }
    assert_eq!(batches.len(), 1, "{first} {second}");
    let listed = format!("query($id: String!) {{ stagedImport(id: $id) {{ {IMPORT} }} }}");
    let body = send_as(&node, OPERATOR, &listed, sent).await;
    let import = &body["data"]["stagedImport"];
    assert_eq!(counts(import), json!([0, 3, 0]), "{body}");
    assert_eq!(import["batches"], json!(batches), "{body}");
    assert_eq!(import["accounts"], json!([]), "{body}");
    let query = "{ account(name: \"Expenses:Food\") { balances { number } } verify { ok } }";
    let body = send_as(&node, OPERATOR, query, json!({})).await;
    assert_eq!(body["data"]["verify"]["ok"], true, "{body}");
    let food = &body["data"]["account"]["balances"][0]["number"];
    assert_eq!(food, "33.50", "{body}");

    // The file again, with nothing of its import waiting: a new import,
    // which the books have all of.
    let anew = imported(&node, OPERATOR, TWICE).await;
    assert_eq!(anew["alreadyExisted"], false, "{anew}");
    assert_ne!(anew["import"]["id"], identifier.as_str());
    assert_eq!(counts(&anew["import"]), json!([0, 0, 3]), "{anew}");

    // The same file finished twice is staged once.
    let fresh = "2026-03-01 * \"Fresh\"\n  Expenses:Food  2 USD\n  Assets:Bank\n";
    let begin = "mutation { beginImport(name: \"new.bean\", source: \"bean\") }";
    let add = "mutation($id: String!, $text: String!) \
        { addToImport(id: $id, part: 0, text: $text) }";
    let mut begun = Vec::new();
    for _ in 0..2 {
        let body = send_as(&node, OPERATOR, begin, json!({})).await;
        let identifier = body["data"]["beginImport"].as_str().expect("an id");
        let sent = json!({ "id": identifier, "text": fresh });
        let body = send_as(&node, OPERATOR, add, sent).await;
        assert_eq!(body["data"]["addToImport"], true, "{body}");
        begun.push(identifier.to_owned());
    }
    // The second waits while the imports are being changed, as they are by
    // the first, and then finds what the first staged.
    let first = send_as(&node, OPERATOR, finish, json!({ "id": begun[0] })).await;
    let store = {
        let service = node.ledger.read().await;
        crate::import_store::ImportStore::beside(service.file_path())
    };
    let changing = store.changing().await;
    let finishing = send_as(&node, OPERATOR, finish, json!({ "id": begun[1] }));
    tokio::pin!(finishing);
    let short = std::time::Duration::from_millis(100);
    let early = tokio::time::timeout(short, &mut finishing).await;
    assert!(early.is_err(), "a finish didn't wait its turn: {early:?}");
    drop(changing);
    let second = finishing.await;
    let made = |body: &Value| body["data"]["finishImport"]["import"]["id"].clone();
    assert!(made(&first).is_string(), "{first}");
    assert_eq!(made(&first), made(&second), "{first} {second}");

    // The note on the import can't be kept: the approval stands and is
    // answered all the same, and the next one finds its entry in the books.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let folder = node.directory.path().join("imports");
        let allow = |mode: u32| {
            let permissions = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(&folder, permissions).expect("set");
        };
        let sent = json!({ "id": made(&first) });
        allow(0o500);
        let body = send_as(&node, OPERATOR, &approve, sent.clone()).await;
        allow(0o700);
        let approval = &body["data"]["approveImport"];
        assert_eq!(approval["entered"], 1, "{body}");
        assert_eq!(counts(&approval["import"]), json!([0, 1, 0]), "{body}");
        let body = send_as(&node, OPERATOR, &approve, sent).await;
        let approval = &body["data"]["approveImport"];
        assert_eq!(approval["batchId"], Value::Null, "{body}");
        assert_eq!(counts(&approval["import"]), json!([0, 0, 1]), "{body}");
        let body = send_as(&node, OPERATOR, query, json!({})).await;
        let food = &body["data"]["account"]["balances"][0]["number"];
        assert_eq!(food, "35.50", "{body}");
    }

    // Dropped while its approval is under way, an import is gone once both
    // are done, and what was approved is in the books.
    let later = "2026-03-02 * \"Later\"\n  Expenses:Food  3 USD\n  Assets:Bank\n";
    let staged = imported(&node, OPERATOR, later).await;
    let dropped = staged["import"]["id"].as_str().expect("an id");
    let drop_it = "mutation($id: String!) { discardImport(id: $id) { id } }";
    let sent = json!({ "id": dropped });
    let (approved, gone) = tokio::join!(
        send_as(&node, OPERATOR, &approve, sent.clone()),
        send_as(&node, OPERATOR, drop_it, sent.clone()),
    );
    assert_eq!(
        approved["data"]["approveImport"]["entered"], 1,
        "{approved}"
    );
    assert!(gone["errors"].is_null(), "{gone}");
    let body = send_as(&node, OPERATOR, &listed, sent).await;
    assert_eq!(body["data"]["stagedImport"], Value::Null, "{body}");

    // One still being sent is dropped.
    let body = send_as(&node, OPERATOR, begin, json!({})).await;
    let sending = body["data"]["beginImport"].as_str().expect("an id");
    let discard = "mutation($id: String!) { discardImport(id: $id) { id } }";
    let body = send_as(&node, OPERATOR, discard, json!({ "id": sending })).await;
    assert_eq!(body["data"]["discardImport"], Value::Null, "{body}");
    assert!(body["errors"].is_null(), "{body}");
    let body = send_as(&node, OPERATOR, add, json!({ "id": sending, "text": "x" })).await;
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "NO_SUCH_IMPORT",
        "{body}"
    );
}

/// A file whose entries are on accounts before they are open: one the books
/// opened later, though the file opens it in time; one the file itself
/// opens later; one nobody opens. And an entry that a bank feed wrote, with
/// its link.
const EARLY: &str = "2026-02-10 open Expenses:Travel\n\
    2026-01-01 open Expenses:Rent\n\
    2026-01-01 open Expenses:Food\n\
    2026-02-01 * \"Lunch\"\n\
    \x20 Expenses:Food  10 USD\n\
    \x20 Assets:Bank\n\
    2026-01-20 * \"Breakfast\"\n\
    \x20 Expenses:Food  5 USD\n\
    \x20 Assets:Bank\n\
    2026-02-05 * \"Train\"\n\
    \x20 Expenses:Travel  20 USD\n\
    \x20 Assets:Bank\n\
    2026-02-06 * \"Nowhere\"\n\
    \x20 Expenses:Nowhere  1 USD\n\
    \x20 Assets:Bank\n\
    2026-02-08 * \"From the bank\" ^plaid-abc123 ^invoice-7\n\
    \x20 Assets:Bank  -30 USD\n\
    \x20 Expenses:Rent\n";

/// 017 unit 2b. A file refused for entries dated before their accounts
/// opened names every such account over the whole file, each once: with the
/// books' opening for one they have, whatever the file's own `open` of it
/// says, and the file's first date on it. With
/// each opened by then, as the list says how, the same file is staged. A
/// bank feed's link is left off an imported entry, and counted: the entry is
/// a plain one, which voids as a bank feed's entry can't.
///
/// Bug-catch: IM-R42 (a refused file doesn't say which accounts to open),
/// IM-R43 (the file's own later open taken for an account open in time),
/// IM-R44 (an account named by its last date in the file, not its first),
/// IM-R45 (a bank feed's link kept on an imported entry), IM-R46 (the links
/// left off not counted), IM-R47 (the file's open taken for an account the
/// books opened later).
#[tokio::test]
async fn a_refused_file_names_its_accounts_and_a_bank_link_is_left_off() {
    let node = node(true, None);
    let open = "mutation($name: String!, $date: Date!) { openAccount(name: $name, date: $date) }";
    let opened = async |name: &str, date: &str| {
        let body = send_as(&node, OPERATOR, open, json!({ "name": name, "date": date })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    };
    opened("Assets:Bank", "2026-01-01").await;
    opened("Expenses:Food", "2026-03-01").await;

    let refused = imported(&node, OPERATOR, EARLY).await;
    assert_eq!(refused["import"], Value::Null, "{refused}");
    assert_eq!(refused["refusedTotal"], 4, "{refused}");
    let not_open = json!([
        { "account": "Expenses:Food", "openedOn": "2026-03-01", "firstDate": "2026-01-20" },
        { "account": "Expenses:Nowhere", "openedOn": null, "firstDate": "2026-02-06" },
        { "account": "Expenses:Travel", "openedOn": null, "firstDate": "2026-02-05" },
    ]);
    assert_eq!(refused["notOpen"], not_open, "{refused}");
    assert_eq!(refused["notOpenTotal"], 3, "{refused}");

    // Each opened by its first date, as the list says: the file is staged.
    let earlier = "mutation { openAccountEarlier(name: \"Expenses:Food\", date: \"2026-01-20\") }";
    let body = send_as(&node, OPERATOR, earlier, json!({})).await;
    assert_eq!(body["data"]["openAccountEarlier"], true, "{body}");
    opened("Expenses:Nowhere", "2026-02-06").await;
    opened("Expenses:Travel", "2026-02-05").await;
    let staged = imported(&node, OPERATOR, EARLY).await;
    assert_eq!(staged["refused"], json!([]), "{staged}");
    assert_eq!(
        json!([staged["notOpen"], staged["notOpenTotal"]]),
        json!([[], 0])
    );
    let import = &staged["import"];
    assert_eq!(import["waiting"], 5, "{staged}");
    assert_eq!(import["accounts"], json!(["Expenses:Rent"]), "{staged}");
    let links = json!([{ "kind": "bank-link", "count": 1 }]);
    assert_eq!(import["leftOut"], links, "{staged}");

    // The bank's entry is shown and written without the bank's link.
    let identifier = import["id"].as_str().expect("an id");
    let listed = "query($id: String!) { stagedImport(id: $id) { entries(state: WAITING) \
        { entries { place entry { narration links } } } } }";
    let body = send_as(&node, OPERATOR, listed, json!({ "id": identifier })).await;
    let waiting = &body["data"]["stagedImport"]["entries"]["entries"];
    let from_the_bank = json!({ "place": 4, "entry": {
        "narration": "From the bank", "links": ["invoice-7"] } });
    assert_eq!(waiting[4], from_the_bank, "{body}");
    let approve = "mutation($id: String!) { approveImport(id: $id, entries: [4]) \
        { entered refused { code } } }";
    let body = send_as(&node, OPERATOR, approve, json!({ "id": identifier })).await;
    assert_eq!(body["data"]["approveImport"]["entered"], 1, "{body}");
    let approved = "query($id: String!) { stagedImport(id: $id) { entries(state: APPROVED) \
        { entries { txid } } } }";
    let body = send_as(&node, OPERATOR, approved, json!({ "id": identifier })).await;
    let written = body["data"]["stagedImport"]["entries"]["entries"][0]["txid"].clone();
    assert!(written.is_string(), "{body}");
    let entry = "query($txid: TxId!) { transaction(txid: $txid) { links } }";
    let body = send_as(&node, OPERATOR, entry, json!({ "txid": written })).await;
    let links = &body["data"]["transaction"]["links"];
    assert_eq!(*links, json!(["invoice-7"]), "{body}");
    let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok code } }";
    let body = send_as(&node, OPERATOR, void, json!({ "txids": [written] })).await;
    let voided = json!({ "ok": true, "code": null });
    assert_eq!(body["data"]["voidTransactions"][0], voided, "{body}");
}

/// 017 unit 3: a bookkeeper imports entries the app read from a QuickBooks
/// export. They are sent in parts, as entries, in any order, and follow one
/// another by the parts' numbers. A part with an entry a client may not
/// send, or one with a name that is no account, is refused whole, saying
/// which entry; so is text for such an import, and entries for a Beancount
/// file. Finished, they are in unit 2's list: with their places and no
/// lines, the one the books have skipped, a bank feed's link left off. The
/// same entries cut into other parts are the same import. An entry on an
/// account not open refuses the import, with its place and the account.
/// Approved, they are entered by who approves.
///
/// Bug-catch: IM-R48 (text taken for an import of entries), IM-R49 (entries
/// taken for a Beancount file), IM-R50 (a bad entry left out and the rest
/// of its part kept), IM-R52 (a refused part's entry not said), IM-R53 (an
/// entry the app read given a line), IM-R54 (no limit on a part's entries).
#[tokio::test]
async fn a_bookkeeper_imports_entries_the_web_application_read() {
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in ["Assets:Bank", "Expenses:Food"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let grant = "mutation { grantAccess(name: \"Ana\", role: WRITE) { key } }";
    let body = send_as(&node, OPERATOR, grant, json!({})).await;
    let ana = body["data"]["grantAccess"]["key"].as_str().expect("a key");
    let entry = |date: &str, narration: &str, number: &str, account: &str| {
        json!({ "date": date, "narration": narration, "postings": [
            { "account": account, "amount": { "number": number, "currency": "USD" } },
            { "account": "Assets:Bank" } ] })
    };
    let lunch = entry("2026-02-01", "Lunch", "12.50", "Expenses:Food");
    let held = entry("2026-01-15", "Held", "5.00", "Expenses:Food");
    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    let body = send_as(&node, OPERATOR, append, json!({ "input": held })).await;
    assert!(body["errors"].is_null(), "{body}");
    let mut dinner = entry("2026-02-03", "Dinner", "20.00", "Expenses:Food");
    dinner["payee"] = json!("Chez \"Nous\"");
    dinner["links"] = json!(["plaid-abc123", "invoice-7"]);
    dinner["metadata"] = json!([{ "key": "ui-id", "value": "d1" }]);
    dinner["postings"][0]["metadata"] = json!([{ "key": "ui-dim-project", "value": "P-1" }]);

    let begin =
        "mutation($source: String!) { beginImport(name: \"journal.csv\", source: $source) }";
    let begun = async |source: &str| {
        let body = send_as(&node, ana, begin, json!({ "source": source })).await;
        let identifier = body["data"]["beginImport"].as_str();
        identifier.unwrap_or_else(|| panic!("{body}")).to_owned()
    };
    let add = "mutation($id: String!, $part: Int!, $text: String, $entries: [TransactionInput!]) \
        { addToImport(id: $id, part: $part, text: $text, entries: $entries) }";
    let added = async |identifier: &str, part: i32, entries: Value| {
        let sent = json!({ "id": identifier, "part": part, "entries": entries });
        send_as(&node, ana, add, sent).await
    };
    let refused = |body: &Value| {
        let extensions = &body["errors"][0]["extensions"];
        json!([extensions["code"], extensions["place"]])
    };
    let finish = format!(
        "mutation($id: String!) {{ finishImport(id: $id) {{ alreadyExisted refusedTotal \
         refused {{ place line code }} notOpen {{ account openedOn firstDate }} \
         import {{ {IMPORT} }} }} }}"
    );

    let identifier = begun("quickbooks-journal").await;
    // The wrong kind of part, either way; and a part with an entry no
    // client may send, or one no entry can be: nothing of it is kept.
    let text = json!({ "id": identifier, "part": 0, "text": "2026-02-01 * \"Lunch\"\n" });
    let body = send_as(&node, ana, add, text).await;
    assert_eq!(refused(&body), json!(["INVALID_INPUT", null]), "{body}");
    let bean = begun("bean").await;
    let body = added(&bean, 0, json!([lunch])).await;
    assert_eq!(refused(&body), json!(["INVALID_INPUT", null]), "{body}");
    let mut keyed = lunch.clone();
    keyed["metadata"] = json!([{ "key": "reverses-txid", "value": "ab" }]);
    let body = added(&identifier, 0, json!([lunch, keyed])).await;
    assert_eq!(refused(&body), json!(["INVALID_INPUT", 1]), "{body}");
    let nowhere = entry("2026-02-02", "Nowhere", "1.00", "not an account");
    let body = added(&identifier, 0, json!([lunch, lunch, nowhere])).await;
    assert_eq!(refused(&body), json!(["INVALID_INPUT", 2]), "{body}");
    let too_many = vec![lunch.clone(); 5_001];
    let body = added(&identifier, 0, json!(too_many)).await;
    assert_eq!(refused(&body), json!(["INVALID_INPUT", null]), "{body}");

    // Two parts, the second first; one sent again.
    for (part, entries) in [
        (1, json!([dinner])),
        (0, json!([dinner])),
        (0, json!([lunch, held])),
    ] {
        let body = added(&identifier, part, entries).await;
        assert_eq!(body["data"]["addToImport"], true, "{body}");
    }
    let body = send_as(&node, ana, &finish, json!({ "id": identifier })).await;
    let staged = &body["data"]["finishImport"];
    assert_eq!(staged["refused"], json!([]), "{body}");
    let import = &staged["import"];
    assert_eq!(import["source"], "quickbooks-journal", "{body}");
    let counts = |import: &Value| json!([import["waiting"], import["approved"], import["skipped"]]);
    assert_eq!(counts(import), json!([2, 0, 1]), "{body}");
    let links = json!([{ "kind": "bank-link", "count": 1 }]);
    assert_eq!(import["leftOut"], links, "{body}");

    let listed = "query($id: String!) { stagedImport(id: $id) { entries(state: WAITING) \
        { entries { place line entry { date payee narration links \
        metadata { key value } postings { account amount { number } metadata { key value } } \
        } } } } }";
    let body = send_as(&node, ana, listed, json!({ "id": identifier })).await;
    let waiting = &body["data"]["stagedImport"]["entries"]["entries"];
    assert_eq!(
        json!([
            waiting[0]["place"],
            waiting[0]["line"],
            waiting[0]["entry"]["narration"]
        ]),
        json!([0, null, "Lunch"]),
        "{body}"
    );
    let as_sent = json!({ "place": 2, "line": null, "entry": {
        "date": "2026-02-03", "payee": "Chez \"Nous\"", "narration": "Dinner",
        "links": ["invoice-7"], "metadata": [{ "key": "ui-id", "value": "d1" }],
        "postings": [
            { "account": "Expenses:Food", "amount": { "number": "20.00" },
              "metadata": [{ "key": "ui-dim-project", "value": "P-1" }] },
            { "account": "Assets:Bank", "amount": { "number": "-20.00" }, "metadata": [] },
        ] } });
    assert_eq!(waiting[1], as_sent, "{body}");

    // The same entries, cut into other parts: the same import.
    let again = begun("quickbooks-journal").await;
    for (part, entries) in [(0, json!([lunch])), (5, json!([held, dinner]))] {
        let body = added(&again, part, entries).await;
        assert_eq!(body["data"]["addToImport"], true, "{body}");
    }
    let body = send_as(&node, ana, &finish, json!({ "id": again })).await;
    let same = &body["data"]["finishImport"];
    assert_eq!(same["alreadyExisted"], true, "{body}");
    assert_eq!(same["import"]["id"], identifier.as_str(), "{body}");

    // An account not open: the entry's place, no line, and the account.
    let other = begun("quickbooks-transactions").await;
    let travel = entry("2026-02-05", "Train", "20.00", "Expenses:Travel");
    let body = added(&other, 0, json!([lunch, travel])).await;
    assert_eq!(body["data"]["addToImport"], true, "{body}");
    let body = send_as(&node, ana, &finish, json!({ "id": other })).await;
    let refusal = &body["data"]["finishImport"];
    let place = json!([{ "place": 1, "line": null, "code": "ACCOUNT_NOT_OPEN" }]);
    assert_eq!(refusal["refused"], place, "{body}");
    let not_open = json!([{ "account": "Expenses:Travel", "openedOn": null,
        "firstDate": "2026-02-05" }]);
    assert_eq!(refusal["notOpen"], not_open, "{body}");

    // Approved: in the books, entered by who approves.
    let approve = "mutation($id: String!) { approveImport(id: $id) { batchId entered \
        refused { code } import { waiting approved skipped } } }";
    let body = send_as(&node, ana, approve, json!({ "id": identifier })).await;
    let approval = &body["data"]["approveImport"];
    assert_eq!(approval["entered"], 2, "{body}");
    assert_eq!(counts(&approval["import"]), json!([0, 2, 1]), "{body}");
    let batch = "query($id: String!) { transactionBatch(id: $id) { byName changeCount } }";
    let sent = json!({ "id": approval["batchId"] });
    let body = send_as(&node, ana, batch, sent).await;
    let entered = json!({ "byName": "Ana", "changeCount": 2 });
    assert_eq!(body["data"]["transactionBatch"], entered, "{body}");
    assert_eq!(food_and_travel(&node).await, json!(["37.50", null]));
}

/// 017 unit 4, the Posted list: `journalPage(fromBank: true)` and `journal`
/// with it give the entries from the bank, those with a bank feed's link,
/// in the journal's order and with the filter's total; on a server without
/// the company's bank connections too.
///
/// Bug-catch: IM-R64 (`fromBank` ignored).
#[tokio::test]
async fn the_posted_list_is_the_entries_from_the_bank() {
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in ["Assets:Bank", "Expenses:Food"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    for (date, narration, links) in [
        ("2026-02-01", "Lunch", json!([])),
        ("2026-02-02", "Fee", json!(["plaid-abc123"])),
        ("2026-02-03", "Card", json!(["invoice-7", "plaid-def456"])),
        ("2026-02-04", "Note", json!(["invoice-8"])),
    ] {
        let input = json!({ "date": date, "narration": narration, "links": links,
            "postings": [
                { "account": "Assets:Bank", "amount": { "number": "-5.00", "currency": "USD" } },
                { "account": "Expenses:Food" } ] });
        let body = send_as(&node, OPERATOR, append, json!({ "input": input })).await;
        assert!(body["errors"].is_null(), "{body}");
    }
    let query = "{ all: journalPage { total } \
        posted: journalPage(fromBank: true, newestFirst: true) { total entries { narration } } \
        journal(fromBank: true, to: \"2026-02-02\") { narration } }";
    let body = send_as(&node, OPERATOR, query, json!({})).await;
    let posted = json!({ "all": { "total": 4 },
        "posted": { "total": 2, "entries": [{ "narration": "Card" }, { "narration": "Fee" }] },
        "journal": [{ "narration": "Fee" }] });
    assert_eq!(body["data"], posted, "{body}");
}

/// 017 unit 6, an import at its limits, through the API. A file of one
/// entry more than an import holds is refused whole, `INVALID_INPUT`, and
/// leaves nothing in the list. A file with more lines that can't be read
/// than a refusal lists, and one with more entries that can't be entered,
/// each lists a hundred and says how many there are.
///
/// Bug-catch: IM-R131 (an import past its entries staged), IM-R132 (every
/// entry that can't be entered listed), IM-R133 (every line that can't be
/// read listed).
#[tokio::test]
async fn an_import_past_its_limits_is_refused_and_its_refusals_cut() {
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in ["Assets:Bank", "Expenses:Food"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let entries = |count: usize, line: &str| {
        let mut text = String::new();
        for index in 0..count {
            text.push_str(&format!(
                "2026-02-01 * \"Entry {index}\"\n{line}\n  Assets:Bank\n"
            ));
        }
        text
    };
    let one_too_many = entries(50_001, "  Expenses:Food  1 USD");
    let refused = imported(&node, OPERATOR, &one_too_many).await;
    assert_eq!(refused["import"], Value::Null, "{}", refused["refused"]);
    assert_eq!(refused["refused"][0]["code"], "INVALID_INPUT");
    assert_eq!(refused["refusedTotal"], 1);
    let body = send_as(&node, OPERATOR, "{ stagedImports { id } }", json!({})).await;
    assert_eq!(body["data"]["stagedImports"], json!([]), "{body}");

    let cut = |refused: &Value, code: &str| {
        let listed = refused["refused"].as_array().expect("refusals");
        assert_eq!(listed.len(), 100, "{code}");
        assert!(listed.iter().all(|refusal| refusal["code"] == code));
        assert_eq!(refused["refusedTotal"], 130, "{code}");
        assert_eq!(refused["import"], Value::Null, "{code}");
    };
    let unreadable = entries(130, "  Expenses:Food  twelve USD");
    cut(&imported(&node, OPERATOR, &unreadable).await, "PARSE_ERROR");
    let nowhere = entries(130, "  Expenses:Nowhere  1 USD");
    cut(
        &imported(&node, OPERATOR, &nowhere).await,
        "ACCOUNT_NOT_OPEN",
    );
}
