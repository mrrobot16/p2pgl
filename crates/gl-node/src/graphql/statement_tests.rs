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
    // bank's id is known whatever the row's words, where its date and
    // amount are the same (021). It goes on in a second call.
    let other_rent = row("2026-03-01", "-900.0", "RENT AGAIN", Some("F1"));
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

/// 017 unit 5b: a bookkeeper books a statement's rows. Each is booked to the
/// ledger account the statement was uploaded for, the bank's line first,
/// with the link of its own kind, to one account or split; booked, it
/// leaves Pending, and isn't booked twice. The entry is the bank's: among
/// the entries from the bank, not voided, its date kept. Deleted, its row
/// is back in Pending, and booked again continues the entry; deleted with
/// `excludeFromInbox` it is among the ignored; restored, it leaves them. An
/// entry whose row this server doesn't have waits for the server that has
/// it. `source` gives the statements' rows alone, or the feed's, with every
/// account's count beside them.
///
/// Bug-catch: IM-R100 (a statement's row can't be booked), IM-R101 (booked
/// with a bank feed's link), IM-R102 (a deleted entry's row not put back),
/// IM-R103 (a row this server never had put in its inbox), IM-R104 (an
/// excluded one put back to wait), IM-R105 (`source` ignored by the inbox),
/// IM-R106 (the counts narrowed to the source), IM-R107 (`source` ignored
/// by the ignored list), IM-R108 (a statement's delete not told where its
/// row went), IM-R112 (a restored entry's row left in the inbox), IM-R113
/// (an upload taken out before its deleted entry's row is back), IM-R114
/// (an excluded row said to be here on a server that never had it).
#[tokio::test]
async fn a_bookkeeper_books_a_statements_rows() {
    const BANK: &str = "Assets:Bank";
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in [BANK, "Expenses:Food", "Expenses:Fees"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let rows = json!([
        row("2026-03-01", "-900.00", "RENT", None),
        row("2026-03-03", "-4.50", "COFFEE", None),
        row("2026-03-05", "-10.00", "FEE", None),
    ]);
    let body = send_as(
        &node,
        OPERATOR,
        UPLOAD,
        json!({ "account": BANK, "rows": rows }),
    )
    .await;
    let march = body["data"]["uploadBankStatement"]["id"].clone();
    assert!(march.is_string(), "{body}");
    let inbox = async |variables: Value| {
        let body = send_as(&node, OPERATOR, INBOX, variables).await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"]["bankInbox"].clone()
    };
    let page = inbox(json!({})).await;
    let waiting = |page: &Value, place: usize| {
        let identifier = page["transactions"][place]["transactionId"].as_str();
        identifier.expect("an id").to_owned()
    };
    let (rent, fee) = (waiting(&page, 0), waiting(&page, 2));

    // To one account, to two, and one that isn't there.
    let classify = "mutation($items: [ClassifyInput!]!) { classifyBankTransactions(items: $items) \
        { transactionId ok txid code } }";
    let split = json!([
        { "account": "Expenses:Fees", "amount": "-6.00" },
        { "account": "Expenses:Food", "amount": "-4.00" },
    ]);
    let items = json!({ "items": [
        { "transactionId": rent, "account": "Expenses:Food" },
        { "transactionId": fee, "lines": split },
        { "transactionId": "nothing", "account": "Expenses:Food" },
    ] });
    let body = send_as(&node, OPERATOR, classify, items).await;
    let booked = &body["data"]["classifyBankTransactions"];
    let done: Vec<Value> = booked
        .as_array()
        .unwrap_or_else(|| panic!("{body}"))
        .clone();
    assert_eq!(
        json!([done[0]["ok"], done[1]["ok"], done[2]["code"]]),
        json!([true, true, "NOT_IN_INBOX"]),
        "{body}"
    );
    let rent_entry = done[0]["txid"].clone();
    assert_eq!(inbox(json!({})).await["total"], 1);
    let entry = "query($txid: TxId!) { transaction(txid: $txid) { date flag narration links \
        postings { account amount { number } bankLine } } }";
    let body = send_as(&node, OPERATOR, entry, json!({ "txid": rent_entry })).await;
    let as_booked = json!({ "date": "2026-03-01", "flag": "*", "narration": "RENT",
        "links": [format!("bankfile-{rent}")], "postings": [
            { "account": BANK, "amount": { "number": "-900.00" }, "bankLine": true },
            { "account": "Expenses:Food", "amount": { "number": "900.00" }, "bankLine": false },
        ] });
    assert_eq!(body["data"]["transaction"], as_booked, "{body}");
    let posted = "{ journalPage(fromBank: true) { total } }";
    let body = send_as(&node, OPERATOR, posted, json!({})).await;
    assert_eq!(body["data"]["journalPage"]["total"], 2, "{body}");

    // Not twice; and the bank's, so not voided.
    let again = json!({ "items": [{ "transactionId": rent, "account": "Expenses:Food" }] });
    let body = send_as(&node, OPERATOR, classify, again.clone()).await;
    let twice = &body["data"]["classifyBankTransactions"][0]["code"];
    assert_eq!(twice, "ALREADY_BOOKED", "{body}");
    let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok code } }";
    let body = send_as(&node, OPERATOR, void, json!({ "txids": [rent_entry] })).await;
    let refused = json!({ "ok": false, "code": "NOT_VOIDABLE" });
    assert_eq!(body["data"]["voidTransactions"][0], refused, "{body}");

    // Deleted: its row is back in Pending, as it was uploaded.
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) \
        { ok code bankOutcome } }";
    let deleted = async |identifier: &Value, exclude: bool| {
        let items = json!({ "items": [{ "txid": identifier, "excludeFromInbox": exclude }] });
        let body = send_as(&node, OPERATOR, delete, items).await;
        body["data"]["deleteTransactions"][0].clone()
    };
    let back = json!({ "ok": true, "code": null, "bankOutcome": "IN_INBOX" });
    assert_eq!(deleted(&rent_entry, false).await, back);
    let page = inbox(json!({})).await;
    assert_eq!(page["total"], 2, "{page}");
    let returned = &page["transactions"][0];
    assert_eq!(
        json!([
            returned["transactionId"],
            returned["source"],
            returned["uploadId"],
            returned["ledgerAccount"],
            returned["amount"]["number"]
        ]),
        json!([rent, "FILE", march, BANK, "-900.00"]),
        "{page}"
    );
    // Booked again, then deleted and kept out of Pending.
    let body = send_as(&node, OPERATOR, classify, again).await;
    let rebooked = body["data"]["classifyBankTransactions"][0].clone();
    assert_eq!(rebooked["ok"], true, "{body}");
    let rent_entry = rebooked["txid"].clone();
    let excluded = json!({ "ok": true, "code": null, "bankOutcome": "EXCLUDED" });
    assert_eq!(deleted(&rent_entry, true).await, excluded);
    let ignored = "{ ignoredBankTransactions { total transactions { transactionId \
        transaction { source } } } }";
    let body = send_as(&node, OPERATOR, ignored, json!({})).await;
    let kept_out = json!({ "total": 1, "transactions": [{ "transactionId": rent,
        "transaction": { "source": "FILE" } }] });
    assert_eq!(body["data"]["ignoredBankTransactions"], kept_out, "{body}");
    assert_eq!(inbox(json!({})).await["total"], 1);
    // The entry restored: its row leaves the ignored.
    let restore = "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) { ok } }";
    let body = send_as(&node, OPERATOR, restore, json!({ "txids": [rent_entry] })).await;
    assert_eq!(body["data"]["restoreTransactions"][0]["ok"], true, "{body}");
    let body = send_as(&node, OPERATOR, ignored, json!({})).await;
    assert_eq!(
        body["data"]["ignoredBankTransactions"]["total"], 0,
        "{body}"
    );
    assert_eq!(inbox(json!({})).await["total"], 1);

    // An entry with a statement's link whose row this server never had.
    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    let elsewhere = json!({ "input": { "date": "2026-03-07", "narration": "Elsewhere",
        "links": ["bankfile-0123456789abcdef0123456789abcdef"], "postings": [
            { "account": BANK, "amount": { "number": "-1.00", "currency": "USD" } },
            { "account": "Expenses:Food" } ] } });
    let body = send_as(&node, OPERATOR, append, elsewhere.clone()).await;
    let other = body["data"]["appendTransaction"]["txid"].clone();
    assert!(other.is_string(), "{body}");
    let waits = json!({ "ok": true, "code": null, "bankOutcome": "WAITING_FOR_BANK_SERVER" });
    assert_eq!(deleted(&other, false).await, waits);
    assert_eq!(inbox(json!({})).await["total"], 1);
    // Excluded or not, it is that server's to keep out: nothing is here.
    let mut again = elsewhere.clone();
    again["input"]["narration"] = json!("Elsewhere too");
    again["input"]["links"] = json!(["bankfile-fedcba9876543210fedcba9876543210"]);
    let body = send_as(&node, OPERATOR, append, again).await;
    let other = body["data"]["appendTransaction"]["txid"].clone();
    assert_eq!(deleted(&other, true).await, waits);

    // A deleted entry's row is back before anything else is done with the
    // statements' rows: an upload taken out right after takes it too.
    let tea = json!([row("2026-03-09", "-2.00", "TEA", None)]);
    let body = send_as(
        &node,
        OPERATOR,
        UPLOAD,
        json!({ "account": BANK, "rows": tea }),
    )
    .await;
    let april = body["data"]["uploadBankStatement"]["id"].clone();
    let page = inbox(json!({ "ledgerAccount": BANK })).await;
    let tea_row = page["transactions"].as_array().expect("rows").iter();
    let tea_row = tea_row.clone().find(|row| row["uploadId"] == april);
    let tea_row = tea_row.expect("the tea")["transactionId"].clone();
    let items = json!({ "items": [{ "transactionId": tea_row, "account": "Expenses:Food" }] });
    let body = send_as(&node, OPERATOR, classify, items).await;
    let tea_entry = body["data"]["classifyBankTransactions"][0]["txid"].clone();
    assert!(tea_entry.is_string(), "{body}");
    // Deleted in a batch, which leaves the row to the next call that
    // opens the statements' rows.
    let batch = "mutation($changes: [TransactionChange!]!) \
        { changeTransactions(changes: $changes) { batch { id } refused { code } } }";
    let changes = json!({ "changes": [{ "delete": { "txid": tea_entry } }] });
    let body = send_as(&node, OPERATOR, batch, changes).await;
    let made = &body["data"]["changeTransactions"];
    assert!(made["batch"]["id"].is_string(), "{body}");
    let remove = "mutation($id: String!) { removeStatementUpload(id: $id) }";
    let body = send_as(&node, OPERATOR, remove, json!({ "id": april })).await;
    assert_eq!(body["data"]["removeStatementUpload"], 1, "{body}");
    assert_eq!(inbox(json!({})).await["total"], 1);

    // By source: the statements' rows, or the feed's, with every count.
    let counts = json!([{ "itemId": null, "accountId": null, "ledgerAccount": BANK,
        "waiting": 1 }]);
    let by_source = "query($source: InboxSource) { bankInbox(source: $source) \
        { total waitingByAccount { itemId accountId ledgerAccount waiting } } \
        ignoredBankTransactions(source: $source) { total } }";
    for (source, rows, ignored) in [("FILE", 1, 0), ("FEED", 0, 0)] {
        let body = send_as(&node, OPERATOR, by_source, json!({ "source": source })).await;
        let page = &body["data"]["bankInbox"];
        assert_eq!(
            json!([page["total"], page["waitingByAccount"]]),
            json!([rows, counts]),
            "{source}: {body}"
        );
        let total = &body["data"]["ignoredBankTransactions"]["total"];
        assert_eq!(*total, ignored, "{source}: {body}");
    }
    // The row that waits ignored: among the statements' ignored alone.
    let coffee = waiting(&inbox(json!({})).await, 0);
    let ignore = "mutation($id: String!) { ignoreBankTransactions(items: \
        [{ transactionId: $id }]) { ok } }";
    let body = send_as(&node, OPERATOR, ignore, json!({ "id": coffee })).await;
    assert_eq!(
        body["data"]["ignoreBankTransactions"][0]["ok"], true,
        "{body}"
    );
    for (source, ignored) in [("FILE", 1), ("FEED", 0)] {
        let body = send_as(&node, OPERATOR, by_source, json!({ "source": source })).await;
        let total = &body["data"]["ignoredBankTransactions"]["total"];
        assert_eq!(*total, ignored, "{source}: {body}");
    }
}

