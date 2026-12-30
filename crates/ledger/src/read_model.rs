//! In-memory read model and financial reports (§3.7).
//!
//! Built on boot, updated incrementally on append. Reports never re-parse
//! the file (FR-2 AC5).
//!
//! # Precision of a reported figure (T76, L-79)
//!
//! Every balance is held as its **exact** sum ([`ExactAmount`]). A figure is
//! reported as a `Decimal` at the scale its amounts are spelled at; when that
//! does not fit a `Decimal`'s 96-bit mantissa it is **rounded once, half to
//! even,** to the finest scale that fits, and flagged `exact: false`. `balance`
//! assertions and `verify` always compare against the exact sum, never the
//! reported figure. With every summed amount capped at
//! `|amount| ≤ 10^21` ([`crate::limits::MAXIMUM_AMOUNT_MAGNITUDE`]) every total
//! fits at scale 0, so only mixed-scale dust (`1000 + 10^-28` needs 32
//! digits) is ever rounded.
//!
//! The bound, stated (T78, L-79): an inexact figure is within **half a unit
//! in its last printed place** of the exact sum (one rounding, never two), and
//! is the same figure on every path, every replica and every arrival order.
//! What it is not is the exact value: `1000 + 10^-28` prints
//! `1000.0000000000000000000000000` (the dust is below the last place kept),
//! and a `balance` assertion of `1000` on that account **fails**, because it
//! is compared with the exact sum, not with the printed figure.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::access_record::entered_at;
use crate::cleared_record::LineStatus;
use crate::corrections::{
    bank_date, is_batch_identifier, Change, ChangeKind, Corrections, History, BATCH, CORRECTED_AT,
    REPLACED_BY, REPLACES, RESTORES, REVERSES, UNDOES_BATCH,
};
use crate::hash::{compute_content_identifier, hexadecimal, own_digest, untimed_digest};
use crate::model::*;
use crate::reconciliation_record::Statement;
use crate::validate::amount_within_cap;
use crate::wide::I256;

// ─── Core types ──────────────────────────────────────────────────────────────

/// Per-account, per-currency balance.
pub type CurrencyBalances = BTreeMap<String, Decimal>;

/// An account balance entry for report output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountBalanceEntry {
    pub account: String,
    /// Each currency's balance as reported ([`ExactAmount::reported`]): the
    /// exact sum whenever it fits a `Decimal` at its usual scale, otherwise
    /// that sum rounded once, half to even.
    pub balances: CurrencyBalances,
    /// Whether every figure in `balances` equals its exact sum (T76).
    pub exact: bool,
    /// The exact sum behind each figure in `balances` (T76) — what a `balance`
    /// assertion is compared against.
    pub exact_sums: BTreeMap<String, ExactAmount>,
}

/// A trial balance row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrialBalanceRow {
    pub account: String,
    /// Every currency of the account added into one figure: positive.
    /// Kept for the API's deprecated `debit`; `debits` is per currency.
    pub debit: Decimal,
    /// As `debit`, when the one figure is negative (shown positive).
    pub credit: Decimal,
    /// The balance in each currency where it is positive (011 unit 2a). A
    /// currency whose balance is zero is in neither map.
    pub debits: CurrencyBalances,
    /// The balance in each currency where it is negative, shown positive.
    pub credits: CurrencyBalances,
    /// Whether every figure on the row — `debit`, `credit`, and each in
    /// `debits` and `credits` — equals its exact sum (T76).
    pub exact: bool,
}

/// Full trial balance report.
#[derive(Debug, Clone)]
pub struct TrialBalanceReport {
    pub at: NaiveDate,
    pub rows: Vec<TrialBalanceRow>,
    pub total_debit: Decimal,
    pub total_credit: Decimal,
    /// The sum of every row's `debits`, per currency (011 unit 2a). Every
    /// currency posted to is in both totals, `0` where it has none.
    pub total_debits: CurrencyBalances,
    /// The sum of every row's `credits`, per currency, as `total_debits`.
    pub total_credits: CurrencyBalances,
    /// Whether every figure in the report — each row and every total — equals
    /// its exact sum (T76). Each total is the exact sum of the exact rows,
    /// reported once, so with an inexact figure a total can differ from the
    /// sum of the displayed rows by that rounding.
    pub exact: bool,
}

/// Balance sheet report (§3.7.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceSheetReport {
    pub at: NaiveDate,
    pub assets: Vec<AccountBalanceEntry>,
    pub liabilities: Vec<AccountBalanceEntry>,
    pub equity: Vec<AccountBalanceEntry>,
    /// Whether every figure in the report equals its exact sum (T76).
    pub exact: bool,
}

/// Income statement report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomeStatementReport {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub income: Vec<AccountBalanceEntry>,
    pub expenses: Vec<AccountBalanceEntry>,
    pub net: CurrencyBalances,
    /// Whether every figure in the report, `net` included, equals its exact
    /// sum (T76).
    pub exact: bool,
}

/// What an income statement is grouped by (011 unit 7b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportGrouping<'a> {
    /// The entry's payee, as written.
    Payee,
    /// A metadata key: a line's own value, or without one its entry's, as the
    /// register matches.
    Key(&'a str),
}

impl ReportGrouping<'_> {
    /// The value `posting`, a line of `transaction`, is grouped under; an
    /// empty one is none.
    fn value_of<'t>(
        &self,
        transaction: &'t Transaction,
        posting: &'t crate::model::Posting,
    ) -> Option<&'t str> {
        match self {
            ReportGrouping::Payee => transaction.payee.as_deref(),
            ReportGrouping::Key(key) => posting
                .metadata
                .get(*key)
                .or_else(|| transaction.metadata.get(*key))
                .map(String::as_str),
        }
        .filter(|value| !value.is_empty())
    }
}

/// How large a grouped income statement may be (011 unit 7b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupLimits {
    /// Distinct values; the group of the lines with none is not counted.
    pub groups: usize,
    /// Account balances over all groups, one for each currency.
    pub rows: usize,
}

/// An income statement and its groups (011 unit 7b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupedIncomeStatementReport {
    /// Each value's own statement, by value, the lines with none last.
    pub groups: Vec<(Option<String>, IncomeStatementReport)>,
    /// What [`ReadModel::try_income_statement`] answers for the period.
    pub total: IncomeStatementReport,
}

/// Why an income statement was not grouped (011 unit 7b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupingRefused {
    TooManyGroups,
    TooManyRows,
    OutOfRange(OutOfRange),
}

/// A balance sheet account's section of the statement of cash flows (011
/// unit 12b). The ledger doesn't decide it: the caller sorts each account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CashFlowGroup {
    Cash,
    Operating,
    Investing,
    Financing,
}

/// Statement of cash flows for a date range, by the indirect method (011
/// unit 12b). Every row and total is per currency, as the other reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CashFlowReport {
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// Income less expenses in the period: the income statement's `net`.
    pub net_income: CurrencyBalances,
    /// Each operating account with postings in the period, the cash its
    /// change brought in: minus the sum of its postings (an asset that grew
    /// took cash; a liability that grew gave it).
    pub operating: Vec<AccountBalanceEntry>,
    /// Net income and every operating row.
    pub operating_total: CurrencyBalances,
    pub investing: Vec<AccountBalanceEntry>,
    pub investing_total: CurrencyBalances,
    pub financing: Vec<AccountBalanceEntry>,
    pub financing_total: CurrencyBalances,
    /// Each cash account with postings in the period, its change.
    pub cash: Vec<AccountBalanceEntry>,
    /// The cash rows' total. In books of one currency, the three totals add
    /// up to it.
    pub net_change: CurrencyBalances,
    /// The cash accounts' balance at the end of the day before `from`.
    pub cash_at_start: CurrencyBalances,
    /// The cash accounts' balance at the end of `to`.
    pub cash_at_end: CurrencyBalances,
    /// Whether every figure in the report equals its exact sum (T76).
    pub exact: bool,
}

/// Result of one batched balances-at-date sweep ([`ReadModel::balances_at_dates`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchedBalances {
    /// One answer per query, in the order the queries were supplied.
    ///
    /// `None` where the account had no priced posting on or before its query
    /// date — the same thing [`ReadModel::account_balance`] returns for an
    /// account it has never seen, which callers read as a balance of `0`.
    pub entries: Vec<Option<AccountBalanceEntry>>,
    /// Postings the sweep walked, across the whole batch.
    ///
    /// This is the measured cost model the GraphQL `verify` weight is derived
    /// from (M-23), which is why it is reported rather than left implicit: the
    /// invariant that weight rests on is that this number is a property of the
    /// *ledger* (and the latest query date), not of the query count. T32 broke
    /// exactly that invariant, and a comment did not catch it — a test reading
    /// this number does. See
    /// `read_model::tests::test_batched_sweep_cost_is_independent_of_query_count`
    /// and `graphql::query::tests::test_verify_complexity_matches_measured_cost_model`.
    pub postings_visited: usize,
}

/// A transaction with its computed content ID.
#[derive(Debug, Clone)]
pub struct IndexedTransaction {
    pub transaction_identifier: String,
    pub transaction: Transaction,
    /// Whether it is in the books as they are now (014): not an entry's old
    /// version, nor the reversal of one ([`crate::corrections`]).
    counted: bool,
    /// Whether a correction names it, or it is one: if not, it is its own
    /// entry, with nothing to look up.
    corrected: bool,
    /// Whether it is voided (016): shown where entries are listed, on its
    /// accounts too, and left out of every sum, so its lines at zero add no
    /// account, currency or group to a balance or a report.
    voided: bool,
}

/// A batch, as the records held tell it (016 unit 3).
#[derive(Debug, Clone)]
pub struct BatchChanges<'a> {
    /// When it was made, by the clock of its server.
    pub at: &'a str,
    /// The first of its records indexed here, which says who made it.
    pub first: &'a str,
    /// The batch it undoes, if it is an undo.
    pub undoes: Option<&'a str>,
    /// What it changed.
    pub changes: Vec<Change<'a>>,
}

/// A deleted entry (014).
#[derive(Debug, Clone)]
pub struct DeletedEntry<'a> {
    /// The version that was deleted.
    pub version: &'a IndexedTransaction,
    /// The delete.
    pub change: Change<'a>,
}

/// Some of an account's lines on a statement (020): how many, and what they
/// come to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinesTotal {
    pub count: usize,
    pub total: Decimal,
}

/// What a reconciliation said when it was finished (022,
/// [`ReadModel::as_finished`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsFinished {
    pub beginning_balance: Decimal,
    pub payments: LinesTotal,
    pub deposits: LinesTotal,
}

/// Where an account stands in one currency against the bank's statements,
/// and what a statement of a date takes (020,
/// [`ReadModel::statement_lines`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatementLines {
    /// What the account's reconciled lines come to, added up exactly as a
    /// balance is (T76), so that no order of adding changes it.
    reconciled: ExactSum,
    /// The lines the statement takes that lower the account's balance: how
    /// many, and what they come to.
    payments: (usize, ExactSum),
    /// Those that don't.
    deposits: (usize, ExactSum),
    /// The name of each line taken ([`crate::cleared_record::line_name`]).
    pub names: Vec<String>,
}

impl StatementLines {
    /// What the account's reconciled lines come to: where the next
    /// statement begins.
    pub fn reconciled(&self) -> Result<Decimal, OutOfRange> {
        Ok(self.reconciled.exact().reported()?.value)
    }

    /// The lines taken that lower the account's balance.
    pub fn payments(&self) -> Result<LinesTotal, OutOfRange> {
        let (count, total) = &self.payments;
        let total = total.exact().reported()?.value;
        Ok(LinesTotal {
            count: *count,
            total,
        })
    }

    /// The lines taken that don't.
    pub fn deposits(&self) -> Result<LinesTotal, OutOfRange> {
        let (count, total) = &self.deposits;
        let total = total.exact().reported()?.value;
        Ok(LinesTotal {
            count: *count,
            total,
        })
    }

    /// The reconciled lines and the lines taken, together, exactly: what the
    /// statement's ending balance is held against.
    fn cleared(&self) -> ExactAmount {
        let mut cleared = self.reconciled.clone();
        cleared.merge(&self.payments.1);
        cleared.merge(&self.deposits.1);
        cleared.exact()
    }

    /// The reconciled lines and the lines taken, together.
    pub fn cleared_balance(&self) -> Result<Decimal, OutOfRange> {
        Ok(self.cleared().reported()?.value)
    }

    /// [`Self::reconciled`] less `last_ending_balance`, the ending balance
    /// of the account's last statement: nothing, unless a reconciled line
    /// changed since, two servers finished statements of the account while
    /// apart, a reconciliation's record is still on its way, or one typed
    /// into the `.bean` doesn't add up.
    pub fn reconciled_less(&self, last_ending_balance: Decimal) -> Result<Decimal, OutOfRange> {
        let last = ExactAmount::from_decimal(last_ending_balance);
        let off = self.reconciled.exact().plus(last.negated());
        Ok(off.reported()?.value)
    }

    /// `ending_balance` less [`Self::cleared_balance`], and whether it is
    /// exactly nothing: the statement adds up.
    pub fn difference(&self, ending_balance: Decimal) -> Result<(Decimal, bool), OutOfRange> {
        let ending = ExactAmount::from_decimal(ending_balance);
        let difference = ending.plus(self.cleared().negated());
        Ok((difference.reported()?.value, difference.is_zero()))
    }
}

/// One line of an account in its register (011 unit 6): the entry, the
/// line's place in it, and the account's balance just after it.
#[derive(Debug, Clone)]
pub struct RegisterLine<'a> {
    pub transaction_identifier: &'a str,
    /// The entry's id (014): its first version's txid.
    pub entry_identifier: &'a str,
    pub transaction: &'a Transaction,
    /// The line's place among the entry's postings, from 0.
    pub posting_index: usize,
    /// The account's balance just after this line, per currency, as
    /// reported (T76).
    pub balance: CurrencyBalances,
    /// The account's running sum from the period's start, as `balance` is
    /// folded (011 unit 6c, [`ReadModel::try_register_lines_from`]); empty on
    /// a line before the start.
    pub period_balance: CurrencyBalances,
    /// Whether every figure in `balance` and `period_balance` equals its
    /// exact sum.
    pub exact: bool,
}

// ─── Exact accumulation (H-17, T76) ──────────────────────────────────────────

/// The largest mantissa magnitude a `Decimal` carries, `2^96 − 1`.
const DECIMAL_MANTISSA_MAXIMUM: u128 = (1 << 96) - 1;

/// The most postings one per-scale partial sum holds (T76).
///
/// Every stored amount's mantissa is below `2^96`, so a partial of at most
/// `2^31` of them is below `2^127` in magnitude **whatever order they arrive
/// in**: no prefix of the sum can overflow an `i128`, so the partial is exact
/// and order-free. The next posting marks the balance out of range instead —
/// a verdict on a count, so order-free too. Unreachable in practice: `2^31`
/// postings is over 32 GiB of posting text against a 64 MiB ledger.
const PARTIAL_POSTING_LIMIT: u32 = 1 << 31;

/// One scale's exact partial sum: the integer sum of the mantissas of every
/// amount spelled at `scale`, and how many there were.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Partial {
    scale: u8,
    count: u32,
    sum: i128,
}

/// What `numbers` come to, added exactly as a balance is ([`ExactSum`]),
/// and rounded once (022).
pub(crate) fn exact_total(numbers: impl Iterator<Item = Decimal>) -> Result<Decimal, OutOfRange> {
    let mut sum = ExactSum::default();
    numbers.for_each(|number| sum.add(number));
    Ok(sum.exact().reported()?.value)
}

/// An exact, order-independent running sum of one currency's amounts (H-17,
/// T76).
///
/// # The bugs this replaces
///
/// Balances used to be one `Decimal` per `(account, currency)`, advanced with
/// `saturating_add` in arrival order — neither half associative, so two
/// `±Decimal::MAX` directives from a peer could erase an honest posting from
/// one replica's live reports while `verify` passed on it (H-17). T65 then
/// kept one `Decimal` partial per scale, exact only while every amount was
/// inside a 21-significant-digit cap, and combined the partials in a fixed
/// order that rounded at each step, so a total that did not fit was rounded
/// twice and could be more than half a unit off (L-79); and the cap counted
/// trailing zeros, so ordinary pre-T65 history was quarantined (M-50).
///
/// # Why this is exact
///
/// One [`Partial`] per scale present, each the exact `i128` sum of its
/// amounts' mantissas. `i128` addition is exact and associative while nothing
/// overflows, and [`PARTIAL_POSTING_LIMIT`] guarantees nothing does, for **any**
/// `Decimal` amount — the amount cap is not needed for exactness. So the
/// partials are a function of the multiset of amounts alone: the incremental
/// running total, `account(at:)`, every report and `verify`'s batched sweep
/// reach the same partials from any order, including after a backdated
/// [`ReadModel::index_directive`] append, and no path has to fold in a
/// canonical order to agree with another.
///
/// [`Self::exact`] turns the partials into one [`ExactAmount`] — still exact —
/// and only [`ExactAmount::reported`] rounds, once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ExactSum {
    /// Ascending by scale, one entry per scale seen.
    partials: Vec<Partial>,
    /// Set once a partial passed [`PARTIAL_POSTING_LIMIT`]; sticky.
    out_of_range: bool,
}

impl ExactSum {
    /// Add one amount into the partial for its scale.
    fn add(&mut self, number: Decimal) {
        self.add_bounded(number, PARTIAL_POSTING_LIMIT);
    }

    /// [`Self::add`] with the per-partial posting limit as a parameter, so the
    /// out-of-range arm is testable without `2^31` postings.
    fn add_bounded(&mut self, number: Decimal, limit: u32) {
        if self.out_of_range {
            return;
        }
        // `Decimal` scales are 0..=28, so the cast is lossless.
        let scale = number.scale() as u8;
        let mantissa = number.mantissa();
        match self
            .partials
            .binary_search_by_key(&scale, |partial| partial.scale)
        {
            Ok(index) => {
                let partial = &mut self.partials[index];
                let sum = (partial.count < limit)
                    .then(|| partial.sum.checked_add(mantissa))
                    .flatten();
                match sum {
                    Some(sum) => {
                        partial.sum = sum;
                        partial.count += 1;
                    }
                    None => self.out_of_range = true,
                }
            }
            Err(_) if limit == 0 => self.out_of_range = true,
            Err(index) => self.partials.insert(
                index,
                Partial {
                    scale,
                    count: 1,
                    sum: mantissa,
                },
            ),
        }
    }

    /// Take back one amount added before (014), as if it never was: the
    /// partials, and so the sum's spelling, are those of the amounts left.
    /// Past the out-of-range verdict, which no real ledger reaches, the
    /// verdict stays.
    fn take_back(&mut self, number: Decimal) {
        let scale = number.scale() as u8;
        let Ok(index) = self
            .partials
            .binary_search_by_key(&scale, |partial| partial.scale)
        else {
            return;
        };
        let partial = &mut self.partials[index];
        partial.sum -= number.mantissa();
        partial.count -= 1;
        if partial.count == 0 {
            self.partials.remove(index);
        }
    }

    /// Add every amount `other` holds, as if each were added here one by one
    /// (011 unit 12): the partials' sums and counts add, and the out-of-range
    /// verdict, a verdict on a scale's count, is the one adding them one by
    /// one would reach, in any order.
    fn merge(&mut self, other: &ExactSum) {
        self.merge_bounded(other, PARTIAL_POSTING_LIMIT);
    }

    /// [`Self::merge`] with the per-partial posting limit as a parameter, as
    /// [`Self::add_bounded`].
    fn merge_bounded(&mut self, other: &ExactSum, limit: u32) {
        self.out_of_range |= other.out_of_range;
        if self.out_of_range {
            return;
        }
        for partial in &other.partials {
            match self
                .partials
                .binary_search_by_key(&partial.scale, |own| own.scale)
            {
                Ok(index) => {
                    let own = &mut self.partials[index];
                    let count = own
                        .count
                        .checked_add(partial.count)
                        .filter(|count| *count <= limit);
                    match (count, own.sum.checked_add(partial.sum)) {
                        (Some(count), Some(sum)) => {
                            own.count = count;
                            own.sum = sum;
                        }
                        _ => {
                            self.out_of_range = true;
                            return;
                        }
                    }
                }
                Err(index) => self.partials.insert(index, *partial),
            }
        }
    }

    /// The exact sum, spelled at today's scale rule.
    ///
    /// The partials are combined in ascending scale with [`ExactAmount::plus`],
    /// which reproduces the scale `rust_decimal`'s own addition gives — so a
    /// balance that fits prints digit for digit as it did before T76.
    fn exact(&self) -> ExactAmount {
        let mut total = self
            .partials
            .iter()
            .fold(ExactAmount::ZERO, |total, partial| {
                total.plus(ExactAmount::of_mantissa(
                    I256::from_i128(partial.sum),
                    partial.scale,
                ))
            });
        total.out_of_range |= self.out_of_range;
        total
    }
}

/// A figure reported by rule R: the value, and whether it is exactly the sum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reported {
    pub value: Decimal,
    /// `true` when `value` equals the exact sum; `false` when it was rounded.
    pub exact: bool,
}

/// A sum no `Decimal` can report even rounded to scale 0 (T76).
///
/// Unreachable for any ledger whose summed amounts are inside
/// [`crate::limits::MAXIMUM_AMOUNT_MAGNITUDE`]: every total is then below
/// `10^28 < 2^96`. It exists for the `2^31`-postings-per-partial bound
/// ([`PARTIAL_POSTING_LIMIT`]) and for a library caller that builds a model
/// from amounts no ingress would admit. The `try_*` report methods return it;
/// the infallible ones report `±Decimal::MAX` flagged inexact instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfRange;

impl std::fmt::Display for OutOfRange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a balance is too large for any Decimal to report")
    }
}

impl std::error::Error for OutOfRange {}

/// The exact value of one reported figure and the scale it is spelled at
/// (T76).
///
/// Held as an integer mantissa at the figure's own spelling scale, which is
/// always at least the scale of every non-zero amount in it, so the value is
/// exact. The spelling scale follows `rust_decimal`'s addition (see
/// [`Self::plus`]), which is how balances have always printed: `1.50 + 2.5`
/// is `4.00`, `2 − 1 + 0.1 − 0.1` is `1`, `1 − 1.0 + 0.00` is `0.00`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExactAmount {
    /// The value × `10^scale`, an integer.
    mantissa: I256,
    scale: u8,
    /// The value is unknown (a partial passed [`PARTIAL_POSTING_LIMIT`], or a
    /// report-level sum passed 256 bits); `mantissa` keeps only its sign.
    out_of_range: bool,
}

impl ExactAmount {
    /// Zero at scale 0 — where every fold of balances starts.
    pub const ZERO: ExactAmount = ExactAmount {
        mantissa: I256::ZERO,
        scale: 0,
        out_of_range: false,
    };

    /// `number`, exactly, at its own scale.
    pub fn from_decimal(number: Decimal) -> ExactAmount {
        ExactAmount::of_mantissa(I256::from_i128(number.mantissa()), number.scale() as u8)
    }

    fn of_mantissa(mantissa: I256, scale: u8) -> ExactAmount {
        ExactAmount {
            mantissa,
            scale,
            out_of_range: false,
        }
    }

    /// Whether the exact value is zero.
    pub fn is_zero(&self) -> bool {
        self.mantissa.is_zero()
    }

    /// Whether the exact value is below zero.
    pub fn is_negative(&self) -> bool {
        self.mantissa.is_negative()
    }

    /// The scale the figure is spelled at when it fits.
    pub fn scale(&self) -> u32 {
        u32::from(self.scale)
    }

