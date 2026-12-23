//! An account's register (`docs/build-log/011-web-ui-on-gl-node`, unit 6):
//! its lines with the account's balance just after each, the order every
//! node shares, filtered by date and metadata, newest first by default.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use async_graphql::{Context, ErrorExtensions, Result};
use ledger::cleared_record::LineStatus;
use ledger::read_model::RegisterLine;

use super::query::{
    amounts_to_graphql, clamp_journal_limit, clamp_journal_offset, out_of_range_error,
    shown_metadata,
};
use super::scalars::{DateScalar, DecimalScalar, TransactionIdentifier};
use super::types::{Amount, ClearedStatus, MetadataMatch, Posting, RegisterPage, RegisterRow};
use super::SharedLedger;

/// The node's own (envelope) keys, which a filter never matches and a report
/// is never grouped by.
pub(super) const ENVELOPE_KEY_PREFIX: &str = "openledger-";

/// `RegisterRow.otherLines`, as a request names it.
const OTHER_LINES: &str = "otherLines";

/// The most other lines the rows of one page come to. An entry with many
/// lines on one account has a row for each, every one with all the entry's
/// other lines, so without a limit a page could answer hundreds of times
/// what the books hold, at a weight that counts rows. A page of 100 rows
/// always fits: an entry has at most 1,000 lines.
const MAXIMUM_OTHER_LINES: usize = 100_000;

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

/// The lines of `transaction` on accounts other than `account`, in the
/// entry's order, each as `Transaction.postings` shows it.
fn other_lines(
    account: &str,
    transaction: &ledger::model::Transaction,
    cleared: &[LineStatus],
) -> Vec<Posting> {
    // Each line that is a bank's is marked, and each that is cleared, as
    // `Transaction.postings` has it.
    let shown = super::query::postings_to_graphql(transaction, cleared);
    let lines = transaction.postings.iter().zip(shown);
    let others = lines.filter(|(other, _)| other.account != account);
    others.map(|(_, shown)| shown).collect()
}

/// Whether `line` is a bank's line of its entry (018), by the books' one
/// rule.
fn is_bank_line(line: &RegisterLine<'_>) -> bool {
    let lines = ledger::corrections::bank_lines(line.transaction);
    lines.iter().any(|bank| bank.place == line.posting_index)
}

/// Which lines of the entries a register reads are cleared (019) or
/// reconciled (020), by the books' one rule, worked out once for an entry however many of its lines
/// are on the account: a register lists an entry's lines one after another,
/// so the last entry asked for is the one kept.
struct ClearedLines<'a> {
    read_model: &'a ledger::read_model::ReadModel,
    last: RefCell<Option<OfEntry<'a>>>,
}

/// An entry's txid, and what each of its lines is.
type OfEntry<'a> = (&'a str, Rc<[LineStatus]>);

impl<'a> ClearedLines<'a> {
    fn new(read_model: &'a ledger::read_model::ReadModel) -> Self {
        let last = RefCell::new(None);
        Self { read_model, last }
    }

    /// What each line of `line`'s entry is.
    fn of_entry(&self, line: &RegisterLine<'a>) -> Rc<[LineStatus]> {
        let mut last = self.last.borrow_mut();
        if let Some((_, cleared)) = last
            .as_ref()
            .filter(|(entry, _)| *entry == line.transaction_identifier)
        {
            return Rc::clone(cleared);
        }
        let cleared: Rc<[LineStatus]> = self
            .read_model
            .cleared_lines(line.transaction_identifier)
            .into();
        *last = Some((line.transaction_identifier, Rc::clone(&cleared)));
        cleared
    }

    /// What `line` is: cleared, reconciled, or neither.
    fn status(&self, line: &RegisterLine<'a>) -> ClearedStatus {
        let lines = self.of_entry(line);
        let status = lines.get(line.posting_index).copied();
        ClearedStatus::of(status.unwrap_or(LineStatus::NotCleared))
    }

