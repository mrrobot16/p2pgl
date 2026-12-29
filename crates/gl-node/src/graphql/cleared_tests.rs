//! Cleared marks as a UI calls them (`docs/build-log/019-cleared-marks`).

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

pub(super) async fn send_as(node: &TestNode, key: &str, query: &str, variables: Value) -> Value {
    node.post(key, json!({ "query": query, "variables": variables }))
        .await
        .1
}

pub(super) const BANK: &str = "Assets:Bank";

const SET: &str = "mutation($lines: [ClearedLineInput!]!) { setCleared(lines: $lines) \
    { txid line ok cleared code } }";

pub(super) const APPEND: &str =
    "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";

const SHOWN: &str =
    "query($txid: TxId!) { transaction(txid: $txid) { postings { cleared bankLine } } }";

pub(super) async fn open(node: &TestNode, accounts: &[&str]) {
    let open = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    for account in accounts {
        let body = send_as(node, OPERATOR, open, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
}

/// An entry of `number` out of `account` for rent, as `TransactionInput`.
pub(super) fn payment(account: &str, narration: &str, number: &str) -> Value {
    json!({ "date": "2026-03-01", "payee": "Landlord", "narration": narration, "postings": [
        { "account": "Expenses:Rent", "amount": { "number": number, "currency": "USD" } },
        { "account": account, "amount": { "number": format!("-{number}"), "currency": "USD" } } ] })
}

pub(super) async fn entered(node: &TestNode, entry: Value) -> Value {
    let body = send_as(node, OPERATOR, APPEND, json!({ "input": entry })).await;
    let entered = body["data"]["appendTransaction"]["txid"].clone();
    assert!(entered.is_string(), "{body}");
    entered
}

/// `setCleared` for `lines`, each `(txid, line, cleared)`: its answers.
pub(super) async fn set(node: &TestNode, key: &str, lines: &[(&Value, usize, bool)]) -> Value {
    let lines: Vec<Value> = lines
        .iter()
        .map(|(entry, line, cleared)| json!({ "txid": entry, "line": line, "cleared": cleared }))
        .collect();
    send_as(node, key, SET, json!({ "lines": lines })).await
}

/// Whether each line of `entry` is cleared, as `transaction(txid:)` says.
async fn cleared(node: &TestNode, entry: &Value) -> Vec<bool> {
    let body = send_as(node, OPERATOR, SHOWN, json!({ "txid": entry })).await;
    let lines = body["data"]["transaction"]["postings"].as_array();
    let lines = lines.unwrap_or_else(|| panic!("{body}"));
    let cleared = lines.iter().map(|line| line["cleared"] == "CLEARED");
    cleared.collect()
}

/// Whether the bank has shown each line of the record `entry`, as
/// `read_model` says.
pub(super) fn are_cleared(read_model: &ledger::read_model::ReadModel, entry: &str) -> Vec<bool> {
    use ledger::cleared_record::LineStatus;
    let lines = read_model.cleared_lines(entry);
    lines.into_iter().map(LineStatus::is_cleared).collect()
}

/// How many records the node's books hold.
pub(super) async fn records(node: &TestNode) -> usize {
    node.ledger.read().await.dag().length()
}

/// 019 unit 1: a bookkeeper ticks three cheques and a card charge in one
/// call and unticks one. Each line reads as asked wherever an entry's lines
/// are given; the entries keep their txids and their one version; the call
/// wrote one record, and a call that changes nothing writes none. A tick put
/// on and taken off time after time reads as the last call left it. Refused,
/// each line by itself, with the others done: an entry the books don't
/// have, a line the entry doesn't have, an expense line, a line named twice.
/// A read key marks nothing.
///
/// Bug-catch: CM-R8 (a call that changes nothing writes a record), CM-R9
/// (an expense line marked), CM-R10 (a line a call names twice taken both
/// times), CM-R22 (a record of marks that doesn't say who made it),
/// CM-R11 (a record of marks written without its order), CM-R12 (a line's
/// status never given), CM-R13 (a record of marks not taken into what the
/// node reads), CM-R20 (a register row's other lines never said cleared).
#[tokio::test]
async fn a_bookkeeper_ticks_lines_and_unticks_one() {
    let node = node(true, None);
    open(&node, &[BANK, "Liabilities:Card", "Expenses:Rent"]).await;
    let grant = "mutation { grantAccess(name: \"Rea\", role: READ) { key } }";
    let body = send_as(&node, OPERATOR, grant, json!({})).await;
    let reader = body["data"]["grantAccess"]["key"].as_str();
    let reader = reader.unwrap_or_else(|| panic!("{body}")).to_owned();

    let first = entered(&node, payment(BANK, "Cheque 101", "900.00")).await;
    let second = entered(&node, payment(BANK, "Cheque 102", "75.00")).await;
    let third = entered(&node, payment(BANK, "Cheque 103", "12.00")).await;
    let card = entered(&node, payment("Liabilities:Card", "By card", "40.00")).await;
    assert_eq!(cleared(&node, &first).await, [false, false]);

    let before = records(&node).await;
    let ticked = [
        (&first, 1, true),
        (&second, 1, true),
        (&third, 1, true),
        (&card, 1, true),
    ];
    let body = set(&node, OPERATOR, &ticked).await;
    let answers = body["data"]["setCleared"].as_array();
    let answers = answers.unwrap_or_else(|| panic!("{body}"));
    assert_eq!(answers.len(), 4, "{body}");
    let done = json!({ "txid": first, "line": 1, "ok": true, "cleared": "CLEARED", "code": null });
    assert_eq!(answers[0], done, "{body}");
    assert!(answers.iter().all(|answer| answer["ok"] == true), "{body}");
    assert_eq!(records(&node).await, before + 1);
    // The record in the file: what it did, who made it and when.
    let path = node.directory.path().join("access.bean");
    let file = std::fs::read_to_string(&path).expect("the ledger file");
    let record = file
        .split("\n\n")
        .find(|record| record.contains("openledger-cleared"));
    let record = record.unwrap_or_else(|| panic!("{file}"));
    assert!(record.contains("event \"openledger-cleared\" \"4 marked, 0 unmarked\""));
    assert!(record.contains("\n  by: \"operator\""), "{record}");
    assert!(record.contains("\n  at: \"20"), "{record}");
    assert!(record.contains("\n  mark-order: \""), "{record}");
    assert!(!record.contains("uncleared"), "{record}");
    let body = set(&node, OPERATOR, &[(&third, 1, false)]).await;
    let off = json!({ "txid": third, "line": 1, "ok": true, "cleared": "NOT_CLEARED",
        "code": null });
    assert_eq!(body["data"]["setCleared"][0], off, "{body}");
    assert_eq!(records(&node).await, before + 2);

    for (entry, now) in [
        (&first, true),
        (&second, true),
        (&third, false),
        (&card, true),
    ] {
        assert_eq!(cleared(&node, entry).await, [false, now]);
    }
    // The journal says the same, and the entries are as they were.
    let journal = "{ journal { txid postings { cleared } } \
        journalPage { entries { postings { cleared } } } }";
    let body = send_as(&node, OPERATOR, journal, json!({})).await;
    let listed = body["data"]["journal"].as_array().expect("the journal");
    let of = |entry: &Value| {
        let mut listed = listed.iter();
        let found = listed.find(|listed| listed["txid"] == *entry);
        found.unwrap_or_else(|| panic!("{entry}: {body}")).clone()
    };
    assert_eq!(of(&first)["postings"][1]["cleared"], "CLEARED", "{body}");
    assert_eq!(of(&third)["postings"][1]["cleared"], "NOT_CLEARED");
    // The rent account's register reads each entry's bank line beside it.
    let register = "{ register(account: \"Expenses:Rent\", oldestFirst: true) \
        { narration otherLines { account cleared } } }";
    let body_of_register = send_as(&node, OPERATOR, register, json!({})).await;
    let rows = body_of_register["data"]["register"].as_array();
    let rows = rows.unwrap_or_else(|| panic!("{body_of_register}"));
    let beside = |narration: &str| {
        let mut rows = rows.iter();
        let row = rows.find(|row| row["narration"] == narration);
        row.unwrap_or_else(|| panic!("{narration}: {body_of_register}"))["otherLines"][0].clone()
    };
    let ticked = json!({ "account": BANK, "cleared": "CLEARED" });
    assert_eq!(beside("Cheque 101"), ticked, "{body_of_register}");
    let unticked = json!({ "account": BANK, "cleared": "NOT_CLEARED" });
    assert_eq!(beside("Cheque 103"), unticked, "{body_of_register}");
    let paged = body["data"]["journalPage"]["entries"].as_array();
    let ticks = paged.expect("a page").iter();
    let ticks = ticks.filter(|entry| entry["postings"][1]["cleared"] == "CLEARED");
    assert_eq!(ticks.count(), 3, "{body}");
    let history = "query($txid: TxId!) { entryHistory(txid: $txid) \
        { currentTxid versionCount changes { kind } } }";
    let body = send_as(&node, OPERATOR, history, json!({ "txid": first })).await;
    let history = &body["data"]["entryHistory"];
    assert_eq!(history["currentTxid"], first, "{body}");
    assert_eq!(history["versionCount"], 1, "{body}");
    assert_eq!(history["changes"].as_array().map(Vec::len), Some(0));

    // As asked already: done, and nothing written.
    let written = records(&node).await;
    let body = set(&node, OPERATOR, &[(&first, 1, true), (&third, 1, false)]).await;
    let answers = &body["data"]["setCleared"];
    assert_eq!(answers[0]["ok"], true, "{body}");
    assert_eq!(answers[0]["cleared"], "CLEARED", "{body}");
    assert_eq!(answers[1]["ok"], true, "{body}");
    assert_eq!(answers[1]["cleared"], "NOT_CLEARED", "{body}");
    assert_eq!(records(&node).await, written);

    // On and off, time after time: the last call says.
    for turn in 0..8 {
        let on = turn % 2 == 0;
        let body = set(&node, OPERATOR, &[(&third, 1, on)]).await;
        assert_eq!(body["data"]["setCleared"][0]["ok"], true, "{body}");
        assert_eq!(cleared(&node, &third).await, [false, on], "turn {turn}");
    }
    assert_eq!(records(&node).await, written + 8);

    // Refused each by itself; the one good line among them is done.
    let nowhere = json!("0".repeat(64));
    let asked = [
        (&nowhere, 1, true),
        (&second, 2, true),
        (&second, 0, true),
        (&third, 1, true),
        (&third, 1, false),
    ];
    let body = set(&node, OPERATOR, &asked).await;
    let answers = body["data"]["setCleared"].as_array();
    let answers = answers.unwrap_or_else(|| panic!("{body}"));
    let codes: Vec<&Value> = answers.iter().map(|answer| &answer["code"]).collect();
    let expected = json!([
        "NO_SUCH_TRANSACTION",
        "NO_SUCH_LINE",
        "NOT_A_CLEARABLE_ACCOUNT",
        null,
        "GIVEN_TWICE"
    ]);
    assert_eq!(json!(codes), expected, "{body}");
    assert_eq!(answers[0]["cleared"], Value::Null, "{body}");
    assert_eq!(answers[2]["cleared"], "NOT_CLEARED", "{body}");
    assert_eq!(answers[2]["ok"], false, "{body}");
    assert_eq!(answers[3]["ok"], true, "{body}");
    // The line named twice is said as the call leaves it: ticked.
    assert_eq!(answers[4]["cleared"], "CLEARED", "{body}");
    assert_eq!(cleared(&node, &second).await, [false, true]);
    assert_eq!(cleared(&node, &third).await, [false, true]);
    assert_eq!(records(&node).await, written + 9);

    // A read key reads the marks and sets none.
    let body = send_as(&node, &reader, SHOWN, json!({ "txid": first })).await;
    let line = &body["data"]["transaction"]["postings"][1];
    assert_eq!(line["cleared"], "CLEARED", "{body}");
    let body = set(&node, &reader, &[(&first, 1, false)]).await;
    assert!(
        body["data"].is_null() && body["errors"].is_array(),
        "{body}"
    );
    assert_eq!(cleared(&node, &first).await, [false, true]);
}

/// 019 unit 1: a mark follows its line through what happens to its entry.
/// Edited to another amount the line isn't cleared, and the older version
/// isn't either; edited back, with other words, it is again, with no record
/// written. Voided it isn't, and can't be marked; restored it is. Deleted it
/// isn't; restored it is. A line a bank row is matched to is cleared with no
/// record, and its mark can't be taken off; with the match off it is as the
/// person left it. All of it after a restart too.
///
/// Bug-catch: CM-R14 (an older version's line read as cleared), CM-R15 (a
/// version that isn't the entry now takes a mark), CM-R16 (a voided entry
/// takes a mark), CM-R17 (a bank's line unmarked), CM-R21 (a suggested
/// entry's lines never said cleared).
#[tokio::test]
async fn a_mark_follows_its_line_through_what_happens_to_its_entry() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let cheque = entered(&node, payment(BANK, "Cheque 101", "900.00")).await;
    let body = set(&node, OPERATOR, &[(&cheque, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][0]["ok"], true, "{body}");

    // Another amount; then the first one again, with other words.
    let edit = "mutation($txid: TxId!, $input: TransactionInput!) \
        { editTransaction(txid: $txid, input: $input) { txid } }";
    let edited = async |from: &Value, narration: &str, number: &str| {
        let sent = json!({ "txid": from, "input": payment(BANK, narration, number) });
        let body = send_as(&node, OPERATOR, edit, sent).await;
        let made = body["data"]["editTransaction"]["txid"].clone();
        assert!(made.is_string(), "{body}");
        made
    };
    let dearer = edited(&cheque, "Cheque 101", "950.00").await;
    assert_eq!(cleared(&node, &dearer).await, [false, false]);
    assert_eq!(cleared(&node, &cheque).await, [false, false]);
    let body = set(&node, OPERATOR, &[(&cheque, 1, true)]).await;
    assert_eq!(
        body["data"]["setCleared"][0]["code"], "NOT_CURRENT",
        "{body}"
    );
    let again = edited(&dearer, "Cheque 101, March", "900.00").await;
    assert_eq!(cleared(&node, &again).await, [false, true]);
    assert_eq!(cleared(&node, &cheque).await, [false, false]);
    let versions = "query($txid: TxId!) { entryHistory(txid: $txid) \
        { versions { txid postings { cleared } } } }";
    let body = send_as(&node, OPERATOR, versions, json!({ "txid": again })).await;
    let versions = body["data"]["entryHistory"]["versions"].as_array();
    let versions = versions.unwrap_or_else(|| panic!("{body}"));
    assert_eq!(versions.len(), 3, "{body}");
    for version in versions {
        let now = version["txid"] == again;
        let expected = if now { "CLEARED" } else { "NOT_CLEARED" };
        assert_eq!(version["postings"][1]["cleared"], expected, "{body}");
    }

    // Voided, and restored.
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
    assert_eq!(cleared(&node, &voided).await, [false, false]);
    let body = set(&node, OPERATOR, &[(&voided, 1, true)]).await;
    let refused = json!({ "txid": voided, "line": 1, "ok": false, "cleared": "NOT_CLEARED",
        "code": "VOIDED" });
    assert_eq!(body["data"]["setCleared"][0], refused, "{body}");
    let unvoided = changed(restore, "restoreTransactions", &voided).await;
    assert_eq!(cleared(&node, &unvoided).await, [false, true]);

    // Deleted, and restored.
    let delete = "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) \
        { ok } }";
    let items = json!({ "items": [{ "txid": unvoided }] });
    let body = send_as(&node, OPERATOR, delete, items).await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    let deleted = "{ deletedEntries { entries { transaction { postings { cleared } } } } }";
    let body = send_as(&node, OPERATOR, deleted, json!({})).await;
    let lines = &body["data"]["deletedEntries"]["entries"][0]["transaction"]["postings"];
    assert_eq!(lines[1]["cleared"], "NOT_CLEARED", "{body}");
    let body = set(&node, OPERATOR, &[(&unvoided, 1, true)]).await;
    assert_eq!(
        body["data"]["setCleared"][0]["code"], "NOT_CURRENT",
        "{body}"
    );
    let restored = changed(restore, "restoreTransactions", &unvoided).await;
    assert_eq!(cleared(&node, &restored).await, [false, true]);
    assert_eq!(
        node.ledger
            .read()
            .await
            .read_model()
            .cleared_marks()
            .named(),
        1
    );

    // A bank row matched to an entry nobody ticked.
    let other = entered(&node, payment(BANK, "Cheque 102", "75.00")).await;
    let rows = json!([{ "date": "2026-03-02", "amount": "-75.00", "currency": "USD",
        "description": "CHECK 102" }]);
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"march.csv\", rows: $rows) { added } }";
    let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");
    let inbox = "{ bankInbox { transactions { transactionId \
        suggestedMatches { postings { cleared } } } } }";
    let body = send_as(&node, OPERATOR, inbox, json!({})).await;
    let waiting = &body["data"]["bankInbox"]["transactions"][0];
    let row = waiting["transactionId"].clone();
    let suggested = &waiting["suggestedMatches"][0]["postings"][1];
    assert_eq!(suggested["cleared"], "NOT_CLEARED", "{body}");
    let match_row = "mutation($items: [MatchInput!]!) { matchBankTransactions(items: $items) \
        { ok txid } }";
    let matched = async |entry: &Value| {
        let items = json!({ "items": [{ "transactionId": row, "txid": entry }] });
        let body = send_as(&node, OPERATOR, match_row, items).await;
        assert_eq!(
            body["data"]["matchBankTransactions"][0]["ok"], true,
            "{body}"
        );
        body["data"]["matchBankTransactions"][0]["txid"].clone()
    };
    let unmatch = "mutation($items: [UnmatchInput!]!) { unmatchBankTransactions(items: $items) \
        { ok currentTxid } }";
    let unmatched = async |entry: &Value| {
        let items = json!({ "items": [{ "txid": entry, "transactionId": row }] });
        let body = send_as(&node, OPERATOR, unmatch, items).await;
        assert_eq!(
            body["data"]["unmatchBankTransactions"][0]["ok"], true,
            "{body}"
        );
        body["data"]["unmatchBankTransactions"][0]["currentTxid"].clone()
    };
    let before = records(&node).await;
    let banked = matched(&other).await;
    assert_eq!(cleared(&node, &banked).await, [false, true]);
    let body = set(&node, OPERATOR, &[(&banked, 1, false), (&banked, 0, true)]).await;
    let kept = json!({ "txid": banked, "line": 1, "ok": false, "cleared": "CLEARED",
        "code": "BANK_LINE" });
    assert_eq!(body["data"]["setCleared"][0], kept, "{body}");
    assert_eq!(cleared(&node, &banked).await, [false, true]);
    let after_match = records(&node).await;
    let body = set(&node, OPERATOR, &[(&banked, 1, true)]).await;
    let done = json!({ "txid": banked, "line": 1, "ok": true, "cleared": "CLEARED",
        "code": null });
    assert_eq!(body["data"]["setCleared"][0], done, "{body}");
    assert_eq!(records(&node).await, after_match);
    assert!(after_match > before);
    let free = unmatched(&banked).await;
    assert_eq!(cleared(&node, &free).await, [false, false]);
    // Ticked by a person, matched, and the match taken off: the tick stays.
    let body = set(&node, OPERATOR, &[(&free, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][0]["ok"], true, "{body}");
    let banked = matched(&free).await;
    let free = unmatched(&banked).await;
    assert_eq!(cleared(&node, &free).await, [false, true]);
    // Its row waits again, and suggests the entry with its tick.
    let body = send_as(&node, OPERATOR, inbox, json!({})).await;
    let waiting = &body["data"]["bankInbox"]["transactions"][0];
    let suggested = &waiting["suggestedMatches"][0]["postings"];
    assert_eq!(suggested[0]["cleared"], "NOT_CLEARED", "{body}");
    assert_eq!(suggested[1]["cleared"], "CLEARED", "{body}");

    // A restart reads the same from the file.
    let restored = restored.as_str().expect("a txid");
    let free = free.as_str().expect("a txid");
    let dearer = dearer.as_str().expect("a txid");
    let path = node.directory.path().join("access.bean");
    let booted =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    let read_model = booted.read_model();
    assert_eq!(are_cleared(read_model, restored), [false, true]);
    assert_eq!(are_cleared(read_model, free), [false, true]);
    assert_eq!(are_cleared(read_model, dearer), [false, false]);
    let live = node.ledger.read().await;
    assert_eq!(
        read_model.cleared_marks().named(),
        live.read_model().cleared_marks().named()
    );
}

/// 019 unit 1: a call marks 1,000 lines and writes them as one record,
/// which a restart reads; one line more and the call is refused whole.
///
/// Bug-catch: CM-R18 (a call of more than 1,000 lines taken), CM-R19 (the
/// books write a record of any number of lines).
#[tokio::test]
async fn a_call_marks_a_thousand_lines_in_one_record() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    // Ten entries, each a hundred lines on the bank account and one beside.
    let mut entries = Vec::new();
    for entry in 0..10 {
        let mut lines = Vec::new();
        let mut total = rust_decimal::Decimal::ZERO;
        for line in 1..=100 {
            let number = rust_decimal::Decimal::new(i64::from(entry * 1_000 + line), 2);
            total += number;
            lines.push(json!({ "account": BANK,
                "amount": { "number": format!("-{number}"), "currency": "USD" } }));
        }
        lines.push(json!({ "account": "Expenses:Rent",
            "amount": { "number": total.to_string(), "currency": "USD" } }));
        let input = json!({ "date": "2026-03-01", "narration": format!("Batch {entry}"),
            "postings": lines });
        entries.push(entered(&node, input).await);
    }
    let every = entries.iter();
    let every = every.flat_map(|entry| (0..100).map(move |line| (entry, line, true)));
    let mut asked: Vec<(&Value, usize, bool)> = every.collect();
    assert_eq!(asked.len(), 1_000);

    let before = records(&node).await;
    asked.push((&entries[0], 100, true));
    let body = set(&node, OPERATOR, &asked).await;
    let code = &body["errors"][0]["extensions"]["code"];
    assert_eq!(code, "INVALID_INPUT", "{body}");
    assert_eq!(records(&node).await, before);
    asked.pop();
    let body = set(&node, OPERATOR, &asked).await;
    let answers = body["data"]["setCleared"].as_array();
    let answers = answers.unwrap_or_else(|| panic!("{body}"));
    assert_eq!(answers.len(), 1_000);
    assert!(answers.iter().all(|answer| answer["ok"] == true));
    assert_eq!(records(&node).await, before + 1);
    let mut expected = vec![true; 100];
    expected.push(false);
    assert_eq!(cleared(&node, &entries[9]).await, expected);

    let path = node.directory.path().join("access.bean");
    let booted =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    assert_eq!(booted.read_model().cleared_marks().named(), 1_000);
    let last = entries[9].as_str().expect("a txid");
    assert_eq!(are_cleared(booted.read_model(), last), expected);

    // The books' own limits, whoever calls: a record names 1 to 1,000
    // lines, none with a space in its name.
    let mut service = node.ledger.write().await;
    let held = service.dag().length();
    let named = |count: usize| -> Vec<String> {
        let names = (0..count).map(|place| format!("aa11:{place}:-1:USD:Assets:Bank"));
        names.collect()
    };
    let unsigned = |_: &str, _: &str, _: &str| None;
    let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 23).expect("a date");
    let fields = || {
        let nonce = ledger::access_record::ACCESS_RECORD_NONCE.to_owned();
        ledger::model::Metadata::from([(nonce, crate::access_list::new_record_nonce())])
    };
    let spaced = vec!["aa11:1:-1:USD:Assets:Bank bb22:1:-1:USD:Assets:Bank".to_owned()];
    for (marked, unmarked) in [
        (named(1_001), Vec::new()),
        (named(600), named(401)),
        (Vec::new(), Vec::new()),
        (spaced, Vec::new()),
    ] {
        let refused =
            service.record_cleared_event_staged(date, &marked, &unmarked, &[], fields(), unsigned);
        assert!(refused.is_err(), "{} and {}", marked.len(), unmarked.len());
    }
    assert_eq!(service.dag().length(), held);
}

/// 019 unit 1: a record of marks the operator types into the `.bean` is
/// taken at the next start, as a company label typed there is: the line it
/// names is cleared, and the expense line it names beside isn't. One typed
/// with an order far past the clock doesn't hold its line for good: a record
/// written after it says.
///
/// Bug-catch: CM-R7 (an expense line a record names read as cleared), CM-R13
/// (a record of marks not taken into what the node reads), CM-R25 (a new
/// record given the clock's order alone).
#[tokio::test]
async fn a_record_typed_into_the_file_is_taken() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let cheque = entered(&node, payment(BANK, "Cheque 101", "900.00")).await;
    let cheque = cheque.as_str().expect("a txid");
    let path = node.directory.path().join("access.bean");
    let mut file = std::fs::read_to_string(&path).expect("the ledger file");
    file.push_str(&format!(
        "\n2026-12-23 event \"openledger-cleared\" \"typed\"\n  cleared: \
         \"{cheque}:1:-900:USD:Assets:Bank {cheque}:1:900:USD:Expenses:Rent\"\n"
    ));
    std::fs::write(&path, file).expect("written");
    let booted =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    assert_eq!(are_cleared(booted.read_model(), cheque), [false, true]);
    assert_eq!(booted.read_model().cleared_marks().named(), 2);

    // Typed with an order far past the clock: a record written after it
    // still takes the mark off.
    let mut file = std::fs::read_to_string(&path).expect("the ledger file");
    file.push_str(&format!(
        "\n2026-12-24 event \"openledger-cleared\" \"typed again\"\n  mark-order: \
         \"9000000000\"\n  cleared: \"{cheque}:1:-900:USD:Assets:Bank\"\n"
    ));
    std::fs::write(&path, file).expect("written");
    let mut booted =
        ledger::service::LedgerService::boot(&path, "test-node".to_owned()).expect("booted");
    assert_eq!(are_cleared(booted.read_model(), cheque), [false, true]);
    let name = format!("{cheque}:1:-900:USD:Assets:Bank");
    let nonce = ledger::access_record::ACCESS_RECORD_NONCE.to_owned();
    let fields = ledger::model::Metadata::from([(nonce, crate::access_list::new_record_nonce())]);
    let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).expect("a date");
    let written =
        booted.record_cleared_event_staged(date, &[], &[name], &[], fields, |_, _, _| None);
    assert!(written.is_ok(), "{written:?}");
    assert_eq!(are_cleared(booted.read_model(), cheque), [false, false]);
}