    /// `self + other`, exactly, with the scale `rust_decimal` gives the sum
    /// of two `Decimal`s: a zero left operand takes the right operand's scale,
    /// a zero right operand leaves the left's, and two non-zero operands take
    /// the finer of the two (`Decimal` addition's `0 + x = x` / `x + 0 = x`
    /// fast paths and its rescale). Folding per-scale partials in ascending
    /// scale with this is exactly the scale rule T65's fold printed with
    /// whenever that fold was exact, so no balance that fits changes spelling.
    pub(crate) fn plus(self, other: ExactAmount) -> ExactAmount {
        let out_of_range = self.out_of_range || other.out_of_range;
        let scale = if self.is_zero() {
            other.scale
        } else if other.is_zero() {
            self.scale
        } else {
            self.scale.max(other.scale)
        };
        let aligned = |amount: ExactAmount| {
            amount
                .mantissa
                .checked_multiply_by_power_of_ten(u32::from(scale.saturating_sub(amount.scale)))
        };
        // A zero operand is exactly representable at any scale, so aligning
        // it "down" (scale below its own) is still exact: it is zero.
        let sum = match (aligned(self), aligned(other)) {
            (Some(left), Some(right)) => left.checked_add(right),
            _ => None,
        };
        match sum {
            Some(mantissa) => ExactAmount {
                mantissa,
                scale,
                out_of_range,
            },
            // Past 256 bits: only a model of amounts no ingress admits, summed
            // across an absurd number of accounts. Keep a sign to saturate to.
            None => ExactAmount {
                mantissa: if self.is_negative() && other.is_negative() {
                    I256::from_i128(-1)
                } else {
                    I256::from_i128(1)
                },
                scale,
                out_of_range: true,
            },
        }
    }

    /// `-self`, spelled at the same scale (a zero stays a non-negative zero).
    pub(crate) fn negated(self) -> ExactAmount {
        ExactAmount {
            mantissa: self.mantissa.negated(),
            ..self
        }
    }

    /// Whether `claim` is exactly this value — the rule a `balance` assertion
    /// follows (T76, L-79). Scale is not compared: `100.00` claims `100`.
    pub fn equals(&self, claim: Decimal) -> bool {
        if self.out_of_range {
            return false;
        }
        let claim = ExactAmount::from_decimal(claim);
        let common = self.scale.max(claim.scale);
        let at_common = |amount: &ExactAmount| {
            amount
                .mantissa
                .checked_multiply_by_power_of_ten(u32::from(common - amount.scale))
        };
        match (at_common(self), at_common(&claim)) {
            (Some(ours), Some(theirs)) => ours == theirs,
            // Only `self` can overflow (a claim is a `Decimal`), and then it
            // is larger than any claim.
            _ => false,
        }
    }

    /// The figure to report for this sum — rule R (T76, L-79):
    ///
    /// 1. if the exact value fits a `Decimal` at its spelling scale, that
    ///    value, **exact**;
    /// 2. otherwise the exact value rounded **once**, half to even, at the
    ///    finest scale below it at which the result fits, flagged inexact
    ///    unless the digits dropped were all zero;
    /// 3. otherwise [`OutOfRange`].
    ///
    /// Half to even is `rust_decimal`'s own single-step rounding, so a total
    /// the old per-scale fold rounded once is unchanged; only the ones it
    /// rounded twice move, by one unit in the last place. A pure function of
    /// the exact sum, so identical on every path and every replica.
    pub fn reported(&self) -> Result<Reported, OutOfRange> {
        if self.out_of_range {
            return Err(OutOfRange);
        }
        let scale = self.scale();
        if let Some(mantissa) = self.mantissa.to_i128_within(DECIMAL_MANTISSA_MAXIMUM) {
            return Ok(Reported {
                value: Decimal::from_i128_with_scale(mantissa, scale),
                exact: true,
            });
        }
        for coarser in (0..scale).rev() {
            let dropped = scale - coarser;
            let rounded = self
                .mantissa
                .divide_by_power_of_ten_round_half_even(dropped);
            if let Some(mantissa) = rounded.to_i128_within(DECIMAL_MANTISSA_MAXIMUM) {
                return Ok(Reported {
                    value: Decimal::from_i128_with_scale(mantissa, coarser),
                    exact: rounded.checked_multiply_by_power_of_ten(dropped) == Some(self.mantissa),
                });
            }
        }
        Err(OutOfRange)
    }

    /// [`Self::reported`] for the infallible report methods: an out-of-range
    /// figure reads as `±Decimal::MAX`, inexact, and `out_of_range` is set so
    /// the `try_*` forms can refuse the report instead.
    fn figure(&self, out_of_range: &mut bool) -> Reported {
        self.reported().unwrap_or_else(|OutOfRange| {
            *out_of_range = true;
            Reported {
                value: if self.is_negative() {
                    Decimal::MIN
                } else {
                    Decimal::MAX
                },
                exact: false,
            }
        })
    }
}

/// Per-currency exact sums for one account.
type ExactBalances = BTreeMap<String, ExactSum>;

/// The exact value of each of an account's per-currency sums.
fn exact_balances(balances: &ExactBalances) -> BTreeMap<String, ExactAmount> {
    balances
        .iter()
        .map(|(currency, sum)| (currency.clone(), sum.exact()))
        .collect()
}

/// The report entry for one account's exact sums.
fn balance_entry(
    account: &str,
    exact_sums: BTreeMap<String, ExactAmount>,
    out_of_range: &mut bool,
) -> AccountBalanceEntry {
    let mut exact = true;
    let balances = exact_sums
        .iter()
        .map(|(currency, sum)| {
            let figure = sum.figure(out_of_range);
            exact &= figure.exact;
            (currency.clone(), figure.value)
        })
        .collect();
    AccountBalanceEntry {
        account: account.to_owned(),
        balances,
        exact,
        exact_sums,
    }
}

/// Add a closing line (`Equity:Net-Income`, `Equity:Retained-Earnings`) the
/// balance sheet computes to `equity`, when not zero (011 unit 7a). A real
/// account of the same name in the books (a company that came from QuickBooks
/// keeps one) takes the computed amount into its own row, exactly, so each
/// name is one row and the sheet still balances; otherwise the line is its
/// own row.
fn add_closing_line(
    equity: &mut Vec<AccountBalanceEntry>,
    line: &str,
    earnings: BTreeMap<String, ExactAmount>,
    out_of_range: &mut bool,
) {
    if earnings.values().all(ExactAmount::is_zero) {
        return;
    }
    match equity.iter().position(|entry| entry.account == line) {
        Some(index) => {
            let mut combined = equity[index].exact_sums.clone();
            for (currency, amount) in earnings {
                let total = combined.entry(currency).or_insert(ExactAmount::ZERO);
                *total = total.plus(amount);
            }
            equity[index] = balance_entry(line, combined, out_of_range);
        }
        None => equity.push(balance_entry(line, earnings, out_of_range)),
    }
}

/// A report, or [`OutOfRange`] if any figure in it was.
fn in_range<T>((report, out_of_range): (T, bool)) -> Result<T, OutOfRange> {
    if out_of_range {
        Err(OutOfRange)
    } else {
        Ok(report)
    }
}

/// Every account's sums, per currency, over the dates a report keeps.
type AccountSums<'a> = HashMap<&'a str, ExactBalances>;

/// A balance sheet's sums on either side of its fiscal year start (011 unit
/// 7a): before it, and from it to the sheet's date.
struct FiscalYearSums<'a> {
    before: AccountSums<'a>,
    during: AccountSums<'a>,
}

/// Income less expenses in `sums`, per currency, in the equity sign, exactly:
/// what a closing line carries. The books hold income negative and expenses
/// positive, so their plain sum is already in that sign.
fn closed_earnings(sums: &AccountSums<'_>) -> BTreeMap<String, ExactAmount> {
    // In account order, as the balance sheet folds: an exact sum's
    // spelling can depend on the order of its additions (T76).
    let mut accounts: Vec<&str> = sums.keys().copied().collect();
    accounts.sort();
    let mut earnings: BTreeMap<String, ExactAmount> = BTreeMap::new();
    for account in accounts {
        if !matches!(account_root(account), "Income" | "Expenses") {
            continue;
        }
        for (currency, amount) in exact_balances(&sums[account]) {
            let running = earnings.entry(currency).or_insert(ExactAmount::ZERO);
            *running = running.plus(amount);
        }
    }
    earnings
}

/// The balance sheet at `at` from `sums`, every posting dated on or before
/// it, and with a fiscal year start, its two periods' sums (011 unit 7a).
/// Also returns whether a figure was out of range.
fn balance_sheet_of(
    at: NaiveDate,
    sums: &AccountSums<'_>,
    fiscal_year: Option<&FiscalYearSums<'_>>,
) -> (BalanceSheetReport, bool) {
    let mut out_of_range = false;

    let mut assets = Vec::new();
    let mut liabilities = Vec::new();
    let mut equity = Vec::new();

    // Collect Net-Income (Income − Expenses) for the closing rule.
    let mut net_income: BTreeMap<String, ExactAmount> = BTreeMap::new();

    let mut sorted_accounts: Vec<&str> = sums.keys().copied().collect();
    sorted_accounts.sort();

    for account in sorted_accounts {
        let exact_sums = exact_balances(&sums[account]);
        match account_root(account) {
            "Assets" => assets.push(balance_entry(account, exact_sums, &mut out_of_range)),
            "Liabilities" => {
                liabilities.push(balance_entry(account, exact_sums, &mut out_of_range))
            }
            "Equity" => equity.push(balance_entry(account, exact_sums, &mut out_of_range)),
            // Income is stored as negative (credit) and expenses as
            // positive (debit): both are negated into net income.
            "Income" | "Expenses" => {
                for (currency, amount) in exact_sums {
                    let running = net_income.entry(currency).or_insert(ExactAmount::ZERO);
                    *running = running.plus(amount.negated());
                }
            }
            _ => {} // Other account types are not included in balance sheet.
        }
    }

    match fiscal_year {
        // §3.7.1: Add net_income as Equity:Net-Income (negated to credit/equity sign).
        None => {
            let equity_sums = net_income
                .into_iter()
                .map(|(currency, amount)| (currency, amount.negated()))
                .collect();
            add_closing_line(
                &mut equity,
                "Equity:Net-Income",
                equity_sums,
                &mut out_of_range,
            );
        }
        // 011 unit 7a: the fiscal year start splits it, each period its
        // own exact sum. Income is negative and expenses positive in the
        // books, so the sum of both is already in the equity sign.
        Some(fiscal_year) => {
            for (line, earnings) in [
                (
                    "Equity:Retained-Earnings",
                    closed_earnings(&fiscal_year.before),
                ),
                ("Equity:Net-Income", closed_earnings(&fiscal_year.during)),
            ] {
                add_closing_line(&mut equity, line, earnings, &mut out_of_range);
            }
        }
    }

    let exact = assets
        .iter()
        .chain(&liabilities)
        .chain(&equity)
        .all(|entry| entry.exact);
    let report = BalanceSheetReport {
        at,
        assets,
        liabilities,
        equity,
        exact,
    };
    (report, out_of_range)
}

/// Add every amount of `amounts` into `totals`, per currency, exactly.
fn add_amounts(
    totals: &mut BTreeMap<String, ExactAmount>,
    amounts: &BTreeMap<String, ExactAmount>,
) {
    for (currency, amount) in amounts {
        let total = totals.entry(currency.clone()).or_insert(ExactAmount::ZERO);
        *total = total.plus(*amount);
    }
}

/// Per-currency exact totals as reported figures, clearing `exact` when one
/// was rounded.
fn reported_totals(
    totals: BTreeMap<String, ExactAmount>,
    exact: &mut bool,
    out_of_range: &mut bool,
) -> CurrencyBalances {
    totals
        .into_iter()
        .map(|(currency, total)| {
            let figure = total.figure(out_of_range);
            *exact &= figure.exact;
            (currency, figure.value)
        })
        .collect()
}

/// The statement of cash flows from `from` to `to` (011 unit 12b): `during`
/// is every posting dated in that range, `before` every posting before
/// `from`. Also returns whether a figure was out of range.
fn cash_flow_of(
    from: NaiveDate,
    to: NaiveDate,
    during: &AccountSums<'_>,
    before: &AccountSums<'_>,
    group_of: &impl Fn(&str) -> CashFlowGroup,
) -> (CashFlowReport, bool) {
    let mut out_of_range = false;
    let mut net_income: BTreeMap<String, ExactAmount> = BTreeMap::new();
    let mut sections: [(Vec<AccountBalanceEntry>, BTreeMap<String, ExactAmount>); 4] =
        Default::default();
    let section = |group: CashFlowGroup| match group {
        CashFlowGroup::Operating => 0,
        CashFlowGroup::Investing => 1,
        CashFlowGroup::Financing => 2,
        CashFlowGroup::Cash => 3,
    };

    // In account order, as every report folds (T76).
    let mut accounts: Vec<&str> = during.keys().copied().collect();
    accounts.sort();
    for account in accounts {
        let change = exact_balances(&during[account]);
        match account_root(account) {
            // Income is negative and expenses positive in the books: both
            // are negated into net income, as the income statement does.
            "Income" | "Expenses" => {
                let negated = change
                    .into_iter()
                    .map(|(currency, amount)| (currency, amount.negated()))
                    .collect();
                add_amounts(&mut net_income, &negated);
            }
            "Assets" | "Liabilities" | "Equity" => {
                let group = group_of(account);
                // A cash account's row is its change; any other account's
                // is the cash its change brought in, the change negated.
                let row: BTreeMap<String, ExactAmount> = if group == CashFlowGroup::Cash {
                    change
                } else {
                    change
                        .into_iter()
                        .map(|(currency, amount)| (currency, amount.negated()))
                        .collect()
                };
                let (rows, total) = &mut sections[section(group)];
                add_amounts(total, &row);
                rows.push(balance_entry(account, row, &mut out_of_range));
            }
            _ => {}
        }
    }

    let mut start: BTreeMap<String, ExactAmount> = BTreeMap::new();
    let mut cash_accounts: Vec<&str> = before
        .keys()
        .copied()
        .filter(|account| {
            matches!(account_root(account), "Assets" | "Liabilities" | "Equity")
                && group_of(account) == CashFlowGroup::Cash
        })
        .collect();
    cash_accounts.sort();
    for account in cash_accounts {
        add_amounts(&mut start, &exact_balances(&before[account]));
    }

    let [(operating, mut operating_total), (investing, investing_total), (financing, financing_total), (cash, net_change)] =
        sections;
    add_amounts(&mut operating_total, &net_income);
    let mut end = start.clone();
    add_amounts(&mut end, &net_change);

    let mut exact = operating
        .iter()
        .chain(&investing)
        .chain(&financing)
        .chain(&cash)
        .all(|entry| entry.exact);
    let report = CashFlowReport {
        from,
        to,
        net_income: reported_totals(net_income, &mut exact, &mut out_of_range),
        operating,
        operating_total: reported_totals(operating_total, &mut exact, &mut out_of_range),
        investing,
        investing_total: reported_totals(investing_total, &mut exact, &mut out_of_range),
        financing,
        financing_total: reported_totals(financing_total, &mut exact, &mut out_of_range),
        cash,
        net_change: reported_totals(net_change, &mut exact, &mut out_of_range),
        cash_at_start: reported_totals(start, &mut exact, &mut out_of_range),
        cash_at_end: reported_totals(end, &mut exact, &mut out_of_range),
        exact,
    };
    (report, out_of_range)
}

/// The income statement from `from` to `to` from `sums`, every posting dated
/// in that range. Also returns whether a figure was out of range.
fn income_statement_of(
    from: NaiveDate,
    to: NaiveDate,
    sums: &AccountSums<'_>,
) -> (IncomeStatementReport, bool) {
    let mut out_of_range = false;

    let mut income = Vec::new();
    let mut expenses = Vec::new();
    let mut net: BTreeMap<String, ExactAmount> = BTreeMap::new();

    let mut sorted_accounts: Vec<&str> = sums.keys().copied().collect();
    sorted_accounts.sort();

    for account in sorted_accounts {
        let root = account_root(account);
        if root != "Income" && root != "Expenses" {
            continue; // Other types not included in income statement.
        }
        let exact_sums = exact_balances(&sums[account]);
        // Income is negative (credit), expenses positive (debit): both
        // are negated into net.
        for (currency, amount) in &exact_sums {
            let running = net.entry(currency.clone()).or_insert(ExactAmount::ZERO);
            *running = running.plus(amount.negated());
        }
        let entry = balance_entry(account, exact_sums, &mut out_of_range);
        if root == "Income" {
            income.push(entry);
        } else {
            expenses.push(entry);
        }
    }

    let mut exact = income.iter().chain(&expenses).all(|entry| entry.exact);
    let net = net
        .into_iter()
        .map(|(currency, amount)| {
            let figure = amount.figure(&mut out_of_range);
            exact &= figure.exact;
            (currency, figure.value)
        })
        .collect();

    let report = IncomeStatementReport {
        from,
        to,
        income,
        expenses,
        net,
        exact,
    };
    (report, out_of_range)
}
// ─── Read model ──────────────────────────────────────────────────────────────

/// The in-memory read model. Built from directives; queried by the GraphQL layer.
#[derive(Debug, Clone, Default)]
pub struct ReadModel {
    /// Per-account running balances: `account → currency → exact sum`.
    ///
    /// Advanced in arrival order by [`Self::index_directive`]; order-free by
    /// construction (see [`ExactSum`]), so it always equals a fresh fold of
    /// the whole set in any order (H-17).
    account_balances: HashMap<String, ExactBalances>,
    /// Transactions indexed by txid: sorted by (date, lamport, txid) at
    /// [`Self::build`], then each live one appended in arrival order.
    transactions: Vec<IndexedTransaction>,
    /// Whether the vector may have left the shared order ([`Self::display_order`],
    /// 011 unit 13): a live transaction appended before the last one (an
    /// earlier date, or the same date with a lower lamport or txid), a live
    /// correction (014), or a stored copy whose lamport
    /// [`Self::reindex_directive`] changed past a neighbour's. Then
    /// [`Self::journal_page`] sorts what it lists; while not, the vector is in
    /// that order already. Cleared only by [`Self::build`].
    out_of_display_order: bool,
    /// Transaction lookup by txid.
    transaction_identifier_index: HashMap<String, usize>,
    /// Each entry with an `entered-at`, by the digest its txid would have
    /// without one: how a retry finds it (011 unit 26). Not an entry's later
    /// versions, whose correction keys no new entry carries.
    untimed_index: HashMap<[u8; 32], usize>,
    /// The versions of entries that are the same transaction (017), by
    /// [`own_digest`]: how an import finds an entry the books already have.
    alike: HashMap<[u8; 32], Vec<usize>>,
    /// Each batch's records (016 unit 3), by the batch's id, in the order
    /// they were indexed, with the latest time any of them says.
    batches: HashMap<String, (Vec<String>, String)>,
    /// The versions with a line a bank row was matched to (018), in the
    /// order they were indexed: what the server that has the rows goes
    /// through to find a match taken off, or one that lost to another
    /// change.
    matched: Vec<String>,
    /// The batches that undo each batch (016 unit 4), by the id of the batch
    /// undone.
    undone_by: HashMap<String, BTreeSet<String>>,
    /// Postings index: `account → [txid]`.
    account_postings: HashMap<String, Vec<String>>,
    /// How many postings in the books as they are now (014) each account has
    /// on each date: `account → date → postings`, no date with none.
    ///
    /// Maintained incrementally so the FR-3 AC2 close rule ("no transactions
    /// after the close date") is a lookup instead of a full-DAG scan on every
    /// local `close`, and so is T98's authoring exception
    /// ([`Self::holds_posting_in`]: a `close` whose interval already holds a
    /// posting does not bind this node's writes). An entry's old versions and
    /// the reversals of them don't count, or one typed into 2062 by mistake
    /// and corrected would keep its account open until then. Counts over the
    /// records held, so it is order-insensitive: every path that puts a
    /// transaction into the DAG also calls [`Self::index_directive`], and
    /// every path that takes one out rebuilds the read model wholesale
    /// ([`Self::build`]), so the index cannot go stale in either direction.
    posting_dates: HashMap<String, BTreeMap<NaiveDate, usize>>,
    /// Indexed postings whose amount is outside the amount cap
    /// ([`crate::limits::MAXIMUM_AMOUNT_MAGNITUDE`]); informational — see
    /// [`Self::over_cap_posting_count`].
    over_cap_postings: usize,
    /// What names an older version of an entry (014).
    corrections: Corrections,
    /// The cleared marks the records held add up to (019): taken as each
    /// record is indexed, and the same in whatever order.
    cleared: crate::cleared_record::ClearedMarks,
    /// Each account's last statement (020), from the reconciliations held.
    statements: crate::reconciliation_record::Statements,
    /// The moves of the closing date held (023).
    closing: crate::closing_record::ClosingDates,
}

impl ReadModel {
    /// Build the read model from a set of directives.
    pub fn build(directives: &[Directive]) -> Self {
        let mut model = ReadModel {
            account_balances: HashMap::new(),
            transactions: Vec::new(),
            transaction_identifier_index: HashMap::new(),
            untimed_index: HashMap::new(),
            alike: HashMap::new(),
            batches: HashMap::new(),
            matched: Vec::new(),
            undone_by: HashMap::new(),
            out_of_display_order: false,
            account_postings: HashMap::new(),
            posting_dates: HashMap::new(),
            over_cap_postings: 0,
            corrections: Corrections::default(),
            cleared: crate::cleared_record::ClearedMarks::default(),
            statements: crate::reconciliation_record::Statements::default(),
            closing: crate::closing_record::ClosingDates::default(),
        };

        // Sort directives by canonical order for consistent processing.
        let mut sorted: Vec<&Directive> = directives.iter().collect();
        sorted.sort_by(|first, second| {
            first
                .date()
                .cmp(&second.date())
                .then_with(|| first.type_priority().cmp(&second.type_priority()))
        });

        for directive in sorted {
            model.index_directive(directive);
        }

        // Sort transactions into the shared order.
        let mut order: Vec<usize> = (0..model.transactions.len()).collect();
        order.sort_by(|&first, &second| {
            let transactions = &model.transactions;
            model.display_order(&transactions[first], &transactions[second])
        });
        let mut unsorted: Vec<Option<IndexedTransaction>> =
            model.transactions.drain(..).map(Some).collect();
        let sorted = order.iter().filter_map(|&index| unsorted[index].take());
        model.transactions.extend(sorted);
        model.out_of_display_order = false;

        // Rebuild txid_index after sorting.
        model.transaction_identifier_index.clear();
        for (index, indexed) in model.transactions.iter().enumerate() {
            model
                .transaction_identifier_index
                .insert(indexed.transaction_identifier.clone(), index);
        }
        let mut places = vec![0; order.len()];
        for (place, &index) in order.iter().enumerate() {
            places[index] = place;
        }
        for index in model.untimed_index.values_mut() {
            *index = places[*index];
        }
        for index in model.alike.values_mut().flatten() {
            *index = places[*index];
        }

        model
    }

    /// The txid of the entry held that is `transaction` but for the time it
    /// was entered: what a retry of it finds (011 unit 26). `transaction` has
    /// its author and format, if its id covers them.
    pub fn entry_but_for_its_time(&self, transaction: &Transaction) -> Option<&str> {
        let digest = untimed_digest(transaction);
        // One written before entries had times is held under this very id.
        let index = self
            .transaction_identifier_index
            .get(&hexadecimal(&digest))
            .or_else(|| self.untimed_index.get(&digest))?;
        Some(&self.transactions[*index].transaction_identifier)
    }

    /// The entries that are, or ever were, the transaction `transaction` is
    /// (017, [`own_digest`]): each by its first version, with whether it is in
    /// the books now, in the journal's order. An entry edited since it was
    /// entered still counts, by the version it was; a deleted one is listed as
    /// not in the books, and doesn't stop the transaction being entered again,
    /// but by an import (025), which passes over it too.
    pub fn entries_alike(&self, transaction: &Transaction) -> Vec<(&IndexedTransaction, bool)> {
        let Some(versions) = self.alike.get(&own_digest(transaction)) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut entries: Vec<&IndexedTransaction> = versions
            .iter()
            .map(|&index| self.entry_identifier(&self.transactions[index].transaction_identifier))
            .filter(|entry| seen.insert(*entry))
            .filter_map(|entry| self.transaction(entry))
            .collect();
        self.sort(&mut entries);
        let entries = entries.into_iter();
        let live = |entry: &IndexedTransaction| {
            self.current_version(&entry.transaction_identifier)
                .is_some()
        };
        entries.map(|entry| (entry, live(entry))).collect()
    }

