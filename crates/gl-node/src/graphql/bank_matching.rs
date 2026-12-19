//! Matching a row of the bank inbox to an entry the books already have
//! (`docs/build-log/018-match-bank-transactions`).
//!
//! A payment is often in the books before the bank shows it: a cheque
//! written days ago, a history brought by an import. Booking its row would
//! enter it twice. A match says the row is that entry: the entry's new
//! version has the row's link and, on the line the row is, what the bank
//! said of it ([`ledger::corrections::BANK_LINE_KEYS`]); the row leaves the
//! inbox. From then on the entry follows a bank entry's rules.

use std::collections::HashMap;
use std::sync::Arc;

use async_graphql::{Context, InputObject, Result};
use ledger::corrections::{bank_lines, BANK_LINK_PREFIX, STATEMENT_LINK_PREFIX};
use ledger::model::Amount as LedgerAmount;
use ledger::service::MatchedRow;

use super::bank_inbox::{mapped_accounts, none_waits, too_many, BankBooking};
use super::plaid::{failed, held_by_link, held_imports, ledger, HeldImport};
use super::scalars::TransactionIdentifier;
use super::statements::open_statements;
use super::SharedLedger;
use crate::bank_inbox::BankInbox;

/// One row to match: the row, and the entry it is.
#[derive(InputObject, Debug, Clone)]
pub struct MatchInput {
    /// The row waiting in the bank inbox, as `bankInbox` gives it.
    #[graphql(name = "transactionId")]
    pub transaction_identifier: String,
    /// The entry's current version.
    #[graphql(name = "txid")]
    pub entry_identifier: TransactionIdentifier,
}

/// The inbox a row is matched from, and what goes with it: the ledger
/// account each of its bank accounts is mapped to, what the books have of
/// its kind of link, and the rows matched so far, which leave it.
struct MatchedFrom<'a> {
    inbox: &'a mut BankInbox,
    mapped: &'a HashMap<(&'a str, &'a str), &'a str>,
    held: &'a HashMap<String, HeldImport>,
    leaving: &'a mut Vec<String>,
}

/// Take the rows `leaving` out of `inbox`, in one write. A failure is
/// logged: the rows are matched all the same, and the next call finds them
/// in the books and drops them.
fn leave(inbox: &mut BankInbox, leaving: &[String]) {
    if leaving.is_empty() {
        return;
    }
    let left = inbox.update(|contents| {
        for identifier in leaving {
            contents.waiting.remove(identifier);
        }
    });
    if let Err(error) = left {
        tracing::warn!(%error, matched = leaving.len(), "matched bank rows stay in the bank inbox for now");
    }
}

/// Match rows waiting in the bank inbox to entries in the books (018), each
/// on its own: a bank feed's rows first, then, for the rows that inbox
/// doesn't hold, a statement's.
///
/// The inbox is held for the whole call, and the books are read only once
/// it is, as booking does.
pub(super) async fn match_bank_transactions(
    context: &Context<'_>,
    items: Vec<MatchInput>,
) -> Result<Vec<BankBooking>> {
    too_many(items.len())?;
    let ledger = ledger(context)?;
    let rows = items.iter().map(|item| &item.transaction_identifier);
    let mut matches = none_waits(rows);
    if let Some(plaid) = context.data_opt::<Arc<crate::plaid::PlaidService>>() {
        let mut open = plaid.open_inbox().await.map_err(failed)?;
        super::bank_returns::put_back_into(plaid, ledger, &mut open.inbox).await;
        let connections = plaid.connections().await.map_err(failed)?;
        let mapped = mapped_accounts(&connections);
        let held = held_imports(ledger, plaid.suspense_account()).await;
        let mut leaving = Vec::new();
        for (place, item) in items.iter().enumerate() {
            let from = MatchedFrom {
                inbox: &mut open.inbox,
                mapped: &mapped,
                held: &held,
                leaving: &mut leaving,
            };
            matches[place] = match_one(context, ledger, from, item, BANK_LINK_PREFIX).await;
        }
        leave(&mut open.inbox, &leaving);
    }
    let asked = |answer: &BankBooking| answer.code.as_deref() == Some("NOT_IN_INBOX");
    if !matches.iter().any(asked) {
        return Ok(matches);
    }
    // The feed's rows are matched by now: a failure here must not hide them.
    let mut open = match open_statements(context).await {
        Ok(open) => open,
        Err(error) => {
            tracing::warn!(error = %error.message, "the statements' rows could not be opened to match from; a bank feed's rows were matched");
            return Ok(matches);
        }
    };
    let held = held_by_link(ledger, STATEMENT_LINK_PREFIX, "").await;
    let nothing_mapped = HashMap::new();
    let mut leaving = Vec::new();
    for (place, item) in items.iter().enumerate() {
        if !asked(&matches[place]) {
            continue;
        }
        let from = MatchedFrom {
            inbox: &mut open.inbox,
            mapped: &nothing_mapped,
            held: &held,
            leaving: &mut leaving,
        };
        matches[place] = match_one(context, ledger, from, item, STATEMENT_LINK_PREFIX).await;
    }
    leave(&mut open.inbox, &leaving);
    let matched = matches.iter().filter(|answer| answer.ok).count();
    // Counts only: no row's amount, payee or text reaches the log.
    tracing::info!(
        matched,
        not_matched = matches.len() - matched,
        "bank rows matched to entries in the books"
    );
    Ok(matches)
}

