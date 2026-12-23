//! Reconciling an account through the API
//! (`docs/build-log/020-reconcile-an-account`): `reconciling` says where an
//! account stands and what a statement comes to, and `reconcileAccount`
//! finishes a statement of the bank's. The account's cleared lines up to the
//! statement's date, with those reconciled before, must come to the
//! statement's ending balance; they are then reconciled, in a record of its
//! own (`ledger::reconciliation_record`) that changes no entry. Which lines
//! a statement takes is the books' one rule
//! (`ledger::read_model::ReadModel::statement_lines`), and which lines are
//! reconciled is too (`ledger::cleared_record::ClearedMarks::named_lines`).

use std::collections::HashSet;
use std::sync::Arc;

use async_graphql::{Context, ErrorExtensions, InputObject, Result, SimpleObject};
use ledger::cleared_record::{is_clearable_account, MARKED_AT, MAXIMUM_LINES};
use ledger::model::Metadata;
use ledger::reconciliation_record::MAXIMUM_STATEMENT_LINES;
use ledger::service::LedgerService;
use security::signing::{SignableMessage, SignatureProvider};

use super::cleared::caller_name;
use super::mutation::{gossip_after_unlock, service_error_to_graphql};
use super::plaid::{ledger, refused};
use super::query::out_of_range_error;
use super::scalars::{DateScalar, DecimalScalar, TransactionIdentifier};
use super::types::Amount;
use crate::ledger_commit::{
    acquire_write_permit, commit_pending, prepare_or_recover, room_for_changes,
};

/// One line of the books: an entry's current version and which of its lines.
#[derive(InputObject, Debug, Clone)]
#[graphql(name = "StatementLine")]
pub struct StatementLineInput {
    /// The entry's current version.
    #[graphql(name = "txid")]
    pub entry_identifier: TransactionIdentifier,
    /// Which of its lines, counted from 0, as `Transaction.postings` lists
    /// them.
    pub line: usize,
}

/// A reconciliation `reconcileAccount` made.
#[derive(SimpleObject, Debug, Clone)]
pub struct Reconciliation {
    /// The reconciliation's id.
    #[graphql(name = "id")]
    pub identifier: String,
    pub account: String,
    /// The statement's date.
    pub statement_date: DateScalar,
    /// The statement's ending balance.
    pub ending_balance: Amount,
    /// How many lines it reconciled.
    pub lines: usize,
}

/// Some of an account's lines on a statement: how many, and what they come
/// to.
#[derive(SimpleObject, Debug, Clone)]
#[graphql(name = "StatementLines")]
pub struct StatementLinesTotal {
    pub count: usize,
    pub total: Amount,
}

/// Where an account stands against the bank's statements, and what a
/// statement of a date comes to (`reconciling`).
#[derive(SimpleObject, Debug, Clone)]
pub struct Reconciling {
    pub account: String,
    /// The currency these figures are in.
    pub currency: String,
    /// The date of the last statement the account was reconciled to in this
    /// currency. Null: never.
    pub last_statement_date: Option<DateScalar>,
    /// That statement's ending balance.
    pub last_ending_balance: Option<Amount>,
    /// What the account's reconciled lines come to now: where the next
    /// statement begins. Zero for an account never reconciled.
    pub beginning_balance: Amount,
    /// `beginningBalance` less `lastEndingBalance`. Not zero when a
    /// reconciled line was changed, voided or deleted since; when two
    /// servers finished statements of the account while apart; when a
    /// reconciliation's records are still on their way to this server; or
    /// when a reconciliation typed into the `.bean` doesn't add up. A
    /// warning, not a bar: a statement is finished whenever `difference`
    /// is zero. Null: never reconciled.
    pub beginning_balance_off: Option<Amount>,
    /// The lines a statement dated `statementDate` takes that lower the
    /// account's balance, in Beancount's sign: money out of a bank, a
    /// card's charges. Null without `statementDate`.
    pub payments: Option<StatementLinesTotal>,
    /// Those that don't lower it. Null without `statementDate`.
    pub deposits: Option<StatementLinesTotal>,
    /// `beginningBalance` and the lines taken, together. Null without
    /// `statementDate`.
    pub cleared_balance: Option<Amount>,
    /// `endingBalance` less `clearedBalance`: zero when the statement adds
    /// up, and `reconcileAccount` then finishes it unless it refuses the
    /// statement's date or its size. Null without `statementDate` and
    /// `endingBalance`.
    pub difference: Option<Amount>,
}

