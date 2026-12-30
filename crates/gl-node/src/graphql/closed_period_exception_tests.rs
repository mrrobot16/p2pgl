//! Changes made in a closed period, as a UI lists them
//! (`docs/build-log/023-closed-periods`, unit 2).

use serde_json::{json, Value};

use super::cleared_tests::{entered, send_as, BANK};
use super::closed_period_tests::{close, EDIT};
use super::reconciliation_tests::{dated, open};
use super::reconciliation_undo_tests::granted;
use crate::graphql::access::test_node::{node, node_of, TestNode, OPERATOR};

const EXCEPTIONS: &str = "{ closedPeriodExceptionCount closedPeriodExceptions(limit: 100) \
    { total rows { kind entryId txid date payee narration account enteredBy enteredByName at \
    closingDate } } }";

/// Every record `from` holds, handed to `to` as a peer's arrive, in the
/// order `from` wrote them.
async fn hand_over(from: &TestNode, to: &TestNode) {
    let records: Vec<ledger::model::Directive> = {
        let service = from.ledger.read().await;
        service.dag().directives().into_iter().cloned().collect()
    };
    let mut service = to.ledger.write().await;
    for record in records {
        let taken = service.insert_remote_directive(record);
        assert!(taken.is_ok(), "{taken:?}");
    }
}

/// The changes `node` lists: the count, and each row.
async fn exceptions(node: &TestNode) -> (Value, Vec<Value>) {
    let body = send_as(node, OPERATOR, EXCEPTIONS, json!({})).await;
    assert!(body["errors"].is_null(), "{body}");
    let count = body["data"]["closedPeriodExceptionCount"].clone();
    let page = &body["data"]["closedPeriodExceptions"];
    assert_eq!(page["total"], count, "{body}");
    let rows = page["rows"].as_array().cloned().unwrap_or_default();
    // The latest written first.
    let times: Vec<&str> = rows.iter().filter_map(|row| row["at"].as_str()).collect();
    assert!(times.windows(2).all(|pair| pair[0] >= pair[1]), "{times:?}");
    (count, rows)
}

/// Each row as `(kind, date, what, closingDate)`, sorted: `what` is the
/// narration of an entry's row, the account of an account's.
fn said(rows: &[Value]) -> Vec<(String, String, String, String)> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let mut said: Vec<_> = rows
        .iter()
        .map(|row| {
            let what = if row["account"].is_null() {
                &row["narration"]
            } else {
                &row["account"]
            };
            (
                text(&row["kind"]),
                text(&row["date"]),
                text(what),
                text(&row["closingDate"]),
            )
        })
        .collect();
    said.sort();
    said
}

