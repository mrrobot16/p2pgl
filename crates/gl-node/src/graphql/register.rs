//! An account's register (`docs/build-log/011-web-ui-on-gl-node`, unit 6):
//! its lines with the account's balance just after each, the order every
//! node shares, filtered by date and metadata, newest first by default.

use std::collections::BTreeSet;

use async_graphql::{Context, Result};
use ledger::read_model::RegisterLine;

use super::query::{
    amounts_to_graphql, clamp_journal_limit, clamp_journal_offset, out_of_range_error,
    shown_metadata,
};
use super::scalars::{DateScalar, DecimalScalar, TransactionIdentifier};
use super::types::{Amount, MetadataMatch, RegisterPage, RegisterRow};
use super::SharedLedger;

/// The node's own (envelope) keys, which a filter never matches.
const ENVELOPE_KEY_PREFIX: &str = "openledger-";

/// Whether `line` carries every one of `matches`: a line's own value for a
/// key decides; a line without the key takes the entry's. The node's own
/// keys never match.
fn carries(line: &RegisterLine<'_>, matches: &[MetadataMatch]) -> bool {
    let posting = &line.transaction.postings[line.posting_index];
    matches.iter().all(|wanted| {
        if wanted.key.starts_with(ENVELOPE_KEY_PREFIX) {
            return false;
        }
        posting
            .metadata
            .get(&wanted.key)
            .or_else(|| line.transaction.metadata.get(&wanted.key))
            .is_some_and(|value| *value == wanted.value)
    })
}

/// `line` as the API shows a register row.
fn row(account: &str, line: &RegisterLine<'_>) -> RegisterRow {
    let transaction = line.transaction;
    let posting = &transaction.postings[line.posting_index];
    let entry = transaction
        .metadata
        .get("ui-id")
        .map_or(line.transaction_identifier, String::as_str);
    let other_accounts: BTreeSet<&str> = transaction
        .postings
        .iter()
        .map(|other| other.account.as_str())
        .filter(|other| *other != account)
        .collect();
    // Every line the read model lists has an amount (I2 resolves an elided
    // one before indexing); the fallback below is never reached.
    let amount = posting.amount.as_ref();
    RegisterRow {
        identifier: format!("{entry}:{}", line.posting_index),
        transaction_identifier: TransactionIdentifier(line.transaction_identifier.to_owned()),
        date: DateScalar(transaction.date),
        flag: match transaction.flag {
            ledger::model::Flag::Complete => "*".to_owned(),
            ledger::model::Flag::Incomplete => "!".to_owned(),
        },
        payee: transaction.payee.clone(),
        narration: transaction.narration.clone(),
        amount: Amount {
            number: DecimalScalar(
                amount.map_or(rust_decimal::Decimal::ZERO, |amount| amount.number),
            ),
            currency: amount
                .map(|amount| amount.currency.clone())
                .unwrap_or_default(),
        },
        balance: amounts_to_graphql(&line.balance),
        exact: line.exact,
        other_accounts: other_accounts.into_iter().map(str::to_owned).collect(),
        entry_metadata: shown_metadata(&transaction.metadata),
        line_metadata: shown_metadata(&posting.metadata),
    }
}

/// `register`: `account`'s lines, oldest first or newest first, from `from`
/// to `to`, carrying every one of `matches`, paged after the filters.
#[allow(clippy::too_many_arguments)]
pub(super) async fn register(
    context: &Context<'_>,
    account: String,
    from: Option<DateScalar>,
    to: Option<DateScalar>,
    matches: Vec<MetadataMatch>,
    oldest_first: bool,
    limit: i32,
    offset: i32,
) -> Result<Vec<RegisterRow>> {
    Ok(register_page(
        context,
        account,
        from,
        to,
        matches,
        oldest_first,
        limit,
        offset,
    )
    .await?
    .rows)
}