/// 017 unit 5c: a row waiting that looks like an entry in the books is
/// marked with it: the same ledger account, date and amount, however the
/// amount is written. Not for another amount, date or account; not once the
/// entry is deleted; and not for an entry booked from a row of its own
/// kind, nor for another such row waiting: those are as many payments. A
/// row among the ignored is marked with nothing.
///
/// Bug-catch: IM-R116 (a row alike an entry not marked), IM-R117 (a row
/// marked for an entry booked from its own kind), IM-R119 (a deleted entry
/// still counted), IM-R122 (two rows of one kind marked for each other).
#[tokio::test]
async fn a_row_that_looks_like_an_entry_is_marked() {
    const BANK: &str = "Assets:Bank";
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in [BANK, "Assets:Savings", "Expenses:Food"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    let entered = async |date: &str, number: &str| {
        let input = json!({ "date": date, "narration": "By hand", "postings": [
            { "account": BANK, "amount": { "number": number, "currency": "USD" } },
            { "account": "Expenses:Food" } ] });
        let body = send_as(&node, OPERATOR, append, json!({ "input": input })).await;
        let identifier = body["data"]["appendTransaction"]["txid"].clone();
        assert!(identifier.is_string(), "{body}");
        identifier
    };
    let rent_entry = entered("2026-03-01", "-900.00").await;
    let fee_entry = entered("2026-03-05", "-10.0").await;
    // Not alike: another amount, and another day.
    entered("2026-03-03", "-4.00").await;
    entered("2026-03-04", "-4.50").await;

    let rows = json!([
        row("2026-03-01", "-900.00", "RENT", None),
        row("2026-03-03", "-4.50", "COFFEE", None),
        row("2026-03-03", "-4.50", "COFFEE", None),
        row("2026-03-05", "-10.00", "FEE", None),
    ]);
    let body = send_as(
        &node,
        OPERATOR,
        UPLOAD,
        json!({ "account": BANK, "rows": rows }),
    )
    .await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 4, "{body}");
    // The same row for another account, which has no such entry.
    let other = json!([row("2026-03-01", "-900.00", "RENT", None)]);
    let sent = json!({ "account": "Assets:Savings", "rows": other });
    let body = send_as(&node, OPERATOR, UPLOAD, sent).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");

    let marked = "query($ledgerAccount: String) { bankInbox(ledgerAccount: $ledgerAccount) \
        { transactions { transactionId description \
        possibleDuplicate { txid transactionId } } } }";
    let looks = async |ledger_account: &str| {
        let sent = json!({ "ledgerAccount": ledger_account });
        let body = send_as(&node, OPERATOR, marked, sent).await;
        assert!(body["errors"].is_null(), "{body}");
        let rows = body["data"]["bankInbox"]["transactions"]
            .as_array()
            .cloned();
        let rows = rows.unwrap_or_else(|| panic!("{body}")).into_iter();
        let looks = rows.map(|row| json!([row["description"], row["possibleDuplicate"]]));
        looks.collect::<Vec<Value>>()
    };
    let like = |entry: &Value| json!({ "txid": entry, "transactionId": null });
    let of_the_bank = json!([
        ["RENT", like(&rent_entry)],
        ["COFFEE", null],
        ["COFFEE", null],
        ["FEE", like(&fee_entry)],
    ]);
    assert_eq!(json!(looks(BANK).await), of_the_bank);
    assert_eq!(
        json!(looks("Assets:Savings").await),
        json!([["RENT", null]])
    );

    // One coffee booked from the statement: the other is a second payment,
    // not that entry again.
    let body = send_as(&node, OPERATOR, INBOX, json!({ "ledgerAccount": BANK })).await;
    let coffee = body["data"]["bankInbox"]["transactions"][1]["transactionId"].clone();
    let classify = "mutation($items: [ClassifyInput!]!) { classifyBankTransactions(items: $items) \
        { ok } }";
    let items = json!({ "items": [{ "transactionId": coffee, "account": "Expenses:Food" }] });
    let body = send_as(&node, OPERATOR, classify, items).await;
    assert_eq!(
        body["data"]["classifyBankTransactions"][0]["ok"], true,
        "{body}"
    );
    // The entry by hand deleted: the rent looks like nothing.
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) { ok } }";
    let items = json!({ "items": [{ "txid": rent_entry }] });
    let body = send_as(&node, OPERATOR, delete, items).await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    let now = json!([["RENT", null], ["COFFEE", null], ["FEE", like(&fee_entry)]]);
    assert_eq!(json!(looks(BANK).await), now);

    // Ignored, a row is marked with nothing.
    let body = send_as(&node, OPERATOR, INBOX, json!({ "ledgerAccount": BANK })).await;
    let fee = body["data"]["bankInbox"]["transactions"][2]["transactionId"].clone();
    let ignore = "mutation($id: String!) { ignoreBankTransactions(items: \
        [{ transactionId: $id }]) { ok } }";
    let body = send_as(&node, OPERATOR, ignore, json!({ "id": fee })).await;
    assert_eq!(
        body["data"]["ignoreBankTransactions"][0]["ok"], true,
        "{body}"
    );
    let ignored = "{ ignoredBankTransactions { transactions { transaction \
        { description possibleDuplicate { txid } } } } }";
    let body = send_as(&node, OPERATOR, ignored, json!({})).await;
    let kept = &body["data"]["ignoredBankTransactions"]["transactions"][0]["transaction"];
    assert_eq!(
        *kept,
        json!({ "description": "FEE", "possibleDuplicate": null }),
        "{body}"
    );
}

