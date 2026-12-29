//! Reconciliation history, as a UI's *History by account* and its report
//! call it (`docs/build-log/022-reconciliation-history-and-undo`, unit 2).

use serde_json::{json, Value};

use super::cleared_tests::{entered, send_as, set, BANK};
use super::reconciliation_tests::{dated, open, reconcile, RECONCILE};
use super::reconciliation_undo_tests::{granted, undo};
use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

const CARD: &str = "Liabilities:Card";

/// What *History by account* reads of each reconciliation.
const LISTED: &str = "id account statementDate undone finishedByName \
    changedSince { number currency } payments { count total { number } }";

/// `reconciliations` of `account`, as `key`: the list.
async fn history(node: &TestNode, key: &str, account: &str, currency: Option<&str>) -> Value {
    let query = format!(
        "query($account: String!, $currency: String) {{ reconciliations(account: $account, \
         currency: $currency) {{ {LISTED} }} }}"
    );
    let variables = json!({ "account": account, "currency": currency });
    let body = send_as(node, key, &query, variables).await;
    assert!(body["errors"].is_null(), "{body}");
    body["data"]["reconciliations"].clone()
}

/// The ids in a list of reconciliations, with whether each is undone.
fn identifiers(listed: &Value) -> Vec<(String, bool)> {
    let listed = listed.as_array().unwrap_or_else(|| panic!("{listed}"));
    let identifier = |one: &Value| one["id"].as_str().unwrap_or_default().to_owned();
    let undone = |one: &Value| one["undone"].as_bool().unwrap_or_default();
    listed
        .iter()
        .map(|one| (identifier(one), undone(one)))
        .collect()
}

/// The report's reconciliation, a page of its lines and every change, as
/// `key`: the report.
async fn report(node: &TestNode, key: &str, identifier: &str, limit: i32, offset: i32) -> Value {
    let query = "query($id: String!, $limit: Int!, $offset: Int!) { reconciliation(id: $id) { \
        reconciliation { id undone changedSince { number } } \
        lines(limit: $limit, offset: $offset) { total rows { entryId txid line held date payee \
        narration metadata { key value } amount { number currency } cleared } } \
        changes { total rows { kind entryId txid line amount { number currency } enteredBy \
        enteredByName at } } } }";
    let variables = json!({ "id": identifier, "limit": limit, "offset": offset });
    let body = send_as(node, key, query, variables).await;
    assert!(body["errors"].is_null(), "{body}");
    body["data"]["reconciliation"].clone()
}

/// A report's changes, each as `(kind, entry, txid, line, amount, by)`,
/// with its time checked to be one.
fn changes(report: &Value) -> Vec<(String, Value, Value, Value, String, Value)> {
    let rows = report["changes"]["rows"].as_array();
    let rows = rows.unwrap_or_else(|| panic!("{report}"));
    assert_eq!(report["changes"]["total"], rows.len(), "{report}");
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    rows.iter()
        .map(|row| {
            assert!(text(&row["at"]).starts_with("20"), "{row}");
            assert_eq!(row["amount"]["currency"], "USD", "{row}");
            let by = row["enteredBy"].clone();
            (
                text(&row["kind"]),
                row["entryId"].clone(),
                row["txid"].clone(),
                row["line"].clone(),
                text(&row["amount"]["number"]),
                by,
            )
        })
        .collect()
}

/// An entry's id, as text.
fn text(entry: &Value) -> &str {
    entry.as_str().unwrap_or_else(|| panic!("{entry}"))
}

