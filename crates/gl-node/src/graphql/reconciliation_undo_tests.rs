//! Undoing a reconciliation and setting one line back, as a UI calls them
//! (`docs/build-log/022-reconciliation-history-and-undo`).

use serde_json::{json, Value};

use super::cleared_tests::{entered, records, send_as, set, BANK};
use super::reconciliation_tests::{code, dated, listed, open, reconciliations_in_file, statuses};
use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

/// What a UI reads of a reconciliation: every field but the names, which
/// are read once each.
const FIELDS: &str = "id account statementDate endingBalance { number currency } lines \
    finishedAt finishedBy finishedByName beginningBalance { number currency } \
    payments { count total { number } } deposits { count total { number } } complete undone \
    undoneAt undoneBy undoneByName";

/// `reconcileAccount` for the bank account in dollars, as `key`: the whole
/// answer, every field of the reconciliation read.
async fn reconcile(node: &TestNode, key: &str, date: &str, ending: &str) -> Value {
    let query = format!(
        "mutation($date: Date!, $ending: Decimal!) {{ reconcileAccount(account: \"{BANK}\", \
         statementDate: $date, endingBalance: $ending) {{ {FIELDS} }} }}"
    );
    send_as(node, key, &query, json!({ "date": date, "ending": ending })).await
}

/// `undoReconciliation` as `key`: the whole answer.
pub(super) async fn undo(node: &TestNode, key: &str, identifier: &str, expected: &[&str]) -> Value {
    let query = format!(
        "mutation($id: String!, $expected: [String!]!) {{ undoReconciliation(id: $id, \
         expected: $expected) {{ {FIELDS} }} }}"
    );
    let variables = json!({ "id": identifier, "expected": expected });
    send_as(node, key, &query, variables).await
}

/// A key of `role` for a person named `name`: the key and their user id.
pub(super) async fn granted(node: &TestNode, name: &str, role: &str) -> (String, String) {
    let grant =
        format!("mutation {{ grantAccess(name: \"{name}\", role: {role}) {{ userId key }} }}");
    let body = send_as(node, OPERATOR, &grant, json!({})).await;
    let granted = &body["data"]["grantAccess"];
    let text = |key: &str| {
        granted[key]
            .as_str()
            .unwrap_or_else(|| panic!("{body}"))
            .to_owned()
    };
    (text("key"), text("userId"))
}

/// Where the bank account stands, as the reconcile screen asks: the last
/// statement's date and the beginning balance with how far it is off.
async fn standing(node: &TestNode) -> Value {
    let query = format!(
        "{{ reconciling(account: \"{BANK}\") {{ lastStatementDate \
         beginningBalance {{ number }} beginningBalanceOff {{ number }} }} }}"
    );
    let body = send_as(node, OPERATOR, &query, json!({})).await;
    body["data"]["reconciling"].clone()
}

/// The records of undos in the node's ledger file.
fn undos_in_file(node: &TestNode) -> Vec<String> {
    let path = node.directory.path().join("access.bean");
    let file = std::fs::read_to_string(path).expect("the ledger file");
    let records = file.split("\n\n");
    let undo = "event \"openledger-reconciliation-undone\"";
    let records = records.filter(|record| record.contains(undo));
    records.map(str::to_owned).collect()
}

