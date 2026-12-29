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

use async_graphql::{Context, InputObject, Result, SimpleObject};
use ledger::corrections::{bank_lines, BANK_LINK_PREFIX, STATEMENT_LINK_PREFIX};
use ledger::model::Amount as LedgerAmount;
use ledger::service::MatchedRow;

use super::bank_inbox::{mapped_accounts, none_waits, too_many, waiting_row, BankBooking};
use super::match_candidates::{Candidate, Narrowed};
use super::plaid::{failed, held_by_link, held_imports, ledger, refused, HeldImport};
use super::scalars::{DateScalar, TransactionIdentifier};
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
    /// The versions this call made, by the txid an item named: a later item
    /// naming the same one, a transfer's other row, is matched to the entry
    /// as it is by then (unit 3).
    made: &'a mut HashMap<String, String>,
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
    let mut made = HashMap::new();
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
                made: &mut made,
            };
            matches[place] = match_one(context, ledger, from, item, BANK_LINK_PREFIX).await;
        }
        leave(&mut open.inbox, &leaving);
    }
    // Counts only: no row's amount, payee or text reaches the log.
    let say = |matches: &[BankBooking]| {
        let matched = matches.iter().filter(|answer| answer.ok).count();
        let not_matched = matches.len() - matched;
        tracing::info!(
            matched,
            not_matched,
            "bank rows matched to entries in the books"
        );
    };
    let asked = |answer: &BankBooking| answer.code.as_deref() == Some("NOT_IN_INBOX");
    if !matches.iter().any(asked) {
        say(&matches);
        return Ok(matches);
    }
    // The feed's rows are matched by now: a failure here must not hide them.
    let mut open = match open_statements(context).await {
        Ok(open) => open,
        Err(error) => {
            tracing::warn!(error = %error.message, "the statements' rows could not be opened to match from; a bank feed's rows were matched");
            say(&matches);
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
            made: &mut made,
        };
        matches[place] = match_one(context, ledger, from, item, STATEMENT_LINK_PREFIX).await;
    }
    leave(&mut open.inbox, &leaving);
    say(&matches);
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
        made,
    } = from;
    let identifier = item.transaction_identifier.as_str();
    let named = item.entry_identifier.0.as_str();
    let entry = made.get(named).cloned();
    let entry = entry.as_deref().unwrap_or(named);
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
            // A call sent again: its later items are matched to this.
            made.insert(named.to_owned(), current.clone());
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
    let matching = super::corrections::change(context, None, None, |service, writer| {
        let mut outcomes = service.match_bank_rows_staged(&[(entry, row)], writer);
        let outcome = outcomes.remove(0)?;
        let written = outcome.written.clone();
        Ok((outcome.transaction_identifier, written))
    });
    match matching.await {
        Ok(current) => {
            inbox.note_booked(identifier, (waiting.date, Some(waiting.amount)));
            leave(identifier);
            made.insert(named.to_owned(), current.clone());
            BankBooking::done(identifier, Some(TransactionIdentifier(current)))
        }
        Err(error) => BankBooking::failed(identifier, &error),
    }
}

/// One match to take off: the entry, and the row matched to it.
#[derive(InputObject, Debug, Clone)]
pub struct UnmatchInput {
    /// The entry's current version.
    #[graphql(name = "txid")]
    pub entry_identifier: TransactionIdentifier,
    /// The row, by the id `bankInbox` gave it: the entry's line says it in
    /// its `bank-row` key, after `plaid-` or `bankfile-`.
    #[graphql(name = "transactionId")]
    pub transaction_identifier: String,
}

