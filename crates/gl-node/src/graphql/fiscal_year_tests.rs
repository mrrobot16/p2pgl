//! The fiscal year start and the Net Income split, as a UI calls them
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 7a).

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

const OPEN: &str = "mutation($name: String!) { openAccount(name: $name, date: \"2025-01-01\") }";
const APPEND: &str =
    "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
const SET: &str = "mutation($start: String!) { setFiscalYearStart(start: $start) }";
const SHEET: &str = "query($at: Date!) { balanceSheet(at: $at) \
    { exact equity { account balances { number currency } } } }";
const GRANT: &str = "mutation($name: String, $role: AccessRole!) \
    { grantAccess(name: $name, role: $role) { key } }";

async fn send(node: &TestNode, key: &str, query: &str, variables: Value) -> Value {
    node.post(key, json!({ "query": query, "variables": variables }))
        .await
        .1
}

fn code(body: &Value) -> Option<&str> {
    body["errors"][0]["extensions"]["code"].as_str()
}

/// An entry on `date` of `amount` USD from `Assets:Bank` to `to`.
async fn append(node: &TestNode, date: &str, to: &str, amount: &str) {
    let negated = amount
        .strip_prefix('-')
        .map_or_else(|| format!("-{amount}"), str::to_owned);
    let body = send(
        node,
        OPERATOR,
        APPEND,
        json!({ "input": { "date": date, "narration": to, "postings": [
            { "account": to, "amount": { "number": amount, "currency": "USD" } },
            { "account": "Assets:Bank", "amount": { "number": negated, "currency": "USD" } },
        ] } }),
    )
    .await;
    assert!(body["errors"].is_null(), "{body}");
}

/// The equity lines `balanceSheet` gives at `at`: each account and its USD.
async fn equity(node: &TestNode, at: &str) -> Vec<(String, String)> {
    let body = send(node, OPERATOR, SHEET, json!({ "at": at })).await;
    assert_eq!(body["data"]["balanceSheet"]["exact"], true, "{body}");
    body["data"]["balanceSheet"]["equity"]
        .as_array()
        .unwrap_or_else(|| panic!("equity: {body}"))
        .iter()
        .map(|line| {
            (
                line["account"].as_str().expect("account").to_owned(),
                line["balances"][0]["number"]
                    .as_str()
                    .expect("number")
                    .to_owned(),
            )
        })
        .collect()
}

fn lines(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(account, number)| ((*account).to_owned(), (*number).to_owned()))
        .collect()
}

/// 011 unit 7a, as the UI calls it: with no start the balance sheet has one
/// `Equity:Net-Income` for every year; once an admin sets `07-01` (and `me`
/// shows it), the year containing `at` began on the 1st of July before it,
/// so what came before is `Equity:Retained-Earnings` and from that day on
/// `Equity:Net-Income`, adding up to the old line; an entry on the year's
/// first day is this year's.
///
/// Bug-catch: WU-R87 (`balanceSheet` ignoring the start), WU-R88 (the year's
/// first day counted in Retained Earnings too), WU-R89 (`me` without the
/// start).
#[tokio::test]
async fn an_admins_fiscal_year_start_splits_the_net_income() {
    let node = node(true, None);
    for account in ["Assets:Bank", "Income:Sales", "Expenses:Rent"] {
        let body = send(&node, OPERATOR, OPEN, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    append(&node, "2025-03-01", "Income:Sales", "-1000.00").await;
    append(&node, "2025-07-01", "Expenses:Rent", "100.00").await;
    append(&node, "2025-08-01", "Expenses:Rent", "300.00").await;
    append(&node, "2026-02-01", "Income:Sales", "-500.00").await;

    assert_eq!(
        equity(&node, "2026-03-31").await,
        lines(&[("Equity:Net-Income", "-1100.00")]),
        "no start: one line for every year"
    );

    let body = send(&node, OPERATOR, SET, json!({ "start": " 07-01 " })).await;
    assert_eq!(body["data"]["setFiscalYearStart"], "07-01", "{body}");
    let me = send(&node, OPERATOR, "{ me { fiscalYearStart } }", json!({})).await;
    assert_eq!(me["data"]["me"]["fiscalYearStart"], "07-01", "{me}");

    assert_eq!(
        equity(&node, "2026-03-31").await,
        lines(&[
            ("Equity:Retained-Earnings", "-1000.00"),
            ("Equity:Net-Income", "-100.00"),
        ]),
        "before 2025-07-01, then from it to the date"
    );
    assert_eq!(
        equity(&node, "2025-07-01").await,
        lines(&[
            ("Equity:Retained-Earnings", "-1000.00"),
            ("Equity:Net-Income", "100.00"),
        ]),
        "the year's first day is this year's"
    );
}

/// 011 unit 7a: only an admin (or the operator) sets the start, and only a
/// day every year has, as `MM-DD`.
///
/// Bug-catch: WU-R90 (`setFiscalYearStart` left off the admin list, so the
/// role check lets a writer through).
#[tokio::test]
async fn only_an_admin_sets_a_real_fiscal_year_start() {
    let node = node(true, None);
    let body = send(
        &node,
        OPERATOR,
        GRANT,
        json!({ "name": "Bea", "role": "WRITE" }),
    )
    .await;
    let writer = body["data"]["grantAccess"]["key"]
        .as_str()
        .unwrap_or_else(|| panic!("a key: {body}"))
        .to_owned();
    let refused = send(&node, &writer, SET, json!({ "start": "07-01" })).await;
    assert_eq!(code(&refused), Some("FORBIDDEN"), "{refused}");
    assert!(
        refused["errors"][0]["message"]
            .as_str()
            .is_some_and(|message| message.contains("needs admin")),
        "the role check refuses it: {refused}"
    );
    for start in ["02-29", "7-1", "13-01", "July"] {
        let body = send(&node, OPERATOR, SET, json!({ "start": start })).await;
        assert_eq!(code(&body), Some("INVALID_INPUT"), "{start}: {body}");
    }
    let me = send(&node, OPERATOR, "{ me { fiscalYearStart } }", json!({})).await;
    assert_eq!(
        me["data"]["me"]["fiscalYearStart"],
        Value::Null,
        "nothing was set"
    );
}
