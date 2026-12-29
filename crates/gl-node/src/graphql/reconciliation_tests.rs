//! Reconciling an account as a UI calls it
//! (`docs/build-log/020-reconcile-an-account`).

use serde_json::{json, Value};

use super::cleared_tests::{entered, records, send_as, set, BANK};
use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

pub(super) const RECONCILE: &str = "mutation($account: String!, $currency: String, $date: Date!, \
    $ending: Decimal!, $leaveOut: [StatementLine!]) { reconcileAccount(account: $account, \
    currency: $currency, statementDate: $date, endingBalance: $ending, leaveOut: $leaveOut) \
    { id account statementDate endingBalance { number currency } lines } }";

pub(super) const SHOWN: &str =
    "query($txid: TxId!) { transaction(txid: $txid) { postings { cleared } } }";

/// Open `accounts` from the start of 2025.
pub(super) async fn open(node: &TestNode, accounts: &[&str]) {
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2025-01-01\") }";
    for account in accounts {
        let body = send_as(node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
}

/// An entry dated `date` that moves `number` into `account` (out of it when
/// negative), as `TransactionInput`.
pub(super) fn dated(date: &str, account: &str, narration: &str, number: &str) -> Value {
    let other = match number.strip_prefix('-') {
        Some(number) => number.to_owned(),
        None => format!("-{number}"),
    };
    json!({ "date": date, "narration": narration, "postings": [
        { "account": "Expenses:Rent", "amount": { "number": other, "currency": "USD" } },
        { "account": account, "amount": { "number": number, "currency": "USD" } } ] })
}

/// `reconcileAccount` for the bank account in dollars, as `key`: the whole
/// answer.
pub(super) async fn reconcile(node: &TestNode, key: &str, date: &str, ending: &str) -> Value {
    let sent = json!({ "account": BANK, "date": date, "ending": ending });
    send_as(node, key, RECONCILE, sent).await
}

/// The code a refused call answers.
pub(super) fn code(body: &Value) -> &Value {
    &body["errors"][0]["extensions"]["code"]
}

/// What each line of `entry` is, as `transaction(txid:)` says.
pub(super) async fn statuses(node: &TestNode, entry: &Value) -> Vec<String> {
    let body = send_as(node, OPERATOR, SHOWN, json!({ "txid": entry })).await;
    let lines = body["data"]["transaction"]["postings"].as_array();
    let lines = lines.unwrap_or_else(|| panic!("{body}"));
    let statuses = lines.iter().filter_map(|line| line["cleared"].as_str());
    statuses.map(str::to_owned).collect()
}

/// The bank account's register rows of `wanted` statuses: how many.
pub(super) async fn listed(node: &TestNode, wanted: &[&str]) -> Value {
    let query = "query($cleared: [ClearedStatus!]) { registerPage(account: \"Assets:Bank\", \
        cleared: $cleared, limit: 1000) { total rows { cleared } } }";
    let body = send_as(node, OPERATOR, query, json!({ "cleared": wanted })).await;
    let page = &body["data"]["registerPage"];
    let rows = page["rows"].as_array().unwrap_or_else(|| panic!("{body}"));
    let wanted = |row: &Value| wanted.iter().any(|status| row["cleared"] == *status);
    assert!(rows.iter().all(wanted), "{body}");
    page["total"].clone()
}

/// The records of reconciliations in the node's ledger file.
pub(super) fn reconciliations_in_file(node: &TestNode) -> Vec<String> {
    let path = node.directory.path().join("access.bean");
    let file = std::fs::read_to_string(path).expect("the ledger file");
    let records = file.split("\n\n");
    let records = records.filter(|record| record.contains("event \"openledger-reconciled\""));
    records.map(str::to_owned).collect()
}

/// 020 unit 1, the intent's own case: a bookkeeper reconciles the chequing
/// account to December's statement. With three of four lines ticked the
/// call is refused with the fourth line's amount as the difference, and
/// nothing is written; with the fourth ticked it is done, in one record
/// that says the account, the statement and who made it. The four lines
/// read `RECONCILED` on their entries and in the register, which lists them
/// by that status; their entries keep their txids. `setCleared` marking
/// such a line answers `ok` with nothing written (022). A statement not dated after
/// December's is refused. January's statement then begins where December's
/// ended: its one line and December's four come to its ending balance. A
/// read key reconciles nothing, and a restart reads it all again.
///
/// Bug-catch: RC-R7 (a statement finished whatever its lines come to),
/// RC-R8 (a statement dated on or before the last one taken), RC-R9 (a
/// reconciliation's record not taken into what the node reads), RC-R10
/// (`setCleared` marking a reconciled line sets it back), RC-R11 (a reconciled
/// line shown as cleared), RC-R12 (a reconciliation's record that doesn't
/// say who made it), RC-R13 (the lines reconciled before left out of what
/// the next statement comes to), RC-R27 (an account's last statement not
/// kept).
#[tokio::test]
async fn a_bookkeeper_reconciles_december_and_then_january() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let grant = "mutation { grantAccess(name: \"Rea\", role: READ) { key } }";
    let body = send_as(&node, OPERATOR, grant, json!({})).await;
    let reader = body["data"]["grantAccess"]["key"].as_str();
    let reader = reader.unwrap_or_else(|| panic!("{body}")).to_owned();

    let deposit = entered(&node, dated("2025-12-01", BANK, "Sales", "2000.00")).await;
    let first = entered(&node, dated("2025-12-05", BANK, "Cheque 101", "-900.00")).await;
    let second = entered(&node, dated("2025-12-12", BANK, "Cheque 102", "-75.00")).await;
    let third = entered(&node, dated("2025-12-20", BANK, "Cheque 103", "-12.00")).await;
    let later = entered(&node, dated("2026-01-10", BANK, "Cheque 104", "-100.00")).await;
    let ticked = [(&deposit, 1, true), (&first, 1, true), (&second, 1, true)];
    let body = set(&node, OPERATOR, &ticked).await;
    assert_eq!(body["data"]["setCleared"][2]["ok"], true, "{body}");

    // Three of four: 2000 - 900 - 75 is 1025, and the statement says 1013.
    let before = records(&node).await;
    let body = reconcile(&node, OPERATOR, "2025-12-31", "1013.00").await;
    assert_eq!(code(&body), "DIFFERENCE_NOT_ZERO", "{body}");
    let difference = &body["errors"][0]["extensions"]["difference"];
    assert_eq!(difference, "-12.00", "{body}");
    assert_eq!(records(&node).await, before);
    let body = reconcile(&node, &reader, "2025-12-31", "1025.00").await;
    assert_eq!(code(&body), "FORBIDDEN", "{body}");
    assert_eq!(records(&node).await, before);

    let body = set(&node, OPERATOR, &[(&third, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][0]["ok"], true, "{body}");
    let before = records(&node).await;
    let body = reconcile(&node, OPERATOR, "2025-12-31", "1013.00").await;
    let made = &body["data"]["reconcileAccount"];
    let identifier = made["id"].as_str().unwrap_or_else(|| panic!("{body}"));
    let expected = json!({ "id": identifier, "account": BANK, "statementDate": "2025-12-31",
        "endingBalance": { "number": "1013.00", "currency": "USD" }, "lines": 4 });
    assert_eq!(*made, expected, "{body}");
    assert_eq!(records(&node).await, before + 1);
    let written = reconciliations_in_file(&node);
    assert_eq!(written.len(), 1, "{written:?}");
    let record = &written[0];
    let head = "2025-12-31 event \"openledger-reconciled\" \"Assets:Bank 1013.00 USD, 4 lines\"";
    assert!(record.contains(head), "{record}");
    assert!(record.contains("\n  by: \"operator\""), "{record}");
    assert!(record.contains("\n  at: \"20"), "{record}");
    assert!(record.contains("\n  mark-order: \""), "{record}");
    assert!(record.contains("\n  part: \"1 of 1\""), "{record}");
    assert!(record.contains("\n  account: \"Assets:Bank\""), "{record}");
    assert!(
        record.contains("\n  ending-balance: \"1013.00 USD\""),
        "{record}"
    );
    let named = format!("\n  reconciliation: \"{identifier}\"");
    assert!(record.contains(&named), "{record}");
    let line = format!("{}:1:-900:USD:Assets:Bank", first.as_str().expect("a txid"));
    assert!(record.contains(&line), "{record}");

    // Reconciled, wherever a line is read; the entries are as they were.
    for entry in [&deposit, &first, &second, &third] {
        assert_eq!(statuses(&node, entry).await, ["NOT_CLEARED", "RECONCILED"]);
    }
    assert_eq!(
        statuses(&node, &later).await,
        ["NOT_CLEARED", "NOT_CLEARED"]
    );
    assert_eq!(listed(&node, &["RECONCILED"]).await, 4);
    assert_eq!(listed(&node, &["NOT_CLEARED", "CLEARED"]).await, 1);
    assert_eq!(listed(&node, &["CLEARED"]).await, 0);
    let history = "query($txid: TxId!) { entryHistory(txid: $txid) { versions { txid } } }";
    let body = send_as(&node, OPERATOR, history, json!({ "txid": first })).await;
    let versions = body["data"]["entryHistory"]["versions"].as_array();
    assert_eq!(versions.map(Vec::len), Some(1), "{body}");

    // Marked again, as the UI's *Mark all visible* does: as asked, with
    // nothing written (022).
    let before = records(&node).await;
    let asked = [(&first, 1, true), (&second, 1, true)];
    let body = set(&node, OPERATOR, &asked).await;
    for (place, entry) in [&first, &second].into_iter().enumerate() {
        let kept = json!({ "txid": entry, "line": 1, "ok": true,
            "cleared": "RECONCILED", "code": null });
        assert_eq!(body["data"]["setCleared"][place], kept, "{body}");
    }
    assert_eq!(records(&node).await, before);
    assert_eq!(statuses(&node, &first).await[1], "RECONCILED");

    // The next statement is dated after this one.
    for date in ["2025-12-31", "2025-11-30"] {
        let body = reconcile(&node, OPERATOR, date, "1013.00").await;
        assert_eq!(code(&body), "STATEMENT_NOT_AFTER_LAST", "{date}: {body}");
        let last = &body["errors"][0]["extensions"]["lastStatementDate"];
        assert_eq!(last, "2025-12-31", "{body}");
    }
    assert_eq!(records(&node).await, before);

    // January begins at 1013: its one line brings the account to 913.
    let body = set(&node, OPERATOR, &[(&later, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][0]["ok"], true, "{body}");
    let body = reconcile(&node, OPERATOR, "2026-01-31", "-100.00").await;
    assert_eq!(code(&body), "DIFFERENCE_NOT_ZERO", "{body}");
    let difference = &body["errors"][0]["extensions"]["difference"];
    assert_eq!(difference, "-1013.00", "{body}");
    let body = reconcile(&node, OPERATOR, "2026-01-31", "913.00").await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 1, "{body}");
    assert_eq!(listed(&node, &["RECONCILED"]).await, 5);

    // A restart reads the same.
    let path = node.directory.path().join("access.bean");
    let booted =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    let read_model = booted.read_model();
    for entry in [&deposit, &first, &second, &third, &later] {
        let lines = read_model.cleared_lines(entry.as_str().expect("a txid"));
        let reconciled = ledger::cleared_record::LineStatus::Reconciled;
        assert_eq!(lines.get(1), Some(&reconciled));
    }
    let last = read_model.last_statement(BANK, "USD").expect("a statement");
    assert_eq!(last.date.to_string(), "2026-01-31");
    assert_eq!(last.ending_balance.number.to_string(), "913.00");
}

/// 020 unit 1: which lines a statement takes. A line of an entry dated
/// after the statement isn't taken, ticked or not; nor one a bank row was
/// matched to when the bank's own date for the row is after the statement,
/// though its entry is dated before; nor one whose entry is dated after the
/// statement, though the bank's date is before; nor one the call leaves
/// out; nor one that isn't ticked; nor a line in another currency; nor a
/// line of the same entry on another account, ticked too. Those lines stay
/// as they were, and the next statement takes those that are the
/// account's.
///
/// Bug-catch: RC-R14 (a line taken whatever its entry's date), RC-R15 (a
/// bank's line taken whatever the bank's date), RC-R16 (the lines a call
/// leaves out taken all the same), RC-R17 (a line that isn't cleared
/// reconciled), RC-R18 (a line in another currency added to the
/// statement's), RC-R31 (a line on another account of an entry on this one
/// taken), RC-R32 (a bank's line taken by the bank's date whatever its
/// entry's).
#[tokio::test]
async fn a_statement_takes_the_lines_the_bank_had_shown_by_its_date() {
    let node = node(true, None);
    open(&node, &[BANK, "Assets:Bank:Savings", "Expenses:Rent"]).await;
    let deposit = entered(&node, dated("2025-12-01", BANK, "Sales", "2000.00")).await;
    let unticked = entered(&node, dated("2025-12-03", BANK, "Cheque 100", "-30.00")).await;
    let held = entered(&node, dated("2025-12-08", BANK, "Cheque 101", "-900.00")).await;
    let cheque = entered(&node, dated("2025-12-30", BANK, "Cheque 102", "-75.00")).await;
    let later = entered(&node, dated("2026-01-04", BANK, "Cheque 103", "-12.00")).await;
    let booked_late = entered(&node, dated("2026-01-03", BANK, "Cheque 105", "-33.00")).await;
    let transfer = json!({ "date": "2025-12-10", "narration": "To savings", "postings": [
        { "account": "Assets:Bank:Savings", "amount": { "number": "200.00", "currency": "USD" } },
        { "account": BANK, "amount": { "number": "-200.00", "currency": "USD" } } ] });
    let transfer = entered(&node, transfer).await;
    let mut euros = dated("2025-12-02", BANK, "Euros", "40.00");
    for line in euros["postings"].as_array_mut().expect("lines") {
        line["amount"]["currency"] = json!("EUR");
    }
    let euros = entered(&node, euros).await;

    // The bank paid cheque 102 on 2 January, and cheque 105, entered in
    // January, on 29 December: each row is matched to its entry.
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"january.csv\", rows: $rows) { added } }";
    let inbox = "{ bankInbox { transactions { transactionId } } }";
    let match_row = "mutation($items: [MatchInput!]!) { matchBankTransactions(items: $items) \
        { ok txid } }";
    let matched = async |date: &str, amount: &str, entry: &Value| {
        let rows = json!([{ "date": date, "amount": amount, "currency": "USD",
            "description": "CHECK" }]);
        let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
        assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");
        let body = send_as(&node, OPERATOR, inbox, json!({})).await;
        let row = body["data"]["bankInbox"]["transactions"][0]["transactionId"].clone();
        let items = json!({ "items": [{ "transactionId": row, "txid": entry }] });
        let body = send_as(&node, OPERATOR, match_row, items).await;
        let matched = &body["data"]["matchBankTransactions"][0];
        assert_eq!(matched["ok"], true, "{body}");
        matched["txid"].clone()
    };
    let cheque = matched("2026-01-02", "-75.00", &cheque).await;
    let booked_late = matched("2025-12-29", "-33.00", &booked_late).await;
    assert_eq!(statuses(&node, &cheque).await[1], "CLEARED");
    assert_eq!(statuses(&node, &booked_late).await[1], "CLEARED");

    let ticked = [
        (&deposit, 1, true),
        (&held, 1, true),
        (&later, 1, true),
        (&transfer, 0, true),
        (&transfer, 1, true),
        (&euros, 1, true),
    ];
    let body = set(&node, OPERATOR, &ticked).await;
    assert_eq!(body["data"]["setCleared"][5]["ok"], true, "{body}");

    // December's statement shows the deposit and the transfer out: cheque
    // 101 is left out by the call, cheque 102 by the bank's date, cheques
    // 103 and 105 by their own, cheque 100 isn't ticked, and the transfer's
    // other line is the savings account's. In dollars, with euros on the
    // account too.
    let sent = |ending: &str, currency: Option<&str>, leave_out: Value| {
        json!({ "account": BANK, "date": "2025-12-31", "ending": ending,
            "currency": currency, "leaveOut": leave_out })
    };
    let left_out = json!([{ "txid": held, "line": 1 }]);
    let body = send_as(&node, OPERATOR, RECONCILE, sent("1800.00", None, json!([]))).await;
    assert_eq!(code(&body), "CURRENCY_NEEDED", "{body}");
    let asked = sent("1800.00", Some("USD"), json!([]));
    let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
    assert_eq!(code(&body), "DIFFERENCE_NOT_ZERO", "{body}");
    let difference = &body["errors"][0]["extensions"]["difference"];
    assert_eq!(difference, "900.00", "{body}");
    let asked = sent("1800.00", Some("USD"), left_out);
    let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 2, "{body}");

    assert_eq!(statuses(&node, &deposit).await[1], "RECONCILED");
    assert_eq!(statuses(&node, &transfer).await, ["CLEARED", "RECONCILED"]);
    assert_eq!(statuses(&node, &unticked).await[1], "NOT_CLEARED");
    for entry in [&held, &cheque, &later, &booked_late, &euros] {
        assert_eq!(statuses(&node, entry).await[1], "CLEARED", "{entry}");
    }

    // January's takes the four cheques the bank has shown by then.
    let asked = json!({ "account": BANK, "date": "2026-01-31", "ending": "780.00",
        "currency": "USD" });
    let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 4, "{body}");
    for entry in [&held, &cheque, &later, &booked_late] {
        assert_eq!(statuses(&node, entry).await[1], "RECONCILED", "{entry}");
    }
    // The euros are a statement of their own, and so is the savings
    // account's.
    let asked = json!({ "account": BANK, "date": "2025-12-31", "ending": "40.00",
        "currency": "EUR" });
    let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
    let made = &body["data"]["reconcileAccount"];
    assert_eq!(made["lines"], 1, "{body}");
    assert_eq!(made["endingBalance"]["currency"], "EUR", "{body}");
    assert_eq!(statuses(&node, &euros).await[1], "RECONCILED");
    assert_eq!(statuses(&node, &transfer).await[0], "CLEARED");
    let asked = json!({ "account": "Assets:Bank:Savings", "date": "2025-12-31",
        "ending": "200.00" });
    let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 1, "{body}");
    assert_eq!(
        statuses(&node, &transfer).await,
        ["RECONCILED", "RECONCILED"]
    );
}