/// What became of one match of an `unmatchBankTransactions` (018 unit 2).
#[derive(SimpleObject, Debug, Clone)]
pub struct BankUnmatch {
    /// The txid sent.
    #[graphql(name = "txid")]
    pub entry_identifier: TransactionIdentifier,
    pub ok: bool,
    /// Why not: `NOT_MATCHED` (the row isn't matched to this entry: it
    /// isn't on it, or the entry was booked from it and is deleted
    /// instead), `BANK_NOT_CONNECTED` (a bank feed's row whose account no
    /// bank of this server maps now, so it couldn't go back), or the
    /// entry's own (`NO_SUCH_TRANSACTION`, `NOT_CURRENT`, `NOT_EDITABLE`,
    /// `PERIOD_CLOSED` with `closingDate`).
    pub code: Option<String>,
    pub message: Option<String>,
    /// The entry's version without the match. With `NOT_CURRENT`, the
    /// entry's version now, to send instead; null if it is deleted.
    #[graphql(name = "currentTxid")]
    pub current_entry_identifier: Option<TransactionIdentifier>,
    /// Where the row went: `IN_INBOX`, on this server, which has the row;
    /// `WAITING_FOR_BANK_SERVER`, when another server has it, which puts it
    /// back before its inbox is next used; `REMOVED_BY_BANK`, when the bank
    /// withdrew it since, and nothing goes back. As a delete says it: for a
    /// bank feed's row `IN_INBOX` is where it goes, at once unless the
    /// inbox is full, when it waits for room. Null where another entry in
    /// the books has the row (018 unit 5, which two servers apart can come
    /// to): it stays that entry's, and nothing goes back.
    pub bank_outcome: Option<super::corrections::BankOutcome>,
    /// With `PERIOD_CLOSED` (023), the date the books are closed through.
    pub closing_date: Option<super::scalars::DateScalar>,
}

impl BankUnmatch {
    fn refused(item: &UnmatchInput, code: &str, message: impl Into<String>) -> Self {
        Self {
            entry_identifier: item.entry_identifier.clone(),
            ok: false,
            code: Some(code.to_owned()),
            message: Some(message.into()),
            current_entry_identifier: None,
            bank_outcome: None,
            closing_date: None,
        }
    }
}

/// The matched line of the version `identifier` that is the row
/// `transaction`, a bank feed's or a statement's: its link, and the account
/// it is on.
async fn matched_line(
    ledger: &SharedLedger,
    identifier: &str,
    transaction: &str,
) -> Option<(String, String)> {
    let service = ledger.read().await;
    let entry = &service.read_model().transaction(identifier)?.transaction;
    let lines = bank_lines(entry);
    let line = lines.iter().find(|line| {
        let of = |prefix: &str| line.link.strip_prefix(prefix) == Some(transaction);
        line.matched && (of(BANK_LINK_PREFIX) || of(STATEMENT_LINK_PREFIX))
    })?;
    let account = entry.postings.get(line.place)?.account.clone();
    Some((line.link.to_owned(), account))
}