/// 022 unit 1, the intent's own case: November and December are
/// reconciled, November by an admin and December by a bookkeeper with a
/// write key, and each answers what it said when finished. The
/// bookkeeper's undo is refused before anything runs, and `me` lists the
/// undo for the admin only. Undoing November takes December too: asked
/// with November alone it is refused, naming both; with an id it would
/// never take, refused too; with both, it is done, in one record, and
/// answers both, undone by the admin. Their four lines read `CLEARED`, as
/// ticked, the account has no last statement, and an undo of one undone,
/// or of an id nobody made, is refused. November is then finished again
/// with the same ticks, and a restart reads it all the same. Undone
/// again, asked with December too, as a screen shown before December was
/// undone would ask, it is done: an id undone meanwhile is passed over.
///
/// Bug-catch: RC-R48 (an undo's record not taken into which lines are
/// reconciled), RC-R49 (an undone statement still an account's last),
/// RC-R50 (an undo that takes the chosen reconciliation alone), RC-R51
/// (an undo that takes one more than it was told), RC-R52 (a write key
/// undoes), RC-R53 (a reconciliation's payments and deposits as finished
/// told apart by the wrong sign), RC-R54 (an undo that doesn't say who made
/// it), RC-R55 (an undo of one already undone written again), RC-R70 (an
/// expected id undone meanwhile refused), RC-R71 (an expected id an undo
/// would never take passed over).
#[tokio::test]
async fn an_admin_undoes_november_with_december_and_november_is_finished_again() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let (admin, ana) = granted(&node, "Ana", "ADMIN").await;
    let (writer, _) = granted(&node, "Wes", "WRITE").await;

    let deposit = entered(&node, dated("2025-11-03", BANK, "Sales", "2000.00")).await;
    let rent = entered(&node, dated("2025-11-10", BANK, "Cheque 101", "-900.00")).await;
    let second = entered(&node, dated("2025-12-05", BANK, "Cheque 102", "-75.00")).await;
    let third = entered(&node, dated("2025-12-20", BANK, "Cheque 103", "-12.00")).await;
    let body = set(&node, OPERATOR, &[(&deposit, 1, true), (&rent, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][1]["ok"], true, "{body}");
    let body = reconcile(&node, &admin, "2025-11-30", "1100.00").await;
    let november = body["data"]["reconcileAccount"].clone();
    let identifier = november["id"].as_str().unwrap_or_else(|| panic!("{body}"));
    let finished = november["finishedAt"].as_str().unwrap_or_default();
    assert!(finished.starts_with("20"), "{body}");
    let expected = json!({ "id": identifier, "account": BANK, "statementDate": "2025-11-30",
        "endingBalance": { "number": "1100.00", "currency": "USD" }, "lines": 2,
        "finishedAt": finished, "finishedBy": ana, "finishedByName": "Ana",
        "beginningBalance": { "number": "0.00", "currency": "USD" },
        "payments": { "count": 1, "total": { "number": "-900.00" } },
        "deposits": { "count": 1, "total": { "number": "2000.00" } },
        "complete": true, "undone": false, "undoneAt": null, "undoneBy": null,
        "undoneByName": null });
    assert_eq!(november, expected, "{body}");
    let november = identifier.to_owned();

    let body = set(&node, OPERATOR, &[(&second, 1, true), (&third, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][1]["ok"], true, "{body}");
    let body = reconcile(&node, &writer, "2025-12-31", "1013.00").await;
    let made = &body["data"]["reconcileAccount"];
    assert_eq!(made["beginningBalance"]["number"], "1100.00", "{body}");
    let december = made["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{body}"))
        .to_owned();

    // Only an admin undoes, and only an admin's `me` says so.
    let before = records(&node).await;
    let body = undo(&node, &writer, &november, &[&november, &december]).await;
    assert_eq!(code(&body), "FORBIDDEN", "{body}");
    assert_eq!(records(&node).await, before);
    let allowed = "{ me { allowedFields } }";
    for (key, may) in [(&admin, true), (&writer, false)] {
        let body = send_as(&node, key, allowed, json!({})).await;
        let fields = body["data"]["me"]["allowedFields"].as_array();
        let fields = fields.unwrap_or_else(|| panic!("{body}"));
        let listed = fields.iter().any(|field| field == "undoReconciliation");
        assert_eq!(listed, may, "{body}");
    }

    // November alone would leave December standing on nothing.
    let body = undo(&node, &admin, &november, &[&november]).await;
    assert_eq!(code(&body), "UNDO_TAKES_MORE", "{body}");
    let undoes = &body["errors"][0]["extensions"]["undoes"];
    assert_eq!(*undoes, json!([november, december]), "{body}");
    let body = undo(&node, &admin, &november, &[&november, &december, "ffff"]).await;
    assert_eq!(code(&body), "INVALID_INPUT", "{body}");
    assert_eq!(records(&node).await, before);

    let body = undo(&node, &admin, &november, &[&november, &december]).await;
    let answered = body["data"]["undoReconciliation"].as_array();
    let answered = answered.unwrap_or_else(|| panic!("{body}"));
    let identifiers: Vec<&Value> = answered.iter().map(|undone| &undone["id"]).collect();
    assert_eq!(identifiers, [&json!(november), &json!(december)], "{body}");
    for undone in answered {
        assert_eq!(undone["undone"], true, "{body}");
        assert_eq!(undone["undoneBy"], ana, "{body}");
        assert_eq!(undone["undoneByName"], "Ana", "{body}");
        let at = undone["undoneAt"].as_str().unwrap_or_default();
        assert!(at.starts_with("20"), "{body}");
    }
    assert_eq!(records(&node).await, before + 1);
    let written = undos_in_file(&node);
    assert_eq!(written.len(), 1, "{written:?}");
    let record = &written[0];
    let head = "event \"openledger-reconciliation-undone\" \"Assets:Bank USD, 2 reconciliations\"";
    assert!(record.contains(head), "{record}");
    assert!(record.contains(&format!("\n  by: \"{ana}\"")), "{record}");
    assert!(record.contains("\n  at: \"20"), "{record}");
    assert!(record.contains("\n  account: \"Assets:Bank\""), "{record}");
    assert!(record.contains("\n  currency: \"USD\""), "{record}");
    let named = format!("\n  undone: \"{november} {december}\"");
    assert!(record.contains(&named), "{record}");

    // As ticked: cleared, not reconciled, and no statement to start from.
    for entry in [&deposit, &rent, &second, &third] {
        assert_eq!(statuses(&node, entry).await, ["NOT_CLEARED", "CLEARED"]);
    }
    assert_eq!(listed(&node, &["RECONCILED"]).await, 0);
    assert_eq!(listed(&node, &["CLEARED"]).await, 4);
    let expected = json!({ "lastStatementDate": null, "beginningBalance": { "number": "0" },
        "beginningBalanceOff": null });
    assert_eq!(standing(&node).await, expected);
    let before = records(&node).await;
    let body = undo(&node, &admin, &december, &[&december]).await;
    assert_eq!(code(&body), "ALREADY_UNDONE", "{body}");
    let body = undo(&node, &admin, "nobody-made-this", &["nobody-made-this"]).await;
    assert_eq!(code(&body), "NO_SUCH_RECONCILIATION", "{body}");
    assert_eq!(records(&node).await, before);

    // November again, with the ticks it had.
    let body = reconcile(&node, &admin, "2025-11-30", "1100.00").await;
    let again = &body["data"]["reconcileAccount"];
    assert_eq!(again["lines"], 2, "{body}");
    assert_ne!(again["id"], json!(november), "{body}");
    let again = again["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{body}"))
        .to_owned();
    for entry in [&deposit, &rent] {
        assert_eq!(statuses(&node, entry).await, ["NOT_CLEARED", "RECONCILED"]);
    }
    assert_eq!(standing(&node).await["lastStatementDate"], "2025-11-30");

    // A restart reads the same.
    let path = node.directory.path().join("access.bean");
    let booted =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    let read_model = booted.read_model();
    let last = read_model.last_statement(BANK, "USD").expect("a statement");
    assert_eq!(last.reconciliation, again);
    for undone in [&november, &december] {
        assert!(read_model.statements().undone(undone).is_some(), "{undone}");
    }
    let reconciled = ledger::cleared_record::LineStatus::Reconciled;
    let cleared = ledger::cleared_record::LineStatus::Cleared;
    for (entry, status) in [(&rent, reconciled), (&third, cleared)] {
        let lines = read_model.cleared_lines(entry.as_str().expect("a txid"));
        assert_eq!(lines.get(1), Some(&status), "{entry}");
    }

    // Shown before December was undone, a screen asks with it too.
    let before = records(&node).await;
    let body = undo(&node, &admin, &again, &[&again, &december]).await;
    let answered = &body["data"]["undoReconciliation"];
    assert_eq!(answered.as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(answered[0]["id"], json!(again), "{body}");
    assert_eq!(records(&node).await, before + 1);
}