/// 022 unit 2, the intent's history: November and December are reconciled,
/// and a card in December. A read key lists the bank's, the latest first,
/// and December's report shows each line as entered, with nothing changed
/// since. Then one line is set back, one edited away (and back, and away
/// again), one edited and deleted, one edited away by one person and
/// deleted by another (an edit, by who edited), and November's deposit
/// voided: each
/// report lists what changed, who and when, and `changedSince` adds them
/// up to what the account's beginning balance is off by. January finishes
/// the line set back, and its report lists no change. Undoing November
/// with every later one, and finishing November again, lists all four, the
/// undone ones marked, and the old November's line reconciled again by
/// the new one, finished by someone else. `lastStatements` says each
/// account's last, and a page of lines is the one asked for.
///
/// Bug-catch: RC-R73 (a line not found in its entry's current version),
/// RC-R74 (a set-back reported on a reconciliation made after it), RC-R75
/// (a deleted entry's line read as edited), RC-R76 (a voided entry's line
/// read as edited), RC-R77 (who took a line away read from the first
/// change, not the latest), RC-R78 (a deleted entry shown as first
/// entered), RC-R79 (a line reported reconciled again by its own
/// reconciliation), RC-R80 (a change moving the next beginning balance by
/// the line's amount, not less it), RC-R81 (a line reconciled again moving
/// it), RC-R82 (an account's reconciliations listed as they arrived),
/// RC-R83 (a line's status not what it is now), RC-R84 (a page of lines
/// from the first, whatever the offset), RC-R85 (a set-back saying no one
/// made it), RC-R87 (every account's last statement by account the
/// wrong way), RC-R89 (a change read from what the entry is now, not
/// from the change that took the line away), RC-R90 (amounts written as a
/// line's name writes them), RC-R92 (a line reconciled again said to be
/// by who finished this reconciliation).
#[tokio::test]
async fn history_lists_each_reconciliation_and_what_changed_since() {
    let node = node(true, None);
    open(&node, &[BANK, CARD, "Expenses:Rent"]).await;
    let (admin, ana) = granted(&node, "Ana", "ADMIN").await;
    let (writer, wes) = granted(&node, "Wes", "WRITE").await;
    let (reader, _) = granted(&node, "Rae", "READ").await;

    let deposit = entered(&node, dated("2025-11-03", BANK, "Sales", "2000.00")).await;
    let rent = entered(&node, dated("2025-11-10", BANK, "Cheque 101", "-900.00")).await;
    let second = entered(&node, dated("2025-12-05", BANK, "Cheque 102", "-75.00")).await;
    let third = entered(&node, dated("2025-12-20", BANK, "Cheque 103", "-12.00")).await;
    let fourth = entered(&node, dated("2025-12-22", BANK, "Cheque 104", "-30.00")).await;
    let fifth = entered(&node, dated("2025-12-23", BANK, "Cheque 105", "-5.00")).await;
    let card = entered(&node, dated("2025-12-01", CARD, "Supplies", "-50.00")).await;
    let body = set(&node, OPERATOR, &[(&deposit, 1, true), (&rent, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][1]["ok"], true, "{body}");
    let body = reconcile(&node, &admin, "2025-11-30", "1100.00").await;
    let november = body["data"]["reconcileAccount"]["id"].clone();
    let november = text(&november).to_owned();
    let lines = [
        (&second, 1, true),
        (&third, 1, true),
        (&fourth, 1, true),
        (&fifth, 1, true),
        (&card, 1, true),
    ];
    let body = set(&node, OPERATOR, &lines).await;
    assert_eq!(body["data"]["setCleared"][4]["ok"], true, "{body}");
    let body = reconcile(&node, &writer, "2025-12-31", "978.00").await;
    let december = body["data"]["reconcileAccount"]["id"].clone();
    let december = text(&december).to_owned();
    let sent = json!({ "account": CARD, "date": "2025-12-31", "ending": "-50.00" });
    let body = send_as(&node, OPERATOR, RECONCILE, sent).await;
    let card_statement = body["data"]["reconcileAccount"]["id"].clone();
    let card_statement = text(&card_statement).to_owned();

    // A read key reads the bank's history, the latest first.
    let listed = history(&node, &reader, BANK, None).await;
    let expected = json!([
        { "id": december, "account": BANK, "statementDate": "2025-12-31", "undone": false,
          "finishedByName": "Wes", "changedSince": { "number": "0.00", "currency": "USD" },
          "payments": { "count": 4, "total": { "number": "-122.00" } } },
        { "id": november, "account": BANK, "statementDate": "2025-11-30", "undone": false,
          "finishedByName": "Ana", "changedSince": { "number": "0.00", "currency": "USD" },
          "payments": { "count": 1, "total": { "number": "-900.00" } } }]);
    assert_eq!(listed, expected);
    assert_eq!(history(&node, &reader, BANK, Some("EUR")).await, json!([]));
    assert_eq!(
        history(&node, &reader, "Assets:Nothing", None).await,
        json!([])
    );

    // December's report, as entered: each line, and nothing changed.
    let shown = report(&node, &reader, &december, 1000, 0).await;
    let rows = shown["lines"]["rows"].as_array().expect("rows");
    assert_eq!(shown["lines"]["total"], 4, "{shown}");
    let first = &rows[0];
    assert_eq!(first["entryId"], second, "{shown}");
    assert_eq!(first["txid"], second, "{shown}");
    assert_eq!(first["line"], 1, "{shown}");
    assert_eq!(first["held"], true, "{shown}");
    assert_eq!(first["date"], "2025-12-05", "{shown}");
    assert_eq!(first["narration"], "Cheque 102", "{shown}");
    assert!(first["metadata"].is_array(), "{shown}");
    assert_eq!(
        first["amount"],
        json!({ "number": "-75.00", "currency": "USD" })
    );
    assert_eq!(first["cleared"], "RECONCILED", "{shown}");
    let entries: Vec<&Value> = rows.iter().map(|row| &row["entryId"]).collect();
    assert_eq!(entries, [&second, &third, &fourth, &fifth], "{shown}");
    assert_eq!(shown["changes"]["total"], 0, "{shown}");
    // A page is the one asked for.
    let page = report(&node, &reader, &december, 1, 1).await;
    let rows = page["lines"]["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 1, "{page}");
    assert_eq!(rows[0]["entryId"], third, "{page}");
    assert_eq!(page["lines"]["total"], 4, "{page}");

    // Changes: one set back, one edited away and back and away again, one
    // edited and deleted, and November's deposit voided.
    let body = set(&node, &writer, &[(&second, 1, false)]).await;
    assert_eq!(
        body["data"]["setCleared"][0]["cleared"], "NOT_CLEARED",
        "{body}"
    );
    let edit = "mutation($txid: TxId!, $input: TransactionInput!) \
        { editTransaction(txid: $txid, input: $input) { txid } }";
    let edited = async |key: &str, from: &Value, date: &str, narration: &str, number: &str| {
        let input = dated(date, BANK, narration, number);
        let variables = json!({ "txid": from, "input": input });
        let body = send_as(&node, key, edit, variables).await;
        let made = body["data"]["editTransaction"]["txid"].clone();
        assert!(made.is_string(), "{body}");
        made
    };
    let dearer = edited(&writer, &third, "2025-12-20", "Cheque 103", "-13.00").await;
    let back = edited(&admin, &dearer, "2025-12-20", "Cheque 103", "-12.00").await;
    let dearer = edited(&admin, &back, "2025-12-20", "Cheque 103", "-14.00").await;
    let late = edited(&admin, &fourth, "2025-12-22", "Cheque 104, late", "-30.00").await;
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) { ok } }";
    let body = send_as(
        &node,
        &admin,
        delete,
        json!({ "items": [{ "txid": late }] }),
    )
    .await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    // Wes edits a line away, and Ana deletes the entry: Wes took it away.
    let cheaper = edited(&writer, &fifth, "2025-12-23", "Cheque 105", "-6.00").await;
    let items = json!({ "items": [{ "txid": cheaper }] });
    let body = send_as(&node, &admin, delete, items).await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok currentTxid } }";
    let body = send_as(&node, OPERATOR, void, json!({ "txids": [deposit] })).await;
    let voided = body["data"]["voidTransactions"][0]["currentTxid"].clone();
    assert!(voided.is_string(), "{body}");

    let shown = report(&node, &reader, &december, 1000, 0).await;
    let expected = vec![
        (
            "SET_BACK".to_owned(),
            second.clone(),
            second.clone(),
            json!(1),
            "75.00".to_owned(),
            json!(wes),
        ),
        (
            "EDITED".to_owned(),
            third.clone(),
            dearer.clone(),
            Value::Null,
            "12.00".to_owned(),
            json!(ana),
        ),
        (
            "DELETED".to_owned(),
            fourth.clone(),
            Value::Null,
            Value::Null,
            "30.00".to_owned(),
            json!(ana),
        ),
        (
            "EDITED".to_owned(),
            fifth.clone(),
            Value::Null,
            Value::Null,
            "5.00".to_owned(),
            json!(wes),
        ),
    ];
    assert_eq!(changes(&shown), expected, "{shown}");
    let names = shown["changes"]["rows"].as_array().expect("rows");
    assert_eq!(names[0]["enteredByName"], "Wes", "{shown}");
    assert_eq!(shown["reconciliation"]["changedSince"]["number"], "122.00");
    let rows = shown["lines"]["rows"].as_array().expect("rows");
    assert_eq!(rows[0]["cleared"], "NOT_CLEARED", "{shown}");
    assert_eq!(rows[1]["txid"], dearer, "{shown}");
    assert_eq!(rows[1]["line"], Value::Null, "{shown}");
    assert_eq!(rows[1]["amount"]["number"], "-12.00", "{shown}");
    let deleted = json!({ "entryId": fourth, "txid": null, "line": null, "held": true,
        "date": "2025-12-22", "narration": "Cheque 104, late", "cleared": "NOT_CLEARED" });
    for (key, value) in deleted.as_object().expect("an object") {
        assert_eq!(rows[2][key], *value, "{key}: {shown}");
    }
    assert_eq!(rows[3]["narration"], "Cheque 105", "{shown}");
    assert_eq!(rows[3]["txid"], Value::Null, "{shown}");
    let shown = report(&node, &reader, &november, 1000, 0).await;
    let expected = vec![(
        "VOIDED".to_owned(),
        deposit.clone(),
        voided.clone(),
        Value::Null,
        "-2000.00".to_owned(),
        Value::Null,
    )];
    assert_eq!(changes(&shown), expected, "{shown}");
    // The changes add up to what the beginning balance is off by.
    let query = format!(
        "{{ reconciling(account: \"{BANK}\") {{ beginningBalanceOff {{ number }} \
         lastReconciliation {{ id changedSince {{ number }} }} }} }}"
    );
    let body = send_as(&node, &reader, &query, json!({})).await;
    let standing = &body["data"]["reconciling"];
    assert_eq!(
        standing["beginningBalanceOff"]["number"], "-1878.00",
        "{body}"
    );
    let last = json!({ "id": december, "changedSince": { "number": "122.00" } });
    assert_eq!(standing["lastReconciliation"], last, "{body}");

    // January finishes the line set back: nothing changed of it since.
    let body = set(&node, &writer, &[(&second, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][0]["ok"], true, "{body}");
    let body = reconcile(&node, &writer, "2026-01-31", "-975.00").await;
    let january = body["data"]["reconcileAccount"]["id"].clone();
    let january = text(&january).to_owned();
    let shown = report(&node, &reader, &january, 1000, 0).await;
    assert_eq!(shown["lines"]["total"], 1, "{shown}");
    assert_eq!(
        shown["lines"]["rows"][0]["cleared"], "RECONCILED",
        "{shown}"
    );
    assert_eq!(shown["changes"]["total"], 0, "{shown}");
    let shown = report(&node, &reader, &december, 1000, 0).await;
    assert_eq!(changes(&shown)[0].0, "SET_BACK", "{shown}");

    // November undone with every later one, and finished again.
    let taken = [november.as_str(), december.as_str(), january.as_str()];
    let body = undo(&node, &admin, &november, &taken).await;
    assert!(body["data"]["undoReconciliation"].is_array(), "{body}");
    let body = reconcile(&node, &writer, "2025-11-30", "-900.00").await;
    let again = body["data"]["reconcileAccount"]["id"].clone();
    let again = text(&again).to_owned();
    let listed = identifiers(&history(&node, &reader, BANK, Some("USD")).await);
    let expected = [
        (january.clone(), true),
        (december.clone(), true),
        (again.clone(), false),
        (november.clone(), true),
    ];
    assert_eq!(listed, expected);
    let shown = report(&node, &reader, &november, 1000, 0).await;
    assert_eq!(shown["reconciliation"]["undone"], true, "{shown}");
    let expected = vec![
        (
            "VOIDED".to_owned(),
            deposit.clone(),
            voided,
            Value::Null,
            "-2000.00".to_owned(),
            Value::Null,
        ),
        (
            "RECONCILED_AGAIN".to_owned(),
            rent.clone(),
            rent.clone(),
            json!(1),
            "0.00".to_owned(),
            json!(wes),
        ),
    ];
    assert_eq!(changes(&shown), expected, "{shown}");
    assert_eq!(
        shown["reconciliation"]["changedSince"]["number"],
        "-2000.00"
    );

    // Each account's last: the bank's November again, and the card's.
    let query = "{ lastStatements { id account } }";
    let body = send_as(&node, &reader, query, json!({})).await;
    let expected = json!([{ "id": again, "account": BANK },
        { "id": card_statement, "account": CARD }]);
    assert_eq!(body["data"]["lastStatements"], expected, "{body}");
    let body = send_as(
        &node,
        &reader,
        "{ reconciliation(id: \"nobody\") { lines { total } } }",
        json!({}),
    )
    .await;
    assert_eq!(body["data"]["reconciliation"], Value::Null, "{body}");
}

