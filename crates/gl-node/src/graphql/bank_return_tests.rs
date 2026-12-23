//! Editing and deleting entries from the bank feed, and the bank inbox taking
//! back what is deleted (`docs/build-log/014-corrections`, unit 4a), and what
//! the bank does to a booked transaction (unit 4b).

use serde_json::{json, Value};

use crate::access_control::Role;
use crate::graphql::plaid::tests::{mapped, operator, page, run, Fixture};
use crate::plaid::tests::{self as mock, ITEM_IDENTIFIER};

const INBOX: &str = "{ bankInbox { total transactions { transactionId accountId ledgerAccount \
    date amount { number currency } payee } } }";
const IGNORED: &str = "{ ignoredBankTransactions { total transactions { transactionId reason } } }";

/// Plaid on, the checking account mapped, `Expenses:Office` open, and t1
/// (-12.34) and t4 (+200) waiting in the bank inbox.
async fn waiting() -> Fixture {
    let fixture = mapped(true).await;
    let open = r#"mutation { openAccount(name: "Expenses:Office", date: "2026-01-01") }"#;
    let body = operator(&fixture.schema, open).await;
    assert!(body["errors"].is_null(), "{body}");
    fixture.mock.synchronize_page(page(
        vec![
            mock::synchronize_transaction("t1", "acc1", 12.34, "2026-11-01", false),
            mock::synchronize_transaction("t4", "acc1", -200.0, "2026-11-03", false),
        ],
        vec![],
        vec![],
    ));
    let body = operator(&fixture.schema, &fetch()).await;
    assert_eq!(body["data"]["fetchBankTransactions"]["added"], 2, "{body}");
    fixture
}

fn fetch() -> String {
    format!(r#"mutation {{ fetchBankTransactions(itemId: "{ITEM_IDENTIFIER}") {{ added }} }}"#)
}

/// Book t1 on `Expenses:Office`: the entry's txid.
async fn book(fixture: &Fixture) -> String {
    let classify = r#"mutation { classifyBankTransactions(items: [{ transactionId: "t1",
        account: "Expenses:Office" }]) { ok txid code } }"#;
    let body = run(&fixture.schema, Role::Write, classify).await;
    let booking = &body["data"]["classifyBankTransactions"][0];
    assert_eq!(booking["ok"], true, "{body}");
    booking["txid"].as_str().expect("a txid").to_owned()
}

/// Delete `identifier`, excluding its bank transaction from the inbox or not:
/// `[ok, code, bankOutcome]`.
async fn delete(fixture: &Fixture, identifier: &str, exclude: bool) -> Value {
    let query = format!(
        r#"mutation {{ deleteTransactions(items: [{{ txid: "{identifier}",
        excludeFromInbox: {exclude} }}]) {{ ok code bankOutcome }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &query).await;
    let deletion = &body["data"]["deleteTransactions"][0];
    assert!(deletion.is_object(), "{body}");
    json!([deletion["ok"], deletion["code"], deletion["bankOutcome"]])
}

/// Delete `identifier` as a delete from another server arrives: in the books,
/// with no word to the bank inbox.
async fn delete_elsewhere(fixture: &Fixture, identifier: &str, exclude: bool) {
    let mut service = fixture.ledger.write().await;
    let writer = ledger::service::ChangeWriter {
        entered_by: None,
        corrected_at: "2026-12-01T10:00:00Z",
        fits: &mut |_| Ok(()),
        sign: &|_, _, _| None,
        batch: None,
        undoes: None,
    };
    let deletion = ledger::service::Deletion {
        identifier,
        excluded_from_inbox: exclude,
    };
    let deleted = service.delete_transactions_staged(&[deletion], writer);
    assert!(deleted[0].is_ok(), "{deleted:?}");
    service.persist_or_reload().expect("commits");
}

/// The ids waiting in the bank inbox, as `bankInbox` lists them.
async fn waiting_identifiers(fixture: &Fixture) -> Vec<String> {
    let body = run(&fixture.schema, Role::Write, INBOX).await;
    let transactions = body["data"]["bankInbox"]["transactions"].as_array();
    let transactions = transactions.unwrap_or_else(|| panic!("{body}"));
    let identifiers = transactions.iter().map(|transaction| {
        let identifier = transaction["transactionId"].as_str();
        identifier.unwrap_or_default().to_owned()
    });
    identifiers.collect()
}

/// The ids the bank inbox file holds waiting, read from the disk.
fn waiting_on_disk(fixture: &Fixture) -> Vec<String> {
    let inbox = crate::bank_inbox::BankInbox::open(fixture._directory.path()).expect("an inbox");
    inbox.contents().waiting.keys().cloned().collect()
}

/// A deleted entry from the bank feed puts its transaction back in the bank
/// inbox as the bank sent it, at once; booked again, it continues the same
/// entry, whose history says so, and the books hold it once. Deleted again
/// with `excludeFromInbox`, it goes among the ignored instead; once Plaid
/// removes it from there, it doesn't come back.
///
/// Bug-catch: CO-R91 (put back only at the next read), CO-R92 (put back
/// again), CO-R93 (booking it again refused as booked already), CO-R94
/// (booked as a new entry: refused `ENTRY_DELETED`), CO-R95 (excluded put back
/// as waiting), CO-R96 (the booking remembered since this node started
/// refusing it).
#[tokio::test]
async fn a_deleted_bank_entry_goes_back_to_the_inbox_and_is_booked_again() {
    let fixture = waiting().await;
    let first = book(&fixture).await;
    let deleted = delete(&fixture, &first, false).await;
    assert_eq!(deleted, json!([true, null, "IN_INBOX"]));
    assert_eq!(waiting_on_disk(&fixture), ["t1", "t4"]);
    let body = run(&fixture.schema, Role::Write, INBOX).await;
    let inbox = &body["data"]["bankInbox"];
    assert_eq!(inbox["total"], 2, "{body}");
    let back = &inbox["transactions"][0];
    assert_eq!(back["transactionId"], "t1", "{body}");
    assert_eq!(back["accountId"], "acc1");
    assert_eq!(back["ledgerAccount"], "Assets:Bank:Checking");
    assert_eq!(back["date"], "2026-11-01");
    let amount = json!({ "number": "-12.34", "currency": "USD" });
    assert_eq!(back["amount"], amount);
    assert_eq!(back["payee"], "Corner Shop");

    let again = book(&fixture).await;
    assert_ne!(again, first);
    let history = format!(
        r#"{{ entryHistory(txid: "{again}") {{ entryId currentTxid changes {{ kind applied }} }} }}"#
    );
    let body = operator(&fixture.schema, &history).await;
    let history = &body["data"]["entryHistory"];
    assert_eq!(history["entryId"], first.as_str(), "{body}");
    assert_eq!(history["currentTxid"], again.as_str());
    let changes = json!([
        { "kind": "DELETED", "applied": true },
        { "kind": "POSTED_AGAIN", "applied": true },
    ]);
    assert_eq!(history["changes"], changes);
    let journal = operator(&fixture.schema, "{ journal { links } }").await;
    let entries = journal["data"]["journal"].as_array().expect("a journal");
    let link = json!(["plaid-t1"]);
    let booked = entries.iter().filter(|entry| entry["links"] == link);
    assert_eq!(booked.count(), 1, "{journal}");
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);

    let deleted = delete(&fixture, &again, true).await;
    assert_eq!(deleted, json!([true, null, "EXCLUDED"]));
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    let ignored = &body["data"]["ignoredBankTransactions"];
    assert_eq!(ignored["total"], 1, "{body}");
    let excluded = &ignored["transactions"][0];
    assert_eq!(excluded["transactionId"], "t1");
    let reason = excluded["reason"].as_str().unwrap_or_default();
    assert!(reason.contains("excluded"), "{body}");

    fixture
        .mock
        .synchronize_page(page(vec![], vec![], vec!["t1"]));
    let body = operator(&fixture.schema, &fetch()).await;
    assert!(body["errors"].is_null(), "{body}");
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    let total = &body["data"]["ignoredBankTransactions"]["total"];
    assert_eq!(total, 0, "{body}");
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
}

/// A delete another server made, which reached this one, is put back before
/// the bank inbox is read or changed: a booking, a read, an ignore and a
/// restore each find it there.
///
/// Bug-catch: CO-R97 (not before a read), CO-R108 (nor a booking), CO-R109
/// (nor an ignore), CO-R110 (nor a restore).
#[tokio::test]
async fn a_delete_from_another_server_is_put_back_before_the_inbox_is_used() {
    let fixture = waiting().await;
    let first = book(&fixture).await;
    delete_elsewhere(&fixture, &first, false).await;
    let again = book(&fixture).await;

    delete_elsewhere(&fixture, &again, false).await;
    assert_eq!(waiting_identifiers(&fixture).await, ["t1", "t4"]);
    let again = book(&fixture).await;

    delete_elsewhere(&fixture, &again, false).await;
    let ignore = r#"mutation { ignoreBankTransactions(items: [{ transactionId: "t1" }])
        { ok code } }"#;
    let body = run(&fixture.schema, Role::Write, ignore).await;
    let ignored = &body["data"]["ignoreBankTransactions"][0];
    assert_eq!(ignored["ok"], true, "{body}");

    let restore = r#"mutation { restoreBankTransactions(transactionIds: ["t1"]) { ok code } }"#;
    let body = run(&fixture.schema, Role::Write, restore).await;
    let restored = &body["data"]["restoreBankTransactions"][0];
    assert_eq!(restored["ok"], true, "{body}");
    let again = book(&fixture).await;
    delete_elsewhere(&fixture, &again, true).await;
    let body = run(&fixture.schema, Role::Write, restore).await;
    let restored = &body["data"]["restoreBankTransactions"][0];
    assert_eq!(restored["ok"], true, "{body}");
    assert_eq!(waiting_on_disk(&fixture), ["t1", "t4"]);
}

/// Edit `identifier` to `postings` on `date` with `links`: the error code, if
/// any.
async fn edit(
    fixture: &Fixture,
    identifier: &str,
    date: &str,
    links: &str,
    postings: &str,
) -> Value {
    let query = format!(
        r#"mutation {{ editTransaction(txid: "{identifier}", input: {{ date: "{date}",
        payee: "Corner Shop", links: {links}, postings: {postings} }}) {{ txid }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &query).await;
    body["errors"][0]["extensions"]["code"].clone()
}

