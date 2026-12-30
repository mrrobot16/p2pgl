//! Closing the books as a UI calls it
//! (`docs/build-log/023-closed-periods`).

use serde_json::{json, Value};

use super::cleared_tests::{entered, records, send_as, set, BANK};
use super::reconciliation_tests::{code, dated, open, reconcile, statuses};
use super::reconciliation_undo_tests::granted;
use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

/// The answer to a move: every field of it.
const MOVE: &str = "closingDate previous by byName at";

/// `setClosingDate` as `key`, `date` null to take it off: the whole answer.
pub(super) async fn close(node: &TestNode, key: &str, date: Option<&str>) -> Value {
    let query = format!("mutation($date: Date) {{ setClosingDate(date: $date) {{ {MOVE} }} }}");
    send_as(node, key, &query, json!({ "date": date })).await
}

/// The closing date and its history, as the setting reads them.
async fn setting(node: &TestNode, key: &str) -> Value {
    let query = format!("{{ closingDate closingDateHistory {{ {MOVE} }} }}");
    let body = send_as(node, key, &query, json!({})).await;
    assert!(body["errors"].is_null(), "{body}");
    body["data"].clone()
}

/// The moves of the closing date in the node's ledger file.
fn moves_in_file(node: &TestNode) -> Vec<String> {
    let path = node.directory.path().join("access.bean");
    let file = std::fs::read_to_string(path).expect("the ledger file");
    let records = file.split("\n\n");
    let moves = records.filter(|record| record.contains("event \"openledger-books-closed\""));
    moves.map(str::to_owned).collect()
}

/// A refused call's `closingDate`.
fn closing_date(body: &Value) -> &Value {
    &body["errors"][0]["extensions"]["closingDate"]
}

pub(super) const EDIT: &str = "mutation($txid: TxId!, $input: TransactionInput!) \
    { editTransaction(txid: $txid, input: $input) { txid } }";

