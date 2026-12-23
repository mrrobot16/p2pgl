use async_graphql::{ComplexObject, Context, Enum, SimpleObject};

use super::scalars::{DateScalar, DecimalScalar, TransactionIdentifier};

/// A decimal amount with a currency (e.g., `1000.00 USD`).
#[derive(SimpleObject, Debug, Clone)]
pub struct Amount {
    pub number: DecimalScalar,
    pub currency: String,
}

/// A single line in a journal entry — an account plus an amount.
#[derive(SimpleObject, Debug, Clone)]
pub struct Posting {
    pub account: String,
    pub amount: Amount,
    pub cost: Option<Amount>,
    /// The price: per unit (`@`), or for the whole line when `totalPrice`.
    pub price: Option<Amount>,
    /// Whether `price` is the line's total (`@@`), not per unit (014 unit
    /// 4c). An edit keeps such a line only exactly as it is (`TOTAL_PRICE`).
    pub total_price: bool,
    /// Every key of the line, sorted by key (011 unit 4).
    pub metadata: Vec<MetadataEntry>,
    /// Whether it is a bank's line (014 unit 4a): the first line of an entry
    /// booked from a bank row, which an edit keeps first with its account
    /// and amount, as it keeps the entry's date and bank link; or, since
    /// 018, a line a bank row was matched to (`matchBankTransactions`),
    /// which keeps its account and amount wherever it is. A matched line
    /// says so in its `metadata`, keys only the node writes: `bank-row`,
    /// the row's link (`plaid-<id>` for a bank feed's, `bankfile-<id>` for a
    /// statement's, the id as `bankInbox` gave it); `bank-date`, the bank's
    /// own date for it; and `bank-description` and `bank-payee`, where the
    /// bank gave them. The line an entry was booked from has none: the
    /// entry's date is the bank's, and its narration and payee too unless
    /// the person booking gave others.
    pub bank_line: bool,
    /// Whether the bank, the card or the lender has shown the line (019):
    /// one a bank row is on (`bankLine`), which is always cleared, or one
    /// `setCleared` marked, which marks only lines on `Assets:` and
    /// `Liabilities:` accounts. Only a line of an entry's current version
    /// is cleared; none of a voided or a deleted entry's. A line whose
    /// account or amount an edit changes loses its mark, and has it again
    /// if edited back.
    pub cleared: ClearedStatus,
}

/// Whether a line is cleared (019), or reconciled (020).
#[derive(async_graphql::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearedStatus {
    /// Not shown by the bank yet, or not a line that can be.
    NotCleared,
    /// Shown by the bank: a bank row is on it, or `setCleared` marked it.
    Cleared,
    /// On a statement its account was reconciled to (`reconcileAccount`).
    /// `setCleared` refuses such a line. A line whose account or amount an
    /// edit changes is no longer reconciled, and is again if edited back.
    Reconciled,
}

impl ClearedStatus {
    /// What the books say of a line, as the API shows it.
    pub fn of(status: ledger::cleared_record::LineStatus) -> Self {
        use ledger::cleared_record::LineStatus;
        match status {
            LineStatus::NotCleared => ClearedStatus::NotCleared,
            LineStatus::Cleared => ClearedStatus::Cleared,
            LineStatus::Reconciled => ClearedStatus::Reconciled,
        }
    }
}

