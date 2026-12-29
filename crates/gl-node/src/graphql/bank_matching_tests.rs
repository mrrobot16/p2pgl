//! Matching a bank row to an entry the books have, as a UI calls it
//! (`docs/build-log/018-match-bank-transactions`).

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

async fn send_as(node: &TestNode, key: &str, query: &str, variables: Value) -> Value {
    node.post(key, json!({ "query": query, "variables": variables }))
        .await
        .1
}

const MATCH: &str = "mutation($items: [MatchInput!]!) { matchBankTransactions(items: $items) \
    { transactionId ok txid code } }";

const INBOX: &str = "{ bankInbox { total transactions { transactionId uploadId date \
    amount { number } description payee } } }";

/// 018 unit 1: a bookkeeper matches a statement's row to a cheque entered a
/// week before. The row leaves Pending; the entry is as it was, on its own
/// date, among the entries from the bank, and its bank line, the second,
/// says in its keys which row it is, with the bank's date and words for it;
/// the history says
/// matched. Sent again, the match answers the same entry. A row of another
/// amount finds no line, a row that isn't there is said so, and a read key
/// matches nothing. The entry then follows a bank entry's rules: not voided,
/// its matched line kept by an edit, which may change its words and its
/// date. Deleted, its row waits in Pending again as the bank sent it, with
/// its upload.
///
/// Bug-catch: MB-R11 (the first line taken for a matched row's), MB-R12 (a
/// matched row left in Pending), MB-R13 (a bank's line not marked), MB-R14
/// (a match sent again refused), MB-R15 (a deleted entry's row put back as
/// the entry reads, not as the bank sent it), MB-R16 (a statement's row
/// can't be matched).
#[tokio::test]
async fn a_bookkeeper_matches_a_statements_row_to_an_entry() {
    const BANK: &str = "Assets:Bank";
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in [BANK, "Expenses:Rent"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let grant = "mutation { grantAccess(name: \"Rea\", role: READ) { key } }";
    let body = send_as(&node, OPERATOR, grant, json!({})).await;
    let reader = body["data"]["grantAccess"]["key"].as_str();
    let reader = reader.unwrap_or_else(|| panic!("{body}")).to_owned();

    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    let cheque = json!({ "date": "2026-02-25", "payee": "Landlord", "narration": "Cheque 101",
        "postings": [
            { "account": "Expenses:Rent", "amount": { "number": "900.00", "currency": "USD" } },
            { "account": BANK, "amount": { "number": "-900.00", "currency": "USD" } } ] });
    let body = send_as(&node, OPERATOR, append, json!({ "input": cheque })).await;
    let entered = body["data"]["appendTransaction"]["txid"].clone();
    assert!(entered.is_string(), "{body}");

    let rows = json!([
        { "date": "2026-03-01", "amount": "-900.00", "currency": "USD",
            "description": "CHECK 101" },
        { "date": "2026-03-03", "amount": "-4.50", "currency": "USD", "description": "COFFEE" },
    ]);
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"march.csv\", rows: $rows) { id added } }";
    let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
    let march = body["data"]["uploadBankStatement"]["id"].clone();
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 2, "{body}");
    let inbox = async || {
        let body = send_as(&node, OPERATOR, INBOX, json!({})).await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"]["bankInbox"].clone()
    };
    let page = inbox().await;
    let as_sent = page["transactions"][0].clone();
    let (rent, coffee) = (
        as_sent["transactionId"].clone(),
        page["transactions"][1]["transactionId"].clone(),
    );

    // What can't be matched, and by whom.
    let matched = async |key: &str, row: &Value, entry: &Value| {
        let items = json!({ "items": [{ "transactionId": row, "txid": entry }] });
        send_as(&node, key, MATCH, items).await
    };
    let body = matched(&reader, &rent, &entered).await;
    assert!(
        body["data"].is_null() && body["errors"].is_array(),
        "{body}"
    );
    let code = async |row: &Value, entry: &Value| {
        let body = matched(OPERATOR, row, entry).await;
        body["data"]["matchBankTransactions"][0]["code"].clone()
    };
    assert_eq!(code(&coffee, &entered).await, "NO_MATCHING_LINE");
    assert_eq!(code(&json!("nothing"), &entered).await, "NOT_IN_INBOX");
    let nowhere = json!("0".repeat(64));
    assert_eq!(code(&coffee, &nowhere).await, "NO_SUCH_TRANSACTION");
    assert_eq!(inbox().await["total"], 2);

    // The match.
    let body = matched(OPERATOR, &rent, &entered).await;
    let made = body["data"]["matchBankTransactions"][0].clone();
    assert_eq!(made["ok"], true, "{body}");
    let current = made["txid"].clone();
    assert_ne!(current, entered, "a new version");
    let page = inbox().await;
    assert_eq!(page["total"], 1, "{page}");
    assert_eq!(page["transactions"][0]["transactionId"], coffee);
    for from in [&entered, &current] {
        let body = matched(OPERATOR, &rent, from).await;
        let again = &body["data"]["matchBankTransactions"][0];
        assert_eq!(
            json!([again["ok"], again["txid"]]),
            json!([true, current]),
            "{body}"
        );
    }
    let shown = "query($txid: TxId!) { transaction(txid: $txid) { date payee narration links \
        postings { account amount { number } bankLine \
            metadata { key value } } } \
        entryHistory(txid: $txid) { changes { kind } } \
        journalPage(fromBank: true) { total } journal { narration } \
        account(name: \"Assets:Bank\") { balances { number } } }";
    let body = send_as(&node, OPERATOR, shown, json!({ "txid": current })).await;
    assert!(body["errors"].is_null(), "{body}");
    let link = format!("bankfile-{}", rent.as_str().expect("an id"));
    let row = json!([
        { "key": "bank-date", "value": "2026-03-01" },
        { "key": "bank-description", "value": "CHECK 101" },
        { "key": "bank-row", "value": link },
    ]);
    let entry = json!({ "date": "2026-02-25", "payee": "Landlord", "narration": "Cheque 101",
        "links": [link], "postings": [
            { "account": "Expenses:Rent", "amount": { "number": "900.00" },
                "bankLine": false, "metadata": [] },
            { "account": BANK, "amount": { "number": "-900.00" },
                "bankLine": true, "metadata": row },
        ] });
    let data = &body["data"];
    assert_eq!(data["transaction"], entry, "{body}");
    assert_eq!(
        data["entryHistory"]["changes"],
        json!([{ "kind": "MATCHED" }])
    );
    assert_eq!(data["journalPage"]["total"], 1, "{body}");
    assert_eq!(data["journal"], json!([{ "narration": "Cheque 101" }]));
    // A second row finds a line only on its own account, of its amount:
    // this one is of another amount.
    let body = matched(OPERATOR, &coffee, &current).await;
    let second = &body["data"]["matchBankTransactions"][0]["code"];
    assert_eq!(second, "NO_MATCHING_LINE", "{body}");
    assert_eq!(
        data["account"]["balances"][0]["number"], "-900.00",
        "{body}"
    );

    // A bank entry's rules: not voided; its words and date edited, its
    // matched line not.
    let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok code } }";
    let body = send_as(&node, OPERATOR, void, json!({ "txids": [current] })).await;
    let refused = json!({ "ok": false, "code": "NOT_VOIDABLE" });
    assert_eq!(body["data"]["voidTransactions"][0], refused, "{body}");
    let edit = "mutation($txid: TxId!, $input: TransactionInput!) \
        { editTransaction(txid: $txid, input: $input) { txid } }";
    let edited = |date: &str, number: &str| {
        json!({ "date": date, "payee": "Landlord", "narration": "March rent",
            "links": [link], "postings": [
                { "account": "Expenses:Rent",
                    "amount": { "number": number, "currency": "USD" } },
                { "account": BANK,
                    "amount": { "number": format!("-{number}"), "currency": "USD" } } ] })
    };
    let sent = json!({ "txid": current, "input": edited("2026-02-25", "899.00") });
    let body = send_as(&node, OPERATOR, edit, sent).await;
    let code = &body["errors"][0]["extensions"]["code"];
    assert_eq!(code, "BANK_LINE_CHANGED", "{body}");
    let sent = json!({ "txid": current, "input": edited("2026-02-24", "900.00") });
    let body = send_as(&node, OPERATOR, edit, sent).await;
    let current = body["data"]["editTransaction"]["txid"].clone();
    assert!(current.is_string(), "{body}");
    let body = send_as(&node, OPERATOR, shown, json!({ "txid": current })).await;
    let line = &body["data"]["transaction"]["postings"][1];
    assert_eq!(line["metadata"], row, "{body}");
    assert_eq!(body["data"]["transaction"]["date"], "2026-02-24", "{body}");

    // Deleted: its row waits again, as the bank sent it, with its upload.
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) \
        { ok code bankOutcome } }";
    let body = send_as(
        &node,
        OPERATOR,
        delete,
        json!({ "items": [{ "txid": current }] }),
    )
    .await;
    let back = json!({ "ok": true, "code": null, "bankOutcome": "IN_INBOX" });
    assert_eq!(body["data"]["deleteTransactions"][0], back, "{body}");
    let page = inbox().await;
    assert_eq!(page["total"], 2, "{page}");
    assert_eq!(page["transactions"][0], as_sent, "{page}");
    assert_eq!(as_sent["uploadId"], march);
}

