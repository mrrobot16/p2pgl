//! The income statement grouped by a metadata key or by payee
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 7b): Profit and Loss by
//! project, expenses by vendor, income by customer.

use async_graphql::{Context, ErrorExtensions, InputObject, Result, SimpleObject};
use ledger::read_model::{GroupLimits, GroupingRefused, IncomeStatementReport};

use super::query::{account_balances_to_graphql, amounts_to_graphql, out_of_range_error};
use super::register::ENVELOPE_KEY_PREFIX;
use super::scalars::DateScalar;
use super::types::{AccountBalance, Amount, IncomeStatement};
use super::SharedLedger;

/// The largest grouped answer: past either limit it is refused, never cut
/// short. 1,000 values (the maintainer's choice); and 20,000 account balances
/// over all groups, which [`complexity`] counts on.
const LIMITS: GroupLimits = GroupLimits {
    groups: 1_000,
    rows: 20_000,
};

/// What each field selected inside `groupedIncomeStatement` weighs once the
/// selection is past an ordinary one. Everything the field offers, with a
/// client's `__typename` in each object, is about 60 fields: under 64, so two
/// such fields fit a request.
const SELECTED_FIELD_COMPLEXITY: usize = 32;

/// `groupedIncomeStatement`'s weight: `incomeStatements`', or more for a
/// selection past 63 fields (M-45's rule for `journal`). Each selected field
/// may be answered once for each of 20,000 balances, and a constant weight
/// takes its selection for free, however many times it is aliased.
pub(super) fn complexity(child_complexity: usize) -> usize {
    super::query::REPORT_PERIODS_COMPLEXITY
        .max(SELECTED_FIELD_COMPLEXITY.saturating_mul(child_complexity.saturating_add(1)))
}

/// What to group a report by: exactly one of the two (011 unit 7b).
#[derive(InputObject, Debug, Clone)]
pub struct ReportGrouping {
    /// A metadata key, such as `ui-dim-project`. A line's own value decides;
    /// without one, its entry's, as `register`'s `where` matches.
    pub key: Option<String>,
    /// By the entry's payee, as written: "Amazon" and "AMAZON" are two.
    #[graphql(default)]
    pub payee: bool,
}

/// An income statement and its groups, from one read of the books (011 unit
/// 7b).
#[derive(SimpleObject, Debug, Clone)]
pub struct GroupedIncomeStatement {
    pub from: DateScalar,
    pub to: DateScalar,
    /// One for each value with an income or expense line in the period, by
    /// value in character order, the lines with none last. Their exact sums
    /// add up to `total`.
    pub groups: Vec<IncomeStatementGroup>,
    /// What `incomeStatement` answers for the period.
    pub total: IncomeStatement,
}

/// One value's part of a grouped income statement (011 unit 7b).
#[derive(SimpleObject, Debug, Clone)]
pub struct IncomeStatementGroup {
    /// The key's value, or the payee; null for the lines with none, or with
    /// an empty one (an empty value on a line leaves it out of its entry's).
    pub value: Option<String>,
    pub income: Vec<AccountBalance>,
    pub expenses: Vec<AccountBalance>,
    pub net: Vec<Amount>,
    /// `true` when every figure in the group, `net` included, is exact (T76).
    pub exact: bool,
}

fn refusal(code: &'static str, message: String) -> async_graphql::Error {
    async_graphql::Error::new(message).extend_with(|_, extension| extension.set("code", code))
}

fn statement(report: &IncomeStatementReport) -> IncomeStatement {
    IncomeStatement {
        from: DateScalar(report.from),
        to: DateScalar(report.to),
        income: account_balances_to_graphql(&report.income),
        expenses: account_balances_to_graphql(&report.expenses),
        net: amounts_to_graphql(&report.net),
        exact: report.exact,
    }
}