/// `register`'s page and how many rows its filters match (011 unit 13),
/// from one read of the books.
#[allow(clippy::too_many_arguments)]
pub(super) async fn register_page(
    context: &Context<'_>,
    account: String,
    from: Option<DateScalar>,
    to: Option<DateScalar>,
    matches: Vec<MetadataMatch>,
    oldest_first: bool,
    limit: i32,
    offset: i32,
) -> Result<RegisterPage> {
    let Ok(ledger) = context.data::<SharedLedger>() else {
        return Ok(RegisterPage {
            rows: Vec::new(),
            total: 0,
        });
    };
    let service = ledger.read().await;
    let lines = service
        .read_model()
        .try_register_lines(&account)
        .map_err(|error| out_of_range_error("register", error))?;
    let kept: Vec<&RegisterLine<'_>> = lines
        .iter()
        .filter(|line| {
            let date = line.transaction.date;
            from.as_ref().is_none_or(|from| date >= from.0)
                && to.as_ref().is_none_or(|to| date <= to.0)
                && carries(line, &matches)
        })
        .collect();
    let total = i32::try_from(kept.len()).unwrap_or(i32::MAX);
    let page = |rows: Box<dyn Iterator<Item = &&RegisterLine<'_>> + '_>| -> Vec<RegisterRow> {
        rows.skip(clamp_journal_offset(offset))
            .take(clamp_journal_limit(limit))
            .map(|line| row(&account, line))
            .collect()
    };
    let rows = if oldest_first {
        page(Box::new(kept.iter()))
    } else {
        page(Box::new(kept.iter().rev()))
    };
    Ok(RegisterPage { rows, total })
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

    const OPEN: &str =
        "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }";
    const APPEND: &str =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    const REGISTER: &str = "query($account: String!, $from: Date, $to: Date, \
        $where: [MetadataMatch!]!, $oldestFirst: Boolean!, $limit: Int!, $offset: Int!) \
        { register(account: $account, from: $from, to: $to, where: $where, \
        oldestFirst: $oldestFirst, limit: $limit, offset: $offset) \
        { id txid date narration amount { number currency } balance { number currency } \
        exact otherAccounts lineMetadata { key value } } }";

    async fn send(node: &TestNode, query: &str, variables: Value) -> Value {
        node.post(OPERATOR, json!({ "query": query, "variables": variables }))
            .await
            .1
    }

    fn entries(pairs: &[(&str, &str)]) -> Value {
        pairs
            .iter()
            .map(|(key, value)| json!({ "key": key, "value": value }))
            .collect()
    }

    /// An entry on `date` moving `amount` of `currency` into `Assets:Bank`
    /// from `other`, with metadata on the entry and on the bank's line.
    #[allow(clippy::too_many_arguments)]
    async fn append(
        node: &TestNode,
        date: &str,
        narration: &str,
        amount: &str,
        currency: &str,
        other: &str,
        entry: &[(&str, &str)],
        bank_line: &[(&str, &str)],
    ) -> String {
        let negated = amount
            .strip_prefix('-')
            .map_or_else(|| format!("-{amount}"), str::to_owned);
        let body = send(
            node,
            APPEND,
            json!({ "input": {
                "date": date, "narration": narration, "metadata": entries(entry),
                "postings": [
                    { "account": "Assets:Bank", "amount": { "number": amount, "currency": currency },
                      "metadata": entries(bank_line) },
                    { "account": other, "amount": { "number": negated, "currency": currency } },
                ],
            } }),
        )
        .await;
        body["data"]["appendTransaction"]["txid"]
            .as_str()
            .unwrap_or_else(|| panic!("appended: {body}"))
            .to_owned()
    }

    async fn rows(node: &TestNode, variables: Value) -> Vec<Value> {
        let mut variables = variables;
        let defaults = json!({ "account": "Assets:Bank", "where": [], "oldestFirst": false,
            "limit": 100, "offset": 0 });
        for (key, value) in defaults.as_object().expect("defaults") {
            variables
                .as_object_mut()
                .expect("variables")
                .entry(key.clone())
                .or_insert(value.clone());
        }
        let body = send(node, REGISTER, variables).await;
        body["data"]["register"]
            .as_array()
            .unwrap_or_else(|| panic!("register: {body}"))
            .clone()
    }

    fn narrations(rows: &[Value]) -> Vec<&str> {
        rows.iter()
            .map(|row| row["narration"].as_str().expect("narration"))
            .collect()
    }

    fn balances(rows: &[Value]) -> Vec<&str> {
        rows.iter()
            .map(|row| row["balance"][0]["number"].as_str().expect("balance"))
            .collect()
    }

    async fn books(node: &TestNode) -> Vec<String> {
        for account in ["Assets:Bank", "Expenses:Supplies", "Income:Sales"] {
            let body = send(node, OPEN, json!({ "name": account })).await;
            assert_eq!(body["data"]["openAccount"], true, "{body}");
        }
        vec![
            append(
                node,
                "2026-01-05",
                "Sale",
                "100.00",
                "USD",
                "Income:Sales",
                &[("ui-id", "S1")],
                &[],
            )
            .await,
            append(
                node,
                "2026-01-10",
                "Tile",
                "-25.00",
                "USD",
                "Expenses:Supplies",
                &[("ui-dim-project", "P-104")],
                &[],
            )
            .await,
            append(
                node,
                "2026-01-15",
                "Grout",
                "-10.00",
                "USD",
                "Expenses:Supplies",
                &[("ui-dim-project", "P-104")],
                &[("ui-dim-project", "P-105")],
            )
            .await,
            append(
                node,
                "2026-01-20",
                "Second sale",
                "40.00",
                "USD",
                "Income:Sales",
                &[],
                &[],
            )
            .await,
        ]
    }

    /// 011 unit 6, as the UI calls it: the register lists the account's lines
    /// newest first, each with the account's balance just after it; the
    /// balance stays the account's under `from`/`to` and under a dimension
    /// filter, where a line's own key overrides the entry's; `oldestFirst`
    /// turns it around; pages follow the filters; a row's id is the entry's
    /// `ui-id` or txid and the line's place; the other accounts are listed.
    ///
    /// Bug-catch: WU-R78 (oldest first by default), WU-R79 (the entry's key
    /// overriding a line's), WU-R80 (the row id ignoring `ui-id`).
    #[tokio::test]
    async fn the_register_shows_each_line_with_the_accounts_balance() {
        let node = node(true, None);
        let transaction_identifiers = books(&node).await;

        let all = rows(&node, json!({})).await;
        assert_eq!(narrations(&all), ["Second sale", "Grout", "Tile", "Sale"]);
        assert_eq!(balances(&all), ["105.00", "65.00", "75.00", "100.00"]);
        assert_eq!(all[3]["id"], "S1:0", "the entry's ui-id");
        assert_eq!(
            all[2]["id"],
            format!("{}:0", transaction_identifiers[1]),
            "its txid without one"
        );
        assert_eq!(all[0]["otherAccounts"], json!(["Income:Sales"]));
        assert_eq!(all[0]["exact"], true);

        let oldest = rows(&node, json!({ "oldestFirst": true })).await;
        assert_eq!(
            narrations(&oldest),
            ["Sale", "Tile", "Grout", "Second sale"]
        );

        let dated = rows(&node, json!({ "from": "2026-01-10", "to": "2026-01-15" })).await;
        assert_eq!(narrations(&dated), ["Grout", "Tile"]);
        assert_eq!(
            balances(&dated),
            ["65.00", "75.00"],
            "the balance from the start"
        );

        let project =
            |value: &str| json!({ "where": [{ "key": "ui-dim-project", "value": value }] });
        let p104 = rows(&node, project("P-104")).await;
        assert_eq!(
            narrations(&p104),
            ["Tile"],
            "the line's own P-105 overrides the entry's"
        );
        assert_eq!(
            balances(&p104),
            ["75.00"],
            "the account's balance, not the filter's"
        );
        assert_eq!(narrations(&rows(&node, project("P-105")).await), ["Grout"]);

        let page = rows(&node, json!({ "limit": 2, "offset": 1 })).await;
        assert_eq!(narrations(&page), ["Grout", "Tile"]);
    }

    /// 011 unit 6: the register's order is the one every node shares, not
    /// the order entries reached this node: an entry dated before the others
    /// but appended last sorts first and moves every later balance. Two
    /// currencies keep a balance each; the node's own keys never match a
    /// filter; an account with no line lists nothing.
    ///
    /// Bug-catch: WU-R81 (rows in arrival order), WU-R82 (a filter matching
    /// the node's own keys).
    #[tokio::test]
    async fn the_register_sorts_late_arrivals_and_keeps_each_currency() {
        let node = node(true, None);
        books(&node).await;
        append(
            &node,
            "2026-01-01",
            "Opening",
            "1000.00",
            "USD",
            "Income:Sales",
            &[],
            &[],
        )
        .await;
        append(
            &node,
            "2026-01-25",
            "Euros",
            "5.00",
            "EUR",
            "Income:Sales",
            &[],
            &[],
        )
        .await;

        let oldest = rows(&node, json!({ "oldestFirst": true })).await;
        assert_eq!(
            narrations(&oldest),
            ["Opening", "Sale", "Tile", "Grout", "Second sale", "Euros"]
        );
        assert_eq!(
            oldest[0]["balance"],
            json!([{ "number": "1000.00", "currency": "USD" }])
        );
        assert_eq!(
            oldest[4]["balance"][0]["number"], "1105.00",
            "moved by the late entry"
        );
        assert_eq!(
            oldest[5]["balance"],
            json!([
                { "number": "5.00", "currency": "EUR" },
                { "number": "1105.00", "currency": "USD" },
            ])
        );

        let journal = send(&node, "{ journal(limit: 1) { author } }", json!({})).await;
        let author = journal["data"]["journal"][0]["author"]
            .as_str()
            .expect("an author")
            .to_owned();
        assert!(!author.is_empty());
        let own = rows(
            &node,
            json!({ "where": [{ "key": "openledger-author", "value": author }] }),
        )
        .await;
        assert!(own.is_empty(), "the node's own keys never match: {own:?}");
        assert!(rows(&node, json!({ "account": "Assets:Nowhere" }))
            .await
            .is_empty());
    }

    /// 011 unit 13 (the UI's api-gaps item 13): `registerPage` gives the
    /// register's page and how many rows its filters match — dates, a
    /// dimension, both orders — whatever the page, past its end too, with
    /// the rows `register` gives for the same arguments.
    ///
    /// Bug-catch: WU-R121 (the total counted after the paging).
    #[tokio::test]
    async fn the_register_page_carries_the_filters_total() {
        const PAGE: &str = "query($account: String!, $from: Date, $where: [MetadataMatch!]!, \
            $oldestFirst: Boolean!, $limit: Int!, $offset: Int!) { registerPage(account: \
            $account, from: $from, where: $where, oldestFirst: $oldestFirst, limit: $limit, \
            offset: $offset) { total rows { narration balance { number } } } }";
        let node = node(true, None);
        books(&node).await;
        let page = |variables: Value| {
            let node = &node;
            async move {
                let mut variables = variables;
                let defaults = json!({ "account": "Assets:Bank", "where": [],
                    "oldestFirst": false, "limit": 100, "offset": 0 });
                for (key, value) in defaults.as_object().expect("defaults") {
                    variables
                        .as_object_mut()
                        .expect("variables")
                        .entry(key.clone())
                        .or_insert(value.clone());
                }
                let body = send(node, PAGE, variables).await;
                let page = body["data"]["registerPage"].clone();
                assert!(page["rows"].is_array(), "registerPage: {body}");
                page
            }
        };
        let page_narrations = |page: &Value| -> Vec<String> {
            page["rows"]
                .as_array()
                .expect("rows")
                .iter()
                .map(|row| row["narration"].as_str().expect("narration").to_owned())
                .collect()
        };

        let first = page(json!({ "limit": 2 })).await;
        assert_eq!(page_narrations(&first), ["Second sale", "Grout"]);
        assert_eq!(first["total"], 4, "every row, not the page's two");
        let oldest = page(json!({ "oldestFirst": true, "limit": 1, "offset": 1 })).await;
        assert_eq!(page_narrations(&oldest), ["Tile"]);
        assert_eq!(oldest["total"], 4);
        let since = page(json!({ "from": "2026-01-10", "limit": 1 })).await;
        assert_eq!(since["total"], 3, "Tile, Grout and the second sale");
        let project = page(
            json!({ "where": [{ "key": "ui-dim-project", "value": "P-104" }],
            "offset": 5 }),
        )
        .await;
        assert_eq!(
            page_narrations(&project),
            Vec::<String>::new(),
            "past the end"
        );
        assert_eq!(project["total"], 1, "the filter's one row");
        assert_eq!(
            page_narrations(&page(json!({})).await),
            narrations(&rows(&node, json!({})).await),
            "the rows register gives"
        );
    }
}
