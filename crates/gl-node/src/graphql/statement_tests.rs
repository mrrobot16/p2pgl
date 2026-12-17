//! Bank statements a person uploads, as a UI calls them
//! (`docs/build-log/017-imports`, unit 5a).

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

async fn send_as(node: &TestNode, key: &str, query: &str, variables: Value) -> Value {
    node.post(key, json!({ "query": query, "variables": variables }))
        .await
        .1
}

fn code(body: &Value) -> Value {
    body["errors"][0]["extensions"]["code"].clone()
}

const UPLOAD: &str = "mutation($account: String!, $rows: [StatementRow!]!, $upload: String) \
    { uploadBankStatement(ledgerAccount: $account, name: \"march.csv\", rows: $rows, \
    uploadId: $upload) { id ledgerAccount name byName sent added skipped waiting } }";

const INBOX: &str = "query($item: String, $account: String, $ledgerAccount: String) \
    { bankInbox(itemId: $item, accountId: $account, ledgerAccount: $ledgerAccount) { total \
    transactions { transactionId source uploadId itemId accountId institutionName \
    ledgerAccount date amount { number currency } description } \
    waitingByAccount { itemId accountId ledgerAccount waiting } } }";

fn row(date: &str, number: &str, description: &str, bank_identifier: Option<&str>) -> Value {
    json!({ "date": date, "amount": number, "currency": "USD", "description": description,
        "bankId": bank_identifier })
}