/// 020 unit 1, the maintainer's first decision: an entry with a reconciled
/// line can still be changed. With its amount edited the line is no longer
/// reconciled, and edited back it is again; voided it isn't, and restored
/// it is; deleted it isn't, and restored it is. While the line isn't
/// reconciled the account's reconciled lines come to less than the last
/// statement said, so the next statement doesn't add up until the entry is
/// as it was.
///
/// Bug-catch: RC-R19 (a line reconciled by where it is in its entry, not by
/// what it is).
#[tokio::test]
async fn a_reconciled_line_follows_its_entry() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let deposit = entered(&node, dated("2025-12-01", BANK, "Sales", "2000.00")).await;
    let cheque = entered(&node, dated("2025-12-05", BANK, "Cheque 101", "-900.00")).await;
    let body = set(&node, OPERATOR, &[(&deposit, 1, true), (&cheque, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][1]["ok"], true, "{body}");
    let body = reconcile(&node, OPERATOR, "2025-12-31", "1100.00").await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 2, "{body}");

    let edit = "mutation($txid: TxId!, $input: TransactionInput!) \
        { editTransaction(txid: $txid, input: $input) { txid } }";
    let edited = async |from: &Value, narration: &str, number: &str| {
        let input = dated("2025-12-05", BANK, narration, number);
        let body = send_as(
            &node,
            OPERATOR,
            edit,
            json!({ "txid": from, "input": input }),
        )
        .await;
        let made = body["data"]["editTransaction"]["txid"].clone();
        assert!(made.is_string(), "{body}");
        made
    };
    let dearer = edited(&cheque, "Cheque 101", "-950.00").await;
    assert_eq!(statuses(&node, &dearer).await[1], "NOT_CLEARED");
    // A quiet January doesn't add up now: the reconciled lines come to 2000.
    let body = reconcile(&node, OPERATOR, "2026-01-31", "1100.00").await;
    assert_eq!(code(&body), "DIFFERENCE_NOT_ZERO", "{body}");
    let difference = &body["errors"][0]["extensions"]["difference"];
    assert_eq!(difference, "-900.00", "{body}");
    let again = edited(&dearer, "Cheque 101, December", "-900.00").await;
    assert_eq!(statuses(&node, &again).await[1], "RECONCILED");

    let changed = async |mutation: &str, name: &str, from: &Value| {
        let body = send_as(&node, OPERATOR, mutation, json!({ "txids": [from] })).await;
        let answer = &body["data"][name][0];
        assert_eq!(answer["ok"], true, "{body}");
        answer["currentTxid"].clone()
    };
    let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) \
        { ok currentTxid } }";
    let restore = "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) \
        { ok currentTxid } }";
    let voided = changed(void, "voidTransactions", &again).await;
    assert_eq!(statuses(&node, &voided).await[1], "NOT_CLEARED");
    let unvoided = changed(restore, "restoreTransactions", &voided).await;
    assert_eq!(statuses(&node, &unvoided).await[1], "RECONCILED");
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) \
        { ok } }";
    let items = json!({ "items": [{ "txid": unvoided }] });
    let body = send_as(&node, OPERATOR, delete, items).await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    assert_eq!(listed(&node, &["RECONCILED"]).await, 1);
    let restored = changed(restore, "restoreTransactions", &unvoided).await;
    assert_eq!(statuses(&node, &restored).await[1], "RECONCILED");
    assert_eq!(listed(&node, &["RECONCILED"]).await, 2);

    // As it was: the quiet January is finished, in a record of no lines.
    let body = reconcile(&node, OPERATOR, "2026-01-31", "1100.00").await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 0, "{body}");
    let written = reconciliations_in_file(&node);
    assert_eq!(written.len(), 2, "{written:?}");
    let quiet = written.iter().find(|record| record.contains("0 lines"));
    let quiet = quiet.unwrap_or_else(|| panic!("{written:?}"));
    assert!(!quiet.contains("\n  reconciled:"), "{quiet}");
}

