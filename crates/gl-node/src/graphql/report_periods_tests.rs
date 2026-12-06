//! Several periods from one read of the books, as a UI calls them
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 12): *Display columns by*
//! and *Compare to*.

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

const OPEN: &str = "mutation($name: String!) { openAccount(name: $name, date: \"2025-01-01\") }";
const APPEND: &str =
    "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
const SET: &str = "mutation($start: String!) { setFiscalYearStart(start: $start) }";
const GRANT: &str = "mutation($name: String, $role: AccessRole!) \
    { grantAccess(name: $name, role: $role) { key } }";
const STATEMENT: &str = "{ from to exact net { number currency } \
    income { account exact balances { number currency } } \
    expenses { account exact balances { number currency } } }";
const SHEET: &str = "{ at exact assets { account balances { number currency } } \
    liabilities { account balances { number currency } } \
    equity { account balances { number currency } } }";

async fn send(node: &TestNode, key: &str, query: &str, variables: Value) -> Value {
    node.post(key, json!({ "query": query, "variables": variables }))
        .await
        .1
}

fn code(body: &Value) -> Option<&str> {
    body["errors"][0]["extensions"]["code"].as_str()
}

/// An entry on `date` of `amount` in `currency` from `Assets:Bank` to `to`.
async fn append(node: &TestNode, date: &str, to: &str, amount: &str, currency: &str) {
    let negated = amount
        .strip_prefix('-')
        .map_or_else(|| format!("-{amount}"), str::to_owned);
    let body = send(
        node,
        OPERATOR,
        APPEND,
        json!({ "input": { "date": date, "narration": to, "postings": [
            { "account": to, "amount": { "number": amount, "currency": currency } },
            { "account": "Assets:Bank", "amount": { "number": negated, "currency": currency } },
        ] } }),
    )
    .await;
    assert!(body["errors"].is_null(), "{body}");
}