    /// Whether `line` is one of `wanted`, the statuses a register was asked
    /// for (019 unit 2). None, or an empty list, asks for every line, and
    /// reads no line's status.
    fn is_wanted(&self, line: &RegisterLine<'a>, wanted: Option<&[ClearedStatus]>) -> bool {
        let Some(wanted) = wanted.filter(|wanted| !wanted.is_empty()) else {
            return true;
        };
        wanted.contains(&self.status(line))
    }
}

/// `line` as the API shows a register row; its entry's other lines too with
/// `with_other_lines`, which a request that doesn't select them leaves off.
/// `cleared_lines` says which lines are cleared, of the books the line is
/// from.
fn row<'a>(
    cleared_lines: &ClearedLines<'a>,
    account: &str,
    line: &RegisterLine<'a>,
    with_other_lines: bool,
) -> RegisterRow {
    let cleared = cleared_lines.of_entry(line);
    let transaction = line.transaction;
    let posting = &transaction.postings[line.posting_index];
    let entry = transaction
        .metadata
        .get("ui-id")
        .map_or(line.entry_identifier, String::as_str);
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
        account: account.to_owned(),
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
        period_balance: amounts_to_graphql(&line.period_balance),
        exact: line.exact,
        other_accounts: other_accounts.into_iter().map(str::to_owned).collect(),
        other_lines: if with_other_lines {
            other_lines(account, transaction, &cleared)
        } else {
            Vec::new()
        },
        line: line.posting_index,
        bank_line: is_bank_line(line),
        cleared: cleared_lines.status(line),
        entry_metadata: shown_metadata(&transaction.metadata),
        line_metadata: shown_metadata(&posting.metadata),
        voided: ledger::corrections::is_voided(transaction),
        links: transaction.links.clone(),
    }
}

/// `register`: `account`'s lines — with `subaccounts`, also those of every
/// account under it — oldest first or newest first, from `from` to `to`,
/// carrying every one of `matches`, paged after the filters.
#[allow(clippy::too_many_arguments)]
pub(super) async fn register(
    context: &Context<'_>,
    account: String,
    subaccounts: bool,
    from: Option<DateScalar>,
    to: Option<DateScalar>,
    matches: Vec<MetadataMatch>,
    cleared: Option<Vec<ClearedStatus>>,
    oldest_first: bool,
    limit: i32,
    offset: i32,
) -> Result<Vec<RegisterRow>> {
    Ok(register_page(
        context,
        account,
        subaccounts,
        from,
        to,
        matches,
        cleared,
        oldest_first,
        limit,
        offset,
    )
    .await?
    .rows)
}

