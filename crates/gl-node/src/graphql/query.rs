use async_graphql::{Context, ErrorExtensions, Object};
use std::collections::HashMap;

use chrono::NaiveDate;
use rust_decimal::Decimal;

use super::grouped_report::{GroupedIncomeStatement, ReportGrouping};
use super::inputs::PeriodInput;
use super::scalars::{DateScalar, DecimalScalar, TransactionIdentifier};
use super::types::{
    Account, AccountBalance, Amount, BalanceAssertionFailure, BalanceAssertionReport, BalanceSheet,
    CashFlowStatement, ClearedStatus, HealthStatus, IncomeStatement, MetadataEntry, Peer, Posting,
    Transaction, TrialBalance, TrialBalanceRow, VerifyResult,
};
use super::SharedLedger;

/// Maximum `journal` page size accepted from GraphQL (H-2).
const MAXIMUM_JOURNAL_LIMIT: i32 = 10_000;

use super::{selection_weight, GRAPHQL_MAXIMUM_COMPLEXITY, HEAVY_RESOLVER_COMPLEXITY};

/// Ledger passes a single request may buy through `verify` (M-23).
///
/// `verify` is the most expensive field in the schema by a wide margin, so it
/// is rationed directly rather than sharing the flat heavy-resolver weight.
pub(crate) const MAXIMUM_VERIFY_PER_REQUEST: usize = 2;

/// The most quarantined ids one `verify` lists (T88 / L-103); the field
/// `quarantinedTotal` carries the full count. The list is set by the file,
/// not by the caller, and a 20,000-record quarantine was 1.3 MB per `verify`.
pub(crate) const MAXIMUM_LISTED_QUARANTINED: usize = 1_000;

/// Complexity weight for `verify` (M-23).
///
/// # Why this is not `HEAVY_RESOLVER_COMPLEXITY`
///
/// `HEAVY_RESOLVER_COMPLEXITY` is denominated in *one whole-ledger scan* — its
/// comment says so, and that was true of `verify` when the weight was chosen.
/// T32 then wired balance assertions into `verify` (M-08) as one whole-ledger
/// balance rebuild **per `balance` directive**, and the weight's model broke in
/// silence: 512 against a 4096 budget kept admitting 8 `verify` calls per
/// request, except each one was now O(assertions × transactions × postings)
/// with the assertion count supplied by any peer that can plant a 250-byte
/// `balance` directive. A comment was the only thing asserting the invariant,
/// and a comment does not fail a build.
///
/// # The measurement this is sized on
///
/// With M-23's batched sweep in place `verify` is linear in the directive
/// count again, but it is *not* one scan: the per-directive content-hash
/// recomputation dominates. Measured in release against
/// `ReadModel::trial_balance` (the one-scan unit) — see
/// [`ledger::verify::verify_dag`] for the full table:
///
/// ```text
/// 20k txns +  20k balances   verify 139ms  vs one scan 4.1ms   (~34x)
/// 20k txns + 100k balances   verify 396ms  vs one scan 3.4ms   (~116x)
/// ```
///
/// So `verify` is worth tens of heavy resolvers, not one — but the budget must
/// still admit at least one of them, and a request that asks for `verify`
/// alongside a dashboard's reports is legitimate. The weight is therefore set
/// by rationing the budget rather than by the raw ratio: at
/// [`MAXIMUM_VERIFY_PER_REQUEST`] the worst case a single request can buy is two
/// linear passes (~0.8 s at the 120k-directive shape above), instead of eight
/// quadratic ones with no bound at all.
///
/// The premise underneath — that the pass is linear and cannot be multiplied
/// by a planted assertion count — is pinned by
/// [`tests::test_verify_complexity_matches_measured_cost_model`], not by this
/// comment.
pub(crate) const VERIFY_COMPLEXITY: usize = GRAPHQL_MAXIMUM_COMPLEXITY / MAXIMUM_VERIFY_PER_REQUEST;

/// Fields of several periods (`incomeStatements`, `balanceSheets`,
/// `cashFlowStatements`) or groups (`groupedIncomeStatement`) a single request
/// may ask (011 units 12, 12b and 7b): any two of them; a screen needs one or
/// two.
pub(crate) const MAXIMUM_REPORT_PERIOD_FIELDS_PER_REQUEST: usize = 2;

/// Complexity weight for `incomeStatements`, `balanceSheets`,
/// `cashFlowStatements` and `groupedIncomeStatement` (011 units 12, 12b and
/// 7b).
///
/// Not [`HEAVY_RESOLVER_COMPLEXITY`], which is one scan: the postings are
/// walked once, but each period then merges up to `2 × log2(intervals)` nodes
/// of sums (`IntervalSums`), so 120 periods cost several scans. Measured in
/// release on 120,000 transactions over 500 accounts (2026-12-05):
///
/// ```text
/// one incomeStatement                    20 ms
/// one balanceSheet, fiscal year start    30 ms
/// 120 nested periods                    203 ms   (~10 single reports)
/// 120 adjacent periods                  100 ms
/// 120 balance sheets, fiscal year start 169 ms
/// ```
///
/// `cashFlowStatements` (unit 12b) merges two runs of the tree a period (the
/// period, and everything before it), and sorts each account. Measured the
/// same way (2026-12-06; one `incomeStatement` 17 ms that run):
///
/// ```text
/// 120 nested cash flow periods          231 ms
/// 120 adjacent cash flow periods        151 ms
/// ```
///
/// `groupedIncomeStatement` (unit 7b) took 92 ms the same way for 50,000 rows,
/// 1,000 payees over 50 accounts each (2026-12-07; one `incomeStatement` 11 ms
/// that run). Its limit is 20,000.
///
/// So the budget is rationed, as for `verify`: at most
/// [`MAXIMUM_REPORT_PERIOD_FIELDS_PER_REQUEST`] such fields, about 0.4 s at
/// that shape, and nothing heavy beside them.
pub(crate) const REPORT_PERIODS_COMPLEXITY: usize =
    GRAPHQL_MAXIMUM_COMPLEXITY / MAXIMUM_REPORT_PERIOD_FIELDS_PER_REQUEST;

/// GraphQL query root. Resolvers pull from `SharedLedger` when available,
/// fall back to empty defaults for introspection-only schemas.
pub struct QueryRoot;

#[Object]
impl QueryRoot {
    /// Trial balance at a given date (FR-2 AC1).
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn trial_balance(
        &self,
        context: &Context<'_>,
        at: DateScalar,
    ) -> async_graphql::Result<TrialBalance> {
        if let Ok(ledger) = context.data::<SharedLedger>() {
            let service = ledger.read().await;
            let report = service
                .read_model()
                .try_trial_balance(at.0)
                .map_err(|error| out_of_range_error("trialBalance", error))?;
            Ok(TrialBalance {
                at,
                rows: report
                    .rows
                    .iter()
                    .map(|row| TrialBalanceRow {
                        account: row.account.clone(),
                        debit: DecimalScalar(row.debit),
                        credit: DecimalScalar(row.credit),
                        debits: amounts_to_graphql(&row.debits),
                        credits: amounts_to_graphql(&row.credits),
                        exact: row.exact,
                    })
                    .collect(),
                total_debit: DecimalScalar(report.total_debit),
                total_credit: DecimalScalar(report.total_credit),
                total_debits: amounts_to_graphql(&report.total_debits),
                total_credits: amounts_to_graphql(&report.total_credits),
                exact: report.exact,
            })
        } else {
            Ok(TrialBalance {
                at,
                rows: Vec::new(),
                total_debit: DecimalScalar(Decimal::ZERO),
                total_credit: DecimalScalar(Decimal::ZERO),
                total_debits: Vec::new(),
                total_credits: Vec::new(),
                exact: true,
            })
        }
    }

