//! A chart of accounts opened in one call, as a UI calls it
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 27).

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

const OPEN: &str = "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) \
    { opened entries skipped { place name closed } refused { place name entry code } } }";

async fn send_as(node: &TestNode, key: &str, query: &str, variables: Value) -> Value {
    node.post(key, json!({ "query": query, "variables": variables }))
        .await
        .1
}

/// An account of the chart, with its type as the UI writes it.
fn account(name: &str, kind: &str, entries: Value) -> Value {
    json!({
        "name": name,
        "date": "2026-01-01",
        "metadata": [{ "key": "ui-type", "value": kind }],
        "entries": entries,
    })
}

/// `amount` into `into`, out of `Equity:Opening-Balances`.
fn opening_balance(into: &str, amount: &str) -> Value {
    json!({
        "date": "2026-01-01",
        "narration": "Opening balance",
        "postings": [
            { "account": into, "amount": { "number": amount, "currency": "USD" } },
            { "account": "Equity:Opening-Balances" },
        ],
    })
}

/// 011 unit 27: a bookkeeper imports a chart of accounts with its opening
/// balances in one call. Every account is open with its metadata, the
/// balances are in the books entered by them, and the same call again opens
/// nothing and writes no balance twice. With an account or an entry refused,
/// an entry not well formed and a key a client may not write among them,
/// nothing is opened and each refusal has its place. A read key may not.
///
/// Bug-catch: WU-R316 (a refusal the API makes writes the rest), WU-R317 (an
/// entry's place as handed on, not as sent), WU-R323 (the limit counted
/// after the API refused some).
#[tokio::test]
async fn a_bookkeeper_imports_a_chart_of_accounts() {
    let node = node(true, None);
    let mut keys = Vec::new();
    for role in ["WRITE", "READ"] {
        let grant = "mutation($role: AccessRole!) { grantAccess(name: \"Ana\", role: $role) \
            { userId key } }";
        let body = send_as(&node, OPERATOR, grant, json!({ "role": role })).await;
        keys.push(body["data"]["grantAccess"].clone());
    }
    let key = |index: usize| keys[index]["key"].as_str().expect("a key");
    let chart = json!({ "accounts": [
        account("Assets:Bank:Checking", "bank",
            json!([opening_balance("Assets:Bank:Checking", "1500.00")])),
        account("Liabilities:Visa", "credit-card",
            json!([opening_balance("Liabilities:Visa", "-320.00")])),
        account("Equity:Opening-Balances", "equity", json!([])),
        account("Expenses:Rent", "expenses", json!([])),
    ] });

    // Refused by the API in two places, and by the books in a third.
    let mut wrong = chart.clone();
    let mut flagged = opening_balance("Assets:Bank:Checking", "1.00");
    flagged["flag"] = json!("?");
    let entries = json!([
        flagged,
        opening_balance("Assets:Bank:Checking", "1500.00"),
        opening_balance("Assets:Nowhere", "2.00"),
    ]);
    wrong["accounts"][0]["entries"] = entries;
    wrong["accounts"][2]["metadata"] = json!([{ "key": "entered-by", "value": "u_forged" }]);
    let body = send_as(&node, key(0), OPEN, wrong).await;
    let outcome = &body["data"]["openAccounts"];
    let refused = json!([
        { "place": 0, "name": "Assets:Bank:Checking", "entry": 0, "code": "INVALID_FLAG" },
        { "place": 0, "name": "Assets:Bank:Checking", "entry": 2, "code": "ACCOUNT_NOT_OPEN" },
        { "place": 2, "name": "Equity:Opening-Balances", "entry": null, "code": "INVALID_INPUT" },
    ]);
    assert_eq!(outcome["refused"], refused, "{body}");
    assert_eq!(outcome["opened"], json!([]), "{body}");
    let accounts = send_as(&node, key(1), "{ accounts { name } }", json!({})).await;
    assert_eq!(accounts["data"]["accounts"], json!([]), "{accounts}");
    // Refused by the API alone: still nothing is opened.
    let mut wrong = chart.clone();
    let mut flagged = opening_balance("Assets:Bank:Checking", "1.00");
    flagged["flag"] = json!("?");
    wrong["accounts"][3]["entries"] = json!([flagged]);
    let body = send_as(&node, key(0), OPEN, wrong).await;
    let outcome = &body["data"]["openAccounts"];
    assert_eq!(
        outcome["refused"].as_array().map(Vec::len),
        Some(1),
        "{body}"
    );
    assert_eq!(outcome["refused"][0]["place"], 3, "{body}");
    assert_eq!(outcome["opened"], json!([]), "{body}");
    let accounts = send_as(&node, key(1), "{ accounts { name } }", json!({})).await;
    assert_eq!(accounts["data"]["accounts"], json!([]), "{accounts}");

    let refused = send_as(&node, key(1), OPEN, chart.clone()).await;
    assert!(refused["data"].is_null(), "a read key: {refused}");
    let body = send_as(&node, key(0), OPEN, chart.clone()).await;
    let outcome = &body["data"]["openAccounts"];
    assert_eq!(outcome["refused"], json!([]), "{body}");
    let names = json!([
        "Assets:Bank:Checking",
        "Liabilities:Visa",
        "Equity:Opening-Balances",
        "Expenses:Rent"
    ]);
    assert_eq!(outcome["opened"], names, "{body}");
    assert_eq!(
        outcome["entries"].as_array().map(Vec::len),
        Some(2),
        "{body}"
    );
    let books = "{ accounts { name metadata { key value } } \
        bank: account(name: \"Assets:Bank:Checking\") { balances { number } } \
        visa: account(name: \"Liabilities:Visa\") { balances { number } } \
        journal { narration enteredBy enteredAt } verify { ok } }";
    let body = send_as(&node, key(1), books, json!({})).await;
    let data = &body["data"];
    assert_eq!(data["accounts"].as_array().map(Vec::len), Some(4), "{body}");
    let typed = json!({ "key": "ui-type", "value": "bank" });
    let checking = data["accounts"].as_array().expect("accounts").iter();
    let checking = checking
        .clone()
        .find(|account| account["name"] == "Assets:Bank:Checking");
    let keys_of_it = checking.expect("the account")["metadata"]
        .as_array()
        .expect("its keys");
    assert!(keys_of_it.contains(&typed), "{body}");
    assert_eq!(data["bank"]["balances"][0]["number"], "1500.00", "{body}");
    assert_eq!(data["visa"]["balances"][0]["number"], "-320.00");
    assert_eq!(data["verify"]["ok"], true);
    let entries = data["journal"].as_array().expect("a journal");
    assert_eq!(entries.len(), 2, "{body}");
    for entry in entries {
        assert_eq!(entry["enteredBy"], keys[0]["userId"], "{body}");
        assert!(entry["enteredAt"].is_string(), "{body}");
    }

    // The same file again: all skipped, no balance twice.
    let body = send_as(&node, key(0), OPEN, chart).await;
    let again = &body["data"]["openAccounts"];
    assert_eq!(again["opened"], json!([]), "{body}");
    assert_eq!(again["entries"], json!([]), "{body}");
    assert_eq!(again["skipped"].as_array().map(Vec::len), Some(4), "{body}");
    let first = json!({ "place": 0, "name": "Assets:Bank:Checking", "closed": false });
    assert_eq!(again["skipped"][0], first, "{body}");
    let body = send_as(&node, key(1), books, json!({})).await;
    assert_eq!(
        body["data"]["bank"]["balances"][0]["number"], "1500.00",
        "{body}"
    );

    // More than 500 entries, counted as sent, one of them not well formed.
    let mut entries = vec![opening_balance("Assets:Crowded", "1.00"); 501];
    entries[0]["flag"] = json!("?");
    let crowded = json!({ "accounts": [account("Assets:Crowded", "bank", json!(entries))] });
    let body = send_as(&node, key(0), OPEN, crowded).await;
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "INVALID_INPUT",
        "{body}"
    );

    for (index, allowed) in [(0, true), (1, false)] {
        let body = send_as(&node, key(index), "{ me { allowedFields } }", json!({})).await;
        let fields = body["data"]["me"]["allowedFields"].as_array();
        let fields = fields.unwrap_or_else(|| panic!("{body}"));
        assert_eq!(fields.contains(&json!("openAccounts")), allowed, "{body}");
    }
}