/// 019 unit 2: an account's register says of each row which of its entry's
/// lines it is, whether that line is a bank's, and whether it is cleared;
/// and lists only the rows of the statuses asked for, the page's total
/// counting those. No list, and an empty one, ask for every row. A row's
/// `txid` and `line` are what `setCleared` takes.
///
/// Bug-catch: CM-R26 (a register row's own status never given), CM-R27 (a
/// row's line said to be the first), CM-R28 (a row never said to be the
/// bank's), CM-R29 (the register asked for a status gives every row),
/// CM-R30 (an empty list of statuses gives no row), CM-R31 (an entry's
/// cleared lines given to the entry after it).
#[tokio::test]
async fn the_register_says_which_rows_are_cleared_and_lists_them() {
    let node = node(true, None);
    open(&node, &[BANK, "Expenses:Rent"]).await;
    let first = entered(&node, payment(BANK, "Cheque 101", "900.00")).await;
    entered(&node, payment(BANK, "Cheque 102", "75.00")).await;
    entered(&node, payment(BANK, "Cheque 103", "12.00")).await;
    // Its bank line is its first.
    let bank_first = json!({ "date": "2026-03-01", "narration": "Bank first", "postings": [
        { "account": BANK, "amount": { "number": "-40.00", "currency": "USD" } },
        { "account": "Expenses:Rent", "amount": { "number": "40.00", "currency": "USD" } } ] });
    entered(&node, bank_first).await;
    // Matched to a statement's row: the bank's line.
    let fourth = entered(&node, payment(BANK, "Cheque 104", "60.00")).await;
    let rows = json!([{ "date": "2026-03-02", "amount": "-60.00", "currency": "USD",
        "description": "CHECK 104" }]);
    let upload = "mutation($rows: [StatementRow!]!) { uploadBankStatement(ledgerAccount: \
        \"Assets:Bank\", name: \"march.csv\", rows: $rows) { added } }";
    let body = send_as(&node, OPERATOR, upload, json!({ "rows": rows })).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");
    let inbox = "{ bankInbox { transactions { transactionId } } }";
    let body = send_as(&node, OPERATOR, inbox, json!({})).await;
    let row = body["data"]["bankInbox"]["transactions"][0]["transactionId"].clone();
    let match_row = "mutation($items: [MatchInput!]!) { matchBankTransactions(items: $items) \
        { ok } }";
    let items = json!({ "items": [{ "transactionId": row, "txid": fourth }] });
    let body = send_as(&node, OPERATOR, match_row, items).await;
    assert_eq!(
        body["data"]["matchBankTransactions"][0]["ok"], true,
        "{body}"
    );
    // Ticked, then voided: no tick shows.
    let void = entered(&node, payment(BANK, "Voided", "5.00")).await;
    let body = set(&node, OPERATOR, &[(&first, 1, true), (&void, 1, true)]).await;
    assert_eq!(body["data"]["setCleared"][1]["ok"], true, "{body}");
    let voiding = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok } }";
    let body = send_as(&node, OPERATOR, voiding, json!({ "txids": [void] })).await;
    assert_eq!(body["data"]["voidTransactions"][0]["ok"], true, "{body}");

    let register = "query($cleared: [ClearedStatus!], $limit: Int = 100, $offset: Int = 0) { \
        register(account: \"Assets:Bank\", oldestFirst: true, cleared: $cleared) \
            { narration txid line bankLine cleared voided balance { number } } \
        registerPage(account: \"Assets:Bank\", oldestFirst: true, cleared: $cleared, \
            limit: $limit, offset: $offset) { total rows { narration } } }";
    let read = async |variables: Value| {
        let body = send_as(&node, OPERATOR, register, variables).await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"].clone()
    };
    // The rows' narrations, sorted, and the page's total.
    let listed = async |variables: Value| -> (Vec<String>, Value) {
        let data = read(variables).await;
        let rows = data["register"].as_array().expect("rows");
        let narrations = rows.iter().filter_map(|row| row["narration"].as_str());
        let mut narrations: Vec<String> = narrations.map(str::to_owned).collect();
        narrations.sort();
        (narrations, data["registerPage"]["total"].clone())
    };
    let named = |names: &[&str]| -> Vec<String> {
        let mut names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        names.sort();
        names
    };
    let every = named(&[
        "Bank first",
        "Cheque 101",
        "Cheque 102",
        "Cheque 103",
        "Cheque 104",
        "Voided",
    ]);

    let data = read(json!({})).await;
    let rows = data["register"].as_array().expect("rows").clone();
    let of = |narration: &str| {
        let mut rows = rows.iter();
        let row = rows.find(|row| row["narration"] == narration);
        row.unwrap_or_else(|| panic!("{narration}: {data}")).clone()
    };
    let said = |narration: &str| {
        let row = of(narration);
        json!([row["line"], row["bankLine"], row["cleared"], row["voided"]])
    };
    assert_eq!(said("Cheque 101"), json!([1, false, "CLEARED", false]));
    assert_eq!(said("Cheque 102"), json!([1, false, "NOT_CLEARED", false]));
    assert_eq!(said("Bank first"), json!([0, false, "NOT_CLEARED", false]));
    assert_eq!(said("Cheque 104"), json!([1, true, "CLEARED", false]));
    assert_eq!(said("Voided"), json!([1, false, "NOT_CLEARED", true]));

    // A row's own `txid` and `line` mark it.
    let bank_first = of("Bank first");
    let line = usize::try_from(bank_first["line"].as_u64().expect("a line")).expect("a line");
    let body = set(&node, OPERATOR, &[(&bank_first["txid"], line, true)]).await;
    assert_eq!(body["data"]["setCleared"][0]["ok"], true, "{body}");

    let ticked = named(&["Bank first", "Cheque 101", "Cheque 104"]);
    let unticked = named(&["Cheque 102", "Cheque 103", "Voided"]);
    assert_eq!(listed(json!({})).await, (every.clone(), json!(6)));
    assert_eq!(
        listed(json!({ "cleared": [] })).await,
        (every.clone(), json!(6))
    );
    assert_eq!(
        listed(json!({ "cleared": ["CLEARED"] })).await,
        (ticked, json!(3))
    );
    assert_eq!(
        listed(json!({ "cleared": ["NOT_CLEARED"] })).await,
        (unticked, json!(3))
    );
    let both = json!({ "cleared": ["NOT_CLEARED", "CLEARED"] });
    assert_eq!(listed(both).await, (every, json!(6)));
    // The total counts those asked for, whatever the page.
    let paged = json!({ "cleared": ["CLEARED"], "limit": 1, "offset": 1 });
    let data = read(paged).await;
    let page = &data["registerPage"];
    assert_eq!(page["total"], 3, "{page}");
    let second = json!([{ "narration": data["register"][1]["narration"] }]);
    assert_eq!(page["rows"], second, "{data}");
    // The rows left out change no balance: each row asked for carries the
    // account's balance just after it, as it does among every row.
    for row in data["register"].as_array().expect("rows") {
        let among_all = of(row["narration"].as_str().expect("a narration"));
        assert_eq!(row["balance"], among_all["balance"], "{data}");
        assert!(row["balance"][0]["number"].is_string(), "{data}");
    }
}