/// 023 unit 1: an admin closes the books. A write key may not, and only an
/// admin's `me` lists the call. The move answers what it closed through,
/// that every period was open before, who and when; the setting reads the
/// same, and the file holds one record. The date sent again writes
/// nothing. Moved forward, then back, then taken off: the history lists
/// each, the latest first, with the date before it. A date after tomorrow,
/// by the server's clock in UTC, is refused; tomorrow is taken.
///
/// Bug-catch: CP-R3 (`setClosingDate` left off the admin list), CP-R4 (a
/// move written without who), CP-R5 (the date already in force written
/// again), CP-R6 (a date in the future taken).
#[tokio::test]
async fn an_admin_closes_the_books_and_the_setting_says_who_moved_it() {
    let node = node(true, None);
    let (admin, ana) = granted(&node, "Ana", "ADMIN").await;
    let (writer, _) = granted(&node, "Wes", "WRITE").await;
    let open_books = json!({ "closingDate": null, "closingDateHistory": [] });
    assert_eq!(setting(&node, &writer).await, open_books);

    let before = records(&node).await;
    let body = close(&node, &writer, Some("2026-11-30")).await;
    assert_eq!(code(&body), "FORBIDDEN", "{body}");
    assert_eq!(records(&node).await, before);
    let allowed = "{ me { allowedFields } }";
    for (key, may) in [(&admin, true), (&writer, false)] {
        let body = send_as(&node, key, allowed, json!({})).await;
        let fields = body["data"]["me"]["allowedFields"].as_array();
        let fields = fields.unwrap_or_else(|| panic!("{body}"));
        let listed = fields.iter().any(|field| field == "setClosingDate");
        assert_eq!(listed, may, "{body}");
    }

    let body = close(&node, &admin, Some("2026-11-30")).await;
    let made = &body["data"]["setClosingDate"];
    assert_eq!(made["closingDate"], "2026-11-30", "{body}");
    assert_eq!(made["previous"], Value::Null, "{body}");
    assert_eq!(made["by"], json!(ana), "{body}");
    assert_eq!(made["byName"], "Ana", "{body}");
    assert!(made["at"].is_string(), "{body}");
    let read = setting(&node, &writer).await;
    assert_eq!(read["closingDate"], "2026-11-30");
    assert_eq!(read["closingDateHistory"], json!([made.clone()]));
    let written = moves_in_file(&node);
    assert_eq!(written.len(), 1, "{written:?}");
    assert!(
        written[0].contains("closed-through: \"2026-11-30\""),
        "{written:?}"
    );
    assert!(
        written[0].contains(&format!("by: \"{ana}\"")),
        "{written:?}"
    );

    // The same date again: nothing written, the last move answered.
    let before = records(&node).await;
    let body = close(&node, &admin, Some("2026-11-30")).await;
    assert_eq!(&body["data"]["setClosingDate"], made, "{body}");
    assert_eq!(records(&node).await, before);

    // Forward with the operator key, back, then off.
    let body = close(&node, OPERATOR, Some("2026-12-15")).await;
    let forward = &body["data"]["setClosingDate"];
    assert_eq!(forward["previous"], "2026-11-30", "{body}");
    assert_eq!(forward["by"], Value::Null, "{body}");
    close(&node, &admin, Some("2026-10-31")).await;
    let body = close(&node, &admin, None).await;
    let off = &body["data"]["setClosingDate"];
    assert_eq!(off["closingDate"], Value::Null, "{body}");
    assert_eq!(off["previous"], "2026-10-31", "{body}");
    let read = setting(&node, &writer).await;
    assert_eq!(read["closingDate"], Value::Null);
    let history = read["closingDateHistory"].as_array().expect("a list");
    let dates: Vec<(&Value, &Value)> = history
        .iter()
        .map(|change| (&change["closingDate"], &change["previous"]))
        .collect();
    let (none, october, december, november) = (
        Value::Null,
        json!("2026-10-31"),
        json!("2026-12-15"),
        json!("2026-11-30"),
    );
    assert_eq!(
        dates,
        [
            (&none, &october),
            (&october, &december),
            (&december, &november),
            (&november, &none)
        ]
    );
    assert_eq!(moves_in_file(&node).len(), 4);

    // After tomorrow, by the server's clock in UTC: refused. Tomorrow: taken.
    let today = chrono::Utc::now().date_naive();
    let tomorrow = today.succ_opt().expect("a day");
    let after = tomorrow.succ_opt().expect("a day").to_string();
    let before = records(&node).await;
    let body = close(&node, &admin, Some(&after)).await;
    assert_eq!(code(&body), "CLOSING_DATE_IN_THE_FUTURE", "{body}");
    assert_eq!(records(&node).await, before);
    let tomorrow = tomorrow.to_string();
    let body = close(&node, &admin, Some(&tomorrow)).await;
    assert_eq!(
        body["data"]["setClosingDate"]["closingDate"],
        json!(tomorrow),
        "{body}"
    );
}