/// `register`'s page and how many rows its filters match (011 unit 13),
/// from one read of the books. With `subaccounts` (unit 6b), the rows of
/// `account` and of every account under it, grouped by account in tree
/// order, each account's in the shared order; the filters, the paging and
/// the total run over them all.
#[allow(clippy::too_many_arguments)]
pub(super) async fn register_page(
    context: &Context<'_>,
    account: String,
    subaccounts: bool,
    from: Option<DateScalar>,
    to: Option<DateScalar>,
    matches: Vec<MetadataMatch>,
    cleared: Option<Vec<ClearedStatus>>,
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
    let read_model = service.read_model();
    let accounts = if subaccounts {
        read_model.accounts_with_lines_under(&account)
    } else {
        vec![account.as_str()]
    };
    let mut lines_by_account = Vec::with_capacity(accounts.len());
    for name in accounts {
        let lines = read_model
            .try_register_lines_from(name, from.as_ref().map(|from| from.0))
            .map_err(|error| out_of_range_error("register", error))?;
        lines_by_account.push((name, lines));
    }
    let cleared_lines = ClearedLines::new(read_model);
    let kept: Vec<(&str, &RegisterLine<'_>)> = lines_by_account
        .iter()
        .flat_map(|(name, lines)| {
            let mut group: Vec<(&str, &RegisterLine<'_>)> = lines
                .iter()
                .filter(|line| {
                    let date = line.transaction.date;
                    from.as_ref().is_none_or(|from| date >= from.0)
                        && to.as_ref().is_none_or(|to| date <= to.0)
                        && carries(line, &matches)
                        && cleared_lines.is_wanted(line, cleared.as_deref())
                })
                .map(|line| (*name, line))
                .collect();
            if !oldest_first {
                group.reverse();
            }
            group
        })
        .collect();
    let total = i32::try_from(kept.len()).unwrap_or(i32::MAX);
    // A row's other lines are copied only for a request that selects them:
    // on `register`'s rows, or on `registerPage`'s under `rows`.
    let selected = context.look_ahead();
    let with_other_lines =
        selected.field(OTHER_LINES).exists() || selected.field("rows").field(OTHER_LINES).exists();
    let page = kept
        .iter()
        .skip(clamp_journal_offset(offset))
        .take(clamp_journal_limit(limit));
    let page: Vec<&(&str, &RegisterLine<'_>)> = page.collect();
    if with_other_lines {
        let others = |(name, line): &&(&str, &RegisterLine<'_>)| {
            let lines = line.transaction.postings.iter();
            lines.filter(|other| other.account != *name).count()
        };
        if page.iter().map(others).sum::<usize>() > MAXIMUM_OTHER_LINES {
            let message = format!(
                "this page's rows have more than {MAXIMUM_OTHER_LINES} other lines in all; \
                 ask for fewer rows"
            );
            return Err(async_graphql::Error::new(message)
                .extend_with(|_, extension| extension.set("code", "TOO_MANY_LINES")));
        }
    }
    let rows = page
        .into_iter()
        .map(|(name, line)| row(&cleared_lines, name, line, with_other_lines))
        .collect();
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

    /// 011 unit 6b (the UI's step 16, P&L Detail), as the report calls it:
    /// `registerPage(account, subaccounts: true)` gives the lines of the
    /// account and of every account under it — not of an account whose name
    /// merely starts the same — grouped by account in tree order (a
    /// sub-account before its parent's next sibling: `Paper:Recycled` before
    /// `Paper-Bulk`), each row with its account, that account's own balance
    /// and its other accounts; an entry with lines on two of them has a row
    /// in each; newest first within each account by default; the total
    /// across them all, a page crossing from one account to the next; `from`,
    /// `to` and `where` across them; a root with no lines of its own
    /// (`Expenses`), as the report asks; without `subaccounts`, the account
    /// alone, as before.
    ///
    /// Bug-catch: WU-R150 (`subaccounts` ignored), WU-R151 (a look-alike
    /// name taken for a sub-account), WU-R152 (the accounts in text order,
    /// not tree order), WU-R153 (newest first applied to the whole list, not
    /// within each account), WU-R154 (every row given the account asked for).
    #[tokio::test]
    async fn a_register_of_an_account_and_its_subaccounts() {
        const PAGE: &str = "query($account: String!, $subaccounts: Boolean!, $from: Date, \
            $to: Date, $where: [MetadataMatch!]!, $oldestFirst: Boolean!, $limit: Int!, \
            $offset: Int!) { registerPage(account: $account, subaccounts: $subaccounts, \
            from: $from, to: $to, where: $where, oldestFirst: $oldestFirst, limit: $limit, \
            offset: $offset) { total rows { account narration amount { number } \
            balance { number } otherAccounts } } }";
        let node = node(true, None);
        for account in [
            "Assets:Bank",
            "Expenses:Office",
            "Expenses:Office:Paper",
            "Expenses:Office:Paper:Recycled",
            "Expenses:Office:Paper-Bulk",
            "Expenses:OfficeRent",
        ] {
            let body = send(&node, OPEN, json!({ "name": account })).await;
            assert_eq!(body["data"]["openAccount"], true, "{body}");
        }
        for (date, narration, amount, other) in [
            ("2026-01-10", "Desk", "-100.00", "Expenses:Office"),
            ("2026-01-12", "Rent", "-900.00", "Expenses:OfficeRent"),
            ("2026-01-15", "Paper", "-20.00", "Expenses:Office:Paper"),
            ("2026-01-20", "Chairs", "-50.00", "Expenses:Office"),
            (
                "2026-01-25",
                "Recycled paper",
                "-5.00",
                "Expenses:Office:Paper:Recycled",
            ),
            (
                "2026-01-28",
                "Bulk paper",
                "-40.00",
                "Expenses:Office:Paper-Bulk",
            ),
        ] {
            append(&node, date, narration, amount, "USD", other, &[], &[]).await;
        }
        let usd = |number: &str| json!({ "number": number, "currency": "USD" });
        let body = send(
            &node,
            APPEND,
            json!({ "input": {
                "date": "2026-01-30", "narration": "Split",
                "metadata": entries(&[("ui-dim-project", "P1")]),
                "postings": [
                    { "account": "Expenses:Office", "amount": usd("7.00") },
                    { "account": "Expenses:Office:Paper", "amount": usd("3.00") },
                    { "account": "Assets:Bank", "amount": usd("-10.00") },
                ],
            } }),
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");

        let page = |variables: Value| {
            let node = &node;
            async move {
                let mut variables = variables;
                let defaults = json!({ "account": "Expenses:Office", "subaccounts": true,
                    "where": [], "oldestFirst": false,
                    "limit": 100, "offset": 0 });
                for (key, value) in defaults.as_object().expect("defaults") {
                    variables
                        .as_object_mut()
                        .expect("variables")
                        .entry(key.clone())
                        .or_insert(value.clone());
                }
                let body = send(node, PAGE, variables).await;
                let page = &body["data"]["registerPage"];
                let rows: Vec<(String, String, String)> = page["rows"]
                    .as_array()
                    .unwrap_or_else(|| panic!("registerPage: {body}"))
                    .iter()
                    .map(|row| {
                        (
                            row["account"].as_str().expect("account").to_owned(),
                            row["narration"].as_str().expect("narration").to_owned(),
                            row["balance"][0]["number"]
                                .as_str()
                                .expect("balance")
                                .to_owned(),
                        )
                    })
                    .collect();
                (rows, page["total"].as_i64().expect("total"), body)
            }
        };
        let row = |account: &str, narration: &str, balance: &str| {
            (account.to_owned(), narration.to_owned(), balance.to_owned())
        };
        let office = "Expenses:Office";
        let paper = "Expenses:Office:Paper";
        let recycled = "Expenses:Office:Paper:Recycled";
        let bulk = "Expenses:Office:Paper-Bulk";

        let (rows, total, body) = page(json!({ "oldestFirst": true })).await;
        assert_eq!(
            rows,
            [
                row(office, "Desk", "100.00"),
                row(office, "Chairs", "150.00"),
                row(office, "Split", "157.00"),
                row(paper, "Paper", "20.00"),
                row(paper, "Split", "23.00"),
                row(recycled, "Recycled paper", "5.00"),
                row(bulk, "Bulk paper", "40.00"),
            ],
            "by account in tree order, each with its own balance: {body}"
        );
        assert_eq!(total, 7);
        let split_rows = &body["data"]["registerPage"]["rows"];
        assert_eq!(
            split_rows[2]["otherAccounts"],
            json!(["Assets:Bank", "Expenses:Office:Paper"])
        );
        assert_eq!(
            split_rows[4]["otherAccounts"],
            json!(["Assets:Bank", "Expenses:Office"])
        );

        assert_eq!(
            page(json!({})).await.0,
            [
                row(office, "Split", "157.00"),
                row(office, "Chairs", "150.00"),
                row(office, "Desk", "100.00"),
                row(paper, "Split", "23.00"),
                row(paper, "Paper", "20.00"),
                row(recycled, "Recycled paper", "5.00"),
                row(bulk, "Bulk paper", "40.00"),
            ],
            "newest first within each account"
        );
        let (rows, total, _) = page(json!({ "oldestFirst": true, "limit": 2, "offset": 2 })).await;
        assert_eq!(
            (rows, total),
            (
                vec![row(office, "Split", "157.00"), row(paper, "Paper", "20.00")],
                7
            ),
            "a page from one account into the next"
        );
        let (rows, total, _) = page(json!({ "oldestFirst": true, "from": "2026-01-16" })).await;
        assert_eq!(
            (rows, total),
            (
                vec![
                    row(office, "Chairs", "150.00"),
                    row(office, "Split", "157.00"),
                    row(paper, "Split", "23.00"),
                    row(recycled, "Recycled paper", "5.00"),
                    row(bulk, "Bulk paper", "40.00"),
                ],
                5
            ),
            "from across them all, the balances whatever it"
        );
        let (rows, total, _) = page(json!({ "oldestFirst": true, "to": "2026-01-16" })).await;
        assert_eq!(
            (rows, total),
            (
                vec![row(office, "Desk", "100.00"), row(paper, "Paper", "20.00")],
                2
            ),
            "to across them all"
        );
        let (rows, total, _) = page(json!({ "account": "Expenses", "oldestFirst": true })).await;
        assert_eq!(
            (rows, total),
            (
                vec![
                    row(office, "Desk", "100.00"),
                    row(office, "Chairs", "150.00"),
                    row(office, "Split", "157.00"),
                    row(paper, "Paper", "20.00"),
                    row(paper, "Split", "23.00"),
                    row(recycled, "Recycled paper", "5.00"),
                    row(bulk, "Bulk paper", "40.00"),
                    row("Expenses:OfficeRent", "Rent", "900.00"),
                ],
                8
            ),
            "a root with no lines of its own, the report's call"
        );
        let (rows, total, _) = page(json!({ "oldestFirst": true,
            "where": [{ "key": "ui-dim-project", "value": "P1" }] }))
        .await;
        assert_eq!(
            (rows, total),
            (
                vec![row(office, "Split", "157.00"), row(paper, "Split", "23.00")],
                2
            )
        );
        let (rows, total, _) = page(json!({ "subaccounts": false, "oldestFirst": true })).await;
        assert_eq!(
            (rows, total),
            (
                vec![
                    row(office, "Desk", "100.00"),
                    row(office, "Chairs", "150.00"),
                    row(office, "Split", "157.00"),
                ],
                3
            ),
            "without subaccounts, the account alone"
        );
    }

    /// 011 unit 6c (the UI's step 16, P&L Detail), as the report calls it:
    /// `periodBalance` is the account's running sum from `from` — zero just
    /// before it, so the first row on or after `from` carries its own amount —
    /// per currency, sorted, a currency with no line since `from` not listed,
    /// while `balance` still counts from the first entry; the same oldest or newest first; `where` hides rows but not
    /// their amounts from the sum; without `from` the two are the same; with
    /// `subaccounts`, each account's own.
    ///
    /// Bug-catch: WU-R162 (the period sum counted from the first entry),
    /// WU-R163 (the period sum never told the start), WU-R164 (the period
    /// sum not shown: the balance in its place).
    #[tokio::test]
    async fn the_period_balance_starts_at_zero_on_from() {
        const PERIOD: &str = "query($account: String!, $subaccounts: Boolean!, $from: Date, \
            $where: [MetadataMatch!]!, $oldestFirst: Boolean!) { register(account: $account, \
            subaccounts: $subaccounts, from: $from, where: $where, oldestFirst: $oldestFirst) \
            { account narration balance { number currency } \
            periodBalance { number currency } exact } }";
        let node = node(true, None);
        for account in ["Assets:Bank", "Income:Sales", "Income:Fees"] {
            let body = send(&node, OPEN, json!({ "name": account })).await;
            assert_eq!(body["data"]["openAccount"], true, "{body}");
        }
        for (date, narration, amount, currency, other, project) in [
            (
                "2026-01-05",
                "Before",
                "100.00",
                "USD",
                "Income:Sales",
                "P1",
            ),
            (
                "2026-01-20",
                "Pound fee",
                "40.00",
                "GBP",
                "Income:Fees",
                "P1",
            ),
            (
                "2026-02-01",
                "On from",
                "30.00",
                "USD",
                "Income:Sales",
                "P1",
            ),
            (
                "2026-02-10",
                "Euro fee",
                "50.00",
                "EUR",
                "Income:Fees",
                "P1",
            ),
            (
                "2026-03-01",
                "Refund",
                "-20.00",
                "USD",
                "Income:Sales",
                "P2",
            ),
        ] {
            append(
                &node,
                date,
                narration,
                amount,
                currency,
                other,
                &[],
                &[("ui-dim-project", project)],
            )
            .await;
        }
        let rows = |variables: Value| {
            let node = &node;
            async move {
                let mut variables = variables;
                let defaults = json!({ "account": "Assets:Bank", "subaccounts": false,
                    "from": "2026-02-01", "where": [], "oldestFirst": true });
                for (key, value) in defaults.as_object().expect("defaults") {
                    variables
                        .as_object_mut()
                        .expect("variables")
                        .entry(key.clone())
                        .or_insert(value.clone());
                }
                let body = send(node, PERIOD, variables).await;
                body["data"]["register"]
                    .as_array()
                    .unwrap_or_else(|| panic!("register: {body}"))
                    .iter()
                    .map(|row| {
                        assert_eq!(row["exact"], true, "{row}");
                        let figures = |field: &str| -> Vec<String> {
                            row[field]
                                .as_array()
                                .expect("figures")
                                .iter()
                                .map(|amount| {
                                    format!(
                                        "{} {}",
                                        amount["number"].as_str().expect("number"),
                                        amount["currency"].as_str().expect("currency")
                                    )
                                })
                                .collect()
                        };
                        (
                            row["narration"].as_str().expect("narration").to_owned(),
                            figures("balance"),
                            figures("periodBalance"),
                        )
                    })
                    .collect::<Vec<_>>()
            }
        };
        let row = |narration: &str, balance: &[&str], period: &[&str]| {
            (
                narration.to_owned(),
                balance
                    .iter()
                    .map(|figure| (*figure).to_owned())
                    .collect::<Vec<_>>(),
                period
                    .iter()
                    .map(|figure| (*figure).to_owned())
                    .collect::<Vec<_>>(),
            )
        };
        let oldest = vec![
            row("On from", &["40.00 GBP", "130.00 USD"], &["30.00 USD"]),
            row(
                "Euro fee",
                &["50.00 EUR", "40.00 GBP", "130.00 USD"],
                &["50.00 EUR", "30.00 USD"],
            ),
            row(
                "Refund",
                &["50.00 EUR", "40.00 GBP", "110.00 USD"],
                &["50.00 EUR", "10.00 USD"],
            ),
        ];
        assert_eq!(
            rows(json!({})).await,
            oldest,
            "from zero on `from`, a currency with no line since not listed; \
             balance from the first entry"
        );
        let mut newest = oldest.clone();
        newest.reverse();
        assert_eq!(rows(json!({ "oldestFirst": false })).await, newest);
        assert_eq!(
            rows(json!({ "where": [{ "key": "ui-dim-project", "value": "P2" }] })).await,
            vec![row(
                "Refund",
                &["50.00 EUR", "40.00 GBP", "110.00 USD"],
                &["50.00 EUR", "10.00 USD"]
            )],
            "the rows where hides still count"
        );
        for (narration, balance, period) in rows(json!({ "from": null })).await {
            assert_eq!(balance, period, "{narration}: without from, the balance");
        }
        assert_eq!(
            rows(json!({ "account": "Income", "subaccounts": true })).await,
            vec![
                row("Euro fee", &["-50.00 EUR", "-40.00 GBP"], &["-50.00 EUR"]),
                row("On from", &["-130.00 USD"], &["-30.00 USD"]),
                row("Refund", &["-110.00 USD"], &["-10.00 USD"]),
            ],
            "each account's own: Income:Fees, then Income:Sales"
        );
    }

    /// 011 unit 28 (the UI's item 28): a register row lists its entry's
    /// lines on other accounts, in the entry's order, each as the entry
    /// shows it, with its keys: a project is on the expense's line, not the
    /// bank's. A second line on the row's own account is left out. On
    /// `register` and on `registerPage`'s rows, under another name and
    /// through a fragment too. A
    /// bank feed's entry seen from its other account has the bank's line
    /// marked. A voided entry's are at zero. A row built for a request that
    /// doesn't ask for them has none.
    ///
    /// Bug-catch: WU-R324 (a row's other lines never worked out), WU-R325
    /// (nor for `registerPage`'s rows), WU-R326 (worked out unasked),
    /// WU-R327 (the row's own account's lines among them), WU-R328 (the
    /// bank's line not marked), WU-R329 (the other lines sorted, not in the
    /// entry's order).
    #[tokio::test]
    async fn a_register_row_lists_its_entrys_other_lines() {
        const ROWS: &str = "query($account: String!) { register(account: $account, \
            oldestFirst: true) { narration otherAccounts otherLines { account \
            amount { number currency } metadata { key value } bankLine } } }";
        const PAGE: &str = "query($account: String!) { registerPage(account: $account, \
            oldestFirst: true) { total rows { ...Row } } } \
            fragment Row on RegisterRow { narration \
            lines: otherLines { account amount { number } bankLine } }";
        let node = node(true, None);
        for account in ["Assets:Bank", "Expenses:Travel", "Expenses:Food"] {
            let body = send(&node, OPEN, json!({ "name": account })).await;
            assert_eq!(body["data"]["openAccount"], true, "{body}");
        }
        let usd = |number: &str| json!({ "number": number, "currency": "USD" });
        let trip = json!({ "input": { "date": "2026-01-10", "narration": "Trip", "postings": [
            { "account": "Assets:Bank", "amount": usd("-60.00") },
            { "account": "Expenses:Travel", "amount": usd("60.00"),
              "metadata": entries(&[("ui-dim-project", "P-1")]) },
            { "account": "Assets:Bank", "amount": usd("-40.00") },
            { "account": "Expenses:Food", "amount": usd("40.00") },
        ] } });
        let body = send(&node, APPEND, trip).await;
        let trip = body["data"]["appendTransaction"]["txid"].clone();
        assert!(trip.is_string(), "{body}");
        let fee = json!({ "input": { "date": "2026-01-11", "narration": "Fee",
            "links": ["plaid-abc123"], "postings": [
                { "account": "Assets:Bank", "amount": usd("-5.00") },
                { "account": "Expenses:Food", "amount": usd("5.00") },
        ] } });
        let body = send(&node, APPEND, fee).await;
        assert!(body["errors"].is_null(), "{body}");

        // The bank's register: both of the trip's lines on it, each with
        // the entry's other two, in the entry's order.
        let body = send(&node, ROWS, json!({ "account": "Assets:Bank" })).await;
        let rows = &body["data"]["register"];
        let others = json!([
            { "account": "Expenses:Travel", "amount": usd("60.00"), "bankLine": false,
              "metadata": [{ "key": "ui-dim-project", "value": "P-1" }] },
            { "account": "Expenses:Food", "amount": usd("40.00"), "bankLine": false,
              "metadata": [] },
        ]);
        for place in [0, 1] {
            assert_eq!(rows[place]["narration"], "Trip", "{body}");
            assert_eq!(rows[place]["otherLines"], others, "{body}");
        }
        let sorted = json!(["Expenses:Food", "Expenses:Travel"]);
        assert_eq!(rows[0]["otherAccounts"], sorted, "{body}");
        let fee = json!([{ "account": "Expenses:Food", "amount": usd("5.00"),
            "bankLine": false, "metadata": [] }]);
        assert_eq!(rows[2]["otherLines"], fee, "{body}");

        // A page of the expense's: the bank's two lines and the other
        // expense; and of the bank feed's entry, the bank's line, marked.
        let line = |account: &str, number: &str, bank_line: bool| json!({ "account": account, "amount": { "number": number }, "bankLine": bank_line });
        let body = send(&node, PAGE, json!({ "account": "Expenses:Food" })).await;
        let page = &body["data"]["registerPage"];
        assert_eq!(page["total"], 2, "{body}");
        let trip_lines = json!([
            line("Assets:Bank", "-60.00", false),
            line("Expenses:Travel", "60.00", false),
            line("Assets:Bank", "-40.00", false),
        ]);
        assert_eq!(page["rows"][0]["lines"], trip_lines, "{body}");
        let fee_lines = json!([line("Assets:Bank", "-5.00", true)]);
        assert_eq!(page["rows"][1]["lines"], fee_lines, "{body}");

        // Voided, the trip's other lines are at zero.
        let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok } }";
        let body = send(&node, void, json!({ "txids": [trip] })).await;
        assert_eq!(body["data"]["voidTransactions"][0]["ok"], true, "{body}");
        let body = send(&node, PAGE, json!({ "account": "Expenses:Food" })).await;
        let lines = body["data"]["registerPage"]["rows"][0]["lines"].as_array();
        let lines = lines.unwrap_or_else(|| panic!("{body}"));
        assert_eq!(lines.len(), 3, "{body}");
        for line in lines {
            let number = line["amount"]["number"].as_str().expect("a number");
            let number: rust_decimal::Decimal = number.parse().expect("a decimal");
            assert!(number.is_zero(), "{body}");
        }

        // A request that doesn't ask has a row built without them.
        let service = node.ledger.read().await;
        let read_model = service.read_model();
        let lines = read_model.try_register_lines_from("Assets:Bank", None);
        let lines = lines.expect("the bank's lines");
        let cleared_lines = super::ClearedLines::new(read_model);
        let unasked = super::row(&cleared_lines, "Assets:Bank", &lines[0], false);
        assert!(unasked.other_lines.is_empty());
        assert_eq!(
            super::row(&cleared_lines, "Assets:Bank", &lines[0], true)
                .other_lines
                .len(),
            2
        );
    }

    /// 011 unit 28: an entry with many lines on an account has a row for
    /// each, every one with all its other lines. A page whose rows' other
    /// lines come to more than 100,000 is refused whole, `TOO_MANY_LINES`,
    /// not answered at hundreds of times what the books hold; fewer rows of
    /// it are answered, and so is the same page without its other lines.
    ///
    /// Bug-catch: WU-R330 (no limit on a page's other lines).
    #[tokio::test]
    async fn a_page_with_too_many_other_lines_is_refused() {
        const ROWS: &str = "query($limit: Int!) { register(account: \"Assets:Bank\", \
            limit: $limit) { otherLines { account } } }";
        const PLAIN: &str = "query($limit: Int!) { register(account: \"Assets:Bank\", \
            limit: $limit) { otherAccounts } }";
        let node = node(true, None);
        for account in ["Assets:Bank", "Expenses:Food"] {
            let body = send(&node, OPEN, json!({ "name": account })).await;
            assert_eq!(body["data"]["openAccount"], true, "{body}");
        }
        // 400 lines on each account: 400 rows, each with 400 other lines.
        let line = |account: &str, number: &str| json!({ "account": account, "amount": { "number": number, "currency": "USD" } });
        let mut postings = vec![line("Assets:Bank", "-1.00"); 400];
        postings.extend(vec![line("Expenses:Food", "1.00"); 400]);
        let many = json!({ "input": { "date": "2026-01-10", "narration": "Many",
            "postings": postings } });
        let body = send(&node, APPEND, many).await;
        assert!(body["errors"].is_null(), "{body}");

        let body = send(&node, ROWS, json!({ "limit": 400 })).await;
        assert_eq!(
            body["errors"][0]["extensions"]["code"], "TOO_MANY_LINES",
            "{body}"
        );
        let body = send(&node, ROWS, json!({ "limit": 250 })).await;
        let rows = body["data"]["register"].as_array();
        let rows = rows.unwrap_or_else(|| panic!("{body}"));
        assert_eq!(rows.len(), 250);
        assert_eq!(rows[0]["otherLines"].as_array().map(Vec::len), Some(400));
        let body = send(&node, PLAIN, json!({ "limit": 400 })).await;
        assert_eq!(body["data"]["register"].as_array().map(Vec::len), Some(400));
    }
}