/// 022 unit 2: a reconciliation typed into the `.bean` names a line of an
/// entry this server doesn't hold, beside one it does. The line not held
/// says its amount alone, with no entry, no version shown and no change,
/// and comes after the held one, though its name sorts first. A third
/// line's entry was deleted, and the delete typed without its time: the
/// change says no time, not an empty one.
///
/// Bug-catch: RC-R91 (a line of an entry not held listed first), RC-R93
/// (a change written without its time read as at an empty one).
#[tokio::test]
async fn a_line_of_an_entry_not_held_comes_last_with_its_amount_alone() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let rent = entered(&node, dated("2025-12-05", BANK, "Cheque 101", "-900.00")).await;
    let rent = text(&rent);
    let held = format!("{rent}:1:-900:USD:Assets:Bank");
    let unheld = "0000:1:-75:USD:Assets:Bank";
    let fee = entered(&node, dated("2025-12-06", BANK, "Fee", "-5.00")).await;
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) { ok } }";
    let body = send_as(
        &node,
        OPERATOR,
        delete,
        json!({ "items": [{ "txid": fee }] }),
    )
    .await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    let deleted = format!("{}:1:-5:USD:Assets:Bank", text(&fee));
    let path = node.directory.path().join("access.bean");
    let file = std::fs::read_to_string(&path).expect("the ledger file");
    let lines = file
        .lines()
        .filter(|line| !line.trim_start().starts_with("corrected-at:"));
    let mut file: String = lines.map(|line| format!("{line}\n")).collect();
    file.push_str(&format!(
        "\n2025-12-31 event \"openledger-reconciled\" \"typed\"\n  reconciliation: \
         \"typed\"\n  account: \"Assets:Bank\"\n  ending-balance: \"-975.00 USD\"\n  \
         reconciled: \"{held} {unheld} {deleted}\"\n"
    ));
    std::fs::write(&path, file).expect("written");
    let booted =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    let read_model = booted.read_model();
    let statement = read_model.statements().held("typed").expect("held");
    let lines = read_model.reconciliation_report(statement);
    let names: Vec<&str> = lines.iter().map(|line| line.name).collect();
    assert_eq!(names, [held.as_str(), deleted.as_str(), unheld]);
    let change = lines[1].change.as_ref().expect("a change");
    assert_eq!(
        change.kind,
        ledger::reconciliation_report::LineChangeKind::Deleted
    );
    assert_eq!(change.at, None);
    let not_held = &lines[2];
    assert!(!not_held.held);
    assert!(not_held.shown.is_none() && not_held.current.is_none());
    assert_eq!(not_held.change, None);
    assert_eq!(not_held.number, rust_decimal::Decimal::from(-75));
    assert!(lines[0].held && lines[0].change.is_none());
}