/// An edit of an entry from the bank feed keeps what the bank says: its date,
/// its bank link, and the bank's line first, with its account and amount. The
/// other lines, the payee and the narration change. Nor may an edit put a bank
/// link on another entry. The API marks the bank's line.
///
/// Bug-catch: CO-R98 (the bank's line not checked), CO-R99 (its date), CO-R100
/// (its link), CO-R101 (a bank link put on another entry), CO-R102 (the line
/// not marked).
#[tokio::test]
async fn an_edit_keeps_what_the_bank_says() {
    let fixture = waiting().await;
    let entry = book(&fixture).await;
    let shown =
        format!(r#"{{ transaction(txid: "{entry}") {{ postings {{ account bankLine }} }} }}"#);
    let body = operator(&fixture.schema, &shown).await;
    let marked = json!([
        { "account": "Assets:Bank:Checking", "bankLine": true },
        { "account": "Expenses:Office", "bankLine": false },
    ]);
    assert_eq!(body["data"]["transaction"]["postings"], marked, "{body}");

    let bank =
        r#"{ account: "Assets:Bank:Checking", amount: { number: "-12.34", currency: "USD" } }"#;
    let other_amount =
        r#"{ account: "Assets:Bank:Checking", amount: { number: "-12.00", currency: "USD" } }"#;
    let other = r#"{ account: "Expenses:Uncategorized" }"#;
    let link = r#"["plaid-t1"]"#;
    let refused = [
        ("2026-11-02", link, format!("[{bank}, {other}]")),
        ("2026-11-01", "[]", format!("[{bank}, {other}]")),
        ("2026-11-01", link, format!("[{other}, {bank}]")),
        ("2026-11-01", link, format!("[{other_amount}, {other}]")),
    ];
    for (date, links, postings) in &refused {
        let code = edit(&fixture, &entry, date, links, postings).await;
        assert_eq!(code, "BANK_LINE_CHANGED", "{date} {links} {postings}");
    }
    let postings = format!("[{bank}, {other}]");
    let code = edit(&fixture, &entry, "2026-11-01", link, &postings).await;
    assert_eq!(code, Value::Null, "the other line moves");

    let postings = r#"[{ account: "Expenses:Office", amount: { number: "5", currency: "USD" } },
        { account: "Assets:Bank:Checking" }]"#;
    let append = format!(
        r#"mutation {{ appendTransaction(input: {{ date: "2026-11-05", narration: "Paper",
        postings: {postings} }}) {{ txid }} }}"#
    );
    let body = operator(&fixture.schema, &append).await;
    let appended = body["data"]["appendTransaction"]["txid"].as_str();
    let appended = appended.unwrap_or_else(|| panic!("{body}"));
    let links = r#"["plaid-t9"]"#;
    let code = edit(&fixture, appended, "2026-11-05", links, postings).await;
    assert_eq!(code, "BANK_LINE_CHANGED");
}

/// On the server with the banks, an entry whose bank account no bank maps now
/// is refused `BANK_NOT_CONNECTED`: it couldn't go back to the inbox. With
/// `excludeFromInbox` it is deleted, and goes among the ignored once the
/// account is mapped again. A row waiting on that account has no entries to
/// be matched to meanwhile, as it has no ledger account (018 unit 4).
///
/// Bug-catch: CO-R103 (deleted with nowhere to go), CO-R104 (refused though
/// excluded), CO-R105 (never put back once mapped again).
#[tokio::test]
async fn an_unmapped_bank_entry_is_deleted_only_when_excluded() {
    let fixture = waiting().await;
    let entry = book(&fixture).await;
    // Another account of the bank stays mapped.
    let open = r#"mutation { openAccount(name: "Assets:Bank:Savings", date: "2026-01-01") }"#;
    let body = operator(&fixture.schema, open).await;
    assert!(body["errors"].is_null(), "{body}");
    let map = |account: &str, ledger_account: &str| {
        format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "{account}",
            ledgerAccount: "{ledger_account}") {{ itemId }} }}"#
        )
    };
    let body = operator(&fixture.schema, &map("acc2", "Assets:Bank:Savings")).await;
    assert!(body["errors"].is_null(), "{body}");
    let unmap = format!(
        r#"mutation {{ unmapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1")
        {{ itemId }} }}"#
    );
    let body = operator(&fixture.schema, &unmap).await;
    assert!(body["errors"].is_null(), "{body}");
    let candidates = r#"{ bankMatchCandidates(transactionId: "t4") { total } }"#;
    let body = run(&fixture.schema, Role::Write, candidates).await;
    let code = &body["errors"][0]["extensions"]["code"];
    assert_eq!(code, "ACCOUNT_NOT_MAPPED", "{body}");

    let refused = delete(&fixture, &entry, false).await;
    assert_eq!(refused, json!([false, "BANK_NOT_CONNECTED", null]));
    let deleted = delete(&fixture, &entry, true).await;
    assert_eq!(deleted, json!([true, null, "EXCLUDED"]));
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    let total = &body["data"]["ignoredBankTransactions"]["total"];
    assert_eq!(total, 0, "{body}");

    let body = operator(&fixture.schema, &map("acc1", "Assets:Bank:Checking")).await;
    assert!(body["errors"].is_null(), "{body}");
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    let ignored = &body["data"]["ignoredBankTransactions"];
    assert_eq!(ignored["total"], 1, "{body}");
    assert_eq!(ignored["transactions"][0]["transactionId"], "t1");
}

/// After the record of the deletes put back is lost (0.9.0 rewrote the inbox
/// file), a delete whose transaction the inbox holds, here among the ignored,
/// isn't put back a second time.
///
/// Bug-catch: CO-R115 (put back beside what the inbox holds).
#[tokio::test]
async fn what_the_inbox_holds_is_not_put_back_again() {
    let fixture = waiting().await;
    let first = book(&fixture).await;
    let deleted = delete(&fixture, &first, false).await;
    assert_eq!(deleted, json!([true, null, "IN_INBOX"]));
    let ignore = r#"mutation { ignoreBankTransactions(items: [{ transactionId: "t1" }])
        { ok code } }"#;
    let body = run(&fixture.schema, Role::Write, ignore).await;
    assert_eq!(
        body["data"]["ignoreBankTransactions"][0]["ok"], true,
        "{body}"
    );
    {
        let plaid = fixture.plaid.as_ref().expect("Plaid on");
        let mut open = plaid.open_inbox().await.expect("the inbox");
        let forgot = open.inbox.update(|contents| contents.returned.clear());
        forgot.expect("written");
    }
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    let total = &body["data"]["ignoredBankTransactions"]["total"];
    assert_eq!(total, 1, "{body}");
}

/// Forget that t1 was booked from the inbox, as a restart does: what the bank
/// sends is then compared with the books.
async fn restart_forgets_t1(fixture: &Fixture) {
    let plaid = fixture.plaid.as_ref().expect("Plaid on");
    let mut open = plaid.open_inbox().await.expect("the inbox");
    open.inbox.forget_booked("t1");
}

/// What `bankChange` says of `identifier`.
async fn bank_change(fixture: &Fixture, identifier: &str) -> Value {
    let query = format!(
        r#"{{ transaction(txid: "{identifier}") {{ bankChange {{ kind date
        amount {{ number currency }} heardAt }} }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &query).await;
    assert!(body["errors"].is_null(), "{body}");
    body["data"]["transaction"]["bankChange"].clone()
}

/// `kind`, `date` and `amount` of a `bankChange`, with `heardAt` set.
fn change_said(change: &Value) -> Value {
    assert!(
        change["heardAt"].as_str().is_some_and(|at| !at.is_empty()),
        "{change}"
    );
    json!([change["kind"], change["date"], change["amount"]])
}

/// Plaid sends a page with t1 as the bank has it now, and it is fetched.
async fn bank_sends(fixture: &Fixture, amount: f64, date: &str) {
    let modified = mock::synchronize_transaction("t1", "acc1", amount, date, false);
    fixture
        .mock
        .synchronize_page(page(vec![], vec![modified], vec![]));
    let body = operator(&fixture.schema, &fetch()).await;
    assert!(body["errors"].is_null(), "{body}");
}

/// Plaid withdraws t1, and it is fetched.
async fn bank_removes(fixture: &Fixture) {
    fixture
        .mock
        .synchronize_page(page(vec![], vec![], vec!["t1"]));
    let body = operator(&fixture.schema, &fetch()).await;
    assert!(body["errors"].is_null(), "{body}");
}

/// The bank line of the entry linked to t1 in the books: its date and amount.
async fn booked_t1(fixture: &Fixture) -> Value {
    let journal = operator(&fixture.schema, crate::graphql::plaid::tests::JOURNAL).await;
    let entries = journal["data"]["journal"].as_array().expect("a journal");
    let mut linked = entries
        .iter()
        .filter(|entry| entry["links"] == json!(["plaid-t1"]));
    let entry = linked.next().unwrap_or_else(|| panic!("{journal}"));
    assert!(linked.next().is_none(), "{journal}");
    json!([entry["date"], entry["postings"][0]["amount"]["number"]])
}