    /// Whether the record is in the books as they are now (014): not an
    /// entry's old version, nor the reversal of one.
    pub fn counts(&self, transaction_identifier: &str) -> bool {
        self.transaction(transaction_identifier)
            .is_some_and(|indexed| indexed.counted)
    }

    /// The current version of the entry `transaction_identifier` is a version
    /// of (014): itself, for one never changed. None for a deleted entry, a
    /// reversal, or a txid that isn't held.
    pub fn current_version(&self, transaction_identifier: &str) -> Option<&str> {
        let indexed = self.transaction(transaction_identifier)?;
        if indexed.counted {
            return Some(&indexed.transaction_identifier);
        }
        self.corrections
            .live_versions(transaction_identifier)
            .next()
    }

    /// What each line of the record `transaction_identifier` is (019, 020),
    /// by the one rule ([`crate::cleared_record::ClearedMarks::named_lines`]):
    /// a line of an entry's current version is reconciled when a
    /// reconciliation names it, and cleared when a bank row is on it or the
    /// latest mark naming it marks it. Not cleared: every line of an older
    /// version, a deleted entry or a reversal. Empty for a txid that isn't
    /// held.
    pub fn cleared_lines(&self, transaction_identifier: &str) -> Vec<LineStatus> {
        let Some(indexed) = self.transaction(transaction_identifier) else {
            return Vec::new();
        };
        let entry = &indexed.transaction;
        if !indexed.counted {
            return vec![LineStatus::NotCleared; entry.postings.len()];
        }
        let entry_identifier = self.entry_identifier(transaction_identifier);
        self.cleared.lines(entry_identifier, entry)
    }

    /// The last statement `account` was reconciled to in `currency` (020):
    /// undone ones passed over (022).
    pub fn last_statement(&self, account: &str, currency: &str) -> Option<&Statement> {
        self.statements.last(account, currency)
    }

    /// Every reconciliation held, with the undos (022).
    pub fn statements(&self) -> &crate::reconciliation_record::Statements {
        &self.statements
    }

    /// The moves of the closing date held (023).
    pub fn closing_dates(&self) -> &crate::closing_record::ClosingDates {
        &self.closing
    }

    /// The date the books are closed through (023); none: every period
    /// open.
    pub fn closing_date(&self) -> Option<chrono::NaiveDate> {
        self.closing.closing_date()
    }

    /// What the reconciliation `held` said when it was finished (022), from
    /// the lines its records name, each of which holds its amount: the
    /// lines lowering the account's balance and the others, and the
    /// beginning balance, its ending balance less what they come to. Lines
    /// named in another currency count for nothing. Each total has at least
    /// the ending balance's decimals.
    pub fn as_finished(
        &self,
        held: &crate::reconciliation_record::Held,
    ) -> Result<AsFinished, OutOfRange> {
        let ending = &held.statement.ending_balance;
        let (mut payments, mut deposits) = ((0, ExactSum::default()), (0, ExactSum::default()));
        let amounts = held.names.iter();
        let amounts = amounts.filter_map(|name| crate::cleared_record::amount_named(name));
        let amounts = amounts.filter(|(_, currency)| *currency == ending.currency);
        for (number, _) in amounts {
            let (count, total) = if number.is_sign_negative() && !number.is_zero() {
                &mut payments
            } else {
                &mut deposits
            };
            *count += 1;
            total.add(number);
        }
        let mut lines = payments.1.clone();
        lines.merge(&deposits.1);
        let beginning = ExactAmount::from_decimal(ending.number).plus(lines.exact().negated());
        // A name writes its amount without trailing zeros (`-900`): a total
        // is written with at least the decimals the ending balance has, as
        // the lines' own amounts would give it.
        let scale = ending.number.scale();
        let total = |(count, total): (usize, ExactSum)| -> Result<LinesTotal, OutOfRange> {
            let mut total = total.exact().reported()?.value;
            if total.scale() < scale {
                total.rescale(scale);
            }
            Ok(LinesTotal { count, total })
        };
        Ok(AsFinished {
            beginning_balance: beginning.reported()?.value,
            payments: total(payments)?,
            deposits: total(deposits)?,
        })
    }

    /// What the reconciliation `held`'s lines are now, and what changed of
    /// them since it was finished (022 unit 2,
    /// [`crate::reconciliation_report`]).
    pub fn reconciliation_report<'a>(
        &'a self,
        held: &'a crate::reconciliation_record::Held,
    ) -> Vec<crate::reconciliation_report::ReportLine<'a>> {
        crate::reconciliation_report::lines(self, held)
    }

    /// The currencies `account` has lines in, in the books as they are now:
    /// a voided entry's lines aside.
    pub fn currencies_with_lines(&self, account: &str) -> BTreeSet<&str> {
        let entries = self.entries_with_lines_on(account);
        let lines = entries.flat_map(|entry| &entry.transaction.postings);
        let lines = lines.filter(|posting| posting.account == account);
        let amounts = lines.filter_map(|posting| posting.amount.as_ref());
        amounts.map(|amount| amount.currency.as_str()).collect()
    }

    /// The entries in the books as they are now, a voided one aside, with a
    /// line on `account`, each once, in no order.
    fn entries_with_lines_on(&self, account: &str) -> impl Iterator<Item = &IndexedTransaction> {
        let identifiers = self.account_postings.get(account);
        let mut seen = HashSet::new();
        let identifiers = identifiers.into_iter().flatten();
        let identifiers = identifiers.filter(move |identifier| seen.insert(identifier.as_str()));
        let entries = identifiers.filter_map(|identifier| self.transaction(identifier));
        entries.filter(|entry| entry.counted && !entry.voided)
    }

    /// Where `account` stands in `currency` against the bank's statements
    /// (020), and what a statement dated `statement_date` takes: the lines
    /// on the account itself, in that currency, that are cleared and not
    /// reconciled, of entries dated on or before the statement, but for
    /// those the bank says it showed later ([`bank_date`]) and those in
    /// `leave_out` (an entry's current txid and the line's place).
    ///
    /// The one rule for "these lines are on this statement": the sums a
    /// person is shown and the call that finishes go by it.
    pub fn statement_lines(
        &self,
        account: &str,
        currency: &str,
        statement_date: Option<NaiveDate>,
        leave_out: &HashSet<(&str, usize)>,
    ) -> StatementLines {
        let mut statement = StatementLines::default();
        for entry in self.entries_with_lines_on(account) {
            let identifier = entry.transaction_identifier.as_str();
            let entry_identifier = self.entry_identifier(identifier);
            let lines = self
                .cleared
                .named_lines(entry_identifier, &entry.transaction);
            let lines = lines.into_iter().zip(&entry.transaction.postings);
            for (place, ((name, status), posting)) in lines.enumerate() {
                let amount = posting.amount.as_ref();
                let amount = amount.filter(|amount| amount.currency == currency);
                let (Some(name), Some(amount)) = (name, amount) else {
                    continue;
                };
                if posting.account != account {
                    continue;
                }
                let number = amount.number;
                if status == LineStatus::Reconciled {
                    statement.reconciled.add(number);
                    continue;
                }
                let Some(statement_date) = statement_date else {
                    continue;
                };
                let shown_by = bank_date(posting).map_or(entry.transaction.date, |shown| {
                    shown.max(entry.transaction.date)
                });
                if status != LineStatus::Cleared
                    || shown_by > statement_date
                    || leave_out.contains(&(identifier, place))
                {
                    continue;
                }
                let (count, total) = if number.is_sign_negative() && !number.is_zero() {
                    &mut statement.payments
                } else {
                    &mut statement.deposits
                };
                *count += 1;
                total.add(number);
                statement.names.push(name);
            }
        }
        statement
    }

    /// The cleared marks the records held add up to (019).
    pub fn cleared_marks(&self) -> &crate::cleared_record::ClearedMarks {
        &self.cleared
    }

    /// The other live versions of the entry whose current version this is
    /// (014): those a conflict left, the latest first.
    pub(crate) fn others_live(&self, current: &str) -> impl Iterator<Item = &str> {
        self.corrections.live_versions(current).skip(1)
    }

    /// The id of the entry the record is a version of, or the reversal of one
    /// (014): its first version's txid, the same through every edit. Any other
    /// record's own.
    pub fn entry_identifier<'a>(&'a self, transaction_identifier: &'a str) -> &'a str {
        self.corrections.first_version(transaction_identifier)
    }

    /// The history of the entry the record is a version of, or the reversal of
    /// one (014). None for a txid that isn't held.
    pub fn history(&self, transaction_identifier: &str) -> Option<History<'_>> {
        let indexed = self.transaction(transaction_identifier)?;
        let held = |identifier: &str| Some(&self.transaction(identifier)?.transaction);
        Some(
            self.corrections
                .history(&indexed.transaction_identifier, &held),
        )
    }

    /// The deleted entries (014), the latest deleted first by the time its
    /// server wrote; of two deletes of one version, the earlier.
    pub fn deleted_entries(&self) -> Vec<DeletedEntry<'_>> {
        let deleted = self.corrections.deleted();
        let mut deleted: Vec<DeletedEntry<'_>> = deleted
            .filter_map(|entry| self.deleted_entry(entry))
            .collect();
        deleted.sort_by_key(|entry| std::cmp::Reverse((entry.change.at, entry.change.record)));
        deleted
    }

    /// The entry `transaction_identifier` is a version of, if it is deleted:
    /// the version deleted and the delete, as [`Self::deleted_entries`] lists
    /// it.
    pub fn deleted_entry(&self, transaction_identifier: &str) -> Option<DeletedEntry<'_>> {
        let history = self.history(transaction_identifier)?;
        if history.current.is_some() {
            return None;
        }
        let changes = history.changes;
        let is_delete = |change: &&Change<'_>| change.applied && change.to.is_none();
        // Its last version's: one posted again after a delete (unit 4a) and
        // deleted since leaves two.
        let last = changes.iter().rev().find(is_delete)?.from;
        let mut deletes = changes.into_iter();
        let change = deletes.find(|change| is_delete(&change) && change.from == last)?;
        let version = self.transaction(change.from)?;
        Some(DeletedEntry { version, change })
    }

    /// Every transaction held, each version and reversal of every entry
    /// (023 unit 2), in no order that means anything.
    pub fn every_transaction(&self) -> impl Iterator<Item = &IndexedTransaction> {
        self.transactions.iter()
    }

    /// Every delete that takes effect (014 unit 4a): the txid of its reversal
    /// and of the version it reverses, in no order. Builds no history.
    pub fn deletes(&self) -> impl Iterator<Item = (&str, &str)> {
        self.corrections.effective().filter(|(reversal, _)| {
            let record = self.transaction(reversal);
            record.is_some_and(|record| !record.transaction.metadata.contains_key(REPLACED_BY))
        })
    }

    /// Every batch (016 unit 3): its id and when it was made, the latest
    /// first, by the time its server wrote and then by id.
    pub fn batches(&self) -> Vec<(&str, &str)> {
        let batches = self.batches.iter();
        let mut batches: Vec<(&str, &str)> = batches
            .map(|(batch, (_, at))| (batch.as_str(), at.as_str()))
            .collect();
        batches.sort_by_key(|(batch, at)| std::cmp::Reverse((*at, *batch)));
        batches
    }

    /// The batch `batch` (016 unit 3), if any record held says it is of it:
    /// when it was made, the first record it wrote here, and what it changed,
    /// each entry's changes in its history's order, the entries in the
    /// journal's. Costs the histories of the entries it changed.
    pub fn batch(&self, batch: &str) -> Option<BatchChanges<'_>> {
        // Its id as the books hold it, which what is answered borrows.
        let (batch, (records, at)) = self.batches.get_key_value(batch)?;
        let batch = batch.as_str();
        let mut seen = HashSet::new();
        let entries = records.iter();
        let entries = entries.map(|record| self.corrections.first_version(record));
        let entries: Vec<&str> = entries.filter(|entry| seen.insert(*entry)).collect();
        // In the journal's order, which every server shares.
        let mut entries: Vec<&IndexedTransaction> = entries
            .into_iter()
            .filter_map(|entry| self.transaction(entry))
            .collect();
        self.sort(&mut entries);
        let of_the_batch: HashSet<&str> = records.iter().map(String::as_str).collect();
        let mut changes = Vec::new();
        for entry in entries {
            // An entry the batch entered: its first version is the batch's.
            let keys = &entry.transaction.metadata;
            let first = entry.transaction_identifier.as_str();
            let is_new = !keys.contains_key(REVERSES) && !keys.contains_key(REPLACES);
            if is_new && of_the_batch.contains(first) {
                let entered_at = keys.get(crate::access_record::ENTERED_AT);
                changes.push(Change {
                    kind: ChangeKind::Added,
                    record: first,
                    from: first,
                    to: Some(first),
                    restores: None,
                    at: entered_at.map_or("", String::as_str),
                    applied: true,
                    batch: Some(batch),
                    undoes: keys.get(UNDOES_BATCH).map(String::as_str),
                });
            }
            let Some(history) = self.history(&entry.transaction_identifier) else {
                continue;
            };
            let made = history.changes.into_iter();
            changes.extend(made.filter(|change| change.batch == Some(batch)));
        }
        let undoes = changes.iter().find_map(|change| change.undoes);
        Some(BatchChanges {
            at,
            first: records.first()?,
            undoes,
            changes,
        })
    }

    /// The batches that undo `batch` (016 unit 4), the latest first, by the
    /// time each one's server wrote and then by id.
    pub fn undoing(&self, batch: &str) -> Vec<&str> {
        let undoing = self.undone_by.get(batch).into_iter().flatten();
        let mut undoing: Vec<(&str, &str)> = undoing
            .filter_map(|undo| Some((self.batches.get(undo)?.1.as_str(), undo.as_str())))
            .collect();
        undoing.sort_unstable_by_key(|undo| std::cmp::Reverse(*undo));
        undoing.into_iter().map(|(_, undo)| undo).collect()
    }

    /// The undos of `batch` that stand (016 unit 4): those no batch has undone
    /// in its turn, the latest first. With none, the batch isn't undone,
    /// whatever was undone and made again.
    pub fn standing_undos(&self, batch: &str) -> Vec<&str> {
        let mut undos = self.undoing(batch);
        undos.retain(|undo| self.undoing(undo).is_empty());
        undos
    }

    /// Whether the entry `change` was made to is still as that change left it
    /// (016 unit 4), so that an undo can put it back: the version it made is
    /// the entry's current one; or for a delete, the entry is deleted, and by
    /// that very delete.
    pub fn is_as_left_by(&self, change: &Change<'_>) -> bool {
        if !change.applied {
            return false;
        }
        match change.to {
            Some(made) => self.current_version(made) == Some(made),
            None => {
                let deleted = self.deleted_entry(change.from);
                deleted.is_some_and(|deleted| deleted.change.record == change.record)
            }
        }
    }

    /// How many batches there are.
    pub fn batch_count(&self) -> usize {
        self.batches.len()
    }

    /// Every version that restores a deleted entry (016), in no order. Builds
    /// no history.
    pub fn restores(&self) -> impl Iterator<Item = &IndexedTransaction> {
        let following = self.corrections.following();
        following
            .filter_map(|version| self.transaction(version))
            .filter(|version| version.transaction.metadata.contains_key(RESTORES))
    }

    /// Every version with a line a bank row was matched to (018), old
    /// versions included, in the order they were indexed. Builds no history.
    pub fn matched_versions(&self) -> impl Iterator<Item = &IndexedTransaction> {
        let matched = self.matched.iter();
        matched.filter_map(|version| self.transaction(version))
    }

    /// Whether an entry in the books as they are now has `link` (018): a
    /// bank row's link says which entry the row is.
    pub fn has_link(&self, link: &str) -> bool {
        let filter = JournalFilter {
            link: Some(link),
            ..JournalFilter::default()
        };
        self.journal_page(&filter, false, 0, 0).total > 0
    }

    /// Every record with a link that begins with `prefix`, old versions
    /// included, in no order (014 unit 4a): one pass, no sort.
    pub fn with_link_prefix<'a>(
        &'a self,
        prefix: &'a str,
    ) -> impl Iterator<Item = &'a IndexedTransaction> {
        self.transactions.iter().filter(move |indexed| {
            let links = &indexed.transaction.links;
            links.iter().any(|link| link.starts_with(prefix))
        })
    }

    /// [`Self::entry_identifier`] of a record in hand.
    fn entry_of<'a>(&'a self, indexed: &'a IndexedTransaction) -> &'a str {
        let identifier = &indexed.transaction_identifier;
        if indexed.corrected {
            self.corrections.first_version(identifier)
        } else {
            identifier
        }
    }

    /// The order every node shows transactions in: date, then lamport (none
    /// first), then txid, which is unique, so no two transactions tie. Boot
    /// sorts the journal by it and `register` sorts an account's entries by it
    /// (011 unit 6), so the two never disagree.
    ///
    /// Within a day an entry's versions, and the reversals of them, stand
    /// where its first version does (014), so an edit doesn't move it; among
    /// themselves by their own lamport and txid.
    fn display_order(
        &self,
        first: &IndexedTransaction,
        second: &IndexedTransaction,
    ) -> std::cmp::Ordering {
        let dates = first.transaction.date.cmp(&second.transaction.date);
        dates.then_with(|| self.place_in_day(first).cmp(&self.place_in_day(second)))
    }

    /// `entries` in [`Self::display_order`], each one's place worked out once:
    /// a corrected record's takes a few lookups.
    fn sort(&self, entries: &mut [&IndexedTransaction]) {
        entries.sort_by_cached_key(|entry| (entry.transaction.date, self.place_in_day(entry)));
    }

    /// The lamport and txid of the entry's first version, then its own.
    fn place_in_day<'a>(
        &'a self,
        indexed: &'a IndexedTransaction,
    ) -> (Option<u64>, &'a str, Option<u64>, &'a str) {
        let identifier = indexed.transaction_identifier.as_str();
        let lamport = indexed.transaction.lamport_clock();
        let entry = self.entry_of(indexed);
        let first = if entry == identifier {
            lamport
        } else {
            let first = self.transaction(entry);
            first.and_then(|first| first.transaction.lamport_clock())
        };
        (first, entry, lamport, identifier)
    }

    /// The transactions in the books as they are now (014), in the vector's
    /// order.
    pub(crate) fn counted(&self) -> impl DoubleEndedIterator<Item = &IndexedTransaction> {
        self.transactions.iter().filter(|indexed| indexed.counted)
    }

    /// The transactions a sum adds up (016): those in the books, but for the
    /// voided ones.
    fn summed(&self) -> impl Iterator<Item = &IndexedTransaction> {
        self.counted().filter(|indexed| !indexed.voided)
    }

    /// Index a single directive into the read model (for incremental updates).
    pub fn index_directive(&mut self, directive: &Directive) {
        if let Directive::Event(event) = directive {
            if crate::cleared_record::is_cleared_record(directive) {
                self.cleared.take(event);
            }
            if crate::reconciliation_record::is_reconciliation_record(directive) {
                self.cleared.take_reconciled(event);
                self.statements.take(event);
            }
            if crate::reconciliation_record::is_undo_record(directive) {
                self.cleared.take_undo(event);
                self.statements.take_undo(event);
            }
            if crate::closing_record::is_closing_record(directive) {
                self.closing.take(event);
            }
        }
        if let Directive::Transaction(transaction) = directive {
            let transaction_identifier = compute_content_identifier(directive);

            // Skip duplicates.
            if self
                .transaction_identifier_index
                .contains_key(&transaction_identifier)
            {
                return;
            }

            // Update running balances — exactly, so arrival order cannot
            // matter (H-17, T76; see `ExactSum`). Not a voided entry's (016).
            let voided = crate::corrections::is_voided(transaction);
            let lines = crate::corrections::bank_lines(transaction);
            if lines.iter().any(|line| line.matched) {
                self.matched.push(transaction_identifier.clone());
            }
            let batch = transaction.metadata.get(BATCH);
            if let Some(batch) = batch.filter(|batch| is_batch_identifier(batch)) {
                let (records, at) = self.batches.entry(batch.clone()).or_default();
                records.push(transaction_identifier.clone());
                let said = [CORRECTED_AT, crate::access_record::ENTERED_AT];
                let said = said.iter().find_map(|key| transaction.metadata.get(*key));
                if let Some(said) = said.filter(|said| **said > *at) {
                    at.clone_from(said);
                }
                let undone = transaction.metadata.get(UNDOES_BATCH);
                if let Some(undone) = undone.filter(|undone| is_batch_identifier(undone)) {
                    let undoing = self.undone_by.entry(undone.clone()).or_default();
                    undoing.insert(batch.clone());
                }
            }
            for posting in &transaction.postings {
                if let Some(amount) = posting.amount.as_ref().filter(|_| !voided) {
                    if !amount_within_cap(amount.number) {
                        self.over_cap_postings += 1;
                    }
                    // Use the raw posting amount (not weight) for account balances.
                    // Account balances track commodity units, not converted amounts.
                    self.account_balances
                        .entry(posting.account.clone())
                        .or_default()
                        .entry(amount.currency.clone())
                        .or_default()
                        .add(amount.number);
                }
            }

            // Index by account, and record the transaction's date against it
            // (see `posting_dates`).
            for posting in &transaction.postings {
                self.account_postings
                    .entry(posting.account.clone())
                    .or_default()
                    .push(transaction_identifier.clone());
                *self
                    .posting_dates
                    .entry(posting.account.clone())
                    .or_default()
                    .entry(transaction.date)
                    .or_default() += 1;
            }

            // Store the transaction, noting when it lands out of the shared
            // order (011 unit 13).
            let indexed = IndexedTransaction {
                transaction_identifier: transaction_identifier.clone(),
                transaction: transaction.clone(),
                counted: true,
                corrected: false,
                voided,
            };
            let index = self.transactions.len();
            self.transaction_identifier_index
                .insert(transaction_identifier.clone(), index);
            self.transactions.push(indexed);
            if entered_at(&transaction.metadata).is_some()
                && !crate::corrections::has_node_key(&transaction.metadata)
            {
                let digest = untimed_digest(transaction);
                self.untimed_index.entry(digest).or_insert(index);
            }
            if !transaction.metadata.contains_key(REVERSES) {
                let alike = self.alike.entry(own_digest(transaction)).or_default();
                alike.push(index);
            }
            // A correction may move records the model already has.
            if self.correct(&transaction_identifier, transaction) || self.is_out_of_place(index) {
                self.out_of_display_order = true;
            }
        }
    }

    /// Whether the transaction at `index` stands out of the shared order with
    /// a neighbour.
    fn is_out_of_place(&self, index: usize) -> bool {
        let around = &self.transactions[index.saturating_sub(1)..];
        around
            .windows(2)
            .take(2)
            .any(|pair| self.display_order(&pair[0], &pair[1]).is_gt())
    }

    /// Count what `transaction`, just indexed, brings into the books as they
    /// are now (014), and take back what it takes out: nothing, for an entry
    /// no correction names. Whether it belongs to a correction.
    fn correct(&mut self, transaction_identifier: &str, transaction: &Transaction) -> bool {
        let (transactions, index) = (&self.transactions, &self.transaction_identifier_index);
        let held = |identifier: &str| Some(&transactions[*index.get(identifier)?].transaction);
        let counts = self
            .corrections
            .arrived(transaction_identifier, transaction, &held);
        let corrects = !counts.is_empty();
        for (identifier, counts) in counts {
            let Some(&index) = self.transaction_identifier_index.get(&identifier) else {
                continue;
            };
            let indexed = &mut self.transactions[index];
            indexed.corrected = true;
            if indexed.counted == counts {
                continue;
            }
            indexed.counted = counts;
            let (date, voided) = (indexed.transaction.date, indexed.voided);
            for posting in &indexed.transaction.postings {
                let dates = self.posting_dates.entry(posting.account.clone());
                let dates = dates.or_default();
                let postings = dates.entry(date).or_default();
                if counts {
                    *postings += 1;
                } else {
                    *postings -= 1;
                    if *postings == 0 {
                        dates.remove(&date);
                    }
                }
                let Some(amount) = posting.amount.as_ref().filter(|_| !voided) else {
                    continue;
                };
                if counts {
                    let balances = self.account_balances.entry(posting.account.clone());
                    add_to(balances.or_default(), amount);
                } else {
                    take_back(&mut self.account_balances, &posting.account, amount);
                }
            }
        }
        corrects
    }

    /// Replace the stored copy of an already-indexed transaction with
    /// `directive` — same txid, same postings, a changed envelope (L-74).
    ///
    /// `finalize_operator_input` rewrites the envelope of a DAG directive in
    /// place after boot indexed a clone of it here, so `journal` served the
    /// hand-typed record as `author: "local"`, unsigned, until the next
    /// restart while `transaction(txid)` served the finalised copy. The body
    /// is what the txid and every balance are computed from, and the body is
    /// unchanged, so nothing but the stored copy moves: no balance, no
    /// posting index, no date index. A directive this model has not indexed,
    /// or a non-transaction, is indexed as [`Self::index_directive`] would.
    pub fn reindex_directive(&mut self, directive: &Directive) {
        let Directive::Transaction(transaction) = directive else {
            return;
        };
        let transaction_identifier = compute_content_identifier(directive);
        match self
            .transaction_identifier_index
            .get(&transaction_identifier)
        {
            Some(&index) => {
                debug_assert_eq!(
                    self.transactions[index].transaction.postings, transaction.postings,
                    "reindex_directive is for an envelope change; the body is the txid"
                );
                self.transactions[index].transaction = transaction.clone();
                // 011 unit 13: the envelope holds the lamport, which the
                // shared order sorts on — boot sorts hand-typed lines by a
                // placeholder one, then finalizes them here — so the copy
                // may now stand out of order with a neighbour. An entry's
                // later versions stand where it does (014), wherever they are.
                if self.transactions[index].corrected || self.is_out_of_place(index) {
                    self.out_of_display_order = true;
                }
            }
            None => self.index_directive(directive),
        }
    }

    // ── Report queries ───────────────────────────────────────────────────
    //
    // Each report has an infallible form, whose signature predates T76, and a
    // `try_*` form. They compute the same figures; an out-of-range figure
    // ([`OutOfRange`], unreachable inside the amount cap) reads as
    // `±Decimal::MAX` flagged inexact in the first and refuses the report in
    // the second. Every figure is one exact sum reported once by rule R
    // ([`ExactAmount::reported`]).

    /// Trial balance at a given date (FR-2 AC1).
    ///
    /// Every account's balance as a debit or a credit, per currency (`debits`,
    /// `credits`, 011 unit 2a), and as one figure adding every currency together
    /// (`debit`, `credit`: what the deprecated API fields serve).
    pub fn trial_balance(&self, at: NaiveDate) -> TrialBalanceReport {
        self.trial_balance_checked(at).0
    }

    /// [`Self::trial_balance`], refusing a report with an out-of-range figure.
    pub fn try_trial_balance(&self, at: NaiveDate) -> Result<TrialBalanceReport, OutOfRange> {
        in_range(self.trial_balance_checked(at))
    }

    fn trial_balance_checked(&self, at: NaiveDate) -> (TrialBalanceReport, bool) {
        let sums = self.sums_where(None, |date| date <= at);
        let mut out_of_range = false;
        let mut exact = true;
        let mut rows = Vec::new();
        let mut total_debit = ExactAmount::ZERO;
        let mut total_credit = ExactAmount::ZERO;

        // Collect all accounts, sorted.
        let mut accounts: Vec<&str> = sums.keys().copied().collect();
        accounts.sort();

        // Per currency (011 unit 2a): every currency posted to is in both
        // totals, so a total starts at zero for each one.
        let mut total_debits: BTreeMap<String, ExactAmount> = BTreeMap::new();
        let mut total_credits: BTreeMap<String, ExactAmount> = BTreeMap::new();

        for account in accounts {
            // The deprecated one figure: every currency added together,
            // exact, in currency order, then reported once (T76).
            let net = sums[account]
                .values()
                .fold(ExactAmount::ZERO, |net, sum| net.plus(sum.exact()));

            let (debit, credit) = if net.is_negative() {
                (ExactAmount::ZERO, net.negated())
            } else {
                (net, ExactAmount::ZERO)
            };

            total_debit = total_debit.plus(debit);
            total_credit = total_credit.plus(credit);

            let debit = debit.figure(&mut out_of_range);
            let credit = credit.figure(&mut out_of_range);
            let mut row_exact = debit.exact && credit.exact;

            // Each currency on its own: a positive balance is a debit, a
            // negative one a credit shown positive, a zero neither.
            let mut debits = CurrencyBalances::new();
            let mut credits = CurrencyBalances::new();
            for (currency, sum) in exact_balances(&sums[account]) {
                total_debits
                    .entry(currency.clone())
                    .or_insert(ExactAmount::ZERO);
                total_credits
                    .entry(currency.clone())
                    .or_insert(ExactAmount::ZERO);
                if sum.is_zero() {
                    continue;
                }
                let (side, total, amount) = if sum.is_negative() {
                    (&mut credits, &mut total_credits, sum.negated())
                } else {
                    (&mut debits, &mut total_debits, sum)
                };
                if let Some(running) = total.get_mut(&currency) {
                    *running = running.plus(amount);
                }
                let figure = amount.figure(&mut out_of_range);
                row_exact &= figure.exact;
                side.insert(currency, figure.value);
            }

            exact &= row_exact;
            rows.push(TrialBalanceRow {
                account: account.to_owned(),
                debit: debit.value,
                credit: credit.value,
                debits,
                credits,
                exact: row_exact,
            });
        }

        let mut report_totals = |totals: BTreeMap<String, ExactAmount>| -> CurrencyBalances {
            totals
                .into_iter()
                .map(|(currency, total)| {
                    let figure = total.figure(&mut out_of_range);
                    exact &= figure.exact;
                    (currency, figure.value)
                })
                .collect()
        };
        let total_debits = report_totals(total_debits);
        let total_credits = report_totals(total_credits);

        let total_debit = total_debit.figure(&mut out_of_range);
        let total_credit = total_credit.figure(&mut out_of_range);
        let report = TrialBalanceReport {
            at,
            rows,
            total_debit: total_debit.value,
            total_credit: total_credit.value,
            total_debits,
            total_credits,
            exact: exact && total_debit.exact && total_credit.exact,
        };
        (report, out_of_range)
    }

    /// Balance sheet at a given date (FR-2 AC2, §3.7.1).
    ///
    /// Includes the Net-Income closing entry into Equity.
    pub fn balance_sheet(&self, at: NaiveDate) -> BalanceSheetReport {
        self.balance_sheet_checked(at, None).0
    }

    /// [`Self::balance_sheet`], refusing a report with an out-of-range figure.
    pub fn try_balance_sheet(&self, at: NaiveDate) -> Result<BalanceSheetReport, OutOfRange> {
        in_range(self.balance_sheet_checked(at, None))
    }

    /// [`Self::try_balance_sheet`] for a company whose fiscal year containing
    /// `at` began on `year_start` (011 unit 7a): income less expenses dated
    /// before it is `Equity:Retained-Earnings`, and from it to `at`
    /// `Equity:Net-Income`, each only when not zero and each the exact sum of
    /// its own period (T76), so the two add up to the all-years line. With
    /// `year_start` none, or after `at`, the one all-years line as before.
    pub fn try_balance_sheet_from(
        &self,
        at: NaiveDate,
        year_start: Option<NaiveDate>,
    ) -> Result<BalanceSheetReport, OutOfRange> {
        in_range(self.balance_sheet_checked(at, year_start.filter(|start| *start <= at)))
    }

    fn balance_sheet_checked(
        &self,
        at: NaiveDate,
        year_start: Option<NaiveDate>,
    ) -> (BalanceSheetReport, bool) {
        let sums = self.sums_where(None, |date| date <= at);
        // 011 unit 7a: the fiscal year start splits income less expenses.
        let split = year_start.map(|start| FiscalYearSums {
            before: self.sums_where(None, |date| date < start),
            during: self.sums_where(None, |date| start <= date && date <= at),
        });
        balance_sheet_of(at, &sums, split.as_ref())
    }

    /// Balance sheets at several dates from one pass of the books (011 unit
    /// 12), each with the fiscal year start of its own date as
    /// [`Self::try_balance_sheet_from`] takes it, and each equal to what
    /// that call answers for it. Refused with the index of the first date
    /// whose sheet has a figure out of range.
    pub fn try_balance_sheets_from(
        &self,
        dates: &[(NaiveDate, Option<NaiveDate>)],
    ) -> Result<Vec<BalanceSheetReport>, (usize, OutOfRange)> {
        let dates: Vec<(NaiveDate, Option<NaiveDate>)> = dates
            .iter()
            .map(|&(at, year_start)| (at, year_start.filter(|start| *start <= at)))
            .collect();
        let cuts = dates
            .iter()
            .flat_map(|&(at, year_start)| [at.succ_opt(), year_start])
            .flatten()
            .collect();
        let split = self.interval_sums(cuts);
        dates
            .iter()
            .enumerate()
            .map(|(index, &(at, year_start))| {
                let after = at.succ_opt();
                let sums = split.sums_between(None, after);
                let fiscal_year = year_start.map(|start| FiscalYearSums {
                    before: split.sums_between(None, Some(start)),
                    during: split.sums_between(Some(start), after),
                });
                in_range(balance_sheet_of(at, &sums, fiscal_year.as_ref()))
                    .map_err(|error| (index, error))
            })
            .collect()
    }

    /// Income statement for a date range (FR-2 AC3).
    pub fn income_statement(&self, from: NaiveDate, to: NaiveDate) -> IncomeStatementReport {
        self.income_statement_checked(from, to).0
    }

    /// [`Self::income_statement`], refusing a report with an out-of-range
    /// figure.
    pub fn try_income_statement(
        &self,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<IncomeStatementReport, OutOfRange> {
        in_range(self.income_statement_checked(from, to))
    }

    /// Income statements for several periods `(from, to)` from one pass of
    /// the books (011 unit 12), each equal to what
    /// [`Self::try_income_statement`] answers for it, in the order given.
    /// Refused with the index of the first period whose statement has a
    /// figure out of range.
    pub fn try_income_statements(
        &self,
        periods: &[(NaiveDate, NaiveDate)],
    ) -> Result<Vec<IncomeStatementReport>, (usize, OutOfRange)> {
        let cuts = periods
            .iter()
            .flat_map(|&(from, to)| [Some(from), to.succ_opt()])
            .flatten()
            .collect();
        let split = self.interval_sums(cuts);
        periods
            .iter()
            .enumerate()
            .map(|(index, &(from, to))| {
                let sums = split.sums_between(Some(from), to.succ_opt());
                in_range(income_statement_of(from, to, &sums)).map_err(|error| (index, error))
            })
            .collect()
    }

    /// The income statement from `from` to `to`, and one for each value of
    /// `grouping` among its lines (011 unit 7b). The groups' exact sums add up
    /// to the total's. Past `limits` it stops reading and refuses, so a
    /// grouping by something unique to each entry costs no more than the
    /// largest answer.
    pub fn try_grouped_income_statement(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        grouping: ReportGrouping<'_>,
        limits: GroupLimits,
    ) -> Result<GroupedIncomeStatementReport, GroupingRefused> {
        let mut named: BTreeMap<&str, AccountSums<'_>> = BTreeMap::new();
        let mut unnamed: AccountSums<'_> = HashMap::new();
        let mut rows = 0usize;
        for indexed in self.summed() {
            let transaction = &indexed.transaction;
            if transaction.date < from || transaction.date > to {
                continue;
            }
            for posting in &transaction.postings {
                let Some(ref amount) = posting.amount else {
                    continue;
                };
                if !matches!(account_root(&posting.account), "Income" | "Expenses") {
                    continue;
                }
                let sums = match grouping.value_of(transaction, posting) {
                    Some(value) => {
                        if !named.contains_key(value) && named.len() == limits.groups {
                            return Err(GroupingRefused::TooManyGroups);
                        }
                        named.entry(value).or_default()
                    }
                    None => &mut unnamed,
                };
                let balances = sums.entry(posting.account.as_str()).or_default();
                if !balances.contains_key(&amount.currency) {
                    if rows == limits.rows {
                        return Err(GroupingRefused::TooManyRows);
                    }
                    rows += 1;
                }
                add_to(balances, amount);
            }
        }
        let statement = |sums: &AccountSums<'_>| {
            in_range(income_statement_of(from, to, sums)).map_err(GroupingRefused::OutOfRange)
        };
        let mut groups = named
            .iter()
            .map(|(value, sums)| Ok((Some((*value).to_owned()), statement(sums)?)))
            .collect::<Result<Vec<_>, GroupingRefused>>()?;
        if !unnamed.is_empty() {
            groups.push((None, statement(&unnamed)?));
        }
        Ok(GroupedIncomeStatementReport {
            groups,
            total: self
                .try_income_statement(from, to)
                .map_err(GroupingRefused::OutOfRange)?,
        })
    }

    /// Statements of cash flows for several periods `(from, to)` from one
    /// pass of the books (011 unit 12b), in the order given. `group_of` sorts
    /// each Assets, Liabilities and Equity account; Income and Expenses are
    /// net income. Refused with the index of the first period whose
    /// statement has a figure out of range. A period whose `from` is after its
    /// `to` has no postings, and its cash at the end is its cash at the start;
    /// the API refuses one (`INVALID_PERIOD`).
    pub fn try_cash_flow_statements(
        &self,
        periods: &[(NaiveDate, NaiveDate)],
        group_of: impl Fn(&str) -> CashFlowGroup,
    ) -> Result<Vec<CashFlowReport>, (usize, OutOfRange)> {
        let cuts = periods
            .iter()
            .flat_map(|&(from, to)| [Some(from), to.succ_opt()])
            .flatten()
            .collect();
        let split = self.interval_sums(cuts);
        periods
            .iter()
            .enumerate()
            .map(|(index, &(from, to))| {
                let during = split.sums_between(Some(from), to.succ_opt());
                let before = split.sums_between(None, Some(from));
                in_range(cash_flow_of(from, to, &during, &before, &group_of))
                    .map_err(|error| (index, error))
            })
            .collect()
    }

    fn income_statement_checked(
        &self,
        from: NaiveDate,
        to: NaiveDate,
    ) -> (IncomeStatementReport, bool) {
        let sums = self.sums_where(None, |date| from <= date && date <= to);
        income_statement_of(from, to, &sums)
    }

    /// Journal of transactions, optionally filtered (FR-2 AC4).
    pub fn journal(
        &self,
        account: Option<&str>,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
        limit: usize,
        offset: usize,
    ) -> Vec<&IndexedTransaction> {
        self.journal_with_link(account, from, to, None, limit, offset)
    }

    /// [`Self::journal`], and with `link` only the entries carrying that link
    /// (011 unit 4: an invoice and its payments share one), paged after
    /// every filter.
    pub fn journal_with_link(
        &self,
        account: Option<&str>,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
        link: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Vec<&IndexedTransaction> {
        self.journal_page(
            &JournalFilter {
                account,
                from,
                to,
                link,
                ..JournalFilter::default()
            },
            false,
            limit,
            offset,
        )
        .entries
    }

    /// The journal's entries matching `filter` (011 unit 13), in the order
    /// every node shares ([`Self::display_order`]: date, then lamport, then txid),
    /// newest first if `newest_first`, paged after the filters, with how many
    /// the filters match before the paging: the page and its total from one
    /// pass over one state of the books.
    pub fn journal_page(
        &self,
        filter: &JournalFilter<'_>,
        newest_first: bool,
        limit: usize,
        offset: usize,
    ) -> JournalPage<'_> {
        let matching = || {
            let transactions = self.transactions.iter();
            transactions.filter(|indexed| filter.keeps(indexed))
        };
        // In order already (the usual case): the page straight off the
        // vector, nothing collected but the page, and the total a count.
        // Otherwise the matching entries are sorted first.
        let (entries, total) = if self.out_of_display_order {
            let mut sorted: Vec<&IndexedTransaction> = matching().collect();
            self.sort(&mut sorted);
            let total = sorted.len();
            (
                page_of(sorted.into_iter(), newest_first, offset, limit),
                total,
            )
        } else {
            (
                page_of(matching(), newest_first, offset, limit),
                matching().count(),
            )
        };
        JournalPage { entries, total }
    }
}