/// 023 unit 1: the books closed through November 30, every change dated
/// then is refused for every key, an admin's and the operator's too, with
/// the closing date and nothing written: a new entry, an edit of an
/// October entry, an edit that moves a December entry into November, a
/// void and a delete of an October entry, a restore of one deleted before
/// the close, and a batch of a void among changes it would make; each
/// item of a batch answers on its own. An edit of December within
/// December, and a new entry dated December 1, are taken. Cleared marks
/// and a reconciliation of November aren't held to it. Reopened through
/// October, November's entry is edited; closed again, it can't be.
///
/// Bug-catch: CP-R7 (a new version dated in a closed period taken), CP-R8
/// (a version taken away dated in a closed period, as a delete takes it),
/// CP-R9 (`PERIOD_CLOSED` without `closingDate`), CP-R10 (a batch's item
/// without it), CP-R11 (a delete's without it), CP-R12 (a void's without
/// it).
#[tokio::test]
async fn every_change_dated_in_a_closed_period_is_refused_for_every_key() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let (admin, _) = granted(&node, "Ana", "ADMIN").await;
    let (writer, _) = granted(&node, "Wes", "WRITE").await;
    let october = entered(&node, dated("2026-10-15", BANK, "Rent October", "-900.00")).await;
    let fees = entered(&node, dated("2026-10-20", BANK, "Fees", "-5.00")).await;
    let gone = entered(&node, dated("2026-10-25", BANK, "Gone", "-7.00")).await;
    let november = entered(&node, dated("2026-11-10", BANK, "Rent November", "-900.00")).await;
    let december = entered(&node, dated("2026-12-05", BANK, "Rent December", "-900.00")).await;
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) \
        { ok code closingDate } }";
    let body = send_as(
        &node,
        OPERATOR,
        delete,
        json!({ "items": [{ "txid": gone }] }),
    )
    .await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    let body = close(&node, &admin, Some("2026-11-30")).await;
    assert!(body["errors"].is_null(), "{body}");

    let before = records(&node).await;
    for key in [writer.as_str(), admin.as_str(), OPERATOR] {
        let input = dated("2026-11-15", BANK, "Late November", "-1.00");
        let body = send_as(
            &node,
            key,
            super::cleared_tests::APPEND,
            json!({ "input": input }),
        )
        .await;
        assert_eq!(code(&body), "PERIOD_CLOSED", "{body}");
        assert_eq!(closing_date(&body), "2026-11-30", "{body}");
    }
    let edits = [
        (
            &october,
            dated("2026-10-15", BANK, "Rent, October", "-900.00"),
        ),
        (
            &december,
            dated("2026-11-28", BANK, "Rent December", "-900.00"),
        ),
    ];
    for (entry, input) in edits {
        let body = send_as(
            &node,
            &admin,
            EDIT,
            json!({ "txid": entry, "input": input }),
        )
        .await;
        assert_eq!(code(&body), "PERIOD_CLOSED", "{body}");
        assert_eq!(closing_date(&body), "2026-11-30", "{body}");
    }
    let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) \
        { ok code closingDate } }";
    let refused = json!({ "ok": false, "code": "PERIOD_CLOSED", "closingDate": "2026-11-30" });
    let body = send_as(&node, &admin, void, json!({ "txids": [&fees] })).await;
    assert_eq!(body["data"]["voidTransactions"][0], refused, "{body}");
    let body = send_as(
        &node,
        &admin,
        delete,
        json!({ "items": [{ "txid": &fees }] }),
    )
    .await;
    assert_eq!(body["data"]["deleteTransactions"][0], refused, "{body}");
    let restore = "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) \
        { ok code closingDate } }";
    let body = send_as(&node, &admin, restore, json!({ "txids": [&gone] })).await;
    assert_eq!(body["data"]["restoreTransactions"][0], refused, "{body}");
    let batch = "mutation($changes: [TransactionChange!]!) { changeTransactions(changes: \
        $changes) { batch { id } refused { place code closingDate } } }";
    let changes = json!([{ "void": &december }, { "void": &fees }]);
    let body = send_as(&node, &admin, batch, json!({ "changes": changes })).await;
    let answered = &body["data"]["changeTransactions"];
    assert_eq!(answered["batch"], Value::Null, "{body}");
    let refused_at = json!([{ "place": 1, "code": "PERIOD_CLOSED", "closingDate": "2026-11-30" }]);
    assert_eq!(answered["refused"], refused_at, "{body}");
    assert_eq!(records(&node).await, before, "nothing written");

    // December within December, and a new entry of December 1: taken.
    let input = dated("2026-12-06", BANK, "Rent December", "-900.00");
    let body = send_as(
        &node,
        &writer,
        EDIT,
        json!({ "txid": &december, "input": input }),
    )
    .await;
    assert!(
        body["data"]["editTransaction"]["txid"].is_string(),
        "{body}"
    );
    let first = entered(&node, dated("2026-12-01", BANK, "December 1", "-2.00")).await;
    assert!(first.is_string());

    // Marks and a reconciliation of November: not held to it.
    let body = set(
        &node,
        &writer,
        &[(&october, 1, true), (&fees, 1, true), (&november, 1, true)],
    )
    .await;
    let marked = body["data"]["setCleared"].as_array().expect("answers");
    assert!(marked.iter().all(|line| line["ok"] == true), "{body}");
    let body = reconcile(&node, &writer, "2026-11-30", "-1805.00").await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 3, "{body}");
    assert_eq!(
        statuses(&node, &november).await,
        ["NOT_CLEARED", "RECONCILED"]
    );

    // Reopened through October: November's entry can be changed. Closed
    // again: no more.
    close(&node, &admin, Some("2026-10-31")).await;
    let input = dated("2026-11-10", BANK, "Rent, November", "-900.00");
    let body = send_as(
        &node,
        &admin,
        EDIT,
        json!({ "txid": &november, "input": input }),
    )
    .await;
    let edited = body["data"]["editTransaction"]["txid"].clone();
    assert!(edited.is_string(), "{body}");
    close(&node, &admin, Some("2026-11-30")).await;
    let input = dated("2026-11-10", BANK, "Rent for November", "-900.00");
    let body = send_as(
        &node,
        &admin,
        EDIT,
        json!({ "txid": &edited, "input": input }),
    )
    .await;
    assert_eq!(code(&body), "PERIOD_CLOSED", "{body}");
}