/// The bank changes a booked transaction's date and amount (unit 4b): the
/// books keep what was booked, the entry shows what the bank has now, and
/// sent again as the books have it, nothing. Deleted, it goes back to the
/// bank inbox as the bank has it, and booked again, the books take the bank's
/// version, with nothing left to show, after a restart too, under the bank as it
/// is mapped now.
///
/// Bug-catch: CO-R122 (not noted), CO-R123 (noted though the books agree),
/// CO-R124 (still shown once the bank agrees again), CO-R125 (put back as
/// booked), CO-R126 (shown after it is booked again), CO-R127 (the first
/// record's date and amount compared, not the counted one's), CO-R143 (put
/// back under the bank it was heard from).
#[tokio::test]
async fn a_bank_change_shows_on_the_entry_and_goes_back_when_deleted() {
    let fixture = waiting().await;
    let first = book(&fixture).await;
    assert_eq!(bank_change(&fixture, &first).await, Value::Null);
    bank_sends(&fixture, 12.34, "2026-11-01").await;
    assert_eq!(bank_change(&fixture, &first).await, Value::Null);

    bank_sends(&fixture, 15.5, "2026-11-02").await;
    let now = json!({ "number": "-15.5", "currency": "USD" });
    let changed = json!(["CHANGED", "2026-11-02", now]);
    assert_eq!(change_said(&bank_change(&fixture, &first).await), changed);
    assert_eq!(booked_t1(&fixture).await, json!(["2026-11-01", "-12.34"]));
    bank_sends(&fixture, 12.34, "2026-11-01").await;
    assert_eq!(bank_change(&fixture, &first).await, Value::Null);
    bank_sends(&fixture, 15.5, "2026-11-02").await;
    // Heard from the bank's earlier connection.
    {
        let plaid = fixture.plaid.as_ref().expect("Plaid on");
        let mut open = plaid.open_inbox().await.expect("the inbox");
        let moved = open.inbox.update(|contents| {
            let change = contents.bank_changes.get_mut("t1").expect("noted");
            let heard = change.transaction.as_mut().expect("changed");
            heard.item_identifier = "item-before".to_owned();
        });
        moved.expect("written");
    }

    let deleted = delete(&fixture, &first, false).await;
    assert_eq!(deleted, json!([true, null, "IN_INBOX"]));
    let body = run(&fixture.schema, Role::Write, INBOX).await;
    let back = &body["data"]["bankInbox"]["transactions"][0];
    assert_eq!(back["transactionId"], "t1", "{body}");
    assert_eq!(back["date"], "2026-11-02");
    assert_eq!(back["amount"], now);
    assert_eq!(back["ledgerAccount"], "Assets:Bank:Checking");
    let again = book(&fixture).await;
    assert_eq!(booked_t1(&fixture).await, json!(["2026-11-02", "-15.5"]));
    assert_eq!(bank_change(&fixture, &again).await, Value::Null);
    restart_forgets_t1(&fixture).await;
    bank_sends(&fixture, 15.5, "2026-11-02").await;
    assert_eq!(bank_change(&fixture, &again).await, Value::Null);
}

/// The bank withdraws a booked transaction (unit 4b): the entry stays, shown
/// removed on its current version, through an edit, until deleted; the delete
/// says `REMOVED_BY_BANK`, isn't refused for an unmapped bank account, and
/// nothing goes back to the inbox, even once the account is mapped again.
///
/// Bug-catch: CO-R128 (a removal not noted), CO-R129 (the delete not told),
/// CO-R130 (refused `BANK_NOT_CONNECTED`), CO-R131 (put back once mapped),
/// CO-R137 (shown on an old version).
#[tokio::test]
async fn a_transaction_the_bank_withdrew_is_deleted_without_going_back() {
    let fixture = waiting().await;
    let first = book(&fixture).await;
    bank_removes(&fixture).await;
    let removed = json!(["REMOVED", null, null]);
    assert_eq!(change_said(&bank_change(&fixture, &first).await), removed);
    assert_eq!(booked_t1(&fixture).await, json!(["2026-11-01", "-12.34"]));
    let edit = format!(
        r#"mutation {{ editTransaction(txid: "{first}", input: {{ date: "2026-11-01",
        payee: "Corner Shop", links: ["plaid-t1"], postings: [{{ account: "Assets:Bank:Checking",
        amount: {{ number: "-12.34", currency: "USD" }} }},
        {{ account: "Expenses:Uncategorized" }}] }}) {{ txid }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &edit).await;
    let entry = body["data"]["editTransaction"]["txid"].as_str();
    let entry = entry.unwrap_or_else(|| panic!("{body}")).to_owned();
    assert_eq!(bank_change(&fixture, &first).await, Value::Null);
    assert_eq!(change_said(&bank_change(&fixture, &entry).await), removed);

    let open = r#"mutation { openAccount(name: "Assets:Bank:Savings", date: "2026-01-01") }"#;
    let body = operator(&fixture.schema, open).await;
    assert!(body["errors"].is_null(), "{body}");
    let map = |account: &str, ledger_account: &str| {
        format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "{account}",
            ledgerAccount: "{ledger_account}") {{ itemId }} }}"#
        )
    };
    let body = operator(&fixture.schema, &map("acc2", "Assets:Bank:Savings")).await;
    assert!(body["errors"].is_null(), "{body}");
    let unmap = format!(
        r#"mutation {{ unmapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1")
        {{ itemId }} }}"#
    );
    let body = operator(&fixture.schema, &unmap).await;
    assert!(body["errors"].is_null(), "{body}");

    let deleted = delete(&fixture, &entry, false).await;
    assert_eq!(deleted, json!([true, null, "REMOVED_BY_BANK"]));
    let body = operator(&fixture.schema, &map("acc1", "Assets:Bank:Checking")).await;
    assert!(body["errors"].is_null(), "{body}");
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    let total = &body["data"]["ignoredBankTransactions"]["total"];
    assert_eq!(total, 0, "{body}");
}

/// A delete from another server, and then the bank's word (unit 4b): changed,
/// the bank's version goes back to the inbox, also when it is what an earlier
/// version had; withdrawn, nothing does. This server restarted since each
/// booking, so what the bank sends is compared with the books.
///
/// Bug-catch: CO-R132 (a deleted entry's change not noted), CO-R125 (the
/// bank's version not put back), CO-R142 (compared with the first version,
/// not the one deleted), CO-R131 (a withdrawn one put back).
#[tokio::test]
async fn what_the_bank_says_after_a_delete_elsewhere_decides_what_goes_back() {
    let fixture = waiting().await;
    let first = book(&fixture).await;
    restart_forgets_t1(&fixture).await;
    delete_elsewhere(&fixture, &first, false).await;
    bank_sends(&fixture, 15.5, "2026-11-02").await;
    let body = run(&fixture.schema, Role::Write, INBOX).await;
    let back = &body["data"]["bankInbox"]["transactions"][0];
    assert_eq!(back["transactionId"], "t1", "{body}");
    assert_eq!(back["date"], "2026-11-02");
    let now = json!({ "number": "-15.5", "currency": "USD" });
    assert_eq!(back["amount"], now);

    let again = book(&fixture).await;
    restart_forgets_t1(&fixture).await;
    delete_elsewhere(&fixture, &again, false).await;
    bank_sends(&fixture, 12.34, "2026-11-01").await;
    let body = run(&fixture.schema, Role::Write, INBOX).await;
    let back = &body["data"]["bankInbox"]["transactions"][0];
    assert_eq!(back["transactionId"], "t1", "{body}");
    assert_eq!(back["date"], "2026-11-01");
    let first_amount = json!({ "number": "-12.34", "currency": "USD" });
    assert_eq!(back["amount"], first_amount);

    let third = book(&fixture).await;
    restart_forgets_t1(&fixture).await;
    delete_elsewhere(&fixture, &third, false).await;
    bank_removes(&fixture).await;
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    let total = &body["data"]["ignoredBankTransactions"]["total"];
    assert_eq!(total, 0, "{body}");
}

/// A sync notes what the bank did to what it imported, as a fetch does (unit
/// 4b).
///
/// Bug-catch: CO-R133 (a sync doesn't note it).
#[tokio::test]
async fn a_synchronize_notes_the_bank_changes_too() {
    let fixture = crate::graphql::plaid::tests::mapped(true).await;
    let synchronize =
        format!(r#"mutation {{ syncBank(itemId: "{ITEM_IDENTIFIER}") {{ imported }} }}"#);
    let sent = |amount: f64, date: &str| {
        vec![mock::synchronize_transaction(
            "t1", "acc1", amount, date, false,
        )]
    };
    fixture
        .mock
        .synchronize_page(page(sent(12.34, "2026-11-01"), vec![], vec![]));
    let body = operator(&fixture.schema, &synchronize).await;
    assert_eq!(body["data"]["syncBank"]["imported"], 1, "{body}");
    let journal = operator(&fixture.schema, "{ journal { txid links } }").await;
    let entries = journal["data"]["journal"].as_array().expect("a journal");
    let entry = entries
        .iter()
        .find(|entry| entry["links"] == json!(["plaid-t1"]))
        .and_then(|entry| entry["txid"].as_str())
        .unwrap_or_else(|| panic!("{journal}"))
        .to_owned();
    fixture
        .mock
        .synchronize_page(page(vec![], sent(15.5, "2026-11-02"), vec![]));
    let body = operator(&fixture.schema, &synchronize).await;
    assert!(body["errors"].is_null(), "{body}");
    let now = json!({ "number": "-15.5", "currency": "USD" });
    let changed = json!(["CHANGED", "2026-11-02", now]);
    assert_eq!(change_said(&bank_change(&fixture, &entry).await), changed);
}

/// What the bank inbox file holds of what the bank did, read from the disk.
fn bank_changes_on_disk(fixture: &Fixture) -> crate::bank_inbox::BankChanges {
    let inbox = crate::bank_inbox::BankInbox::open(fixture._directory.path()).expect("an inbox");
    inbox.contents().bank_changes.clone()
}

/// A transaction booked while a fetch ran, after it read the books, is
/// followed as it was booked (unit 4b): the bank's change and withdrawal of
/// it are noted.
///
/// Bug-catch: CO-R141 (not followed).
#[tokio::test]
async fn what_was_booked_during_a_fetch_is_followed() {
    let fixture = mapped(true).await;
    {
        let plaid = fixture.plaid.as_ref().expect("Plaid on");
        let mut open = plaid.open_inbox().await.expect("the inbox");
        let date = chrono::NaiveDate::from_ymd_opt(2026, 11, 1).expect("a date");
        let amount = rust_decimal::Decimal::new(-5, 0);
        open.inbox.note_booked("t7", (date, Some(amount)));
        open.inbox.note_booked("t8", (date, Some(amount)));
    }
    let changed = mock::synchronize_transaction("t7", "acc1", 7.25, "2026-11-01", false);
    fixture
        .mock
        .synchronize_page(page(vec![], vec![changed], vec!["t8"]));
    let body = operator(&fixture.schema, &fetch()).await;
    assert!(body["errors"].is_null(), "{body}");
    let changes = bank_changes_on_disk(&fixture);
    assert_eq!(changes.keys().collect::<Vec<_>>(), ["t7", "t8"]);
    let now = changes["t7"].transaction.as_ref().expect("changed");
    assert_eq!(now.amount.to_string(), "-7.25");
    assert_eq!(changes["t8"].transaction, None);
}

/// With no bank account mapped at all, the delete of an entry the bank
/// withdrew is settled at once (unit 4b): nothing waits. What the bank did
/// stays noted (016 unit 2), for the deleted list and a restore.
///
/// Bug-catch: CO-R144 (left until a bank account is mapped).
#[tokio::test]
async fn a_withdrawn_entry_is_settled_with_no_bank_mapped() {
    let fixture = waiting().await;
    let entry = book(&fixture).await;
    bank_removes(&fixture).await;
    assert_eq!(bank_changes_on_disk(&fixture).len(), 1);
    let unmap = format!(
        r#"mutation {{ unmapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1")
        {{ itemId }} }}"#
    );
    let body = operator(&fixture.schema, &unmap).await;
    assert!(body["errors"].is_null(), "{body}");
    let deleted = delete(&fixture, &entry, false).await;
    assert_eq!(deleted, json!([true, null, "REMOVED_BY_BANK"]));
    assert_eq!(bank_changes_on_disk(&fixture).len(), 1);
    let inbox = crate::bank_inbox::BankInbox::open(fixture._directory.path()).expect("an inbox");
    assert_eq!(inbox.contents().returned.len(), 1);
}