/// `limit` entries after `offset`, from the newest end if `newest_first`.
fn page_of<'a>(
    entries: impl DoubleEndedIterator<Item = &'a IndexedTransaction>,
    newest_first: bool,
    offset: usize,
    limit: usize,
) -> Vec<&'a IndexedTransaction> {
    if newest_first {
        entries.rev().skip(offset).take(limit).collect()
    } else {
        entries.skip(offset).take(limit).collect()
    }
}

/// What [`ReadModel::journal_page`] keeps (011 unit 13): with `link`, the
/// entries carrying it; with `link_prefix`, those with a link that starts
/// with it (unit 5b: the bank feed's `plaid-`); with `from` and `to`, those
/// dated between them, inclusive; with `account`, those with a line on it.
/// With `include_corrected` (014), old versions and reversals too. With
/// `any_link` (014 unit 4c), only the entries in the books carrying one of
/// those links, whatever `include_corrected`. With `from_the_bank` (017 unit
/// 4), only the entries from the bank. With `voided` (011 unit 29), only the
/// voided ones.
#[derive(Debug, Clone, Copy, Default)]
pub struct JournalFilter<'a> {
    pub account: Option<&'a str>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub link: Option<&'a str>,
    pub link_prefix: Option<&'a str>,
    pub include_corrected: bool,
    pub any_link: Option<&'a HashSet<String>>,
    /// Only the entries from the bank (017 unit 4), as
    /// [`crate::corrections::is_from_the_bank_feed`] says.
    pub from_the_bank: bool,
    /// Only the voided entries (011 unit 29, 016): those in the journal at
    /// zero. With `include_corrected`, an entry's old voided versions too, and
    /// a voided entry deleted since.
    pub voided: bool,
}

/// A page of the journal and how many entries its filter matches before
/// the paging (011 unit 13).
#[derive(Debug, Clone)]
pub struct JournalPage<'a> {
    pub entries: Vec<&'a IndexedTransaction>,
    pub total: usize,
}

impl JournalFilter<'_> {
    fn keeps(&self, indexed: &IndexedTransaction) -> bool {
        let transaction = &indexed.transaction;
        (indexed.counted || self.include_corrected)
            && self
                .link
                .is_none_or(|link| transaction.links.iter().any(|carried| carried == link))
            && self.link_prefix.is_none_or(|prefix| {
                transaction
                    .links
                    .iter()
                    .any(|carried| carried.starts_with(prefix))
            })
            && (!self.from_the_bank || crate::corrections::is_from_the_bank_feed(transaction))
            && (!self.voided || indexed.voided)
            && self.any_link.is_none_or(|links| {
                indexed.counted
                    && transaction
                        .links
                        .iter()
                        .any(|carried| links.contains(carried))
            })
            && self.from.is_none_or(|from| transaction.date >= from)
            && self.to.is_none_or(|to| transaction.date <= to)
            && self.account.is_none_or(|account| {
                transaction
                    .postings
                    .iter()
                    .any(|posting| posting.account == account)
            })
    }
}

impl ReadModel {
    /// Look up a single transaction by txid.
    pub fn transaction(&self, transaction_identifier: &str) -> Option<&IndexedTransaction> {
        self.transaction_identifier_index
            .get(transaction_identifier)
            .and_then(|&index| self.transactions.get(index))
    }

    /// Look up an account's balances (optionally at a specific date).
    pub fn account_balance(
        &self,
        account: &str,
        at: Option<NaiveDate>,
    ) -> Option<AccountBalanceEntry> {
        self.account_balance_checked(account, at).0
    }

    /// `account` and every account under it (`Income:Sales` takes
    /// `Income:Sales:Online`, not `Income:SalesTax`) that has a line, in tree
    /// order — by name, part by part, so an account's sub-accounts follow it
    /// before a sibling such as `Income:Sales-Fees` (011 unit 6b, a register
    /// with its sub-accounts).
    pub fn accounts_with_lines_under(&self, account: &str) -> Vec<&str> {
        let mut accounts: Vec<&str> = self
            .account_postings
            .iter()
            .filter(|(name, identifiers)| {
                name.strip_prefix(account)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
                    && identifiers.iter().any(|identifier| self.counts(identifier))
            })
            .map(|(name, _)| name.as_str())
            .collect();
        // By part: `-` and digits sort before `:`, so plain text order would
        // put `Income:Sales-Online` between `Income:Sales` and its own
        // sub-accounts.
        accounts.sort_unstable_by(|first, second| first.split(':').cmp(second.split(':')));
        accounts
    }