/// 023 unit 1: the books closed through November 30, an account opened or
/// closed then is refused with the closing date: `openAccount`, an
/// `openAccounts` item (an account, and an entry of one), an earlier open
/// with `openAccountEarlier`, and `closeAccount`. An account the books
/// have already answers as before, and one opened or closed in December is
/// taken.
///
/// Bug-catch: CP-R13 (an account opened in a closed period), CP-R14 (one
/// opened earlier into it), CP-R15 (one closed in it), CP-R16 (an
/// `openAccounts` item without `closingDate`), CP-R24 (an `openAccounts`
/// account opened in a closed period).
#[tokio::test]
async fn an_account_opened_or_closed_in_a_closed_period_is_refused() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let late = "mutation($name: String!, $date: Date!) { openAccount(name: $name, date: $date) }";
    let body = send_as(
        &node,
        OPERATOR,
        late,
        json!({ "name": "Assets:Till",
        "date": "2026-12-10" }),
    )
    .await;
    assert_eq!(body["data"]["openAccount"], true, "{body}");
    let body = close(&node, OPERATOR, Some("2026-11-30")).await;
    assert!(body["errors"].is_null(), "{body}");

    let before = records(&node).await;
    let body = send_as(
        &node,
        OPERATOR,
        late,
        json!({ "name": "Assets:Petty",
        "date": "2026-11-01" }),
    )
    .await;
    assert_eq!(code(&body), "PERIOD_CLOSED", "{body}");
    assert_eq!(closing_date(&body), "2026-11-30", "{body}");
    let body = send_as(
        &node,
        OPERATOR,
        late,
        json!({ "name": BANK, "date": "2026-11-01" }),
    )
    .await;
    assert_eq!(code(&body), "ACCOUNT_ALREADY_OPEN", "{body}");
    let earlier = "mutation($name: String!, $date: Date!) \
        { openAccountEarlier(name: $name, date: $date) }";
    let body = send_as(
        &node,
        OPERATOR,
        earlier,
        json!({ "name": "Assets:Till",
        "date": "2026-11-20" }),
    )
    .await;
    assert_eq!(code(&body), "PERIOD_CLOSED", "{body}");
    let close_account = "mutation($name: String!, $date: Date!) \
        { closeAccount(name: $name, date: $date) }";
    let body = send_as(
        &node,
        OPERATOR,
        close_account,
        json!({ "name": "Expenses:Rent",
        "date": "2026-11-30" }),
    )
    .await;
    assert_eq!(code(&body), "PERIOD_CLOSED", "{body}");
    let many = "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) \
        { opened refused { place entry code closingDate } } }";
    let accounts = json!([
        { "name": "Assets:Cash", "date": "2026-11-15" },
        { "name": "Assets:Card", "date": "2026-12-01",
            "entries": [dated("2026-11-20", "Assets:Card", "Opening", "10.00")] },
    ]);
    let body = send_as(&node, OPERATOR, many, json!({ "accounts": accounts })).await;
    let answered = &body["data"]["openAccounts"];
    assert_eq!(answered["opened"], json!([]), "{body}");
    let refused = json!([
        { "place": 0, "entry": null, "code": "PERIOD_CLOSED", "closingDate": "2026-11-30" },
        { "place": 1, "entry": 0, "code": "PERIOD_CLOSED", "closingDate": "2026-11-30" },
    ]);
    assert_eq!(answered["refused"], refused, "{body}");
    assert_eq!(records(&node).await, before, "nothing written");

    // In December: taken.
    let body = send_as(
        &node,
        OPERATOR,
        late,
        json!({ "name": "Assets:Petty",
        "date": "2026-12-01" }),
    )
    .await;
    assert_eq!(body["data"]["openAccount"], true, "{body}");
    let body = send_as(
        &node,
        OPERATOR,
        close_account,
        json!({ "name": "Assets:Petty",
        "date": "2026-12-02" }),
    )
    .await;
    assert_eq!(body["data"]["closeAccount"], true, "{body}");
}