/// 022 unit 1: a bookkeeper with a write key sets one line of a finished
/// statement back, by unmarking it, as clicking the `R` blank in the
/// register does. It is then neither reconciled nor ticked, in one record
/// that sets it back and unmarks it; the reconciliation stands, and the
/// beginning balance is off by the line's amount. Ticked again, the line
/// goes on January's statement. A line a bank row is on, set back, still
/// reads `CLEARED`. A restart reads it all the same. Finished with the
/// node's operator key, the reconciliation names no user.
///
/// Bug-catch: RC-R56 (unmarking a reconciled line refused, or leaving it
/// reconciled), RC-R57 (a set-back that leaves the tick), RC-R59 (a line set
/// back never reconciled again), RC-R60 (a set-back of a bank's line
/// answering `NOT_CLEARED`), RC-R72 (the operator key shown as a user).
#[tokio::test]
async fn a_bookkeeper_sets_one_reconciled_line_back() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let (writer, _) = granted(&node, "Wes", "WRITE").await;
    let deposit = entered(&node, dated("2025-12-01", BANK, "Sales", "2000.00")).await;
    let rent = entered(&node, dated("2025-12-05", BANK, "Cheque 101", "-900.00")).await;
    let fee = entered(&node, dated("2025-12-10", BANK, "Cheque 102", "-75.00")).await;

    // The fee's line is a bank's: a row of the statement matched to it.
    let rows = json!([{ "date": "2025-12-11", "amount": "-75.00", "currency": "USD",
        "description": "CHECK 102" }]);
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"december.csv\", rows: $rows) { added } }";
    let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");
    let inbox = "{ bankInbox { transactions { transactionId } } }";
    let body = send_as(&node, OPERATOR, inbox, json!({})).await;
    let row = body["data"]["bankInbox"]["transactions"][0]["transactionId"].clone();
    let match_row = "mutation($items: [MatchInput!]!) { matchBankTransactions(items: $items) \
        { ok txid } }";
    let items = json!({ "items": [{ "transactionId": row, "txid": fee }] });
    let body = send_as(&node, OPERATOR, match_row, items).await;
    let fee = body["data"]["matchBankTransactions"][0]["txid"].clone();
    assert!(fee.is_string(), "{body}");

    let body = set(&node, OPERATOR, &[(&deposit, 1, true), (&rent, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][1]["ok"], true, "{body}");
    let body = reconcile(&node, OPERATOR, "2025-12-31", "1025.00").await;
    let made = &body["data"]["reconcileAccount"];
    assert_eq!(made["lines"], 3, "{body}");
    assert_eq!(made["finishedBy"], Value::Null, "{body}");
    assert_eq!(made["finishedByName"], Value::Null, "{body}");

    let before = records(&node).await;
    let body = set(&node, &writer, &[(&rent, 1, false)]).await;
    let set_back = json!({ "txid": rent, "line": 1, "ok": true, "cleared": "NOT_CLEARED",
        "code": null });
    assert_eq!(body["data"]["setCleared"][0], set_back, "{body}");
    assert_eq!(records(&node).await, before + 1);
    assert_eq!(statuses(&node, &rent).await, ["NOT_CLEARED", "NOT_CLEARED"]);
    assert_eq!(
        statuses(&node, &deposit).await,
        ["NOT_CLEARED", "RECONCILED"]
    );
    let path = node.directory.path().join("access.bean");
    let file = std::fs::read_to_string(&path).expect("the ledger file");
    let record = file
        .split("\n\n")
        .find(|record| record.contains("1 set back"));
    let record = record.unwrap_or_else(|| panic!("no set-back in {file}"));
    let name = format!("{}:1:-900:USD:Assets:Bank", rent.as_str().expect("a txid"));
    assert!(
        record.contains("\"0 marked, 1 unmarked, 1 set back\""),
        "{record}"
    );
    assert!(
        record.contains(&format!("\n  uncleared: \"{name}\"")),
        "{record}"
    );
    assert!(
        record.contains(&format!("\n  unreconciled: \"{name}\"")),
        "{record}"
    );

    // The statement stands, and begins 900 higher than it ended.
    let expected = json!({ "lastStatementDate": "2025-12-31",
        "beginningBalance": { "number": "1925.00" }, "beginningBalanceOff": { "number": "900.00" } });
    assert_eq!(standing(&node).await, expected);
    assert_eq!(reconciliations_in_file(&node).len(), 1);

    // The bank's line, set back, is the bank's still.
    let body = set(&node, &writer, &[(&fee, 1, false)]).await;
    let banked = json!({ "txid": fee, "line": 1, "ok": true, "cleared": "CLEARED",
        "code": null });
    assert_eq!(body["data"]["setCleared"][0], banked, "{body}");
    assert_eq!(statuses(&node, &fee).await[1], "CLEARED");

    // Ticked again, the rent and the fee go on January's statement.
    let body = set(&node, &writer, &[(&rent, 1, true)]).await;
    assert_eq!(
        body["data"]["setCleared"][0]["cleared"], "CLEARED",
        "{body}"
    );
    let body = reconcile(&node, &writer, "2026-01-31", "1025.00").await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 2, "{body}");
    for entry in [&rent, &fee, &deposit] {
        assert_eq!(statuses(&node, entry).await[1], "RECONCILED", "{entry}");
    }
    assert_eq!(
        standing(&node).await["beginningBalanceOff"]["number"],
        "0.00"
    );

    let booted =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    let lines = booted
        .read_model()
        .cleared_lines(rent.as_str().expect("a txid"));
    let reconciled = ledger::cleared_record::LineStatus::Reconciled;
    assert_eq!(lines.get(1), Some(&reconciled));
}