/// 020 unit 1: what `reconcileAccount` refuses before it reads a line, with
/// nothing written: an account the books don't have, an account that is no
/// asset and no liability, an account with no line when the call names no
/// currency, a currency the account has no line in, a currency that isn't
/// written as one, a statement dated after tomorrow, and more than 1,000
/// lines left out. A liability is reconciled as an asset is, and so are an
/// account with no line yet, in the currency the call names, and a closed
/// account. A currency an account was reconciled in is taken again after
/// its last line in it is gone.
///
/// Bug-catch: RC-R20 (an expense account reconciled), RC-R21 (a call that
/// leaves out any number of lines taken), RC-R33 (an account the books
/// don't have reconciled), RC-R34 (a currency the account has no line in
/// taken), RC-R35 (a statement dated years ahead taken), RC-R36 (a
/// currency written any way taken).
#[tokio::test]
async fn a_call_is_refused_for_its_account_its_currency_and_its_size() {
    let node = node(true, None);
    let accounts = [
        BANK,
        "Assets:Till",
        "Assets:Old",
        "Liabilities:Card",
        "Expenses:Rent",
    ];
    open(&node, &accounts).await;
    let close = "mutation { closeAccount(name: \"Assets:Old\", date: \"2025-06-30\") }";
    let body = send_as(&node, OPERATOR, close, json!({})).await;
    assert_eq!(body["data"]["closeAccount"], true, "{body}");
    let rent = entered(&node, dated("2025-12-05", BANK, "Rent", "-900.00")).await;
    let charge = dated("2025-12-06", "Liabilities:Card", "By card", "-40.00");
    let charge = entered(&node, charge).await;
    let mut euros = dated("2025-12-07", "Liabilities:Card", "Abroad", "-15.00");
    for line in euros["postings"].as_array_mut().expect("lines") {
        line["amount"]["currency"] = json!("EUR");
    }
    let euros = entered(&node, euros).await;
    let body = set(&node, OPERATOR, &[(&charge, 1, true), (&euros, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][1]["ok"], true, "{body}");

    let before = records(&node).await;
    let sent = |account: &str, currency: Option<&str>, date: &str| json!({ "account": account, "date": date, "ending": "0", "currency": currency });
    for (account, currency, date, expected) in [
        (
            "Assets:Nowhere",
            Some("USD"),
            "2025-12-31",
            "NO_SUCH_ACCOUNT",
        ),
        (
            "Expenses:Rent",
            Some("USD"),
            "2025-12-31",
            "NOT_A_CLEARABLE_ACCOUNT",
        ),
        ("Assets:Till", None, "2025-12-31", "CURRENCY_NEEDED"),
        (BANK, Some("EUR"), "2025-12-31", "CURRENCY_NOT_HELD"),
        ("Assets:Till", Some("US D"), "2025-12-31", "INVALID_INPUT"),
        ("Assets:Till", Some("usd"), "2025-12-31", "INVALID_INPUT"),
        ("Assets:Till", Some(""), "2025-12-31", "INVALID_INPUT"),
        (
            "Assets:Till",
            Some("USD"),
            "2062-12-31",
            "STATEMENT_IN_THE_FUTURE",
        ),
    ] {
        let asked = sent(account, currency, date);
        let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
        assert_eq!(code(&body), expected, "{account} {currency:?}: {body}");
        // Refused by the call, before the books are asked to write.
        let message = body["errors"][0]["message"].as_str().unwrap_or_default();
        assert!(!message.contains("a reconciliation is of"), "{body}");
    }
    let many: Vec<Value> = (0..=1_000)
        .map(|line| json!({ "txid": rent, "line": line }))
        .collect();
    let mut asked = sent(BANK, None, "2025-12-31");
    asked["leaveOut"] = json!(many);
    let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
    assert_eq!(code(&body), "INVALID_INPUT", "{body}");
    assert_eq!(records(&node).await, before);

    // An account with no line yet, in the currency the call names, to a
    // statement dated tomorrow; a closed account; and the card, a
    // liability, once in each of its currencies.
    let tomorrow = chrono::Utc::now().date_naive().succ_opt().expect("a day");
    let asked = sent("Assets:Till", Some("USD"), &tomorrow.to_string());
    let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 0, "{body}");
    let asked = sent("Assets:Old", Some("USD"), "2025-06-30");
    let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 0, "{body}");
    for (currency, ending) in [("USD", "-40.00"), ("EUR", "-15.00")] {
        let mut card = sent("Liabilities:Card", Some(currency), "2025-12-31");
        card["ending"] = json!(ending);
        let body = send_as(&node, OPERATOR, RECONCILE, card).await;
        assert_eq!(body["data"]["reconcileAccount"]["lines"], 1, "{body}");
    }
    assert_eq!(statuses(&node, &charge).await[1], "RECONCILED");
    assert_eq!(records(&node).await, before + 4);

    // The card's one line in euros is deleted: its euros were reconciled
    // before, so January's statement in euros, of nothing, is taken.
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) \
        { ok } }";
    let items = json!({ "items": [{ "txid": euros }] });
    let body = send_as(&node, OPERATOR, delete, items).await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    let asked = sent("Liabilities:Card", Some("EUR"), "2026-01-31");
    let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 0, "{body}");
    let asked = sent("Liabilities:Card", Some("GBP"), "2026-01-31");
    let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
    assert_eq!(code(&body), "CURRENCY_NOT_HELD", "{body}");
}