/// The entries the bank changed show it on their register rows too, and are
/// listed and counted (014 unit 4c, the UI's review): `journalPage(bankChanged:
/// true)` the current versions only, through an edit, and
/// `bankInbox { bankChanged }` as many.
///
/// Bug-catch: CO-R146 (no badge on a register row), CO-R147 (the filter not
/// applied), CO-R148 (an old version listed), CO-R149 (not counted).
#[tokio::test]
async fn bank_changes_show_on_register_rows_and_are_listed() {
    let fixture = waiting().await;
    let first = book(&fixture).await;
    let listed = async |fixture: &Fixture| {
        let query = r#"{ journalPage(bankChanged: true, includeCorrected: true)
            { total entries { txid } } bankInbox { bankChanged } }"#;
        let body = run(&fixture.schema, Role::Write, query).await;
        let page = &body["data"]["journalPage"];
        let entries = page["entries"]
            .as_array()
            .unwrap_or_else(|| panic!("{body}"));
        let entries: Vec<&Value> = entries.iter().map(|entry| &entry["txid"]).collect();
        json!([
            page["total"],
            entries,
            body["data"]["bankInbox"]["bankChanged"]
        ])
    };
    assert_eq!(listed(&fixture).await, json!([0, [], 0]));
    bank_sends(&fixture, 15.5, "2026-11-02").await;
    assert_eq!(listed(&fixture).await, json!([1, [first], 1]));

    let edit = format!(
        r#"mutation {{ editTransaction(txid: "{first}", input: {{ date: "2026-11-01",
        payee: "Corner Shop", links: ["plaid-t1"], postings: [{{ account: "Assets:Bank:Checking",
        amount: {{ number: "-12.34", currency: "USD" }} }},
        {{ account: "Expenses:Uncategorized" }}] }}) {{ txid }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &edit).await;
    let edited = body["data"]["editTransaction"]["txid"].as_str();
    let edited = edited.unwrap_or_else(|| panic!("{body}")).to_owned();
    assert_eq!(listed(&fixture).await, json!([1, [edited], 1]));
    let register = r#"{ register(account: "Assets:Bank:Checking") { txid bankChange { kind } } }"#;
    let body = run(&fixture.schema, Role::Write, register).await;
    let rows = body["data"]["register"]
        .as_array()
        .unwrap_or_else(|| panic!("{body}"));
    let row = rows.iter().find(|row| row["txid"] == edited.as_str());
    let row = row.unwrap_or_else(|| panic!("{body}"));
    assert_eq!(row["bankChange"], json!({ "kind": "CHANGED" }));
}

/// An entry with two `plaid-` links shows what the bank did to either, as
/// `journal(bankChanged: true)` lists it by either (unit 4c, the review).
///
/// Bug-catch: CO-R153 (only the first link looked at).
#[test]
fn an_entry_shows_what_the_bank_did_to_any_of_its_links() {
    let mut changes = crate::bank_inbox::BankChanges::new();
    let withdrawn = crate::bank_inbox::BankChange {
        transaction: None,
        heard_at: "2026-12-01T10:00:00Z".to_owned(),
    };
    changes.insert("b".to_owned(), withdrawn);
    let links = [
        "invoice-1".to_owned(),
        "plaid-a".to_owned(),
        "plaid-b".to_owned(),
    ];
    let change = crate::graphql::types::bank_change_in(&changes, &links);
    let kind = change.map(|change| change.kind);
    assert_eq!(kind, Some(crate::graphql::types::BankChangeKind::Removed));
}

/// Restore the entry `identifier` is a version of: `[ok, code]`, and its
/// version now.
async fn restore(fixture: &Fixture, identifier: &str) -> (Value, String) {
    let query = format!(
        r#"mutation {{ restoreTransactions(txids: ["{identifier}"]) {{ ok code currentTxid }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &query).await;
    let result = &body["data"]["restoreTransactions"][0];
    assert!(result.is_object(), "{body}");
    let current = result["currentTxid"].as_str().unwrap_or_default();
    (json!([result["ok"], result["code"]]), current.to_owned())
}

/// 016 unit 1: a deleted entry from the bank feed that is restored takes its
/// transaction out of the bank inbox again, at once: from the waiting ones,
/// or from the ignored when the delete excluded it. The books hold it once.
/// A restore another server made is taken out before the inbox is read.
///
/// A delete made after a restore decides where it goes, even when this server
/// hears of both at once.
///
/// Bug-catch: VR-R15 (a restore deleted again since left where the first
/// delete put it), VR-R12 (left in the inbox until the next read), VR-R13 (never
/// taken out), VR-R14 (an excluded one left among the ignored).
#[tokio::test]
async fn a_restored_bank_entry_leaves_the_inbox() {
    let fixture = waiting().await;
    let first = book(&fixture).await;
    let deleted = delete(&fixture, &first, false).await;
    assert_eq!(deleted, json!([true, null, "IN_INBOX"]));
    assert_eq!(waiting_on_disk(&fixture), ["t1", "t4"]);
    let (restored, back) = restore(&fixture, &first).await;
    assert_eq!(restored, json!([true, null]));
    assert_eq!(waiting_on_disk(&fixture), ["t4"]);
    let journal = operator(&fixture.schema, "{ journal { links } }").await;
    let entries = journal["data"]["journal"].as_array().expect("a journal");
    let link = json!(["plaid-t1"]);
    let booked = entries.iter().filter(|entry| entry["links"] == link);
    assert_eq!(booked.count(), 1, "{journal}");

    let deleted = delete(&fixture, &back, true).await;
    assert_eq!(deleted, json!([true, null, "EXCLUDED"]));
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    assert_eq!(
        body["data"]["ignoredBankTransactions"]["total"], 1,
        "{body}"
    );
    let (restored, back) = restore(&fixture, &first).await;
    assert_eq!(restored, json!([true, null]));
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    assert_eq!(
        body["data"]["ignoredBankTransactions"]["total"], 0,
        "{body}"
    );
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);

    // Restored on another server: in the books, with no word to the inbox.
    let deleted = delete(&fixture, &back, false).await;
    assert_eq!(deleted, json!([true, null, "IN_INBOX"]));
    {
        let mut service = fixture.ledger.write().await;
        let writer = ledger::service::ChangeWriter {
            entered_by: None,
            corrected_at: "2026-12-01T10:00:00Z",
            fits: &mut |_| Ok(()),
            sign: &|_, _, _| None,
            batch: None,
            undoes: None,
        };
        let restored = service.restore_transactions_staged(&[&first], writer);
        assert!(restored[0].is_ok(), "{restored:?}");
        service.persist_or_reload().expect("commits");
    }
    assert_eq!(waiting_on_disk(&fixture), ["t1", "t4"]);
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    assert_eq!(waiting_on_disk(&fixture), ["t4"]);

    // Deleted, restored and deleted again elsewhere, the last time excluded,
    // all before this server looks: the last delete decides where it goes.
    let (_, back) = restore(&fixture, &first).await;
    let deleted = delete(&fixture, &back, false).await;
    assert_eq!(deleted, json!([true, null, "IN_INBOX"]));
    let restored = {
        let mut service = fixture.ledger.write().await;
        let writer = ledger::service::ChangeWriter {
            entered_by: None,
            corrected_at: "2026-12-02T10:00:00Z",
            fits: &mut |_| Ok(()),
            sign: &|_, _, _| None,
            batch: None,
            undoes: None,
        };
        let restored = service.restore_transactions_staged(&[&first], writer);
        service.persist_or_reload().expect("commits");
        restored[0]
            .as_ref()
            .expect("restored")
            .transaction_identifier
            .clone()
    };
    delete_elsewhere(&fixture, &restored, true).await;
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    assert_eq!(
        body["data"]["ignoredBankTransactions"]["total"], 1,
        "{body}"
    );
}

/// 016 unit 2: what the bank withdrew is remembered through the delete. The
/// deleted list says the bank removed it, so a person is asked before
/// restoring money the bank says never moved; restored all the same, the
/// entry is marked removed again, and stays out of the inbox. A deleted entry
/// the bank didn't withdraw says nothing.
///
/// Bug-catch: VR-R33 (the withdrawal forgotten with the delete), VR-R34 (not
/// said on the deleted entry), VR-R35 (a change that isn't a withdrawal said
/// on a deleted entry).
#[tokio::test]
async fn a_withdrawal_is_remembered_through_a_delete_and_a_restore() {
    let fixture = waiting().await;
    let first = book(&fixture).await;
    let deleted_list =
        "{ deletedEntries { entries { transaction { txid bankChange { kind } } } } }";
    let listed = |body: &Value| body["data"]["deletedEntries"]["entries"][0]["transaction"].clone();

    // Deleted with no word from the bank: nothing to say.
    assert_eq!(
        delete(&fixture, &first, false).await,
        json!([true, null, "IN_INBOX"])
    );
    let body = run(&fixture.schema, Role::Read, deleted_list).await;
    assert_eq!(
        listed(&body),
        json!({ "txid": first, "bankChange": null }),
        "{body}"
    );
    let again = book(&fixture).await;

    // The bank changes it, and it is deleted while its bank account is not
    // mapped, so the change stays noted: that isn't said on the deleted
    // entry, which only says a withdrawal.
    bank_sends(&fixture, 15.0, "2026-11-01").await;
    let mapping = |field: &str, rest: &str| {
        format!(
            r#"mutation {{ {field}(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1"{rest})
            {{ itemId }} }}"#
        )
    };
    let body = operator(&fixture.schema, &mapping("unmapBankAccount", "")).await;
    assert!(body["errors"].is_null(), "{body}");
    assert_eq!(
        delete(&fixture, &again, true).await,
        json!([true, null, "EXCLUDED"])
    );
    assert_eq!(bank_changes_on_disk(&fixture).len(), 1);
    let body = run(&fixture.schema, Role::Read, deleted_list).await;
    assert_eq!(listed(&body)["bankChange"], Value::Null, "{body}");
    let mapped = r#", ledgerAccount: "Assets:Bank:Checking""#;
    let body = operator(&fixture.schema, &mapping("mapBankAccount", mapped)).await;
    assert!(body["errors"].is_null(), "{body}");
    let (restored, again) = restore(&fixture, &again).await;
    assert_eq!(restored, json!([true, null]));

    bank_removes(&fixture).await;
    let deleted = delete(&fixture, &again, false).await;
    assert_eq!(deleted, json!([true, null, "REMOVED_BY_BANK"]));
    let body = run(&fixture.schema, Role::Read, deleted_list).await;
    let removed = json!({ "txid": again, "bankChange": { "kind": "REMOVED" } });
    assert_eq!(listed(&body), removed, "{body}");
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);

    let (restored, back) = restore(&fixture, &again).await;
    assert_eq!(restored, json!([true, null]));
    let change = bank_change(&fixture, &back).await;
    assert_eq!(change_said(&change), json!(["REMOVED", null, null]));
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    let deleted = delete(&fixture, &back, false).await;
    assert_eq!(deleted, json!([true, null, "REMOVED_BY_BANK"]));
}