    /// Every line of `account`, oldest first, with the account's balance just
    /// after it (011 unit 6, `register`): the account's entries in the order
    /// every node shares — date, then lamport, then txid — however they
    /// reached this node (a live node appends late arrivals), and each entry's
    /// lines of the account in their place. The balance is folded exactly,
    /// per currency, and reported once per row (T76); refused with
    /// [`OutOfRange`] if any figure is.
    pub fn try_register_lines(&self, account: &str) -> Result<Vec<RegisterLine<'_>>, OutOfRange> {
        self.try_register_lines_from(account, None)
    }

    /// [`Self::try_register_lines`], each line also with the account's
    /// running sum from `period_start` (011 unit 6c): zero before it, folded
    /// as the balance is, from the first line dated on or after it. Without
    /// a start, the same as the balance.
    pub fn try_register_lines_from(
        &self,
        account: &str,
        period_start: Option<NaiveDate>,
    ) -> Result<Vec<RegisterLine<'_>>, OutOfRange> {
        let Some(identifiers) = self.account_postings.get(account) else {
            return Ok(Vec::new());
        };
        let mut seen = HashSet::new();
        let mut entries: Vec<&IndexedTransaction> = identifiers
            .iter()
            .filter(|identifier| seen.insert(identifier.as_str()))
            .filter_map(|identifier| self.transaction(identifier))
            .filter(|entry| entry.counted)
            .collect();
        self.sort(&mut entries);
        // The same per-scale sum every report folds (T76), so a row's figure is
        // spelled as `account(name:)` spells it: adding amounts one by one
        // would print a cancelled finer scale (`100 + 19.99 - 19.99` as
        // `100.00`, where the sum reads `100`; review).
        let mut running: BTreeMap<String, ExactSum> = BTreeMap::new();
        let mut period: BTreeMap<String, ExactSum> = BTreeMap::new();
        let mut out_of_range = false;
        let mut lines = Vec::new();
        // The last row's figures, which a voided entry's row repeats.
        let mut balance_so_far = CurrencyBalances::new();
        let mut period_so_far = CurrencyBalances::new();
        let mut exact_so_far = true;
        for entry in entries {
            let in_period = period_start.is_some_and(|start| entry.transaction.date >= start);
            for (posting_index, posting) in entry.transaction.postings.iter().enumerate() {
                if posting.account != account {
                    continue;
                }
                // I2 resolves an elided amount before an entry is indexed, so
                // every line here has one; skipped, as the balances skip it.
                let Some(amount) = &posting.amount else {
                    continue;
                };
                // A voided entry's line is a row, and in no sum (016).
                if entry.voided {
                    lines.push(RegisterLine {
                        transaction_identifier: &entry.transaction_identifier,
                        entry_identifier: self.entry_of(entry),
                        transaction: &entry.transaction,
                        posting_index,
                        balance: balance_so_far.clone(),
                        period_balance: period_so_far.clone(),
                        exact: exact_so_far,
                    });
                    continue;
                }
                running
                    .entry(amount.currency.clone())
                    .or_default()
                    .add(amount.number);
                if in_period {
                    period
                        .entry(amount.currency.clone())
                        .or_default()
                        .add(amount.number);
                }
                let mut exact = true;
                let mut figures = |sums: &BTreeMap<String, ExactSum>| -> CurrencyBalances {
                    sums.iter()
                        .map(|(currency, total)| {
                            let figure = total.exact().figure(&mut out_of_range);
                            exact &= figure.exact;
                            (currency.clone(), figure.value)
                        })
                        .collect()
                };
                let balance = figures(&running);
                // Without a start the period is the whole history: the
                // balance itself, not folded twice.
                let period_balance = if period_start.is_some() {
                    figures(&period)
                } else {
                    balance.clone()
                };
                balance_so_far.clone_from(&balance);
                period_so_far.clone_from(&period_balance);
                exact_so_far = exact;
                lines.push(RegisterLine {
                    transaction_identifier: &entry.transaction_identifier,
                    entry_identifier: self.entry_of(entry),
                    transaction: &entry.transaction,
                    posting_index,
                    balance,
                    period_balance,
                    exact,
                });
            }
        }
        if out_of_range {
            Err(OutOfRange)
        } else {
            Ok(lines)
        }
    }

    /// [`Self::account_balance`], refusing an out-of-range figure.
    pub fn try_account_balance(
        &self,
        account: &str,
        at: Option<NaiveDate>,
    ) -> Result<Option<AccountBalanceEntry>, OutOfRange> {
        in_range(self.account_balance_checked(account, at))
    }

    fn account_balance_checked(
        &self,
        account: &str,
        at: Option<NaiveDate>,
    ) -> (Option<AccountBalanceEntry>, bool) {
        let exact_sums = match at {
            // Only this account's postings are summed; the cut is the same
            // `date <= at` every date-cut report uses.
            Some(date) => self
                .sums_where(Some(account), |posted| posted <= date)
                .get(account)
                .map(exact_balances),
            None => self.account_balances.get(account).map(exact_balances),
        };
        let mut out_of_range = false;
        let entry = exact_sums.map(|sums| balance_entry(account, sums, &mut out_of_range));
        (entry, out_of_range)
    }

    /// Balances for many `(account, date)` pairs, from **one** date-ordered
    /// sweep of the ledger (M-23).
    ///
    /// Answers exactly what calling [`Self::account_balance(account,
    /// Some(date))`](Self::account_balance) once per pair answers — including
    /// `None` for an account with no priced postings on or before its date —
    /// but walks the transactions once in total instead of once per pair.
    ///
    /// # Why this exists
    ///
    /// T32 wired balance assertions into `verify` (M-08) by calling
    /// `account_balance(acct, Some(date))` per `balance` directive. Each of
    /// those calls rebuilt the **whole-ledger** balance map — every transaction,
    /// every posting, a `String` allocated per account and per currency — and
    /// then kept one entry. That made `verify`
    /// O(assertions × transactions × postings), and the assertion count is
    /// attacker-supplied: `balance` directives are ~250 bytes, carry no
    /// lifecycle check, and need not name an account that exists. The 0922
    /// audit measured perfect quadratic scaling (171 ms / 656 ms / 2.61 s at
    /// 1000², 2000², 4000²) and >100k plantable assertions under the file cap.
    ///
    /// # Shape
    ///
    /// Queries are visited in ascending date order against a cursor into the
    /// date-ordered transactions, so the running totals are only ever carried
    /// *forward*: each query's snapshot is taken after advancing the cursor
    /// through every transaction dated `<= its date`. Only accounts some query
    /// asks about are accumulated, and their keys are borrowed from the query
    /// set rather than cloned per posting.
    ///
    /// Cost is O(T·P + Q log Q + T log T) — linear in the ledger, with the
    /// assertion count no longer multiplying it. The `T log T` term is paid
    /// only when the transaction vector is actually out of date order (see
    /// [`Self::date_ordered_transactions`]).
    ///
    /// # Semantics preserved from T32 (pinned by
    /// `checkpoint::tests::test_batched_assertions_match_per_assertion_evaluation`)
    ///
    /// - **`<= date`**: a transaction dated *on* the query date is included.
    ///   This is deliberately not beancount's start-of-day rule; see
    ///   [`crate::checkpoint::evaluate_balance_assertion`].
    /// - **Same-date queries** all see the same cut: advancing the cursor for
    ///   the first one leaves nothing for the rest to advance.
    /// - **Unknown accounts** yield `None`, which callers read as `0` — so
    ///   `balance Assets:Unknown 0 USD` still passes.
    /// - Postings with no amount contribute nothing and create no entry, as in
    ///   [`Self::account_balance`] (`sums_where`).
    pub fn balances_at_dates(&self, queries: &[(&str, NaiveDate)]) -> BatchedBalances {
        let mut entries: Vec<Option<AccountBalanceEntry>> = vec![None; queries.len()];
        if queries.is_empty() {
            return BatchedBalances {
                entries,
                postings_visited: 0,
            };
        }

        // The accounts anyone asked about. Accumulating only these keeps the
        // running map bounded by the query set rather than by the ledger's
        // account count, and lets every posting reuse a key borrowed from here
        // instead of allocating a `String` (M-23).
        let wanted: HashSet<&str> = queries.iter().map(|&(account, _)| account).collect();

        // Query visit order: ascending by date. Stable, so two queries on the
        // same date keep their input order — irrelevant to the answer, but it
        // keeps the sweep deterministic.
        let mut visit: Vec<usize> = (0..queries.len()).collect();
        visit.sort_by_key(|&index| queries[index].1);

        let order = self.date_ordered_transactions();
        let mut running: HashMap<&str, ExactBalances> = HashMap::new();
        let mut cursor = 0usize;
        let mut postings_visited = 0usize;

        for &query in &visit {
            let (account, at) = queries[query];

            // Carry the running totals forward to this query's date. The
            // cursor never rewinds, which is what makes the whole batch one
            // pass rather than one pass each.
            while cursor < order.len() {
                let transaction = &self.transactions[order[cursor]].transaction;
                if transaction.date > at {
                    break;
                }
                for posting in &transaction.postings {
                    postings_visited += 1;
                    let Some(ref amount) = posting.amount else {
                        continue;
                    };
                    // `get` rather than `contains`: it hands back the `&str`
                    // owned by `queries`, so the running map's key costs no
                    // allocation.
                    let Some(&key) = wanted.get(posting.account.as_str()) else {
                        continue;
                    };
                    // H-17: the same exact accumulator the live running
                    // totals use, so the two agree by construction.
                    add_to(running.entry(key).or_default(), amount);
                }
                cursor += 1;
            }

            // The entry carries the exact sums, so an assertion answered from
            // it is compared exactly (T76, L-79); an out-of-range figure is
            // reported saturated and can equal no claim.
            entries[query] = running
                .get(account)
                .map(|balances| balance_entry(account, exact_balances(balances), &mut false));
        }

        BatchedBalances {
            entries,
            postings_visited,
        }
    }

    /// Number of indexed transactions, every version and reversal included.
    pub fn transaction_count(&self) -> usize {
        self.transactions.len()
    }

    /// The latest date of any transaction in the books as they are now (014)
    /// with a posting on `account`.
    ///
    /// `None` when there is none. Backed by the
    /// [`posting_dates`](Self::posting_dates) index, so this is a lookup
    /// rather than a scan of every transaction.
    pub fn latest_posting_date(&self, account: &str) -> Option<NaiveDate> {
        let dates = self.posting_dates.get(account)?;
        dates.last_key_value().map(|(date, _)| *date)
    }

    /// Whether a transaction in the books as they are now (014) with a
    /// posting on `account` is dated inside
    /// `range` (T98 / M-09, decision (54): the interval a `close` closes — see
    /// [`crate::accounts::AccountState::deciding_close_interval`]). A peer that
    /// reverses every entry after its back-dated `close` makes it bind: it
    /// could delete them anyway, and an `open` undoes it.
    pub fn holds_posting_in(
        &self,
        account: &str,
        range: (std::ops::Bound<NaiveDate>, std::ops::Bound<NaiveDate>),
    ) -> bool {
        self.posting_dates
            .get(account)
            .is_some_and(|dates| dates.range(range).next().is_some())
    }

    /// Indexed postings whose amount is outside the amount cap
    /// ([`crate::limits::MAXIMUM_AMOUNT_MAGNITUDE`]).
    ///
    /// Informational. Zero whenever every directive reached the model through
    /// an ingress — the local API, peer ingest, reconcile, journal replay and
    /// the `.bean` parser at boot all refuse such an amount. Non-zero only for
    /// a model a library caller built from unvalidated directives. Balances
    /// stay exact either way ([`ExactSum`]); only such a model can hold a sum
    /// that is [`OutOfRange`].
    pub fn over_cap_posting_count(&self) -> usize {
        self.over_cap_postings
    }

    // ── Internal helpers ─────────────────────────────────────────────────

    /// Indices into [`Self::transactions`] of those counted (014), ascending by
    /// transaction date (M-23).
    ///
    /// [`Self::build`] leaves the vector sorted by `(date, lamport, txid)`, but
    /// [`Self::index_directive`] — the incremental path every insert uses —
    /// appends. A backdated directive arriving after boot (a gossiped older
    /// transaction, an adopted file edit) therefore leaves the vector out of
    /// date order, and [`Self::balances_at_dates`] sweeps it with a cursor that
    /// never rewinds, so it cannot just trust the vector's order.
    ///
    /// The check is O(T) and the common case really is already sorted, so the
    /// sort is paid only when a backdated append has actually happened. The
    /// sort is stable, so ties keep the vector's own `(date, lamport, txid)`
    /// order — balances are an exact sum over the cut ([`ExactSum`], H-17), so
    /// intra-date order does not affect the answer, representation included.
    fn date_ordered_transactions(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.transactions.len()).collect();
        let already_sorted = self
            .transactions
            .windows(2)
            .all(|pair| pair[0].transaction.date <= pair[1].transaction.date);
        if !already_sorted {
            order.sort_by_key(|&index| self.transactions[index].transaction.date);
        }
        order.retain(|&index| {
            let indexed = &self.transactions[index];
            indexed.counted && !indexed.voided
        });
        order
    }

    /// Exact per-account sums over the transactions whose date passes
    /// `included` — the one fold every date-cut report shares (H-17) — for
    /// every account, or only `account`.
    ///
    /// Walks the vector in arrival order, which is safe because the fold is
    /// exact ([`ExactSum`]): it equals the running totals and the batched
    /// sweep whatever order either of them walked.
    fn sums_where(
        &self,
        account: Option<&str>,
        included: impl Fn(NaiveDate) -> bool,
    ) -> HashMap<&str, ExactBalances> {
        let mut sums: HashMap<&str, ExactBalances> = HashMap::new();

        for indexed in self.summed() {
            if !included(indexed.transaction.date) {
                continue;
            }
            for posting in &indexed.transaction.postings {
                if account.is_some_and(|wanted| wanted != posting.account) {
                    continue;
                }
                if let Some(ref amount) = posting.amount {
                    add_to(sums.entry(posting.account.as_str()).or_default(), amount);
                }
            }
        }
        sums
    }

    /// Every posting's sums per account, split at `cuts` in one pass (011
    /// unit 12), and kept as a segment tree over the intervals.
    fn interval_sums(&self, mut cuts: Vec<NaiveDate>) -> IntervalSums<'_> {
        cuts.sort_unstable();
        cuts.dedup();
        let width = (cuts.len() + 1).next_power_of_two();
        let mut nodes: Vec<AccountSums<'_>> = vec![HashMap::new(); 2 * width];
        for indexed in self.summed() {
            let date = indexed.transaction.date;
            let leaf = &mut nodes[width + cuts.partition_point(|cut| *cut <= date)];
            for posting in &indexed.transaction.postings {
                if let Some(ref amount) = posting.amount {
                    add_to(leaf.entry(posting.account.as_str()).or_default(), amount);
                }
            }
        }
        for node in (1..width).rev() {
            let mut merged = nodes[2 * node].clone();
            merge_sums(&mut merged, &nodes[2 * node + 1]);
            nodes[node] = merged;
        }
        IntervalSums { cuts, width, nodes }
    }
}

/// The books' postings summed per account between dates, from one pass (011
/// unit 12): what the reports of several periods take each period from.
///
/// The cuts make intervals: interval `k` holds the dates on or after
/// `cuts[k - 1]` (no lower bound for the first) and before `cuts[k]` (no
/// upper bound for the last). They are the leaves of a segment tree, each
/// node the merge of its two children, so a run of intervals is the merge of
/// at most two nodes a level: a period costs `2 × log2(width)` merges at
/// most, not one per interval it spans (the unit's review: 120 nested
/// periods over 241 intervals merged about 14,400 intervals' sums).
struct IntervalSums<'a> {
    /// Ascending, each once.
    cuts: Vec<NaiveDate>,
    /// The leaves: the intervals (one more than the cuts), padded with empty
    /// ones to a power of two.
    width: usize,
    /// `nodes[width + k]` is interval `k`; `nodes[node]` merges
    /// `nodes[2 × node]` and `nodes[2 × node + 1]`; `nodes[0]` is unused.
    nodes: Vec<AccountSums<'a>>,
}

impl<'a> IntervalSums<'a> {
    /// The sums of the postings dated on or after `from` and before `before`,
    /// each `None` for no bound, and each one of the cuts: exactly what
    /// [`ReadModel::sums_where`] sums over those dates (T76: merging adds as
    /// adding one by one does, in any grouping).
    fn sums_between(&self, from: Option<NaiveDate>, before: Option<NaiveDate>) -> AccountSums<'a> {
        debug_assert!(
            [from, before]
                .into_iter()
                .flatten()
                .all(|cut| self.cuts.binary_search(&cut).is_ok()),
            "a bound must be one of the cuts"
        );
        let first = from.map_or(0, |cut| self.interval_starting(cut));
        let end = before.map_or(self.cuts.len() + 1, |cut| self.interval_starting(cut));
        let mut sums: AccountSums<'a> = HashMap::new();
        for node in self.nodes_covering(first, end) {
            merge_sums(&mut sums, &self.nodes[node]);
        }
        sums
    }

    /// The fewest nodes whose leaves are exactly the intervals `first` to
    /// `end`, `end` not included: at most two a level. None when `first` is
    /// not before `end`.
    fn nodes_covering(&self, first: usize, end: usize) -> Vec<usize> {
        let mut covering = Vec::new();
        let (mut left, mut right) = (first + self.width, end + self.width);
        while left < right {
            if left % 2 == 1 {
                covering.push(left);
                left += 1;
            }
            if right % 2 == 1 {
                right -= 1;
                covering.push(right);
            }
            left /= 2;
            right /= 2;
        }
        covering
    }

    /// The interval whose dates start on `cut`, one of the cuts.
    fn interval_starting(&self, cut: NaiveDate) -> usize {
        self.cuts.partition_point(|each| *each < cut) + 1
    }
}

/// Merge every account's sums in `from` into `into` (011 unit 12).
fn merge_sums<'a>(into: &mut AccountSums<'a>, from: &AccountSums<'a>) {
    for (account, balances) in from {
        let sums = into.entry(*account).or_default();
        for (currency, sum) in balances {
            match sums.get_mut(currency) {
                Some(running) => running.merge(sum),
                None => {
                    sums.insert(currency.clone(), sum.clone());
                }
            }
        }
    }
}

/// Add `amount` into an account's per-currency sums; only the first sighting
/// of a currency allocates its key.
fn add_to(balances: &mut ExactBalances, amount: &Amount) {
    match balances.get_mut(&amount.currency) {
        Some(sum) => sum.add(amount.number),
        None => {
            let mut sum = ExactSum::default();
            sum.add(amount.number);
            balances.insert(amount.currency.clone(), sum);
        }
    }
}

/// Take `amount` back out of an account's sums (014). A currency, and an
/// account, with no amount left goes too, as if it had never had one.
fn take_back(
    account_balances: &mut HashMap<String, ExactBalances>,
    account: &str,
    amount: &Amount,
) {
    let Some(balances) = account_balances.get_mut(account) else {
        return;
    };
    if let Some(sum) = balances.get_mut(&amount.currency) {
        sum.take_back(amount.number);
        if sum.partials.is_empty() && !sum.out_of_range {
            balances.remove(&amount.currency);
        }
    }
    if balances.is_empty() {
        account_balances.remove(account);
    }
}