/// A node with a year and a half of books in two currencies, its fiscal year
/// starting on the 1st of July.
async fn books() -> TestNode {
    let node = node(true, None);
    for account in [
        "Assets:Bank",
        "Income:Sales",
        "Expenses:Rent",
        "Expenses:Food",
    ] {
        let body = send(&node, OPERATOR, OPEN, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
    append(&node, "2025-01-31", "Income:Sales", "-1000.00", "USD").await;
    append(&node, "2025-02-01", "Expenses:Rent", "400", "USD").await;
    append(&node, "2025-06-30", "Expenses:Food", "12.5", "USD").await;
    append(&node, "2025-07-01", "Income:Sales", "-7.125", "EUR").await;
    append(&node, "2025-12-31", "Expenses:Rent", "400", "USD").await;
    append(&node, "2026-01-01", "Income:Sales", "-250.10", "USD").await;
    let body = send(&node, OPERATOR, SET, json!({ "start": "07-01" })).await;
    assert_eq!(body["data"]["setFiscalYearStart"], "07-01", "{body}");
    node
}

/// 011 unit 12, as the UI calls it, with a read key: each column of
/// `incomeStatements` and `balanceSheets` is what the single field answers
/// for its period or date in the same request, the fiscal year split
/// included, in the order asked.
///
/// Bug-catch: WU-R195 (`balanceSheets` without the fiscal year start, so a
/// column has one Net Income line where `balanceSheet` splits it).
#[tokio::test]
async fn each_column_is_what_the_single_report_answers() {
    let node = books().await;
    let body = send(
        &node,
        OPERATOR,
        GRANT,
        json!({ "name": "viewer", "role": "READ" }),
    )
    .await;
    let read_key = body["data"]["grantAccess"]["key"]
        .as_str()
        .unwrap_or_else(|| panic!("a read key: {body}"))
        .to_owned();

    let periods = [
        ("2025-01-01", "2025-06-30"),
        ("2025-07-01", "2026-06-30"),
        ("2025-01-01", "2026-06-30"),
    ];
    let listed: Vec<String> = periods
        .iter()
        .map(|(from, to)| format!("{{ from: \"{from}\", to: \"{to}\" }}"))
        .collect();
    let mut query = format!(
        "{{ several: incomeStatements(periods: [{}]) {STATEMENT}",
        listed.join(", ")
    );
    for (index, (from, to)) in periods.iter().enumerate() {
        query.push_str(&format!(
            " single{index}: incomeStatement(from: \"{from}\", to: \"{to}\") {STATEMENT}"
        ));
    }
    query.push_str(" }");
    let body = send(&node, &read_key, &query, json!({})).await;
    assert!(body["errors"].is_null(), "{body}");
    let several = body["data"]["several"].as_array().expect("a list");
    assert_eq!(several.len(), periods.len(), "{body}");
    for (index, column) in several.iter().enumerate() {
        assert_eq!(
            column,
            &body["data"][format!("single{index}")],
            "period {index}"
        );
    }
    assert_eq!(
        several[0]["net"][0]["number"], "587.50",
        "not vacuous: {body}"
    );

    let dates = ["2026-03-31", "2025-07-01", "2024-12-31"];
    let mut query = format!("{{ several: balanceSheets(dates: {dates:?}) {SHEET}");
    for (index, at) in dates.iter().enumerate() {
        query.push_str(&format!(
            " single{index}: balanceSheet(at: \"{at}\") {SHEET}"
        ));
    }
    query.push_str(" }");
    let body = send(&node, &read_key, &query, json!({})).await;
    assert!(body["errors"].is_null(), "{body}");
    let several = body["data"]["several"].as_array().expect("a list");
    assert_eq!(several.len(), dates.len(), "{body}");
    for (index, column) in several.iter().enumerate() {
        assert_eq!(
            column,
            &body["data"][format!("single{index}")],
            "date {index}"
        );
    }
    let equity: Vec<&str> = several[0]["equity"]
        .as_array()
        .expect("equity")
        .iter()
        .filter_map(|line| line["account"].as_str())
        .collect();
    assert!(
        equity.contains(&"Equity:Retained-Earnings"),
        "not vacuous, the start splits it: {body}"
    );
}

/// 011 unit 12: 120 periods or dates answer; 121 are refused with
/// `TOO_MANY_PERIODS`, by both fields.
///
/// Bug-catch: WU-R196 (one more than 120 let through), WU-R197
/// (`balanceSheets` without the limit), WU-R198 (`incomeStatements` without
/// it).
#[tokio::test]
async fn more_than_120_periods_are_refused() {
    let node = books().await;
    let dates = |count: usize| -> Vec<String> {
        (0..count)
            .map(|day| {
                (chrono::NaiveDate::from_ymd_opt(2025, 1, 1).expect("a day")
                    + chrono::Days::new(day as u64))
                .to_string()
            })
            .collect()
    };
    let sheets = "query($dates: [Date!]!) { balanceSheets(dates: $dates) { at } }";
    let statements =
        "query($periods: [PeriodInput!]!) { incomeStatements(periods: $periods) { from } }";
    let periods = |count: usize| -> Vec<Value> {
        dates(count)
            .into_iter()
            .map(|day| json!({ "from": day, "to": day }))
            .collect()
    };

    let body = send(&node, OPERATOR, sheets, json!({ "dates": dates(120) })).await;
    assert_eq!(
        body["data"]["balanceSheets"].as_array().map(Vec::len),
        Some(120),
        "{body}"
    );
    let body = send(
        &node,
        OPERATOR,
        statements,
        json!({ "periods": periods(120) }),
    )
    .await;
    assert_eq!(
        body["data"]["incomeStatements"].as_array().map(Vec::len),
        Some(120),
        "{body}"
    );

    let body = send(&node, OPERATOR, sheets, json!({ "dates": dates(121) })).await;
    assert_eq!(code(&body), Some("TOO_MANY_PERIODS"), "{body}");
    let body = send(
        &node,
        OPERATOR,
        statements,
        json!({ "periods": periods(121) }),
    )
    .await;
    assert_eq!(code(&body), Some("TOO_MANY_PERIODS"), "{body}");
}