/// 018 unit 2: a bookkeeper takes a match off. The row waits in Pending
/// again as the bank sent it, with its upload, and the entry is as it was
/// before the match, with no link and no bank line; its history says
/// matched and unmatched. Sent again, the unmatch answers the same entry.
/// Only a match comes off: not a row the entry doesn't have, nor the row
/// an entry was booked from. The row is matched again; the entry deleted,
/// the row is booked from Pending as a new entry, not the deleted one
/// continued; and the deleted entry, restored, comes back without the row
/// the new entry has.
///
/// Bug-catch: MB-R24 (a match taken off leaves its link), MB-R27 (an
/// unmatch sent again not known), MB-R28 (a restored entry keeps a row
/// another entry has), MB-R30 (a row whose match is off not put back),
/// MB-R31 (a matched row booked as its deleted entry continued).
#[tokio::test]
async fn a_bookkeeper_takes_a_match_off_and_books_the_row_as_new() {
    const BANK: &str = "Assets:Bank";
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in [BANK, "Expenses:Rent"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    let cheque = json!({ "date": "2026-02-25", "payee": "Landlord", "narration": "Cheque 101",
        "postings": [
            { "account": "Expenses:Rent", "amount": { "number": "900.00", "currency": "USD" } },
            { "account": BANK, "amount": { "number": "-900.00", "currency": "USD" } } ] });
    let body = send_as(&node, OPERATOR, append, json!({ "input": cheque })).await;
    let entered = body["data"]["appendTransaction"]["txid"].clone();
    let rows = json!([{ "date": "2026-03-01", "amount": "-900.00", "currency": "USD",
        "description": "CHECK 101" }]);
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"march.csv\", rows: $rows) { added } }";
    let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");
    let inbox = async || {
        let body = send_as(&node, OPERATOR, INBOX, json!({})).await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"]["bankInbox"].clone()
    };
    let as_sent = inbox().await["transactions"][0].clone();
    let rent = as_sent["transactionId"].clone();
    let matched = async |entry: &Value| {
        let items = json!({ "items": [{ "transactionId": rent, "txid": entry }] });
        let body = send_as(&node, OPERATOR, MATCH, items).await;
        let made = body["data"]["matchBankTransactions"][0].clone();
        assert_eq!(made["ok"], true, "{body}");
        made["txid"].clone()
    };
    let current = matched(&entered).await;
    assert_eq!(inbox().await["total"], 0);

    let unmatch = "mutation($items: [UnmatchInput!]!) { unmatchBankTransactions(items: $items) \
        { txid ok code currentTxid bankOutcome } }";
    let unmatched = async |entry: &Value, row: &Value| {
        let items = json!({ "items": [{ "txid": entry, "transactionId": row }] });
        let body = send_as(&node, OPERATOR, unmatch, items).await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"]["unmatchBankTransactions"][0].clone()
    };
    let refused = unmatched(&current, &json!("nothing")).await;
    assert_eq!(
        json!([refused["ok"], refused["code"]]),
        json!([false, "NOT_MATCHED"])
    );
    let nowhere = json!("0".repeat(64));
    assert_eq!(
        unmatched(&nowhere, &rent).await["code"],
        "NO_SUCH_TRANSACTION"
    );

    let off = unmatched(&current, &rent).await;
    let free = off["currentTxid"].clone();
    let back = json!({ "txid": current, "ok": true, "code": null, "currentTxid": free,
        "bankOutcome": "IN_INBOX" });
    assert_eq!(off, back);
    let page = inbox().await;
    assert_eq!(page["total"], 1, "{page}");
    assert_eq!(page["transactions"][0], as_sent, "{page}");
    let shown = "query($txid: TxId!) { transaction(txid: $txid) { entryId date narration links \
        postings { bankLine metadata { key } } } \
        entryHistory(txid: $txid) { changes { kind } } \
        journalPage(fromBank: true) { total } deletedEntries { total } journal { narration } }";
    let body = send_as(&node, OPERATOR, shown, json!({ "txid": free })).await;
    assert!(body["errors"].is_null(), "{body}");
    let plain = json!([
        { "bankLine": false, "metadata": [] },
        { "bankLine": false, "metadata": [] },
    ]);
    let entry = &body["data"]["transaction"];
    assert_eq!(
        json!([entry["links"], entry["postings"]]),
        json!([[], plain]),
        "{body}"
    );
    assert_eq!(
        json!([entry["date"], entry["narration"]]),
        json!(["2026-02-25", "Cheque 101"])
    );
    let kinds = json!([{ "kind": "MATCHED" }, { "kind": "UNMATCHED" }]);
    assert_eq!(body["data"]["entryHistory"]["changes"], kinds, "{body}");
    assert_eq!(body["data"]["journalPage"]["total"], 0, "{body}");
    let cheque_entry = entry["entryId"].clone();
    // Sent again from the version it was made from: the same answer. From
    // the entry as it is now: nothing to take off.
    assert_eq!(unmatched(&current, &rent).await["currentTxid"], free);
    assert_eq!(unmatched(&free, &rent).await["code"], "NOT_MATCHED");

    // Matched again, then deleted: the row waits, and is booked as a new
    // entry, which the deleted one is not.
    let current = matched(&free).await;
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) \
        { ok bankOutcome } }";
    let body = send_as(
        &node,
        OPERATOR,
        delete,
        json!({ "items": [{ "txid": current }] }),
    )
    .await;
    let gone = json!({ "ok": true, "bankOutcome": "IN_INBOX" });
    assert_eq!(body["data"]["deleteTransactions"][0], gone, "{body}");
    let classify = "mutation($items: [ClassifyInput!]!) { classifyBankTransactions(items: $items) \
        { ok txid code } }";
    let items = json!({ "items": [{ "transactionId": rent, "account": "Expenses:Rent" }] });
    let body = send_as(&node, OPERATOR, classify, items).await;
    let booked = body["data"]["classifyBankTransactions"][0].clone();
    assert_eq!(booked["ok"], true, "{body}");
    let body = send_as(&node, OPERATOR, shown, json!({ "txid": booked["txid"] })).await;
    let entry = &body["data"]["transaction"];
    assert_ne!(entry["entryId"], cheque_entry, "{body}");
    assert_eq!(
        json!([entry["date"], entry["narration"]]),
        json!(["2026-03-01", "CHECK 101"])
    );
    assert_eq!(body["data"]["deletedEntries"]["total"], 1, "{body}");
    assert_eq!(
        body["data"]["journal"],
        json!([{ "narration": "CHECK 101" }])
    );
    // An entry booked from a row has no match to take off.
    assert_eq!(
        unmatched(&booked["txid"], &rent).await["code"],
        "NOT_MATCHED"
    );

    // The deleted cheque entry restored: without the row the new entry has.
    let restore = "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) \
        { ok currentTxid } }";
    let body = send_as(&node, OPERATOR, restore, json!({ "txids": [current] })).await;
    let restored = body["data"]["restoreTransactions"][0].clone();
    assert_eq!(restored["ok"], true, "{body}");
    let body = send_as(
        &node,
        OPERATOR,
        shown,
        json!({ "txid": restored["currentTxid"] }),
    )
    .await;
    let entry = &body["data"]["transaction"];
    assert_eq!(entry["entryId"], cheque_entry, "{body}");
    assert_eq!(
        json!([entry["links"], entry["postings"]]),
        json!([[], plain]),
        "{body}"
    );
    assert_eq!(body["data"]["journalPage"]["total"], 1, "{body}");
    assert_eq!(inbox().await["total"], 0);
}