/// 016 unit 3: a batch follows the bank as single changes do. A delete whose
/// bank account no bank maps is refused in its place, beside every other
/// refusal of the batch, and nothing is written. Once mapped, a batch's
/// delete puts the transaction back in the inbox at once, and a batch's
/// restore takes it out again.
///
/// Bug-catch: VR-R65 (a batch deletes what couldn't go back to the inbox),
/// VR-R66 (the other refusals not said beside the bank's), VR-R67 (the inbox
/// not told of a batch until it is read).
#[tokio::test]
async fn a_batch_follows_the_bank_as_single_changes_do() {
    let fixture = waiting().await;
    let first = book(&fixture).await;
    let mapping = |field: &str, rest: &str| {
        format!(
            r#"mutation {{ {field}(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1"{rest})
            {{ itemId }} }}"#
        )
    };
    let change = |changes: &str| {
        format!(
            "mutation {{ changeTransactions(changes: [{changes}]) {{ batch {{ changeCount }} \
             refused {{ place code }} }} }}"
        )
    };
    let body = operator(&fixture.schema, &mapping("unmapBankAccount", "")).await;
    assert!(body["errors"].is_null(), "{body}");
    let missing = "0".repeat(64);
    let deletes =
        format!(r#"{{ delete: {{ txid: "{missing}" }} }}, {{ delete: {{ txid: "{first}" }} }}"#);
    let body = run(&fixture.schema, Role::Write, &change(&deletes)).await;
    let outcome = &body["data"]["changeTransactions"];
    assert_eq!(outcome["batch"], Value::Null, "{body}");
    let refused = json!([
        { "place": 0, "code": "NO_SUCH_TRANSACTION" },
        { "place": 1, "code": "BANK_NOT_CONNECTED" },
    ]);
    assert_eq!(outcome["refused"], refused, "{body}");
    assert_eq!(booked_t1(&fixture).await, json!(["2026-11-01", "-12.34"]));

    let mapped = r#", ledgerAccount: "Assets:Bank:Checking""#;
    let body = operator(&fixture.schema, &mapping("mapBankAccount", mapped)).await;
    assert!(body["errors"].is_null(), "{body}");
    let delete = format!(r#"{{ delete: {{ txid: "{first}" }} }}"#);
    let body = run(&fixture.schema, Role::Write, &change(&delete)).await;
    let outcome = &body["data"]["changeTransactions"];
    assert_eq!(outcome["batch"]["changeCount"], 1, "{body}");
    assert_eq!(waiting_on_disk(&fixture), ["t1", "t4"]);
    let restore = format!(r#"{{ restore: "{first}" }}"#);
    let body = run(&fixture.schema, Role::Write, &change(&restore)).await;
    let outcome = &body["data"]["changeTransactions"];
    assert_eq!(outcome["batch"]["changeCount"], 1, "{body}");
    assert_eq!(waiting_on_disk(&fixture), ["t4"]);
}

/// 016 unit 4: an undo follows the bank too. Undoing a batch that restored a
/// bank transaction deletes it as the delete before said: excluded, it is
/// among the ignored again; not excluded, it waits in the inbox again, at
/// once. With its bank account no longer mapped, that delete is refused and
/// nothing is undone. Undoing a batch's delete takes the transaction out of
/// the inbox.
///
/// Bug-catch: VR-R89 (an undo deletes what couldn't go back to the inbox),
/// VR-R90 (the inbox not told of an undo until it is read).
#[tokio::test]
async fn an_undo_follows_the_bank_as_single_changes_do() {
    let fixture = waiting().await;
    let first = book(&fixture).await;
    let change = |changes: &str| {
        format!("mutation {{ changeTransactions(changes: [{changes}]) {{ batch {{ id }} }} }}")
    };
    let undo = |batch: &str| {
        format!(
            r#"mutation {{ undoBatch(batchId: "{batch}") {{ batch {{ id changes {{ kind }} }}
            refused {{ place code }} }} }}"#
        )
    };
    let made = |body: &Value, field: &str| {
        let batch = body["data"][field]["batch"]["id"].as_str();
        batch.unwrap_or_else(|| panic!("{body}")).to_owned()
    };
    let restore_in_a_batch = format!(r#"{{ restore: "{first}" }}"#);

    // Deleted and excluded, restored by a batch, the batch undone: ignored.
    assert_eq!(
        delete(&fixture, &first, true).await,
        json!([true, null, "EXCLUDED"])
    );
    let body = run(&fixture.schema, Role::Write, &change(&restore_in_a_batch)).await;
    let restoring = made(&body, "changeTransactions");
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    assert_eq!(
        body["data"]["ignoredBankTransactions"]["total"], 0,
        "{body}"
    );
    let body = run(&fixture.schema, Role::Write, &undo(&restoring)).await;
    let undoing = made(&body, "undoBatch");
    assert_eq!(
        body["data"]["undoBatch"]["batch"]["changes"][0]["kind"],
        "DELETED"
    );
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    assert_eq!(
        body["data"]["ignoredBankTransactions"]["total"], 1,
        "{body}"
    );
    assert_eq!(waiting_on_disk(&fixture), ["t4"]);
    // That undo undone: restored, and out of the ignored again.
    let body = run(&fixture.schema, Role::Write, &undo(&undoing)).await;
    made(&body, "undoBatch");
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    assert_eq!(
        body["data"]["ignoredBankTransactions"]["total"], 0,
        "{body}"
    );

    // Deleted back to the inbox, restored by a batch, the batch undone.
    let (_, current) = restore(&fixture, &first).await;
    let current = if current.is_empty() {
        let history = format!(r#"{{ entryHistory(txid: "{first}") {{ currentTxid }} }}"#);
        let body = operator(&fixture.schema, &history).await;
        let current = body["data"]["entryHistory"]["currentTxid"].as_str();
        current.unwrap_or_else(|| panic!("{body}")).to_owned()
    } else {
        current
    };
    assert_eq!(
        delete(&fixture, &current, false).await,
        json!([true, null, "IN_INBOX"])
    );
    let body = run(&fixture.schema, Role::Write, &change(&restore_in_a_batch)).await;
    let restoring = made(&body, "changeTransactions");
    assert_eq!(waiting_on_disk(&fixture), ["t4"]);
    let mapping = |field: &str, rest: &str| {
        format!(
            r#"mutation {{ {field}(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1"{rest})
            {{ itemId }} }}"#
        )
    };
    let body = operator(&fixture.schema, &mapping("unmapBankAccount", "")).await;
    assert!(body["errors"].is_null(), "{body}");
    let body = run(&fixture.schema, Role::Write, &undo(&restoring)).await;
    let refused = &body["data"]["undoBatch"];
    assert_eq!(refused["batch"], Value::Null, "{body}");
    let not_connected = json!([{ "place": null, "code": "BANK_NOT_CONNECTED" }]);
    assert_eq!(refused["refused"], not_connected, "{body}");
    let mapped = r#", ledgerAccount: "Assets:Bank:Checking""#;
    let body = operator(&fixture.schema, &mapping("mapBankAccount", mapped)).await;
    assert!(body["errors"].is_null(), "{body}");
    let body = run(&fixture.schema, Role::Write, &undo(&restoring)).await;
    let undoing = made(&body, "undoBatch");
    assert_eq!(waiting_on_disk(&fixture), ["t1", "t4"]);
    // And the undo of that delete takes it out again.
    let body = run(&fixture.schema, Role::Write, &undo(&undoing)).await;
    made(&body, "undoBatch");
    assert_eq!(waiting_on_disk(&fixture), ["t4"]);
}