/// 020 unit 1: a reconciliation of more than 1,000 lines is written as
/// parts, one record for each 1,000 lines, with one id and one order, in
/// one commit. A statement of more than 20,000 lines is refused whole; with
/// enough lines left out it is finished, in twenty records, which a restart
/// reads. The books' own limits hold whoever calls: no more than 20,000
/// lines, no space in a name, no expense account; and when the parts don't
/// fit, or one of them can't be written, none is.
///
/// Bug-catch: RC-R22 (a statement of any number of lines finished), RC-R23
/// (a reconciliation written as one record however many its lines), RC-R24
/// (the parts written before the one that failed kept), RC-R25 (the books
/// write a reconciliation of any number of lines), RC-R30 (a
/// reconciliation's parts staged without asking whether they fit), RC-R38
/// (the books write a reconciliation in a currency written any way).
#[tokio::test]
async fn a_reconciliation_of_many_lines_is_written_as_parts() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    // Twenty-one entries, each 999 lines of one cent on the bank account.
    let mut entries = Vec::new();
    for entry in 0..21 {
        let cent = json!({ "account": BANK, "amount": { "number": "0.01", "currency": "USD" } });
        let mut lines = vec![cent; 999];
        lines.push(json!({ "account": "Expenses:Rent",
            "amount": { "number": "-9.99", "currency": "USD" } }));
        let input = json!({ "date": "2025-12-01", "narration": format!("Batch {entry}"),
            "postings": lines });
        entries.push(entered(&node, input).await);
    }
    for entry in &entries {
        let asked: Vec<(&Value, usize, bool)> = (0..999).map(|line| (entry, line, true)).collect();
        let body = set(&node, OPERATOR, &asked).await;
        assert_eq!(body["data"]["setCleared"][998]["ok"], true, "{body}");
    }

    // 20,979 lines: too many. Without 979 of the last entry's, 20,000.
    let before = records(&node).await;
    let body = reconcile(&node, OPERATOR, "2025-12-31", "209.79").await;
    assert_eq!(code(&body), "TOO_MANY_LINES", "{body}");
    assert_eq!(records(&node).await, before);
    let left_out: Vec<Value> = (20..999)
        .map(|line| json!({ "txid": entries[20], "line": line }))
        .collect();
    let asked = json!({ "account": BANK, "date": "2025-12-31", "ending": "200.00",
        "leaveOut": left_out });
    let body = send_as(&node, OPERATOR, RECONCILE, asked).await;
    let made = &body["data"]["reconcileAccount"];
    assert_eq!(made["lines"], 20_000, "{body}");
    let identifier = made["id"].as_str().unwrap_or_else(|| panic!("{body}"));
    assert_eq!(records(&node).await, before + 20);

    let written = reconciliations_in_file(&node);
    assert_eq!(written.len(), 20);
    let said = |record: &str, key: &str| {
        let start = format!("\n  {key}: \"");
        let from = record.find(&start).map(|at| at + start.len());
        let from = from.unwrap_or_else(|| panic!("{key} in {record}"));
        let said = record[from..].split('"').next();
        said.unwrap_or_default().to_owned()
    };
    let order = said(&written[0], "mark-order");
    let mut parts = Vec::new();
    for record in &written {
        assert!(record.contains("USD, 20000 lines\""));
        assert_eq!(said(record, "reconciliation"), identifier);
        assert_eq!(said(record, "mark-order"), order);
        assert_eq!(said(record, "reconciled").split(' ').count(), 1_000);
        parts.push(said(record, "part"));
    }
    parts.sort();
    let mut expected: Vec<String> = (1..=20).map(|part| format!("{part} of 20")).collect();
    expected.sort();
    assert_eq!(parts, expected);
    assert_eq!(listed(&node, &["RECONCILED"]).await, 20_000);
    assert_eq!(listed(&node, &["CLEARED"]).await, 979);

    let path = node.directory.path().join("access.bean");
    let booted =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    let reconciled = ledger::cleared_record::LineStatus::Reconciled;
    let lines = booted
        .read_model()
        .cleared_lines(entries[20].as_str().expect("a txid"));
    let of_last = lines.iter().filter(|line| **line == reconciled).count();
    assert_eq!(of_last, 20);
    let lines = booted
        .read_model()
        .cleared_lines(entries[0].as_str().expect("a txid"));
    let of_first = lines.iter().filter(|line| **line == reconciled).count();
    assert_eq!(of_first, 999);

    // The books' own limits, and all of a reconciliation or none of it.
    let mut service = node.ledger.write().await;
    let held = service.dag().length();
    let named = |count: usize| -> Vec<String> {
        let names = (0..count).map(|place| format!("aa11:{place}:-1:USD:Assets:Bank"));
        names.collect()
    };
    let date = chrono::NaiveDate::from_ymd_opt(2026, 1, 31).expect("a date");
    let ending = ledger::model::Amount {
        number: rust_decimal::Decimal::ZERO,
        currency: "USD".to_owned(),
    };
    let fields = ledger::model::Metadata::new();
    let unsigned = |_: &str, _: &str, _: &str| None;
    let written = |service: &mut ledger::service::LedgerService,
                   account: &str,
                   names: &[String],
                   fits: bool,
                   nonces: usize| {
        let mut given = 0;
        let mut nonce = || {
            given += 1;
            if given > nonces {
                return "not a nonce".to_owned();
            }
            crate::access_list::new_record_nonce()
        };
        let mut room = |_: &[ledger::model::Directive]| {
            if fits {
                return Ok(());
            }
            let message = "no room".to_owned();
            Err(ledger::service::ServiceError::ResourceLimitExceeded { message })
        };
        service.record_reconciliation_staged(
            date, "9d3e", account, &ending, names, &fields, &mut nonce, &mut room, &unsigned,
        )
    };
    let spaced = vec!["aa11:1:-1:USD:Assets:Bank bb22:1:-1:USD:Assets:Bank".to_owned()];
    assert!(written(&mut service, BANK, &named(20_001), true, usize::MAX).is_err());
    assert!(written(&mut service, BANK, &spaced, true, usize::MAX).is_err());
    assert!(written(&mut service, "Expenses:Rent", &named(1), true, usize::MAX).is_err());
    assert!(written(&mut service, BANK, &named(2_500), false, usize::MAX).is_err());
    // The third part has no nonce it can be written with.
    assert!(written(&mut service, BANK, &named(2_500), true, 2).is_err());
    assert_eq!(service.dag().length(), held);
    // A currency that isn't written as one.
    let pounds = ledger::model::Amount {
        number: rust_decimal::Decimal::ZERO,
        currency: "GB P".to_owned(),
    };
    let refused = service.record_reconciliation_staged(
        date,
        "9d3e",
        BANK,
        &pounds,
        &named(1),
        &fields,
        &mut crate::access_list::new_record_nonce,
        &mut |_| Ok(()),
        &unsigned,
    );
    assert!(refused.is_err());
    assert_eq!(service.dag().length(), held);
    let parts = written(&mut service, BANK, &named(2_500), true, usize::MAX);
    assert_eq!(parts.map(|parts| parts.len()).ok(), Some(3));
    assert_eq!(service.dag().length(), held + 3);
}

