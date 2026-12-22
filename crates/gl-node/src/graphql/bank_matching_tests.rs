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
/// that account looks like nothing the books lack a row for, and finds no
/// line; the other side is matched by a call that names the entry as it was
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
    uploaded("Assets:Savings", row("2026-03-09", "500.00", "ALIKE")).await;
    let alike = of(&waiting().await, "ALIKE");
    assert_eq!(alike["possibleDuplicate"], Value::Null, "{alike}");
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
    assert_eq!(waiting().await["total"], 1);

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
    assert_eq!(waiting().await["total"], 3);

    // Restored: both leave. Deleted and excluded: both among the ignored.
    let restore = "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) \
        { ok currentTxid } }";
    let body = send_as(&node, OPERATOR, restore, json!({ "txids": [current] })).await;
    let restored = body["data"]["restoreTransactions"][0]["currentTxid"].clone();
    assert!(restored.is_string(), "{body}");
    assert_eq!(waiting().await["total"], 1);
    let (outcome, rows) = deleted(&restored, true).await;
    assert_eq!((outcome, rows), (json!("EXCLUDED"), each("EXCLUDED")));
    assert_eq!(waiting().await["total"], 1);
    let ignored = "{ ignoredBankTransactions { total } }";
    let body = send_as(&node, OPERATOR, ignored, json!({})).await;
    assert_eq!(
        body["data"]["ignoredBankTransactions"]["total"], 2,
        "{body}"
    );
}
