//! The statement of cash flows, as a UI calls it
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 12b): each account sorted by
//! its `ui-cash-flow`, its `ui-type`, the bank account mapped to it, or its
//! root.

use serde_json::Value;

use crate::access_control::Role;
use crate::graphql::plaid::tests::{code, mapped, operator, run};
use crate::graphql::ApplicationSchema;

async fn open(schema: &ApplicationSchema, name: &str, account_type: Option<&str>) {
    let metadata = account_type.map_or_else(String::new, |kind| {
        format!(r#", metadata: [{{ key: "ui-type", value: "{kind}" }}]"#)
    });
    let body = operator(
        schema,
        &format!(r#"mutation {{ openAccount(name: "{name}", date: "2026-01-01"{metadata}) }}"#),
    )
    .await;
    assert_eq!(body["data"]["openAccount"], true, "{body}");
}

async fn append(schema: &ApplicationSchema, to: &str, from: &str, amount: &str) {
    let body = operator(
        schema,
        &format!(
            r#"mutation {{ appendTransaction(input: {{ date: "2026-02-10", narration: "{to}", postings: [
                {{ account: "{to}", amount: {{ number: "{amount}", currency: "USD" }} }},
                {{ account: "{from}", amount: {{ number: "-{amount}", currency: "USD" }} }}
            ] }}) {{ txid }} }}"#
        ),
    )
    .await;
    assert!(body["errors"].is_null(), "{body}");
}

fn accounts(section: &Value) -> Vec<&str> {
    section
        .as_array()
        .unwrap_or_else(|| panic!("a list: {section}"))
        .iter()
        .filter_map(|row| row["account"].as_str())
        .collect()
}

/// 011 unit 12b, with a read key: `Assets:Bank:Checking`, with no type but
/// mapped to a depository account, is cash; `Assets:Savings`, an other
/// current asset whose `ui-cash-flow` (set with `updateAccount`) says cash, is
/// cash; a fixed asset is investing, a long-term liability financing, and an
/// account with no type or mapping goes by its root. The totals add up to the
/// change in cash; 121 periods are refused, and so is a period that ends
/// before it starts.
///
/// Bug-catch: WU-R209 (`cashFlowStatements` without the bank mappings),
/// WU-R210 (without the limit), WU-R212 (an inverted period answered).
#[tokio::test]
async fn each_account_is_sorted_as_the_ui_and_the_bank_say() {
    let fixture = mapped(false).await;
    let schema = &fixture.schema;
    open(schema, "Income:Sales", Some("income")).await;
    open(schema, "Assets:Receivable", None).await;
    open(schema, "Assets:Gear", Some("fixed-asset")).await;
    open(schema, "Assets:Savings", Some("other-current-asset")).await;
    open(schema, "Liabilities:Loan", Some("long-term-liability")).await;
    let body = operator(
        schema,
        r#"mutation { updateAccount(name: "Assets:Savings", metadata: [{ key: "ui-cash-flow", value: "cash" }]) }"#,
    )
    .await;
    assert_eq!(body["data"]["updateAccount"], true, "{body}");

    append(schema, "Assets:Bank:Checking", "Income:Sales", "1000").await;
    append(schema, "Assets:Receivable", "Income:Sales", "50").await;
    append(schema, "Assets:Gear", "Assets:Bank:Checking", "400").await;
    append(schema, "Assets:Savings", "Assets:Bank:Checking", "100").await;
    append(schema, "Assets:Bank:Checking", "Liabilities:Loan", "500").await;

    let query = r#"{ cashFlowStatements(periods: [{ from: "2026-02-01", to: "2026-02-28" }]) {
        from to exact netIncome { number }
        operating { account } operatingTotal { number }
        investing { account } investingTotal { number }
        financing { account } financingTotal { number }
        cash { account } netChange { number } cashAtStart { number } cashAtEnd { number } } }"#;
    let body = run(schema, Role::Read, query).await;
    assert!(body["errors"].is_null(), "{body}");
    let statement = &body["data"]["cashFlowStatements"][0];
    assert_eq!(
        accounts(&statement["cash"]),
        ["Assets:Bank:Checking", "Assets:Savings"],
        "{body}"
    );
    assert_eq!(accounts(&statement["operating"]), ["Assets:Receivable"]);
    assert_eq!(accounts(&statement["investing"]), ["Assets:Gear"]);
    assert_eq!(accounts(&statement["financing"]), ["Liabilities:Loan"]);
    assert_eq!(statement["netIncome"][0]["number"], "1050");
    assert_eq!(statement["operatingTotal"][0]["number"], "1000");
    assert_eq!(statement["investingTotal"][0]["number"], "-400");
    assert_eq!(statement["financingTotal"][0]["number"], "500");
    assert_eq!(statement["netChange"][0]["number"], "1100");
    assert_eq!(
        statement["cashAtStart"],
        serde_json::json!([]),
        "no cash before February"
    );
    assert_eq!(statement["cashAtEnd"][0]["number"], "1100");
    assert_eq!(statement["exact"], true);

    let periods: Vec<String> = (0..121)
        .map(|_| r#"{ from: "2026-02-01", to: "2026-02-28" }"#.to_owned())
        .collect();
    let body = run(
        schema,
        Role::Read,
        &format!(
            "{{ cashFlowStatements(periods: [{}]) {{ from }} }}",
            periods.join(", ")
        ),
    )
    .await;
    assert_eq!(code(&body), Some("TOO_MANY_PERIODS"), "{body}");

    let body = run(
        schema,
        Role::Read,
        r#"{ cashFlowStatements(periods: [{ from: "2026-02-01", to: "2026-02-28" }, { from: "2026-03-01", to: "2026-02-28" }]) { from } }"#,
    )
    .await;
    assert_eq!(code(&body), Some("INVALID_PERIOD"), "{body}");
}