/// 018 unit 3: a transfer between two bank accounts is one entry, and takes
/// the row each account's bank shows. With one side matched, a row alike on
/// that account, of the statement the matched row came by, looks like
/// nothing the books lack a row for, and finds no line; of another
/// statement it is that payment sent again when it is of the bank's day
/// for the row, and nothing when it is of the entry's own day (021); the other side is matched by a call that names the entry as it was
/// sent, twice. Both lines are the bank's. Deleted, both rows wait again,
/// and the delete says where each went; restored, both leave; deleted with
/// `excludeFromInbox`, both are among the ignored.
///
/// Bug-catch: MB-R40 (only an entry's first row put back), MB-R41 (a second
/// row settled with the first), MB-R42 (a restore taking one row out),
/// MB-R43 (a delete not saying where each row went), MB-R45 (a call's later
/// item not matched to the entry as it is by then), MB-R47 (a matched line
/// that isn't first taken for no bank's), MB-R51 (a call sent again whose
/// later item isn't matched to the entry as it is).
#[tokio::test]
async fn a_transfer_takes_a_row_from_each_account() {
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in ["Assets:Bank", "Assets:Savings"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    let transfer = json!({ "date": "2026-03-09", "narration": "To savings", "postings": [
        { "account": "Assets:Bank", "amount": { "number": "-500.00", "currency": "USD" } },
        { "account": "Assets:Savings", "amount": { "number": "500.00", "currency": "USD" } } ] });
    let body = send_as(&node, OPERATOR, append, json!({ "input": transfer })).await;
    let entered = body["data"]["appendTransaction"]["txid"].clone();
    let upload = "mutation($account: String!, $rows: [StatementRow!]!) { uploadBankStatement(\
        ledgerAccount: $account, name: \"march.csv\", rows: $rows) { added } }";
    let uploaded = async |account: &str, rows: Value| {
        let sent = json!({ "account": account, "rows": rows });
        let body = send_as(&node, OPERATOR, upload, sent).await;
        assert!(body["errors"].is_null(), "{body}");
    };
    let row = |date: &str, number: &str, description: &str| {
        json!([{ "date": date, "amount": number, "currency": "USD",
            "description": description }])
    };
    uploaded("Assets:Bank", row("2026-03-10", "-500.00", "TO SAVINGS")).await;
    uploaded(
        "Assets:Savings",
        row("2026-03-11", "500.00", "FROM CHECKING"),
    )
    .await;
    let inbox = "{ bankInbox { total transactions { transactionId description \
        possibleDuplicate { txid } } } }";
    let waiting = async || {
        let body = send_as(&node, OPERATOR, inbox, json!({})).await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"]["bankInbox"].clone()
    };
    let page = waiting().await;
    let of = |page: &Value, description: &str| {
        let rows = page["transactions"].as_array().expect("rows");
        let row = rows.iter().find(|row| row["description"] == description);
        row.unwrap_or_else(|| panic!("{description}: {page}"))
            .clone()
    };
    let (bank_row, savings_row) = (
        of(&page, "TO SAVINGS")["transactionId"].clone(),
        of(&page, "FROM CHECKING")["transactionId"].clone(),
    );
    let matched = async |items: Value| {
        let body = send_as(&node, OPERATOR, MATCH, json!({ "items": items })).await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"]["matchBankTransactions"].clone()
    };

    // The savings side first: its line, the second, is the bank's then, so
    // a row alike on that account is another payment.
    let made = matched(json!([{ "transactionId": savings_row, "txid": entered }])).await;
    assert_eq!(made[0]["ok"], true, "{made}");
    let one_side = made[0]["txid"].clone();
    // Alike by the bank's own date for the row, the 11th, and of the
    // statement the matched row came by (021).
    let uploads = "{ statementUploads { id ledgerAccount } }";
    let body = send_as(&node, OPERATOR, uploads, json!({})).await;
    let listed = body["data"]["statementUploads"]
        .as_array()
        .expect("uploads");
    let mut of_savings = listed.iter();
    let of_savings = of_savings.find(|upload| upload["ledgerAccount"] == "Assets:Savings");
    let of_savings = of_savings.unwrap_or_else(|| panic!("{body}"))["id"].clone();
    let going_on = "mutation($rows: [StatementRow!]!, $upload: String) { uploadBankStatement(\
        ledgerAccount: \"Assets:Savings\", name: \"march.csv\", rows: $rows, uploadId: $upload) \
        { added } }";
    let sent = json!({ "rows": row("2026-03-11", "500.00", "ALIKE"), "upload": of_savings });
    let body = send_as(&node, OPERATOR, going_on, sent).await;
    // The upload's second row.
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 2, "{body}");
    let alike = of(&waiting().await, "ALIKE");
    assert_eq!(alike["possibleDuplicate"], Value::Null, "{alike}");
    // By another statement: a row of the entry's own day is no row of its,
    // and one of the bank's day is the payment sent again.
    uploaded(
        "Assets:Savings",
        row("2026-03-09", "500.00", "ON THE ENTRY'S DAY"),
    )
    .await;
    uploaded("Assets:Savings", row("2026-03-11", "500.00", "SENT AGAIN")).await;
    let page = waiting().await;
    let on_its_day = of(&page, "ON THE ENTRY'S DAY");
    assert_eq!(on_its_day["possibleDuplicate"], Value::Null, "{page}");
    let sent_again = of(&page, "SENT AGAIN");
    let marked = json!({ "txid": one_side });
    assert_eq!(sent_again["possibleDuplicate"], marked, "{page}");
    let no_line = matched(json!([{ "transactionId": alike["transactionId"],
        "txid": one_side }]))
    .await;
    assert_eq!(no_line[0]["code"], "NO_MATCHING_LINE", "{no_line}");

    // Taken off, and both sides matched by one call that names the entry as
    // it was before either.
    let unmatch = "mutation($items: [UnmatchInput!]!) { unmatchBankTransactions(items: $items) \
        { ok currentTxid } }";
    let items = json!({ "items": [{ "txid": one_side, "transactionId": savings_row }] });
    let body = send_as(&node, OPERATOR, unmatch, items).await;
    let free = body["data"]["unmatchBankTransactions"][0]["currentTxid"].clone();
    assert!(free.is_string(), "{body}");
    let made = matched(json!([
        { "transactionId": bank_row, "txid": free },
        { "transactionId": savings_row, "txid": free },
    ]))
    .await;
    assert_eq!(
        json!([made[0]["ok"], made[1]["ok"]]),
        json!([true, true]),
        "{made}"
    );
    assert_ne!(made[0]["txid"], made[1]["txid"]);
    // One side off again, and the same call sent again: the side still
    // matched answers the entry as it is, and the other is matched to that.
    let items = json!({ "items": [{ "txid": made[1]["txid"], "transactionId": savings_row }] });
    let body = send_as(&node, OPERATOR, unmatch, items).await;
    let one_off = body["data"]["unmatchBankTransactions"][0]["currentTxid"].clone();
    assert!(one_off.is_string(), "{body}");
    let made = matched(json!([
        { "transactionId": bank_row, "txid": free },
        { "transactionId": savings_row, "txid": free },
    ]))
    .await;
    assert_eq!(
        json!([made[0]["ok"], made[0]["txid"], made[1]["ok"]]),
        json!([true, one_off, true]),
        "{made}"
    );
    let current = made[1]["txid"].clone();
    let shown = "query($txid: TxId!) { transaction(txid: $txid) { date links \
        postings { account bankLine metadata { key value } } } }";
    let body = send_as(&node, OPERATOR, shown, json!({ "txid": current })).await;
    let entry = &body["data"]["transaction"];
    let link = |row: &Value| format!("bankfile-{}", row.as_str().expect("an id"));
    let line = |account: &str, date: &str, description: &str, row: &Value| {
        json!({ "account": account, "bankLine": true, "metadata": [
            { "key": "bank-date", "value": date },
            { "key": "bank-description", "value": description },
            { "key": "bank-row", "value": link(row) },
        ] })
    };
    let both = json!([
        line("Assets:Bank", "2026-03-10", "TO SAVINGS", &bank_row),
        line(
            "Assets:Savings",
            "2026-03-11",
            "FROM CHECKING",
            &savings_row
        ),
    ]);
    assert_eq!(entry["postings"], both, "{body}");
    assert_eq!(entry["date"], "2026-03-09", "{body}");
    assert_eq!(entry["links"].as_array().map(Vec::len), Some(2), "{body}");
    // ALIKE and the two rows sent after it wait.
    assert_eq!(waiting().await["total"], 3);

    // Deleted: both rows wait again, and the delete says where each went.
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) \
        { ok bankOutcome bankOutcomes { transactionId outcome } } }";
    let deleted = async |entry: &Value, exclude: bool| {
        let items = json!({ "items": [{ "txid": entry, "excludeFromInbox": exclude }] });
        let body = send_as(&node, OPERATOR, delete, items).await;
        let deletion = body["data"]["deleteTransactions"][0].clone();
        assert_eq!(deletion["ok"], true, "{body}");
        let rows = deletion["bankOutcomes"].as_array().expect("rows");
        let mut rows: Vec<(String, String)> = rows
            .iter()
            .map(|row| {
                let text = |key: &str| row[key].as_str().unwrap_or_default().to_owned();
                (text("transactionId"), text("outcome"))
            })
            .collect();
        rows.sort();
        (deletion["bankOutcome"].clone(), rows)
    };
    let each = |outcome: &str| {
        let mut rows: Vec<(String, String)> = [&bank_row, &savings_row]
            .iter()
            .map(|row| (row.as_str().expect("an id").to_owned(), outcome.to_owned()))
            .collect();
        rows.sort();
        rows
    };
    let (outcome, rows) = deleted(&current, false).await;
    assert_eq!((outcome, rows), (json!("IN_INBOX"), each("IN_INBOX")));
    assert_eq!(waiting().await["total"], 5);

    // Restored: both leave. Deleted and excluded: both among the ignored.
    let restore = "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) \
        { ok currentTxid } }";
    let body = send_as(&node, OPERATOR, restore, json!({ "txids": [current] })).await;
    let restored = body["data"]["restoreTransactions"][0]["currentTxid"].clone();
    assert!(restored.is_string(), "{body}");
    assert_eq!(waiting().await["total"], 3);
    let (outcome, rows) = deleted(&restored, true).await;
    assert_eq!((outcome, rows), (json!("EXCLUDED"), each("EXCLUDED")));
    assert_eq!(waiting().await["total"], 3);
    let ignored = "{ ignoredBankTransactions { total } }";
    let body = send_as(&node, OPERATOR, ignored, json!({})).await;
    assert_eq!(
        body["data"]["ignoredBankTransactions"]["total"], 2,
        "{body}"
    );
}