/// 018 unit 1: a bank feed's row is matched to an entry the books had. It
/// leaves the inbox, and the entry's line on the mapped account names it,
/// with the bank's date beside the entry's own. Booking the row then is
/// refused: the books have it. What the bank sends again is compared with
/// what the bank said, not with the entry's date, so the same transaction
/// sent again is no change. Deleted, the row is back in the inbox as the
/// bank sent it, on its bank account. Before the match Pending suggests the
/// entry for the row, of its bank alone too, and the row's search lists it
/// (unit 4).
///
/// Bug-catch: MB-R17 (a bank feed's row matched without its account's
/// mapping), MB-R18 (a matched transaction compared by the entry's date),
/// MB-R19 (a matched row put back by the first line's account), MB-R20 (a
/// matched entry's bank judged by its first line), MB-R62 (a bank feed's
/// rows suggested nothing).
#[tokio::test]
async fn a_feeds_row_is_matched_to_an_entry_and_goes_back_as_the_bank_sent_it() {
    let fixture = waiting().await;
    let append = r#"mutation { appendTransaction(input: { date: "2026-10-28",
        narration: "Stationery", postings: [
        { account: "Expenses:Office", amount: { number: "12.34", currency: "USD" } },
        { account: "Assets:Bank:Checking", amount: { number: "-12.34", currency: "USD" } }] })
        { txid } }"#;
    let body = operator(&fixture.schema, append).await;
    let entered = body["data"]["appendTransaction"]["txid"].as_str();
    let entered = entered.unwrap_or_else(|| panic!("{body}")).to_owned();

    // Unit 4: the entry, four days before the row, is what the row may be.
    let suggested = format!(
        r#"{{ every: bankInbox(suggested: true) {{ total transactions {{ transactionId
            suggestedMatches {{ txid line }} }} }}
        of_the_bank: bankInbox(itemId: "{ITEM_IDENTIFIER}") {{ total transactions {{
            transactionId suggestedMatches {{ txid line }} }} }}
        bankMatchCandidates(transactionId: "t1") {{ total candidates {{ txid }} }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &suggested).await;
    assert!(body["errors"].is_null(), "{body}");
    let the_row = json!({ "transactionId": "t1",
        "suggestedMatches": [{ "txid": entered, "line": 1 }] });
    let every = json!({ "total": 1, "transactions": [the_row] });
    assert_eq!(body["data"]["every"], every, "{body}");
    let nothing = json!({ "transactionId": "t4", "suggestedMatches": [] });
    let of_the_bank = json!({ "total": 2, "transactions": [the_row, nothing] });
    assert_eq!(body["data"]["of_the_bank"], of_the_bank, "{body}");
    let listed = json!({ "total": 1, "candidates": [{ "txid": entered }] });
    assert_eq!(body["data"]["bankMatchCandidates"], listed, "{body}");

    let matching = format!(
        r#"mutation {{ matchBankTransactions(items: [{{ transactionId: "t1",
        txid: "{entered}" }}]) {{ ok txid code }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &matching).await;
    let made = &body["data"]["matchBankTransactions"][0];
    assert_eq!(made["ok"], true, "{body}");
    let current = made["txid"].as_str().expect("a txid").to_owned();
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    assert_eq!(waiting_on_disk(&fixture), ["t4"]);

    let shown = format!(
        r#"{{ transaction(txid: "{current}") {{ date links bankChange {{ kind }}
        postings {{ account bankLine metadata {{ key value }} }} }} }}"#
    );
    let as_matched = json!({ "date": "2026-10-28", "links": ["plaid-t1"], "bankChange": null,
        "postings": [
            { "account": "Expenses:Office", "bankLine": false, "metadata": [] },
            { "account": "Assets:Bank:Checking", "bankLine": true, "metadata": [
                { "key": "bank-date", "value": "2026-11-01" },
                { "key": "bank-description", "value": "Payment t1" },
                { "key": "bank-payee", "value": "Corner Shop" },
                { "key": "bank-row", "value": "plaid-t1" },
            ] },
        ] });
    let body = operator(&fixture.schema, &shown).await;
    assert_eq!(body["data"]["transaction"], as_matched, "{body}");

    let classify = r#"mutation { classifyBankTransactions(items: [{ transactionId: "t1",
        account: "Expenses:Office" }]) { ok code } }"#;
    let body = run(&fixture.schema, Role::Write, classify).await;
    let refused = json!({ "ok": false, "code": "ALREADY_BOOKED" });
    assert_eq!(
        body["data"]["classifyBankTransactions"][0], refused,
        "{body}"
    );

    // The bank sends it again as it was: no change, though the entry's own
    // date is another. (Since this node started it remembers what it
    // matched; the books' own answer is checked below.)
    let again = mock::synchronize_transaction("t1", "acc1", 12.34, "2026-11-01", false);
    fixture
        .mock
        .synchronize_page(page(vec![], vec![again], vec![]));
    let body = operator(&fixture.schema, &fetch()).await;
    assert!(body["errors"].is_null(), "{body}");
    let body = operator(&fixture.schema, &shown).await;
    assert_eq!(body["data"]["transaction"], as_matched, "{body}");
    // What the books alone say was booked, which is all a node has after a
    // restart: the bank's date and amount for the row, not the entry's.
    let held = crate::graphql::plaid::held_by_link(&fixture.ledger, "plaid-", "").await;
    let of_the_row = held.get("plaid-t1").map(|held| (held.date, held.amount));
    let said = chrono::NaiveDate::from_ymd_opt(2026, 11, 1).zip("-12.34".parse().ok());
    assert_eq!(of_the_row, said.map(|(date, amount)| (date, Some(amount))));

    let deleted = delete(&fixture, &current, false).await;
    assert_eq!(deleted, json!([true, null, "IN_INBOX"]));
    let body = run(&fixture.schema, Role::Write, INBOX).await;
    let back = json!({ "transactionId": "t1", "accountId": "acc1",
        "ledgerAccount": "Assets:Bank:Checking", "date": "2026-11-01",
        "amount": { "number": "-12.34", "currency": "USD" }, "payee": "Corner Shop" });
    assert_eq!(body["data"]["bankInbox"]["transactions"][0], back, "{body}");
}

/// An entry typed a few days before the bank showed it, and t1 matched to
/// it: the entry's current version.
async fn matched_to_an_entry(fixture: &Fixture) -> String {
    let append = r#"mutation { appendTransaction(input: { date: "2026-10-28",
        narration: "Stationery", postings: [
        { account: "Expenses:Office", amount: { number: "12.34", currency: "USD" } },
        { account: "Assets:Bank:Checking", amount: { number: "-12.34", currency: "USD" } }] })
        { txid } }"#;
    let body = operator(&fixture.schema, append).await;
    let entered = body["data"]["appendTransaction"]["txid"].as_str();
    let entered = entered.unwrap_or_else(|| panic!("{body}")).to_owned();
    let matching = format!(
        r#"mutation {{ matchBankTransactions(items: [{{ transactionId: "t1",
        txid: "{entered}" }}]) {{ ok txid code }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &matching).await;
    let made = &body["data"]["matchBankTransactions"][0];
    assert_eq!(made["ok"], true, "{body}");
    made["txid"].as_str().expect("a txid").to_owned()
}

/// 018 unit 2: what the bank does to a matched row shows on its entry as on
/// one booked from the row. Sent again as it was, nothing, after a restart
/// too, though the entry's own date is another; sent with another date and
/// amount, the entry and its register row say changed, and the books keep
/// what they had. Deleted with `excludeFromInbox`, the row is among the
/// ignored as the bank has it now, and not waiting; restored from there, it
/// waits.
///
/// Bug-catch: MB-R18 (a matched transaction compared by the entry's date),
/// MB-R22 (a deleted matched entry's row not put back, nor excluded).
#[tokio::test]
async fn a_matched_entry_shows_what_the_bank_did_and_is_excluded_as_a_booked_one() {
    let fixture = waiting().await;
    let entry = matched_to_an_entry(&fixture).await;
    assert_eq!(bank_change(&fixture, &entry).await, Value::Null);
    restart_forgets_t1(&fixture).await;
    bank_sends(&fixture, 12.34, "2026-11-01").await;
    assert_eq!(bank_change(&fixture, &entry).await, Value::Null);

    bank_sends(&fixture, 15.5, "2026-11-02").await;
    let now = json!({ "number": "-15.5", "currency": "USD" });
    let changed = json!(["CHANGED", "2026-11-02", now]);
    assert_eq!(change_said(&bank_change(&fixture, &entry).await), changed);
    let register = r#"{ register(account: "Assets:Bank:Checking")
        { txid date amount { number } bankChange { kind } } }"#;
    let body = run(&fixture.schema, Role::Write, register).await;
    let rows = body["data"]["register"].as_array();
    let rows = rows.unwrap_or_else(|| panic!("{body}"));
    let row = rows.iter().find(|row| row["txid"] == entry.as_str());
    let as_entered = json!({ "txid": entry, "date": "2026-10-28",
        "amount": { "number": "-12.34" }, "bankChange": { "kind": "CHANGED" } });
    assert_eq!(row, Some(&as_entered), "{body}");

    let deleted = delete(&fixture, &entry, true).await;
    assert_eq!(deleted, json!([true, null, "EXCLUDED"]));
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    let body = run(&fixture.schema, Role::Write, IGNORED).await;
    let ignored = &body["data"]["ignoredBankTransactions"];
    assert_eq!(ignored["total"], 1, "{body}");
    let excluded = &ignored["transactions"][0];
    assert_eq!(excluded["transactionId"], "t1", "{body}");
    let reason = excluded["reason"].as_str().unwrap_or_default();
    assert!(reason.contains("excluded"), "{body}");

    let restore = r#"mutation { restoreBankTransactions(transactionIds: ["t1"]) { ok code } }"#;
    let body = run(&fixture.schema, Role::Write, restore).await;
    let restored = &body["data"]["restoreBankTransactions"][0];
    assert_eq!(restored["ok"], true, "{body}");
    let body = run(&fixture.schema, Role::Write, INBOX).await;
    let back = &body["data"]["bankInbox"]["transactions"][0];
    assert_eq!(back["transactionId"], "t1", "{body}");
    assert_eq!(
        json!([back["date"], back["amount"]]),
        json!(["2026-11-02", now])
    );
}

/// 018 unit 2: the bank withdraws a matched row. The entry stays and says
/// removed; its delete says `REMOVED_BY_BANK`, and nothing goes back to the
/// inbox.
///
/// Bug-catch: MB-R23 (a matched row's removal not noted).
#[tokio::test]
async fn a_matched_row_the_bank_withdrew_does_not_go_back() {
    let fixture = waiting().await;
    let entry = matched_to_an_entry(&fixture).await;
    bank_removes(&fixture).await;
    let removed = json!(["REMOVED", null, null]);
    assert_eq!(change_said(&bank_change(&fixture, &entry).await), removed);
    let deleted = delete(&fixture, &entry, false).await;
    assert_eq!(deleted, json!([true, null, "REMOVED_BY_BANK"]));
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    assert_eq!(waiting_on_disk(&fixture), ["t4"]);
}

/// Match t1 to the entry whose current version is `entry`: its new version.
async fn match_t1(fixture: &Fixture, entry: &str) -> String {
    let matching = format!(
        r#"mutation {{ matchBankTransactions(items: [{{ transactionId: "t1",
        txid: "{entry}" }}]) {{ ok txid code }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &matching).await;
    let made = &body["data"]["matchBankTransactions"][0];
    assert_eq!(made["ok"], true, "{body}");
    made["txid"].as_str().expect("a txid").to_owned()
}

