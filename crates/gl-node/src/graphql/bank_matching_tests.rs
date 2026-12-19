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
    assert!(code(&coffee, &nowhere).await.is_string());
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