/// 017 unit 5a: a bookkeeper uploads a bank statement on a server with no
/// bank connected. Its rows wait in the bank inbox for the ledger account,
/// beside nothing of the books: a file's rows, with their upload and no
/// bank, counted by ledger account, and left out when a bank or a bank's
/// account is asked for. The next statement's rows that the account had are
/// skipped, copy for copy and by the bank's id, and a statement goes on in a
/// second call. A row is ignored and put back as a bank feed's is. The
/// uploads are listed, the latest first. An upload taken back out takes the
/// waiting rows that are its alone, and can be sent again. A read key may do
/// none of it, and the file is this user's alone.
///
/// Bug-catch: IM-R76 (a statement's rows not listed), IM-R77 (a statement's
/// row shown as a bank's), IM-R78 (a statement's rows listed for a bank),
/// IM-R79 (a statement's count without its ledger account), IM-R80 (a
/// statement's row can't be ignored), IM-R81 (nor put back), IM-R82 (a
/// statement taken for an account not open), IM-R83 (no limit on a call's
/// rows), IM-R84 (a statement's uploads read with a read key), IM-R88 (a
/// row's text or a statement's name unbounded), IM-R92 (an upload taken out
/// still listed), IM-R96 (a call's number not passed on).
#[tokio::test]
async fn a_bookkeeper_uploads_a_bank_statement() {
    const BANK: &str = "Assets:Bank";
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in [BANK, "Assets:Savings"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let mut keys = Vec::new();
    for role in ["WRITE", "READ"] {
        let grant = "mutation($role: AccessRole!) { grantAccess(name: \"Ana\", role: $role) \
            { key } }";
        let body = send_as(&node, OPERATOR, grant, json!({ "role": role })).await;
        let key = body["data"]["grantAccess"]["key"].as_str().expect("a key");
        keys.push(key.to_owned());
    }
    let (ana, reader) = (keys[0].as_str(), keys[1].as_str());
    let coffee = || row("2026-03-03", "-4.50", "COFFEE", None);
    let rent = row("2026-03-01", "-900.00", "RENT", Some("F1"));
    let first = json!([coffee(), coffee(), rent]);
    let sent = |rows: &Value| json!({ "account": BANK, "rows": rows });

    // What isn't a statement to take.
    let body = send_as(&node, reader, UPLOAD, sent(&first)).await;
    assert!(body["data"].is_null(), "a read key: {body}");
    let nowhere = json!({ "account": "Assets:Nowhere", "rows": first });
    let body = send_as(&node, ana, UPLOAD, nowhere).await;
    assert_eq!(code(&body), "ACCOUNT_NOT_OPEN", "{body}");
    let body = send_as(&node, ana, UPLOAD, sent(&json!([]))).await;
    assert_eq!(code(&body), "INVALID_INPUT", "{body}");
    let too_many = json!(vec![coffee(); 5_001]);
    let body = send_as(&node, ana, UPLOAD, sent(&too_many)).await;
    assert_eq!(code(&body), "INVALID_INPUT", "{body}");
    let mut bad = coffee();
    bad["currency"] = json!("us dollars");
    let body = send_as(&node, ana, UPLOAD, sent(&json!([coffee(), bad]))).await;
    assert_eq!(code(&body), "INVALID_INPUT", "{body}");
    let message = body["errors"][0]["message"].as_str().unwrap_or_default();
    assert!(message.starts_with("row 1:"), "{body}");
    let mut long = coffee();
    long["description"] = json!("x".repeat(501));
    let mut control = coffee();
    control["payee"] = json!("a\u{7}b");
    for unfit in [long, control] {
        let body = send_as(&node, ana, UPLOAD, sent(&json!([unfit]))).await;
        assert_eq!(code(&body), "INVALID_INPUT", "{body}");
    }
    let unnamed = UPLOAD.replace("march.csv", " ");
    let body = send_as(&node, ana, &unnamed, sent(&first)).await;
    assert_eq!(code(&body), "INVALID_INPUT", "{body}");

    // The statement: three rows wait, two of them alike.
    let body = send_as(&node, ana, UPLOAD, sent(&first)).await;
    let upload = &body["data"]["uploadBankStatement"];
    let march = upload["id"].as_str().unwrap_or_else(|| panic!("{body}"));
    let march = march.to_owned();
    let taken = json!({ "id": march, "ledgerAccount": BANK, "name": "march.csv",
        "byName": "Ana", "sent": 3, "added": 3, "skipped": 0, "waiting": 3 });
    assert_eq!(*upload, taken, "{body}");

    let inbox = async |variables: Value| {
        let body = send_as(&node, ana, INBOX, variables).await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"]["bankInbox"].clone()
    };
    let page = inbox(json!({})).await;
    assert_eq!(page["total"], 3, "{page}");
    let rent_row = &page["transactions"][0];
    let rent_identifier = rent_row["transactionId"]
        .as_str()
        .expect("an id")
        .to_owned();
    let as_a_files = json!({ "transactionId": rent_identifier, "source": "FILE",
        "uploadId": march, "itemId": null, "accountId": null, "institutionName": null,
        "ledgerAccount": BANK, "date": "2026-03-01",
        "amount": { "number": "-900.00", "currency": "USD" }, "description": "RENT" });
    assert_eq!(*rent_row, as_a_files, "{page}");
    let counts = json!([{ "itemId": null, "accountId": null, "ledgerAccount": BANK,
        "waiting": 3 }]);
    assert_eq!(page["waitingByAccount"], counts, "{page}");
    // Of the ledger account, and of no bank nor bank's account.
    assert_eq!(inbox(json!({ "ledgerAccount": BANK })).await["total"], 3);
    let elsewhere = inbox(json!({ "ledgerAccount": "Assets:Savings" })).await;
    assert_eq!(
        json!([elsewhere["total"], elsewhere["waitingByAccount"]]),
        json!([0, counts])
    );
    let of_an_account = inbox(json!({ "account": "acc1" })).await;
    assert_eq!(
        json!([of_an_account["total"], of_an_account["waitingByAccount"]]),
        json!([0, counts])
    );
    let of_a_bank = inbox(json!({ "item": "item1" })).await;
    assert_eq!(
        json!([of_a_bank["total"], of_a_bank["waitingByAccount"]]),
        json!([0, []])
    );
    let body = send_as(&node, reader, INBOX, json!({})).await;
    assert!(body["data"].is_null(), "a read key: {body}");

    // The next statement overlaps: of three coffees one is new, and the
    // bank's id is known whatever the row says. It goes on in a second call.
    let other_rent = row("2026-03-02", "-901.00", "RENT AGAIN", Some("F1"));
    let second = json!([coffee(), coffee(), coffee(), other_rent]);
    let body = send_as(&node, ana, UPLOAD, sent(&second)).await;
    let upload = &body["data"]["uploadBankStatement"];
    let april = upload["id"].as_str().unwrap_or_else(|| panic!("{body}"));
    let april = april.to_owned();
    assert_eq!(
        json!([upload["sent"], upload["added"], upload["skipped"]]),
        json!([4, 1, 3]),
        "{body}"
    );
    let tea = json!([row("2026-03-05", "-2.00", "TEA", None)]);
    let going_on = json!({ "account": BANK, "rows": tea, "upload": april });
    let body = send_as(&node, ana, UPLOAD, going_on).await;
    let upload = &body["data"]["uploadBankStatement"];
    // Its rows still waiting: its own two, and the three it shares.
    let grown = json!([april, 5, 2, 3, 5]);
    assert_eq!(
        json!([
            upload["id"],
            upload["sent"],
            upload["added"],
            upload["skipped"],
            upload["waiting"]
        ]),
        grown,
        "{body}"
    );
    for (account, upload) in [
        (BANK, "0123456789abcdef0123456789abcdef"),
        ("Assets:Savings", april.as_str()),
    ] {
        let sent = json!({ "account": account, "rows": tea, "upload": upload });
        let body = send_as(&node, ana, UPLOAD, sent).await;
        assert_eq!(code(&body), "NO_SUCH_UPLOAD", "{body}");
    }
    assert_eq!(inbox(json!({})).await["total"], 5);

    // Ignored and put back, as a bank feed's row is.
    let ignore = "mutation($id: String!) { ignoreBankTransactions(items: \
        [{ transactionId: $id, reason: \"paid by hand\" }, { transactionId: \"nothing\" }]) \
        { transactionId ok code } }";
    let body = send_as(&node, ana, ignore, json!({ "id": rent_identifier })).await;
    let ignored = json!([
        { "transactionId": rent_identifier, "ok": true, "code": null },
        { "transactionId": "nothing", "ok": false, "code": "NOT_IN_INBOX" },
    ]);
    assert_eq!(body["data"]["ignoreBankTransactions"], ignored, "{body}");
    let body = send_as(&node, ana, ignore, json!({ "id": rent_identifier })).await;
    let already = &body["data"]["ignoreBankTransactions"][0]["code"];
    assert_eq!(already, "ALREADY_IGNORED", "{body}");
    let listed = "query($ledgerAccount: String) \
        { ignoredBankTransactions(ledgerAccount: $ledgerAccount) { total transactions \
        { transactionId itemId reason transaction { source ledgerAccount } } } }";
    let body = send_as(&node, ana, listed, json!({ "ledgerAccount": BANK })).await;
    let kept = json!({ "total": 1, "transactions": [{ "transactionId": rent_identifier,
        "itemId": null, "reason": "paid by hand",
        "transaction": { "source": "FILE", "ledgerAccount": BANK } }] });
    assert_eq!(body["data"]["ignoredBankTransactions"], kept, "{body}");
    assert_eq!(inbox(json!({})).await["total"], 4);
    let restore = "mutation($id: String!) { restoreBankTransactions(transactionIds: \
        [$id, \"nothing\"]) { ok code } }";
    let body = send_as(&node, ana, restore, json!({ "id": rent_identifier })).await;
    let restored = json!([{ "ok": true, "code": null },
        { "ok": false, "code": "NOT_IGNORED" }]);
    assert_eq!(body["data"]["restoreBankTransactions"], restored, "{body}");
    assert_eq!(inbox(json!({})).await["total"], 5);

    // The uploads, the latest first; a read key may not read them.
    let uploads = "query($ledgerAccount: String) { statementUploads(ledgerAccount: \
        $ledgerAccount) { id sent added skipped waiting } }";
    let body = send_as(&node, ana, uploads, json!({})).await;
    let both = json!([
        { "id": april, "sent": 5, "added": 2, "skipped": 3, "waiting": 5 },
        { "id": march, "sent": 3, "added": 3, "skipped": 0, "waiting": 3 },
    ]);
    assert_eq!(body["data"]["statementUploads"], both, "{body}");
    let of_savings = json!({ "ledgerAccount": "Assets:Savings" });
    let body = send_as(&node, ana, uploads, of_savings).await;
    assert_eq!(body["data"]["statementUploads"], json!([]), "{body}");
    let body = send_as(&node, reader, uploads, json!({})).await;
    assert!(body["data"].is_null(), "a read key: {body}");

    // Taken back out: the second statement's own two rows leave; the three
    // the first has too stay. It is gone, and can't be gone on with.
    let remove = "mutation($id: String!) { removeStatementUpload(id: $id) }";
    let body = send_as(&node, ana, remove, json!({ "id": april })).await;
    assert_eq!(body["data"]["removeStatementUpload"], 2, "{body}");
    let body = send_as(&node, ana, remove, json!({ "id": april })).await;
    assert_eq!(code(&body), "NO_SUCH_UPLOAD", "{body}");
    let going_on = json!({ "account": BANK, "rows": tea, "upload": april });
    let body = send_as(&node, ana, UPLOAD, going_on).await;
    assert_eq!(code(&body), "NO_SUCH_UPLOAD", "{body}");
    assert_eq!(inbox(json!({})).await["total"], 3);
    // Sent again, its third coffee is new, and the rest the first has.
    let body = send_as(&node, ana, UPLOAD, sent(&second)).await;
    let upload = &body["data"]["uploadBankStatement"];
    assert_eq!(
        json!([upload["sent"], upload["added"], upload["skipped"]]),
        json!([4, 1, 3]),
        "{body}"
    );
    // The first taken out: every row of it is the other's too, so none
    // leaves the inbox.
    let body = send_as(&node, ana, remove, json!({ "id": march })).await;
    assert_eq!(body["data"]["removeStatementUpload"], 0, "{body}");
    assert_eq!(inbox(json!({})).await["total"], 4);

    // A call sent again under its number, its answer lost: taken once.
    let numbered = "mutation($rows: [StatementRow!]!, $upload: String, $part: Int) \
        { uploadBankStatement(ledgerAccount: \"Assets:Savings\", name: \"s.csv\", rows: $rows, \
        uploadId: $upload, part: $part) { id sent added } }";
    let body = send_as(&node, ana, numbered, json!({ "rows": tea, "part": 0 })).await;
    let savings = body["data"]["uploadBankStatement"]["id"].clone();
    assert!(savings.is_string(), "{body}");
    for _ in 0..2 {
        let next = json!({ "rows": tea, "upload": savings, "part": 1 });
        let body = send_as(&node, ana, numbered, next).await;
        let upload = &body["data"]["uploadBankStatement"];
        assert_eq!(
            json!([upload["sent"], upload["added"]]),
            json!([2, 2]),
            "{body}"
        );
    }
    let below = json!({ "rows": tea, "upload": savings, "part": -1 });
    let body = send_as(&node, ana, numbered, below).await;
    assert_eq!(code(&body), "INVALID_INPUT", "{body}");

    // Nothing of it is in the books, and the file is this user's alone.
    let body = send_as(&node, ana, "{ journalPage { total } }", json!({})).await;
    assert_eq!(body["data"]["journalPage"]["total"], 0, "{body}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = node.directory.path().join("statement-inbox.json");
        let mode = std::fs::metadata(file)
            .expect("the file")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    for (key, allowed) in [(ana, true), (reader, false)] {
        let body = send_as(&node, key, "{ me { allowedFields } }", json!({})).await;
        let fields = body["data"]["me"]["allowedFields"].as_array();
        let fields = fields.unwrap_or_else(|| panic!("{body}"));
        for field in [
            "uploadBankStatement",
            "removeStatementUpload",
            "statementUploads",
        ] {
            assert_eq!(fields.contains(&json!(field)), allowed, "{field}: {body}");
        }
    }
}