/// Send `text` as a `.bean` import in one part and finish it: the answer.
async fn imported(node: &TestNode, text: &str) -> Value {
    let begin = "mutation { beginImport(name: \"old.bean\", source: \"bean\") }";
    let body = send_as(node, OPERATOR, begin, json!({})).await;
    let identifier = body["data"]["beginImport"].as_str();
    let identifier = identifier.unwrap_or_else(|| panic!("{body}")).to_owned();
    let add = "mutation($id: String!, $text: String!) \
        { addToImport(id: $id, part: 0, text: $text) }";
    let body = send_as(
        node,
        OPERATOR,
        add,
        json!({ "id": identifier, "text": text }),
    )
    .await;
    assert_eq!(body["data"]["addToImport"], true, "{body}");
    let finish = "mutation($id: String!) { finishImport(id: $id) { refusedTotal \
        refused { place code closingDate } import { id waiting } } }";
    send_as(node, OPERATOR, finish, json!({ "id": identifier })).await
}

const OLD_BOOKS: &str = "2025-01-01 open Assets:Bank USD\n\
    2025-01-01 open Expenses:Rent\n\
    \n\
    2026-11-03 * \"Rent\"\n\
    \x20 Expenses:Rent  900 USD\n\
    \x20 Assets:Bank\n\
    \n\
    2026-11-20 * \"Water\"\n\
    \x20 Expenses:Rent  30 USD\n\
    \x20 Assets:Bank\n\
    \n\
    2026-12-03 * \"Power\"\n\
    \x20 Expenses:Rent  40 USD\n\
    \x20 Assets:Bank\n";