/// Take t1's match off `identifier` as an unmatch made on another server
/// arrives: in the books, with no word to the bank inbox. The new version.
async fn unmatch_elsewhere(fixture: &Fixture, identifier: &str) -> String {
    let mut service = fixture.ledger.write().await;
    let writer = ledger::service::ChangeWriter {
        entered_by: None,
        corrected_at: "2026-12-01T10:00:00Z",
        fits: &mut |_| Ok(()),
        sign: &|_, _, _| None,
        batch: None,
        undoes: None,
    };
    let mut unmatched = service.unmatch_bank_rows_staged(&[(identifier, "plaid-t1")], writer);
    let outcome = unmatched.remove(0).expect("unmatched");
    service.persist_or_reload().expect("commits");
    outcome.transaction_identifier
}

/// Another server's edit of `version`, made without knowing of any other
/// change to it and later than any: the version it made.
async fn edited_elsewhere(fixture: &Fixture, version: &str) -> String {
    use ledger::corrections::{reversal_of, EDIT_ORDER, REPLACES};
    use ledger::model::{Directive, Transaction};
    let mut service = fixture.ledger.write().await;
    let Some(Directive::Transaction(old)) = service.get_directive(version).cloned() else {
        panic!("{version} is no entry");
    };
    let from_a_peer = |mut record: Transaction, lamport: u64, parent: &str| {
        let envelope = [
            ("openledger-author", "peer-remote".to_owned()),
            ("openledger-lamport", lamport.to_string()),
            ("openledger-parents", parent.to_owned()),
        ];
        for (key, value) in envelope {
            record.metadata.insert(key.to_owned(), value);
        }
        Directive::Transaction(record)
    };
    let mut edit = old.clone();
    edit.narration = Some("Edited on another server".to_owned());
    edit.metadata = std::collections::BTreeMap::from([
        (REPLACES.to_owned(), version.to_owned()),
        (EDIT_ORDER.to_owned(), "1000000".to_owned()),
    ]);
    let edited = service
        .insert_remote_directive(from_a_peer(edit, 1_000_000, version))
        .expect("the edit")
        .expect("new");
    let reversal = reversal_of(&old, version, Some(&edited), &[], "2026-12-01T10:00:00Z");
    service
        .insert_remote_directive(from_a_peer(reversal, 1_000_001, &edited))
        .expect("the reversal");
    edited
}

/// 018 unit 2: a bank feed's row whose match is off its entry waits in the
/// inbox again, as the bank sent it. Taken off on this server, at once;
/// taken off on another, before the inbox is next read; and where the match
/// lost to another server's later edit of the version it was made from, so
/// that the entry in the books never had the row. Each goes back once.
///
/// Bug-catch: MB-R29 (a matched version not listed), MB-R30 (a row whose
/// match is off not put back), MB-R32 (a live match noted as handled, so
/// that its row never comes back), MB-R33 (a row put back twice).
#[tokio::test]
async fn a_match_taken_off_or_lost_puts_the_row_back() {
    let fixture = waiting().await;
    let entry = matched_to_an_entry(&fixture).await;
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    let unmatch = format!(
        r#"mutation {{ unmatchBankTransactions(items: [{{ txid: "{entry}",
        transactionId: "t1" }}]) {{ ok currentTxid bankOutcome }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &unmatch).await;
    let off = &body["data"]["unmatchBankTransactions"][0];
    assert_eq!(
        json!([off["ok"], off["bankOutcome"]]),
        json!([true, "IN_INBOX"]),
        "{body}"
    );
    let free = off["currentTxid"].as_str().expect("a txid").to_owned();
    assert_eq!(waiting_on_disk(&fixture), ["t1", "t4"]);
    let body = run(&fixture.schema, Role::Write, INBOX).await;
    let back = json!({ "transactionId": "t1", "accountId": "acc1",
        "ledgerAccount": "Assets:Bank:Checking", "date": "2026-11-01",
        "amount": { "number": "-12.34", "currency": "USD" }, "payee": "Corner Shop" });
    assert_eq!(body["data"]["bankInbox"]["transactions"][0], back, "{body}");

    // Matched again, and taken off on another server.
    let again = match_t1(&fixture, &free).await;
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    let free = unmatch_elsewhere(&fixture, &again).await;
    assert_eq!(waiting_on_disk(&fixture), ["t4"]);
    assert_eq!(waiting_identifiers(&fixture).await, ["t1", "t4"]);

    // Matched again; another server's later edit of the version it was
    // matched to wins, and the entry in the books has no row.
    let lost = match_t1(&fixture, &free).await;
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    let edited = edited_elsewhere(&fixture, &free).await;
    let shown = format!(
        r#"{{ transaction(txid: "{lost}") {{ current }} now: transaction(txid: "{edited}")
        {{ current links narration }} }}"#
    );
    let body = operator(&fixture.schema, &shown).await;
    let now = json!({ "current": true, "links": [],
        "narration": "Edited on another server" });
    assert_eq!(body["data"]["now"], now, "{body}");
    assert_eq!(body["data"]["transaction"]["current"], false, "{body}");
    assert_eq!(waiting_identifiers(&fixture).await, ["t1", "t4"]);

    // Ignored from there, and dropped by the bank: nothing puts it back.
    let ignore = r#"mutation { ignoreBankTransactions(items: [{ transactionId: "t1" }])
        { ok } }"#;
    let body = run(&fixture.schema, Role::Write, ignore).await;
    assert_eq!(
        body["data"]["ignoreBankTransactions"][0]["ok"], true,
        "{body}"
    );
    bank_removes(&fixture).await;
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    assert_eq!(waiting_on_disk(&fixture), ["t4"]);
}

/// Take t1's match off `entry` through the API: `[ok, code, bankOutcome]`.
async fn unmatch_t1(fixture: &Fixture, entry: &str, row: &str) -> Value {
    let unmatch = format!(
        r#"mutation {{ unmatchBankTransactions(items: [{{ txid: "{entry}",
        transactionId: "{row}" }}]) {{ ok code bankOutcome }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &unmatch).await;
    let off = &body["data"]["unmatchBankTransactions"][0];
    assert!(off.is_object(), "{body}");
    json!([off["ok"], off["code"], off["bankOutcome"]])
}

/// 018 unit 2: an unmatch says where the row went, and is refused where it
/// could go nowhere. A row the bank withdrew since goes nowhere, and says
/// so. A statement's row this server never had waits for the server that
/// has it. A bank feed's row whose account no bank maps now is refused, as
/// a delete is; deleted and excluded all the same, its entry waits to go
/// among the ignored, and the same transaction sent again by the bank
/// meanwhile is compared with what the bank said, so it is no change.
///
/// Bug-catch: MB-R36 (an unmatch that could put its row nowhere made),
/// MB-R37 (a withdrawn row said to be back), MB-R38 (a row on another
/// server said to be here), MB-R39 (a deleted matched entry compared by its
/// own date and first line).
#[tokio::test]
async fn an_unmatch_says_where_the_row_went() {
    let fixture = waiting().await;
    let entry = matched_to_an_entry(&fixture).await;
    // A statement's row, matched on the server it was uploaded to.
    let append = r#"mutation { appendTransaction(input: { date: "2026-10-29",
        narration: "Paper", postings: [
        { account: "Expenses:Office", amount: { number: "7.00", currency: "USD" } },
        { account: "Assets:Bank:Checking", amount: { number: "-7.00", currency: "USD" } }] })
        { txid } }"#;
    let body = operator(&fixture.schema, append).await;
    let paper = body["data"]["appendTransaction"]["txid"].as_str();
    let paper = paper.unwrap_or_else(|| panic!("{body}")).to_owned();
    let elsewhere = {
        let mut service = fixture.ledger.write().await;
        let writer = ledger::service::ChangeWriter {
            entered_by: None,
            corrected_at: "2026-12-01T10:00:00Z",
            fits: &mut |_| Ok(()),
            sign: &|_, _, _| None,
            batch: None,
            undoes: None,
        };
        let amount = ledger::model::Amount {
            number: "-7.00".parse().expect("a number"),
            currency: "USD".to_owned(),
        };
        let row = ledger::service::MatchedRow {
            link: "bankfile-elsewhere",
            account: "Assets:Bank:Checking",
            amount: &amount,
            date: chrono::NaiveDate::from_ymd_opt(2026, 11, 2).expect("a date"),
            description: Some("PAPER CO"),
            payee: None,
        };
        let mut matched = service.match_bank_rows_staged(&[(&paper, row)], writer);
        let outcome = matched.remove(0).expect("matched");
        service.persist_or_reload().expect("commits");
        outcome.transaction_identifier
    };
    let waits = json!([true, null, "WAITING_FOR_BANK_SERVER"]);
    assert_eq!(unmatch_t1(&fixture, &elsewhere, "elsewhere").await, waits);

    // No bank maps the row's account now: refused, and the entry keeps it.
    let open = r#"mutation { openAccount(name: "Assets:Bank:Savings", date: "2026-01-01") }"#;
    let body = operator(&fixture.schema, open).await;
    assert!(body["errors"].is_null(), "{body}");
    let mapping = |field: &str, account: &str, rest: &str| {
        format!(
            r#"mutation {{ {field}(itemId: "{ITEM_IDENTIFIER}", accountId: "{account}"{rest})
            {{ itemId }} }}"#
        )
    };
    let savings = r#", ledgerAccount: "Assets:Bank:Savings""#;
    let body = operator(&fixture.schema, &mapping("mapBankAccount", "acc2", savings)).await;
    assert!(body["errors"].is_null(), "{body}");
    let body = operator(&fixture.schema, &mapping("unmapBankAccount", "acc1", "")).await;
    assert!(body["errors"].is_null(), "{body}");
    let refused = json!([false, "BANK_NOT_CONNECTED", null]);
    assert_eq!(unmatch_t1(&fixture, &entry, "t1").await, refused);
    // Deleted and excluded, it waits for its account; what the bank sends
    // again meanwhile is the row as the bank said it.
    let deleted = delete(&fixture, &entry, true).await;
    assert_eq!(deleted, json!([true, null, "EXCLUDED"]));
    restart_forgets_t1(&fixture).await;
    bank_sends(&fixture, 12.34, "2026-11-01").await;
    let plaid = fixture.plaid.as_ref().expect("Plaid on");
    assert!(plaid.bank_changes().get("t1").is_none());

    // A row the bank withdrew goes nowhere.
    let fixture = waiting().await;
    let entry = matched_to_an_entry(&fixture).await;
    bank_removes(&fixture).await;
    let gone = json!([true, null, "REMOVED_BY_BANK"]);
    assert_eq!(unmatch_t1(&fixture, &entry, "t1").await, gone);
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
}