    /// Balance sheet at a given date (FR-2 AC2). Income less expenses is in
    /// `equity` as computed lines: one `Equity:Net-Income` for every year up
    /// to `at`; or, once an admin has set a fiscal year start (011 unit 7a),
    /// `Equity:Retained-Earnings` for the years before the fiscal year
    /// containing `at` and `Equity:Net-Income` for that year up to `at`. A real
    /// account of either name takes its line into its own row.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn balance_sheet(
        &self,
        context: &Context<'_>,
        at: DateScalar,
    ) -> async_graphql::Result<BalanceSheet> {
        if let Ok(ledger) = context.data::<SharedLedger>() {
            let service = ledger.read().await;
            // 011 unit 7a: with a fiscal year start set, its year containing
            // `at` splits Retained Earnings from this year's Net Income.
            let year_start = crate::fiscal_year::current(service.dag().fiscal_year_records())
                .and_then(|start| crate::fiscal_year::year_start(&start, at.0));
            let report = service
                .read_model()
                .try_balance_sheet_from(at.0, year_start)
                .map_err(|error| out_of_range_error("balanceSheet", error))?;
            Ok(BalanceSheet {
                at,
                assets: account_balances_to_graphql(&report.assets),
                liabilities: account_balances_to_graphql(&report.liabilities),
                equity: account_balances_to_graphql(&report.equity),
                exact: report.exact,
            })
        } else {
            Ok(BalanceSheet {
                at,
                assets: Vec::new(),
                liabilities: Vec::new(),
                equity: Vec::new(),
                exact: true,
            })
        }
    }

    /// Income statement for a date range (FR-2 AC3).
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn income_statement(
        &self,
        context: &Context<'_>,
        from: DateScalar,
        to: DateScalar,
    ) -> async_graphql::Result<IncomeStatement> {
        if let Ok(ledger) = context.data::<SharedLedger>() {
            let service = ledger.read().await;
            let report = service
                .read_model()
                .try_income_statement(from.0, to.0)
                .map_err(|error| out_of_range_error("incomeStatement", error))?;
            Ok(IncomeStatement {
                from,
                to,
                income: account_balances_to_graphql(&report.income),
                expenses: account_balances_to_graphql(&report.expenses),
                net: amounts_to_graphql(&report.net),
                exact: report.exact,
            })
        } else {
            Ok(IncomeStatement {
                from,
                to,
                income: Vec::new(),
                expenses: Vec::new(),
                net: Vec::new(),
                exact: true,
            })
        }
    }

    /// An income statement for each period, both days included, in the order
    /// asked, all from one read of the books (011 unit 12): each is what
    /// `incomeStatement` answers for its period, and a write cannot land
    /// between them. At most 120 periods (`TOO_MANY_PERIODS`).
    #[graphql(complexity = "selection_weight(REPORT_PERIODS_COMPLEXITY, child_complexity)")]
    async fn income_statements(
        &self,
        context: &Context<'_>,
        periods: Vec<PeriodInput>,
    ) -> async_graphql::Result<Vec<IncomeStatement>> {
        refuse_too_many_periods(periods.len())?;
        let periods: Vec<(NaiveDate, NaiveDate)> = periods
            .iter()
            .map(|period| (period.from.0, period.to.0))
            .collect();
        let Ok(ledger) = context.data::<SharedLedger>() else {
            return Ok(periods
                .iter()
                .map(|&(from, to)| IncomeStatement {
                    from: DateScalar(from),
                    to: DateScalar(to),
                    income: Vec::new(),
                    expenses: Vec::new(),
                    net: Vec::new(),
                    exact: true,
                })
                .collect());
        };
        let service = ledger.read().await;
        let reports = service
            .read_model()
            .try_income_statements(&periods)
            .map_err(|(index, error)| {
                period_out_of_range_error("incomeStatements", index, error)
            })?;
        Ok(reports
            .into_iter()
            .map(|report| IncomeStatement {
                from: DateScalar(report.from),
                to: DateScalar(report.to),
                income: account_balances_to_graphql(&report.income),
                expenses: account_balances_to_graphql(&report.expenses),
                net: amounts_to_graphql(&report.net),
                exact: report.exact,
            })
            .collect())
    }

    /// The income statement from `from` to `to`, both days included, and one
    /// for each project, payee or other value among its lines (011 unit 7b),
    /// all from one read of the books. `INVALID_PERIOD` when `from` is after
    /// `to`; `TOO_MANY_GROUPS` past 1,000 values, or 20,000 account balances
    /// over all groups. Weighed like `incomeStatements`, and more for a
    /// selection of over 63 fields.
    #[graphql(complexity = "selection_weight(REPORT_PERIODS_COMPLEXITY, child_complexity)")]
    async fn grouped_income_statement(
        &self,
        context: &Context<'_>,
        from: DateScalar,
        to: DateScalar,
        group_by: ReportGrouping,
    ) -> async_graphql::Result<GroupedIncomeStatement> {
        super::grouped_report::grouped_income_statement(context, from, to, group_by).await
    }

    /// A balance sheet at each date, in the order asked, all from one read of
    /// the books (011 unit 12): each is what `balanceSheet` answers at its
    /// date, its fiscal year split included, and a write cannot land between
    /// them. At most 120 dates (`TOO_MANY_PERIODS`).
    #[graphql(complexity = "selection_weight(REPORT_PERIODS_COMPLEXITY, child_complexity)")]
    async fn balance_sheets(
        &self,
        context: &Context<'_>,
        dates: Vec<DateScalar>,
    ) -> async_graphql::Result<Vec<BalanceSheet>> {
        refuse_too_many_periods(dates.len())?;
        let Ok(ledger) = context.data::<SharedLedger>() else {
            return Ok(dates
                .into_iter()
                .map(|at| BalanceSheet {
                    at,
                    assets: Vec::new(),
                    liabilities: Vec::new(),
                    equity: Vec::new(),
                    exact: true,
                })
                .collect());
        };
        let service = ledger.read().await;
        // 011 unit 7a: each date's own fiscal year start, as `balanceSheet`.
        let fiscal_year_start = crate::fiscal_year::current(service.dag().fiscal_year_records());
        let dates: Vec<(NaiveDate, Option<NaiveDate>)> = dates
            .iter()
            .map(|at| {
                let year_start = fiscal_year_start
                    .as_ref()
                    .and_then(|start| crate::fiscal_year::year_start(start, at.0));
                (at.0, year_start)
            })
            .collect();
        let reports = service
            .read_model()
            .try_balance_sheets_from(&dates)
            .map_err(|(index, error)| period_out_of_range_error("balanceSheets", index, error))?;
        Ok(reports
            .into_iter()
            .map(|report| BalanceSheet {
                at: DateScalar(report.at),
                assets: account_balances_to_graphql(&report.assets),
                liabilities: account_balances_to_graphql(&report.liabilities),
                equity: account_balances_to_graphql(&report.equity),
                exact: report.exact,
            })
            .collect())
    }

    /// A statement of cash flows for each period, both days included, in the
    /// order asked, all from one read of the books (011 unit 12b), by the
    /// indirect method. At most 120 periods (`TOO_MANY_PERIODS`).
    #[graphql(complexity = "selection_weight(REPORT_PERIODS_COMPLEXITY, child_complexity)")]
    async fn cash_flow_statements(
        &self,
        context: &Context<'_>,
        periods: Vec<PeriodInput>,
    ) -> async_graphql::Result<Vec<CashFlowStatement>> {
        refuse_too_many_periods(periods.len())?;
        refuse_inverted_periods(&periods)?;
        let periods: Vec<(NaiveDate, NaiveDate)> = periods
            .iter()
            .map(|period| (period.from.0, period.to.0))
            .collect();
        let Ok(ledger) = context.data::<SharedLedger>() else {
            return Ok(periods
                .iter()
                .map(|&(from, to)| CashFlowStatement {
                    from: DateScalar(from),
                    to: DateScalar(to),
                    net_income: Vec::new(),
                    operating: Vec::new(),
                    operating_total: Vec::new(),
                    investing: Vec::new(),
                    investing_total: Vec::new(),
                    financing: Vec::new(),
                    financing_total: Vec::new(),
                    cash: Vec::new(),
                    net_change: Vec::new(),
                    cash_at_start: Vec::new(),
                    cash_at_end: Vec::new(),
                    exact: true,
                })
                .collect());
        };
        // This node's bank mappings, read before the books: they are not
        // in them. None without Plaid, or when its store can't be read.
        let bank_kinds = mapped_bank_kinds(context).await;
        let service = ledger.read().await;
        let groups = crate::cash_flow::CashFlowGroups::new(
            crate::account_metadata::current(service.dag().account_metadata_records()),
            bank_kinds,
        );
        let reports = service
            .read_model()
            .try_cash_flow_statements(&periods, |account| groups.group_of(account))
            .map_err(|(index, error)| {
                period_out_of_range_error("cashFlowStatements", index, error)
            })?;
        Ok(reports
            .into_iter()
            .map(|report| CashFlowStatement {
                from: DateScalar(report.from),
                to: DateScalar(report.to),
                net_income: amounts_to_graphql(&report.net_income),
                operating: account_balances_to_graphql(&report.operating),
                operating_total: amounts_to_graphql(&report.operating_total),
                investing: account_balances_to_graphql(&report.investing),
                investing_total: amounts_to_graphql(&report.investing_total),
                financing: account_balances_to_graphql(&report.financing),
                financing_total: amounts_to_graphql(&report.financing_total),
                cash: account_balances_to_graphql(&report.cash),
                net_change: amounts_to_graphql(&report.net_change),
                cash_at_start: amounts_to_graphql(&report.cash_at_start),
                cash_at_end: amounts_to_graphql(&report.cash_at_end),
                exact: report.exact,
            })
            .collect())
    }

    /// Journal of transactions, optionally filtered (FR-2 AC4). `link`: only
    /// the entries carrying that link, written with or without its `^` (011
    /// unit 4: an invoice and its payments share one). `linkPrefix`: only the
    /// entries with a link that starts with it, also with or without its `^`
    /// (unit 5b: `plaid-` for the bank feed's). With `account`, `from` and
    /// `to` too, every filter given holds; paged after them all. In the order
    /// every node shares (date, then lamport, then txid), oldest first unless
    /// `newestFirst` (011 unit 13). An edited entry keeps its first version's
    /// place within a day (014).
    ///
    /// The entries as they are now; with `includeCorrected`, every record:
    /// their old versions and the reversals too, `current: false`. With
    /// `bankChanged` (014 unit 4c), only the entries the bank changed or
    /// withdrew since they were booked, as `bankChange` says: none on a server
    /// without the company's banks. With `fromBank` (017 unit 4), only the
    /// entries from the bank, on any server: those with a bank's link, a
    /// feed's (`plaid-…`) or a statement's (`bankfile-…`, 017 unit 5b),
    /// which the feed wrote, a person booked from the bank inbox, or
    /// someone typed; the Posted list in one ordered page. With `voided`
    /// (011 unit 29), only the voided entries (016), those in the journal
    /// at zero: with `includeCorrected`, an entry's old voided versions too,
    /// and a voided entry deleted since.
    ///
    /// Weighted by the page it returns, not as one flat scan (M-45); see
    /// [`journal_complexity`].
    #[graphql(complexity = "journal_complexity(limit, child_complexity)")]
    #[allow(clippy::too_many_arguments)]
    async fn journal(
        &self,
        context: &Context<'_>,
        account: Option<String>,
        from: Option<DateScalar>,
        to: Option<DateScalar>,
        link: Option<String>,
        link_prefix: Option<String>,
        #[graphql(default)] newest_first: bool,
        #[graphql(default)] include_corrected: bool,
        #[graphql(default)] bank_changed: bool,
        #[graphql(default)] from_bank: bool,
        #[graphql(default)] voided: bool,
        #[graphql(default = 100)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> Vec<Transaction> {
        let filter = JournalArguments {
            account,
            from,
            to,
            link,
            link_prefix,
            include_corrected,
            bank_changed,
            from_bank,
            voided,
        };
        // M-45: postings are the bulk of a row (up to 1,000 each), so they
        // are materialized only when the query selects them. The weight
        // charges them only when selected, and this keeps the two in step.
        let with_postings = context.look_ahead().field("postings").exists();
        journal_page(context, &filter, newest_first, limit, offset, with_postings)
            .await
            .entries
    }

    /// `journal`'s page and how many entries its filters match before
    /// `limit` and `offset` (011 unit 13), from one read of the books, so the
    /// total always matches the page. Weighed like `journal`. Any key.
    /// `bankChanged`'s total is what `bankInbox { bankChanged }` counts;
    /// `fromBank` and `voided` as on `journal`.
    #[graphql(complexity = "journal_complexity(limit, child_complexity)")]
    #[allow(clippy::too_many_arguments)]
    async fn journal_page(
        &self,
        context: &Context<'_>,
        account: Option<String>,
        from: Option<DateScalar>,
        to: Option<DateScalar>,
        link: Option<String>,
        link_prefix: Option<String>,
        #[graphql(default)] newest_first: bool,
        #[graphql(default)] include_corrected: bool,
        #[graphql(default)] bank_changed: bool,
        #[graphql(default)] from_bank: bool,
        #[graphql(default)] voided: bool,
        #[graphql(default = 100)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> super::types::JournalPage {
        let filter = JournalArguments {
            account,
            from,
            to,
            link,
            link_prefix,
            include_corrected,
            bank_changed,
            from_bank,
            voided,
        };
        // M-45, as `journal`: postings only when selected.
        let with_postings = context
            .look_ahead()
            .field("entries")
            .field("postings")
            .exists();
        journal_page(context, &filter, newest_first, limit, offset, with_postings).await
    }

    /// What became of an entry (014): its versions and who changed it. By the
    /// txid of any of its versions, or of a reversal, so an old link finds
    /// it. Null for a txid that isn't there. Any key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn entry_history(
        &self,
        context: &Context<'_>,
        #[graphql(name = "txid")] transaction_identifier: TransactionIdentifier,
    ) -> Option<super::corrections::EntryHistory> {
        super::corrections::entry_history(context, &transaction_identifier.0).await
    }

    /// The deleted entries (014), the latest deleted first. Weighed like
    /// `journal`. Any key.
    #[graphql(complexity = "journal_complexity(limit, child_complexity)")]
    async fn deleted_entries(
        &self,
        context: &Context<'_>,
        #[graphql(default = 100)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> super::corrections::DeletedEntriesPage {
        super::corrections::deleted_entries(context, limit, offset).await
    }

    /// The imports in the review list (017 unit 2), the latest first: files
    /// sent to this server whose entries wait to be approved, or were. The
    /// list is this server's: other servers of the company don't have it.
    /// Any key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn staged_imports(
        &self,
        context: &Context<'_>,
    ) -> async_graphql::Result<Vec<super::imports::StagedImport>> {
        super::imports::staged_imports(context).await
    }

    /// One import of the review list by its id (017 unit 2); null: none such
    /// on this server. Any key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn staged_import(
        &self,
        context: &Context<'_>,
        #[graphql(name = "id")] identifier: String,
    ) -> async_graphql::Result<Option<super::imports::StagedImport>> {
        super::imports::staged_import(context, &identifier).await
    }

    /// The batches of changes (016 unit 3, `changeTransactions`), the latest
    /// first: at most 100 a page, each with its latest 100 changes. Any key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn transaction_batches(
        &self,
        context: &Context<'_>,
        #[graphql(default = 50)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> super::batches::TransactionBatchPage {
        super::batches::transaction_batches(context, limit, offset).await
    }

    /// One batch of changes by its id (016 unit 3); null: no record held says
    /// it is of it. Any key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn transaction_batch(
        &self,
        context: &Context<'_>,
        #[graphql(name = "id")] identifier: String,
    ) -> Option<super::batches::TransactionBatch> {
        super::batches::transaction_batch(context, &identifier).await
    }

    /// Several transactions by their content hashes (016 unit 3), at most
    /// 100, in the order asked: each that very version, as `transaction`
    /// answers it, and null for one this server doesn't hold. Any key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn transactions(
        &self,
        context: &Context<'_>,
        #[graphql(name = "txids")] transaction_identifiers: Vec<TransactionIdentifier>,
    ) -> async_graphql::Result<Vec<Option<Transaction>>> {
        if transaction_identifiers.len() > 100 {
            return Err(async_graphql::Error::new(format!(
                "at most 100 transactions a call; this one asks for {}",
                transaction_identifiers.len()
            ))
            .extend_with(|_, extension| extension.set("code", "INVALID_INPUT")));
        }
        let with_postings = context.look_ahead().field("postings").exists();
        let Ok(ledger) = context.data::<SharedLedger>() else {
            return Ok(Vec::new());
        };
        let service = ledger.read().await;
        let read_model = service.read_model();
        let found = transaction_identifiers.iter().map(|identifier| {
            let held = read_model.transaction(&identifier.0)?;
            Some(transaction_to_graphql(
                read_model,
                &held.transaction,
                held.transaction_identifier.clone(),
                with_postings,
            ))
        });
        Ok(found.collect())
    }

    /// Look up a single transaction by its content hash: that very version,
    /// changed since or not.
    async fn transaction(
        &self,
        context: &Context<'_>,
        #[graphql(name = "txid")] transaction_identifier: TransactionIdentifier,
    ) -> Option<Transaction> {
        if let Ok(ledger) = context.data::<SharedLedger>() {
            let service = ledger.read().await;
            // The DAG is keyed by content id, so the id that found the
            // directive IS its content id — no need to re-hash it (M-45).
            if let Some(ledger::model::Directive::Transaction(transaction)) =
                service.get_directive(&transaction_identifier.0)
            {
                return Some(transaction_to_graphql(
                    service.read_model(),
                    transaction,
                    transaction_identifier.0,
                    true,
                ));
            }
        }
        None
    }

    /// Look up an account's balances.
    ///
    /// With `at` set this replays every transaction (`balances_at`) — a full
    /// ledger scan — so it carries the heavy weight in that form only; the
    /// current-balance lookup stays cheap for legitimate multi-account batches.
    #[graphql(
        complexity = "if at.is_some() { selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity) } else { 1 + child_complexity }"
    )]
    async fn account(
        &self,
        context: &Context<'_>,
        name: String,
        at: Option<DateScalar>,
    ) -> async_graphql::Result<Option<AccountBalance>> {
        if let Ok(ledger) = context.data::<SharedLedger>() {
            let service = ledger.read().await;
            let entry = service
                .read_model()
                .try_account_balance(&name, at.map(|date| date.0))
                .map_err(|error| out_of_range_error("account", error))?;
            return Ok(entry.as_ref().map(account_balance_to_graphql));
        }
        Ok(None)
    }

    /// Every account of the ledger with an `open`, sorted by name, whether or
    /// not it holds a posting (`docs/build-log/006-list-accounts`).
    ///
    /// Read off the account state the write rules use, which is rebuilt
    /// whenever a record is quarantined: an account whose only `open` is
    /// quarantined is not listed, and a bare `close` (no `open`) is not
    /// either. For one account's balances, see `account(name:)`.
    ///
    /// Carries the heavy weight like the other reports (M-45): it walks every
    /// account, and the weight rations aliased copies of it per request.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn accounts(&self, context: &Context<'_>) -> Vec<Account> {
        let Ok(ledger) = context.data::<SharedLedger>() else {
            return Vec::new();
        };
        let service = ledger.read().await;
        // 011 unit 3: every account's metadata, folded once for the list.
        let mut metadata =
            crate::account_metadata::current(service.dag().account_metadata_records());
        service
            .accounts()
            .summaries()
            .into_iter()
            .map(|summary| Account {
                metadata: metadata
                    .remove(&summary.name)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(key, value)| MetadataEntry { key, value })
                    .collect(),
                name: summary.name,
                opened_on: DateScalar(summary.opened_on),
                closed_on: summary.closed_on.map(DateScalar),
                currencies: summary.currencies,
            })
            .collect()
    }

    /// One account's lines (011 unit 6) in the order every node shares (date,
    /// then lamport, then txid, then the line's place), newest first unless
    /// `oldestFirst`, from `from` to `to` if given, keeping only the rows
    /// matching every `where` (a line's own key decides; without it, the
    /// entry's) and, with `cleared` (019 unit 2), only the lines whose status
    /// is one of those given (null or an empty list: every line), paged
    /// after the filters. Each row carries the account's
    /// balance just after it, from its first entry, whatever the filters.
    /// With `subaccounts` (unit 6b), also the lines of every account under
    /// `account` (`Income:Sales` takes `Income:Sales:Online`, not
    /// `Income:SalesTax`; give it without a trailing `:`), grouped by account
    /// in tree order (by name, part by part: each account's sub-accounts
    /// follow it), each row with its own account and that account's balance;
    /// the filters, the paging and the total run over them all. Weighed like
    /// `journal`. Any key.
    #[graphql(complexity = "journal_complexity(limit, child_complexity)")]
    #[allow(clippy::too_many_arguments)]
    async fn register(
        &self,
        context: &Context<'_>,
        account: String,
        #[graphql(default)] subaccounts: bool,
        from: Option<DateScalar>,
        to: Option<DateScalar>,
        #[graphql(name = "where", default)] matches: Vec<super::types::MetadataMatch>,
        cleared: Option<Vec<ClearedStatus>>,
        #[graphql(default)] oldest_first: bool,
        #[graphql(default = 100)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> async_graphql::Result<Vec<super::types::RegisterRow>> {
        super::register::register(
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
        .await
    }

    /// Where an account stands against the bank's statements (020), and
    /// what a statement comes to: for `account`, an `Assets:` or a
    /// `Liabilities:` account, in `currency` (needed only when the account
    /// has lines in more than one, or none yet). Always: the date and the
    /// ending balance of its last reconciliation, and what its reconciled
    /// lines come to now, which is where the next statement begins. With
    /// `statementDate`: the lines a statement of that date takes, the
    /// payments and the deposits apart, and the cleared balance; with
    /// `endingBalance` too, the difference. The lines are those
    /// `reconcileAccount` would take with the same `statementDate` and
    /// `leaveOut`: the account's cleared, not reconciled lines of entries
    /// dated on or before it, a line a bank row was matched to only if the
    /// bank's own date is on or before it too. So a client that ticks a
    /// line (`setCleared`) and asks again reads the statement's sums, and
    /// `reconcileAccount` finishes when `difference` is zero, unless it
    /// refuses the statement for its date or for more than 20,000 lines
    /// (the two counts say how many). Refused as
    /// `reconcileAccount` is for the account and the currency
    /// (`NO_SUCH_ACCOUNT`, `NOT_A_CLEARABLE_ACCOUNT`, `CURRENCY_NEEDED`,
    /// `CURRENCY_NOT_HELD`, `INVALID_INPUT`); it says nothing of the
    /// statement's date. Any key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn reconciling(
        &self,
        context: &Context<'_>,
        account: String,
        currency: Option<String>,
        statement_date: Option<DateScalar>,
        ending_balance: Option<super::scalars::DecimalScalar>,
        leave_out: Option<Vec<super::reconciliation::StatementLineInput>>,
    ) -> async_graphql::Result<super::reconciliation::Reconciling> {
        super::reconciliation::reconciling(
            context,
            account,
            currency,
            statement_date,
            ending_balance,
            leave_out.unwrap_or_default(),
        )
        .await
    }

    /// The reconciliations of `account` (022 unit 2), in `currency`, or in
    /// every currency when it is null: the latest first, by the rule that
    /// says an account's last statement, undone ones too (`undone`). Empty
    /// for an account never reconciled. Any key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn reconciliations(
        &self,
        context: &Context<'_>,
        account: String,
        currency: Option<String>,
    ) -> async_graphql::Result<Vec<super::reconciliation::Reconciliation>> {
        super::reconciliation_history::reconciliations(context, account, currency).await
    }

    /// Each account's last reconciliation in each currency (022 unit 2),
    /// undone ones passed over, as `reconciling { lastReconciliation }` says
    /// it: by account, then currency. An account whose every
    /// reconciliation is undone isn't listed. Any key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn last_statements(
        &self,
        context: &Context<'_>,
    ) -> async_graphql::Result<Vec<super::reconciliation::Reconciliation>> {
        super::reconciliation_history::last_statements(context).await
    }

    /// One reconciliation's report (022 unit 2): the reconciliation, each
    /// line it named as the books have it now, and what changed of them
    /// since it was finished, undone or not. Null: this server holds no
    /// reconciliation `id`. Any key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn reconciliation(
        &self,
        context: &Context<'_>,
        #[graphql(name = "id")] identifier: String,
    ) -> async_graphql::Result<Option<super::reconciliation_history::ReconciliationReport>> {
        super::reconciliation_history::reconciliation(context, identifier).await
    }

    /// The date the company's books are closed through (023): nothing
    /// dated on or before it can be added, changed or taken away. Null:
    /// every period open. Any key.
    async fn closing_date(
        &self,
        context: &Context<'_>,
    ) -> async_graphql::Result<Option<super::scalars::DateScalar>> {
        super::closing::closing_date(context).await
    }

    /// Every move of the closing date (023), the latest first: what it
    /// closed through, the date before it, who and when. Any key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn closing_date_history(
        &self,
        context: &Context<'_>,
    ) -> async_graphql::Result<Vec<super::closing::ClosingDateChange>> {
        super::closing::closing_date_history(context).await
    }

    /// How many changes were made in a closed period (023 unit 2): dated on
    /// or before the closing date in force when they were written, by a
    /// server that was apart or still on 0.11.0. `closedPeriodExceptions`
    /// lists them. Any key. Heavy, as the list: it reads the same records.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn closed_period_exception_count(
        &self,
        context: &Context<'_>,
    ) -> async_graphql::Result<usize> {
        super::closing::closed_period_exception_count(context).await
    }

    /// The changes made in a closed period (023 unit 2), the latest written
    /// first: entries added, edited, voided, deleted or restored, and
    /// accounts opened or closed, each with the date the books were closed
    /// through when it was written. A change typed into a `.bean` without a
    /// time is never one. Any key.
    #[graphql(complexity = "journal_complexity(limit, child_complexity)")]
    async fn closed_period_exceptions(
        &self,
        context: &Context<'_>,
        #[graphql(default = 100)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> async_graphql::Result<super::closing::ClosedPeriodExceptionPage> {
        super::closing::closed_period_exceptions(context, limit, offset).await
    }

    /// `register`'s page and how many rows its filters match before `limit`
    /// and `offset` (011 unit 13), from one read of the books, so the total
    /// always matches the page. Weighed like `journal`. Any key.
    #[graphql(complexity = "journal_complexity(limit, child_complexity)")]
    #[allow(clippy::too_many_arguments)]
    async fn register_page(
        &self,
        context: &Context<'_>,
        account: String,
        #[graphql(default)] subaccounts: bool,
        from: Option<DateScalar>,
        to: Option<DateScalar>,
        #[graphql(name = "where", default)] matches: Vec<super::types::MetadataMatch>,
        cleared: Option<Vec<ClearedStatus>>,
        #[graphql(default)] oldest_first: bool,
        #[graphql(default = 100)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> async_graphql::Result<super::types::RegisterPage> {
        super::register::register_page(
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
        .await
    }

    /// The UI's records of `type` (011 unit 5), in the order the access and
    /// label records fold in (lamport, then content id), paged; weighed like
    /// `journal`. Any key.
    #[graphql(complexity = "journal_complexity(limit, child_complexity)")]
    async fn records(
        &self,
        context: &Context<'_>,
        #[graphql(name = "type")] record_type: String,
        #[graphql(default = 100)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> Vec<super::types::LedgerRecord> {
        super::record::records(context, record_type, limit, offset).await
    }

    /// Who is calling and what they may do here, and the company's name and
    /// label (011 unit 2): what a UI signs in with. Any key.
    async fn me(&self, context: &Context<'_>) -> async_graphql::Result<super::me::Me> {
        super::me::me(context).await
    }

    /// Everyone who has access to this mesh's API, by user id: name, role and
    /// expiry (`docs/build-log/002-users-and-roles`) — never a key or its hash.
    /// Admin only.
    async fn access_list(
        &self,
        context: &Context<'_>,
    ) -> async_graphql::Result<Vec<super::access::PersonAccess>> {
        super::access::access_list(context).await
    }

    /// The logins set up on this server (`docs/build-log/013-sign-in`): the
    /// email, whether a password is set, a setup code's lapse and how many
    /// sessions are live; never a hash. Admin only.
    async fn logins(
        &self,
        context: &Context<'_>,
    ) -> async_graphql::Result<Vec<super::logins::PersonLogin>> {
        super::logins::logins(context).await
    }

    /// The cap on a session's length on this server, in hours from when it
    /// began; none, no cap (013, `setSessionLimit`). Admin only.
    async fn session_limit(&self, context: &Context<'_>) -> async_graphql::Result<Option<i32>> {
        super::logins::session_limit(context).await
    }

    /// The banks connected through Plaid (007), on the node that holds this
    /// ledger's connections: institution, accounts, last digits. Never a
    /// token. None on any other node (017 unit 4; `me.bankFeed`).
    async fn connected_banks(
        &self,
        context: &Context<'_>,
    ) -> async_graphql::Result<Vec<super::plaid::ConnectedBank>> {
        super::plaid::connected_banks(context).await
    }

    /// The bank transactions waiting in this ledger's bank inbox (008), to be
    /// booked by a bookkeeper: of bank `itemId`, or of every bank, and of
    /// bank account `accountId` when given (011 unit 2d), and of the bank
    /// accounts mapped to `ledgerAccount` now when given (017 unit 4);
    /// oldest first, `first` of them (at most 1000) from `offset`; with how
    /// many wait in each account (`waitingByAccount`), whatever `accountId`,
    /// `ledgerAccount` and `source`. With `source` (017 unit 5b), only a
    /// bank feed's rows (`FEED`) or only the statements' (`FILE`): with
    /// `ledgerAccount`, the page of an account's statements alone. With
    /// `suggested` (018 unit 4), only the rows that have a suggested match
    /// (`suggestedMatches`), and `total` counts those; `waitingByAccount`
    /// counts every row all the same. No bank feed's row on a server that
    /// doesn't hold the company's bank connections (`me.bankFeed`). A write
    /// key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    #[allow(clippy::too_many_arguments)]
    async fn bank_inbox(
        &self,
        context: &Context<'_>,
        #[graphql(name = "itemId")] item_identifier: Option<String>,
        #[graphql(name = "accountId")] account_identifier: Option<String>,
        ledger_account: Option<String>,
        source: Option<super::statements::InboxSource>,
        #[graphql(default)] suggested: bool,
        #[graphql(default = 200)] first: u32,
        #[graphql(default = 0)] offset: u32,
    ) -> async_graphql::Result<super::bank_inbox::BankInboxPage> {
        let asked = super::bank_inbox::InboxAsked {
            item_identifier,
            account_identifier,
            ledger_account,
            source,
            suggested,
        };
        super::bank_inbox::bank_inbox(context, asked, first as usize, offset as usize).await
    }

    /// Every entry in the books the row `transactionId` of the bank inbox
    /// could be matched to (018 unit 4), for a person who looks for one
    /// `suggestedMatches` didn't offer: of any date, or dated `from` to
    /// `to` (each included), and with `search`, those whose payee or
    /// narration holds it, whatever the case. Each is an entry
    /// `matchBankTransactions` would take with the row. The nearest to the
    /// row's date first, then in the journal's order; `first` of them (at
    /// most 1000) from `offset`, with how many there are. Refused:
    /// `NOT_IN_INBOX` (no such row waits here: booked, matched or ignored
    /// since, or another server's), `ACCOUNT_NOT_MAPPED` (a bank feed's row
    /// whose bank account is mapped to no ledger account now). A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    #[allow(clippy::too_many_arguments)]
    async fn bank_match_candidates(
        &self,
        context: &Context<'_>,
        #[graphql(name = "transactionId")] transaction_identifier: String,
        from: Option<DateScalar>,
        to: Option<DateScalar>,
        search: Option<String>,
        #[graphql(default = 50)] first: u32,
        #[graphql(default = 0)] offset: u32,
    ) -> async_graphql::Result<super::bank_matching::BankMatchCandidates> {
        let narrowed = super::match_candidates::Narrowed {
            from: from.map(|date| date.0),
            to: to.map(|date| date.0),
            search: search.as_deref(),
        };
        let page = (first as usize, offset as usize);
        super::bank_matching::bank_match_candidates(
            context,
            &transaction_identifier,
            &narrowed,
            page,
        )
        .await
    }

    /// The bank statements uploaded on this server (017 unit 5a), of
    /// `ledgerAccount` or of every account, the latest first, each with who
    /// sent it and how many of its rows still wait. A ledger account with
    /// an upload is a manual bank account. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    async fn statement_uploads(
        &self,
        context: &Context<'_>,
        ledger_account: Option<String>,
    ) -> async_graphql::Result<Vec<super::statements::StatementUpload>> {
        super::statements::statement_uploads(context, ledger_account).await
    }

    /// The transactions ignored in this ledger's bank inbox (011, the UI's
    /// item 1): of bank `itemId`, or of every bank, and of bank account
    /// `accountId` when given (unit 2d; an ignore an older node wrote kept no
    /// account, and is listed only without it), and of the bank accounts
    /// mapped to `ledgerAccount` now when given (017 unit 4); the latest
    /// ignored first, `first` of them (at most 1000) from `offset`, each
    /// with who ignored it, when and why, and the transaction as it waited;
    /// with `source` (017 unit 5b), only a bank feed's or only the
    /// statements'. No bank feed's row on a server that doesn't hold the
    /// company's bank connections. A write key.
    #[graphql(complexity = "selection_weight(HEAVY_RESOLVER_COMPLEXITY, child_complexity)")]
    #[allow(clippy::too_many_arguments)]
    async fn ignored_bank_transactions(
        &self,
        context: &Context<'_>,
        #[graphql(name = "itemId")] item_identifier: Option<String>,
        #[graphql(name = "accountId")] account_identifier: Option<String>,
        ledger_account: Option<String>,
        source: Option<super::statements::InboxSource>,
        #[graphql(default = 200)] first: u32,
        #[graphql(default = 0)] offset: u32,
    ) -> async_graphql::Result<super::bank_inbox::IgnoredBankPage> {
        super::bank_inbox::ignored_bank_transactions(
            context,
            item_identifier,
            account_identifier,
            ledger_account,
            source,
            first as usize,
            offset as usize,
        )
        .await
    }

    /// Verify DAG integrity and balance assertions (FR-5 AC1, §3.6).
    ///
    /// `ok`/`errors` cover the structural checks — content hashes (I5), parent
    /// links (I8), acyclicity. `balanceAssertions` reports every `balance`
    /// directive in the ledger evaluated against the read model (M-08): before
    /// this wiring those directives were stored and never checked, so a false
    /// claim — hand-edited or gossiped in by an allowlisted peer — read as
    /// verified. Evaluation is read-only: a failing assertion is surfaced, not
    /// used to reject or adjust anything, and it does not clear `ok`.
    ///
    /// Carries [`VERIFY_COMPLEXITY`] rather than the flat heavy-resolver weight
    /// (M-23): it hashes every directive and sweeps every posting, which is
    /// tens of ordinary ledger scans even now that it is linear again.
    #[graphql(complexity = "selection_weight(VERIFY_COMPLEXITY, child_complexity)")]
    async fn verify(&self, context: &Context<'_>) -> VerifyResult {
        if let Ok(ledger) = context.data::<SharedLedger>() {
            // Still computed under the read guard, deliberately (M-23, residual).
            //
            // `tokio::sync::RwLock` is write-preferring, so a long read here
            // makes writers wait. The stall is what M-23 fixed — the pass is
            // linear now, hundreds of milliseconds rather than tens of minutes
            // — but the work is still *on* the lock, and the 408 timeout drops
            // the response, not the work.
            //
            // Getting it off the lock needs a snapshot the guard can outlive,
            // and `LedgerService` hands out `&LedgerDag` / `&ReadModel` only.
            // The two ways to do it from here are both worse than the stall:
            // cloning the DAG and read model is O(ledger) allocation per call,
            // and `MAXIMUM_VERIFY_PER_REQUEST` of those concurrently is a fresh
            // memory DoS; `block_in_place` frees the worker thread but keeps
            // the lock, so writers are no better off, and it panics outright on
            // a current-thread runtime. The real fix is `LedgerService` holding
            // its DAG and read model behind `Arc` so a reader can clone the
            // handle and drop the guard — a `ledger::service` change, out of scope
            // for this task and left for the pass that owns that file.
            let service = ledger.read().await;
            let report = ledger::verify::verify_dag(service.dag(), service.read_model());
            // T88 / L-103: capped like `errors`, with the full count beside it.
            let (quarantined, quarantined_total) =
                service.quarantined_identifiers_capped(MAXIMUM_LISTED_QUARANTINED);
            VerifyResult {
                ok: report.ok,
                nodes_checked: report.nodes_checked as i32,
                errors: report
                    .errors
                    .iter()
                    .map(|error| error.to_string())
                    .collect(),
                truncated: i32::try_from(report.truncated).unwrap_or(i32::MAX),
                balance_assertions: assertion_report(&report.assertions),
                quarantined,
                quarantined_total: i32::try_from(quarantined_total).unwrap_or(i32::MAX),
                unparsable_blocks: i32::try_from(service.unparsable_block_count())
                    .unwrap_or(i32::MAX),
            }
        } else {
            VerifyResult {
                ok: true,
                nodes_checked: 0,
                errors: Vec::new(),
                truncated: 0,
                balance_assertions: assertion_report(&Default::default()),
                quarantined: Vec::new(),
                quarantined_total: 0,
                unparsable_blocks: 0,
            }
        }
    }

    /// Node health status (§2.9 / FR-6 AC1).
    async fn health(&self, context: &Context<'_>) -> HealthStatus {
        let heads = if let Ok(ledger) = context.data::<SharedLedger>() {
            let service = ledger.read().await;
            service.head_count() as i32
        } else {
            0
        };
        let peer_count = if let Ok(registry) = context.data::<p2p::node::PeerRegistry>() {
            registry.count() as i32
        } else {
            0
        };
        HealthStatus {
            status: "ok".to_owned(),
            heads,
            peers: peer_count,
            version: env!("CARGO_PKG_VERSION").to_owned(),
        }
    }

    /// Currently-connected peers (FR-6 AC2).
    ///
    /// Membership only: the per-peer `heads` list this used to return was
    /// always empty (see [`Peer`]).
    async fn peers(&self, context: &Context<'_>) -> Vec<Peer> {
        if let Ok(registry) = context.data::<p2p::node::PeerRegistry>() {
            registry
                .list()
                .into_iter()
                .map(|peer| Peer {
                    identifier: peer.identifier,
                })
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Every server this company syncs with (011 unit 15), in the order of
    /// this node's settings, connected or not; none with P2P off. Their
    /// `addresses` are for an admin's key or the operator's.
    async fn mesh_peers(&self, context: &Context<'_>) -> Vec<crate::mesh_peers::MeshPeer> {
        let is_admin = context
            .data::<crate::access_control::Caller>()
            .is_ok_and(|caller| caller.role == crate::access_control::Role::Admin);
        context
            .data_opt::<crate::mesh_peers::MeshPeers>()
            .map(|peers| peers.list(is_admin))
            .unwrap_or_default()
    }
}

/// The error a report resolver returns for a figure no `Decimal` can hold
/// (T76). Unreachable while every summed amount is inside the amount cap —
/// every total then fits at scale 0 — so it is logged loudly and surfaced as
/// a generic internal error rather than a client-facing code.
pub(super) fn out_of_range_error(
    resolver: &'static str,
    error: ledger::read_model::OutOfRange,
) -> async_graphql::Error {
    tracing::error!(
        resolver,
        %error,
        "a report figure is out of range for any Decimal; this should be unreachable \
         inside the amount cap (T76)"
    );
    async_graphql::Error::new("internal error")
}

/// The most periods or dates one `incomeStatements` or `balanceSheets` takes
/// (011 unit 12): a week per column over a year, or a month over five years,
/// each with *Compare to* and a total.
pub(crate) const MAXIMUM_REPORT_PERIODS: usize = 120;

/// `INVALID_PERIOD` for a period whose `from` is after its `to`, before the
/// books are read (011 unit 12b's review): a statement of cash flows has
/// no answer for one. Its cash at the end would be the balance the day before
/// `from`, a later day than `to`.
fn refuse_inverted_periods(periods: &[PeriodInput]) -> async_graphql::Result<()> {
    let Some((index, period)) = periods
        .iter()
        .enumerate()
        .find(|(_, period)| period.from.0 > period.to.0)
    else {
        return Ok(());
    };
    Err(async_graphql::Error::new(format!(
        "period {index} ends before it starts: {} to {}",
        period.from.0, period.to.0
    ))
    .extend_with(|_, extension| extension.set("code", "INVALID_PERIOD")))
}

/// `TOO_MANY_PERIODS` for a call asking more than [`MAXIMUM_REPORT_PERIODS`],
/// before the books are read.
fn refuse_too_many_periods(asked: usize) -> async_graphql::Result<()> {
    if asked <= MAXIMUM_REPORT_PERIODS {
        return Ok(());
    }
    Err(async_graphql::Error::new(format!(
        "at most {MAXIMUM_REPORT_PERIODS} periods or dates in one call; this asked for {asked}"
    ))
    .extend_with(|_, extension| extension.set("code", "TOO_MANY_PERIODS")))
}

/// Each ledger account a bank account is mapped to on this node, and that
/// bank account's Plaid kind (`depository`, `credit`, …), for the statement
/// of cash flows (011 unit 12b). Empty without Plaid; a store that can't be
/// read is logged and treated as no mapping, so the report still answers.
async fn mapped_bank_kinds(context: &Context<'_>) -> HashMap<String, String> {
    let Some(plaid) = context.data_opt::<std::sync::Arc<crate::plaid::PlaidService>>() else {
        return HashMap::new();
    };
    match plaid.connections().await {
        Ok(connections) => crate::cash_flow::bank_kinds(
            connections
                .into_iter()
                .flat_map(|connection| connection.accounts)
                .filter_map(|account| Some((account.ledger_account?, account.kind))),
        ),
        Err(error) => {
            tracing::warn!(%error, "the bank mappings don't read: the statement of cash flows sorts without them");
            HashMap::new()
        }
    }
}

/// [`out_of_range_error`] for one of several periods (011 unit 12): the whole
/// field is refused, and the log names the period.
fn period_out_of_range_error(
    resolver: &'static str,
    period: usize,
    error: ledger::read_model::OutOfRange,
) -> async_graphql::Error {
    tracing::error!(
        resolver,
        period,
        %error,
        "a report figure is out of range for any Decimal; this should be unreachable \
         inside the amount cap (T76)"
    );
    async_graphql::Error::new("internal error")
}

/// A currency → figure map as GraphQL amounts.
pub(super) fn amounts_to_graphql(balances: &ledger::read_model::CurrencyBalances) -> Vec<Amount> {
    balances
        .iter()
        .map(|(currency, amount)| Amount {
            number: DecimalScalar(*amount),
            currency: currency.clone(),
        })
        .collect()
}

/// One account's balances as their GraphQL shape.
fn account_balance_to_graphql(entry: &ledger::read_model::AccountBalanceEntry) -> AccountBalance {
    AccountBalance {
        account: entry.account.clone(),
        balances: amounts_to_graphql(&entry.balances),
        exact: entry.exact,
    }
}

pub(super) fn account_balances_to_graphql(
    entries: &[ledger::read_model::AccountBalanceEntry],
) -> Vec<AccountBalance> {
    entries.iter().map(account_balance_to_graphql).collect()
}

/// Convert the ledger's balance-assertion summary to its GraphQL shape (M-08).
///
/// Only the failures carry per-assertion detail; the counts cover the rest, so
/// a client can alert on `failed` without pulling the whole list.
fn assertion_report(summary: &ledger::verify::BalanceAssertionSummary) -> BalanceAssertionReport {
    BalanceAssertionReport {
        evaluated: summary.evaluated as i32,
        passed: summary.passed() as i32,
        failed: summary.failures.len() as i32,
        ok: summary.ok(),
        failures: summary
            .failures
            .iter()
            .map(|failure| BalanceAssertionFailure {
                account: failure.account.clone(),
                date: DateScalar(failure.date),
                expected: DecimalScalar(failure.expected),
                actual: DecimalScalar(failure.actual),
                actual_exact: failure.actual_exact,
                currency: failure.currency.clone(),
            })
            .collect(),
    }
}

/// Convert a domain Transaction whose content id the caller already holds
/// (M-45).
///
/// `txid` must be `txn`'s content id — the read model's `IndexedTransaction`
/// and the DAG's key both are. With `with_postings` false the `postings` list
/// is left empty: pass it only when the query does not select the field.
/// `read_model` holds the transaction, and says which entry it is of (014).
pub fn transaction_to_graphql(
    read_model: &ledger::read_model::ReadModel,
    transaction: &ledger::model::Transaction,
    transaction_identifier: String,
    with_postings: bool,
) -> Transaction {
    let entry_identifier = read_model.entry_identifier(&transaction_identifier);
    let cleared = if with_postings {
        read_model.cleared_lines(&transaction_identifier)
    } else {
        Vec::new()
    };
    Transaction {
        entry_identifier: TransactionIdentifier(entry_identifier.to_owned()),
        current: read_model.counts(&transaction_identifier),
        voided: ledger::corrections::is_voided(transaction),
        deleted_version: false,
        transaction_identifier: TransactionIdentifier(transaction_identifier),
        date: DateScalar(transaction.date),
        flag: match transaction.flag {
            ledger::model::Flag::Complete => "*".to_owned(),
            ledger::model::Flag::Incomplete => "!".to_owned(),
        },
        payee: transaction.payee.clone(),
        narration: transaction.narration.clone(),
        tags: transaction.tags.clone(),
        links: transaction.links.clone(),
        postings: if with_postings {
            postings_to_graphql(transaction, &cleared)
        } else {
            Vec::new()
        },
        author: transaction
            .metadata
            .get("openledger-author")
            .cloned()
            .unwrap_or_default(),
        signature: transaction.metadata.get("openledger-signature").cloned(),
        entered_by: transaction
            .metadata
            .get(ledger::access_record::ENTERED_BY)
            .cloned(),
        entered_at: entered_at(&transaction.metadata),
        parents: transaction
            .metadata
            .get("openledger-parents")
            .map(|posting| {
                if posting.is_empty() {
                    vec![]
                } else {
                    posting
                        .split(',')
                        .map(|parent| TransactionIdentifier(parent.trim().to_owned()))
                        .collect()
                }
            })
            .unwrap_or_default(),
        metadata: shown_metadata(&transaction.metadata),
    }
}

/// When the record `metadata` is of was written: an entry's own time, or on a
/// reversal that of its change.
fn entered_at(metadata: &ledger::model::Metadata) -> Option<String> {
    let of_the_change = || {
        metadata
            .get(ledger::corrections::CORRECTED_AT)
            .map(String::as_str)
            .filter(|at| ledger::access_record::is_time(at))
    };
    ledger::access_record::entered_at(metadata)
        .or_else(of_the_change)
        .map(str::to_owned)
}

/// `metadata` as a client reads it (011 units 3 and 4): every key but the
/// node's own (`openledger-…`), sorted by key.
pub(super) fn shown_metadata(metadata: &ledger::model::Metadata) -> Vec<MetadataEntry> {
    metadata
        .iter()
        .filter(|(key, _)| !key.starts_with("openledger-"))
        .map(|(key, value)| MetadataEntry {
            key: key.clone(),
            value: value.clone(),
        })
        .collect()
}

/// The lines of `transaction` as the API shows them, each one that is a
/// bank's marked (014 unit 4a, 018): by the books' one rule,
/// [`ledger::corrections::bank_lines`]. `cleared` says which are cleared
/// (019) or reconciled (020), as
/// [`ledger::read_model::ReadModel::cleared_lines`] gives them; a line it
/// doesn't reach is neither.
pub(super) fn postings_to_graphql(
    transaction: &ledger::model::Transaction,
    cleared: &[ledger::cleared_record::LineStatus],
) -> Vec<Posting> {
    let postings = transaction.postings.iter().map(posting_to_graphql);
    let mut postings: Vec<Posting> = postings.collect();
    for (shown, status) in postings.iter_mut().zip(cleared) {
        shown.cleared = ClearedStatus::of(*status);
    }
    for line in ledger::corrections::bank_lines(transaction) {
        if let Some(shown) = postings.get_mut(line.place) {
            shown.bank_line = true;
        }
    }
    postings
}

/// Convert one domain posting to its GraphQL shape.
pub(super) fn posting_to_graphql(posting: &ledger::model::Posting) -> Posting {
    let graphql_amount = posting.amount.as_ref().map(|amount| Amount {
        number: DecimalScalar(amount.number),
        currency: amount.currency.clone(),
    });
    Posting {
        account: posting.account.clone(),
        amount: graphql_amount.unwrap_or(Amount {
            number: DecimalScalar(Decimal::ZERO),
            currency: String::new(),
        }),
        cost: posting.cost.as_ref().and_then(|cost| {
            cost.amount.as_ref().map(|amount| Amount {
                number: DecimalScalar(amount.number),
                currency: amount.currency.clone(),
            })
        }),
        price: posting
            .price
            .as_ref()
            .map(|price_specification| match price_specification {
                ledger::model::PriceSpecification::Unit(amount)
                | ledger::model::PriceSpecification::Total(amount) => Amount {
                    number: DecimalScalar(amount.number),
                    currency: amount.currency.clone(),
                },
            }),
        metadata: shown_metadata(&posting.metadata),
        bank_line: false,
        cleared: ClearedStatus::NotCleared,
        total_price: matches!(
            posting.price,
            Some(ledger::model::PriceSpecification::Total(_))
        ),
    }
}

/// Rows per unit of `journal` weight (M-45).
const JOURNAL_ROWS_PER_WEIGHT_UNIT: usize = 100;

/// The `journal` field's complexity weight (M-45).
///
/// It used to be a flat [`HEAVY_RESOLVER_COMPLEXITY`], whatever the `limit`
/// and whatever the selection — so eight aliased `journal(limit: 10000)
/// { postings { … } }` cost exactly the 4096 budget and were admitted, every
/// alias resolving concurrently: against ~3,600 planted 1,000-posting
/// transactions, ~3.6M posting objects (~1.8 GB) per alias. Now it is
///
/// ```text
/// max(HEAVY_RESOLVER_COMPLEXITY, (limit / 100).max(1) × (1 + child_complexity))
/// ```
///
/// * The product charges the page: each hundred rows costs what one row's
///   selection costs. With the finding's selection (`postings { account
///   amount { number currency } }`, child complexity 5) a 10,000-row page
///   weighs 600 as measured on the real schema, so at most six such aliases
///   fit — seven or eight are refused. A whole-row selection (every scalar
///   plus postings with cost and price) weighs 2,200: one full page per
///   request.
/// * The [`HEAVY_RESOLVER_COMPLEXITY`] floor is the scan: the read model
///   filters EVERY transaction before it applies `limit`/`offset`, so even a
///   one-row page is one whole-ledger pass, and a small selection must never
///   make `journal` cheaper than it was — without the floor, twenty
///   `journal(limit: 10000) { txid }` would have fit where eight did before.
///
/// A dashboard page (`limit` ≤ a few hundred, any selection) stays at the
/// floor, so the documented "one of every report in a dashboard call" still
/// fits; pinned by the tests below against the real schema.
pub(super) fn journal_complexity(limit: i32, child_complexity: usize) -> usize {
    let hundreds = (clamp_journal_limit(limit) / JOURNAL_ROWS_PER_WEIGHT_UNIT).max(1);
    HEAVY_RESOLVER_COMPLEXITY.max(hundreds.saturating_mul(child_complexity.saturating_add(1)))
}

/// `journal`'s filters as the GraphQL arguments give them (011 unit 13).
struct JournalArguments {
    account: Option<String>,
    from: Option<DateScalar>,
    to: Option<DateScalar>,
    link: Option<String>,
    link_prefix: Option<String>,
    include_corrected: bool,
    bank_changed: bool,
    from_bank: bool,
    voided: bool,
}

/// The `plaid-` links of the entries the bank changed or withdrew since they
/// were booked (014 unit 4c): none on a server without the company's banks.
pub(super) fn bank_changed_links(context: &Context<'_>) -> std::collections::HashSet<String> {
    let Some(plaid) = context.data_opt::<std::sync::Arc<crate::plaid::PlaidService>>() else {
        return std::collections::HashSet::new();
    };
    let changes = plaid.bank_changes();
    let links = changes
        .keys()
        .map(|identifier| super::plaid::import_link(identifier));
    links.collect()
}

/// The page of the journal `filter` keeps and how many entries it matches,
/// from one read of the books (011 unit 13): `journal` and `journalPage`.
/// `link` and `link_prefix` are taken with or without their `^`.
async fn journal_page(
    context: &Context<'_>,
    filter: &JournalArguments,
    newest_first: bool,
    limit: i32,
    offset: i32,
    with_postings: bool,
) -> super::types::JournalPage {
    let Ok(ledger) = context.data::<SharedLedger>() else {
        return super::types::JournalPage {
            entries: Vec::new(),
            total: 0,
        };
    };
    let bank_changed = filter.bank_changed.then(|| bank_changed_links(context));
    let service = ledger.read().await;
    let page = service.read_model().journal_page(
        &ledger::read_model::JournalFilter {
            account: filter.account.as_deref(),
            from: filter.from.as_ref().map(|date| date.0),
            to: filter.to.as_ref().map(|date| date.0),
            link: filter
                .link
                .as_deref()
                .map(|link| link.strip_prefix('^').unwrap_or(link)),
            link_prefix: filter
                .link_prefix
                .as_deref()
                .map(|prefix| prefix.strip_prefix('^').unwrap_or(prefix)),
            include_corrected: filter.include_corrected,
            any_link: bank_changed.as_ref(),
            from_the_bank: filter.from_bank,
            voided: filter.voided,
        },
        newest_first,
        clamp_journal_limit(limit),
        clamp_journal_offset(offset),
    );
    // M-45: the read model already holds each row's content id; the old
    // path cloned the whole transaction and re-hashed it per row.
    super::types::JournalPage {
        entries: page
            .entries
            .into_iter()
            .map(|entry| {
                transaction_to_graphql(
                    service.read_model(),
                    &entry.transaction,
                    entry.transaction_identifier.clone(),
                    with_postings,
                )
            })
            .collect(),
        total: i32::try_from(page.total).unwrap_or(i32::MAX),
    }
}

/// Clamp GraphQL `limit` to `[0, MAXIMUM_JOURNAL_LIMIT]` before the `i32 as usize` cast.
pub(super) fn clamp_journal_limit(limit: i32) -> usize {
    limit.clamp(0, MAXIMUM_JOURNAL_LIMIT) as usize
}

/// Clamp GraphQL `offset` to a non-negative `usize`.
pub(super) fn clamp_journal_offset(offset: i32) -> usize {
    offset.max(0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphql::ExecuteAsOperator;

    #[test]
    fn test_clamp_journal_limit_default_range() {
        assert_eq!(clamp_journal_limit(100), 100);
        assert_eq!(clamp_journal_limit(0), 0);
        assert_eq!(clamp_journal_limit(MAXIMUM_JOURNAL_LIMIT), 10_000);
    }

    #[test]
    fn test_clamp_journal_limit_rejects_negative_and_huge() {
        assert_eq!(clamp_journal_limit(-1), 0);
        assert_eq!(clamp_journal_limit(i32::MIN), 0);
        assert_eq!(clamp_journal_limit(50_000), 10_000);
    }

    #[test]
    fn test_clamp_journal_offset_rejects_negative() {
        assert_eq!(clamp_journal_offset(0), 0);
        assert_eq!(clamp_journal_offset(25), 25);
        assert_eq!(clamp_journal_offset(-1), 0);
        assert_eq!(clamp_journal_offset(i32::MIN), 0);
    }

    // ── M-23: the `verify` complexity weight ─────────────────────────────

    /// M-23: the weight is pinned to the cost model it was derived from, so
    /// re-breaking the model fails a test rather than a comment.
    ///
    /// This is the whole point of the finding. The previous weight was
    /// justified by prose ("scan the ledger once") that T32 silently
    /// invalidated; nothing failed, and `verify` kept its one-scan weight while
    /// running O(assertions × transactions × postings). So the three things the
    /// weight rests on are asserted here:
    ///
    /// 1. the arithmetic — the weight *is* the budget divided by the rationed
    ///    call count, not an independently chosen number that can drift from
    ///    [`GRAPHQL_MAXIMUM_COMPLEXITY`];
    /// 2. the ordering — `verify` is weighted strictly above a one-scan
    ///    resolver, which is what the 34x–116x measurement says;
    /// 3. the **premise** — that the assertion pass is one ledger walk whose
    ///    cost a planted assertion count cannot multiply. If that regresses,
    ///    the pass is quadratic again and every number above is wrong.
    #[test]
    fn test_verify_complexity_matches_measured_cost_model() {
        // (1) The weight is the ration, not a magic number, and (2) `verify`
        // outweighs a one-scan resolver — it hashes every directive on top of
        // sweeping every posting. Both are `const`, so re-breaking them fails
        // the build and not merely this test.
        const {
            assert!(
                VERIFY_COMPLEXITY == GRAPHQL_MAXIMUM_COMPLEXITY / MAXIMUM_VERIFY_PER_REQUEST,
                "VERIFY_COMPLEXITY must stay derived from the budget it rations"
            );
            assert!(
                VERIFY_COMPLEXITY * MAXIMUM_VERIFY_PER_REQUEST <= GRAPHQL_MAXIMUM_COMPLEXITY,
                "the budget must actually admit MAX_VERIFY_PER_REQUEST verify calls"
            );
            assert!(
                VERIFY_COMPLEXITY * (MAXIMUM_VERIFY_PER_REQUEST + 1) > GRAPHQL_MAXIMUM_COMPLEXITY,
                "the budget must not admit more than MAX_VERIFY_PER_REQUEST verify calls"
            );
            assert!(
                VERIFY_COMPLEXITY >= 4 * HEAVY_RESOLVER_COMPLEXITY,
                "verify measured at ~34x-116x one ledger scan; it must not share \
                 the flat one-scan weight again (M-23)"
            );
        }

        // (3) The premise: one ledger walk, not one per assertion.
        //
        // A peer plants `balance` directives to supply the multiplier, so the
        // check holds the ledger fixed and varies only the number of
        // (account, date) pairs asked about — including 50,000 on an account
        // that does not exist, which is the cheapest thing to plant.
        let mut bean = String::from("2024-01-01 open Assets:Cash USD\n");
        bean.push_str("2024-01-01 open Equity:Opening USD\n");
        for index in 0..500 {
            bean.push_str(&format!(
                "2024-01-{:02} * \"txn {index}\"\n  Assets:Cash 1 USD\n  Equity:Opening -1 USD\n",
                index % 28 + 1
            ));
        }
        let directives = ledger::parse::parse_file(&bean).expect("fixture parses");
        let model = ledger::read_model::ReadModel::build(&directives);
        let at = chrono::NaiveDate::from_ymd_opt(2024, 1, 28).unwrap();

        let honest = [("Assets:Cash", at)];
        let planted: Vec<(&str, chrono::NaiveDate)> =
            std::iter::repeat_n(("Assets:Planted", at), 50_000).collect();

        let honest_cost = model.balances_at_dates(&honest).postings_visited;
        let planted_cost = model.balances_at_dates(&planted).postings_visited;

        assert_eq!(honest_cost, 1000, "500 transactions x 2 postings, one walk");
        assert_eq!(
            planted_cost, honest_cost,
            "50,000 planted assertions multiplied the ledger walk — `verify` is \
             quadratic again and VERIFY_COMPLEXITY no longer describes it (M-23)"
        );
    }

    /// M-23: the budget admits exactly [`MAXIMUM_VERIFY_PER_REQUEST`] `verify`
    /// calls, enforced before execution.
    ///
    /// The arithmetic above is necessary but not sufficient — async-graphql has
    /// to agree, and a future field-level change (children counted, a different
    /// attribute form) could quietly re-open alias batching without changing
    /// any constant.
    #[tokio::test]
    async fn test_verify_complexity_rations_calls_per_request() {
        async fn aliased_verify_count(count: usize) -> Vec<async_graphql::ServerError> {
            let schema = crate::graphql::build_schema();
            let mut query = String::from("{");
            for index in 0..count {
                query.push_str(&format!(" a{index}: verify {{ ok }}"));
            }
            query.push('}');
            schema.execute_as_operator(query).await.errors
        }

        let admitted = aliased_verify_count(MAXIMUM_VERIFY_PER_REQUEST).await;
        assert!(
            admitted.is_empty(),
            "{MAXIMUM_VERIFY_PER_REQUEST} verify calls must be admitted, got: {admitted:?}"
        );

        let rejected = aliased_verify_count(MAXIMUM_VERIFY_PER_REQUEST + 1).await;
        assert!(
            rejected
                .iter()
                .any(|error| error.message.to_lowercase().contains("complex")),
            "{} verify calls must be rejected on complexity, got: {rejected:?}",
            MAXIMUM_VERIFY_PER_REQUEST + 1
        );
    }

    /// 011 unit 12's review: a field of several periods costs several scans,
    /// so the budget admits one `incomeStatements` and one `balanceSheets` in
    /// a request, and refuses a third such field, as for `verify`.
    ///
    /// Bug-catch: WU-R202 (the fields weighed as one report, so eight of them,
    /// each up to ten reports' work, fit one request).
    #[tokio::test]
    async fn two_fields_of_several_periods_fit_a_request_and_three_do_not() {
        const {
            assert!(
                REPORT_PERIODS_COMPLEXITY * MAXIMUM_REPORT_PERIOD_FIELDS_PER_REQUEST
                    <= GRAPHQL_MAXIMUM_COMPLEXITY
            );
            assert!(
                REPORT_PERIODS_COMPLEXITY * (MAXIMUM_REPORT_PERIOD_FIELDS_PER_REQUEST + 1)
                    > GRAPHQL_MAXIMUM_COMPLEXITY
            );
        }
        let schema = crate::graphql::build_schema();
        let statements = r#"incomeStatements(periods: [{ from: "2024-01-01", to: "2024-12-31" }]) { net { currency } }"#;
        let sheets = r#"balanceSheets(dates: ["2024-12-31"]) { at }"#;

        let both = schema
            .execute_as_operator(format!("{{ {statements} {sheets} }}"))
            .await;
        assert!(both.errors.is_empty(), "one of each: {:?}", both.errors);

        let three = schema
            .execute_as_operator(format!("{{ {statements} {sheets} again: {sheets} }}"))
            .await;
        assert!(
            three
                .errors
                .iter()
                .any(|error| error.message.to_lowercase().contains("complex")),
            "a third must be refused on complexity, got: {:?}",
            three.errors
        );
    }

    /// M-23: re-weighting `verify` must not lock out a legitimate dashboard.
    ///
    /// `HEAVY_RESOLVER_COMPLEXITY`'s stated intent is that the budget leaves
    /// "room for one of every report in a dashboard call". Raising `verify`
    /// from 512 to `VERIFY_COMPLEXITY` spends that room, so the claim is
    /// checked rather than assumed: one `verify` plus one of each report is
    /// exactly the budget, and still passes.
    #[tokio::test]
    async fn test_verify_weight_still_admits_a_full_dashboard_call() {
        let schema = crate::graphql::build_schema();
        let result = schema
            .execute_as_operator(
                r#"{
                    verify { ok }
                    trialBalance(at: "2024-12-31") { totalDebit }
                    balanceSheet(at: "2024-12-31") { assets { account } }
                    incomeStatement(from: "2024-01-01", to: "2024-12-31") { net { currency } }
                    journal(limit: 10) { txid }
                }"#,
            )
            .await;
        assert!(
            result.errors.is_empty(),
            "a dashboard call (verify + one of each report) must stay within the \
             {GRAPHQL_MAXIMUM_COMPLEXITY} budget: {:?}",
            result.errors
        );
    }

    // ── M-45: `journal` is weighted by its page and selection ────────────

    /// The finding's selection: every posting with its amount.
    const POSTINGS_SELECTION: &str = "postings { account amount { number currency } }";

    /// The complexity async-graphql computes for `query` against the real
    /// schema (its `Analyzer` extension), or `None` if the query was refused.
    async fn measured_complexity(query: &str) -> Option<u64> {
        let schema = super::super::schema_builder(true)
            .extension(async_graphql::extensions::Analyzer)
            .finish();
        let response = schema.execute_as_operator(query).await;
        if !response.errors.is_empty() {
            return None;
        }
        let analyzer = response.extensions.get("analyzer")?;
        match analyzer.clone().into_json().ok()?.get("complexity")? {
            serde_json::Value::Number(number) => number.as_u64(),
            _ => None,
        }
    }

    async fn aliased(count: usize, field: &str) -> Vec<async_graphql::ServerError> {
        let mut query = String::from("{");
        for index in 0..count {
            query.push_str(&format!(" a{index}: {field}"));
        }
        query.push('}');
        crate::graphql::build_schema()
            .execute_as_operator(query)
            .await
            .errors
    }

    fn refused_on_complexity(errors: &[async_graphql::ServerError]) -> bool {
        errors
            .iter()
            .any(|error| error.message.to_lowercase().contains("complex"))
    }

    /// M-45 regression: eight aliased 10,000-row pages WITH postings were
    /// exactly the 4096 budget and admitted — ~14 GB of posting values per
    /// request against planted 1,000-posting transactions. Refused now, with
    /// the weights pinned as measured by the real schema.
    #[tokio::test]
    async fn m45_eight_aliased_full_journal_pages_with_postings_are_refused() {
        let page = format!("journal(limit: 10000) {{ {POSTINGS_SELECTION} }}");
        let weight = measured_complexity(&format!("{{ {page} }}"))
            .await
            .expect("one full page with postings is admitted");
        assert_eq!(
            weight,
            (MAXIMUM_JOURNAL_LIMIT as u64 / 100) * (1 + 5),
            "10,000 rows × (1 + postings {{ account amount {{ number currency }} }} = 5)"
        );
        assert!(8 * weight > GRAPHQL_MAXIMUM_COMPLEXITY as u64);

        let refused = aliased(8, &page).await;
        assert!(
            refused_on_complexity(&refused),
            "eight aliased journal(limit: 10000) with postings must be refused \
             on complexity (M-45), got: {refused:?}"
        );
    }

    /// 006 (`docs/build-log/006-list-accounts`): `accounts` walks every
    /// account and returns all of them, so it carries the heavy weight and
    /// the budget admits eight aliased copies per request, not the thousands
    /// a weight of one would (M-45's class: one request buying a planted
    /// chart of accounts many times over).
    ///
    /// Bug-catch: drop the complexity attribute and nine aliased `accounts`
    /// are admitted.
    #[tokio::test]
    async fn accounts_is_rationed_like_the_other_reports() {
        accounts_like_reports().await;
    }

    /// 023 unit 2 (found in review): `closedPeriodExceptionCount` reads the
    /// same records as the list, so the budget admits eight aliased copies,
    /// not thousands; and a full page of the list weighs by its rows, as
    /// `deletedEntries` does.
    ///
    /// Bug-catch: CP-R34 (the count weighed by the field), CP-R35 (the list
    /// weighed the same whatever its `limit`).
    #[tokio::test]
    async fn the_changes_in_a_closed_period_are_rationed_like_the_journal() {
        let per_request = GRAPHQL_MAXIMUM_COMPLEXITY / HEAVY_RESOLVER_COMPLEXITY;
        let admitted = aliased(per_request, "closedPeriodExceptionCount").await;
        assert!(
            !refused_on_complexity(&admitted),
            "{per_request}: {admitted:?}"
        );
        let refused = aliased(per_request + 1, "closedPeriodExceptionCount").await;
        assert!(
            refused_on_complexity(&refused),
            "{} aliased counts must be refused on complexity, got: {refused:?}",
            per_request + 1
        );

        let page = "closedPeriodExceptions(limit: 10000) { total rows { kind entryId \
                    txid date payee narration account enteredBy at closingDate } }";
        // Weighed flat, four would be half the budget: by their rows, they
        // are past it.
        let refused = aliased(per_request / 2, page).await;
        assert!(
            refused_on_complexity(&refused),
            "{} aliased 10,000-row pages must be refused on complexity, got: {refused:?}",
            per_request / 2
        );
        let small = "closedPeriodExceptions(limit: 100) { total rows { kind } }";
        let admitted = aliased(per_request, small).await;
        assert!(
            !refused_on_complexity(&admitted),
            "a page of 100 keeps the heavy floor: {admitted:?}"
        );
    }

    /// 011 unit 13 (found in review): `journalPage` and `registerPage`
    /// weigh as `journal` does — eight aliased full pages with postings are
    /// refused (M-45), and even a page of nothing but its `total`, which is
    /// one whole scan, is rationed like a report; `register` likewise
    /// (unit 6 left its weight unpinned).
    ///
    /// Bug-catch: CO-R85 (`deletedEntries` unweighed), WU-R123 (`journalPage` unweighed), WU-R124 (`registerPage`
    /// unweighed).
    #[tokio::test]
    async fn the_page_types_weigh_as_the_journal() {
        let full = format!("journalPage(limit: 10000) {{ entries {{ {POSTINGS_SELECTION} }} }}");
        let refused = aliased(8, &full).await;
        assert!(
            refused_on_complexity(&refused),
            "eight aliased full journal pages with postings: {refused:?}"
        );
        let per_request = GRAPHQL_MAXIMUM_COMPLEXITY / HEAVY_RESOLVER_COMPLEXITY;
        for field in [
            "journalPage { total }",
            "deletedEntries { total }",
            r#"registerPage(account: "Assets:Bank") { total }"#,
            r#"register(account: "Assets:Bank") { id }"#,
        ] {
            let admitted = aliased(per_request, field).await;
            assert!(admitted.is_empty(), "{per_request} × {field}: {admitted:?}");
            let refused = aliased(per_request + 1, field).await;
            assert!(
                refused_on_complexity(&refused),
                "{} × {field} must be refused on complexity, got: {refused:?}",
                per_request + 1
            );
        }
    }

    /// A field of the query or mutation root that answers objects.
    struct RootField {
        operation: &'static str,
        name: String,
        /// `name` and type.
        required_arguments: Vec<(String, String)>,
        /// A field of its answer that holds no other.
        leaf: String,
        /// How many fields it offers in all.
        offers: usize,
    }

    async fn root_fields() -> Vec<RootField> {
        use serde_json::Value;
        fn named(of: &Value) -> &str {
            match of["name"].as_str() {
                Some(name) => name,
                None => named(&of["ofType"]),
            }
        }
        fn written(of: &Value) -> String {
            match of["kind"].as_str() {
                Some("NON_NULL") => format!("{}!", written(&of["ofType"])),
                Some("LIST") => format!("[{}]", written(&of["ofType"])),
                _ => named(of).to_owned(),
            }
        }
        fn offered(types: &HashMap<&str, &Value>, name: &str) -> usize {
            types[name]["fields"].as_array().map_or(0, |fields| {
                let inside = |field: &Value| 1 + offered(types, named(&field["type"]));
                fields.iter().map(inside).sum::<usize>()
            })
        }
        const TYPE: &str =
            "{ kind name ofType { kind name ofType { kind name ofType { kind name } } } }";
        let query = format!(
            "{{ __schema {{ types {{ name fields {{ name type {TYPE} \
             args {{ name defaultValue type {TYPE} }} }} }} }} }}"
        );
        let response = crate::graphql::build_schema()
            .execute_as_operator(query)
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        let data = response.data.into_json().expect("JSON");
        let types: HashMap<&str, &Value> = data["__schema"]["types"]
            .as_array()
            .expect("types")
            .iter()
            .map(|of| (of["name"].as_str().expect("a name"), of))
            .collect();
        let mut found = Vec::new();
        for (operation, root) in [("query", "QueryRoot"), ("mutation", "MutationRoot")] {
            for field in types[root]["fields"].as_array().expect("fields") {
                let offers = offered(&types, named(&field["type"]));
                if offers == 0 {
                    continue;
                }
                let required = field["args"]
                    .as_array()
                    .expect("arguments")
                    .iter()
                    .filter(|argument| {
                        argument["type"]["kind"] == "NON_NULL" && argument["defaultValue"].is_null()
                    })
                    .map(|argument| {
                        (
                            argument["name"].as_str().expect("a name").to_owned(),
                            written(&argument["type"]),
                        )
                    })
                    .collect();
                let leaf = types[named(&field["type"])]["fields"]
                    .as_array()
                    .expect("fields")
                    .iter()
                    .find(|inside| offered(&types, named(&inside["type"])) == 0)
                    .expect("a field that holds no other");
                found.push(RootField {
                    operation,
                    name: field["name"].as_str().expect("a name").to_owned(),
                    required_arguments: required,
                    leaf: leaf["name"].as_str().expect("a name").to_owned(),
                    offers,
                });
            }
        }
        found
    }

    /// 011 unit 7c: no heavy field takes its selection for free. Each query and
    /// mutation that answers objects is refused with 600 fields selected, but
    /// for those named here: the light ones weigh one for each field, and the
    /// paged lists that for each hundred rows (M-45). The arguments are
    /// variables with no value: the weight is judged before they are read.
    ///
    /// Bug-catch: WU-R268 (a report's weight a constant again), WU-R269 (a
    /// mutation's), WU-R273 (`account`'s with a date).
    #[tokio::test]
    async fn no_heavy_field_takes_its_selection_for_free() {
        const CHARGED_BY_THE_FIELD: [&str; 16] = [
            "accessList",
            "account",
            "closedPeriodExceptions",
            "connectedBanks",
            "deletedEntries",
            "health",
            "journal",
            "journalPage",
            "logins",
            "me",
            "meshPeers",
            "peers",
            "records",
            "register",
            "registerPage",
            "transaction",
        ];
        let repeated = |field: &str| -> String {
            (0..600)
                .map(|alias| format!("a{alias}: {field} "))
                .collect()
        };
        let refused = async |query: String| {
            let response = crate::graphql::build_schema()
                .execute_as_operator(query)
                .await;
            refused_on_complexity(&response.errors)
        };
        let mut by_the_field = Vec::new();
        for field in root_fields().await {
            let (mut variables, mut arguments) = (String::new(), String::new());
            for (argument, of) in &field.required_arguments {
                variables.push_str(&format!("${argument}: {of} "));
                arguments.push_str(&format!("{argument}: ${argument} "));
            }
            if !arguments.is_empty() {
                variables = format!("({variables})");
                arguments = format!("({arguments})");
            }
            let (operation, name, selection) =
                (field.operation, &field.name, repeated(&field.leaf));
            let query = format!("{operation}{variables} {{ {name}{arguments} {{ {selection} }} }}");
            if !refused(query).await {
                by_the_field.push(field.name);
            }
        }
        by_the_field.sort();
        assert_eq!(by_the_field, CHARGED_BY_THE_FIELD);

        let at = r#"account(name: "Assets:Bank", at: "2024-12-31")"#;
        let selection = repeated("account");
        assert!(refused(format!("{{ {at} {{ {selection} }} }}")).await);
    }

    /// 011 unit 7c: an ordinary request weighs what it did. A heavy field's
    /// weight covers 63 selected fields, more than any field offers; the 64th
    /// weighs a 64th more.
    ///
    /// Bug-catch: WU-R270 (a selection charged from half as many fields).
    #[tokio::test]
    async fn everything_a_field_offers_fits_its_weight() {
        for field in root_fields().await {
            let (name, offers) = (field.name, field.offers);
            assert!(offers < super::super::SELECTION_SHARES, "{name}: {offers}");
        }
        for (field, weight) in [
            (
                r#"trialBalance(at: "2024-12-31")"#,
                HEAVY_RESOLVER_COMPLEXITY,
            ),
            (
                r#"balanceSheets(dates: ["2024-12-31"])"#,
                REPORT_PERIODS_COMPLEXITY,
            ),
        ] {
            for (selected, expected) in [(63, weight), (64, weight + weight / 64)] {
                let selection: String = (0..selected)
                    .map(|alias| format!("a{alias}: at "))
                    .collect();
                assert_eq!(
                    measured_complexity(&format!("{{ {field} {{ {selection} }} }}")).await,
                    Some(expected as u64),
                    "{field} with {selected} fields"
                );
            }
        }
    }

    async fn accounts_like_reports() {
        let per_request = GRAPHQL_MAXIMUM_COMPLEXITY / HEAVY_RESOLVER_COMPLEXITY;
        let admitted = aliased(per_request, "accounts { name }").await;
        assert!(admitted.is_empty(), "{per_request}: {admitted:?}");
        let refused = aliased(per_request + 1, "accounts { name }").await;
        assert!(
            refused_on_complexity(&refused),
            "{} aliased accounts must be refused on complexity, got: {refused:?}",
            per_request + 1
        );
    }

    /// M-45: the page weight must not undercut the scan it replaced. The read
    /// model filters every transaction before `limit`, so each `journal` is at
    /// least one whole-ledger pass — a tiny selection keeps the old weight
    /// and the old cap of eight per request.
    #[tokio::test]
    async fn m45_small_selection_keeps_the_heavy_scan_floor() {
        let tiny = "journal(limit: 10000) { txid }";
        assert_eq!(
            measured_complexity(&format!("{{ {tiny} }}")).await,
            Some(HEAVY_RESOLVER_COMPLEXITY as u64),
            "100 × (1 + 1) = 200 is under the floor; the floor applies"
        );
        assert!(
            aliased(8, tiny).await.is_empty(),
            "eight admitted, as before"
        );
        assert!(
            refused_on_complexity(&aliased(9, tiny).await),
            "a ninth is refused, as before — the fix must not raise the cap"
        );
    }

    /// M-45: a dashboard — `verify` plus one of every report plus a normal
    /// 100-row journal page with its postings — still fits the budget.
    #[tokio::test]
    async fn m45_dashboard_journal_page_with_postings_still_fits() {
        let query = format!(
            r#"{{
                verify {{ ok }}
                trialBalance(at: "2024-12-31") {{ totalDebit }}
                balanceSheet(at: "2024-12-31") {{ assets {{ account }} }}
                incomeStatement(from: "2024-01-01", to: "2024-12-31") {{ net {{ currency }} }}
                journal(limit: 100) {{ txid date narration {POSTINGS_SELECTION} }}
            }}"#
        );
        let errors = crate::graphql::build_schema()
            .execute_as_operator(query)
            .await
            .errors;
        assert!(
            errors.is_empty(),
            "a dashboard with a 100-row journal page must fit the \
             {GRAPHQL_MAXIMUM_COMPLEXITY} budget: {errors:?}"
        );
    }

    /// M-45: the resolvers hand out the content id the read model / DAG
    /// already hold instead of re-hashing — and it IS the content id — and
    /// `journal` materializes postings only when they are selected.
    #[tokio::test]
    async fn m45_journal_and_transaction_use_the_stored_transaction_identifier() {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(
            &bean_path,
            "2024-01-01 open Assets:Cash USD\n2024-01-01 open Equity:Opening USD\n\
             2024-01-02 * \"seed\"\n  Assets:Cash 10 USD\n  Equity:Opening -10 USD\n",
        )
        .unwrap();
        let service =
            ledger::service::LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let expected = service
            .read_model()
            .journal(None, None, None, 10, 0)
            .first()
            .map(|entry| {
                ledger::hash::compute_content_identifier(&ledger::model::Directive::Transaction(
                    entry.transaction.clone(),
                ))
            })
            .expect("one transaction");
        let ledger: SharedLedger = std::sync::Arc::new(tokio::sync::RwLock::new(service));
        let schema = crate::graphql::build_schema_with_service(
            ledger,
            crate::graphql::broadcast::TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            std::sync::Arc::new(security::signing::DisabledSignatureProvider),
            true,
            None,
        );

        let response = schema
            .execute_as_operator(format!(
                r#"{{
                    bare: journal {{ txid }}
                    full: journal {{ txid {POSTINGS_SELECTION} }}
                    one: transaction(txid: "{expected}") {{ txid {POSTINGS_SELECTION} }}
                }}"#
            ))
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        let data = response.data.into_json().unwrap();
        assert_eq!(data["bare"][0]["txid"], expected.as_str());
        assert_eq!(data["full"][0]["txid"], expected.as_str());
        assert_eq!(data["one"]["txid"], expected.as_str());
        assert_eq!(data["full"][0]["postings"].as_array().unwrap().len(), 2);
        assert_eq!(data["one"]["postings"].as_array().unwrap().len(), 2);
        assert_eq!(data["full"][0]["postings"][0]["account"], "Assets:Cash");
    }

    // ── T76: the `exact` flags ────────────────────────────────────────────

    /// T76 (L-79): `exact` is exposed on every balance-carrying type and is
    /// `false` for mixed-scale dust — `1000 + 10^-28` does not fit a
    /// `Decimal` at scale 28, so it is reported rounded once — and `true`
    /// beside it for an ordinary balance; a `balance` claim of the rounded
    /// figure fails, with `actualExact: false`.
    #[tokio::test]
    async fn t76_exact_is_exposed_and_false_for_mixed_scale_dust() {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(
            &bean_path,
            "2024-01-01 open Assets:Cash\n2024-01-01 open Assets:Bank\n\
             2024-01-01 open Income:Salary\n2024-01-01 open Equity:Opening\n\
             2024-01-02 * \"pay\"\n  Assets:Cash 1000 USD\n  Income:Salary -1000 USD\n\
             2024-01-03 * \"dust\"\n  Assets:Cash 0.0000000000000000000000000001 USD\n  \
             Income:Salary -0.0000000000000000000000000001 USD\n\
             2024-01-04 * \"plain\"\n  Assets:Bank 5.00 USD\n  Equity:Opening -5.00 USD\n\
             2024-01-05 balance Assets:Cash 1000.0000000000000000000000000 USD\n",
        )
        .unwrap();
        let service =
            ledger::service::LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let ledger: SharedLedger = std::sync::Arc::new(tokio::sync::RwLock::new(service));
        let schema = crate::graphql::build_schema_with_service(
            ledger,
            crate::graphql::broadcast::TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            std::sync::Arc::new(security::signing::DisabledSignatureProvider),
            true,
            None,
        );
        let response = schema
            .execute_as_operator(
                r#"{
                    cash: account(name: "Assets:Cash") { balances { number } exact }
                    bank: account(name: "Assets:Bank") { balances { number } exact }
                    trialBalance(at: "2024-12-31") { exact rows { account exact } }
                    balanceSheet(at: "2024-12-31") { exact assets { account exact } }
                    incomeStatement(from: "2024-01-01", to: "2024-12-31") {
                        exact net { number }
                    }
                    verify { balanceAssertions { failed failures { actual actualExact } } }
                }"#,
            )
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        let data = response.data.into_json().unwrap();
        assert_eq!(
            data["cash"]["balances"][0]["number"],
            "1000.0000000000000000000000000"
        );
        assert_eq!(data["cash"]["exact"], false);
        assert_eq!(data["bank"]["balances"][0]["number"], "5.00");
        assert_eq!(data["bank"]["exact"], true);
        assert_eq!(data["trialBalance"]["exact"], false);
        let rows = data["trialBalance"]["rows"].as_array().unwrap();
        let row = |account: &str| {
            rows.iter()
                .find(|row| row["account"] == account)
                .unwrap_or_else(|| panic!("{account} row"))["exact"]
                .clone()
        };
        assert_eq!(row("Assets:Cash"), false);
        assert_eq!(row("Assets:Bank"), true);
        assert_eq!(data["balanceSheet"]["exact"], false);
        assert_eq!(data["incomeStatement"]["exact"], false);
        assert_eq!(
            data["incomeStatement"]["net"][0]["number"],
            "1000.0000000000000000000000000"
        );
        let assertions = &data["verify"]["balanceAssertions"];
        assert_eq!(
            assertions["failed"], 1,
            "the rounded figure is not the balance"
        );
        assert_eq!(
            assertions["failures"][0]["actual"],
            "1000.0000000000000000000000000"
        );
        assert_eq!(assertions["failures"][0]["actualExact"], false);
    }

    /// 011 unit 2a: `trialBalance` serves each currency on its own beside the
    /// deprecated one figure, which still answers for UIs built on 0.5.0:
    /// `10 USD` and `-5 EUR` on one account are a USD debit and a EUR
    /// credit, not `5`.
    ///
    /// Bug-catch: WU-R30 (the per-currency totals not served).
    #[tokio::test]
    async fn the_trial_balance_is_served_per_currency() {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(
            &bean_path,
            "2024-01-01 open Assets:Cash\n2024-01-01 open Income:Sales\n\
             2024-01-01 open Expenses:Travel\n\
             2024-01-02 * \"sale\"\n  Assets:Cash 10.00 USD\n  Income:Sales -10.00 USD\n\
             2024-01-03 * \"trip\"\n  Expenses:Travel 5.00 EUR\n  Assets:Cash -5.00 EUR\n",
        )
        .unwrap();
        let service =
            ledger::service::LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let ledger: SharedLedger = std::sync::Arc::new(tokio::sync::RwLock::new(service));
        let schema = crate::graphql::build_schema_with_service(
            ledger,
            crate::graphql::broadcast::TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            std::sync::Arc::new(security::signing::DisabledSignatureProvider),
            true,
            None,
        );
        let response = schema
            .execute_as_operator(
                r#"{
                    trialBalance(at: "2024-12-31") {
                        rows {
                            account debit credit
                            debits { number currency } credits { number currency }
                        }
                        totalDebit totalCredit
                        totalDebits { number currency } totalCredits { number currency }
                        exact
                    }
                }"#,
            )
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        let data = response.data.into_json().unwrap();
        let report = &data["trialBalance"];
        assert_eq!(
            report["rows"][0],
            serde_json::json!({
                "account": "Assets:Cash", "debit": "5.00", "credit": "0",
                "debits": [{ "number": "10.00", "currency": "USD" }],
                "credits": [{ "number": "5.00", "currency": "EUR" }],
            })
        );
        let both = serde_json::json!([
            { "number": "5.00", "currency": "EUR" },
            { "number": "10.00", "currency": "USD" },
        ]);
        assert_eq!(report["totalDebits"], both);
        assert_eq!(report["totalCredits"], both);
        assert_eq!(
            report["totalDebit"], "10.00",
            "the deprecated total adds currencies: 10 USD − 5 EUR on Cash, 5 EUR on Travel"
        );
        assert_eq!(report["exact"], true);
    }
}