/// A complete journal entry with DAG metadata.
#[derive(SimpleObject, Debug, Clone)]
#[graphql(complex)]
pub struct Transaction {
    #[graphql(name = "txid")]
    pub transaction_identifier: TransactionIdentifier,
    /// The entry it is a version of, or the reversal of one (014): the txid of
    /// the entry's first version, the same through every edit.
    #[graphql(name = "entryId")]
    pub entry_identifier: TransactionIdentifier,
    /// Whether it is in the books (014). False for an old version, a deleted
    /// one or a reversal. On `transactionAppended`, as it was when it arrived:
    /// a corrected entry that another server made may say false, since its
    /// reversal comes after it.
    pub current: bool,
    /// Whether this version is voided (016, `voidTransactions`): every line
    /// at zero, with no cost or price. A voided entry stays in the lists and
    /// registers, and no report counts it. Its amounts are in `entryHistory`.
    pub voided: bool,
    /// Whether this is a deleted entry as `deletedEntries` lists it, for
    /// `bankChange`.
    #[graphql(skip)]
    pub deleted_version: bool,
    pub date: DateScalar,
    /// `"*"` (complete) or `"!"` (incomplete).
    pub flag: String,
    pub payee: Option<String>,
    pub narration: Option<String>,
    pub tags: Vec<String>,
    pub links: Vec<String>,
    pub postings: Vec<Posting>,
    /// Authoring peer's Iroh `EndpointId`.
    pub author: String,
    /// Optional Ed25519 signature (hex), present when signing is enabled.
    pub signature: Option<String>,
    /// Parent `txid`s in the DAG. Empty for genesis transactions.
    pub parents: Vec<TransactionIdentifier>,
    /// The user id of the person who entered it through the API
    /// (`entered-by`, `docs/build-log/002-users-and-roles`). None: entered
    /// with a node's operator key, typed into the `.bean`, or written before
    /// people had keys. With `enteredAt` set, none means the operator: their
    /// key (or a node with auth off), or a line typed or repaired in the
    /// `.bean`. With both none, the entry doesn't say.
    pub entered_by: Option<String>,
    /// When this version was entered, in UTC, by the clock of the server it
    /// was entered on, as `EntryChange.at` (011 unit 26):
    /// `2026-12-15T20:41:40Z`. It goes with `enteredBy`: on an edited entry,
    /// both are the edit's, and the first version's are in `entryHistory`. On
    /// a reversal, when the change was made. Null: imported by `syncBank`,
    /// typed into the `.bean`, or written before 0.11.0.
    pub entered_at: Option<String>,
    /// Every key of the entry but the node's own (`openledger-…`), sorted by
    /// key (011 unit 4): `entered-by` and `entered-at` among them.
    pub metadata: Vec<MetadataEntry>,
}

#[ComplexObject]
impl Transaction {
    /// The name of the person in `enteredBy`, as this node's access list
    /// knows it — their latest name, kept after their access is revoked. None
    /// when no one entered it, or the node keeps no access list or has not
    /// heard of them.
    async fn entered_by_name(&self, context: &Context<'_>) -> Option<String> {
        name_of(context, self.entered_by.as_ref()?).await
    }

    /// What the bank did to this entry's transaction after it was booked (014
    /// unit 4b): sent it again with another date or amount, or withdrew it.
    /// The books keep what was booked: deleted, the entry's transaction goes
    /// back to the bank inbox as the bank has it now, or not at all once
    /// withdrawn. Null when the bank did neither, on an entry not in the books
    /// or not from the bank feed, and on a server without the company's banks.
    /// On a deleted entry in `deletedEntries` (016 unit 2), `REMOVED` when the
    /// bank withdrew its transaction: restoring it puts back money the bank
    /// says never moved. Restored, the entry says `REMOVED` again.
    async fn bank_change(&self, context: &Context<'_>) -> Option<BankChange> {
        if self.current {
            return bank_change_of(context, &self.links);
        }
        let change = bank_change_of(context, &self.links).filter(|_| self.deleted_version)?;
        (change.kind == BankChangeKind::Removed).then_some(change)
    }
}

/// What the bank did to the transaction of an entry carrying `links` (014
/// unit 4b), as the server with the banks heard it.
fn bank_change_of(context: &Context<'_>, links: &[String]) -> Option<BankChange> {
    let plaid = context.data_opt::<std::sync::Arc<crate::plaid::PlaidService>>()?;
    bank_change_in(&plaid.bank_changes(), links)
}