/// 018 unit 4: Pending says which entries a row may be. A statement's row
/// for a cheque is suggested the three entries nearest its date that it
/// could be matched to, the nearest first and, of two as near, the earlier;
/// a fourth is left to the search. Never an entry dated more than ten days
/// away, one on another account, a voided one, or one whose line has a row
/// already. `suggested` gives only the rows with a suggestion, and counts
/// them, whatever the page. *Find other match* lists every entry the row
/// could be matched to, of any date, by dates and by words, with its total.
/// What is suggested is what a match takes: on the line it says.
///
/// A row at zero is suggested nothing, and its search never lists a voided
/// entry, whose lines are all at zero. The tenth day counts and the
/// eleventh doesn't, for a later row as for an earlier; an entry with two
/// lines alike is offered once.
///
/// Bug-catch: MB-R2 (an entry whose line has a row suggested again), MB-R52
/// (a voided entry listed for a row at zero), MB-R53 (an entry of any date
/// suggested), MB-R54 (the first three of the journal, not the nearest),
/// MB-R55 (`suggested` gives every row), MB-R56 (the search narrows
/// nothing), MB-R57 (the candidates in the journal's order), MB-R58 (a read
/// key reads the candidates), MB-R59 (the dates narrow nothing), MB-R60 (a
/// row at zero suggested an entry), MB-R61 (a candidate's line said to be
/// the first), MB-R63 (the tenth day left out), MB-R64 (the days read from
/// the first row's alone), MB-R65 (an entry with two lines alike offered
/// twice), MB-R66 (a candidate's lines never given), MB-R67 (nor a
/// suggestion's).
#[tokio::test]
async fn a_row_is_suggested_the_entries_it_could_be() {
    const BANK: &str = "Assets:Bank";
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in [BANK, "Assets:Savings", "Expenses:Rent", "Expenses:Office"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let grant = "mutation { grantAccess(name: \"Rea\", role: READ) { key } }";
    let body = send_as(&node, OPERATOR, grant, json!({})).await;
    let reader = body["data"]["grantAccess"]["key"].as_str();
    let reader = reader.unwrap_or_else(|| panic!("{body}")).to_owned();

    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    let entered = async |date: &str, payee: &str, narration: &str, lines: [(&str, &str); 2]| {
        let lines: Vec<Value> = lines
            .iter()
            .map(|(account, number)| {
                json!({ "account": account, "amount": { "number": number, "currency": "USD" } })
            })
            .collect();
        let entry = json!({ "date": date, "payee": payee, "narration": narration,
            "postings": lines });
        let body = send_as(&node, OPERATOR, append, json!({ "input": entry })).await;
        let entered = body["data"]["appendTransaction"]["txid"].clone();
        assert!(entered.is_string(), "{body}");
        entered
    };
    let rent = [("Expenses:Rent", "900.00"), (BANK, "-900.00")];
    let four_before = entered("2026-02-25", "Landlord", "Cheque 101", rent).await;
    let one_after = entered("2026-03-02", "Landlord", "Cheque 102", rent).await;
    let four_after = entered("2026-03-05", "Estate office", "Rent, the flat", rent).await;
    let seven_after = entered("2026-03-08", "Landlord", "Rent, the garage", rent).await;
    let far = entered("2026-03-20", "Estate office", "Rent, the store", rent).await;
    // Never suggested: another account's, and a voided one.
    let savings = [("Expenses:Rent", "900.00"), ("Assets:Savings", "-900.00")];
    entered("2026-03-01", "Landlord", "From savings", savings).await;
    let voided = entered("2026-03-01", "Landlord", "Written in error", rent).await;
    let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok } }";
    let body = send_as(&node, OPERATOR, void, json!({ "txids": [voided] })).await;
    assert_eq!(body["data"]["voidTransactions"][0]["ok"], true, "{body}");
    // The stationer's is nineteen days from its row.
    let paper = [("Expenses:Office", "75.00"), (BANK, "-75.00")];
    let stationer = entered("2026-03-20", "Stationer", "Paper", paper).await;
    // The fee's row is of the 25th: two charges entered as one the day
    // before, one ten days after, one eleven.
    let twice = json!({ "date": "2026-03-24", "narration": "Fees, two", "postings": [
        { "account": BANK, "amount": { "number": "-12.00", "currency": "USD" } },
        { "account": BANK, "amount": { "number": "-12.00", "currency": "USD" } },
        { "account": "Expenses:Office", "amount": { "number": "24.00", "currency": "USD" } } ] });
    let body = send_as(&node, OPERATOR, append, json!({ "input": twice })).await;
    let twice = body["data"]["appendTransaction"]["txid"].clone();
    assert!(twice.is_string(), "{body}");
    let fee = [("Expenses:Office", "12.00"), (BANK, "-12.00")];
    let tenth_day = entered("2026-04-04", "Bank", "Fee", fee).await;
    entered("2026-04-05", "Bank", "Fee, late", fee).await;
    // A line at zero on the bank account, of an entry that isn't voided.
    let at_zero = json!({ "date": "2026-03-01", "narration": "Fee waived", "postings": [
        { "account": BANK, "amount": { "number": "0.00", "currency": "USD" } },
        { "account": "Expenses:Office", "amount": { "number": "5.00", "currency": "USD" } },
        { "account": "Assets:Savings", "amount": { "number": "-5.00", "currency": "USD" } } ] });
    let body = send_as(&node, OPERATOR, append, json!({ "input": at_zero })).await;
    let waived = body["data"]["appendTransaction"]["txid"].clone();
    assert!(waived.is_string(), "{body}");

    let row = |date: &str, number: &str, description: &str| json!({ "date": date, "amount": number, "currency": "USD", "description": description });
    let rows = json!([
        row("2026-03-01", "-900.00", "CHECK 101"),
        row("2026-03-01", "-900.00", "CHECK 102"),
        row("2026-03-01", "-75.00", "STATIONER"),
        row("2026-03-25", "-12.00", "BANK FEE"),
        row("2026-03-01", "0.00", "FEE WAIVED"),
    ]);
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"march.csv\", rows: $rows) { added } }";
    let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 5, "{body}");

    let inbox = async |arguments: &str| {
        let query = format!(
            "{{ bankInbox{arguments} {{ total transactions {{ transactionId description \
             suggestedMatches {{ txid date payee narration line \
             postings {{ account bankLine }} }} }} }} }}"
        );
        let body = send_as(&node, OPERATOR, &query, json!({})).await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"]["bankInbox"].clone()
    };
    let of = |page: &Value, description: &str| {
        let rows = page["transactions"].as_array().expect("rows");
        let mut rows = rows.iter();
        let row = rows.find(|row| row["description"] == description);
        row.unwrap_or_else(|| panic!("{description}: {page}"))
            .clone()
    };
    let suggested = |row: &Value| -> Vec<Value> {
        let matches = row["suggestedMatches"].as_array().expect("a list");
        matches.iter().map(|entry| entry["txid"].clone()).collect()
    };

    // Every row, each with what it is suggested.
    let page = inbox("").await;
    assert_eq!(page["total"], 5, "{page}");
    assert!(suggested(&of(&page, "FEE WAIVED")).is_empty(), "{page}");
    let zero_row = of(&page, "FEE WAIVED")["transactionId"].clone();
    let nearest = vec![one_after.clone(), four_before.clone(), four_after.clone()];
    let (first, second) = (of(&page, "CHECK 101"), of(&page, "CHECK 102"));
    assert_eq!(suggested(&first), nearest, "{first}");
    assert_eq!(suggested(&second), nearest, "{second}");
    assert!(suggested(&of(&page, "STATIONER")).is_empty(), "{page}");
    let fees = of(&page, "BANK FEE");
    assert_eq!(suggested(&fees), vec![twice.clone(), tenth_day.clone()]);
    assert_eq!(fees["suggestedMatches"][0]["line"], 0, "{fees}");
    let cheque = &first["suggestedMatches"][0];
    let shown = json!({ "txid": one_after, "date": "2026-03-02", "payee": "Landlord",
        "narration": "Cheque 102", "line": 1,
        "postings": [{ "account": "Expenses:Rent", "bankLine": false },
            { "account": BANK, "bankLine": false }] });
    assert_eq!(cheque, &shown);

    // Only the rows with a suggestion, counted whatever the page.
    let page = inbox("(suggested: true)").await;
    assert_eq!(page["total"], 3, "{page}");
    assert_eq!(page["transactions"].as_array().map(Vec::len), Some(3));
    let page = inbox("(suggested: true, first: 1, offset: 1)").await;
    assert_eq!(page["total"], 3, "{page}");
    let rows = page["transactions"].as_array().expect("rows");
    assert_eq!(rows.len(), 1, "{page}");
    assert_eq!(suggested(&rows[0]), nearest, "{page}");

    // Find other match: every entry the row could be, of any date.
    let candidates = "query($row: String!, $from: Date, $to: Date, $search: String, \
        $first: Int = 50, $offset: Int = 0) { bankMatchCandidates(transactionId: $row, from: $from, \
        to: $to, search: $search, first: $first, offset: $offset) \
        { total candidates { txid line postings { account } } } }";
    let found = async |key: &str, row: &Value, narrowed: Value| {
        let mut sent = narrowed;
        sent["row"] = row.clone();
        send_as(&node, key, candidates, sent).await
    };
    let listed = async |row: &Value, narrowed: Value| -> (Value, Vec<Value>) {
        let body = found(OPERATOR, row, narrowed).await;
        assert!(body["errors"].is_null(), "{body}");
        let page = &body["data"]["bankMatchCandidates"];
        let entries = page["candidates"].as_array().expect("a list");
        let entries = entries.iter().map(|entry| entry["txid"].clone());
        (page["total"].clone(), entries.collect())
    };
    let (rent_row, other_row) = (
        first["transactionId"].clone(),
        second["transactionId"].clone(),
    );
    let every = vec![
        one_after.clone(),
        four_before.clone(),
        four_after.clone(),
        seven_after.clone(),
        far.clone(),
    ];
    assert_eq!(listed(&rent_row, json!({})).await, (json!(5), every));
    let page = listed(&rent_row, json!({ "first": 2, "offset": 1 })).await;
    assert_eq!(
        page,
        (json!(5), vec![four_before.clone(), four_after.clone()])
    );
    let words = listed(&rent_row, json!({ "search": "CHEQUE" })).await;
    assert_eq!(
        words,
        (json!(2), vec![one_after.clone(), four_before.clone()])
    );
    let payee = listed(&rent_row, json!({ "search": " estate " })).await;
    assert_eq!(payee, (json!(2), vec![four_after.clone(), far.clone()]));
    let dated = json!({ "from": "2026-03-05", "to": "2026-03-08" });
    let dated = listed(&rent_row, dated).await;
    assert_eq!(
        dated,
        (json!(2), vec![four_after.clone(), seven_after.clone()])
    );
    let paper_row = of(&inbox("").await, "STATIONER")["transactionId"].clone();
    assert_eq!(
        listed(&paper_row, json!({})).await,
        (json!(1), vec![stationer])
    );
    assert_eq!(listed(&zero_row, json!({})).await, (json!(1), vec![waived]));
    let body = found(OPERATOR, &paper_row, json!({})).await;
    let lines = &body["data"]["bankMatchCandidates"]["candidates"][0]["postings"];
    let both = json!([{ "account": "Expenses:Office" }, { "account": BANK }]);
    assert_eq!(lines, &both, "{body}");
    // Not for a read key, nor for a row that doesn't wait.
    let body = found(&reader, &rent_row, json!({})).await;
    assert!(
        body["data"].is_null() && body["errors"].is_array(),
        "{body}"
    );
    let body = found(OPERATOR, &json!("nothing"), json!({})).await;
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "NOT_IN_INBOX",
        "{body}"
    );

    // What is suggested is what a match takes, on the line it says. Its line
    // has a row from then on: the entry is the other row's no more.
    let items = json!({ "items": [{ "transactionId": other_row, "txid": one_after }] });
    let body = send_as(&node, OPERATOR, MATCH, items).await;
    let made = body["data"]["matchBankTransactions"][0].clone();
    assert_eq!(made["ok"], true, "{body}");
    let lines = "query($txid: TxId!) { transaction(txid: $txid) { postings { bankLine } } }";
    let body = send_as(&node, OPERATOR, lines, json!({ "txid": made["txid"] })).await;
    let lines = &body["data"]["transaction"]["postings"];
    assert_eq!(lines[1]["bankLine"], true, "{body}");
    let page = inbox("(suggested: true)").await;
    assert_eq!(page["total"], 2, "{page}");
    let left = vec![four_before.clone(), four_after.clone(), seven_after.clone()];
    assert_eq!(suggested(&of(&page, "CHECK 101")), left, "{page}");
    let (total, entries) = listed(&rent_row, json!({})).await;
    assert_eq!((total, entries.len()), (json!(4), 4));
    let body = found(OPERATOR, &other_row, json!({})).await;
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "NOT_IN_INBOX",
        "{body}"
    );
    // Nor for a row among the ignored.
    let ignore = "mutation($row: String!) { ignoreBankTransactions(items: \
        [{ transactionId: $row }]) { ok } }";
    let body = send_as(&node, OPERATOR, ignore, json!({ "row": paper_row })).await;
    assert_eq!(
        body["data"]["ignoreBankTransactions"][0]["ok"], true,
        "{body}"
    );
    let body = found(OPERATOR, &paper_row, json!({})).await;
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "NOT_IN_INBOX",
        "{body}"
    );
}