/// 017 unit 5c: what else looks alike, and what doesn't. A transfer booked
/// from one account's row is the payment the other account's row is: that
/// row is marked with the entry. An entry from the bank feed marks a
/// statement's row alike. A row at zero looks like nothing, a voided entry
/// on its day too; nor does an entry of the amount in another currency. An
/// entry booked from a statement's row this server never had, on another
/// server of the company, marks a row here (unit 6).
///
/// Bug-catch: IM-R126 (a row
/// at zero marked), IM-R127 (an entry of the other kind not counted),
/// IM-R130 (a statement's entry booked on another server not what a row
/// here looks like). Since 021 a statement's row of another account is of
/// another upload, so the transfer's other side is marked whichever of
/// the entry's lines is the bank's: IM-R125 is held by the bank feed's
/// rows (`possible_duplicates::tests`).
#[tokio::test]
async fn a_transfers_other_side_is_marked_and_what_differs_is_not() {
    const BANK: &str = "Assets:Bank";
    const SAVINGS: &str = "Assets:Savings";
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in [BANK, SAVINGS, "Expenses:Food"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    let entered = async |date: &str, number: &str, links: Value| {
        let input = json!({ "date": date, "narration": "By hand", "links": links,
            "postings": [
                { "account": BANK, "amount": { "number": number, "currency": "USD" } },
                { "account": "Expenses:Food" } ] });
        let body = send_as(&node, OPERATOR, append, json!({ "input": input })).await;
        let identifier = body["data"]["appendTransaction"]["txid"].clone();
        assert!(identifier.is_string(), "{body}");
        identifier
    };
    let from_the_feed = entered("2026-03-11", "-70.00", json!(["plaid-x1"])).await;
    let to_void = entered("2026-03-12", "-5.00", json!([])).await;
    entered("2026-03-13", "-30.00", json!([])).await;
    let elsewhere = entered("2026-03-14", "-45.00", json!(["bankfile-elsewhere"])).await;
    let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok } }";
    let body = send_as(&node, OPERATOR, void, json!({ "txids": [to_void] })).await;
    assert_eq!(body["data"]["voidTransactions"][0]["ok"], true, "{body}");

    let mut in_euros = row("2026-03-13", "-30.00", "EUROS", None);
    in_euros["currency"] = json!("EUR");
    let rows = json!([
        row("2026-03-10", "-500.00", "TO SAVINGS", None),
        row("2026-03-11", "-70.00", "SHOP", None),
        row("2026-03-12", "0.00", "NOTHING", None),
        in_euros,
        row("2026-03-14", "-45.00", "ELSEWHERE", None),
    ]);
    let body = send_as(
        &node,
        OPERATOR,
        UPLOAD,
        json!({ "account": BANK, "rows": rows }),
    )
    .await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 5, "{body}");
    let other_side = json!([row("2026-03-10", "500.00", "FROM CHECKING", None)]);
    let sent = json!({ "account": SAVINGS, "rows": other_side });
    let body = send_as(&node, OPERATOR, UPLOAD, sent).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");

    let marked = "query($ledgerAccount: String) { bankInbox(ledgerAccount: $ledgerAccount) \
        { transactions { transactionId description possibleDuplicate { txid } } } }";
    let looks = async |ledger_account: &str| {
        let sent = json!({ "ledgerAccount": ledger_account });
        let body = send_as(&node, OPERATOR, marked, sent).await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"]["bankInbox"]["transactions"].clone()
    };
    let of_the_bank = looks(BANK).await;
    let said: Vec<Value> = of_the_bank
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| json!([row["description"], row["possibleDuplicate"]]))
        .collect();
    let like = |entry: &Value| json!({ "txid": entry });
    let expected = json!([
        ["TO SAVINGS", null],
        ["SHOP", like(&from_the_feed)],
        ["NOTHING", null],
        ["EUROS", null],
        ["ELSEWHERE", like(&elsewhere)],
    ]);
    assert_eq!(json!(said), expected);

    // The transfer booked from the bank's row: the savings' row is it.
    let transfer = of_the_bank[0]["transactionId"].clone();
    let classify = "mutation($items: [ClassifyInput!]!) { classifyBankTransactions(items: $items) \
        { ok txid } }";
    let items = json!({ "items": [{ "transactionId": transfer, "account": SAVINGS }] });
    let body = send_as(&node, OPERATOR, classify, items).await;
    let booked = body["data"]["classifyBankTransactions"][0].clone();
    assert_eq!(booked["ok"], true, "{body}");
    let of_savings = looks(SAVINGS).await;
    assert_eq!(
        of_savings[0]["possibleDuplicate"],
        like(&booked["txid"]),
        "{of_savings}"
    );
}