/// Take matches off entries (018 unit 2), each on its own, on any server of
/// the company: the entry is as it was before the match, and the row goes
/// back to the inbox of the server that has it. On this server, at once.
pub(super) async fn unmatch_bank_transactions(
    context: &Context<'_>,
    items: Vec<UnmatchInput>,
) -> Result<Vec<BankUnmatch>> {
    use super::corrections::BankOutcome;
    too_many(items.len())?;
    let ledger = ledger(context)?;
    let (plaid, banks) = super::corrections::mapped_bank_accounts(context).await?;
    let mut answers = Vec::with_capacity(items.len());
    // The rows that came off, by kind: a bank feed's, a statement's.
    let (mut of_the_feed, mut of_statements) = (Vec::new(), Vec::new());
    for (place, item) in items.iter().enumerate() {
        let entry = item.entry_identifier.0.as_str();
        let row = item.transaction_identifier.as_str();
        let line = matched_line(ledger, entry, row).await;
        // With no such line the books say why: no such entry, not matched.
        let (link, account) =
            line.unwrap_or_else(|| (format!("{BANK_LINK_PREFIX}{row}"), String::new()));
        let from_the_feed = link.starts_with(BANK_LINK_PREFIX);
        let mapped = banks
            .as_ref()
            .is_none_or(|banks| banks.contains_key(&account));
        if from_the_feed && !account.is_empty() && plaid.is_some() && !mapped {
            let message = "no bank of this server maps the row's bank account now, so it couldn't go back to the bank inbox: map the account again";
            answers.push(BankUnmatch::refused(item, "BANK_NOT_CONNECTED", message));
            continue;
        }
        let made = super::corrections::change(context, None, None, |service, writer| {
            let mut outcomes = service.unmatch_bank_rows_staged(&[(entry, &link)], writer);
            let outcome = outcomes.remove(0)?;
            let written = outcome.written.clone();
            Ok((outcome.transaction_identifier, written))
        });
        match made.await {
            Ok(current) => {
                // Another entry has the row too: it is that entry's, and
                // goes back nowhere.
                let elsewhere = ledger.read().await.read_model().has_link(&link);
                let rows = if from_the_feed {
                    &mut of_the_feed
                } else {
                    &mut of_statements
                };
                if !elsewhere {
                    rows.push((place, row.to_owned()));
                }
                let waits = (!elsewhere).then_some(BankOutcome::WaitingForBankServer);
                answers.push(BankUnmatch {
                    entry_identifier: item.entry_identifier.clone(),
                    ok: true,
                    code: None,
                    message: None,
                    current_entry_identifier: Some(TransactionIdentifier(current)),
                    bank_outcome: waits,
                    closing_date: None,
                });
            }
            Err(error) => {
                let failed = BankBooking::failed(row, &error);
                let code = failed.code.unwrap_or_else(|| "INTERNAL".to_owned());
                let message = failed.message.unwrap_or_default();
                // What to load instead, where the entry was changed since
                // (`NOT_CURRENT`), as a delete answers it.
                let current = error.extensions.as_ref();
                let current = current.and_then(|extension| extension.get("currentTxid"));
                let current = current.and_then(|current| match current {
                    async_graphql::Value::String(current) => Some(current.clone()),
                    _ => None,
                });
                answers.push(BankUnmatch {
                    current_entry_identifier: current.map(TransactionIdentifier),
                    closing_date: super::closing::closing_date_in(&error),
                    ..BankUnmatch::refused(item, &code, message)
                });
            }
        }
    }
    // Back on this server at once, where it has the rows.
    if let (Some(plaid), false) = (plaid, of_the_feed.is_empty()) {
        super::bank_returns::put_back_deleted_now(plaid, ledger).await;
        let withdrawn = plaid.bank_changes();
        for (place, row) in &of_the_feed {
            let gone = withdrawn.get(row);
            let gone = gone.is_some_and(|change| change.transaction.is_none());
            answers[*place].bank_outcome = Some(match (gone, banks.is_some()) {
                (true, _) => BankOutcome::RemovedByBank,
                (false, true) => BankOutcome::InInbox,
                (false, false) => BankOutcome::WaitingForBankServer,
            });
        }
    }
    if !of_statements.is_empty() {
        // Opening the statements' rows puts back what is to go back.
        match open_statements(context).await {
            Ok(open) => {
                for (place, row) in &of_statements {
                    if open.inbox.contents().holds(row) {
                        answers[*place].bank_outcome = Some(BankOutcome::InInbox);
                    }
                }
            }
            Err(error) => {
                tracing::warn!(error = %error.message, "the statements' rows could not be read after a match was taken off");
            }
        }
    }
    let unmatched = answers.iter().filter(|answer| answer.ok).count();
    let not_unmatched = answers.len() - unmatched;
    tracing::info!(
        unmatched,
        not_unmatched,
        "matches taken off entries in the books"
    );
    Ok(answers)
}

/// An entry a row of the bank inbox can be matched to (018 unit 4): what a
/// person needs to tell it is the row's payment. Its other fields are
/// `transaction(txid:)`'s.
#[derive(SimpleObject, Debug, Clone)]
pub struct MatchCandidate {
    /// The entry's current version: what `matchBankTransactions` takes with
    /// the row.
    #[graphql(name = "txid")]
    pub entry_identifier: TransactionIdentifier,
    pub date: DateScalar,
    pub payee: Option<String>,
    pub narration: Option<String>,
    /// Its lines, as `Transaction.postings` gives them.
    pub postings: Vec<super::types::Posting>,
    /// Which of `postings` the row would be, counted from 0: the first on
    /// the row's ledger account, of its amount and currency, that no bank
    /// row is on yet. The others are the entry's other side.
    pub line: usize,
    /// The entry's own keys, as `Transaction.metadata` gives them (018 unit
    /// 6): a client's `ui-` keys among them, by which it says what kind of
    /// entry this is and its number.
    pub metadata: Vec<super::types::MetadataEntry>,
}