/// 018 unit 5: an entry whose bank line was written without its amount, as
/// a Beancount file often has it, has that amount in the books, so a row
/// finds it: entered through the API, and brought by an import.
///
/// Bug-catch: MB-R69 (a line written without its amount not given one: the
/// entry isn't taken, and nothing is there for a row to be matched to). No
/// code of 018 fills the amount in; this holds matching to what does.
#[tokio::test]
async fn an_entry_written_without_its_bank_amount_is_matched() {
    const BANK: &str = "Assets:Bank";
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in [BANK, "Expenses:Rent"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    let typed = json!({ "date": "2026-03-01", "narration": "Typed", "postings": [
        { "account": "Expenses:Rent", "amount": { "number": "900.00", "currency": "USD" } },
        { "account": BANK } ] });
    let body = send_as(&node, OPERATOR, append, json!({ "input": typed })).await;
    let typed = body["data"]["appendTransaction"]["txid"].clone();
    assert!(typed.is_string(), "{body}");
    let begin = "mutation { beginImport(name: \"old.bean\", source: \"bean\") }";
    let body = send_as(&node, OPERATOR, begin, json!({})).await;
    let import = body["data"]["beginImport"].clone();
    let text = "2026-03-02 * \"Imported\"\n  Expenses:Rent  40 USD\n  Assets:Bank\n";
    let add =
        "mutation($id: String!, $text: String!) { addToImport(id: $id, part: 1, text: $text) \
        finishImport(id: $id) { refusedTotal } approveImport(id: $id) { entered } }";
    let body = send_as(&node, OPERATOR, add, json!({ "id": import, "text": text })).await;
    assert_eq!(body["data"]["approveImport"]["entered"], 1, "{body}");

    let rows = json!([
        { "date": "2026-03-01", "amount": "-900.00", "currency": "USD", "description": "RENT" },
        { "date": "2026-03-02", "amount": "-40.00", "currency": "USD", "description": "OLD" },
    ]);
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"march.csv\", rows: $rows) { added } }";
    let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 2, "{body}");
    let inbox = "{ bankInbox(suggested: true) { total transactions { transactionId description \
        suggestedMatches { txid narration line } } } }";
    let body = send_as(&node, OPERATOR, inbox, json!({})).await;
    let page = &body["data"]["bankInbox"];
    assert_eq!(page["total"], 2, "{body}");
    let rows = page["transactions"].as_array().expect("rows");
    assert_eq!(rows[0]["suggestedMatches"][0]["txid"], typed, "{body}");
    assert_eq!(rows[1]["suggestedMatches"][0]["narration"], "Imported");
    let items: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({ "transactionId": row["transactionId"],
                "txid": row["suggestedMatches"][0]["txid"] })
        })
        .collect();
    let body = send_as(&node, OPERATOR, MATCH, json!({ "items": items })).await;
    let made = &body["data"]["matchBankTransactions"];
    assert_eq!(made[0]["ok"], true, "{body}");
    assert_eq!(made[1]["ok"], true, "{body}");
}