/// 023 unit 1: an import with entries dated on or before the closing date
/// is refused whole when it is finished, each such entry `PERIOD_CLOSED`
/// with the date, and nothing staged. One finished before the books were
/// closed is refused whole at its approval, before its first part, saying
/// how many of what waits are dated then and the latest such date; with
/// the books reopened it is approved.
///
/// Bug-catch: CP-R17 (an approval that writes the parts before the closed
/// one), CP-R18 (a refused line of an import without `closingDate`).
#[tokio::test]
async fn an_import_into_a_closed_period_is_refused_whole() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let body = imported(&node, OLD_BOOKS).await;
    let finished = &body["data"]["finishImport"];
    let identifier = finished["import"]["id"].clone();
    assert_eq!(finished["import"]["waiting"], 3, "{body}");

    let body = close(&node, OPERATOR, Some("2026-11-30")).await;
    assert!(body["errors"].is_null(), "{body}");
    let refused = imported(&node, &OLD_BOOKS.replace("Power", "Light")).await;
    let refused = &refused["data"]["finishImport"];
    assert_eq!(refused["import"], Value::Null, "{refused}");
    assert_eq!(refused["refusedTotal"], 2, "{refused}");
    let lines = json!([
        { "place": 0, "code": "PERIOD_CLOSED", "closingDate": "2026-11-30" },
        { "place": 1, "code": "PERIOD_CLOSED", "closingDate": "2026-11-30" },
    ]);
    assert_eq!(refused["refused"], lines, "{refused}");

    let approve = "mutation($id: String!) { approveImport(id: $id) { refused { code } } }";
    let before = records(&node).await;
    let body = send_as(&node, OPERATOR, approve, json!({ "id": identifier })).await;
    assert_eq!(code(&body), "PERIOD_CLOSED", "{body}");
    let said = &body["errors"][0]["extensions"];
    assert_eq!(said["closingDate"], "2026-11-30", "{body}");
    assert_eq!(said["entries"], 2, "{body}");
    assert_eq!(said["latestDate"], "2026-11-20", "{body}");
    assert_eq!(records(&node).await, before, "nothing written");
    close(&node, OPERATOR, Some("2026-10-31")).await;
    let body = send_as(&node, OPERATOR, approve, json!({ "id": identifier })).await;
    assert_eq!(
        body["data"]["approveImport"]["refused"],
        json!([]),
        "{body}"
    );
}

/// 023 unit 1: the books closed through November 30, a statement's row of
/// November waits: booked, it is refused with the closing date and stays
/// in the inbox; matched to an entry of December, it is refused too, as
/// the row's own date is in the closed period. A row of December is booked.
///
/// Bug-catch: CP-R19 (a row matched whatever its own date), CP-R20 (a
/// row's refusal without `closingDate`).
#[tokio::test]
async fn a_bank_row_dated_in_a_closed_period_waits() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"november.csv\", rows: $rows) { added } }";
    let rows = json!([
        { "date": "2026-11-28", "amount": "-40.00", "currency": "USD", "description": "POWER" },
        { "date": "2026-12-02", "amount": "-12.00", "currency": "USD", "description": "TEA" },
    ]);
    let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 2, "{body}");
    let inbox = "{ bankInbox(ledgerAccount: \"Assets:Bank\") { total \
        transactions { transactionId date } } }";
    let body = send_as(&node, OPERATOR, inbox, json!({})).await;
    let waiting = body["data"]["bankInbox"]["transactions"]
        .as_array()
        .cloned();
    let waiting = waiting.unwrap_or_else(|| panic!("{body}"));
    let row_of = |date: &str| {
        let row = waiting.iter().find(|row| row["date"] == date);
        row.map(|row| row["transactionId"].clone()).expect("a row")
    };
    let (power, tea) = (row_of("2026-11-28"), row_of("2026-12-02"));
    let entry = entered(&node, dated("2026-12-01", BANK, "Power", "-40.00")).await;
    let body = close(&node, OPERATOR, Some("2026-11-30")).await;
    assert!(body["errors"].is_null(), "{body}");

    let classify = "mutation($items: [ClassifyInput!]!) { classifyBankTransactions(items: \
        $items) { ok code closingDate } }";
    let items = json!([{ "transactionId": power, "account": "Expenses:Rent" },
        { "transactionId": tea, "account": "Expenses:Rent" }]);
    let body = send_as(&node, OPERATOR, classify, json!({ "items": items })).await;
    let booked = &body["data"]["classifyBankTransactions"];
    let refused = json!({ "ok": false, "code": "PERIOD_CLOSED", "closingDate": "2026-11-30" });
    assert_eq!(booked[0], refused, "{body}");
    assert_eq!(booked[1]["ok"], true, "{body}");
    let matching = "mutation($items: [MatchInput!]!) { matchBankTransactions(items: $items) \
        { ok code closingDate } }";
    let items = json!([{ "transactionId": power, "txid": entry }]);
    let body = send_as(&node, OPERATOR, matching, json!({ "items": items })).await;
    assert_eq!(body["data"]["matchBankTransactions"][0], refused, "{body}");
    let body = send_as(&node, OPERATOR, inbox, json!({})).await;
    let left = &body["data"]["bankInbox"]["transactions"];
    assert_eq!(
        left,
        &json!([{ "transactionId": power, "date": "2026-11-28" }]),
        "{body}"
    );
}