/// 023 unit 2: one server closes its books through November 30 while
/// another, apart, goes on: it enters an entry of November, edits one of
/// October and moves one of December into November, voids one, deletes
/// one and restores one deleted before, opens an account in November and
/// closes one then, and enters and edits in December. Once the first has
/// the other's records, it lists each change dated on or before the
/// closing date as an exception, the latest written first, with who made
/// it, its entry and version, and the closing date then; nothing written
/// before the close, nor in December, is one, and the count says how many.
/// Reopened through October, the list is the same: each change is judged
/// by the closing date when it was written. A change written while the
/// books were open through October is one only if dated in October.
///
/// Bug-catch: CP-R26 (the closing date now judged, not the one when a
/// change was written: what was written before the close is listed, and
/// a reopening changes the list), CP-R27 (an edit or a delete taking an
/// entry out of the period not listed), CP-R28 (a change that lost to
/// another listed), CP-R29 (an account's `open` or `close` not listed),
/// CP-R30 (an `open` written without its time), CP-R37 (a reversal judged
/// without its `corrected-at`: a delete not listed), CP-R38, CP-R39 and
/// CP-R40 (an earlier open, an `openAccounts` open and a `close` written
/// without their time).
#[tokio::test]
async fn the_changes_a_server_apart_made_in_a_closed_period_are_listed() {
    let books = node(true, None);
    let apart = node_of("server-apart", true, None);
    let other = node_of("server-other", true, None);
    open(&apart, &[BANK, "Expenses:Rent", "Assets:Old"]).await;
    let (ana_key, ana) = granted(&apart, "Ana", "WRITE").await;
    let october = entered(&apart, dated("2026-10-15", BANK, "Rent October", "-900.00")).await;
    let fees = entered(&apart, dated("2026-10-20", BANK, "Fees", "-5.00")).await;
    let gone = entered(&apart, dated("2026-10-25", BANK, "Gone", "-7.00")).await;
    let back = entered(&apart, dated("2026-10-26", BANK, "Back", "-8.00")).await;
    let december = entered(
        &apart,
        dated("2026-12-05", BANK, "Rent December", "-900.00"),
    )
    .await;
    let moved = entered(&apart, dated("2026-11-15", BANK, "Moved out", "-4.00")).await;
    let delete = "mutation($txids: [DeleteInput!]!) { deleteTransactions(items: $txids) { ok } }";
    let body = send_as(
        &apart,
        OPERATOR,
        delete,
        json!({ "txids": [{ "txid": back }] }),
    )
    .await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    hand_over(&apart, &books).await;
    hand_over(&apart, &other).await;
    // Written at least a second before the close, by the clock the times
    // are written in.
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    let body = close(&books, OPERATOR, Some("2026-11-30")).await;
    assert!(body["errors"].is_null(), "{body}");
    let (count, rows) = exceptions(&books).await;
    assert_eq!((count, rows.len()), (json!(0), 0), "{rows:?}");
    // And a second after it: a write apart in the same second, from a
    // server that hadn't the move, reads as before it or after by the
    // clocks of the records (023 unit 3).
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;

    // Apart, the books are still open.
    let input = dated("2026-11-20", BANK, "Late bill", "-30.00");
    let body = send_as(
        &apart,
        &ana_key,
        super::cleared_tests::APPEND,
        json!({ "input": input }),
    )
    .await;
    let late = body["data"]["appendTransaction"]["txid"].clone();
    assert!(late.is_string(), "{body}");
    for (entry, input) in [
        (&fees, dated("2026-10-20", BANK, "Bank fees", "-5.00")),
        (
            &december,
            dated("2026-11-29", BANK, "Rent December", "-900.00"),
        ),
        (&moved, dated("2026-12-10", BANK, "Moved out", "-4.00")),
    ] {
        let body = send_as(
            &apart,
            OPERATOR,
            EDIT,
            json!({ "txid": entry, "input": input }),
        )
        .await;
        assert!(
            body["data"]["editTransaction"]["txid"].is_string(),
            "{body}"
        );
    }
    let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok } }";
    let body = send_as(&apart, OPERATOR, void, json!({ "txids": [&october] })).await;
    assert_eq!(body["data"]["voidTransactions"][0]["ok"], true, "{body}");
    let body = send_as(
        &apart,
        OPERATOR,
        delete,
        json!({ "txids": [{ "txid": gone }] }),
    )
    .await;
    assert_eq!(body["data"]["deleteTransactions"][0]["ok"], true, "{body}");
    let restore = "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) { ok } }";
    let body = send_as(&apart, OPERATOR, restore, json!({ "txids": [&back] })).await;
    assert_eq!(body["data"]["restoreTransactions"][0]["ok"], true, "{body}");
    let account =
        "mutation($name: String!, $date: Date!) { openAccount(name: $name, date: $date) }";
    let body = send_as(
        &apart,
        OPERATOR,
        account,
        json!({ "name": "Assets:Petty",
        "date": "2026-11-01" }),
    )
    .await;
    assert_eq!(body["data"]["openAccount"], true, "{body}");
    let closing =
        "mutation($name: String!, $date: Date!) { closeAccount(name: $name, date: $date) }";
    let body = send_as(
        &apart,
        OPERATOR,
        closing,
        json!({ "name": "Assets:Old",
        "date": "2026-11-30" }),
    )
    .await;
    assert_eq!(body["data"]["closeAccount"], true, "{body}");
    let earlier =
        "mutation($name: String!, $date: Date!) { openAccountEarlier(name: $name, date: $date) }";
    let body = send_as(
        &apart,
        OPERATOR,
        earlier,
        json!({ "name": "Expenses:Rent", "date": "2024-06-01" }),
    )
    .await;
    assert_eq!(body["data"]["openAccountEarlier"], true, "{body}");
    let many =
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }";
    let body = send_as(
        &apart,
        OPERATOR,
        many,
        json!({ "accounts": [{ "name": "Assets:Till", "date": "2026-11-05" }] }),
    )
    .await;
    assert_eq!(
        body["data"]["openAccounts"]["opened"],
        json!(["Assets:Till"]),
        "{body}"
    );
    let later = entered(&apart, dated("2026-12-02", BANK, "December", "-3.00")).await;
    let input = dated("2026-12-03", BANK, "December, later", "-3.00");
    let body = send_as(
        &apart,
        OPERATOR,
        EDIT,
        json!({ "txid": later, "input": input }),
    )
    .await;
    assert!(
        body["data"]["editTransaction"]["txid"].is_string(),
        "{body}"
    );
    hand_over(&apart, &books).await;

    let (count, rows) = exceptions(&books).await;
    let through = "2026-11-30";
    let row = |kind: &str, date: &str, what: &str| {
        (
            kind.to_owned(),
            date.to_owned(),
            what.to_owned(),
            through.to_owned(),
        )
    };
    let listed = vec![
        row("ACCOUNT_CLOSED", "2026-11-30", "Assets:Old"),
        row("ACCOUNT_OPENED", "2024-06-01", "Expenses:Rent"),
        row("ACCOUNT_OPENED", "2026-11-01", "Assets:Petty"),
        row("ACCOUNT_OPENED", "2026-11-05", "Assets:Till"),
        row("ADDED", "2026-11-20", "Late bill"),
        row("DELETED", "2026-10-25", "Gone"),
        row("EDITED", "2026-10-20", "Bank fees"),
        row("EDITED", "2026-11-15", "Moved out"),
        row("EDITED", "2026-11-29", "Rent December"),
        row("RESTORED", "2026-10-26", "Back"),
        row("VOIDED", "2026-10-15", "Rent October"),
    ];
    assert_eq!(said(&rows), listed, "{rows:?}");
    assert_eq!(count, json!(11));
    let added = rows
        .iter()
        .find(|row| row["kind"] == "ADDED")
        .expect("added");
    assert_eq!(added["entryId"], late, "{added}");
    assert_eq!(added["txid"], late, "{added}");
    assert_eq!(added["enteredBy"], json!(ana), "{added}");
    assert_eq!(added["enteredByName"], "Ana", "{added}");
    let deleted = rows
        .iter()
        .find(|row| row["kind"] == "DELETED")
        .expect("deleted");
    assert_eq!(deleted["entryId"], gone, "{deleted}");
    assert_eq!(deleted["txid"], gone, "the version taken away: {deleted}");
    assert_eq!(deleted["enteredBy"], Value::Null, "the operator: {deleted}");
    let out = rows
        .iter()
        .find(|row| row["narration"] == "Moved out")
        .expect("moved out");
    assert_eq!(out["txid"], moved, "the version dated in the period: {out}");
    let opened = rows
        .iter()
        .find(|row| row["kind"] == "ACCOUNT_OPENED")
        .expect("opened");
    assert_eq!(
        [&opened["entryId"], &opened["txid"]],
        [&Value::Null, &Value::Null]
    );

    // A third server edits the fees apart too: of the two edits of one
    // version, the one that lost is no change to the books, and isn't
    // listed.
    let input = dated("2026-10-20", BANK, "Fees, elsewhere", "-5.00");
    let body = send_as(
        &other,
        OPERATOR,
        EDIT,
        json!({ "txid": &fees, "input": input }),
    )
    .await;
    assert!(
        body["data"]["editTransaction"]["txid"].is_string(),
        "{body}"
    );
    hand_over(&other, &books).await;
    let (count, rows) = exceptions(&books).await;
    assert_eq!(count, json!(11), "{rows:?}");
    let of_fees = rows
        .iter()
        .filter(|row| row["entryId"] == fees && row["kind"] == "EDITED");
    assert_eq!(of_fees.count(), 1, "{rows:?}");
    // Whichever edit stood, one row of the fees: the list as it is now.
    let listed = said(&rows);

    // Reopened through October: each change is judged as it was written.
    // A second apart either way, as a write apart in a move's second can
    // read as made before it or after.
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    close(&books, OPERATOR, Some("2026-10-31")).await;
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    let (_, again) = exceptions(&books).await;
    assert_eq!(said(&again), listed);
    // Written now: one of November is no exception, one of October is.
    entered(
        &apart,
        dated("2026-11-10", BANK, "November, reopened", "-1.00"),
    )
    .await;
    entered(
        &apart,
        dated("2026-10-30", BANK, "October, still closed", "-1.00"),
    )
    .await;
    hand_over(&apart, &books).await;
    let (count, rows) = exceptions(&books).await;
    assert_eq!(count, json!(12));
    let october_row = (
        "ADDED".to_owned(),
        "2026-10-30".to_owned(),
        "October, still closed".to_owned(),
        "2026-10-31".to_owned(),
    );
    assert!(said(&rows).contains(&october_row), "{rows:?}");
}