/// 020 unit 1: a reconciliation the operator types into the `.bean` is
/// taken at the next start, as a mark typed there is: the line it names is
/// reconciled, the expense line it names beside isn't, and the account's
/// last statement is the one it says. One typed with an order far past the
/// clock doesn't keep the next reconciliation from saying which one a line
/// belongs to.
///
/// Bug-catch: RC-R4 (an expense line a reconciliation names read as
/// reconciled), RC-R26 (a new reconciliation given the clock's order
/// alone).
#[tokio::test]
async fn a_reconciliation_typed_into_the_file_is_taken() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let cheque = entered(&node, dated("2025-12-05", BANK, "Cheque 101", "-900.00")).await;
    let cheque = cheque.as_str().expect("a txid");
    let path = node.directory.path().join("access.bean");
    let mut file = std::fs::read_to_string(&path).expect("the ledger file");
    file.push_str(&format!(
        "\n2025-12-31 event \"openledger-reconciled\" \"typed\"\n  reconciliation: \"typed\"\n  \
         mark-order: \"9000000000\"\n  account: \"Assets:Bank\"\n  ending-balance: \
         \"-900.00 USD\"\n  reconciled: \"{cheque}:1:-900:USD:Assets:Bank \
         {cheque}:1:900:USD:Expenses:Rent\"\n"
    ));
    std::fs::write(&path, file).expect("written");
    let mut booted =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    let read_model = booted.read_model();
    let statuses = read_model.cleared_lines(cheque);
    let reconciled = ledger::cleared_record::LineStatus::Reconciled;
    let not_cleared = ledger::cleared_record::LineStatus::NotCleared;
    assert_eq!(statuses, [not_cleared, reconciled]);
    let last = read_model.last_statement(BANK, "USD").expect("a statement");
    assert_eq!(last.reconciliation, "typed");
    let name = format!("{cheque}:1:-900:USD:Assets:Bank");
    assert_eq!(
        read_model.cleared_marks().reconciled_by(&name),
        Some("typed")
    );

    let date = chrono::NaiveDate::from_ymd_opt(2026, 1, 31).expect("a date");
    let ending = ledger::model::Amount {
        number: rust_decimal::Decimal::new(-90_000, 2),
        currency: "USD".to_owned(),
    };
    let written = booted.record_reconciliation_staged(
        date,
        "later",
        BANK,
        &ending,
        std::slice::from_ref(&name),
        &ledger::model::Metadata::new(),
        &mut crate::access_list::new_record_nonce,
        &mut |_| Ok(()),
        &|_, _, _| None,
    );
    assert!(written.is_ok(), "{written:?}");
    let marks = booted.read_model().cleared_marks();
    assert_eq!(marks.reconciled_by(&name), Some("later"));
}