/// 023 unit 1: a batch and a match made in November, before the books are
/// closed through November 30, can't be taken back after it: `undoBatch`
/// refuses the batch's change with the closing date, and
/// `unmatchBankTransactions` the row's, with nothing written. Reopened,
/// both are taken back.
///
/// Bug-catch: CP-R10 (an undo's item without `closingDate`, as a batch's),
/// CP-R22 (an unmatch's without it).
#[tokio::test]
async fn a_batch_or_a_match_of_a_closed_period_is_not_taken_back() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let fees = entered(&node, dated("2026-11-05", BANK, "Fees", "-5.00")).await;
    let batch = "mutation($changes: [TransactionChange!]!) { changeTransactions(changes: \
        $changes) { batch { id } } }";
    let body = send_as(
        &node,
        OPERATOR,
        batch,
        json!({ "changes": [{ "void": fees }] }),
    )
    .await;
    let made = body["data"]["changeTransactions"]["batch"]["id"].clone();
    assert!(made.is_string(), "{body}");
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"november.csv\", rows: $rows) { added } }";
    let rows = json!([
        { "date": "2026-11-28", "amount": "-40.00", "currency": "USD", "description": "POWER" },
    ]);
    let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");
    let inbox = "{ bankInbox(ledgerAccount: \"Assets:Bank\") { transactions { transactionId } } }";
    let body = send_as(&node, OPERATOR, inbox, json!({})).await;
    let row = body["data"]["bankInbox"]["transactions"][0]["transactionId"].clone();
    assert!(row.is_string(), "{body}");
    let power = entered(&node, dated("2026-11-28", BANK, "Power", "-40.00")).await;
    let matching = "mutation($items: [MatchInput!]!) { matchBankTransactions(items: $items) \
        { ok txid } }";
    let items = json!([{ "transactionId": row, "txid": power }]);
    let body = send_as(&node, OPERATOR, matching, json!({ "items": items })).await;
    let matched = &body["data"]["matchBankTransactions"][0];
    assert_eq!(matched["ok"], true, "{body}");
    let current = matched["txid"].clone();
    let body = close(&node, OPERATOR, Some("2026-11-30")).await;
    assert!(body["errors"].is_null(), "{body}");

    let undo = "mutation($batch: String!) { undoBatch(batchId: $batch) { batch { id } \
        refused { place code closingDate } } }";
    let unmatch = "mutation($items: [UnmatchInput!]!) { unmatchBankTransactions(items: \
        $items) { ok code closingDate } }";
    let unmatched = json!({ "items": [{ "txid": current, "transactionId": row }] });
    let before = records(&node).await;
    let body = send_as(&node, OPERATOR, undo, json!({ "batch": made })).await;
    let answered = &body["data"]["undoBatch"];
    assert_eq!(answered["batch"], Value::Null, "{body}");
    let refused_at =
        json!([{ "place": null, "code": "PERIOD_CLOSED", "closingDate": "2026-11-30" }]);
    assert_eq!(answered["refused"], refused_at, "{body}");
    let body = send_as(&node, OPERATOR, unmatch, unmatched.clone()).await;
    let refused = json!({ "ok": false, "code": "PERIOD_CLOSED", "closingDate": "2026-11-30" });
    assert_eq!(
        body["data"]["unmatchBankTransactions"][0], refused,
        "{body}"
    );
    assert_eq!(records(&node).await, before, "nothing written");

    close(&node, OPERATOR, None).await;
    let body = send_as(&node, OPERATOR, undo, json!({ "batch": made })).await;
    assert!(
        body["data"]["undoBatch"]["batch"]["id"].is_string(),
        "{body}"
    );
    let body = send_as(&node, OPERATOR, unmatch, unmatched).await;
    assert_eq!(
        body["data"]["unmatchBankTransactions"][0]["ok"], true,
        "{body}"
    );
}