/// 018 unit 2: a row booked from the inbox continues the entry that was
/// booked from it and deleted, as before, though the row was matched to
/// another entry first: the matched entry is no entry of the row's.
///
/// Bug-catch: MB-R35 (a matched version taken for the entry a row is
/// booked again as).
#[tokio::test]
async fn a_row_booked_again_continues_the_entry_booked_from_it() {
    let fixture = waiting().await;
    let matched = matched_to_an_entry(&fixture).await;
    let off = json!([true, null, "IN_INBOX"]);
    assert_eq!(unmatch_t1(&fixture, &matched, "t1").await, off);
    let booked = book(&fixture).await;
    assert_eq!(
        delete(&fixture, &booked, false).await,
        json!([true, null, "IN_INBOX"])
    );
    let again = book(&fixture).await;
    let shown = format!(
        r#"{{ booked: transaction(txid: "{booked}") {{ entryId }}
        again: transaction(txid: "{again}") {{ entryId }}
        entryHistory(txid: "{again}") {{ changes {{ kind }} }} }}"#
    );
    let body = operator(&fixture.schema, &shown).await;
    assert!(body["errors"].is_null(), "{body}");
    assert_eq!(body["data"]["again"], body["data"]["booked"], "{body}");
    let kinds = json!([{ "kind": "DELETED" }, { "kind": "POSTED_AGAIN" }]);
    assert_eq!(body["data"]["entryHistory"]["changes"], kinds, "{body}");
}

/// 018 unit 2: a row whose match is off its entry doesn't go back to the
/// inbox once another entry in the books has it. Here the match is taken
/// off on another server and, before this one next reads its inbox, an
/// entry is entered with the row's link, as `syncBank` or a typed link
/// does: the row is that entry's, and waiting too it would be there twice.
///
/// Bug-catch: MB-R34 (a row another entry has put back).
#[tokio::test]
async fn a_row_another_entry_has_is_not_put_back() {
    let fixture = waiting().await;
    let matched = matched_to_an_entry(&fixture).await;
    unmatch_elsewhere(&fixture, &matched).await;
    let append = r#"mutation { appendTransaction(input: { date: "2026-11-01",
        narration: "Typed with the bank's link", links: ["plaid-t1"], postings: [
        { account: "Assets:Bank:Checking", amount: { number: "-12.34", currency: "USD" } },
        { account: "Expenses:Office" }] }) { txid } }"#;
    let body = operator(&fixture.schema, append).await;
    assert!(
        body["data"]["appendTransaction"]["txid"].is_string(),
        "{body}"
    );
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    assert_eq!(waiting_on_disk(&fixture), ["t4"]);
}

/// 018 unit 5: one row on two entries, which changes on two servers that
/// hadn't synced can leave: here an entry matched to t1, and another typed
/// with t1's link. The match taken off, the other entry keeps the row:
/// nothing goes back to the inbox, and the unmatch says so with no
/// `bankOutcome`, where it said the row was in the inbox.
///
/// Bug-catch: MB-R70 (an unmatch saying a row went back that another entry
/// has).
#[tokio::test]
async fn a_match_taken_off_a_row_another_entry_has_sends_nothing_back() {
    let fixture = waiting().await;
    let matched = matched_to_an_entry(&fixture).await;
    let append = r#"mutation { appendTransaction(input: { date: "2026-11-01",
        narration: "Typed with the bank's link", links: ["plaid-t1"], postings: [
        { account: "Assets:Bank:Checking", amount: { number: "-12.34", currency: "USD" } },
        { account: "Expenses:Office" }] }) { txid } }"#;
    let body = operator(&fixture.schema, append).await;
    let typed = body["data"]["appendTransaction"]["txid"].clone();
    assert!(typed.is_string(), "{body}");
    let unmatch = format!(
        r#"mutation {{ unmatchBankTransactions(items: [{{ txid: "{matched}",
        transactionId: "t1" }}]) {{ ok code bankOutcome }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &unmatch).await;
    let nowhere = json!({ "ok": true, "code": null, "bankOutcome": null });
    assert_eq!(
        body["data"]["unmatchBankTransactions"][0], nowhere,
        "{body}"
    );
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);
    let from_the_bank = "{ journalPage(fromBank: true) { total entries { txid } } }";
    let body = operator(&fixture.schema, from_the_bank).await;
    let the_other = json!({ "total": 1, "entries": [{ "txid": typed }] });
    assert_eq!(body["data"]["journalPage"], the_other, "{body}");
}

/// 018 unit 3: a transfer booked from one account's row is matched to the
/// row the other account's bank shows, a bank feed's and a statement's on
/// one entry. Only the match comes off, and is made again: the row the
/// entry was booked from is the entry. Deleted, both rows wait again. The bank feed's row booked
/// again continues the entry it was booked as, without the row that was
/// only matched to it, which waits and is matched again. Where the bank
/// withdrew one row since, the delete says so of that row, and says of the
/// entry what is left to do: the other row, in the inbox.
///
/// Bug-catch: MB-R44 (a delete's outcome not the one that leaves most to
/// do), MB-R46 (a booked entry not continued for a row that was matched to
/// it).
#[tokio::test]
async fn a_booked_transfer_is_matched_to_its_other_accounts_row() {
    let fixture = waiting().await;
    let open = r#"mutation { openAccount(name: "Assets:Bank:Savings", date: "2026-01-01") }"#;
    let body = operator(&fixture.schema, open).await;
    assert!(body["errors"].is_null(), "{body}");
    let upload = r#"mutation { uploadBankStatement(ledgerAccount: "Assets:Bank:Savings",
        name: "savings.csv", rows: [{ date: "2026-11-02", amount: "12.34", currency: "USD",
        description: "FROM CHECKING" }]) { added } }"#;
    let body = operator(&fixture.schema, upload).await;
    assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");
    let of_the_file = r#"{ bankInbox(source: FILE) { transactions { transactionId } } }"#;
    let body = run(&fixture.schema, Role::Write, of_the_file).await;
    let row = body["data"]["bankInbox"]["transactions"][0]["transactionId"].as_str();
    let row = row.unwrap_or_else(|| panic!("{body}")).to_owned();

    let book_t1 = r#"mutation { classifyBankTransactions(items: [{ transactionId: "t1",
        account: "Assets:Bank:Savings" }]) { ok txid code } }"#;
    let booked = async || {
        let body = run(&fixture.schema, Role::Write, book_t1).await;
        let booking = &body["data"]["classifyBankTransactions"][0];
        assert_eq!(booking["ok"], true, "{body}");
        booking["txid"].as_str().expect("a txid").to_owned()
    };
    let matched = async |entry: &str| {
        let matching = format!(
            r#"mutation {{ matchBankTransactions(items: [{{ transactionId: "{row}",
            txid: "{entry}" }}]) {{ ok txid code }} }}"#
        );
        let body = run(&fixture.schema, Role::Write, &matching).await;
        let made = &body["data"]["matchBankTransactions"][0];
        assert_eq!(made["ok"], true, "{body}");
        made["txid"].as_str().expect("a txid").to_owned()
    };
    let shown = async |entry: &str| {
        let query = format!(
            r#"{{ transaction(txid: "{entry}") {{ entryId links
            postings {{ account bankLine }} }} }}"#
        );
        let body = operator(&fixture.schema, &query).await;
        body["data"]["transaction"].clone()
    };
    let transfer = booked().await;
    let both = matched(&transfer).await;
    let entry = shown(&both).await;
    let lines = json!([
        { "account": "Assets:Bank:Checking", "bankLine": true },
        { "account": "Assets:Bank:Savings", "bankLine": true },
    ]);
    assert_eq!(entry["postings"], lines, "{entry}");
    let mut links = vec!["plaid-t1".to_owned(), format!("bankfile-{row}")];
    links.sort();
    let mut held: Vec<String> = serde_json::from_value(entry["links"].clone()).expect("links");
    held.sort();
    assert_eq!(held, links);
    let refused = json!([false, "NOT_MATCHED", null]);
    assert_eq!(unmatch_t1(&fixture, &both, "t1").await, refused);
    let off = json!([true, null, "IN_INBOX"]);
    assert_eq!(unmatch_t1(&fixture, &both, &row).await, off);
    let query = format!(r#"{{ entryHistory(txid: "{both}") {{ currentTxid }} }}"#);
    let body = operator(&fixture.schema, &query).await;
    let booked_alone = body["data"]["entryHistory"]["currentTxid"].as_str();
    let booked_alone = booked_alone.unwrap_or_else(|| panic!("{body}")).to_owned();
    assert_eq!(shown(&booked_alone).await["links"], json!(["plaid-t1"]));
    let both = matched(&booked_alone).await;

    // Deleted: both wait. The feed's row booked again continues the entry,
    // with its own link alone; the statement's row is matched to it again.
    assert_eq!(
        delete(&fixture, &both, false).await,
        json!([true, null, "IN_INBOX"])
    );
    assert_eq!(waiting_identifiers(&fixture).await.len(), 3);
    let again = booked().await;
    let continued = shown(&again).await;
    assert_eq!(continued["entryId"], entry["entryId"], "{continued}");
    assert_eq!(continued["links"], json!(["plaid-t1"]), "{continued}");
    let both = matched(&again).await;
    assert_eq!(waiting_identifiers(&fixture).await, ["t4"]);

    // The bank withdraws its row: the delete says so of it, and of the
    // entry what is left to do, the statement's row in the inbox.
    bank_removes(&fixture).await;
    let query = format!(
        r#"mutation {{ deleteTransactions(items: [{{ txid: "{both}" }}])
        {{ ok bankOutcome bankOutcomes {{ transactionId outcome }} }} }}"#
    );
    let body = run(&fixture.schema, Role::Write, &query).await;
    let deletion = &body["data"]["deleteTransactions"][0];
    assert_eq!(deletion["bankOutcome"], "IN_INBOX", "{body}");
    let rows = deletion["bankOutcomes"].as_array().expect("rows");
    let outcome = |identifier: &str| {
        let row = rows.iter().find(|row| row["transactionId"] == identifier);
        row.map(|row| row["outcome"].clone())
    };
    assert_eq!(outcome("t1"), Some(json!("REMOVED_BY_BANK")), "{body}");
    assert_eq!(outcome(&row), Some(json!("IN_INBOX")), "{body}");
    assert_eq!(waiting_identifiers(&fixture).await, [row.as_str(), "t4"]);
}