const RECONCILING: &str = "query($account: String!, $currency: String, $date: Date, \
    $ending: Decimal, $leaveOut: [StatementLine!]) { reconciling(account: $account, \
    currency: $currency, statementDate: $date, endingBalance: $ending, leaveOut: $leaveOut) \
    { account currency lastStatementDate lastEndingBalance { number currency } \
    beginningBalance { number currency } beginningBalanceOff { number currency } \
    payments { count total { number currency } } \
    deposits { count total { number currency } } \
    clearedBalance { number currency } difference { number currency } } }";

/// 020 unit 2: the node says where an account stands and what a statement
/// comes to, by the rule `reconcileAccount` finishes by. Never reconciled,
/// it begins at zero and has no last statement. For a statement's date it
/// gives the payments and the deposits ticked, apart, and the cleared
/// balance; with the ending balance, the difference; without a date, none
/// of them. A line the call leaves out, a line not ticked, an entry dated
/// after the statement and a line the bank showed after it are in no sum,
/// and a line ticked since is in the next answer. What it counts is what
/// `reconcileAccount` then takes, and that call finishes when the
/// difference is zero. Afterwards the account begins where the statement
/// ended; with a reconciled line edited since, it says by how much the
/// beginning is off. A read key may ask; an account that can't be
/// reconciled is refused as the call refuses it.
///
/// Bug-catch: RC-R40 (a payment counted as a deposit), RC-R41 (the
/// beginning never said to be off), RC-R42 (the difference given the other
/// way round), RC-R43 (a statement's sums given without its date), RC-R44
/// (the lines left out counted in the sums), RC-R45 (an account's last
/// statement never said).
#[tokio::test]
async fn the_node_says_where_an_account_stands_and_what_a_statement_comes_to() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let grant = "mutation { grantAccess(name: \"Rea\", role: READ) { key } }";
    let body = send_as(&node, OPERATOR, grant, json!({})).await;
    let reader = body["data"]["grantAccess"]["key"].as_str();
    let reader = reader.unwrap_or_else(|| panic!("{body}")).to_owned();
    let asked = async |key: &str, variables: Value| {
        let body = send_as(&node, key, RECONCILING, variables).await;
        let said = body["data"]["reconciling"].clone();
        assert!(said.is_object(), "{body}");
        said
    };
    let number = |amount: &Value| {
        let number = amount["number"]
            .as_str()
            .unwrap_or_else(|| panic!("{amount}"));
        number.parse::<rust_decimal::Decimal>().expect("a number")
    };
    let of = |text: &str| text.parse::<rust_decimal::Decimal>().expect("a number");

    // Never reconciled, and no line yet: the currency is named.
    let said = asked(&reader, json!({ "account": BANK, "currency": "USD" })).await;
    let nothing = json!({ "account": BANK, "currency": "USD", "lastStatementDate": null,
        "lastEndingBalance": null, "beginningBalance": { "number": "0", "currency": "USD" },
        "beginningBalanceOff": null, "payments": null, "deposits": null,
        "clearedBalance": null, "difference": null });
    assert_eq!(said, nothing);

    let deposit = entered(&node, dated("2025-12-01", BANK, "Sales", "2000.00")).await;
    let first = entered(&node, dated("2025-12-05", BANK, "Cheque 101", "-900.00")).await;
    let second = entered(&node, dated("2025-12-12", BANK, "Cheque 102", "-75.00")).await;
    let third = entered(&node, dated("2025-12-20", BANK, "Cheque 103", "-12.00")).await;
    let later = entered(&node, dated("2026-01-10", BANK, "Cheque 104", "-100.00")).await;
    let paid_later = entered(&node, dated("2025-12-30", BANK, "Cheque 105", "-33.00")).await;
    let ticked = [
        (&deposit, 1, true),
        (&first, 1, true),
        (&second, 1, true),
        (&later, 1, true),
    ];
    let body = set(&node, OPERATOR, &ticked).await;
    assert_eq!(body["data"]["setCleared"][3]["ok"], true, "{body}");
    // The bank paid cheque 105 on 2 January.
    let rows = json!([{ "date": "2026-01-02", "amount": "-33.00", "currency": "USD",
        "description": "CHECK 105" }]);
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"january.csv\", rows: $rows) { added } }";
    let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");
    let inbox = "{ bankInbox { transactions { transactionId } } }";
    let body = send_as(&node, OPERATOR, inbox, json!({})).await;
    let row = body["data"]["bankInbox"]["transactions"][0]["transactionId"].clone();
    let match_row = "mutation($items: [MatchInput!]!) { matchBankTransactions(items: $items) \
        { ok txid } }";
    let items = json!({ "items": [{ "transactionId": row, "txid": paid_later }] });
    let body = send_as(&node, OPERATOR, match_row, items).await;
    assert_eq!(
        body["data"]["matchBankTransactions"][0]["ok"], true,
        "{body}"
    );

    // December: the deposit and two cheques are ticked. No date, no sums;
    // a date, the sums; the ending balance too, the difference.
    let said = asked(&reader, json!({ "account": BANK, "ending": "1013.00" })).await;
    for sum in ["payments", "deposits", "clearedBalance", "difference"] {
        assert!(said[sum].is_null(), "{sum}: {said}");
    }
    let december = |ending: Option<&str>, leave_out: Value| json!({ "account": BANK, "date": "2025-12-31", "ending": ending, "leaveOut": leave_out });
    let said = asked(&reader, december(None, json!(null))).await;
    assert_eq!(said["payments"]["count"], 2, "{said}");
    assert_eq!(number(&said["payments"]["total"]), of("-975.00"), "{said}");
    assert_eq!(said["payments"]["total"]["currency"], "USD", "{said}");
    assert_eq!(said["deposits"]["count"], 1, "{said}");
    assert_eq!(number(&said["deposits"]["total"]), of("2000.00"), "{said}");
    assert_eq!(number(&said["clearedBalance"]), of("1025.00"), "{said}");
    assert!(said["difference"].is_null(), "{said}");
    assert_eq!(number(&said["beginningBalance"]), of("0"), "{said}");
    let said = asked(&reader, december(Some("1013.00"), json!([]))).await;
    assert_eq!(number(&said["difference"]), of("-12.00"), "{said}");
    let left_out = json!([{ "txid": first, "line": 1 }]);
    let said = asked(&reader, december(Some("1013.00"), left_out)).await;
    assert_eq!(said["payments"]["count"], 1, "{said}");
    assert_eq!(number(&said["payments"]["total"]), of("-75.00"), "{said}");
    assert_eq!(number(&said["clearedBalance"]), of("1925.00"), "{said}");
    assert_eq!(number(&said["difference"]), of("-912.00"), "{said}");

    // The third cheque ticked: the next answer has it, and the statement
    // adds up. What the node counted is what the call takes.
    let body = set(&node, OPERATOR, &[(&third, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][0]["ok"], true, "{body}");
    let said = asked(&reader, december(Some("1013.00"), json!([]))).await;
    assert_eq!(said["payments"]["count"], 3, "{said}");
    assert_eq!(number(&said["difference"]), of("0"), "{said}");
    let counted = said["payments"]["count"].as_u64().unwrap_or_default()
        + said["deposits"]["count"].as_u64().unwrap_or_default();
    let body = reconcile(&node, OPERATOR, "2025-12-31", "1013.00").await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], counted, "{body}");

    // The account stands at December's statement, and January's takes the
    // two cheques the bank has shown by its end.
    let january = json!({ "account": BANK, "date": "2026-01-31", "ending": "880.00" });
    let said = asked(&reader, january.clone()).await;
    assert_eq!(said["lastStatementDate"], "2025-12-31", "{said}");
    let last = json!({ "number": "1013.00", "currency": "USD" });
    assert_eq!(said["lastEndingBalance"], last, "{said}");
    assert_eq!(number(&said["beginningBalance"]), of("1013.00"), "{said}");
    assert_eq!(number(&said["beginningBalanceOff"]), of("0"), "{said}");
    assert_eq!(said["payments"]["count"], 2, "{said}");
    assert_eq!(number(&said["payments"]["total"]), of("-133.00"), "{said}");
    assert_eq!(said["deposits"]["count"], 0, "{said}");
    assert_eq!(number(&said["clearedBalance"]), of("880.00"), "{said}");
    assert_eq!(number(&said["difference"]), of("0"), "{said}");

    // Cheque 101 edited to another amount: the beginning is off by it.
    let edit = "mutation($txid: TxId!, $input: TransactionInput!) \
        { editTransaction(txid: $txid, input: $input) { txid } }";
    let input = dated("2025-12-05", BANK, "Cheque 101", "-950.00");
    let body = send_as(
        &node,
        OPERATOR,
        edit,
        json!({ "txid": first, "input": input }),
    )
    .await;
    assert!(
        body["data"]["editTransaction"]["txid"].is_string(),
        "{body}"
    );
    let said = asked(&reader, january).await;
    assert_eq!(number(&said["beginningBalance"]), of("1913.00"), "{said}");
    assert_eq!(number(&said["beginningBalanceOff"]), of("900.00"), "{said}");
    assert_eq!(number(&said["difference"]), of("-900.00"), "{said}");

    // The beginning being off bars nothing. January without cheque 104:
    // what the node says the statement comes to is what the call takes,
    // and that ending balance finishes it.
    let left_out = json!([{ "txid": later, "line": 1 }]);
    let without = json!({ "account": BANK, "date": "2026-01-31", "leaveOut": left_out });
    let said = asked(&reader, without.clone()).await;
    assert_eq!(said["payments"]["count"], 1, "{said}");
    assert_eq!(number(&said["payments"]["total"]), of("-33.00"), "{said}");
    assert_eq!(said["currency"], "USD", "{said}");
    for sum in ["beginningBalance", "beginningBalanceOff", "clearedBalance"] {
        assert_eq!(said[sum]["currency"], "USD", "{sum}: {said}");
    }
    assert_eq!(said["deposits"]["total"]["currency"], "USD", "{said}");
    let ending = said["clearedBalance"]["number"].as_str().expect("a number");
    assert_eq!(of(ending), of("1880.00"));
    let mut finish = without;
    finish["ending"] = json!(ending);
    let said = asked(&reader, finish.clone()).await;
    assert_eq!(number(&said["difference"]), of("0"), "{said}");
    assert_eq!(said["difference"]["currency"], "USD", "{said}");
    let body = send_as(&node, OPERATOR, RECONCILE, finish).await;
    assert_eq!(body["data"]["reconcileAccount"]["lines"], 1, "{body}");
    assert_eq!(statuses(&node, &later).await[1], "CLEARED");

    // A card, with charges in two currencies: the currency is asked for,
    // and a charge lowers the card's balance as a cheque lowers the bank's.
    open(&node, &["Liabilities:Card"]).await;
    let charge = dated("2025-12-06", "Liabilities:Card", "By card", "-40.00");
    let charge = entered(&node, charge).await;
    let mut abroad = dated("2025-12-07", "Liabilities:Card", "Abroad", "-15.00");
    for line in abroad["postings"].as_array_mut().expect("lines") {
        line["amount"]["currency"] = json!("EUR");
    }
    let abroad = entered(&node, abroad).await;
    let body = set(&node, OPERATOR, &[(&charge, 1, true), (&abroad, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][1]["ok"], true, "{body}");
    let card = |currency: Option<&str>| {
        json!({ "account": "Liabilities:Card", "currency": currency, "date": "2025-12-31",
            "ending": "-15.00" })
    };
    for (currency, expected) in [(None, "CURRENCY_NEEDED"), (Some("eur"), "INVALID_INPUT")] {
        let body = send_as(&node, &reader, RECONCILING, card(currency)).await;
        assert_eq!(code(&body), expected, "{body}");
    }
    let said = asked(&reader, card(Some("EUR"))).await;
    assert_eq!(said["currency"], "EUR", "{said}");
    let charges = json!({ "count": 1, "total": { "number": "-15.00", "currency": "EUR" } });
    assert_eq!(said["payments"], charges, "{said}");
    assert_eq!(said["deposits"]["count"], 0, "{said}");
    assert_eq!(number(&said["difference"]), of("0"), "{said}");

    // Refused as the call is.
    let many: Vec<Value> = (0..=1_000)
        .map(|line| json!({ "txid": deposit, "line": line }))
        .collect();
    for (variables, expected) in [
        (json!({ "account": "Assets:Nowhere" }), "NO_SUCH_ACCOUNT"),
        (
            json!({ "account": "Expenses:Rent" }),
            "NOT_A_CLEARABLE_ACCOUNT",
        ),
        (
            json!({ "account": BANK, "currency": "EUR" }),
            "CURRENCY_NOT_HELD",
        ),
        (
            json!({ "account": BANK, "leaveOut": many }),
            "INVALID_INPUT",
        ),
    ] {
        let body = send_as(&node, &reader, RECONCILING, variables).await;
        assert_eq!(code(&body), expected, "{body}");
    }
}