/// 022 unit 1: a reconciliation the operator types into the `.bean` with an
/// order far past the clock still gives way to a set-back written after
/// it: the set-back's order is past the reconciliation's, not only the
/// clock's.
///
/// Bug-catch: RC-R58 (a set-back's order not past the reconciliation's).
#[tokio::test]
async fn a_set_back_follows_a_reconciliation_typed_past_the_clock() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let rent = entered(&node, dated("2025-12-05", BANK, "Cheque 101", "-900.00")).await;
    let rent = rent.as_str().expect("a txid");
    let name = format!("{rent}:1:-900:USD:Assets:Bank");
    let path = node.directory.path().join("access.bean");
    let mut file = std::fs::read_to_string(&path).expect("the ledger file");
    file.push_str(&format!(
        "\n2025-12-31 event \"openledger-reconciled\" \"typed\"\n  mark-order: \
         \"9000000000\"\n  reconciliation: \"typed\"\n  account: \"Assets:Bank\"\n  \
         ending-balance: \"-900.00 USD\"\n  reconciled: \"{name}\"\n"
    ));
    std::fs::write(&path, file).expect("written");
    let mut booted =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    let reconciled = ledger::cleared_record::LineStatus::Reconciled;
    assert_eq!(
        booted.read_model().cleared_lines(rent).get(1),
        Some(&reconciled)
    );

    let nonce = ledger::access_record::ACCESS_RECORD_NONCE.to_owned();
    let fields = ledger::model::Metadata::from([(nonce, crate::access_list::new_record_nonce())]);
    let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 28).expect("a date");
    let names = [name];
    let written =
        booted.record_cleared_event_staged(date, &[], &names, &names, fields, |_, _, _| None);
    assert!(written.is_ok(), "{written:?}");
    let not_cleared = ledger::cleared_record::LineStatus::NotCleared;
    assert_eq!(
        booted.read_model().cleared_lines(rent).get(1),
        Some(&not_cleared)
    );
}