/// Extract the root account type (e.g., "Assets" from "Assets:Cash:Checking").
fn account_root(account: &str) -> &str {
    account.split(':').next().unwrap_or(account)
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use rust_decimal_macros::dec;
    use std::collections::BTreeMap;

    fn make_date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    fn make_transaction(
        date: NaiveDate,
        narration: &str,
        postings: Vec<(&str, Decimal, &str)>,
    ) -> Directive {
        Directive::Transaction(Transaction {
            date,
            flag: Flag::Complete,
            payee: None,
            narration: Some(narration.to_owned()),
            tags: Vec::new(),
            links: Vec::new(),
            postings: postings
                .into_iter()
                .map(|(account, number, currency)| Posting {
                    account: account.to_owned(),
                    amount: Some(Amount {
                        number,
                        currency: currency.to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                })
                .collect(),
            metadata: BTreeMap::new(),
        })
    }

    fn sample_directives() -> Vec<Directive> {
        vec![
            // Jan 15: Initial funding.
            make_transaction(
                make_date(2024, 1, 15),
                "Initial funding",
                vec![
                    ("Assets:Cash", dec!(1000.00), "USD"),
                    ("Equity:Opening", dec!(-1000.00), "USD"),
                ],
            ),
            // Feb 1: Rent.
            make_transaction(
                make_date(2024, 2, 1),
                "Rent",
                vec![
                    ("Expenses:Rent", dec!(500.00), "USD"),
                    ("Assets:Cash", dec!(-500.00), "USD"),
                ],
            ),
            // Feb 15: Salary.
            make_transaction(
                make_date(2024, 2, 15),
                "Salary",
                vec![
                    ("Assets:Cash", dec!(3000.00), "USD"),
                    ("Income:Salary", dec!(-3000.00), "USD"),
                ],
            ),
            // Mar 1: Groceries.
            make_transaction(
                make_date(2024, 3, 1),
                "Groceries",
                vec![
                    ("Expenses:Food", dec!(200.00), "USD"),
                    ("Assets:Cash", dec!(-200.00), "USD"),
                ],
            ),
        ]
    }

    // ── Build ────────────────────────────────────────────────────────────

    #[test]
    fn test_build_empty() {
        let model = ReadModel::build(&[]);
        assert_eq!(model.transaction_count(), 0);
    }

    #[test]
    fn test_build_indexes_transactions() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);
        assert_eq!(model.transaction_count(), 4);
    }

    #[test]
    fn test_build_running_balances() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);

        // Assets:Cash = 1000 - 500 + 3000 - 200 = 3300
        let cash = model.account_balance("Assets:Cash", None).unwrap();
        assert_eq!(cash.balances.get("USD"), Some(&dec!(3300.00)));

        // Expenses:Rent = 500
        let rent = model.account_balance("Expenses:Rent", None).unwrap();
        assert_eq!(rent.balances.get("USD"), Some(&dec!(500.00)));
    }

    #[test]
    fn test_build_skips_non_transactions() {
        let mut directives = sample_directives();
        directives.push(Directive::Open(Open {
            date: make_date(2024, 1, 1),
            account: "Assets:Cash".to_owned(),
            currencies: vec!["USD".to_owned()],
            metadata: BTreeMap::new(),
        }));
        let model = ReadModel::build(&directives);
        assert_eq!(model.transaction_count(), 4); // Only transactions counted.
    }

    // ── Trial Balance ────────────────────────────────────────────────────

    #[test]
    fn test_trial_balance_totals_equal() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);
        let report = model.trial_balance(make_date(2024, 12, 31));

        assert_eq!(
            report.total_debit, report.total_credit,
            "FR-2 AC1: total debits == total credits"
        );
    }

    /// 011 unit 2a: each row gives each currency on its own, a positive
    /// balance as a debit and a negative one as a credit shown positive, and
    /// a currency that nets to zero in neither list. Every currency of any
    /// row is in both totals, `0` where it has none, and with no conversion
    /// each currency's totals match.
    ///
    /// Bug-catch: WU-R25 (credits not negated), WU-R26 (a zero balance listed
    /// as a debit), WU-R27 (a total only where a row has that side).
    #[test]
    fn the_trial_balance_gives_each_currency_on_its_own() {
        let day = make_date(2024, 1, 2);
        let directives = vec![
            make_transaction(
                day,
                "sale",
                vec![
                    ("Assets:Cash", dec!(10), "USD"),
                    ("Income:Sales", dec!(-10), "USD"),
                ],
            ),
            make_transaction(
                day,
                "trip",
                vec![
                    ("Expenses:Travel", dec!(5), "EUR"),
                    ("Assets:Cash", dec!(-5), "EUR"),
                ],
            ),
            make_transaction(
                day,
                "deposit",
                vec![
                    ("Assets:Bank", dec!(7), "USD"),
                    ("Income:Sales", dec!(-7), "USD"),
                ],
            ),
            make_transaction(
                day,
                "in",
                vec![
                    ("Assets:Clearing", dec!(3), "GBP"),
                    ("Equity:Opening", dec!(-3), "GBP"),
                ],
            ),
            make_transaction(
                day,
                "out",
                vec![
                    ("Equity:Opening", dec!(3), "GBP"),
                    ("Assets:Clearing", dec!(-3), "GBP"),
                ],
            ),
        ];
        let report = ReadModel::build(&directives).trial_balance(make_date(2024, 12, 31));
        let balances = |pairs: &[(&str, Decimal)]| -> CurrencyBalances {
            pairs
                .iter()
                .map(|(currency, number)| ((*currency).to_owned(), *number))
                .collect()
        };
        let row = |account: &str| {
            report
                .rows
                .iter()
                .find(|row| row.account == account)
                .unwrap_or_else(|| panic!("{account} row"))
        };

        let cash = row("Assets:Cash");
        assert_eq!(cash.debits, balances(&[("USD", dec!(10))]));
        assert_eq!(cash.credits, balances(&[("EUR", dec!(5))]));
        assert_eq!(cash.debit, dec!(5), "the deprecated figure adds currencies");
        assert_eq!(row("Expenses:Travel").debits, balances(&[("EUR", dec!(5))]));
        assert_eq!(row("Income:Sales").credits, balances(&[("USD", dec!(17))]));
        assert!(row("Income:Sales").debits.is_empty());
        for zero in ["Assets:Clearing", "Equity:Opening"] {
            assert!(row(zero).debits.is_empty(), "{zero} has no debit");
            assert!(row(zero).credits.is_empty(), "{zero} has no credit");
        }

        let totals = balances(&[("EUR", dec!(5)), ("GBP", dec!(0)), ("USD", dec!(17))]);
        assert_eq!(report.total_debits, totals);
        assert_eq!(report.total_credits, totals);
        assert!(report.exact);
    }

    /// 011 unit 2a: a per-currency figure rounded once makes its row inexact
    /// even where the deprecated one figure is exact (`1000 + 10^-28` USD
    /// beside `-10^-28` EUR adds up to `1000` exactly).
    ///
    /// Bug-catch: WU-R28 (a row's `exact` ignoring its per-currency figures).
    #[test]
    fn a_rounded_currency_figure_makes_its_row_inexact() {
        let day = make_date(2024, 1, 2);
        let dust = dec!(0.0000000000000000000000000001);
        let directives = vec![
            make_transaction(
                day,
                "pay",
                vec![
                    ("Assets:Cash", dec!(1000), "USD"),
                    ("Income:Salary", dec!(-1000), "USD"),
                ],
            ),
            make_transaction(
                day,
                "dust",
                vec![
                    ("Assets:Cash", dust, "USD"),
                    ("Income:Salary", -dust, "USD"),
                ],
            ),
            make_transaction(
                day,
                "dust back",
                vec![
                    ("Income:Salary", dust, "EUR"),
                    ("Assets:Cash", -dust, "EUR"),
                ],
            ),
        ];
        let report = ReadModel::build(&directives).trial_balance(make_date(2024, 12, 31));
        let cash = report
            .rows
            .iter()
            .find(|row| row.account == "Assets:Cash")
            .expect("Assets:Cash row");
        assert_eq!(cash.debit, dec!(1000), "the one figure is 1000 exactly");
        assert_eq!(cash.credits.get("EUR"), Some(&dust));
        assert!(!cash.exact, "1000 + 10^-28 USD is rounded");
    }

    /// 011 unit 2a: a per-currency total rounded once makes the report
    /// inexact even when every row and the deprecated totals are exact.
    /// `Assets:B` holds `10^-28` USD and `-10^-28` EUR, so its one figure is
    /// `0` while its USD debit joins `Assets:A`'s `1000`.
    ///
    /// Bug-catch: WU-R29 (the report's `exact` ignoring its per-currency
    /// totals).
    #[test]
    fn a_rounded_currency_total_makes_the_report_inexact() {
        let day = make_date(2024, 1, 2);
        let dust = dec!(0.0000000000000000000000000001);
        let directives = vec![
            make_transaction(
                day,
                "open",
                vec![
                    ("Assets:A", dec!(1000), "USD"),
                    ("Equity:Opening", dec!(-1000), "USD"),
                ],
            ),
            make_transaction(
                day,
                "dust",
                vec![("Assets:B", dust, "USD"), ("Equity:Other", -dust, "USD")],
            ),
            make_transaction(
                day,
                "dust back",
                vec![("Equity:Other", dust, "EUR"), ("Assets:B", -dust, "EUR")],
            ),
        ];
        let report = ReadModel::build(&directives).trial_balance(make_date(2024, 12, 31));
        assert!(
            report.rows.iter().all(|row| row.exact),
            "every row is exact"
        );
        assert_eq!(report.total_debit, dec!(1000));
        assert_eq!(report.total_credit, dec!(1000));
        assert!(!report.exact, "1000 + 10^-28 USD in the totals is rounded");
    }

    /// 011 unit 7a: a fiscal year start splits `Equity:Net-Income` into the
    /// years before it and the year since, each its own exact sum, adding up
    /// to the one line; a start after `at` (no year of it has begun) leaves
    /// the one line, as no start does.
    ///
    /// Bug-catch: WU-R91 (a start after `at` taken, so everything is Retained
    /// Earnings and the year's Net Income is gone).
    #[test]
    fn a_fiscal_year_start_splits_the_net_income_line() {
        let directives = vec![
            make_transaction(
                make_date(2025, 3, 1),
                "sale",
                vec![
                    ("Assets:Bank", dec!(1000), "USD"),
                    ("Income:Sales", dec!(-1000), "USD"),
                ],
            ),
            make_transaction(
                make_date(2025, 9, 1),
                "rent",
                vec![
                    ("Expenses:Rent", dec!(250), "USD"),
                    ("Assets:Bank", dec!(-250), "USD"),
                ],
            ),
        ];
        let model = ReadModel::build(&directives);
        let at = make_date(2026, 1, 31);
        let equity = |year_start: Option<NaiveDate>| -> Vec<(String, String)> {
            model
                .try_balance_sheet_from(at, year_start)
                .expect("in range")
                .equity
                .iter()
                .map(|entry| (entry.account.clone(), entry.balances["USD"].to_string()))
                .collect()
        };
        let one = vec![("Equity:Net-Income".to_owned(), "-750".to_owned())];
        assert_eq!(equity(None), one);
        assert_eq!(
            equity(Some(make_date(2025, 7, 1))),
            [
                ("Equity:Retained-Earnings".to_owned(), "-1000".to_owned()),
                ("Equity:Net-Income".to_owned(), "250".to_owned()),
            ]
        );
        assert_eq!(
            equity(Some(make_date(2026, 7, 1))),
            one,
            "a start after `at`"
        );
    }

    /// 011 unit 7a's review: a company that keeps real `Equity:Retained-Earnings`
    /// and `Equity:Net-Income` accounts (one that came from QuickBooks does)
    /// sees each name once: the computed amount is added into the real
    /// account's row, with a start and without, and the sheet still balances.
    ///
    /// Bug-catch: WU-R92 (a computed line beside a real account of the same
    /// name, two rows a UI keyed by name collapses).
    #[test]
    fn a_closing_line_merges_into_a_real_account_of_its_name() {
        let directives = vec![
            make_transaction(
                make_date(2025, 1, 1),
                "brought over",
                vec![
                    ("Assets:Bank", dec!(5000), "USD"),
                    ("Equity:Retained-Earnings", dec!(-4000), "USD"),
                    ("Equity:Net-Income", dec!(-1000), "USD"),
                ],
            ),
            make_transaction(
                make_date(2025, 3, 1),
                "sale",
                vec![
                    ("Assets:Bank", dec!(800), "USD"),
                    ("Income:Sales", dec!(-800), "USD"),
                ],
            ),
            make_transaction(
                make_date(2025, 9, 1),
                "sale",
                vec![
                    ("Assets:Bank", dec!(200), "USD"),
                    ("Income:Sales", dec!(-200), "USD"),
                ],
            ),
        ];
        let model = ReadModel::build(&directives);
        let at = make_date(2026, 1, 31);
        let sheet = |year_start: Option<NaiveDate>| {
            let report = model
                .try_balance_sheet_from(at, year_start)
                .expect("in range");
            let equity: Vec<(String, String)> = report
                .equity
                .iter()
                .map(|entry| (entry.account.clone(), entry.balances["USD"].to_string()))
                .collect();
            let total: Decimal = report
                .assets
                .iter()
                .chain(&report.liabilities)
                .chain(&report.equity)
                .map(|entry| entry.balances["USD"])
                .sum();
            (equity, total)
        };
        assert_eq!(
            sheet(None),
            (
                vec![
                    ("Equity:Net-Income".to_owned(), "-2000".to_owned()),
                    ("Equity:Retained-Earnings".to_owned(), "-4000".to_owned()),
                ],
                Decimal::ZERO
            ),
            "no start: the all-years line merged into the real Net-Income"
        );
        assert_eq!(
            sheet(Some(make_date(2025, 7, 1))),
            (
                vec![
                    ("Equity:Net-Income".to_owned(), "-1200".to_owned()),
                    ("Equity:Retained-Earnings".to_owned(), "-4800".to_owned()),
                ],
                Decimal::ZERO
            ),
            "with a start: each line merged into its real account"
        );
    }

    /// 011 unit 6: the register's balances are spelled as the account's own
    /// balance is: `100` then `19.99` and `-19.99` (one entry, the account on
    /// two of its lines) ends at `100`, as `account_balance` reports it, not
    /// `100.00`. Each of the two lines is its own row, with its place.
    ///
    /// Bug-catch: WU-R83 (the balance folded one amount at a time, so a
    /// cancelled finer scale stays in its spelling).
    #[test]
    fn the_register_spells_its_balances_as_the_account_does() {
        let day = make_date(2024, 1, 2);
        let directives = vec![
            make_transaction(
                day,
                "open",
                vec![
                    ("Assets:Bank", dec!(100), "USD"),
                    ("Equity:Opening", dec!(-100), "USD"),
                ],
            ),
            make_transaction(
                day,
                "in and out",
                vec![
                    ("Assets:Bank", dec!(19.99), "USD"),
                    ("Assets:Bank", dec!(-19.99), "USD"),
                ],
            ),
        ];
        let model = ReadModel::build(&directives);
        let lines = model.try_register_lines("Assets:Bank").expect("in range");
        let spelled: Vec<String> = lines
            .iter()
            .map(|line| line.balance.get("USD").expect("USD").to_string())
            .collect();
        let places: Vec<usize> = lines.iter().map(|line| line.posting_index).collect();
        let account = model
            .account_balance("Assets:Bank", None)
            .expect("a balance");
        assert_eq!(
            spelled.last().map(String::as_str),
            Some(account.balances["USD"].to_string().as_str()),
            "the last row is the account's balance, spelled alike"
        );
        assert_eq!(spelled, ["100", "119.99", "100"]);
        assert_eq!(
            places,
            [0, 0, 1],
            "both lines of the second entry, in place"
        );
    }

    #[test]
    fn test_trial_balance_at_date() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);

        // At Jan 31: only the initial funding.
        let report = model.trial_balance(make_date(2024, 1, 31));
        assert_eq!(report.rows.len(), 2); // Assets:Cash, Equity:Opening
        assert_eq!(report.total_debit, dec!(1000.00));
        assert_eq!(report.total_credit, dec!(1000.00));
    }

    #[test]
    fn test_trial_balance_rows_sorted() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);
        let report = model.trial_balance(make_date(2024, 12, 31));

        let accounts: Vec<&str> = report.rows.iter().map(|row| row.account.as_str()).collect();
        let mut sorted = accounts.clone();
        sorted.sort();
        assert_eq!(accounts, sorted, "Rows should be alphabetically sorted");
    }

    // ── Balance Sheet (§3.7.1) ───────────────────────────────────────────

    #[test]
    fn test_balance_sheet_closing_rule() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);
        let report = model.balance_sheet(make_date(2024, 12, 31));

        // Assets = Cash: 3300 USD
        assert_eq!(report.assets.len(), 1);
        assert_eq!(report.assets[0].account, "Assets:Cash");
        assert_eq!(report.assets[0].balances.get("USD"), Some(&dec!(3300.00)));

        // Equity = Opening (-1000) + Net-Income
        // Net-Income = Income(3000) - Expenses(500+200) = 2300
        let net_income_entry = report
            .equity
            .iter()
            .find(|entry| entry.account == "Equity:Net-Income")
            .expect("Should have Equity:Net-Income");
        // Net-Income = -(Income - Expenses) in equity (credit) sign.
        // Income = -3000 (credit), Expenses = 700 (debit).
        // Raw net_income = 3000 - 700 = 2300, negated to equity = -2300.
        assert_eq!(
            net_income_entry.balances.get("USD"),
            Some(&dec!(-2300.00)),
            "Net-Income = -(Income - Expenses) in equity sign convention"
        );

        // Assets = Liabilities + Equity (fundamental accounting equation).
        let sum_balances = |entries: &[AccountBalanceEntry], currency: &str| -> Decimal {
            entries
                .iter()
                .map(|entry| {
                    entry
                        .balances
                        .get(currency)
                        .copied()
                        .unwrap_or(Decimal::ZERO)
                })
                .sum()
        };

        let total_assets = sum_balances(&report.assets, "USD");
        let total_liabilities = sum_balances(&report.liabilities, "USD");
        let total_equity = sum_balances(&report.equity, "USD");

        // Fundamental accounting equation in Beancount sign convention:
        // Assets + Liabilities + Equity = 0 (credits are negative).
        // After the §3.7.1 closing entry (Net-Income), all P&L is folded into Equity.
        assert_eq!(
            total_assets + total_liabilities + total_equity,
            Decimal::ZERO,
            "Assets + Liabilities + Equity = 0 (Beancount sign convention)"
        );
    }

    #[test]
    fn test_balance_sheet_at_date() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);
        let report = model.balance_sheet(make_date(2024, 1, 31));

        // At Jan 31: only initial funding.
        assert_eq!(report.assets[0].balances.get("USD"), Some(&dec!(1000.00)));
        // No income/expenses yet, so no Equity:Net-Income entry.
        assert!(
            !report
                .equity
                .iter()
                .any(|entry| entry.account == "Equity:Net-Income"),
            "No Net-Income when no P&L activity"
        );
    }

    // ── Income Statement ─────────────────────────────────────────────────

    #[test]
    fn test_income_statement() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);
        let report = model.income_statement(make_date(2024, 1, 1), make_date(2024, 12, 31));

        // Income: Salary = -3000 (credit is negative in our model).
        assert_eq!(report.income.len(), 1);
        assert_eq!(report.income[0].account, "Income:Salary");

        // Expenses: Rent + Food.
        assert_eq!(report.expenses.len(), 2);

        // Net = Income - Expenses = 3000 - 700 = 2300.
        // (Income amounts are negative in our model, so net = sum(income) - sum(expenses)).
        assert_eq!(report.net.get("USD"), Some(&dec!(2300.00)));
    }

    #[test]
    fn test_income_statement_date_range() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);

        // Only February.
        let report = model.income_statement(make_date(2024, 2, 1), make_date(2024, 2, 28));

        // Income: Salary = 3000.
        assert_eq!(report.income.len(), 1);
        // Expenses: Rent = 500 (Groceries is March).
        assert_eq!(report.expenses.len(), 1);
        assert_eq!(report.expenses[0].account, "Expenses:Rent");

        assert_eq!(report.net.get("USD"), Some(&dec!(2500.00)));
    }

    // ── Journal ──────────────────────────────────────────────────────────

    #[test]
    fn test_journal_all() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);
        let journal = model.journal(None, None, None, 100, 0);
        assert_eq!(journal.len(), 4);
    }

    #[test]
    fn test_journal_by_account() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);
        let journal = model.journal(Some("Expenses:Rent"), None, None, 100, 0);
        assert_eq!(journal.len(), 1);
        assert_eq!(journal[0].transaction.narration, Some("Rent".to_owned()));
    }

    #[test]
    fn test_journal_date_range() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);
        let journal = model.journal(
            None,
            Some(make_date(2024, 2, 1)),
            Some(make_date(2024, 2, 28)),
            100,
            0,
        );
        assert_eq!(journal.len(), 2); // Rent + Salary
    }

    #[test]
    fn test_journal_pagination() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);

        let page1 = model.journal(None, None, None, 2, 0);
        let page2 = model.journal(None, None, None, 2, 2);

        assert_eq!(page1.len(), 2);
        assert_eq!(page2.len(), 2);
        assert_ne!(
            page1[0].transaction_identifier,
            page2[0].transaction_identifier
        );
    }

    // ── Transaction lookup ───────────────────────────────────────────────

    #[test]
    fn test_transaction_lookup() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);

        let first = &model.journal(None, None, None, 1, 0)[0];
        let found = model.transaction(&first.transaction_identifier);
        assert!(found.is_some());
        assert_eq!(
            found.unwrap().transaction_identifier,
            first.transaction_identifier
        );
    }

    #[test]
    fn test_transaction_not_found() {
        let model = ReadModel::build(&[]);
        assert!(model.transaction("nonexistent").is_none());
    }

    // ── Account balance ──────────────────────────────────────────────────

    #[test]
    fn test_account_balance_current() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);

        let balance = model.account_balance("Assets:Cash", None).unwrap();
        assert_eq!(balance.balances.get("USD"), Some(&dec!(3300.00)));
    }

    #[test]
    fn test_account_balance_at_date() {
        let directives = sample_directives();
        let model = ReadModel::build(&directives);

        // At Jan 31: only initial funding.
        let balance = model
            .account_balance("Assets:Cash", Some(make_date(2024, 1, 31)))
            .unwrap();
        assert_eq!(balance.balances.get("USD"), Some(&dec!(1000.00)));
    }

    #[test]
    fn test_account_balance_unknown() {
        let model = ReadModel::build(&[]);
        assert!(model.account_balance("Nonexistent", None).is_none());
    }

    // ── Multi-currency ───────────────────────────────────────────────────

    #[test]
    fn test_multi_currency_balances() {
        let directives = vec![
            make_transaction(
                make_date(2024, 1, 15),
                "USD deposit",
                vec![
                    ("Assets:Cash", dec!(1000), "USD"),
                    ("Equity:Opening", dec!(-1000), "USD"),
                ],
            ),
            make_transaction(
                make_date(2024, 1, 16),
                "EUR deposit",
                vec![
                    ("Assets:Cash", dec!(500), "EUR"),
                    ("Equity:Opening", dec!(-500), "EUR"),
                ],
            ),
        ];
        let model = ReadModel::build(&directives);

        let balance = model.account_balance("Assets:Cash", None).unwrap();
        assert_eq!(balance.balances.get("USD"), Some(&dec!(1000)));
        assert_eq!(balance.balances.get("EUR"), Some(&dec!(500)));
        assert_eq!(balance.balances.len(), 2);
    }

    // ── Incremental update ───────────────────────────────────────────────

    #[test]
    fn test_incremental_update() {
        let directives = sample_directives();
        let mut model = ReadModel::build(&directives[..2]); // First 2 txns.
        assert_eq!(model.transaction_count(), 2);

        // Add the 3rd transaction.
        model.index_directive(&directives[2]);
        assert_eq!(model.transaction_count(), 3);

        // Balance updated.
        let cash = model.account_balance("Assets:Cash", None).unwrap();
        // 1000 - 500 + 3000 = 3500
        assert_eq!(cash.balances.get("USD"), Some(&dec!(3500.00)));
    }

    #[test]
    fn test_incremental_deduplicate() {
        let directives = sample_directives();
        let mut model = ReadModel::build(&directives);
        let count_before = model.transaction_count();

        // Re-index an existing directive — should be a no-op.
        model.index_directive(&directives[0]);
        assert_eq!(
            model.transaction_count(),
            count_before,
            "Duplicate should be skipped"
        );
    }

    // ── Account root extraction ──────────────────────────────────────────

    #[test]
    fn test_account_root() {
        assert_eq!(account_root("Assets:Cash:Checking"), "Assets");
        assert_eq!(account_root("Liabilities:CreditCard"), "Liabilities");
        assert_eq!(account_root("Equity"), "Equity");
    }

    // ── Golden fixture ───────────────────────────────────────────────────

    #[test]
    fn test_golden_fixture_read_model() {
        let fixture = include_str!("../../../testfixtures/fixture-simple.bean");
        let directives = crate::parse::parse_file(fixture).unwrap();
        let model = ReadModel::build(&directives);

        // The fixture has 3 transactions.
        assert_eq!(
            model.transaction_count(),
            3,
            "Fixture should have 3 transactions"
        );

        // Balance sheet should satisfy the accounting equation (per currency).
        let bs = model.balance_sheet(make_date(2025, 12, 31));
        assert!(!bs.assets.is_empty(), "Should have asset accounts");

        // Journal should return all transactions.
        let journal = model.journal(None, None, None, 100, 0);
        assert_eq!(journal.len(), 3);

        // Account lookup.
        let cash = model.account_balance("Assets:Cash", None).unwrap();
        // 1000 + 25 - 1500 = -475 USD
        assert_eq!(cash.balances.get("USD"), Some(&dec!(-475.00)));
    }

    // ── M-23: batched balances-at-date ───────────────────────────────────

    /// The safety property: one batched sweep answers exactly what one
    /// `account_balance(acct, Some(date))` call per query answered.
    ///
    /// The fixture deliberately covers every case the sweep has to get right —
    /// queries out of date order, two queries on the same date, a posting dated
    /// *on* a query date (the `<= date` rule), a later transaction that must
    /// not leak backwards, a second currency on the same account, an account
    /// that exists but has nothing yet, and an account that never appears.
    #[test]
    fn test_batched_sweep_matches_account_balance_per_query() {
        let january_10 = make_date(2024, 1, 10);
        let january_20 = make_date(2024, 1, 20);
        let january_31 = make_date(2024, 1, 31);

        let directives = vec![
            make_transaction(
                january_10,
                "deposit",
                vec![
                    ("Assets:Cash", dec!(1000), "USD"),
                    ("Equity:Opening", dec!(-1000), "USD"),
                ],
            ),
            make_transaction(
                january_10,
                "same day, second currency",
                vec![
                    ("Assets:Cash", dec!(7), "EUR"),
                    ("Equity:Opening", dec!(-7), "EUR"),
                ],
            ),
            make_transaction(
                january_20,
                "later",
                vec![
                    ("Assets:Cash", dec!(500), "USD"),
                    ("Expenses:Rent", dec!(-500), "USD"),
                ],
            ),
        ];
        let model = ReadModel::build(&directives);

        let queries = [
            ("Assets:Cash", january_31),
            ("Assets:Cash", january_10), // `<= date`: january_10's postings count.
            ("Equity:Opening", january_10),
            ("Assets:Cash", january_10), // Same account, same date, repeated.
            ("Expenses:Rent", january_10), // Exists later, nothing yet here.
            ("Assets:Nowhere", january_31), // Never posted to at all.
            ("Assets:Cash", january_20),
        ];

        let batched = model.balances_at_dates(&queries);
        let one_by_one: Vec<Option<AccountBalanceEntry>> = queries
            .iter()
            .map(|&(account, at)| model.account_balance(account, Some(at)))
            .collect();

        assert_eq!(batched.entries, one_by_one);

        // And pin the values, so both paths cannot regress together.
        let usd = |entry: &Option<AccountBalanceEntry>| {
            entry
                .as_ref()
                .and_then(|entry| entry.balances.get("USD").copied())
                .unwrap_or(Decimal::ZERO)
        };
        assert_eq!(usd(&batched.entries[0]), dec!(1500));
        assert_eq!(usd(&batched.entries[1]), dec!(1000));
        assert_eq!(usd(&batched.entries[2]), dec!(-1000));
        assert_eq!(usd(&batched.entries[3]), dec!(1000));
        assert!(
            batched.entries[4].is_none(),
            "no postings on or before january_10"
        );
        assert!(batched.entries[5].is_none(), "account never appears");
        assert_eq!(usd(&batched.entries[6]), dec!(1500));
        // The EUR leg rode along on the same sweep.
        assert_eq!(
            batched.entries[1].as_ref().unwrap().balances.get("EUR"),
            Some(&dec!(7))
        );
    }

    /// M-23: the sweep's cost is a property of the ledger, not of the query
    /// count — the invariant T32 broke and the one the GraphQL `verify` weight
    /// is sized on.
    ///
    /// Counted rather than timed: a multiplier is exact, and a wall-clock ratio
    /// on a fixture this size measures the allocator.
    #[test]
    fn test_batched_sweep_cost_is_independent_of_query_count() {
        let january_10 = make_date(2024, 1, 10);
        let january_20 = make_date(2024, 1, 20);

        let mut directives = Vec::new();
        for index in 0..500 {
            directives.push(make_transaction(
                if index % 2 == 0 {
                    january_10
                } else {
                    january_20
                },
                &format!("txn {index}"),
                vec![
                    ("Assets:Cash", dec!(1), "USD"),
                    ("Equity:Opening", dec!(-1), "USD"),
                ],
            ));
        }
        let model = ReadModel::build(&directives);

        let one = [("Assets:Cash", january_20)];
        let many: Vec<(&str, NaiveDate)> = (0..20_000)
            .map(|index| {
                (
                    if index % 3 == 0 {
                        "Assets:Cash"
                    } else {
                        "Assets:Planted"
                    },
                    if index % 7 == 0 {
                        january_10
                    } else {
                        january_20
                    },
                )
            })
            .collect();

        let one_cost = model.balances_at_dates(&one).postings_visited;
        let many_cost = model.balances_at_dates(&many).postings_visited;

        assert_eq!(one_cost, 1000, "500 transactions x 2 postings, one pass");
        assert_eq!(
            many_cost, one_cost,
            "20,000 planted assertions must not multiply the ledger walk (M-23)"
        );
    }

    /// M-23: the sweep stops at the latest query date — work a query never
    /// needed is not done.
    #[test]
    fn test_batched_sweep_stops_at_the_latest_query_date() {
        let january_10 = make_date(2024, 1, 10);
        let january_20 = make_date(2024, 1, 20);

        let directives = vec![
            make_transaction(
                january_10,
                "early",
                vec![
                    ("Assets:Cash", dec!(1), "USD"),
                    ("Equity:Opening", dec!(-1), "USD"),
                ],
            ),
            make_transaction(
                january_20,
                "late",
                vec![
                    ("Assets:Cash", dec!(1), "USD"),
                    ("Equity:Opening", dec!(-1), "USD"),
                ],
            ),
        ];
        let model = ReadModel::build(&directives);

        assert_eq!(
            model
                .balances_at_dates(&[("Assets:Cash", january_10)])
                .postings_visited,
            2
        );
        assert_eq!(
            model
                .balances_at_dates(&[("Assets:Cash", january_20)])
                .postings_visited,
            4
        );
    }

    /// M-23: `index_directive` appends, so a backdated directive arriving after
    /// boot leaves `transactions` out of date order. The cursor-based sweep
    /// must re-order before walking, or it silently drops the backdated entry.
    #[test]
    fn test_batched_sweep_handles_out_of_order_transactions() {
        let january_10 = make_date(2024, 1, 10);
        let january_20 = make_date(2024, 1, 20);

        let mut model = ReadModel::build(&[make_transaction(
            january_20,
            "booted",
            vec![
                ("Assets:Cash", dec!(500), "USD"),
                ("Equity:Opening", dec!(-500), "USD"),
            ],
        )]);
        model.index_directive(&make_transaction(
            january_10,
            "backdated arrival",
            vec![
                ("Assets:Cash", dec!(1000), "USD"),
                ("Equity:Opening", dec!(-1000), "USD"),
            ],
        ));

        let queries = [("Assets:Cash", january_10), ("Assets:Cash", january_20)];
        let batched = model.balances_at_dates(&queries);
        let one_by_one: Vec<Option<AccountBalanceEntry>> = queries
            .iter()
            .map(|&(account, at)| model.account_balance(account, Some(at)))
            .collect();

        assert_eq!(batched.entries, one_by_one);
        assert_eq!(
            batched.entries[0].as_ref().unwrap().balances.get("USD"),
            Some(&dec!(1000))
        );
        assert_eq!(
            batched.entries[1].as_ref().unwrap().balances.get("USD"),
            Some(&dec!(1500))
        );
    }

    /// 011 unit 13: the journal lists in the order every node shares (date,
    /// then lamport, then txid) however its entries arrived — an entry dated
    /// before the others, received live, lists in its place, not last —
    /// oldest first or, with `newest_first`, its exact reverse; and with
    /// its page, how many entries the filters match, whatever the page.
    ///
    /// Bug-catch: WU-R115 (a live entry out of date order never noticed),
    /// WU-R116 (the noticed entries never sorted), WU-R117 (`newest_first`
    /// ignored), WU-R126 (the total counted after the paging, entries sorted).
    #[test]
    fn the_journal_lists_in_the_shared_order_with_its_total() {
        let cash = |day: u32, narration: &str| {
            make_transaction(
                make_date(2024, 1, day),
                narration,
                vec![
                    ("Assets:Cash", dec!(10), "USD"),
                    ("Equity:Opening", dec!(-10), "USD"),
                ],
            )
        };
        let mut model = ReadModel::build(&[cash(25, "25th"), cash(20, "20th")]);
        model.index_directive(&cash(10, "10th, arrived late"));
        model.index_directive(&make_transaction(
            make_date(2024, 1, 30),
            "30th, food",
            vec![
                ("Expenses:Food", dec!(5), "USD"),
                ("Assets:Bank", dec!(-5), "USD"),
            ],
        ));
        let narrations = |page: &JournalPage<'_>| -> Vec<String> {
            page.entries
                .iter()
                .map(|entry| entry.transaction.narration.clone().unwrap_or_default())
                .collect()
        };
        let every = JournalFilter::default();
        let oldest = model.journal_page(&every, false, 100, 0);
        assert_eq!(
            narrations(&oldest),
            ["10th, arrived late", "20th", "25th", "30th, food"]
        );
        assert_eq!(oldest.total, 4);
        let newest = model.journal_page(&every, true, 100, 0);
        let mut reversed = narrations(&oldest);
        reversed.reverse();
        assert_eq!(narrations(&newest), reversed, "the exact reverse");
        assert_eq!(
            model
                .journal(None, None, None, 100, 0)
                .iter()
                .map(|entry| entry.transaction.narration.clone().unwrap_or_default())
                .collect::<Vec<_>>(),
            narrations(&oldest),
            "journal lists as its page does"
        );

        let cash_only = JournalFilter {
            account: Some("Assets:Cash"),
            ..JournalFilter::default()
        };
        let page = model.journal_page(&cash_only, true, 2, 1);
        assert_eq!(narrations(&page), ["20th", "10th, arrived late"]);
        assert_eq!(page.total, 3, "the filter's count, not the page's");
        let past_the_end = model.journal_page(&cash_only, true, 2, 10);
        assert!(past_the_end.entries.is_empty());
        assert_eq!(past_the_end.total, 3);
    }

    /// 011 unit 13 (found in review): the shared order sorts on the lamport
    /// too, within a date. A live entry of the same date with a lower lamport
    /// takes its place; and when boot's placeholder lamports of hand-typed
    /// lines are finalized ([`ReadModel::reindex_directive`]) in an order
    /// that turns two entries around, the journal follows — as `register`,
    /// which sorts on every call, always did — without a restart.
    ///
    /// Bug-catch: WU-R122 (a finalized lamport never noticed), WU-R118 (the
    /// total counted after the paging, entries in order), WU-R127 (a
    /// same-date arrival judged by its date alone).
    #[test]
    fn the_journal_follows_the_lamport_within_a_date() {
        let stamped = |narration: &str, lamport: u64| {
            let mut directive = make_transaction(
                make_date(2024, 3, 1),
                narration,
                vec![
                    ("Assets:Cash", dec!(10), "USD"),
                    ("Equity:Opening", dec!(-10), "USD"),
                ],
            );
            if let Directive::Transaction(transaction) = &mut directive {
                transaction
                    .metadata
                    .insert("openledger-lamport".to_owned(), lamport.to_string());
            }
            directive
        };
        let journal = |model: &ReadModel| -> Vec<String> {
            model
                .journal_page(&JournalFilter::default(), false, 100, 0)
                .entries
                .iter()
                .map(|entry| entry.transaction.narration.clone().unwrap_or_default())
                .collect()
        };
        let register = |model: &ReadModel| -> Vec<String> {
            model
                .try_register_lines("Assets:Cash")
                .expect("in range")
                .iter()
                .map(|line| line.transaction.narration.clone().unwrap_or_default())
                .collect()
        };

        let mut model = ReadModel::build(&[stamped("ninth", 9)]);
        model.index_directive(&stamped("third, arrived late", 3));
        assert_eq!(journal(&model), ["third, arrived late", "ninth"]);

        // Boot: two hand-typed lines share a placeholder lamport, so the
        // txid orders them; finalizing gives the one listed second the lower.
        let mut model = ReadModel::build(&[stamped("one", 5), stamped("two", 5)]);
        let booted = journal(&model);
        assert_eq!(booted, register(&model));
        // In order (nothing out of place yet): the page off the vector, and
        // the total still every match.
        let in_order = model.journal_page(&JournalFilter::default(), true, 1, 0);
        assert_eq!(in_order.entries.len(), 1);
        assert_eq!(in_order.total, 2, "the total in order, not the page's");
        model.reindex_directive(&stamped(&booted[1], 6));
        model.reindex_directive(&stamped(&booted[0], 7));
        assert_eq!(model.transactions.len(), 2, "reindexed, not added");
        assert_eq!(journal(&model), [booted[1].clone(), booted[0].clone()]);
        assert_eq!(
            journal(&model),
            register(&model),
            "journal and register agree"
        );
    }

    // ── H-17: exact, order-independent balances ─────────────────────────

    use proptest::prelude::*;

    /// The amount cap's magnitude (`10^21`), as the signed type `Decimal`
    /// builds from: the largest in-cap integer, and an in-cap mantissa at any
    /// scale.
    const CAP: i128 = crate::limits::MAXIMUM_AMOUNT_MAGNITUDE as i128;

    fn at_scale(mantissa: i128, scale: u32) -> Decimal {
        Decimal::from_i128_with_scale(mantissa, scale)
    }

    /// Balances as exact text: equal values that print differently (`1.0` vs
    /// `1.00`, `-0` vs `0`) must not count as agreement.
    fn render(entry: &Option<AccountBalanceEntry>) -> Option<Vec<(String, String)>> {
        entry.as_ref().map(|entry| {
            entry
                .balances
                .iter()
                .map(|(currency, number)| (currency.clone(), number.to_string()))
                .collect()
        })
    }

    fn render_trial_balance(report: &TrialBalanceReport) -> Vec<String> {
        let mut rendered: Vec<String> = report
            .rows
            .iter()
            .map(|row| {
                format!(
                    "{} {} {} {:?} {:?}",
                    row.account, row.debit, row.credit, row.debits, row.credits
                )
            })
            .collect();
        rendered.push(format!(
            "{} {} {:?} {:?}",
            report.total_debit, report.total_credit, report.total_debits, report.total_credits
        ));
        rendered
    }

    /// The B6 shape, inside the cap: `+X` dated later, honest dust, `−X` dated
    /// earliest. `X` is the largest in-cap integer and the dust sits at the
    /// finest scale — both legal amounts — so `X + dust` needs 49 digits.
    ///
    /// Before T65 the balance was one `Decimal` folded in arrival order, and
    /// `X + dust` silently rounded the dust away: the replica that saw `X`
    /// before `−X` reported 0, the one that saw them the other way reported
    /// the dust, and `verify`'s date-ordered sweep disagreed with the live
    /// total on the same node (H-17).
    #[test]
    fn test_h17_in_cap_extremes_are_order_independent() {
        let big = at_scale(CAP, 0);
        let dust = at_scale(1, 28);
        let pair = |day: u32, narration: &str, number: Decimal| {
            make_transaction(
                make_date(2024, 1, day),
                narration,
                vec![("Assets:A", number, "USD"), ("Assets:B", -number, "USD")],
            )
        };
        let plus_big = pair(20, "+X", big);
        let honest = pair(10, "dust", dust);
        let minus_big = pair(5, "-X", -big);

        let arrivals = [
            [plus_big.clone(), honest.clone(), minus_big.clone()],
            [minus_big.clone(), plus_big.clone(), honest.clone()],
            [honest.clone(), minus_big.clone(), plus_big.clone()],
            [plus_big.clone(), minus_big.clone(), honest.clone()],
        ];
        let far = make_date(2024, 12, 31);
        for arrival in &arrivals {
            let mut live = ReadModel::default();
            for directive in arrival {
                live.index_directive(directive);
            }
            let built = ReadModel::build(arrival);
            let batched = live.balances_at_dates(&[("Assets:A", far)]);
            for (label, entry) in [
                ("live account()", live.account_balance("Assets:A", None)),
                (
                    "live account(at:)",
                    live.account_balance("Assets:A", Some(far)),
                ),
                ("batched sweep", batched.entries[0].clone()),
                (
                    "rebooted account()",
                    built.account_balance("Assets:A", None),
                ),
            ] {
                assert_eq!(
                    entry.as_ref().map(|entry| entry.balances["USD"]),
                    Some(dust),
                    "{label}: the honest dust must survive every arrival order"
                );
            }
            let row = live
                .trial_balance(far)
                .rows
                .into_iter()
                .find(|row| row.account == "Assets:A")
                .unwrap();
            assert_eq!(row.debit, dust, "trial balance agrees");
            assert_eq!(live.over_cap_posting_count(), 0);
        }
    }

    /// An amount past the cap can only come from a caller that skipped every
    /// ingress. The model counts it, and falls back to non-panicking
    /// arithmetic rather than asserting (T17/H1's no-panic contract).
    #[test]
    fn test_h17_over_cap_amounts_are_counted_not_panicked_on() {
        let over = make_transaction(
            make_date(2024, 1, 1),
            "over",
            vec![
                ("Assets:A", Decimal::MAX, "USD"),
                ("Assets:B", Decimal::MIN, "USD"),
            ],
        );
        let again = make_transaction(
            make_date(2024, 1, 2),
            "again",
            vec![
                ("Assets:A", Decimal::MAX, "USD"),
                ("Assets:B", Decimal::MIN, "USD"),
            ],
        );
        let model = ReadModel::build(&[over, again]);
        assert_eq!(model.over_cap_posting_count(), 4);
        let entry = model.account_balance("Assets:A", None).unwrap();
        assert_eq!(
            entry.balances["USD"],
            Decimal::MAX,
            "2 × MAX is out of range: reported saturated, instead of panicking"
        );
        assert!(!entry.exact, "and flagged inexact (T76)");
        assert_eq!(
            model.try_account_balance("Assets:A", None),
            Err(OutOfRange),
            "the typed form refuses it (T76)"
        );
        assert_eq!(
            model.try_trial_balance(make_date(2024, 12, 31)).err(),
            Some(OutOfRange)
        );
        assert_eq!(
            model.try_balance_sheet(make_date(2024, 12, 31)).err(),
            Some(OutOfRange)
        );
        let in_cap = ReadModel::build(&sample_directives());
        assert_eq!(in_cap.over_cap_posting_count(), 0);
    }

    /// Scale is part of what a balance prints, so it must be order-free too.
    /// Before T65, `5.00 − 5.00 + 3` printed `3` (a zero left operand hands
    /// back the right one) while `3 + 5.00 − 5.00` printed `3.00`. A zero
    /// balance is `0.00`, never `-0.00`.
    #[test]
    fn test_h17_representation_is_order_independent() {
        let transaction_on = |day: u32, number: Decimal| {
            make_transaction(
                make_date(2024, 1, day),
                &format!("t{day}"),
                vec![("Assets:A", number, "USD")],
            )
        };
        let first = transaction_on(1, dec!(5.00));
        let second = transaction_on(2, dec!(-5.00));
        let third = transaction_on(3, dec!(3));
        let one = ReadModel::build(&[first.clone(), second.clone(), third.clone()]);
        let mut two = ReadModel::default();
        for directive in [&third, &second, &first] {
            two.index_directive(directive);
        }
        let printed = |model: &ReadModel| {
            model.account_balance("Assets:A", None).unwrap().balances["USD"].to_string()
        };
        assert_eq!(printed(&one), printed(&two));

        let zero = ReadModel::build(&[first, second]);
        assert_eq!(
            zero.account_balance("Assets:A", None).unwrap().balances["USD"].to_string(),
            "0.00"
        );
    }

    /// Any in-cap amount at any scale, weighted towards the extremes that
    /// broke the old fold: `±CAP` at scale 0 and single units at scale 28.
    fn capped_amount() -> impl Strategy<Value = Decimal> {
        let mantissa = prop_oneof![
            Just(CAP),
            Just(-CAP),
            Just(1i128),
            Just(-1i128),
            -1_000i128..1_000,
            -CAP..=CAP,
        ];
        let scale = prop_oneof![Just(0u32), Just(2u32), Just(8u32), Just(28u32), 0u32..=28];
        (mantissa, scale).prop_map(|(mantissa, scale)| at_scale(mantissa, scale))
    }

    const PROP_ACCOUNTS: [&str; 4] = ["Assets:A", "Assets:B", "Income:C", "Expenses:D"];
    const PROP_CURRENCIES: [&str; 2] = ["USD", "BTC"];

    fn arbitrary_transaction() -> impl Strategy<Value = Directive> {
        (
            0u64..20,
            prop::collection::vec((0usize..4, capped_amount(), 0usize..2), 1..4),
            any::<u32>(),
        )
            .prop_map(|(day, postings, nonce)| {
                let date = make_date(2024, 1, 1) + chrono::Days::new(day);
                let postings = postings
                    .into_iter()
                    .map(|(account, number, currency)| {
                        (PROP_ACCOUNTS[account], number, PROP_CURRENCIES[currency])
                    })
                    .collect();
                make_transaction(date, &format!("n{nonce}"), postings)
            })
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

        /// H-17's regression, as the audit specified it: random arrival order
        /// vs `build` (boot) vs the batched sweep (`verify`), with values up
        /// to the cap and mixed scales, checked at EVERY prefix — including
        /// the prefixes where a backdated directive has just been appended.
        ///
        /// Agreement is checked as printed text, not only as `Decimal`
        /// equality, so a path that reaches the same value with a different
        /// scale or a `-0` fails too.
        #[test]
        fn prop_h17_balances_are_exact_and_order_independent(
            (arrival, other_arrival) in prop::collection::vec(arbitrary_transaction(), 1..20)
                .prop_flat_map(|transactions| (Just(transactions.clone()), Just(transactions).prop_shuffle())),
            query_days in prop::collection::vec(0u64..25, 1..8),
        ) {
            let far = make_date(2030, 1, 1);
            let mut live = ReadModel::default();
            for (prefix, directive) in arrival.iter().enumerate() {
                live.index_directive(directive);
                let seen = &arrival[..=prefix];
                // Boot over the same set, and the same set in reverse arrival.
                let built = ReadModel::build(seen);
                let mut reversed = ReadModel::default();
                for directive in seen.iter().rev() {
                    reversed.index_directive(directive);
                }
                prop_assert_eq!(live.over_cap_posting_count(), 0);

                let queries: Vec<(&str, NaiveDate)> = query_days
                    .iter()
                    .flat_map(|&day| {
                        let date = make_date(2023, 12, 28) + chrono::Days::new(day);
                        PROP_ACCOUNTS.iter().map(move |&account| (account, date))
                    })
                    .chain(PROP_ACCOUNTS.iter().map(|&account| (account, far)))
                    .collect();
                let batched = live.balances_at_dates(&queries);
                let batched_built = built.balances_at_dates(&queries);
                for (index, &(account, at)) in queries.iter().enumerate() {
                    let per_query = render(&live.account_balance(account, Some(at)));
                    prop_assert_eq!(
                        &render(&batched.entries[index]), &per_query,
                        "prefix {} batched vs account(at:) for {} at {}", prefix, account, at
                    );
                    prop_assert_eq!(&render(&batched_built.entries[index]), &per_query);
                }
                for account in PROP_ACCOUNTS {
                    let running = render(&live.account_balance(account, None));
                    prop_assert_eq!(
                        &running, &render(&live.account_balance(account, Some(far))),
                        "prefix {}: live account() vs account(at:) for {}", prefix, account
                    );
                    prop_assert_eq!(&running, &render(&built.account_balance(account, None)));
                    prop_assert_eq!(&running, &render(&reversed.account_balance(account, None)));
                }
                prop_assert_eq!(
                    render_trial_balance(&live.trial_balance(far)),
                    render_trial_balance(&built.trial_balance(far))
                );
            }

            // A second replica holding the same set, received in another order.
            let mut replica = ReadModel::default();
            for directive in &other_arrival {
                replica.index_directive(directive);
            }
            for account in PROP_ACCOUNTS {
                prop_assert_eq!(
                    render(&live.account_balance(account, None)),
                    render(&replica.account_balance(account, None))
                );
            }
            prop_assert_eq!(
                render_trial_balance(&live.trial_balance(far)),
                render_trial_balance(&replica.trial_balance(far))
            );
            let sheet = |model: &ReadModel| {
                let report = model.balance_sheet(far);
                format!("{:?}{:?}{:?}", report.assets, report.liabilities, report.equity)
            };
            prop_assert_eq!(sheet(&live), sheet(&replica));
            let income = |model: &ReadModel| {
                let report = model.income_statement(make_date(2024, 1, 5), far);
                format!("{:?}{:?}{:?}", report.income, report.expenses, report.net)
            };
            prop_assert_eq!(income(&live), income(&replica));
        }
    }

    // ── T76: rule R, the spelling rule and the count bound ───────────────

    fn exact_of(amounts: &[Decimal]) -> ExactAmount {
        let mut sum = ExactSum::default();
        for amount in amounts {
            sum.add(*amount);
        }
        sum.exact()
    }

    fn reported_text(amounts: &[Decimal]) -> Result<(String, bool), OutOfRange> {
        exact_of(amounts)
            .reported()
            .map(|reported| (reported.value.to_string(), reported.exact))
    }

    /// Rule R, branch 1: a sum that fits at its spelling scale is that sum,
    /// exact, spelled as `Decimal` addition spells it.
    #[test]
    fn test_t76_rule_r_reports_a_fitting_sum_exactly() {
        for (amounts, spelled) in [
            (vec![dec!(1.50), dec!(2.5)], "4.00"),
            (vec![dec!(2), dec!(-1), dec!(0.1), dec!(-0.1)], "1"),
            (vec![dec!(1), dec!(-1.0), dec!(0.00)], "0.00"),
            (vec![dec!(0.1), dec!(-0.10), dec!(3)], "3.00"),
            (
                vec![Decimal::MAX, Decimal::MAX, -Decimal::MAX],
                "79228162514264337593543950335",
            ),
        ] {
            assert_eq!(
                reported_text(&amounts),
                Ok((spelled.to_owned(), true)),
                "{amounts:?}"
            );
        }
    }

    /// Rule R, branch 2: a sum that does not fit at its spelling scale is
    /// rounded ONCE, half to even, at the finest scale that fits — ties both
    /// ways — and flagged inexact.
    #[test]
    fn test_t76_rule_r_rounds_a_non_fitting_sum_once_half_to_even() {
        let dust = Decimal::from_i128_with_scale(1, 28);
        assert_eq!(
            reported_text(&[dec!(1000), dust]),
            Ok(("1000.0000000000000000000000000".to_owned(), false))
        );
        // A tie at the cut rounds to the even neighbour: `…334.5` → `…334`,
        // `…333.5` → `…334`.
        let near_maximum =
            |last: i128| Decimal::from_i128_with_scale(Decimal::MAX.mantissa() - 335 + last, 0);
        assert_eq!(
            reported_text(&[near_maximum(334), dec!(0.5)]),
            Ok((near_maximum(334).to_string(), false))
        );
        assert_eq!(
            reported_text(&[near_maximum(333), dec!(0.5)]),
            Ok((near_maximum(334).to_string(), false))
        );
        assert_eq!(
            reported_text(&[Decimal::MAX, dec!(-0.5)]),
            Ok((near_maximum(334).to_string(), false))
        );
        // L-79's double-rounding case: the exact sum rounds UP at the last
        // kept digit; folding per scale rounded it down first.
        let amounts = [
            Decimal::from_i128_with_scale(999_999_999_999_999_999_999, 0),
            "0.0000000163569815000000000001".parse().unwrap(),
            "-93902.1645112500000001".parse().unwrap(),
        ];
        assert_eq!(
            reported_text(&amounts),
            Ok(("999999999999999906096.8354888".to_owned(), false))
        );
        // Dropped digits that are all zero: coarser, but still the sum.
        let many = vec![Decimal::from_i128_with_scale(CAP, 0); 100];
        let mut padded = many.clone();
        padded.push(dec!(0.00000001));
        padded.push(dec!(-0.00000001));
        padded.push(dec!(0.5000000));
        padded.push(dec!(0.5000000));
        let (text, exact) = reported_text(&padded).unwrap();
        assert!(exact, "{text}: only zeros were dropped");
        assert_eq!(
            text.parse::<Decimal>().unwrap(),
            Decimal::from_i128_with_scale(100 * CAP + 1, 0)
        );
    }

    /// Rule R, branch 3: past every scale — `MAX + 0.5` rounds up past `MAX`,
    /// `MAX + 1` needs 97 bits — the sum is `OutOfRange`.
    #[test]
    fn test_t76_rule_r_refuses_a_sum_no_decimal_holds() {
        assert_eq!(reported_text(&[Decimal::MAX, dec!(0.5)]), Err(OutOfRange));
        assert_eq!(
            reported_text(&[Decimal::MAX, Decimal::ONE]),
            Err(OutOfRange)
        );
        assert_eq!(
            reported_text(&[Decimal::MIN, -Decimal::ONE]),
            Err(OutOfRange)
        );
        let mut flag = false;
        let figure = exact_of(&[Decimal::MIN, -Decimal::ONE]).figure(&mut flag);
        assert!(flag);
        assert_eq!(
            figure,
            Reported {
                value: Decimal::MIN,
                exact: false
            }
        );
    }

    /// The `2^31`-postings bound, with the limit injected: the posting past
    /// the limit marks the sum out of range (sticky, order-free: it is a count),
    /// and every posting up to it is summed exactly.
    #[test]
    fn test_t76_a_partial_past_its_posting_limit_is_out_of_range() {
        let limit = 3;
        let mut within = ExactSum::default();
        for _ in 0..limit {
            within.add_bounded(Decimal::MAX, limit);
        }
        assert!(!within.out_of_range);
        assert_eq!(within.partials[0].count, limit);
        assert_eq!(within.partials[0].sum, 3 * Decimal::MAX.mantissa());
        let mut past = within.clone();
        past.add_bounded(dec!(1.0), limit);
        assert!(
            !past.out_of_range,
            "a different scale's partial has its own count"
        );
        past.add_bounded(Decimal::ZERO, limit);
        assert!(
            past.out_of_range,
            "the fourth scale-0 posting passes the limit"
        );
        assert_eq!(past.exact().reported(), Err(OutOfRange));
        past.add_bounded(dec!(-1), limit);
        assert!(past.out_of_range, "sticky");
        // A limit of zero refuses the first posting at a new scale.
        let mut none = ExactSum::default();
        none.add_bounded(dec!(1), 0);
        assert!(none.out_of_range);
        // The real bound keeps every prefix inside an `i128`.
        assert!(
            i128::try_from(u128::from(PARTIAL_POSTING_LIMIT) * DECIMAL_MANTISSA_MAXIMUM).is_ok(),
            "2^31 × (2^96 − 1) must fit an i128"
        );
    }

    /// `ExactAmount::equals` is value equality at any scale, and a model's
    /// entries carry the exact sums behind their reported figures.
    #[test]
    fn test_t76_entries_carry_the_exact_sum_behind_each_figure() {
        let dust = Decimal::from_i128_with_scale(1, 28);
        let model = ReadModel::build(&[
            make_transaction(
                make_date(2024, 1, 1),
                "big",
                vec![("Assets:A", dec!(1000), "USD")],
            ),
            make_transaction(
                make_date(2024, 1, 2),
                "dust",
                vec![("Assets:A", dust, "USD")],
            ),
        ]);
        let entry = model.account_balance("Assets:A", None).unwrap();
        assert!(!entry.exact);
        let sum = entry.exact_sums["USD"];
        assert!(!sum.equals(dec!(1000)));
        assert!(
            !sum.equals(entry.balances["USD"]),
            "the rounded figure is not the sum"
        );
        assert!(ExactAmount::from_decimal(dec!(100.00)).equals(dec!(100)));
        let report = model.trial_balance(make_date(2024, 12, 31));
        assert!(!report.exact && !report.rows[0].exact);
        let sheet = model.balance_sheet(make_date(2024, 12, 31));
        assert!(!sheet.exact && !sheet.assets[0].exact);
    }

    /// No queries: no answers, and no walk.
    #[test]
    fn test_batched_sweep_with_no_queries_does_no_work() {
        let model = ReadModel::build(&[make_transaction(
            make_date(2024, 1, 10),
            "txn",
            vec![
                ("Assets:Cash", dec!(1), "USD"),
                ("Equity:Opening", dec!(-1), "USD"),
            ],
        )]);
        let batched = model.balances_at_dates(&[]);
        assert!(batched.entries.is_empty());
        assert_eq!(batched.postings_visited, 0);
    }

    // ── Several periods from one read (011 unit 12) ──────────────────────

    /// Books of several accounts, two currencies and several scales, with two
    /// entries on one day and entries either side of a year end.
    fn several_period_directives() -> Vec<Directive> {
        let entry = |date: NaiveDate, from: &str, to: &str, number: Decimal, currency: &str| {
            make_transaction(
                date,
                to,
                vec![(to, number, currency), (from, -number, currency)],
            )
        };
        vec![
            entry(
                make_date(2024, 1, 15),
                "Equity:Opening",
                "Assets:Cash",
                dec!(1000.00),
                "USD",
            ),
            entry(
                make_date(2024, 1, 31),
                "Income:Sales",
                "Assets:Cash",
                dec!(120.5),
                "USD",
            ),
            entry(
                make_date(2024, 2, 1),
                "Assets:Cash",
                "Expenses:Rent",
                dec!(500),
                "USD",
            ),
            entry(
                make_date(2024, 2, 29),
                "Income:Sales",
                "Assets:Euro",
                dec!(7.125),
                "EUR",
            ),
            entry(
                make_date(2024, 3, 1),
                "Assets:Cash",
                "Expenses:Food",
                dec!(200.00),
                "USD",
            ),
            entry(
                make_date(2024, 3, 1),
                "Income:Sales",
                "Assets:Cash",
                dec!(0.10),
                "USD",
            ),
            entry(
                make_date(2024, 12, 31),
                "Liabilities:Card",
                "Expenses:Rent",
                dec!(300),
                "EUR",
            ),
            entry(
                make_date(2025, 1, 1),
                "Income:Sales",
                "Assets:Cash",
                dec!(50),
                "USD",
            ),
        ]
    }

    /// 011 unit 12: each income statement of `try_income_statements` is the
    /// one `try_income_statement` answers for its period, from one pass:
    /// months, a quarter, everything, a single day, periods across a year
    /// end, before the first entry, duplicated, out of order and inverted.
    ///
    /// Bug-catch: WU-R190 (an interval counted from its cut's left, so each
    /// period takes the interval before it), WU-R191 (a period's last day
    /// left out).
    #[test]
    fn several_income_statements_equal_their_single_calls() {
        let model = ReadModel::build(&several_period_directives());
        let day = |year, month, day| make_date(year, month, day);
        let periods = [
            (day(2024, 1, 1), day(2024, 1, 31)),
            (day(2024, 2, 1), day(2024, 2, 29)),
            (day(2024, 3, 1), day(2024, 3, 31)),
            (day(2024, 1, 1), day(2024, 3, 31)),
            (NaiveDate::MIN, NaiveDate::MAX),
            (day(2024, 3, 1), day(2024, 3, 1)),
            (day(2024, 12, 31), day(2025, 1, 1)),
            (day(2023, 1, 1), day(2023, 12, 31)),
            (day(2024, 2, 1), day(2024, 2, 29)),
            (day(2025, 1, 1), day(2025, 12, 31)),
            (day(2024, 3, 31), day(2024, 3, 1)),
            (NaiveDate::MIN, day(2024, 1, 31)),
        ];
        let several = model.try_income_statements(&periods).expect("in range");
        assert_eq!(several.len(), periods.len());
        for (index, (&(from, to), report)) in periods.iter().zip(&several).enumerate() {
            assert_eq!(
                Ok(report),
                model.try_income_statement(from, to).as_ref(),
                "period {index}, {from} to {to}"
            );
        }
        assert_eq!(several[0].net["USD"], dec!(120.5), "not vacuous");
        assert!(
            several[10].income.is_empty(),
            "an inverted period has no rows"
        );
        assert_eq!(model.try_income_statements(&[]), Ok(Vec::new()));
    }

    /// 011 unit 7b: each group holds its own lines alone, in the period alone;
    /// a line's own value wins over its entry's, an empty one is none, and
    /// the groups add up to the total. Each limit is met exactly, then
    /// refused.
    ///
    /// Bug-catch: WU-R256 (the entry's value over the line's), WU-R257 (an
    /// empty value a group of its own), WU-R258 (a bank line makes a group),
    /// WU-R259 and WU-R260 (the limits), WU-R261 and WU-R266 (an entry before
    /// the period, or after it).
    #[test]
    fn a_grouped_income_statement_adds_up_and_keeps_its_limits() {
        let entry = |day: u32, key: Option<&str>, lines: Vec<(&str, Decimal, Option<&str>)>| {
            let postings = lines
                .iter()
                .map(|(account, number, _)| (*account, *number, "USD"))
                .collect();
            let mut directive = make_transaction(make_date(2024, 1, day), "entry", postings);
            let Directive::Transaction(transaction) = &mut directive else {
                unreachable!("a transaction");
            };
            if let Some(value) = key {
                transaction.metadata.insert("k".into(), value.into());
            }
            for (posting, (_, _, value)) in transaction.postings.iter_mut().zip(lines) {
                if let Some(value) = value {
                    posting.metadata.insert("k".into(), value.into());
                }
            }
            directive
        };
        let model = ReadModel::build(&[
            entry(
                1,
                Some("outside"),
                vec![
                    ("Expenses:Rent", dec!(9), None),
                    ("Assets:Cash", dec!(-9), None),
                ],
            ),
            entry(
                2,
                Some("b"),
                vec![
                    ("Expenses:Rent", dec!(5), None),
                    ("Expenses:Rent", dec!(3), Some("a")),
                    ("Expenses:Food", dec!(1), Some("")),
                    ("Assets:Cash", dec!(-9), Some("bank")),
                ],
            ),
            entry(
                3,
                None,
                vec![
                    ("Income:Sales", dec!(-20), None),
                    ("Assets:Cash", dec!(20), None),
                ],
            ),
            entry(
                31,
                Some("outside"),
                vec![
                    ("Expenses:Rent", dec!(9), None),
                    ("Assets:Cash", dec!(-9), None),
                ],
            ),
        ]);
        let (from, to) = (make_date(2024, 1, 2), make_date(2024, 1, 30));
        let ask = |groups: usize, rows: usize| {
            model.try_grouped_income_statement(
                from,
                to,
                ReportGrouping::Key("k"),
                GroupLimits { groups, rows },
            )
        };
        // Two values, and four rows: a's rent, b's rent, and food and sales
        // under neither.
        let report = ask(2, 4).expect("within the limits");
        let nets: Vec<(Option<&str>, Decimal)> = report
            .groups
            .iter()
            .map(|(value, statement)| (value.as_deref(), statement.net["USD"]))
            .collect();
        assert_eq!(
            nets,
            vec![
                (Some("a"), dec!(-3)),
                (Some("b"), dec!(-5)),
                (None, dec!(19))
            ]
        );
        assert_eq!(
            Ok(&report.total),
            model.try_income_statement(from, to).as_ref()
        );
        assert_eq!(report.total.net["USD"], dec!(11));
        assert_eq!(ask(1, 4), Err(GroupingRefused::TooManyGroups));
        assert_eq!(ask(2, 3), Err(GroupingRefused::TooManyRows));
    }

    /// 011 unit 12: each balance sheet of `try_balance_sheets_from` is the one
    /// `try_balance_sheet_from` answers for its date and fiscal year start:
    /// before the first entry, on an entry's day, the last date there is,
    /// and a start before the date, on it, and after it.
    ///
    /// Bug-catch: WU-R193 (a fiscal year start after its date kept, so the
    /// sheet splits at a start it hasn't reached).
    #[test]
    fn several_balance_sheets_equal_their_single_calls() {
        let model = ReadModel::build(&several_period_directives());
        let day = |year, month, day| make_date(year, month, day);
        let dates = [
            (day(2023, 6, 30), None),
            (day(2024, 1, 31), None),
            (day(2024, 3, 1), Some(day(2024, 1, 1))),
            (day(2024, 3, 1), Some(day(2024, 3, 1))),
            (day(2024, 6, 30), Some(day(2025, 1, 1))),
            (day(2025, 6, 30), Some(day(2024, 7, 1))),
            (NaiveDate::MAX, Some(day(2025, 1, 1))),
            (day(2024, 1, 15), None),
            (day(2024, 1, 31), None),
        ];
        let several = model.try_balance_sheets_from(&dates).expect("in range");
        assert_eq!(several.len(), dates.len());
        for (index, (&(at, year_start), report)) in dates.iter().zip(&several).enumerate() {
            assert_eq!(
                Ok(report),
                model.try_balance_sheet_from(at, year_start).as_ref(),
                "date {index}, {at} from {year_start:?}"
            );
        }
        assert!(
            several[5]
                .equity
                .iter()
                .any(|entry| entry.account == "Equity:Retained-Earnings"),
            "not vacuous: a start splits the line"
        );
        assert_eq!(model.try_balance_sheets_from(&[]), Ok(Vec::new()));
    }

    /// 011 unit 12: a period with a figure out of range refuses the whole
    /// call, naming that period; the periods without one answer on their own.
    ///
    /// Bug-catch: WU-R194 (the refusal names the first period, not the one
    /// out of range), WU-R199 (the same for a date).
    #[test]
    fn a_period_out_of_range_refuses_the_call_and_is_named() {
        let mut directives = several_period_directives();
        for day in [10, 11] {
            directives.push(make_transaction(
                make_date(2024, 2, day),
                "over",
                vec![
                    ("Income:Over", Decimal::MAX, "USD"),
                    ("Assets:Over", Decimal::MIN, "USD"),
                ],
            ));
        }
        let model = ReadModel::build(&directives);
        let day = |year, month, day| make_date(year, month, day);
        let months = [
            (day(2024, 1, 1), day(2024, 1, 31)),
            (day(2024, 2, 1), day(2024, 2, 29)),
            (day(2024, 3, 1), day(2024, 3, 31)),
        ];
        assert_eq!(
            model.try_income_statements(&months).err(),
            Some((1, OutOfRange))
        );
        assert!(model.try_income_statements(&months[..1]).is_ok());
        assert_eq!(
            model
                .try_balance_sheets_from(&[(day(2024, 1, 31), None), (day(2024, 2, 29), None)])
                .err(),
            Some((1, OutOfRange))
        );
    }

    /// 011 unit 12: merging two sums is adding the second's amounts one by
    /// one, at every split of a list of several scales; and the out-of-range
    /// verdict, on a scale's count, is the same.
    ///
    /// Bug-catch: WU-R192 (a merge that ignores the count limit, so a
    /// period's sum is exact where adding one by one is out of range),
    /// WU-R200 (a merged sum's own verdict dropped).
    #[test]
    fn merging_sums_is_adding_one_by_one() {
        let amounts = [
            dec!(1.5),
            dec!(2),
            dec!(-0.25),
            dec!(3.125),
            dec!(7),
            dec!(-2),
            dec!(0.10),
        ];
        let mut all = ExactSum::default();
        for amount in amounts {
            all.add(amount);
        }
        for split in 0..=amounts.len() {
            let (mut left, mut right) = (ExactSum::default(), ExactSum::default());
            amounts[..split].iter().for_each(|amount| left.add(*amount));
            amounts[split..]
                .iter()
                .for_each(|amount| right.add(*amount));
            left.merge(&right);
            assert_eq!(left, all, "split at {split}");
        }

        let counted = |count: usize, limit: u32| {
            let mut sum = ExactSum::default();
            (0..count).for_each(|_| sum.add_bounded(dec!(1), limit));
            sum
        };
        for (left, right) in [(2, 2), (3, 1), (2, 1), (0, 3), (3, 0)] {
            let mut merged = counted(left, 3);
            merged.merge_bounded(&counted(right, 3), 3);
            assert_eq!(
                merged.out_of_range,
                counted(left + right, 3).out_of_range,
                "{left} and {right} against a limit of 3"
            );
        }
        let mut merged = ExactSum::default();
        merged.merge(&counted(4, 3));
        assert!(merged.out_of_range, "a merged sum's verdict carries over");
    }

    /// 011 unit 12's review: a period is the merge of at most two nodes a
    /// level of the segment tree, whatever the run of intervals it spans,
    /// and those nodes cover exactly that run, each interval once. With 240
    /// cuts (120 periods' worth), every run is at most 16 merges, not up to
    /// 241.
    ///
    /// Bug-catch: WU-R201 (a period merged interval by interval).
    #[test]
    fn a_period_merges_at_most_two_nodes_a_level() {
        let model = ReadModel::build(&several_period_directives());
        let cuts: Vec<NaiveDate> = (0..240)
            .map(|day| make_date(2024, 1, 1) + chrono::Days::new(day))
            .collect();
        let split = model.interval_sums(cuts);
        assert_eq!(split.width, 256);
        let levels = split.width.trailing_zeros() as usize;
        let leaves_under = |node: usize| -> std::ops::Range<usize> {
            let depth = levels - node.ilog2() as usize;
            let first = (node << depth) - split.width;
            first..first + (1 << depth)
        };
        let intervals = 241;
        for first in 0..=intervals {
            for end in first..=intervals {
                let covering = split.nodes_covering(first, end);
                assert!(
                    covering.len() <= 2 * levels,
                    "{first} to {end}: {} merges",
                    covering.len()
                );
                let mut leaves: Vec<usize> = covering.into_iter().flat_map(leaves_under).collect();
                leaves.sort_unstable();
                assert_eq!(leaves, (first..end).collect::<Vec<_>>(), "{first} to {end}");
            }
        }
    }

    // ── The statement of cash flows (011 unit 12b) ────────────────────────

    /// A small company's January, and 700 of the owner's money before it.
    fn small_company_directives() -> Vec<Directive> {
        let entry = |day: u32, to: &str, from: &str, number: Decimal| {
            let date = if day == 0 {
                make_date(2025, 12, 31)
            } else {
                make_date(2026, 1, day)
            };
            make_transaction(date, to, vec![(to, number, "USD"), (from, -number, "USD")])
        };
        vec![
            entry(0, "Assets:Bank", "Equity:Owner", dec!(700)),
            entry(2, "Assets:Bank", "Equity:Owner", dec!(10000)),
            entry(5, "Assets:Receivable", "Income:Sales", dec!(3000)),
            entry(10, "Assets:Bank", "Assets:Receivable", dec!(2000)),
            entry(12, "Expenses:Rent", "Liabilities:Card", dec!(500)),
            entry(20, "Liabilities:Card", "Assets:Bank", dec!(300)),
            entry(25, "Assets:Equipment", "Assets:Bank", dec!(4000)),
            entry(28, "Assets:Bank", "Liabilities:Loan", dec!(5000)),
            entry(30, "Liabilities:Loan", "Assets:Bank", dec!(1000)),
        ]
    }

    /// Bank is cash, Equipment investing, Loan and Owner financing, the rest
    /// operating.
    fn small_company_group(account: &str) -> CashFlowGroup {
        match account {
            "Assets:Bank" => CashFlowGroup::Cash,
            "Assets:Equipment" => CashFlowGroup::Investing,
            "Liabilities:Loan" | "Equity:Owner" => CashFlowGroup::Financing,
            _ => CashFlowGroup::Operating,
        }
    }

    fn rows(entries: &[AccountBalanceEntry]) -> Vec<(&str, Decimal)> {
        entries
            .iter()
            .map(|entry| (entry.account.as_str(), entry.balances["USD"]))
            .collect()
    }

    /// 011 unit 12b: a small company's January, worked by hand. Net income
    /// 2,500 (3,000 of sales less 500 of rent). Operating: the receivable
    /// grew by 1,000 (−1,000) and the card by 200 (+200), so 1,700.
    /// Investing: 4,000 of equipment (−4,000). Financing: a loan of 5,000
    /// less 1,000 repaid, and 10,000 from the owner (+14,000). Cash grew by
    /// 11,700, from 700 to 12,400; and 1,700 − 4,000 + 14,000 is 11,700.
    ///
    /// Bug-catch: WU-R203 (a non-cash row not negated), WU-R204 (net income
    /// left out of operating), WU-R205 (cash at the start counting every
    /// account).
    #[test]
    fn a_small_companys_cash_flow_is_as_worked_by_hand() {
        let model = ReadModel::build(&small_company_directives());
        let january = (make_date(2026, 1, 1), make_date(2026, 1, 31));
        let reports = model
            .try_cash_flow_statements(&[january], small_company_group)
            .expect("in range");
        let report = &reports[0];
        assert_eq!(report.net_income["USD"], dec!(2500));
        assert_eq!(
            rows(&report.operating),
            [
                ("Assets:Receivable", dec!(-1000)),
                ("Liabilities:Card", dec!(200))
            ]
        );
        assert_eq!(report.operating_total["USD"], dec!(1700));
        assert_eq!(rows(&report.investing), [("Assets:Equipment", dec!(-4000))]);
        assert_eq!(report.investing_total["USD"], dec!(-4000));
        assert_eq!(
            rows(&report.financing),
            [
                ("Equity:Owner", dec!(10000)),
                ("Liabilities:Loan", dec!(4000))
            ]
        );
        assert_eq!(report.financing_total["USD"], dec!(14000));
        assert_eq!(rows(&report.cash), [("Assets:Bank", dec!(11700))]);
        assert_eq!(report.net_change["USD"], dec!(11700));
        assert_eq!(report.cash_at_start["USD"], dec!(700));
        assert_eq!(report.cash_at_end["USD"], dec!(12400));
        assert!(report.exact);
    }

    /// The cash accounts' balance on `at` by the balance sheet, `None` for
    /// none (the day before the first date there is).
    fn cash_on(model: &ReadModel, at: Option<NaiveDate>) -> Decimal {
        at.map_or(Decimal::ZERO, |at| {
            model
                .try_balance_sheet(at)
                .expect("in range")
                .assets
                .iter()
                .filter(|entry| small_company_group(&entry.account) == CashFlowGroup::Cash)
                .map(|entry| entry.balances["USD"])
                .sum()
        })
    }

    /// 011 unit 12b: for every period of a list (overlapping, out of order,
    /// a single day, before the first entry, everything), the three totals
    /// add up to the net change in cash, and the cash at the start and end is
    /// the balance sheet's cash the day before `from` and on `to`.
    ///
    /// Bug-catch: WU-R206 (a period's last day left out).
    #[test]
    fn cash_flow_totals_add_up_and_cash_matches_the_balance_sheet() {
        let model = ReadModel::build(&small_company_directives());
        let day = |year, month, day| make_date(year, month, day);
        let periods = [
            (day(2026, 1, 1), day(2026, 1, 30)),
            (day(2026, 1, 16), day(2026, 1, 31)),
            (day(2026, 1, 1), day(2026, 1, 15)),
            (day(2026, 1, 10), day(2026, 1, 10)),
            (day(2025, 1, 1), day(2025, 6, 30)),
            (day(2025, 12, 31), day(2026, 1, 28)),
            (NaiveDate::MIN, NaiveDate::MAX),
        ];
        let reports = model
            .try_cash_flow_statements(&periods, small_company_group)
            .expect("in range");
        let usd = |totals: &CurrencyBalances| totals.get("USD").copied().unwrap_or_default();
        for (&(from, to), report) in periods.iter().zip(&reports) {
            assert_eq!(
                usd(&report.operating_total)
                    + usd(&report.investing_total)
                    + usd(&report.financing_total),
                usd(&report.net_change),
                "{from} to {to}"
            );
            assert_eq!(
                usd(&report.cash_at_start),
                cash_on(&model, from.pred_opt()),
                "start, {from} to {to}"
            );
            assert_eq!(
                usd(&report.cash_at_end),
                cash_on(&model, Some(to)),
                "end, {from} to {to}"
            );
        }
        assert_eq!(usd(&reports[0].cash_at_end), dec!(12400), "not vacuous");
    }

    /// 011 unit 12b's review: the statement's net income is the income
    /// statement's `net`, digit for digit, with amounts of several scales.
    #[test]
    fn cash_flow_net_income_is_the_income_statements_net() {
        let entry = |day: u32, to: &str, from: &str, number: Decimal| {
            make_transaction(
                make_date(2026, 3, day),
                to,
                vec![(to, number, "USD"), (from, -number, "USD")],
            )
        };
        let model = ReadModel::build(&[
            entry(1, "Assets:Bank", "Income:Sales", dec!(1.50)),
            entry(2, "Assets:Bank", "Income:Fees", dec!(2.5)),
            entry(3, "Expenses:Bank", "Assets:Bank", dec!(0.10)),
            entry(4, "Expenses:Rent", "Assets:Bank", dec!(3)),
        ]);
        let march = [(make_date(2026, 3, 1), make_date(2026, 3, 31))];
        let cash_flow = model
            .try_cash_flow_statements(&march, |_| CashFlowGroup::Cash)
            .expect("in range");
        let income = model.try_income_statements(&march).expect("in range");
        let spelled = |balances: &CurrencyBalances| balances["USD"].to_string();
        assert_eq!(spelled(&cash_flow[0].net_income), spelled(&income[0].net));
        assert_eq!(spelled(&cash_flow[0].net_income), "0.90");
    }
}