/// What `changes` holds of the first of `links` the bank changed or withdrew:
/// of any of them, as `journal(bankChanged: true)` lists an entry (unit 4c).
pub(super) fn bank_change_in(
    changes: &crate::bank_inbox::BankChanges,
    links: &[String],
) -> Option<BankChange> {
    let change = links.iter().find_map(|link| {
        let identifier = link.strip_prefix(ledger::corrections::BANK_LINK_PREFIX)?;
        changes.get(identifier)
    })?;
    Some(match &change.transaction {
        Some(transaction) => BankChange {
            kind: BankChangeKind::Changed,
            date: Some(DateScalar(transaction.date)),
            amount: Some(Amount {
                number: DecimalScalar(transaction.amount),
                currency: transaction.currency.clone(),
            }),
            heard_at: change.heard_at.clone(),
        },
        None => BankChange {
            kind: BankChangeKind::Removed,
            date: None,
            amount: None,
            heard_at: change.heard_at.clone(),
        },
    })
}

/// What the bank did to a booked transaction (014 unit 4b).
#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum BankChangeKind {
    /// Sent again with another date or amount.
    Changed,
    /// Withdrawn: the bank no longer has it.
    Removed,
}

/// A bank's change to a booked transaction, as `Transaction.bankChange` gives
/// it (014 unit 4b).
#[derive(SimpleObject, Debug, Clone)]
pub struct BankChange {
    pub kind: BankChangeKind,
    /// The bank's date now; null when removed.
    pub date: Option<DateScalar>,
    /// The bank's amount now, as the bank line would carry it (money out is
    /// negative); null when removed.
    pub amount: Option<Amount>,
    /// When this server heard it (RFC 3339, UTC).
    pub heard_at: String,
}

/// The name of a person, as this node's access list knows it.
pub(super) async fn name_of(context: &Context<'_>, user_identifier: &str) -> Option<String> {
    let source = context.data_opt::<crate::auth::AccessSource>()?;
    let list = match context.data_opt::<NamesSnapshot>() {
        Some(snapshot) => snapshot.0.get_or_init(|| source.current()).await.clone(),
        None => source.current().await,
    };
    list.names.get(user_identifier).cloned()
}

/// The access list one request reads names from (step 4 review): taken once,
/// on the first `enteredByName`, so a journal page of many rows costs one
/// look rather than one ledger read lock per row — and every row of one answer
/// is named from the same list.
#[derive(Default)]
pub struct NamesSnapshot(tokio::sync::OnceCell<std::sync::Arc<crate::access_list::AccessList>>);

/// The payload of the `appendTransaction` mutation (M-10).
///
/// Every field of [`Transaction`] is flattened in, so selections written
/// against the old payload keep working unchanged; `alreadyExisted` is the
/// added interim M-10 signal.
#[derive(SimpleObject, Debug, Clone)]
pub struct AppendedTransaction {
    /// The transaction as the ledger holds it — freshly inserted, or the entry
    /// that was already there when `alreadyExisted` is `true` (note that its
    /// `author` and `signature` are then the *earlier* writer's, not yours).
    #[graphql(flatten)]
    pub transaction: Transaction,
    /// `true` means this exact economic content was **already in the ledger**
    /// — possibly appended by another author — and **nothing new was
    /// recorded** by this call (M-10).
    ///
    /// The content hash covers the economic body only; author, parents,
    /// Lamport clock and signature are excluded. So an append whose body
    /// already exists is a silent no-op that leaves the first writer's
    /// envelope in place, and the mesh attributes the event to them.
    ///
    /// Callers SHOULD treat `true` as a **warning**, not a success: this event
    /// may have been collapsed with an earlier identical one (two identical
    /// same-day coffees become a single posting), or squatted by a peer that
    /// predicted the content (recurring rent, salary) and published it first.
    /// Distinguish a genuinely distinct event by varying the body — a link, a
    /// tag, or a more specific narration.
    pub already_existed: bool,
}