/// `reconciling`: where `account` stands, and what a statement dated
/// `statement_date` of `ending_balance` comes to, by the rule
/// `reconcileAccount` finishes by.
pub(super) async fn reconciling(
    context: &Context<'_>,
    account: String,
    currency: Option<String>,
    statement_date: Option<DateScalar>,
    ending_balance: Option<DecimalScalar>,
    leave_out: Vec<StatementLineInput>,
) -> Result<Reconciling> {
    let left_out = left_out(&leave_out)?;
    let ledger = ledger(context)?;
    let service = ledger.read().await;
    let currency = currency_of(&service, &account, currency.as_deref())?;
    let read_model = service.read_model();
    let date = statement_date.as_ref().map(|date| date.0);
    let statement = read_model.statement_lines(&account, &currency, date, &left_out);
    let out_of_range = |error| out_of_range_error("reconciling", error);
    let amount = |number: rust_decimal::Decimal| Amount {
        number: DecimalScalar(number),
        currency: currency.clone(),
    };
    let last = read_model.last_statement(&account, &currency);
    let off = last.map(|last| statement.reconciled_less(last.ending_balance.number));
    let off = off.transpose().map_err(out_of_range)?;
    let total = |lines: ledger::read_model::LinesTotal| StatementLinesTotal {
        count: lines.count,
        total: amount(lines.total),
    };
    let (mut payments, mut deposits, mut cleared_balance, mut difference) =
        (None, None, None, None);
    if date.is_some() {
        payments = Some(total(statement.payments().map_err(out_of_range)?));
        deposits = Some(total(statement.deposits().map_err(out_of_range)?));
        let cleared = statement.cleared_balance().map_err(out_of_range)?;
        cleared_balance = Some(amount(cleared));
        if let Some(ending_balance) = ending_balance {
            let (less, _) = statement
                .difference(ending_balance.0)
                .map_err(out_of_range)?;
            difference = Some(amount(less));
        }
    }
    Ok(Reconciling {
        last_statement_date: last.map(|last| DateScalar(last.date)),
        last_ending_balance: last.map(|last| amount(last.ending_balance.number)),
        beginning_balance: amount(statement.reconciled().map_err(out_of_range)?),
        beginning_balance_off: off.map(amount),
        payments,
        deposits,
        cleared_balance,
        difference,
        account,
        currency: currency.clone(),
    })
}

/// The currency a call about `account` is in: the one it names, or the one
/// the account's lines are in. Refused for an account the books never
/// opened or closed that has no line (`NO_SUCH_ACCOUNT`), one that isn't an
/// asset or a liability (`NOT_A_CLEARABLE_ACCOUNT`), one with lines in more
/// than one currency, or in none, when the call names none
/// (`CURRENCY_NEEDED`), a currency that isn't written as one
/// (`INVALID_INPUT`), and a currency the account has no line in while it
/// has others, unless it was reconciled in it before (`CURRENCY_NOT_HELD`).
pub(super) fn currency_of(
    service: &LedgerService,
    account: &str,
    currency: Option<&str>,
) -> Result<String> {
    let held = service.read_model().currencies_with_lines(account);
    if held.is_empty() && !service.accounts().is_known(account) {
        let message = format!("these books have no account {account}");
        return Err(refused("NO_SUCH_ACCOUNT", message));
    }
    if !is_clearable_account(account) {
        let message = format!(
            "only an Assets: or a Liabilities: account is reconciled; {account} is neither"
        );
        return Err(refused("NOT_A_CLEARABLE_ACCOUNT", message));
    }
    let Some(currency) = currency else {
        let mut held = held.into_iter();
        return match (held.next(), held.next()) {
            (Some(only), None) => Ok(only.to_owned()),
            (None, _) => Err(refused(
                "CURRENCY_NEEDED",
                format!("{account} has no line yet: say which currency the statement is in"),
            )),
            _ => Err(refused(
                "CURRENCY_NEEDED",
                format!("{account} has lines in more than one currency: say which one"),
            )),
        };
    };
    if let Err(message) = ledger::parse::validate_currency(currency) {
        return Err(refused("INVALID_INPUT", message));
    }
    let reconciled_before = || service.read_model().last_statement(account, currency);
    if !held.is_empty() && !held.contains(currency) && reconciled_before().is_none() {
        let message = format!("{account} has no line in {currency}");
        return Err(refused("CURRENCY_NOT_HELD", message));
    }
    Ok(currency.to_owned())
}

/// The lines a call leaves out, as the books' rule takes them. More than
/// 1,000 is `INVALID_INPUT`.
pub(super) fn left_out(leave_out: &[StatementLineInput]) -> Result<HashSet<(&str, usize)>> {
    if leave_out.len() > MAXIMUM_LINES {
        let message = format!(
            "at most {MAXIMUM_LINES} lines left out a call; this one has {}",
            leave_out.len()
        );
        return Err(refused("INVALID_INPUT", message));
    }
    let lines = leave_out.iter();
    Ok(lines
        .map(|line| (line.entry_identifier.0.as_str(), line.line))
        .collect())
}