/// The current version of the entry `identifier` is a version of, if a line
/// of it holds the row `link` already: a match made before.
async fn matched_before(ledger: &SharedLedger, identifier: &str, link: &str) -> Option<String> {
    let service = ledger.read().await;
    let read_model = service.read_model();
    let current = read_model.current_version(identifier)?;
    let entry = &read_model.transaction(current)?.transaction;
    let mut lines = bank_lines(entry).into_iter();
    lines
        .any(|line| line.matched && line.link == link)
        .then(|| current.to_owned())
}

/// Match the row `item` names, from `from.inbox`, to its entry. `prefix`
/// begins the inbox's kind of link.
async fn match_one(
    context: &Context<'_>,
    ledger: &SharedLedger,
    from: MatchedFrom<'_>,
    item: &MatchInput,
    prefix: &str,
) -> BankBooking {
    let MatchedFrom {
        inbox,
        mapped,
        held,
        leaving,
    } = from;
    let identifier = item.transaction_identifier.as_str();
    let entry = item.entry_identifier.0.as_str();
    let link = format!("{prefix}{identifier}");
    let mut leave = |identifier: &str| {
        if !leaving.iter().any(|left| left == identifier) {
            leaving.push(identifier.to_owned());
        }
    };
    // In the books already, by an entry that isn't deleted: this very match,
    // sent again after a lost answer, or the row booked some other way.
    let in_books =
        held.get(&link).is_some_and(|held| !held.deleted) || inbox.booked_lately(identifier);
    let waiting = inbox.contents().waiting.get(identifier).cloned();
    if in_books || waiting.is_none() {
        if let Some(current) = matched_before(ledger, entry, &link).await {
            leave(identifier);
            return BankBooking::done(identifier, Some(TransactionIdentifier(current)));
        }
    }
    let Some(waiting) = waiting else {
        if inbox.contents().ignored.contains_key(identifier) {
            let message = "this transaction was ignored; restore it to match it";
            return BankBooking::refused(identifier, "BANK_TRANSACTION_IGNORED", message);
        }
        if in_books {
            let message = "this transaction is booked already";
            return BankBooking::refused(identifier, "ALREADY_BOOKED", message);
        }
        let message = "no such transaction waits in the bank inbox";
        return BankBooking::refused(identifier, "NOT_IN_INBOX", message);
    };
    if in_books {
        // Another entry has it: the row leaves the inbox, and nothing is
        // written.
        leave(identifier);
        let message = "this transaction is booked already";
        return BankBooking::refused(identifier, "ALREADY_BOOKED", message);
    }
    // A statement's row is of the ledger account it was uploaded for; a
    // bank feed's, of the one its bank account is mapped to now.
    let bank_account = (
        waiting.item_identifier.as_str(),
        waiting.account_identifier.as_str(),
    );
    let of_the_feed = mapped.get(&bank_account).copied();
    let Some(account) = waiting.ledger_account.as_deref().or(of_the_feed) else {
        let message = "its bank account is not mapped to a ledger account now (mapBankAccount)";
        return BankBooking::refused(identifier, "ACCOUNT_NOT_MAPPED", message);
    };
    let amount = LedgerAmount {
        number: waiting.amount,
        currency: waiting.currency.clone(),
    };
    let row = MatchedRow {
        link: &link,
        account,
        amount: &amount,
        date: waiting.date,
        description: waiting.description.as_deref(),
        payee: waiting.payee.as_deref(),
    };
    let made = super::corrections::change(context, None, None, |service, writer| {
        let mut outcomes = service.match_bank_rows_staged(&[(entry, row)], writer);
        let outcome = outcomes.remove(0)?;
        let written = outcome.written.clone();
        Ok((outcome.transaction_identifier, written))
    });
    match made.await {
        Ok(current) => {
            inbox.note_booked(identifier, (waiting.date, Some(waiting.amount)));
            leave(identifier);
            BankBooking::done(identifier, Some(TransactionIdentifier(current)))
        }
        Err(error) => BankBooking::failed(identifier, &error),
    }
}