/// An account of the ledger, as `accounts` lists it
/// (`docs/build-log/006-list-accounts`).
#[derive(SimpleObject, Debug, Clone)]
pub struct Account {
    /// The account's name, e.g. `Assets:Cash`.
    pub name: String,
    /// The date of the account's earliest `open`.
    pub opened_on: DateScalar,
    /// The date of the account's `close` when its last `open` or `close` by
    /// date is a `close`; null while it is open. The record as it stands: a
    /// posting dated after this `close` (a peer's, or one in the file) makes
    /// it inert for this node's writes in that stretch (T98), and it still
    /// shows here. A transaction dated before a future-dated `open` or
    /// `close` is judged at its own date.
    pub closed_on: Option<DateScalar>,
    /// The currencies a transaction dated on or after the account's latest
    /// `open` may use: the union over every `open` of it. Empty means any
    /// currency. An earlier transaction is judged by the `open`s dated on or
    /// before it.
    pub currencies: Vec<String>,
    /// The account's metadata, sorted by key (011 unit 3): every key of its
    /// `open`s but the node's own (`openledger-…`), overlaid by its account
    /// records (`updateAccount`), each key's latest value winning; a key
    /// whose latest value is empty is left out.
    pub metadata: Vec<MetadataEntry>,
}

/// A metadata key and the value a register row must carry (011 unit 6).
#[derive(async_graphql::InputObject, Debug, Clone)]
pub struct MetadataMatch {
    pub key: String,
    pub value: String,
}

/// One line of the account, with the account's balance just after it (011
/// unit 6).
#[derive(SimpleObject, Debug, Clone)]
#[graphql(complex)]
pub struct RegisterRow {
    /// The account this row is a line of: the one asked for, or with
    /// `subaccounts` (011 unit 6b) one under it.
    pub account: String,
    /// `<entry>:<line>`: the entry's `ui-id` (or its `entryId` when it has
    /// none), then the line's place in the entry, from 0. The same on every
    /// node, after a restart and through an edit that keeps the `ui-id`;
    /// unique while no two entries share one (the UI writes one per entry).
    #[graphql(name = "id")]
    pub identifier: String,
    #[graphql(name = "txid")]
    pub transaction_identifier: TransactionIdentifier,
    pub date: DateScalar,
    pub flag: String,
    pub payee: Option<String>,
    pub narration: Option<String>,
    /// This line's amount.
    pub amount: Amount,
    /// The account's balance just after this row, per currency, sorted: every
    /// line of the account up to and including this one, from its first
    /// entry, whatever `from`, `where` or the order.
    pub balance: Vec<Amount>,
    /// The account's running sum of its lines from `from` up to and including
    /// this row, per currency, sorted (011 unit 6c, a P&L Detail's balance):
    /// zero just before `from`; a currency with no line since `from` is not
    /// listed, so it may list fewer currencies than `balance` (pair them by
    /// currency, not by place). Without `from`, the same as `balance`.
    /// Whatever `where` or the order.
    pub period_balance: Vec<Amount>,
    /// `true` when every figure in `balance` and `periodBalance` is exact
    /// (T76).
    pub exact: bool,
    /// The entry's other accounts, sorted, each once (the split column).
    pub other_accounts: Vec<String>,
    /// The entry's lines on accounts other than this row's, in the entry's
    /// order, each as `Transaction.postings` shows it (011 unit 28): a
    /// project is on the expense's line, not the bank's. A second line on
    /// the row's own account is left out, as `otherAccounts` leaves it out;
    /// a voided entry's are at zero. Worked out only for a request that
    /// selects it. A page whose rows' other lines come to more than 100,000
    /// in all is refused, `TOO_MANY_LINES`: ask for fewer rows (100 rows
    /// always fit).
    pub other_lines: Vec<Posting>,
    /// Which of the entry's lines the row is, counted from 0, as
    /// `Transaction.postings` lists them (019 unit 2): with `txid`, what
    /// `setCleared` takes.
    pub line: usize,
    /// Whether the row's line is a bank's, as `Posting.bankLine` (019 unit
    /// 2): such a line is always cleared, and `setCleared` can't take its
    /// mark off.
    pub bank_line: bool,
    /// Whether the row's line is cleared, as `Posting.cleared` (019 unit 2).
    pub cleared: ClearedStatus,
    /// The entry's metadata, as on `Transaction`.
    pub entry_metadata: Vec<MetadataEntry>,
    /// This line's metadata, as on `Posting`.
    pub line_metadata: Vec<MetadataEntry>,
    /// Whether the entry is voided, as `Transaction.voided` (016): the row
    /// stays, at zero.
    pub voided: bool,
    /// The entry's links, for `bankChange`.
    #[graphql(skip)]
    pub links: Vec<String>,
}