/// `reconcileAccount`: `account` reconciled to a statement dated
/// `statement_date` of `ending_balance`, or the whole call refused and
/// nothing written.
pub(super) async fn reconcile_account(
    context: &Context<'_>,
    account: String,
    currency: Option<String>,
    statement_date: DateScalar,
    ending_balance: DecimalScalar,
    leave_out: Vec<StatementLineInput>,
) -> Result<Reconciliation> {
    let left_out = left_out(&leave_out)?;
    let ledger = ledger(context)?;
    let by = caller_name(context)?;
    let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();

    let permit = acquire_write_permit(ledger).await;
    let mut service = ledger.write().await;
    let currency = currency_of(&service, &account, currency.as_deref())?;
    // A statement the bank hasn't issued yet: a date typed wrong, years
    // ahead, would be the account's last statement and keep every one
    // before it from being finished. Tomorrow is let through, for a clock
    // behind the bookkeeper's.
    let today = chrono::Utc::now().date_naive();
    if today
        .succ_opt()
        .is_some_and(|tomorrow| statement_date.0 > tomorrow)
    {
        let message = format!(
            "a statement dated {} is in the future; today is {today}",
            statement_date.0
        );
        return Err(refused("STATEMENT_IN_THE_FUTURE", message));
    }
    let read_model = service.read_model();
    if let Some(last) = read_model.last_statement(&account, &currency) {
        if statement_date.0 <= last.date {
            let message = format!(
                "{account} is reconciled to a statement dated {}; the next one is dated after it",
                last.date
            );
            let last = last.date.to_string();
            return Err(refused("STATEMENT_NOT_AFTER_LAST", message)
                .extend_with(|_, extension| extension.set("lastStatementDate", last.clone())));
        }
    }
    let statement =
        read_model.statement_lines(&account, &currency, Some(statement_date.0), &left_out);
    if statement.names.len() > MAXIMUM_STATEMENT_LINES {
        let message = format!(
            "a reconciliation takes at most {MAXIMUM_STATEMENT_LINES} lines and this statement \
             has {}; reconcile the account to an earlier statement first",
            statement.names.len()
        );
        return Err(refused("TOO_MANY_LINES", message));
    }
    let out_of_range = |error| out_of_range_error("reconcileAccount", error);
    let cleared_balance = statement.cleared_balance().map_err(out_of_range)?;
    let (difference, adds_up) = statement
        .difference(ending_balance.0)
        .map_err(out_of_range)?;
    if !adds_up {
        let message = format!(
            "the statement's ending balance is {} {currency} and the account's reconciled and \
             cleared lines to {} come to {cleared_balance} {currency}: a difference of \
             {difference} {currency}",
            ending_balance.0, statement_date.0
        );
        let difference = difference.to_string();
        return Err(refused("DIFFERENCE_NOT_ZERO", message)
            .extend_with(|_, extension| extension.set("difference", difference.clone())));
    }

    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut fields = Metadata::new();
    fields.insert("by".to_owned(), by);
    fields.insert(MARKED_AT.to_owned(), at);
    let identifier = crate::access_list::new_record_nonce();
    let ending_balance = ledger::model::Amount {
        number: ending_balance.0,
        currency,
    };
    let lines = statement.names.len();
    let mut fits = room_for_changes(&service);
    let written = service
        .record_reconciliation_staged(
            statement_date.0,
            &identifier,
            &account,
            &ending_balance,
            &statement.names,
            &fields,
            &mut crate::access_list::new_record_nonce,
            &mut fits,
            &|identifier, parents, lamport| {
                signer.as_ref()?.sign(&SignableMessage {
                    content_identifier: identifier,
                    is_transaction: false,
                    parents,
                    lamport,
                })
            },
        )
        .map_err(service_error_to_graphql)?;
    // M-39: see `append_transaction`.
    let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
        .await
        .map_err(service_error_to_graphql)?;
    let records: Vec<_> = written
        .iter()
        .map(|record| service.get_directive(record).cloned())
        .collect();
    drop(service);
    commit_pending(ledger, pending, permit)
        .await
        .map_err(service_error_to_graphql)?;
    tracing::info!(
        account,
        statement_date = %statement_date.0,
        lines,
        records = records.len(),
        "an account reconciled to a statement"
    );
    // L-18: gossip after the lock is dropped, as every mutation does.
    for record in records {
        gossip_after_unlock(context, record).await;
    }
    Ok(Reconciliation {
        identifier,
        account,
        statement_date,
        ending_balance: Amount {
            number: DecimalScalar(ending_balance.number),
            currency: ending_balance.currency,
        },
        lines,
    })
}