/// `candidates` as the API shows them, with their lines if `with_postings`.
/// One the books no longer have is left out.
pub(super) fn shown(
    read_model: &ledger::read_model::ReadModel,
    candidates: &[Candidate],
    with_postings: bool,
) -> Vec<MatchCandidate> {
    let shown = candidates.iter().filter_map(|candidate| {
        let entry = &read_model.transaction(&candidate.identifier)?.transaction;
        let postings = if with_postings {
            super::query::postings_to_graphql(
                entry,
                &read_model.cleared_lines(&candidate.identifier),
            )
        } else {
            Vec::new()
        };
        Some(MatchCandidate {
            entry_identifier: TransactionIdentifier(candidate.identifier.clone()),
            date: DateScalar(entry.date),
            payee: entry.payee.clone(),
            narration: entry.narration.clone(),
            postings,
            line: candidate.place,
            metadata: super::query::shown_metadata(&entry.metadata),
        })
    });
    shown.collect()
}

/// A page of the entries a row could be matched to (018 unit 4).
#[derive(SimpleObject, Debug, Clone)]
pub struct BankMatchCandidates {
    /// How many entries the row could be matched to, of those asked for.
    pub total: usize,
    /// The nearest to the row's date first.
    pub candidates: Vec<MatchCandidate>,
}

/// The most entries one `bankMatchCandidates` returns.
const MAXIMUM_CANDIDATES: usize = 1000;

/// The entries the row `identifier` could be matched to that `narrowed`
/// keeps, `page.0` of them from `page.1` (018 unit 4). The row is a bank
/// feed's, or else a statement's.
pub(super) async fn bank_match_candidates(
    context: &Context<'_>,
    identifier: &str,
    narrowed: &Narrowed<'_>,
    page: (usize, usize),
) -> Result<BankMatchCandidates> {
    let ledger = ledger(context)?;
    let mut row = None;
    if let Some(plaid) = context.data_opt::<Arc<crate::plaid::PlaidService>>() {
        let mut open = plaid.open_inbox().await.map_err(failed)?;
        super::bank_returns::put_back_into(plaid, ledger, &mut open.inbox).await;
        if let Some(waiting) = open.inbox.contents().waiting.get(identifier) {
            let connections = plaid.connections().await.map_err(failed)?;
            let mapped = mapped_accounts(&connections);
            let bank_account = (
                waiting.item_identifier.as_str(),
                waiting.account_identifier.as_str(),
            );
            let Some(account) = mapped.get(&bank_account) else {
                let message =
                    "its bank account is not mapped to a ledger account now (mapBankAccount)";
                return Err(refused("ACCOUNT_NOT_MAPPED", message.to_owned()));
            };
            row = Some(waiting_row(waiting, account, false));
        }
    }
    if row.is_none() {
        let open = open_statements(context).await?;
        let waiting = open.inbox.contents().waiting.get(identifier);
        row = waiting.and_then(|waiting| {
            let account = waiting.ledger_account.as_deref()?;
            Some(waiting_row(waiting, account, true))
        });
    }
    let Some(row) = row else {
        let message = "no such transaction waits in the bank inbox";
        return Err(refused("NOT_IN_INBOX", message.to_owned()));
    };
    let with_postings = context.look_ahead().field("candidates").field("postings");
    let service = ledger.read().await;
    let read_model = service.read_model();
    let found = super::match_candidates::candidates(read_model, &row, narrowed);
    let total = found.len();
    let (first, offset) = page;
    let found = found.into_iter().skip(offset);
    let found: Vec<Candidate> = found.take(first.min(MAXIMUM_CANDIDATES)).collect();
    Ok(BankMatchCandidates {
        total,
        candidates: shown(read_model, &found, with_postings.exists()),
    })
}