#[ComplexObject]
impl RegisterRow {
    /// What the bank did to the entry's transaction after it was booked, as
    /// `Transaction.bankChange` says (014 unit 4c).
    async fn bank_change(&self, context: &Context<'_>) -> Option<BankChange> {
        bank_change_of(context, &self.links)
    }
}

/// A page of `journal` and how many entries its filters match (011 unit
/// 13), from one read of the books, so the two always agree.
#[derive(SimpleObject, Debug, Clone)]
pub struct JournalPage {
    pub entries: Vec<Transaction>,
    /// Entries matching the filters, before `limit` and `offset`.
    pub total: i32,
}

/// A page of `register` and how many rows its filters match (011 unit 13),
/// from one read of the books, so the two always agree.
#[derive(SimpleObject, Debug, Clone)]
pub struct RegisterPage {
    pub rows: Vec<RegisterRow>,
    /// Rows matching the filters, before `limit` and `offset`.
    pub total: i32,
}

/// One of the UI's records (011 unit 5): an `event` whose type starts with
/// `ui-`.
#[derive(SimpleObject, Debug, Clone)]
pub struct LedgerRecord {
    /// Its content id.
    #[graphql(name = "id")]
    pub identifier: String,
    pub date: DateScalar,
    #[graphql(name = "type")]
    pub record_type: String,
    pub description: String,
    /// Every key but the node's own (`openledger-…`), sorted: `by` and
    /// `record` among them.
    pub metadata: Vec<MetadataEntry>,
}

/// A metadata entry: a key and its text (011 unit 3).
#[derive(SimpleObject, Debug, Clone, PartialEq, Eq)]
#[graphql(name = "Metadata")]
pub struct MetadataEntry {
    pub key: String,
    pub value: String,
}

/// A metadata entry to write: a `ui-` key and its text (011 unit 3).
#[derive(async_graphql::InputObject, Debug, Clone)]
#[graphql(name = "MetadataInput")]
pub struct MetadataEntryInput {
    pub key: String,
    pub value: String,
}

/// An account and its balances (one per currency).
#[derive(SimpleObject, Debug, Clone)]
pub struct AccountBalance {
    pub account: String,
    pub balances: Vec<Amount>,
    /// `true` when every figure in `balances` is exactly the account's sum.
    /// `false` when one did not fit a `Decimal` at its usual scale and was
    /// rounded once, half to even (T76) — reachable only through amounts at
    /// widely different scales, such as `1000` plus `0.0000000000000000000000000001`.
    pub exact: bool,
}

/// A single row in the trial balance report.
#[derive(SimpleObject, Debug, Clone)]
pub struct TrialBalanceRow {
    pub account: String,
    /// Every currency of the account added into one figure.
    #[graphql(deprecation = "adds every currency into one figure: use `debits`")]
    pub debit: DecimalScalar,
    /// Every currency of the account added into one figure.
    #[graphql(deprecation = "adds every currency into one figure: use `credits`")]
    pub credit: DecimalScalar,
    /// The account's balance in each currency where it is positive (a
    /// debit), sorted by currency. A currency where the balance is zero is in
    /// neither list.
    pub debits: Vec<Amount>,
    /// The account's balance in each currency where it is negative (a
    /// credit), as a positive number, sorted by currency.
    pub credits: Vec<Amount>,
    /// `true` when every figure on the row is exact; `false` when one was
    /// rounded once (T76, see `AccountBalance.exact`).
    pub exact: bool,
}