/// `groupedIncomeStatement`: see the module doc.
pub(super) async fn grouped_income_statement(
    context: &Context<'_>,
    from: DateScalar,
    to: DateScalar,
    group_by: ReportGrouping,
) -> Result<GroupedIncomeStatement> {
    use ledger::read_model::ReportGrouping as Grouping;
    if from.0 > to.0 {
        return Err(refusal(
            "INVALID_PERIOD",
            format!("the period ends before it starts: {} to {}", from.0, to.0),
        ));
    }
    let grouping = match (group_by.key.as_deref(), group_by.payee) {
        (Some(key), false) if !key.is_empty() && !key.starts_with(ENVELOPE_KEY_PREFIX) => {
            Grouping::Key(key)
        }
        (None, true) => Grouping::Payee,
        _ => {
            return Err(refusal(
                "INVALID_INPUT",
                format!(
                    "groupBy takes either key, a metadata key that is not one of the node's own ({ENVELOPE_KEY_PREFIX}…), or payee: true"
                ),
            ))
        }
    };
    let ledger = context
        .data::<SharedLedger>()
        .map_err(|_| refusal("INTERNAL", "Ledger service not initialized".to_owned()))?;
    let service = ledger.read().await;
    let report = service
        .read_model()
        .try_grouped_income_statement(from.0, to.0, grouping, LIMITS)
        .map_err(|refused| {
            let limit = match refused {
                GroupingRefused::TooManyGroups => format!("{} groups", LIMITS.groups),
                GroupingRefused::TooManyRows => {
                    format!("{} account balances over all groups", LIMITS.rows)
                }
                GroupingRefused::OutOfRange(error) => {
                    return out_of_range_error("groupedIncomeStatement", error)
                }
            };
            refusal(
                "TOO_MANY_GROUPS",
                format!("this report has more than {limit}; ask for a shorter period"),
            )
        })?;
    Ok(GroupedIncomeStatement {
        from,
        to,
        groups: report
            .groups
            .into_iter()
            .map(|(value, report)| {
                let group = statement(&report);
                IncomeStatementGroup {
                    value,
                    income: group.income,
                    expenses: group.expenses,
                    net: group.net,
                    exact: group.exact,
                }
            })
            .collect(),
        total: statement(&report.total),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use crate::graphql::access::test_node::{node, TestNode, OPERATOR};
    use crate::graphql::ExecuteAsOperator;

    const GROUPED: &str = "query($from: Date!, $to: Date!, $by: ReportGrouping!) { \
        groupedIncomeStatement(from: $from, to: $to, groupBy: $by) { from to \
        groups { value exact net { number currency } \
            income { account balances { number currency } } \
            expenses { account balances { number currency } } } \
        total { from to exact net { number currency } \
            income { account exact balances { number currency } } \
            expenses { account exact balances { number currency } } } } \
        incomeStatement(from: $from, to: $to) { from to exact net { number currency } \
            income { account exact balances { number currency } } \
            expenses { account exact balances { number currency } } } }";

    async fn send(node: &TestNode, key: &str, query: &str, variables: Value) -> Value {
        node.post(key, json!({ "query": query, "variables": variables }))
            .await
            .1
    }

    /// An entry of `lines` (account, amount, the line's project).
    async fn append(
        node: &TestNode,
        payee: Option<&str>,
        project: Option<&str>,
        lines: &[(&str, &str, Option<&str>)],
    ) {
        let tag = |project: Option<&str>| match project {
            Some(project) => json!([{ "key": "ui-dim-project", "value": project }]),
            None => json!([]),
        };
        let postings: Vec<Value> = lines
            .iter()
            .map(|(account, number, project)| {
                json!({ "account": account, "metadata": tag(*project),
                    "amount": { "number": number, "currency": "USD" } })
            })
            .collect();
        // Past the HTTP layer, whose rate limit a thousand entries would meet.
        let request = async_graphql::Request::new(
            "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }",
        )
        .variables(async_graphql::Variables::from_json(
            json!({ "input": { "date": "2026-03-10", "payee": payee, "narration": "x",
                "metadata": tag(project), "postings": postings } }),
        ));
        let answer = node.schema.execute_as_operator(request).await;
        assert!(answer.errors.is_empty(), "{:?}", answer.errors);
    }

    async fn books() -> TestNode {
        let node = node(true, None);
        for account in [
            "Assets:Bank",
            "Income:Sales",
            "Expenses:Materials",
            "Expenses:Fees",
        ] {
            let body = send(
                &node,
                OPERATOR,
                "mutation($name: String!) { openAccount(name: $name, date: \"2026-01-01\") }",
                json!({ "name": account }),
            )
            .await;
            assert_eq!(body["data"]["openAccount"], true, "{body}");
        }
        append(
            &node,
            Some("Ana"),
            Some("kitchen"),
            &[
                ("Income:Sales", "-100.00", None),
                ("Assets:Bank", "100.00", None),
            ],
        )
        .await;
        // One bill over two projects, its third line the entry's.
        append(
            &node,
            Some("Lumber Co"),
            Some("kitchen"),
            &[
                ("Expenses:Materials", "30", None),
                ("Expenses:Materials", "12", Some("office")),
                ("Assets:Bank", "-42", None),
            ],
        )
        .await;
        append(
            &node,
            None,
            None,
            &[
                ("Expenses:Fees", "2.50", None),
                ("Assets:Bank", "-2.50", None),
            ],
        )
        .await;
        node
    }

    /// Each group's value and net, in the order answered.
    fn nets(body: &Value) -> Value {
        body["data"]["groupedIncomeStatement"]["groups"]
            .as_array()
            .unwrap_or_else(|| panic!("groups: {body}"))
            .iter()
            .map(|group| json!([group["value"], group["net"][0]["number"]]))
            .collect()
    }

    /// 011 unit 7b, as the UI calls it, with a read key: by project, a split
    /// bill in each of its two projects; by payee; the lines with neither
    /// last; and the total what `incomeStatement` answers.
    ///
    /// Bug-catch: take the entry's project over the line's and the office's
    /// part of the bill is the kitchen's.
    #[tokio::test]
    async fn an_income_statement_is_grouped_by_project_and_by_payee() {
        let node = books().await;
        let granted = send(
            &node,
            OPERATOR,
            "mutation { grantAccess(name: \"viewer\", role: READ) { key } }",
            json!({}),
        )
        .await;
        let read_key = granted["data"]["grantAccess"]["key"].as_str().expect("key");
        let ask = |by: Value| {
            let variables = json!({ "from": "2026-03-01", "to": "2026-03-31", "by": by });
            send(&node, read_key, GROUPED, variables)
        };

        let by_project = ask(json!({ "key": "ui-dim-project" })).await;
        assert_eq!(
            nets(&by_project),
            json!([["kitchen", "70.00"], ["office", "-12"], [null, "-2.50"]]),
            "{by_project}"
        );
        let by_payee = ask(json!({ "payee": true })).await;
        assert_eq!(
            nets(&by_payee),
            json!([["Ana", "100.00"], ["Lumber Co", "-42"], [null, "-2.50"]]),
            "{by_payee}"
        );
        for body in [by_project, by_payee] {
            assert_eq!(
                body["data"]["groupedIncomeStatement"]["total"], body["data"]["incomeStatement"],
                "{body}"
            );
            assert_eq!(
                body["data"]["incomeStatement"]["net"][0]["number"], "55.50",
                "not vacuous: {body}"
            );
        }
    }

    /// 011 unit 7b: `groupBy` takes one of the two, never the node's own
    /// keys; the period starts before it ends; and 1,000 values answer where
    /// 1,001 are refused whole.
    ///
    /// Bug-catch: allow the node's own keys and a report is grouped by
    /// signature; cut the list at 1,000 and the columns no longer add up.
    #[tokio::test]
    async fn a_grouping_the_node_cannot_answer_is_refused() {
        let node = books().await;
        let ask = |from: &str, by: Value| {
            let variables = json!({ "from": from, "to": "2026-03-31", "by": by });
            send(&node, OPERATOR, GROUPED, variables)
        };
        for (from, by, expected) in [
            ("2026-03-01", json!({}), "INVALID_INPUT"),
            ("2026-03-01", json!({ "key": "" }), "INVALID_INPUT"),
            (
                "2026-03-01",
                json!({ "key": "ui-dim-project", "payee": true }),
                "INVALID_INPUT",
            ),
            (
                "2026-03-01",
                json!({ "key": "openledger-author" }),
                "INVALID_INPUT",
            ),
            ("2026-04-01", json!({ "payee": true }), "INVALID_PERIOD"),
        ] {
            let body = ask(from, by.clone()).await;
            assert_eq!(
                body["errors"][0]["extensions"]["code"], expected,
                "{by}: {body}"
            );
        }

        // `books` has two projects. A line each, as many as an entry may tag.
        let more: Vec<String> = (3..=1_001).map(|number| format!("P-{number}")).collect();
        let (last, fitting) = more.split_last().expect("projects");
        let expense = |project| ("Expenses:Fees", "1", Some(project));
        for projects in fitting.chunks(100) {
            let balance = format!("-{}", projects.len());
            let mut lines: Vec<_> = projects
                .iter()
                .map(|project| expense(project.as_str()))
                .collect();
            lines.push(("Assets:Bank", &balance, None));
            append(&node, None, None, &lines).await;
        }
        let by_project = json!({ "key": "ui-dim-project" });
        let body = ask("2026-03-01", by_project.clone()).await;
        assert_eq!(
            nets(&body).as_array().map(Vec::len),
            Some(1_001),
            "a thousand, and the lines with none"
        );
        append(
            &node,
            None,
            None,
            &[expense(last), ("Assets:Bank", "-1", None)],
        )
        .await;
        let body = ask("2026-03-01", by_project).await;
        assert_eq!(
            body["errors"][0]["extensions"]["code"], "TOO_MANY_GROUPS",
            "{body}"
        );
    }

    /// 011 unit 7b: the field reads the books and may answer 20,000 balances,
    /// so it weighs as `incomeStatements` does: two in a request, not three,
    /// each with everything it offers. A selection repeated under aliases is
    /// refused.
    ///
    /// Bug-catch: weigh it as one report and one request asks for eight; leave
    /// its selection free and one request repeats the rows until the node is
    /// out of memory.
    #[tokio::test]
    async fn two_grouped_statements_fit_a_request_and_three_do_not() {
        const AMOUNT: &str = "{ __typename number currency }";
        const ROW: &str = "{ __typename account exact balances { __typename number currency } }";
        let node = books().await;
        let field = |alias: &str| {
            format!(
                "{alias}: groupedIncomeStatement(from: \"2026-03-01\", to: \"2026-03-31\", \
                 groupBy: {{ payee: true }}) {{ __typename from to \
                 groups {{ __typename value exact net {AMOUNT} income {ROW} expenses {ROW} }} \
                 total {{ __typename from to exact net {AMOUNT} income {ROW} expenses {ROW} }} }}"
            )
        };
        let two = format!("{{ {} {} }}", field("a"), field("b"));
        let body = send(&node, OPERATOR, &two, json!({})).await;
        assert!(body["errors"].is_null(), "{body}");
        let three = format!("{{ {} {} {} }}", field("a"), field("b"), field("c"));
        let repeated: String = (0..70)
            .map(|alias| format!("a{alias}: expenses {{ account }} "))
            .collect();
        let aliased = format!(
            "{{ groupedIncomeStatement(from: \"2026-03-01\", to: \"2026-03-31\", \
             groupBy: {{ payee: true }}) {{ groups {{ {repeated} }} }} }}"
        );
        for query in [three, aliased] {
            let body = send(&node, OPERATOR, &query, json!({})).await;
            assert!(
                body["errors"][0]["message"]
                    .as_str()
                    .is_some_and(|message| message.to_lowercase().contains("complex")),
                "{body}"
            );
        }
    }
}