/// 018 unit 5: a record's tags and links are answered in the order the file
/// has them, sorted, by the server that wrote it too: what it answers from
/// memory is what it answers after a restart, and what every other server
/// of the company answers. A transfer's two bank links were otherwise in
/// the order matched on one server, and sorted on the others.
///
/// Bug-catch: MB-R68 (a record held with its links in the order written).
#[tokio::test]
async fn a_records_tags_and_links_are_held_as_the_file_has_them() {
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in ["Assets:Bank", "Expenses:Rent"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let append = "mutation($input: TransactionInput!) { appendTransaction(input: $input) \
        { txid tags links } }";
    let entry = json!({ "date": "2026-03-01", "narration": "Rent",
        "tags": ["office", "march"], "links": ["zeta", "alpha"], "postings": [
        { "account": "Expenses:Rent", "amount": { "number": "900.00", "currency": "USD" } },
        { "account": "Assets:Bank" } ] });
    let body = send_as(&node, OPERATOR, append, json!({ "input": entry })).await;
    let written = &body["data"]["appendTransaction"];
    assert_eq!(written["tags"], json!(["march", "office"]), "{body}");
    assert_eq!(written["links"], json!(["alpha", "zeta"]), "{body}");
    let journal = "{ journal { tags links } }";
    let body = send_as(&node, OPERATOR, journal, json!({})).await;
    let read = json!([{ "tags": ["march", "office"], "links": ["alpha", "zeta"] }]);
    assert_eq!(body["data"]["journal"], read, "{body}");
}

/// 018 unit 6: a suggestion and a candidate carry the entry's own keys, as
/// `transaction(txid:)` gives them: a client that keeps an entry's kind and
/// number in `ui-` keys names it by them, "Check 1001". The keys of its
/// lines stay on its lines.
///
/// Bug-catch: MB-R71 (a candidate's own keys never given).
#[tokio::test]
async fn a_candidate_carries_its_entrys_keys() {
    const BANK: &str = "Assets:Bank";
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in [BANK, "Expenses:Rent"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let append = "mutation($input: TransactionInput!) { appendTransaction(input: $input) \
        { txid metadata { key value } } }";
    let cheque = json!({ "date": "2026-03-03", "payee": "Landlord", "narration": "Rent",
        "metadata": [{ "key": "ui-type", "value": "check" }, { "key": "ui-ref", "value": "1001" }],
        "postings": [
        { "account": "Expenses:Rent", "amount": { "number": "900.00", "currency": "USD" },
            "metadata": [{ "key": "ui-memo", "value": "March" }] },
        { "account": BANK, "amount": { "number": "-900.00", "currency": "USD" } } ] });
    let body = send_as(&node, OPERATOR, append, json!({ "input": cheque })).await;
    let written = body["data"]["appendTransaction"].clone();
    assert!(written["txid"].is_string(), "{body}");
    let keys = written["metadata"].as_array().expect("its keys");
    let of = |key: &str| {
        let mut keys = keys.iter();
        let found = keys.find(|entry| entry["key"] == key);
        found.map(|entry| entry["value"].clone())
    };
    assert_eq!(of("ui-type"), Some(json!("check")), "{body}");
    assert_eq!(of("ui-ref"), Some(json!("1001")), "{body}");
    assert_eq!(of("ui-memo"), None, "{body}");

    let rows = json!([
        { "date": "2026-03-01", "amount": "-900.00", "currency": "USD", "description": "CHECK 1001" },
    ]);
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"march.csv\", rows: $rows) { added } }";
    let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");

    // With its lines asked for and without: the keys are the entry's.
    let inbox = "{ bankInbox { transactions { transactionId suggestedMatches \
        { txid metadata { key value } } } } }";
    let body = send_as(&node, OPERATOR, inbox, json!({})).await;
    let row = &body["data"]["bankInbox"]["transactions"][0];
    assert_eq!(row["suggestedMatches"], json!([written]), "{body}");
    let candidates = "query($row: String!) { bankMatchCandidates(transactionId: $row) \
        { candidates { txid metadata { key value } postings { metadata { key value } } } } }";
    let sent = json!({ "row": row["transactionId"] });
    let body = send_as(&node, OPERATOR, candidates, sent).await;
    let found = &body["data"]["bankMatchCandidates"]["candidates"];
    assert_eq!(found.as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(found[0]["txid"], written["txid"], "{body}");
    assert_eq!(found[0]["metadata"], written["metadata"], "{body}");
    let memo = json!([{ "key": "ui-memo", "value": "March" }]);
    assert_eq!(found[0]["postings"][0]["metadata"], memo, "{body}");
    assert_eq!(found[0]["postings"][1]["metadata"], json!([]), "{body}");
}