/// Full trial balance at a point in time.
#[derive(SimpleObject, Debug, Clone)]
pub struct TrialBalance {
    pub at: DateScalar,
    pub rows: Vec<TrialBalanceRow>,
    /// Every row's `debit` added up: every currency in one figure.
    #[graphql(deprecation = "adds every currency into one figure: use `totalDebits`")]
    pub total_debit: DecimalScalar,
    /// Every row's `credit` added up: every currency in one figure.
    #[graphql(deprecation = "adds every currency into one figure: use `totalCredits`")]
    pub total_credit: DecimalScalar,
    /// The sum of every row's `debits`, per currency, sorted by currency.
    /// Every currency posted to is in both totals, even one that nets to zero
    /// on every account: `0` where it has none. In a currency no entry
    /// converts into or out of (no cost `{}` or price `@`), it equals
    /// `totalCredits`, but for dust past the 28th decimal place: the balance
    /// rule adds an entry's amounts as `Decimal`s, which round a sum that
    /// needs more than 28 digits (T76), so an entry with `1000` and
    /// `0.0000000000000000000000000001` in it can be admitted that far out.
    pub total_debits: Vec<Amount>,
    /// The sum of every row's `credits`, per currency, as `totalDebits`.
    pub total_credits: Vec<Amount>,
    /// `true` when every figure — each row and every total — is exact (T76).
    /// With a rounded figure, a total is the exact sum rounded once, so it
    /// can differ from the sum of the displayed rows by that rounding.
    pub exact: bool,
}

/// Balance sheet: Assets, Liabilities, Equity at a point in time.
#[derive(SimpleObject, Debug, Clone)]
pub struct BalanceSheet {
    pub at: DateScalar,
    pub assets: Vec<AccountBalance>,
    pub liabilities: Vec<AccountBalance>,
    /// Every equity account, then the computed `Equity:Retained-Earnings`
    /// (with a fiscal year start) and `Equity:Net-Income` lines, each only
    /// when not zero; a real account of either name takes its line into its
    /// own row (011 unit 7a).
    pub equity: Vec<AccountBalance>,
    /// `true` when every figure in the report is exact (T76).
    pub exact: bool,
}

/// Income statement for a date range.
#[derive(SimpleObject, Debug, Clone)]
pub struct IncomeStatement {
    pub from: DateScalar,
    pub to: DateScalar,
    pub income: Vec<AccountBalance>,
    pub expenses: Vec<AccountBalance>,
    pub net: Vec<Amount>,
    /// `true` when every figure in the report, `net` included, is exact (T76).
    pub exact: bool,
}

/// Statement of cash flows for a date range, by the indirect method (011 unit
/// 12b). Each balance sheet account is in one section: its `ui-cash-flow`
/// (`cash`, `operating`, `investing`, `financing`), else QuickBooks' rule for
/// its `ui-type`, else the kind of the bank account mapped to it on this node,
/// else its root (Equity financing, Assets and Liabilities operating).
#[derive(SimpleObject, Debug, Clone)]
pub struct CashFlowStatement {
    pub from: DateScalar,
    pub to: DateScalar,
    /// Income less expenses in the period, as `incomeStatement`'s `net`.
    pub net_income: Vec<Amount>,
    /// Each operating account with postings in the period, and the cash its
    /// change brought in: minus its change (an asset that grew took cash, a
    /// liability that grew gave it).
    pub operating: Vec<AccountBalance>,
    /// Net income and every operating row.
    pub operating_total: Vec<Amount>,
    pub investing: Vec<AccountBalance>,
    pub investing_total: Vec<Amount>,
    pub financing: Vec<AccountBalance>,
    pub financing_total: Vec<Amount>,
    /// Each cash account with postings in the period, and its change.
    pub cash: Vec<AccountBalance>,
    /// The cash rows' total. In books of one currency, the three totals add
    /// up to it.
    pub net_change: Vec<Amount>,
    /// The cash accounts' balance at the end of the day before `from`.
    pub cash_at_start: Vec<Amount>,
    /// The cash accounts' balance at the end of `to`: `cashAtStart` and
    /// `netChange`.
    pub cash_at_end: Vec<Amount>,
    /// `true` when every figure in the report is exact (T76).
    pub exact: bool,
}

