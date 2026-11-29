//! Entries with metadata and entries by link, as a UI calls them
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 4).

use serde_json::{json, Value};

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

const OPEN: &str = "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
const APPEND: &str = "mutation($input: TransactionInput!) { appendTransaction(input: $input) \
    { txid alreadyExisted metadata { key value } postings { account metadata { key value } } } }";
const JOURNAL: &str = "query($link: String, $account: String, $from: Date, $to: Date, \
    $limit: Int!, $offset: Int!) { journal(link: $link, account: $account, from: $from, \
    to: $to, limit: $limit, offset: $offset) \
    { narration links metadata { key value } postings { account metadata { key value } } } }";

fn entries(pairs: &[(&str, &str)]) -> Value {
    pairs
        .iter()
        .map(|(key, value)| json!({ "key": key, "value": value }))
        .collect()
}

fn code(body: &Value) -> Option<&str> {
    body["errors"][0]["extensions"]["code"].as_str()
}

async fn send(node: &TestNode, query: &str, variables: Value) -> Value {
    node.post(OPERATOR, json!({ "query": query, "variables": variables }))
        .await
        .1
}

async fn open(node: &TestNode, accounts: &[&str]) {
    for account in accounts {
        let body = send(node, OPEN, json!({ "name": account })).await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }
}

/// An entry of `amount` from `Assets:Bank` to `to`, with `metadata` on the
/// entry and `line` on its first posting, `links` and `narration`.
fn entry(
    narration: &str,
    to: &str,
    links: &[&str],
    metadata: &[(&str, &str)],
    line: &[(&str, &str)],
) -> Value {
    json!({
        "date": "2026-02-01",
        "narration": narration,
        "links": links,
        "metadata": entries(metadata),
        "postings": [
            { "account": to, "amount": { "number": "25.00", "currency": "USD" },
              "metadata": entries(line) },
            { "account": "Assets:Bank", "amount": { "number": "-25.00", "currency": "USD" } },
        ],
    })
}

async fn journal(node: &TestNode, variables: Value) -> Vec<Value> {
    let body = send(node, JOURNAL, variables).await;
    body["data"]["journal"]
        .as_array()
        .unwrap_or_else(|| panic!("journal: {body}"))
        .clone()
}

/// 011 unit 4, as the UI calls it: an entry and its lines carry their own
/// `ui-` keys, in `appendTransaction`'s answer and in `journal`, sorted; two
/// entries alike but for their `ui-id` are two; a retry with the same
/// `ui-id` is `alreadyExisted`; a key that is not `ui-`, or an empty value,
/// on the entry or a line, is `INVALID_INPUT` and nothing is written.
///
/// Bug-catch: WU-R61 (`appendTransaction` dropping the entry's metadata),
/// WU-R62 (a line's dropped), WU-R63 (`Transaction.metadata` not shown).
#[tokio::test]
async fn the_ui_writes_entries_and_lines_with_their_own_metadata() {
    let node = node(true, None);
    open(&node, &["Assets:Bank", "Expenses:Supplies"]).await;
    let tile = |identifier: &str| {
        entry(
            "Tile",
            "Expenses:Supplies",
            &[],
            &[("ui-type", "EXPENSE"), ("ui-id", identifier)],
            &[("ui-product", "P-104")],
        )
    };
    let body = send(&node, APPEND, json!({ "input": tile("9b1d") })).await;
    let appended = &body["data"]["appendTransaction"];
    assert_eq!(appended["alreadyExisted"], false, "{body}");
    assert_eq!(
        appended["metadata"],
        entries(&[("ui-id", "9b1d"), ("ui-type", "EXPENSE")])
    );
    assert_eq!(
        appended["postings"][0]["metadata"],
        entries(&[("ui-product", "P-104")])
    );
    assert_eq!(appended["postings"][1]["metadata"], json!([]));

    let body = send(&node, APPEND, json!({ "input": tile("4f0a") })).await;
    assert_eq!(
        body["data"]["appendTransaction"]["alreadyExisted"], false,
        "a look-alike with its own ui-id is a second entry: {body}"
    );
    let body = send(&node, APPEND, json!({ "input": tile("9b1d") })).await;
    assert_eq!(
        body["data"]["appendTransaction"]["alreadyExisted"], true,
        "a retry with the same ui-id is the same entry: {body}"
    );

    let written = journal(&node, json!({ "limit": 100, "offset": 0 })).await;
    assert_eq!(written.len(), 2, "{written:?}");
    assert_eq!(
        written[0]["postings"][0]["metadata"],
        entries(&[("ui-product", "P-104")])
    );
    assert_eq!(
        written[0]["metadata"][1],
        json!({ "key": "ui-type", "value": "EXPENSE" })
    );

    for refused in [
        entry("Bad", "Expenses:Supplies", &[], &[("note", "x")], &[]),
        entry("Bad", "Expenses:Supplies", &[], &[], &[("ui-product", "")]),
    ] {
        let body = send(&node, APPEND, json!({ "input": refused })).await;
        assert_eq!(code(&body), Some("INVALID_INPUT"), "{body}");
    }
    assert_eq!(
        journal(&node, json!({ "limit": 100, "offset": 0 }))
            .await
            .len(),
        2,
        "no refusal wrote anything"
    );
}

/// 011 unit 4: `journal(link:)` gives the entries carrying that link, with
/// or without its `^`, alone or with an account, paged after the filter.
///
/// Bug-catch: WU-R64 (the link filter ignored), WU-R65 (a link given with its
/// `^` matching nothing).
#[tokio::test]
async fn journal_gives_the_entries_carrying_a_link() {
    let node = node(true, None);
    open(&node, &["Assets:Bank", "Assets:Receivable", "Income:Sales"]).await;
    for (narration, to, links) in [
        ("Invoice 1", "Assets:Receivable", vec!["inv-1"]),
        ("Invoice 2", "Assets:Receivable", vec!["inv-2"]),
        ("Payment 1", "Income:Sales", vec!["inv-1", "deposit-7"]),
        ("Unlinked", "Income:Sales", vec![]),
    ] {
        let body = send(
            &node,
            APPEND,
            json!({ "input": entry(narration, to, &links, &[], &[]) }),
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");
    }
    let narrations = |rows: Vec<Value>| -> Vec<String> {
        rows.iter()
            .map(|row| row["narration"].as_str().expect("narration").to_owned())
            .collect()
    };
    for link in ["inv-1", "^inv-1"] {
        assert_eq!(
            narrations(journal(&node, json!({ "link": link, "limit": 100, "offset": 0 })).await),
            ["Invoice 1", "Payment 1"],
            "{link}"
        );
    }
    assert_eq!(
        narrations(
            journal(
                &node,
                json!({ "link": "inv-1", "account": "Income:Sales", "limit": 100, "offset": 0 })
            )
            .await
        ),
        ["Payment 1"]
    );
    for (from, to, expected) in [
        ("2026-01-01", "2026-02-28", vec!["Invoice 1", "Payment 1"]),
        ("2026-03-01", "2026-12-31", vec![]),
    ] {
        assert_eq!(
            narrations(
                journal(
                    &node,
                    json!({ "link": "inv-1", "from": from, "to": to, "limit": 100, "offset": 0 })
                )
                .await
            ),
            expected,
            "with dates {from} to {to}"
        );
    }
    assert_eq!(
        narrations(journal(&node, json!({ "link": "inv-1", "limit": 1, "offset": 1 })).await),
        ["Payment 1"],
        "paged after the filter"
    );
    assert!(
        journal(&node, json!({ "link": "inv-9", "limit": 100, "offset": 0 }))
            .await
            .is_empty()
    );
}