/// 021: a statement's row like another upload's row is marked. The same
/// days are uploaded as a file with no bank ids and then as one with them,
/// each payment worded differently in each: every row of a payment both
/// have is marked with its like in the other upload, each way; two rows
/// alike in one upload are still as many payments, unmarked until another
/// upload has theirs; a row only one upload has is unmarked. The first file
/// sent again adds nothing. Once a row is booked, its like in the other
/// upload is marked with the entry, and the row beside it in its own upload
/// is not. A row with the bank's id of another row that says another
/// amount, or another date, is taken as new and marked with the row it met:
/// that row while it waits, and the entry booked from it afterwards.
///
/// Bug-catch: SR-R5 (rows of two uploads alike not marked), SR-R6 (rows of
/// one upload alike marked), SR-R7 (an entry booked from another upload's
/// row not named), SR-R8 (the row met not named while it waits), SR-R9 (the
/// row met not named once booked), SR-R10 (a row's uploads never given to
/// the rule), SR-R11 (the row a row met never given to the rule).
#[tokio::test]
async fn a_statements_row_like_another_uploads_row_is_marked() {
    const BANK: &str = "Assets:Bank";
    let node = node(true, None);
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in [BANK, "Expenses:Food"] {
        let body = send_as(&node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    let uploaded = async |rows: Value| {
        let sent = json!({ "account": BANK, "rows": rows });
        let body = send_as(&node, OPERATOR, UPLOAD, sent).await;
        let upload = body["data"]["uploadBankStatement"].clone();
        assert!(upload["id"].is_string(), "{body}");
        upload
    };
    let inbox = "{ bankInbox(first: 50) { transactions { transactionId uploadId description \
        possibleDuplicate { txid transactionId } } } }";
    // The rows waiting: each `(id, upload, description, entry, row)`.
    let waiting = async || {
        let body = send_as(&node, OPERATOR, inbox, json!({})).await;
        let rows = body["data"]["bankInbox"]["transactions"]
            .as_array()
            .cloned();
        rows.unwrap_or_else(|| panic!("{body}"))
    };
    // The row of `upload` described `description`.
    let of = |rows: &[Value], upload: &Value, description: &str| {
        let mut rows = rows.iter();
        let found =
            rows.find(|row| row["uploadId"] == upload["id"] && row["description"] == description);
        found.unwrap_or_else(|| panic!("{description}")).clone()
    };
    let unmarked = |row: &Value| row["possibleDuplicate"].is_null();

    // The bank's CSV: no ids, its own wording.
    let csv = json!([
        row("2026-03-02", "-900.00", "RENT MARCH 03/02", None),
        row("2026-03-03", "-4.50", "COFFEE ONE 03/03", None),
        row("2026-03-03", "-4.50", "COFFEE TWO 03/03", None),
        row("2026-03-05", "-7.00", "BOOKS", None),
    ]);
    let first = uploaded(csv.clone()).await;
    assert_eq!(first["added"], 4, "{first}");
    let rows = waiting().await;
    assert!(rows.iter().all(unmarked), "{rows:?}");

    // Its QFX of the same days: ids, and other words.
    let qfx = json!([
        row("2026-03-02", "-900.00", "RENT", Some("202603020")),
        row("2026-03-03", "-4.50", "COFFEE", Some("202603030")),
        row("2026-03-03", "-4.5", "COFFEE", Some("202603031")),
        row("2026-03-09", "-1.00", "FEE", Some("202603090")),
    ]);
    let second = uploaded(qfx).await;
    assert_eq!(second["added"], 4, "{second}");
    let rows = waiting().await;
    assert_eq!(rows.len(), 8);
    let (rent_csv, rent_qfx) = (
        of(&rows, &first, "RENT MARCH 03/02"),
        of(&rows, &second, "RENT"),
    );
    let named = |row: &Value| row["possibleDuplicate"]["transactionId"].clone();
    assert_eq!(named(&rent_csv), rent_qfx["transactionId"], "{rows:?}");
    assert_eq!(named(&rent_qfx), rent_csv["transactionId"], "{rows:?}");
    assert!(rent_csv["possibleDuplicate"]["txid"].is_null(), "{rows:?}");
    // Each coffee is marked with one of the other upload's.
    let coffees = |upload: &Value| -> Vec<Value> {
        let of_it = rows.iter().filter(|row| row["uploadId"] == upload["id"]);
        let coffees = of_it.filter(|row| named(row).is_string());
        let coffees = coffees.filter(|row| {
            let description = row["description"].as_str().unwrap_or_default();
            description.starts_with("COFFEE")
        });
        coffees.cloned().collect()
    };
    let (of_the_csv, of_the_qfx) = (coffees(&first), coffees(&second));
    assert_eq!((of_the_csv.len(), of_the_qfx.len()), (2, 2), "{rows:?}");
    let identifiers = |rows: &[Value]| -> Vec<Value> {
        rows.iter()
            .map(|row| row["transactionId"].clone())
            .collect()
    };
    for coffee in &of_the_csv {
        assert!(
            identifiers(&of_the_qfx).contains(&named(coffee)),
            "{rows:?}"
        );
    }
    for coffee in &of_the_qfx {
        assert!(
            identifiers(&of_the_csv).contains(&named(coffee)),
            "{rows:?}"
        );
    }
    assert!(unmarked(&of(&rows, &first, "BOOKS")), "{rows:?}");
    assert!(unmarked(&of(&rows, &second, "FEE")), "{rows:?}");

    // The CSV again: nothing new, and the marks as they were.
    let again = uploaded(csv).await;
    assert_eq!(
        (again["added"].clone(), again["skipped"].clone()),
        (json!(0), json!(4))
    );
    let as_before: Vec<Value> = rows
        .iter()
        .map(|row| row["possibleDuplicate"].clone())
        .collect();
    let now = waiting().await;
    let marks: Vec<Value> = now
        .iter()
        .map(|row| row["possibleDuplicate"].clone())
        .collect();
    assert_eq!(marks, as_before);

    // The CSV's rent and its first coffee booked: the QFX's rent is marked
    // with the entry; the CSV's other coffee is another payment to it.
    let classify = "mutation($items: [ClassifyInput!]!) { classifyBankTransactions(items: $items) \
        { transactionId ok txid } }";
    let booked = async |row: &Value| {
        let items = json!({ "items": [
            { "transactionId": row["transactionId"], "account": "Expenses:Food" } ] });
        let body = send_as(&node, OPERATOR, classify, items).await;
        let booked = &body["data"]["classifyBankTransactions"][0];
        assert_eq!(booked["ok"], true, "{body}");
        booked["txid"].clone()
    };
    let rent_entry = booked(&rent_csv).await;
    let coffee_entry = booked(&of_the_csv[0]).await;
    let rows = waiting().await;
    assert_eq!(rows.len(), 6);
    let rent_qfx = of(&rows, &second, "RENT");
    let marked = json!({ "txid": rent_entry, "transactionId": null });
    assert_eq!(rent_qfx["possibleDuplicate"], marked, "{rows:?}");
    let other_coffee = &of_the_csv[1]["description"];
    let other_coffee = of(&rows, &first, other_coffee.as_str().expect("a description"));
    assert!(
        other_coffee["possibleDuplicate"]["txid"].is_null(),
        "{rows:?}"
    );
    for coffee in rows.iter().filter(|row| row["description"] == "COFFEE") {
        assert_eq!(
            coffee["possibleDuplicate"]["txid"], coffee_entry,
            "{rows:?}"
        );
    }

    // The bank's ids of the fee and of the QFX's rent, on rows that say
    // another date and another amount: new rows, marked with those they met.
    let relisted = json!([
        row("2026-03-10", "-1.00", "FEE", Some("202603090")),
        row("2026-03-02", "-905.00", "RENT", Some("202603020")),
        row("2026-03-09", "-1.00", "FEE", Some("202603090")),
    ]);
    let third = uploaded(relisted).await;
    assert_eq!(
        (third["added"].clone(), third["skipped"].clone()),
        (json!(2), json!(1))
    );
    let rows = waiting().await;
    let fee = of(&rows, &second, "FEE");
    let fee_again = of(&rows, &third, "FEE");
    let met = json!({ "txid": null, "transactionId": fee["transactionId"] });
    assert_eq!(fee_again["possibleDuplicate"], met, "{rows:?}");
    let rent_again = of(&rows, &third, "RENT");
    let met = json!({ "txid": null, "transactionId": rent_qfx["transactionId"] });
    assert_eq!(rent_again["possibleDuplicate"], met, "{rows:?}");
    // The fee it met is booked: the mark names its entry.
    let fee_entry = booked(&fee).await;
    let rows = waiting().await;
    let fee_again = of(&rows, &third, "FEE");
    let met = json!({ "txid": fee_entry, "transactionId": null });
    assert_eq!(fee_again["possibleDuplicate"], met, "{rows:?}");
}