/// A `balance` assertion that did not hold (§3.6, M-08).
#[derive(SimpleObject, Debug, Clone)]
pub struct BalanceAssertionFailure {
    /// The asserted account.
    pub account: String,
    /// The date the assertion is made for.
    pub date: DateScalar,
    /// The amount the `balance` directive claims.
    pub expected: DecimalScalar,
    /// The amount the ledger actually holds on that date, as reported.
    pub actual: DecimalScalar,
    /// `true` when `actual` is exactly the sum; `false` when it was rounded
    /// once (T76). The assertion itself is always judged on the exact sum,
    /// so an assertion can fail even when `expected` equals a rounded
    /// `actual`.
    pub actual_exact: bool,
    /// The currency both figures are in.
    pub currency: String,
}

/// Outcome of evaluating the ledger's `balance` assertions (§3.6, M-08).
///
/// A `balance` directive asserts that an account holds an amount of one
/// currency on a date. Evaluation is read-only: failures are reported here and
/// never reject a transaction or alter a balance, and `pad` directives are not
/// synthesized into the balances an assertion is compared against.
#[derive(SimpleObject, Debug, Clone)]
pub struct BalanceAssertionReport {
    /// How many `balance` directives were evaluated.
    pub evaluated: i32,
    /// How many of them held.
    pub passed: i32,
    /// How many of them did not.
    pub failed: i32,
    /// Whether every evaluated assertion held.
    pub ok: bool,
    /// The assertions that did not hold, with expected vs actual.
    pub failures: Vec<BalanceAssertionFailure>,
}

/// Result of the `verify` query — DAG integrity check.
#[derive(SimpleObject, Debug, Clone)]
pub struct VerifyResult {
    /// Structural integrity only: content hashes (I5), parent links (I8), and
    /// acyclicity. A failed balance assertion does **not** clear this flag —
    /// it is a writer's claim, not DAG corruption — so clients that care about
    /// assertions must also read `balanceAssertions`.
    pub ok: bool,
    pub nodes_checked: i32,
    /// The first 1,000 structural errors (`ledger::verify::MAX_REPORTED_ERRORS`),
    /// one per offending node (L-63).
    pub errors: Vec<String>,
    /// How many further errors were found and not listed in `errors` (L-63);
    /// `0` means `errors` is complete. Saturates at `i32::MAX`.
    pub truncated: i32,
    /// Balance assertions evaluated during this verification (§3.6, M-08).
    pub balance_assertions: BalanceAssertionReport,
    /// Content ids of the records this node holds in its quarantine — in the
    /// file, NOT in the DAG, NOT in any balance and NOT served (T81 / M-51,
    /// M-52). Sorted. The boot log names why each is there. At most 1,000
    /// (`MAX_LISTED_QUARANTINED`; T88 / L-103) — `quarantinedTotal` is the
    /// full count.
    pub quarantined: Vec<String>,
    /// How many records the quarantine holds in all, listed or not (T88 /
    /// L-103). Saturates at `i32::MAX`.
    pub quarantined_total: i32,
    /// Blocks held as unparsable text, which have no content id (L-45).
    pub unparsable_blocks: i32,
}

/// Node health status (matches REST `/health` per §2.9).
#[derive(SimpleObject, Debug, Clone)]
#[graphql(name = "Health")]
pub struct HealthStatus {
    pub status: String,
    pub heads: i32,
    pub peers: i32,
    pub version: String,
}

/// A currently-connected peer.
///
/// Carried an `heads: [TxId!]!` field until the 0902 informational finding:
/// nothing ever wrote a head into the registry behind it, so the field reported
/// an empty list on every healthy mesh and read as "this peer has no history".
/// Head exchange happens over the anti-entropy ALPN session, which never
/// touches the peer registry, so the field was removed rather than papered
/// over — a client that needs remote heads needs a resolver backed by that
/// exchange, not this one returning `[]`.
#[derive(SimpleObject, Debug, Clone)]
pub struct Peer {
    #[graphql(name = "id")]
    pub identifier: String,
}
