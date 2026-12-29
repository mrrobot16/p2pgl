//! The bank-feed inbox over GraphQL (build-log 008): `fetchBankTransactions`
//! puts a bank's new posted transactions in the ledger's inbox without writing
//! anything to the books; `bankInbox` lists what waits there for a bookkeeper
//! (a write key). Booking from it is a separate step, by a person.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use async_graphql::{Context, InputObject, Result, SimpleObject};
use ledger::model::Metadata;
use ledger::model::{Amount as LedgerAmount, Flag};
use ledger::service::{EntryMetadata, PostingInput, TransactionInput};
use ledger::validate::ValidationError;

use super::plaid::{
    client_user_identifier, failed, held_imports, import_link, ledger, refused, service,
    BankSynchronizeNote, HeldImport,
};
use super::possible_duplicates::Waiting;
use super::scalars::{DateScalar, DecimalScalar, TransactionIdentifier};
use super::statements::{open_statements, store_failed, InboxSource};
use super::types::Amount;
use super::SharedLedger;
use crate::account_metadata::Clearing;
use crate::bank_inbox::{IgnoredTransaction, InboxContents, InboxTransaction};

/// What one `fetchBankTransactions` did.
#[derive(SimpleObject, Debug, Clone, Default)]
pub struct BankFetch {
    /// Transactions put in the inbox.
    pub added: usize,
    /// Transactions waiting in the inbox that Plaid changed since: updated
    /// there.
    pub updated: usize,
    /// Transactions waiting in the inbox that Plaid removed: dropped there.
    pub dropped: usize,
    /// Transactions the books hold already (booked, or imported by
    /// `syncBank`): skipped.
    pub already_booked: usize,
    /// Transactions the inbox holds already, waiting or ignored: skipped.
    pub already_in_inbox: usize,
    /// Pending transactions, skipped: fetched once the bank posts them.
    pub skipped_pending: usize,
    /// Transactions of accounts not mapped to a ledger account: fetched once
    /// `mapBankAccount` maps them.
    pub skipped_unmapped: usize,
    /// Transactions dated before their account's `importFrom`: skipped.
    pub skipped_before_start: usize,
    /// What the accountant should look at: a booked transaction Plaid changed
    /// or removed since, one without a currency or amount, one this node could
    /// not read.
    pub needs_review: Vec<BankSynchronizeNote>,
    /// Why the fetch stopped before the end, when it stopped once a page was
    /// stored: what it did is kept, and the next fetch goes on from there.
    pub stopped_by: Option<String>,
}

/// A bank transaction waiting to be booked.
#[derive(SimpleObject, Debug, Clone)]
pub struct InboxEntry {
    /// Its id, which booking and ignoring take: Plaid's for a bank feed's
    /// row, the node's own for a statement's.
    #[graphql(name = "transactionId")]
    pub transaction_identifier: String,
    /// Where it came from (017 unit 5a): a bank connected through Plaid, or
    /// a statement a person uploaded.
    pub source: InboxSource,
    /// `FILE`: the upload it came with, `statementUploads { id }`.
    #[graphql(name = "uploadId")]
    pub upload_identifier: Option<String>,
    /// What it looks like that the company already has (017 unit 5c), for a
    /// row waiting in `bankInbox`; null: nothing, and for a row among the
    /// ignored. Worked out when the inbox is read, only for a request that
    /// asks.
    pub possible_duplicate: Option<PossibleDuplicate>,
    /// The entries in the books it may be (018 unit 4), for a row waiting
    /// in `bankInbox`: up to three that `matchBankTransactions` would take
    /// with it, each with a line on the row's ledger account, of its amount
    /// and currency, that no bank row is on yet, dated within ten days of
    /// the row, the nearest first. Never a voided entry. None for a row at
    /// zero, one whose bank account isn't mapped, and a row among the
    /// ignored. An entry `possibleDuplicate` names may be among them: typed
    /// by hand, it is both. Worked out when the inbox is read, only for a
    /// request that asks.
    pub suggested_matches: Vec<super::bank_matching::MatchCandidate>,
    /// The bank it is from: `connectedBanks { itemId }`. Null for a row
    /// that came from no bank connection (017 unit 4).
    #[graphql(name = "itemId")]
    pub item_identifier: Option<String>,
    pub institution_name: Option<String>,
    /// The bank account it is from: Plaid's id, its name and last digits.
    /// Null as `itemId` is.
    #[graphql(name = "accountId")]
    pub account_identifier: Option<String>,
    pub account_name: Option<String>,
    pub account_mask: Option<String>,
    /// The ledger account the bank account is mapped to now: the side of the
    /// entry booking writes for the bank. Null once unmapped. A statement's
    /// row always has the one it was uploaded for.
    pub ledger_account: Option<String>,
    pub date: DateScalar,
    /// As the bank account's posting carries it: money out is negative.
    pub amount: Amount,
    /// Plaid's merchant name, when it has one.
    pub payee: Option<String>,
    /// The bank's description.
    pub description: Option<String>,
    /// Plaid's category (`FOOD_AND_DRINK`, …): a hint only.
    pub category: Option<String>,
    /// When it was fetched (RFC 3339, UTC).
    pub fetched_at: String,
}

/// What a row waiting in the bank inbox looks like (017 unit 5c): the same
/// ledger account, date and amount. It may be the same payment; a person
/// decides, and nothing is done to the row. A sure duplicate never reaches
/// the inbox. Since 021 a statement's row is also marked with a row of
/// another upload of its account, alike, and with the row whose `bankId`
/// it has while it says another date or amount.
#[derive(SimpleObject, Debug, Clone, PartialEq, Eq)]
pub struct PossibleDuplicate {
    /// An entry in the books with a line on the row's ledger account, of
    /// its amount, on its date (for a line a row was matched to, the
    /// bank's own date for that row, `bank-date`, since 021): entered by
    /// hand, brought by an import,
    /// booked from the other kind of row (a bank feed's for a statement's
    /// row, a statement's for a bank feed's), or a transfer booked from
    /// the other account's row. Not where that line is the bank's line of
    /// an entry booked from a row of its own kind: those are as many
    /// payments on the account. An entry booked from a statement's row
    /// this server's statements don't have is named (017 unit 6): another
    /// server of the company booked it, perhaps from the statement
    /// uploaded here too, or this server no longer has the row. For a
    /// statement's row (021), also an entry booked from, or matched to, a
    /// statement's row of another upload: the same payment sent in two
    /// files. Rows of one upload alike stay as many payments. And where
    /// nothing is alike, entry or row, the entry booked from the row whose
    /// `bankId` this row has while it says another date or amount.
    #[graphql(name = "txid")]
    pub entry_identifier: Option<TransactionIdentifier>,
    /// Another row waiting, alike: its `transactionId`. Of the other kind
    /// (a bank feed's for a statement's row, a statement's for a bank
    /// feed's); or, for a statement's row (021), a statement's row too, of
    /// another upload of the account; that row is marked too. Rows with an
    /// upload in common are never marked as alike. Where nothing is alike,
    /// entry or row: the row, still waiting, whose `bankId` this row has
    /// while it says another date or amount, which may be of this row's
    /// own upload. A
    /// row of zero is never marked.
    #[graphql(name = "transactionId")]
    pub transaction_identifier: Option<String>,
}

/// A page of the inbox.
#[derive(SimpleObject, Debug, Clone)]
pub struct BankInboxPage {
    /// How many transactions wait (of this bank and account, when asked
    /// for; with `suggested`, of those with a suggested match).
    pub total: usize,
    /// Oldest first, then by Plaid's id.
    pub transactions: Vec<InboxEntry>,
    /// How many wait in each bank account (011 unit 2d): of bank `itemId`
    /// when one was asked for, of every bank otherwise, whatever `accountId`
    /// and `ledgerAccount`. An account with none waiting is not listed. By
    /// `itemId`, then `accountId`.
    pub waiting_by_account: Vec<InboxAccountCount>,
    /// How many entries in the books the bank changed or withdrew since they
    /// were booked (014 unit 4c), of every bank: `journalPage(bankChanged:
    /// true)`'s total. Counted only when asked for.
    pub bank_changed: usize,
}

/// How many transactions wait in one bank account (011 unit 2d).
#[derive(SimpleObject, Debug, Clone)]
pub struct InboxAccountCount {
    /// The bank: `connectedBanks { itemId }`. Null as `InboxEntry.itemId`
    /// is.
    #[graphql(name = "itemId")]
    pub item_identifier: Option<String>,
    /// The bank account: `connectedBanks { accounts { accountId } }`, as
    /// `InboxEntry.accountId`.
    #[graphql(name = "accountId")]
    pub account_identifier: Option<String>,
    /// The ledger account it is mapped to now (017 unit 4): what
    /// `bankInbox(ledgerAccount:)` takes. Null: not mapped.
    pub ledger_account: Option<String>,
    /// How many of its transactions wait; at least 1.
    pub waiting: usize,
}

/// The ledger account each bank account of `connections` is mapped to now,
/// by bank and bank account.
pub(super) fn mapped_accounts(
    connections: &[crate::plaid::BankConnection],
) -> HashMap<(&str, &str), &str> {
    let mut mapped = HashMap::new();
    for bank in connections {
        for account in &bank.accounts {
            if let Some(ledger_account) = &account.ledger_account {
                let bank_account = (
                    bank.item_identifier.as_str(),
                    account.account_identifier.as_str(),
                );
                mapped.insert(bank_account, ledger_account.as_str());
            }
        }
    }
    mapped
}

/// The most transactions one `bankInbox` returns.
const MAXIMUM_PAGE: usize = 1000;

/// Note `transaction_id` for review, once, and log it.
fn note(
    notes: &mut Vec<BankSynchronizeNote>,
    item_identifier: &str,
    transaction_identifier: Option<&str>,
    reason: &str,
) {
    let note = BankSynchronizeNote {
        transaction_identifier: transaction_identifier.map(str::to_owned),
        reason: reason.to_owned(),
    };
    if notes.iter().any(|other| {
        other.transaction_identifier == note.transaction_identifier && other.reason == note.reason
    }) {
        return;
    }
    tracing::warn!(item_id = %item_identifier, transaction_id = note.transaction_identifier.as_deref().unwrap_or("-"), reason = %note.reason, "a bank transaction for review");
    notes.push(note);
}

/// What the books have of each transaction `page` sends or removes, deleted
/// or not (014 unit 4b): what
/// [`crate::bank_inbox::InboxContents::note_bank_changes`] compares with. One
/// booked since `held` was read is as booked; a deleted entry's is its
/// version deleted, which is what goes back. `inbox` is held: the books are
/// read after it, as a reconcile does.
pub(super) async fn booked_on_page(
    ledger: &SharedLedger,
    suspense: &str,
    held: &HashMap<String, HeldImport>,
    inbox: &crate::bank_inbox::BankInbox,
    page: &crate::plaid::Page,
) -> HashMap<String, crate::bank_inbox::BookedAs> {
    let sent = page.added.iter().chain(&page.modified);
    let sent = sent.map(|transaction| transaction.transaction_identifier.as_str());
    let mut booked = HashMap::new();
    let mut deleted = Vec::new();
    for identifier in sent.chain(page.removed.iter().map(String::as_str)) {
        if let Some(lately) = inbox.booked_as(identifier) {
            booked.insert(identifier.to_owned(), lately);
        } else if let Some(entry) = held.get(&import_link(identifier)) {
            booked.insert(identifier.to_owned(), (entry.date, entry.amount));
            if entry.deleted {
                deleted.push((identifier, entry.version.as_str()));
            }
        }
    }
    if !deleted.is_empty() {
        let ledger = ledger.read().await;
        let read_model = ledger.read_model();
        for (identifier, version) in deleted {
            let Some(entry) = read_model.deleted_entry(version) else {
                continue;
            };
            let transaction = &entry.version.transaction;
            // A row matched to the entry (018) is the bank's by its own
            // line, with the bank's date for it.
            let link = import_link(identifier);
            let lines = ledger::corrections::bank_lines(transaction);
            let line = lines.iter().find(|line| line.matched && line.link == link);
            let row = line.and_then(|line| ledger::corrections::bank_row(transaction, line));
            let as_booked = match row {
                Some(row) => (row.date, row.amount.map(|amount| amount.number)),
                None => {
                    let amount = super::plaid::bank_amount(transaction, suspense);
                    (transaction.date, amount)
                }
            };
            booked.insert(identifier.to_owned(), as_booked);
        }
    }
    booked
}

/// Fetch what Plaid has for bank `item_id` since the last fetch — by either
/// `fetchBankTransactions` or `syncBank`: they share the bank's place at
/// Plaid, and one runs at a time (`SYNC_IN_PROGRESS`) — into the inbox.
/// Nothing is written to the books. Page by page: a page's place at Plaid is
/// stored only once the inbox holding it is on disk, so a fetch cut short
/// goes on from there and fetches nothing twice.
pub(super) async fn fetch_bank_transactions(
    context: &Context<'_>,
    item_identifier: String,
) -> Result<BankFetch> {
    let plaid = service(context)?;
    let ledger = ledger(context)?;
    let Some(_syncing) = plaid.begin_synchronize(&item_identifier) else {
        return Err(refused(
            "SYNC_IN_PROGRESS",
            format!("bank {item_identifier} is being fetched or synced already; try again once that ends"),
        ));
    };
    let mut session = plaid.begin_fetch(&item_identifier).await.map_err(failed)?;
    // A mapped account's transactions from its `importFrom` on.
    let mapped: HashMap<String, chrono::NaiveDate> = session
        .connection
        .accounts
        .iter()
        .filter(|account| account.ledger_account.is_some())
        .map(|account| {
            (
                account.account_identifier.clone(),
                account.import_from.unwrap_or(chrono::NaiveDate::MIN),
            )
        })
        .collect();
    let held = held_imports(ledger, plaid.suspense_account()).await;
    let mut fetch = BankFetch::default();
    let mut stored_a_page = false;
    let mut finished = false;
    loop {
        let page = match plaid.next_page(&mut session).await {
            Ok(Some(page)) => page,
            Ok(None) => {
                finished = true;
                break;
            }
            Err(error) => {
                if let Some(code) = error.plaid_code() {
                    plaid.note_health(&item_identifier, Some(code)).await;
                }
                return stopped(fetch, &item_identifier, stored_a_page, failed(error));
            }
        };
        fetch.skipped_pending += page.pending;
        for (identifier, reason) in &page.unreadable {
            note(
                &mut fetch.needs_review,
                &item_identifier,
                identifier.as_deref(),
                reason,
            );
        }
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let changed = {
            let mut open = match plaid.open_inbox().await {
                Ok(open) => open,
                Err(error) => {
                    return stopped(fetch, &item_identifier, stored_a_page, failed(error))
                }
            };
            let inbox = &mut open.inbox;
            let suspense = plaid.suspense_account();
            let booked = booked_on_page(ledger, suspense, &held, inbox, &page).await;
            let mut counts = fetch.clone();
            let booked_lately: std::collections::HashSet<String> = page
                .added
                .iter()
                .map(|transaction| transaction.transaction_identifier.as_str())
                .chain(page.changed.iter().map(String::as_str))
                .filter(|identifier| inbox.booked_lately(identifier))
                .map(str::to_owned)
                .collect();
            let written = inbox.update(|contents| {
                // What the bank did to what the books hold (014 unit 4b),
                // shown on its entry until a person deletes it.
                contents.note_bank_changes(
                    &item_identifier,
                    page.added.iter().chain(&page.modified),
                    &page.removed,
                    |identifier| booked.get(identifier).copied(),
                    &now,
                );
                // Then, Plaid's changes to what already waits — sent again or
                // modified, as it is now; removed, dropped — so what follows
                // only adds what is new.
                let (updated, dropped) = contents
                    .take_plaid_changes(page.added.iter().chain(&page.modified), &page.removed);
                counts.updated += updated;
                counts.dropped += dropped;
                for transaction in &page.added {
                    let identifier = transaction.transaction_identifier.as_str();
                    let Some(start) = mapped.get(&transaction.account_identifier) else {
                        counts.skipped_unmapped += 1;
                        continue;
                    };
                    if transaction.date < *start {
                        counts.skipped_before_start += 1;
                        continue;
                    }
                    if let Some(entry) = held.get(&import_link(identifier)) {
                        counts.already_booked += 1;
                        // Sent again with another date or amount (a restart of
                        // Plaid's pages, or Plaid revising it): the books keep
                        // what was booked, the accountant is told.
                        if entry.date != transaction.date
                            || entry
                                .amount
                                .is_some_and(|amount| amount != -transaction.amount)
                        {
                            note(
                                &mut counts.needs_review,
                                &item_identifier,
                                Some(identifier),
                                "changed at Plaid after it was booked (another date or amount)",
                            );
                        }
                        continue;
                    }
                    if booked_lately.contains(identifier) {
                        counts.already_booked += 1;
                        continue;
                    }
                    if contents.holds(identifier) {
                        counts.already_in_inbox += 1;
                        continue;
                    }
                    let Some(currency) = &transaction.currency else {
                        note(
                            &mut counts.needs_review,
                            &item_identifier,
                            Some(identifier),
                            "no currency from Plaid: not fetched",
                        );
                        continue;
                    };
                    if transaction.amount.is_zero() {
                        note(
                            &mut counts.needs_review,
                            &item_identifier,
                            Some(identifier),
                            "a zero amount: nothing to book",
                        );
                        continue;
                    }
                    contents.waiting.insert(
                        identifier.to_owned(),
                        InboxTransaction {
                            transaction_identifier: identifier.to_owned(),
                            item_identifier: item_identifier.clone(),
                            account_identifier: transaction.account_identifier.clone(),
                            date: transaction.date,
                            amount: -transaction.amount,
                            currency: currency.clone(),
                            payee: transaction.merchant_name.clone(),
                            description: transaction.name.clone(),
                            category: transaction.category.clone(),
                            fetched_at: now.clone(),
                            ledger_account: None,
                            upload: None,
                        },
                    );
                    counts.added += 1;
                }
                // Plaid's changes to what is booked are only reported (the
                // books are never changed by the node).
                for identifier in &page.changed {
                    if held.contains_key(&import_link(identifier))
                        || booked_lately.contains(identifier)
                    {
                        note(
                            &mut counts.needs_review,
                            &item_identifier,
                            Some(identifier),
                            "changed or removed at Plaid after it was booked",
                        );
                    }
                }
                counts
            });
            written
        };
        match changed {
            Ok(counts) => fetch = counts,
            Err(error) => {
                return stopped(fetch, &item_identifier, stored_a_page, failed(error.into()))
            }
        }
        match plaid.commit_page(&mut session, &page).await {
            Ok(true) => stored_a_page = true,
            Ok(false) => break,
            Err(error) => return stopped(fetch, &item_identifier, stored_a_page, failed(error)),
        }
    }
    if finished {
        plaid.note_health(&item_identifier, None).await;
    }
    tracing::info!(
        item_id = %item_identifier,
        added = fetch.added,
        updated = fetch.updated,
        dropped = fetch.dropped,
        already_booked = fetch.already_booked,
        already_in_inbox = fetch.already_in_inbox,
        needs_review = fetch.needs_review.len(),
        "bank transactions fetched into the inbox"
    );
    Ok(fetch)
}

/// A fetch that cannot go on: an error while nothing is stored (the next
/// fetch does it all again), or — once a page is stored — what it did, with
/// `stoppedBy`.
fn stopped(
    mut fetch: BankFetch,
    item_identifier: &str,
    stored_a_page: bool,
    error: async_graphql::Error,
) -> Result<BankFetch> {
    tracing::warn!(item_id = %item_identifier, error = %error.message, "a bank fetch stopped; the pages stored are kept, the next fetch goes on from there");
    if !stored_a_page {
        return Err(error);
    }
    fetch.stopped_by = Some(error.message);
    Ok(fetch)
}

/// The transactions waiting in the inbox — of bank `item_id`, or of every
/// bank, and of bank account `account_id` when given (011 unit 2d) — oldest
/// first, `first` of them (at most [`MAXIMUM_PAGE`]) from `offset`; and how
/// many wait in each account of the bank (or of every bank), whatever
/// `account_id`, from the same read of the inbox. With `suggested` (018
/// unit 4), only the rows that have a suggested match.
pub(super) async fn bank_inbox(
    context: &Context<'_>,
    asked: InboxAsked,
    first: usize,
    offset: usize,
) -> Result<BankInboxPage> {
    let InboxAsked {
        item_identifier,
        account_identifier,
        ledger_account,
        source,
        suggested,
    } = asked;
    // A server without the company's bank connections has no bank feed's
    // row (017 unit 4): none of them, not a refusal.
    let plaid = context.data_opt::<Arc<crate::plaid::PlaidService>>();
    let connections = match plaid {
        Some(plaid) => plaid.connections().await.map_err(failed)?,
        None => Vec::new(),
    };
    let mapped = mapped_accounts(&connections);
    // 017 unit 5c: what each row looks like is worked out only for a
    // request that asks, from every row waiting, whatever was asked for.
    let selected = context.look_ahead();
    let with_duplicates = selected
        .field("transactions")
        .field("possibleDuplicate")
        .exists();
    // 018 unit 4: so are the entries each row could be matched to; with
    // `suggested`, for every row asked for, not the page's alone.
    let matches = selected.field("transactions").field("suggestedMatches");
    let with_matches = matches.exists();
    let with_rows = with_duplicates || with_matches || suggested;
    let mut known: Vec<Waiting> = Vec::new();
    let mut remembered: HashMap<String, Vec<String>> = HashMap::new();
    let feed = if let Some(plaid) = plaid {
        let mut open = plaid.open_inbox().await.map_err(failed)?;
        super::bank_returns::put_back_into(plaid, ledger(context)?, &mut open.inbox).await;
        if with_rows {
            for row in open.inbox.contents().waiting.values() {
                let bank_account = (
                    row.item_identifier.as_str(),
                    row.account_identifier.as_str(),
                );
                if let Some(of) = mapped.get(&bank_account) {
                    known.push(waiting_row(row, of, false));
                }
            }
        }
        let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        let mut waiting: Vec<InboxTransaction> = Vec::new();
        for transaction in open
            .inbox
            .contents()
            .waiting
            .values()
            .filter(|transaction| {
                item_identifier
                    .as_ref()
                    .is_none_or(|item| &transaction.item_identifier == item)
            })
        {
            let bank_account = (
                transaction.item_identifier.as_str(),
                transaction.account_identifier.as_str(),
            );
            *counts.entry(bank_account).or_default() += 1;
            let of_the_account = account_identifier
                .as_ref()
                .is_none_or(|account| &transaction.account_identifier == account);
            let of_the_ledger_account = ledger_account
                .as_ref()
                .is_none_or(|wanted| mapped.get(&bank_account) == Some(&wanted.as_str()));
            let of_the_source = source != Some(InboxSource::File);
            if of_the_account && of_the_ledger_account && of_the_source {
                waiting.push(transaction.clone());
            }
        }
        let waiting_by_account: Vec<InboxAccountCount> = counts
            .into_iter()
            .map(|((item, account), count)| InboxAccountCount {
                item_identifier: Some(item.to_owned()),
                account_identifier: Some(account.to_owned()),
                ledger_account: mapped.get(&(item, account)).map(|name| (*name).to_owned()),
                waiting: count,
            })
            .collect();
        (waiting, waiting_by_account)
    } else {
        (Vec::new(), Vec::new())
    };
    let (mut waiting, mut waiting_by_account) = feed;
    // A statement's rows (017 unit 5a), which any server may have. Each is
    // of a ledger account, so none is of a bank or of a bank's account.
    let listed = item_identifier.is_none();
    // Asked for one bank's rows, the statements' are only looked at for
    // what they are alike: if they can't be opened, the bank's page stands.
    let statements = if listed || with_duplicates {
        match open_statements(context).await {
            Ok(open) => Some(open),
            Err(error) if listed => return Err(error),
            Err(error) => {
                tracing::warn!(error = %error.message, "the statements' rows could not be opened to compare a bank's rows with");
                None
            }
        }
    } else {
        None
    };
    if let Some(open) = statements {
        // Only a statement's row is compared with these, and the page
        // holds one only where the statements' rows are listed.
        let on_the_page = listed && account_identifier.is_none();
        if with_duplicates && on_the_page && source != Some(InboxSource::Feed) {
            let rows = open.inbox.contents().statement_rows.iter();
            remembered = rows
                .map(|row| (row.identifier.clone(), row.uploads.clone()))
                .collect();
        }
        // Each row as the statements remember it: its uploads, and the row
        // it met (021).
        let records = open.inbox.contents().statement_rows.iter();
        let records: HashMap<&str, &crate::bank_inbox::StatementRowRecord> = records
            .filter(|_| with_rows)
            .map(|record| (record.identifier.as_str(), record))
            .collect();
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for row in open.inbox.contents().waiting.values() {
            let Some(of) = row.ledger_account.as_deref() else {
                continue;
            };
            if with_rows {
                let mut waiting = waiting_row(row, of, true);
                let identifier = &row.transaction_identifier;
                if let Some(record) = records.get(identifier.as_str()) {
                    waiting.uploads.clone_from(&record.uploads);
                    waiting.met.clone_from(&record.met);
                }
                known.push(waiting);
            }
            if !listed {
                continue;
            }
            *counts.entry(of).or_default() += 1;
            let wanted = ledger_account.as_deref().is_none_or(|wanted| wanted == of);
            let of_the_source = source != Some(InboxSource::Feed);
            if account_identifier.is_none() && wanted && of_the_source {
                waiting.push(row.clone());
            }
        }
        let counts = counts.into_iter().map(|(of, count)| InboxAccountCount {
            item_identifier: None,
            account_identifier: None,
            ledger_account: Some(of.to_owned()),
            waiting: count,
        });
        waiting_by_account.extend(counts);
    }
    waiting.sort_by(|first, second| {
        (first.date, &first.transaction_identifier)
            .cmp(&(second.date, &second.transaction_identifier))
    });
    let bank_changed = if context.look_ahead().field("bankChanged").exists() {
        let links = super::query::bank_changed_links(context);
        if links.is_empty() {
            0
        } else {
            let filter = ledger::read_model::JournalFilter {
                any_link: Some(&links),
                ..ledger::read_model::JournalFilter::default()
            };
            let service = ledger(context)?.read().await;
            service
                .read_model()
                .journal_page(&filter, false, 0, 0)
                .total
        }
    } else {
        0
    };
    // 018 unit 4: the entries each row could be matched to, from one state
    // of the books: what `suggested` keeps and what is shown are the same
    // read, so no entry changed in between is shown as it was.
    let held = if suggested || with_matches {
        Some(ledger(context)?.read().await)
    } else {
        None
    };
    let books = held.as_ref().map(|service| service.read_model());
    // Only the rows with a suggested match, of every row asked for.
    let mut suggestions = HashMap::new();
    if let (Some(read_model), true) = (books, suggested) {
        let rows = rows_of(&known, waiting.iter());
        suggestions = super::match_candidates::suggested(read_model, &rows);
        waiting.retain(|row| suggestions.contains_key(&row.transaction_identifier));
    }
    let total = waiting.len();
    let page = waiting.into_iter().skip(offset);
    let page: Vec<InboxTransaction> = page.take(first.min(MAXIMUM_PAGE)).collect();
    let mut suggested_matches = HashMap::new();
    if let (Some(read_model), true) = (books, with_matches) {
        if !suggested {
            let rows = rows_of(&known, page.iter());
            suggestions = super::match_candidates::suggested(read_model, &rows);
        }
        // An entry's lines are the bulk of it: only when selected.
        let with_postings = matches.field("postings").exists();
        for row in &page {
            let identifier = &row.transaction_identifier;
            if let Some(found) = suggestions.remove(identifier) {
                let shown = super::bank_matching::shown(read_model, &found, with_postings);
                suggested_matches.insert(identifier.clone(), shown);
            }
        }
    }
    // Let go before the books are read again below: a writer waiting between
    // two reads of one request would stop both.
    drop(held);
    let mut looks = if with_duplicates {
        let on_page: std::collections::HashSet<&str> = page
            .iter()
            .map(|row| row.transaction_identifier.as_str())
            .collect();
        let rows = known.iter();
        let rows = rows.filter(|row| on_page.contains(row.identifier.as_str()));
        let rows: Vec<Waiting> = rows.cloned().collect();
        let service = ledger(context)?.read().await;
        super::possible_duplicates::looks_like(service.read_model(), &rows, &known, &remembered)
    } else {
        HashMap::new()
    };
    let transactions = page.into_iter().map(|transaction| {
        let mut entry = inbox_entry(&connections, transaction);
        let looks = looks.remove(&entry.transaction_identifier);
        entry.possible_duplicate = looks.map(|looks| PossibleDuplicate {
            entry_identifier: looks.entry.map(TransactionIdentifier),
            transaction_identifier: looks.row,
        });
        let matches = suggested_matches.remove(&entry.transaction_identifier);
        entry.suggested_matches = matches.unwrap_or_default();
        entry
    });
    let transactions = transactions.collect();
    Ok(BankInboxPage {
        total,
        transactions,
        waiting_by_account,
        bank_changed,
    })
}

/// What narrows a `bankInbox`.
#[derive(Debug, Clone, Default)]
pub(super) struct InboxAsked {
    pub item_identifier: Option<String>,
    pub account_identifier: Option<String>,
    pub ledger_account: Option<String>,
    pub source: Option<InboxSource>,
    /// Only the rows with a suggested match (018 unit 4).
    pub suggested: bool,
}

/// Those of `known` that are among `rows`: a row of no ledger account is
/// not among `known`, and is compared with nothing.
fn rows_of<'a>(
    known: &[Waiting],
    rows: impl Iterator<Item = &'a InboxTransaction>,
) -> Vec<Waiting> {
    let rows: std::collections::HashSet<&str> = rows
        .map(|row| row.transaction_identifier.as_str())
        .collect();
    let known = known.iter();
    let known = known.filter(|row| rows.contains(row.identifier.as_str()));
    known.cloned().collect()
}

/// `row`, of `ledger_account`, as the duplicate rule and the suggested
/// matches take one (017 unit 5c, 018 unit 4).
pub(super) fn waiting_row(
    row: &InboxTransaction,
    ledger_account: &str,
    statement: bool,
) -> Waiting {
    Waiting {
        identifier: row.transaction_identifier.clone(),
        statement,
        ledger_account: ledger_account.to_owned(),
        date: row.date,
        amount: row.amount,
        currency: row.currency.clone(),
        uploads: Vec::new(),
        met: None,
    }
}

/// `transaction` as the inbox shows it, with its bank's and account's names
/// and mapping as `connections` have them now.
fn inbox_entry(
    connections: &[crate::plaid::BankConnection],
    transaction: InboxTransaction,
) -> InboxEntry {
    // A statement's row (017 unit 5a) is of its ledger account, and of no
    // bank.
    if transaction.ledger_account.is_some() {
        return InboxEntry {
            possible_duplicate: None,
            suggested_matches: Vec::new(),
            source: InboxSource::File,
            upload_identifier: transaction.upload,
            institution_name: None,
            account_name: None,
            account_mask: None,
            ledger_account: transaction.ledger_account,
            transaction_identifier: transaction.transaction_identifier,
            item_identifier: None,
            account_identifier: None,
            date: DateScalar(transaction.date),
            amount: Amount {
                number: DecimalScalar(transaction.amount),
                currency: transaction.currency,
            },
            payee: transaction.payee,
            description: transaction.description,
            category: transaction.category,
            fetched_at: transaction.fetched_at,
        };
    }
    let bank = connections
        .iter()
        .find(|connection| connection.item_identifier == transaction.item_identifier);
    let account = bank.and_then(|bank| {
        bank.accounts
            .iter()
            .find(|account| account.account_identifier == transaction.account_identifier)
    });
    InboxEntry {
        possible_duplicate: None,
        suggested_matches: Vec::new(),
        source: InboxSource::Feed,
        upload_identifier: None,
        institution_name: bank.and_then(|bank| bank.institution_name.clone()),
        account_name: account.map(|account| account.name.clone()),
        account_mask: account.and_then(|account| account.mask.clone()),
        ledger_account: account.and_then(|account| account.ledger_account.clone()),
        transaction_identifier: transaction.transaction_identifier,
        item_identifier: Some(transaction.item_identifier),
        account_identifier: Some(transaction.account_identifier),
        date: DateScalar(transaction.date),
        amount: Amount {
            number: DecimalScalar(transaction.amount),
            currency: transaction.currency,
        },
        payee: transaction.payee,
        description: transaction.description,
        category: transaction.category,
        fetched_at: transaction.fetched_at,
    }
}

/// An ignored bank transaction (011, the UI's item 1): who ignored it, when
/// and why, and the transaction as it waited.
#[derive(SimpleObject, Debug, Clone)]
pub struct IgnoredEntry {
    #[graphql(name = "transactionId")]
    pub transaction_identifier: String,
    /// Null as `InboxEntry.itemId` is.
    #[graphql(name = "itemId")]
    pub item_identifier: Option<String>,
    /// When it was ignored (RFC 3339, UTC).
    pub ignored_at: String,
    /// Who ignored it: a user id, or `operator`.
    pub ignored_by: String,
    pub reason: Option<String>,
    /// The transaction as it waited, kept up to date with Plaid's changes;
    /// null for one ignored by an older node, which kept none (it cannot be
    /// restored).
    pub transaction: Option<InboxEntry>,
}

/// A page of the ignored transactions (011, the UI's item 1).
#[derive(SimpleObject, Debug, Clone)]
pub struct IgnoredBankPage {
    /// How many are ignored (of this bank and account, when asked for).
    pub total: usize,
    /// The latest ignored first, then by Plaid's id.
    pub transactions: Vec<IgnoredEntry>,
}

/// The transactions ignored in the inbox (011, the UI's item 1) — of bank
/// `item_id`, or of every bank, and of bank account `account_id` when given
/// (unit 2d: an ignore an older node wrote kept no account, so is not listed
/// then) — the latest ignored first, `first` of them (at most
/// [`MAXIMUM_PAGE`]) from `offset`.
pub(super) async fn ignored_bank_transactions(
    context: &Context<'_>,
    item_identifier: Option<String>,
    account_identifier: Option<String>,
    ledger_account: Option<String>,
    source: Option<InboxSource>,
    first: usize,
    offset: usize,
) -> Result<IgnoredBankPage> {
    // No bank feed's row on a server without the company's bank
    // connections, as in `bank_inbox`.
    let plaid = context.data_opt::<Arc<crate::plaid::PlaidService>>();
    let connections = match plaid {
        Some(plaid) => plaid.connections().await.map_err(failed)?,
        None => Vec::new(),
    };
    let mapped = mapped_accounts(&connections);
    // Of the bank account, and of the ledger account it is mapped to now:
    // an ignore that kept no transaction has neither.
    let of_the_accounts = |ignored: &IgnoredTransaction| {
        let transaction = ignored.transaction.as_ref();
        let of_the_account = account_identifier.as_ref().is_none_or(|account| {
            transaction.is_some_and(|transaction| &transaction.account_identifier == account)
        });
        of_the_account
            && ledger_account.as_ref().is_none_or(|wanted| {
                transaction.is_some_and(|transaction| {
                    let bank_account = (
                        transaction.item_identifier.as_str(),
                        transaction.account_identifier.as_str(),
                    );
                    mapped.get(&bank_account) == Some(&wanted.as_str())
                })
            })
    };
    let mut ignored: Vec<(String, IgnoredTransaction)> = if let Some(plaid) = plaid {
        let mut open = plaid.open_inbox().await.map_err(failed)?;
        super::bank_returns::put_back_into(plaid, ledger(context)?, &mut open.inbox).await;
        open.inbox
            .contents()
            .ignored
            .iter()
            .filter(|(_, ignored)| {
                item_identifier
                    .as_ref()
                    .is_none_or(|item| &ignored.item_identifier == item)
                    && of_the_accounts(ignored)
                    && source != Some(InboxSource::File)
            })
            .map(|(identifier, ignored)| (identifier.clone(), ignored.clone()))
            .collect()
    } else {
        Vec::new()
    };
    // A statement's ignored rows (017 unit 5a), as in `bank_inbox`.
    let of_the_source = source != Some(InboxSource::Feed);
    if item_identifier.is_none() && account_identifier.is_none() && of_the_source {
        let open = open_statements(context).await?;
        let rows = open.inbox.contents().ignored.iter();
        let wanted = rows.filter(|(_, ignored)| {
            let of = ignored.transaction.as_ref();
            let of = of.and_then(|transaction| transaction.ledger_account.as_ref());
            of.is_some()
                && ledger_account
                    .as_ref()
                    .is_none_or(|wanted| Some(wanted) == of)
        });
        ignored.extend(wanted.map(|(identifier, ignored)| (identifier.clone(), ignored.clone())));
    }
    // RFC 3339 in UTC, one format: the text sorts as the time does.
    ignored.sort_by(|(first_identifier, first), (second_identifier, second)| {
        (&second.at, first_identifier).cmp(&(&first.at, second_identifier))
    });
    let total = ignored.len();
    let transactions = ignored
        .into_iter()
        .skip(offset)
        .take(first.min(MAXIMUM_PAGE))
        .map(|(identifier, ignored)| IgnoredEntry {
            transaction_identifier: identifier,
            item_identifier: Some(ignored.item_identifier).filter(|item| !item.is_empty()),
            ignored_at: ignored.at,
            ignored_by: ignored.by,
            reason: ignored.reason,
            transaction: ignored
                .transaction
                .map(|transaction| inbox_entry(&connections, transaction)),
        })
        .collect();
    Ok(IgnoredBankPage {
        total,
        transactions,
    })
}

/// Put ignored transactions back in the inbox (011, the UI's item 1), each
/// restored or refused on its own: `NOT_IGNORED`, `NO_DETAILS` (ignored by
/// an older node, which kept nothing to put back), `BANK_NOT_CONNECTED` (its
/// bank was disconnected: its accounts and mappings are gone, so it could
/// never be booked), `BANK_INBOX_FULL`.
pub(super) async fn restore_bank_transactions(
    context: &Context<'_>,
    transaction_identifiers: Vec<String>,
) -> Result<Vec<BankBooking>> {
    let mut bookings = restore_in_the_feed(context, &transaction_identifiers).await?;
    // One the feed's inbox doesn't have ignored may be a statement's row
    // (017 unit 5a).
    let restore = |contents: &mut InboxContents, place: usize| {
        let identifier = &transaction_identifiers[place];
        if !contents.ignored.contains_key(identifier) {
            return None;
        }
        if contents.waiting.len() >= crate::bank_inbox::MAXIMUM_WAITING {
            let full = "the bank inbox is full: book or ignore some first";
            return Some(BankBooking::refused(identifier, "BANK_INBOX_FULL", full));
        }
        let ignored = contents.ignored.remove(identifier)?;
        contents
            .waiting
            .insert(identifier.clone(), ignored.transaction?);
        Some(BankBooking::done(identifier, None))
    };
    among_the_statements(context, &mut bookings, "NOT_IGNORED", restore).await?;
    Ok(bookings)
}

/// For each of `bookings` the feed's inbox answered `not_held` — it has no
/// such row — what `change` makes of it among the statements' rows (017 unit
/// 5a): none leaves the feed's answer.
async fn among_the_statements(
    context: &Context<'_>,
    bookings: &mut [BankBooking],
    not_held: &str,
    change: impl Fn(&mut InboxContents, usize) -> Option<BankBooking>,
) -> Result<()> {
    let asked = |booking: &BankBooking| booking.code.as_deref() == Some(not_held);
    if !bookings.iter().any(asked) {
        return Ok(());
    }
    let mut open = open_statements(context).await?;
    let answers = open.inbox.update(|contents| {
        let places = (0..bookings.len()).filter(|place| asked(&bookings[*place]));
        let answered = places.filter_map(|place| Some((place, change(contents, place)?)));
        answered.collect::<Vec<_>>()
    });
    for (place, answer) in answers.map_err(store_failed)? {
        bookings[place] = answer;
    }
    Ok(())
}

/// [`restore_bank_transactions`] among a bank feed's rows.
async fn restore_in_the_feed(
    context: &Context<'_>,
    transaction_identifiers: &[String],
) -> Result<Vec<BankBooking>> {
    too_many(transaction_identifiers.len())?;
    // Without the company's bank connections this server's inbox holds
    // nothing a person can act on (017 unit 4): none is ignored.
    let Some(plaid) = context.data_opt::<Arc<crate::plaid::PlaidService>>() else {
        let none = transaction_identifiers.iter().map(|identifier| {
            let message = "no such transaction is ignored in the bank inbox";
            BankBooking::refused(identifier, "NOT_IGNORED", message)
        });
        return Ok(none.collect());
    };
    let connected: std::collections::HashSet<String> = plaid
        .connections()
        .await
        .map_err(failed)?
        .into_iter()
        .map(|connection| connection.item_identifier)
        .collect();
    let mut open = plaid.open_inbox().await.map_err(failed)?;
    super::bank_returns::put_back_into(plaid, ledger(context)?, &mut open.inbox).await;
    let outcome = open.inbox.update(|contents| {
        transaction_identifiers
            .iter()
            .map(|identifier| {
                let Some(ignored) = contents.ignored.get(identifier) else {
                    return BankBooking::refused(
                        identifier,
                        "NOT_IGNORED",
                        "no such transaction is ignored in the bank inbox",
                    );
                };
                if ignored.transaction.is_none() {
                    return BankBooking::refused(
                        identifier,
                        "NO_DETAILS",
                        "this transaction was ignored by an older node, which kept nothing to put back",
                    );
                }
                if !connected.contains(&ignored.item_identifier) {
                    return BankBooking::refused(
                        identifier,
                        "BANK_NOT_CONNECTED",
                        "its bank was disconnected: it could not be booked",
                    );
                }
                if contents.waiting.len() >= crate::bank_inbox::MAXIMUM_WAITING {
                    return BankBooking::refused(
                        identifier,
                        "BANK_INBOX_FULL",
                        "the bank inbox is full: book or ignore some first",
                    );
                }
                let Some(transaction) = contents
                    .ignored
                    .remove(identifier)
                    .and_then(|ignored| ignored.transaction)
                else {
                    return BankBooking::refused(identifier, "NOT_IGNORED", "no such transaction is ignored in the bank inbox");
                };
                contents.waiting.insert(identifier.clone(), transaction);
                BankBooking::done(identifier, None)
            })
            .collect::<Vec<_>>()
    });
    match outcome {
        Ok(bookings) => {
            let restored = bookings.iter().filter(|booking| booking.ok).count();
            tracing::info!(
                restored,
                not_restored = bookings.len() - restored,
                "bank transactions restored"
            );
            Ok(bookings)
        }
        Err(error) => {
            let error = failed(error.into());
            Ok(transaction_identifiers
                .iter()
                .map(|identifier| BankBooking::failed(identifier, &error))
                .collect())
        }
    }
}

/// One transaction to book: the account it goes to (the other side of the
/// bank's), or its split into `lines` (011 unit 4b), exactly one of the two;
/// and the payee and narration when not Plaid's (an empty one leaves it
/// out).
#[derive(InputObject, Debug, Clone)]
pub struct ClassifyInput {
    #[graphql(name = "transactionId")]
    pub transaction_identifier: String,
    pub account: Option<String>,
    /// The split (011 unit 4b): at most 100 lines, in the bank's sign,
    /// adding up exactly to the bank amount.
    pub lines: Option<Vec<SplitLineInput>>,
    pub payee: Option<String>,
    pub narration: Option<String>,
}

/// One line of a split bank transaction (011 unit 4b): its account, its
/// amount in the bank's sign (money out negative, as the inbox gives it),
/// and its own metadata under the rule a line's keys follow (`ui-` keys).
#[derive(InputObject, Debug, Clone)]
pub struct SplitLineInput {
    pub account: String,
    pub amount: DecimalScalar,
    #[graphql(default)]
    pub metadata: Vec<super::types::MetadataEntryInput>,
}

/// An account a booking needs that isn't open yet on the transaction's date
/// (011 unit 4b): never opened, or first opened after it.
#[derive(SimpleObject, Debug, Clone, PartialEq, Eq)]
pub struct AccountOpening {
    pub account: String,
    /// Its first `open`, after the transaction's date; null when it was never
    /// opened.
    #[graphql(name = "openedOn")]
    pub opened_on: Option<DateScalar>,
}

/// One transaction to ignore, and why.
#[derive(InputObject, Debug, Clone)]
pub struct IgnoreInput {
    #[graphql(name = "transactionId")]
    pub transaction_identifier: String,
    pub reason: Option<String>,
}

/// What became of one transaction of a `classifyBankTransactions` or
/// `ignoreBankTransactions`: done, or refused with a code — the others of
/// the call are done or refused on their own.
#[derive(SimpleObject, Debug, Clone)]
pub struct BankBooking {
    #[graphql(name = "transactionId")]
    pub transaction_identifier: String,
    pub ok: bool,
    /// The entry written, when booked; for a match (018), the matched
    /// entry's new version.
    #[graphql(name = "txid")]
    pub entry_identifier: Option<TransactionIdentifier>,
    /// Why not: `NOT_IN_INBOX`, `ALREADY_BOOKED`, `BANK_TRANSACTION_IGNORED`,
    /// `ALREADY_IGNORED`, `ACCOUNT_NOT_MAPPED`, `INVALID_INPUT`, or the
    /// ledger's refusal of the entry (`ACCOUNT_NOT_OPEN`, `PERIOD_CLOSED`
    /// with `closingDate`, …). For a match:
    /// `NO_MATCHING_LINE`, or the entry's own
    /// (`NO_SUCH_TRANSACTION`, `NOT_CURRENT`, `VOIDED`, `NOT_EDITABLE`).
    pub code: Option<String>,
    pub message: Option<String>,
    /// With `ACCOUNT_NOT_OPEN` (011 unit 4b), every account not open yet on the
    /// transaction's date, the bank side's first; empty otherwise. The
    /// ledger's other refusals come first, with their own codes; an account
    /// closed by then is the ledger's to refuse, `ACCOUNT_CLOSED`, as before.
    #[graphql(name = "notOpen")]
    pub not_open: Vec<AccountOpening>,
    /// With `PERIOD_CLOSED` (023), the date the books are closed through:
    /// the row is dated on or before it, and waits.
    pub closing_date: Option<DateScalar>,
}

/// The most transactions one call books or ignores.
const MAXIMUM_BOOKINGS: usize = 200;

/// The longest reason an ignored transaction keeps.
const MAXIMUM_REASON_CHARS: usize = 500;

impl BankBooking {
    pub(super) fn done(
        transaction_identifier: &str,
        entry_identifier: Option<TransactionIdentifier>,
    ) -> Self {
        Self {
            transaction_identifier: transaction_identifier.to_owned(),
            ok: true,
            entry_identifier,
            code: None,
            message: None,
            not_open: Vec::new(),
            closing_date: None,
        }
    }

    pub(super) fn refused(
        transaction_identifier: &str,
        code: &str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            transaction_identifier: transaction_identifier.to_owned(),
            ok: false,
            entry_identifier: None,
            code: Some(code.to_owned()),
            message: Some(message.into()),
            not_open: Vec::new(),
            closing_date: None,
        }
    }

    pub(super) fn failed(transaction_identifier: &str, error: &async_graphql::Error) -> Self {
        let code = error
            .extensions
            .as_ref()
            .and_then(|extension| extension.get("code"))
            .and_then(|code| match code {
                async_graphql::Value::String(code) => Some(code.clone()),
                _ => None,
            })
            .unwrap_or_else(|| "INTERNAL".to_owned());
        Self {
            closing_date: super::closing::closing_date_in(error),
            ..Self::refused(transaction_identifier, &code, error.message.clone())
        }
    }
}

/// Each of `identifiers` refused as a transaction the inbox doesn't hold:
/// what a server without the company's bank connections answers (017 unit
/// 4), its inbox holding nothing a person can act on.
pub(super) fn none_waits<'a>(identifiers: impl Iterator<Item = &'a String>) -> Vec<BankBooking> {
    let message = "no such transaction waits in the bank inbox";
    let refused =
        identifiers.map(|identifier| BankBooking::refused(identifier, "NOT_IN_INBOX", message));
    refused.collect()
}

pub(super) fn too_many(count: usize) -> Result<()> {
    if count > MAXIMUM_BOOKINGS {
        return Err(refused(
            "INVALID_INPUT",
            format!("at most {MAXIMUM_BOOKINGS} transactions a call; this one has {count}"),
        ));
    }
    Ok(())
}

/// Book transactions from the inbox (008): each one entry — the bank's
/// mapped ledger account with the amount, `account` balancing it, or a
/// posting for each line of its split (011 unit 4b) — flag `*`,
/// link `^plaid-<transaction id>`, entered by the caller, through
/// `appendTransaction`'s path; then it leaves the inbox. Each transaction is
/// booked or refused on its own.
///
/// The inbox is held for the whole call, and the books and the accounts'
/// mappings are read only once it is. A call cut short — the request timeout
/// drops it while an entry it staged still commits — leaves that transaction
/// waiting though booked; the next call, reading the books after it, finds
/// the entry and drops the transaction instead of booking it again. The
/// transactions booked are removed from the inbox in one write at the end.
pub(super) async fn classify_bank_transactions(
    context: &Context<'_>,
    items: Vec<ClassifyInput>,
) -> Result<Vec<BankBooking>> {
    let mut bookings = classify_in_the_feed(context, items.clone()).await?;
    // One the feed's inbox doesn't hold may be a statement's row (017 unit
    // 5b): booked to the ledger account it was uploaded for, with the link
    // of its own kind.
    let asked = |booking: &BankBooking| booking.code.as_deref() == Some("NOT_IN_INBOX");
    if !bookings.iter().any(asked) {
        return Ok(bookings);
    }
    let ledger = ledger(context)?;
    // The feed's rows are booked by now: a failure here must not hide them.
    let mut open = match open_statements(context).await {
        Ok(open) => open,
        Err(error) => {
            tracing::warn!(error = %error.message, "the statements' rows could not be opened to book from; a bank feed's rows were booked");
            return Ok(bookings);
        }
    };
    let prefix = ledger::corrections::STATEMENT_LINK_PREFIX;
    let held = super::plaid::held_by_link(ledger, prefix, "").await;
    let nothing_mapped = HashMap::new();
    let mut leaving = Vec::new();
    for (place, item) in items.into_iter().enumerate() {
        if !asked(&bookings[place]) {
            continue;
        }
        let from = BookedFrom {
            inbox: &mut open.inbox,
            mapping: &nothing_mapped,
            held: &held,
            leaving: &mut leaving,
        };
        bookings[place] = classify_one(context, ledger, from, item, prefix).await;
    }
    if !leaving.is_empty() {
        let left = open.inbox.update(|contents| {
            for identifier in &leaving {
                contents.waiting.remove(identifier);
            }
        });
        if let Err(error) = left {
            // Booked all the same; the next call finds them in the books and
            // drops them.
            tracing::warn!(%error, booked = leaving.len(), "booked statement rows stay in the bank inbox for now");
        }
    }
    Ok(bookings)
}

/// [`classify_bank_transactions`] among a bank feed's rows.
async fn classify_in_the_feed(
    context: &Context<'_>,
    items: Vec<ClassifyInput>,
) -> Result<Vec<BankBooking>> {
    too_many(items.len())?;
    let Some(plaid) = context.data_opt::<Arc<crate::plaid::PlaidService>>() else {
        return Ok(none_waits(
            items.iter().map(|item| &item.transaction_identifier),
        ));
    };
    let ledger = ledger(context)?;
    let mut open = plaid.open_inbox().await.map_err(failed)?;
    super::bank_returns::put_back_into(plaid, ledger, &mut open.inbox).await;
    // The bank side is the account's mapping now, not when it was fetched.
    // (`connections` takes the store's lock, never the `closed` gate.)
    let mapping: HashMap<(String, String), String> = plaid
        .connections()
        .await
        .map_err(failed)?
        .into_iter()
        .flat_map(|connection| {
            let item_identifier = connection.item_identifier;
            connection.accounts.into_iter().filter_map(move |account| {
                Some((
                    (item_identifier.clone(), account.account_identifier),
                    account.ledger_account?,
                ))
            })
        })
        .collect();
    let held = held_imports(ledger, plaid.suspense_account()).await;
    let mut leaving = Vec::new();
    let mut bookings = Vec::with_capacity(items.len());
    let prefix = ledger::corrections::BANK_LINK_PREFIX;
    for item in items {
        let from = BookedFrom {
            inbox: &mut open.inbox,
            mapping: &mapping,
            held: &held,
            leaving: &mut leaving,
        };
        bookings.push(classify_one(context, ledger, from, item, prefix).await);
    }
    if !leaving.is_empty() {
        if let Err(error) = open.inbox.update(|contents| {
            for identifier in &leaving {
                contents.waiting.remove(identifier);
            }
        }) {
            // Booked all the same; the next call finds them in the books and
            // drops them.
            tracing::warn!(%error, booked = leaving.len(), "booked transactions stay in the bank inbox for now");
        }
    }
    // Counts only: no transaction's amount, payee or text reaches the log.
    let booked = bookings.iter().filter(|booking| booking.ok).count();
    tracing::info!(
        booked,
        not_booked = bookings.len() - booked,
        "bank transactions booked from the inbox"
    );
    Ok(bookings)
}

/// The inbox a row is booked from, and what goes with it: the ledger
/// account each bank account is mapped to, what the books have of its kind
/// of link, and the rows booked so far, which leave it.
struct BookedFrom<'a> {
    inbox: &'a mut crate::bank_inbox::BankInbox,
    mapping: &'a HashMap<(String, String), String>,
    held: &'a HashMap<String, HeldImport>,
    leaving: &'a mut Vec<String>,
}

/// Book `item` from `inbox`: a bank feed's, whose rows' bank accounts
/// `mapping` maps, or the statements' (017 unit 5b), whose rows say their
/// ledger account. `held` is what the books have of its kind of link, which
/// begins with `prefix`; a row booked is added to `leaving`.
async fn classify_one(
    context: &Context<'_>,
    ledger: &SharedLedger,
    from: BookedFrom<'_>,
    item: ClassifyInput,
    prefix: &str,
) -> BankBooking {
    let BookedFrom {
        inbox,
        mapping,
        held,
        leaving,
    } = from;
    let identifier = item.transaction_identifier.as_str();
    let link = format!("{prefix}{identifier}");
    let mut leave = |identifier: &str| {
        if !leaving.iter().any(|left| left == identifier) {
            leaving.push(identifier.to_owned());
        }
    };
    // Booked before this call read the books, or by it since; deleted since
    // (014 unit 4a), it is booked again.
    let held_entry = held.get(&link);
    let off_the_books = held_entry.filter(|held| held.deleted);
    let in_books =
        (held_entry.is_some() && off_the_books.is_none()) || inbox.booked_lately(identifier);
    // 018 unit 2: a row that was matched to an entry, and is off it (the
    // entry deleted, or the match taken off), is booked as a new entry. Only
    // an entry booked from the row is continued.
    let deleted = off_the_books.filter(|held| !held.matched);
    let Some(waiting) = inbox.contents().waiting.get(identifier).cloned() else {
        if inbox.contents().ignored.contains_key(identifier) {
            return BankBooking::refused(
                identifier,
                "BANK_TRANSACTION_IGNORED",
                "this transaction was ignored; it is not booked",
            );
        }
        if in_books {
            return BankBooking::refused(
                identifier,
                "ALREADY_BOOKED",
                "this transaction is booked already",
            );
        }
        return BankBooking::refused(
            identifier,
            "NOT_IN_INBOX",
            "no such transaction waits in the bank inbox",
        );
    };
    if in_books {
        // The books hold it — some other way (`syncBank` before it was
        // fetched), or by a call cut short — so it leaves the inbox, and
        // nothing is written.
        leave(identifier);
        return BankBooking::refused(
            identifier,
            "ALREADY_BOOKED",
            "this transaction is booked already",
        );
    }
    // A statement's row is of the ledger account it was uploaded for; a
    // bank feed's, of the one its bank account is mapped to now.
    let mapped = mapping.get(&(
        waiting.item_identifier.clone(),
        waiting.account_identifier.clone(),
    ));
    let Some(bank_account) = waiting.ledger_account.as_ref().or(mapped) else {
        return BankBooking::refused(
            identifier,
            "ACCOUNT_NOT_MAPPED",
            "its bank account is not mapped to a ledger account now (mapBankAccount)",
        );
    };
    // 011 unit 4b: one account, or the split's lines, opposite the bank.
    let other_side = match other_side(item.account, item.lines, bank_account, waiting.amount) {
        Ok(other_side) => other_side,
        Err(message) => return BankBooking::refused(identifier, "INVALID_INPUT", message),
    };
    // Every account the entry needs, for a refusal that names each not open.
    let date = waiting.date;
    let waiting_amount = waiting.amount;
    let mut needed = vec![bank_account.clone()];
    needed.extend(other_side.iter().map(|line| line.account.clone()));
    let given = |text: Option<String>, plaid: Option<String>| match text {
        Some(text) if text.trim().is_empty() => None,
        Some(text) => Some(text),
        None => plaid,
    };
    let split = other_side.iter().any(|line| line.amount.is_some());
    let mut postings = vec![PostingInput {
        account: bank_account.clone(),
        amount: Some(LedgerAmount {
            number: waiting.amount,
            currency: waiting.currency.clone(),
        }),
        cost: None,
        price: None,
    }];
    let mut posting_metadata = vec![Metadata::new()];
    for line in other_side {
        postings.push(PostingInput {
            account: line.account,
            amount: line.amount.map(|number| LedgerAmount {
                number,
                currency: waiting.currency.clone(),
            }),
            cost: None,
            price: None,
        });
        posting_metadata.push(line.metadata);
    }
    let entry = TransactionInput {
        date: waiting.date,
        flag: Flag::Complete,
        payee: given(item.payee, waiting.payee),
        narration: given(item.narration, waiting.description),
        tags: Vec::new(),
        links: vec![link],
        postings,
    };
    // One account writes no metadata, as before; a split writes each line's.
    let own = if split {
        EntryMetadata {
            entry: Metadata::new(),
            postings: posting_metadata,
        }
    } else {
        EntryMetadata::default()
    };
    let booked = match deleted {
        Some(deleted) => {
            super::corrections::post_again(context, &deleted.version, entry, own).await
        }
        None => {
            let now = super::mutation::now_in_utc();
            super::mutation::append_transaction_input(context, ledger, entry, own, Some(now)).await
        }
    };
    match booked {
        Ok(appended) => {
            inbox.note_booked(identifier, (date, Some(waiting_amount)));
            leave(identifier);
            if appended.already_existed {
                // The very same entry was in the books already: nothing new
                // was written, and it is said so.
                return BankBooking {
                    entry_identifier: Some(appended.transaction.transaction_identifier),
                    ..BankBooking::refused(
                        identifier,
                        "ALREADY_BOOKED",
                        "this very entry is in the books already",
                    )
                };
            }
            BankBooking::done(
                identifier,
                Some(appended.transaction.transaction_identifier),
            )
        }
        Err(error) => {
            let booking = BankBooking::failed(identifier, &error);
            // The ledger's own checks come first, so every other refusal (a
            // malformed name, `INVALID_ACCOUNT_NAME`; a payee's control
            // character, `INVALID_INPUT`) keeps its code (the 0.9.0 review).
            // It stops at the first account not open; name each (011 unit 4b).
            if booking.code.as_deref() != Some("ACCOUNT_NOT_OPEN") {
                return booking;
            }
            let needed: Vec<&str> = needed.iter().map(String::as_str).collect();
            let not_open = accounts_not_open(ledger, date, &needed).await;
            if not_open.is_empty() {
                return booking;
            }
            let named: Vec<String> = not_open
                .iter()
                .map(|opening| match &opening.opened_on {
                    Some(opened_on) => format!("{} (opened {})", opening.account, opened_on.0),
                    None => format!("{} (never opened)", opening.account),
                })
                .collect();
            BankBooking {
                not_open,
                ..BankBooking::refused(
                    identifier,
                    "ACCOUNT_NOT_OPEN",
                    format!("not open on {date}: {}", named.join(", ")),
                )
            }
        }
    }
}

/// The most lines one split takes (011 unit 4b).
const MAXIMUM_SPLIT_LINES: usize = 100;

/// One posting opposite the bank's: with an amount for a split's line (its
/// amount negated, in the bank's currency), none for the one account, whose
/// amount the ledger fills in.
struct OtherSide {
    account: String,
    amount: Option<rust_decimal::Decimal>,
    metadata: Metadata,
}

/// The postings opposite the bank's (011 unit 4b): `account`, or the split's
/// `lines`, exactly one of the two. A split's lines are in the bank's sign and
/// add up to `bank_amount` exactly; none is zero or on `bank_account`; each
/// line's metadata follows the rule a line's keys do. `Err` says what's wrong,
/// for `INVALID_INPUT`.
fn other_side(
    account: Option<String>,
    lines: Option<Vec<SplitLineInput>>,
    bank_account: &str,
    bank_amount: rust_decimal::Decimal,
) -> std::result::Result<Vec<OtherSide>, String> {
    let own_account =
        |account: &str| format!("{account} is the bank's own account: book it to another");
    let lines = match (account, lines) {
        (Some(account), None) => {
            if account == bank_account {
                return Err(own_account(&account));
            }
            return Ok(vec![OtherSide {
                account,
                amount: None,
                metadata: Metadata::new(),
            }]);
        }
        (None, Some(lines)) => lines,
        (Some(_), Some(_)) => {
            return Err("give either an account or the split's lines, not both".to_owned())
        }
        (None, None) => return Err("give an account, or the split's lines".to_owned()),
    };
    if lines.is_empty() || lines.len() > MAXIMUM_SPLIT_LINES {
        return Err(format!(
            "a split has 1 to {MAXIMUM_SPLIT_LINES} lines; this one has {}",
            lines.len()
        ));
    }
    let mut total = rust_decimal::Decimal::ZERO;
    let mut other_side = Vec::with_capacity(lines.len());
    for (index, line) in lines.into_iter().enumerate() {
        let number = index + 1;
        let amount = line.amount.0;
        if amount.is_zero() {
            return Err(format!("line {number} is zero: it would book nothing"));
        }
        if line.account == bank_account {
            return Err(format!("line {number}: {}", own_account(&line.account)));
        }
        let metadata = super::account::requested(line.metadata, Clearing::Refused)
            .map_err(|error| format!("line {number}: {}", error.message))?;
        total = total
            .checked_add(amount)
            .ok_or_else(|| "the lines add up past any amount".to_owned())?;
        other_side.push(OtherSide {
            account: line.account,
            amount: Some(-amount),
            metadata,
        });
    }
    if total != bank_amount {
        return Err(format!(
            "the lines add up to {total}; the bank amount is {bank_amount}, a difference of {}",
            bank_amount - total
        ));
    }
    Ok(other_side)
}

/// Each of `accounts` not yet open on `date` (never opened, or first opened
/// after it), in order, each once, with its first `open` (011 unit 4b): what
/// opening it earlier would let book.
///
/// Asked only once the ledger has refused the entry `ACCOUNT_NOT_OPEN`, so
/// it never refuses one by itself, and every other refusal keeps the
/// ledger's code (the 0.9.0 review). An account closed by then is not named:
/// the ledger decides it (`ACCOUNT_CLOSED`), since its own-write rule passes
/// over a `close` whose interval already holds a posting (decision 54).
async fn accounts_not_open(
    ledger: &SharedLedger,
    date: chrono::NaiveDate,
    accounts: &[&str],
) -> Vec<AccountOpening> {
    let service = ledger.read().await;
    let state = service.accounts();
    let mut not_open: Vec<AccountOpening> = Vec::new();
    for account in accounts {
        let not_yet_open = matches!(
            state.check_account_open(account, date),
            Err(ValidationError::AccountNotOpen { .. })
        );
        if !not_yet_open || not_open.iter().any(|known| known.account == *account) {
            continue;
        }
        not_open.push(AccountOpening {
            account: (*account).to_owned(),
            opened_on: state
                .first_opening(account)
                .map(|(opened_on, _)| DateScalar(opened_on)),
        });
    }
    not_open
}

/// Ignore transactions waiting in the inbox (008): each leaves it with the
/// caller, the time and the reason, is never booked and never fetched again;
/// nothing is written to the books. One write of the inbox for the call.
pub(super) async fn ignore_bank_transactions(
    context: &Context<'_>,
    items: Vec<IgnoreInput>,
) -> Result<Vec<BankBooking>> {
    let mut bookings = ignore_in_the_feed(context, &items).await?;
    // One the feed's inbox doesn't hold may be a statement's row (017 unit
    // 5a): ignored the same way, and kept so it can be put back.
    let by = client_user_identifier(context);
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let ignore = |contents: &mut InboxContents, place: usize| {
        let item = &items[place];
        let identifier = item.transaction_identifier.as_str();
        if contents.ignored.contains_key(identifier) {
            let already = "this transaction was ignored already";
            return Some(BankBooking::refused(identifier, "ALREADY_IGNORED", already));
        }
        if !contents.waiting.contains_key(identifier) {
            return None;
        }
        let reason = match reason_of(item) {
            Ok(reason) => reason,
            Err(why) => return Some(BankBooking::refused(identifier, "INVALID_INPUT", why)),
        };
        let waiting = contents.waiting.remove(identifier)?;
        let ignored = IgnoredTransaction {
            item_identifier: String::new(),
            at: at.clone(),
            by: by.clone(),
            reason,
            transaction: Some(waiting),
        };
        contents.ignored.insert(identifier.to_owned(), ignored);
        Some(BankBooking::done(identifier, None))
    };
    among_the_statements(context, &mut bookings, "NOT_IN_INBOX", ignore).await?;
    Ok(bookings)
}

/// The reason `item` gives, none for a blank one; or why one too long or
/// with control characters is refused, `INVALID_INPUT`.
fn reason_of(item: &IgnoreInput) -> std::result::Result<Option<String>, String> {
    let reason = item.reason.clone();
    let reason = reason.filter(|reason| !reason.trim().is_empty());
    let unfit = |reason: &String| {
        reason.chars().count() > MAXIMUM_REASON_CHARS || reason.chars().any(char::is_control)
    };
    if reason.as_ref().is_some_and(unfit) {
        return Err(format!(
            "a reason is at most {MAXIMUM_REASON_CHARS} characters, without control characters"
        ));
    }
    Ok(reason)
}

/// [`ignore_bank_transactions`] among a bank feed's rows.
async fn ignore_in_the_feed(
    context: &Context<'_>,
    items: &[IgnoreInput],
) -> Result<Vec<BankBooking>> {
    too_many(items.len())?;
    let Some(plaid) = context.data_opt::<Arc<crate::plaid::PlaidService>>() else {
        return Ok(none_waits(
            items.iter().map(|item| &item.transaction_identifier),
        ));
    };
    let by = client_user_identifier(context);
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut open = plaid.open_inbox().await.map_err(failed)?;
    super::bank_returns::put_back_into(plaid, ledger(context)?, &mut open.inbox).await;
    let outcome = open.inbox.update(|contents| {
        items
            .iter()
            .map(|item| {
                let identifier = item.transaction_identifier.as_str();
                let reason = match reason_of(item) {
                    Ok(reason) => reason,
                    Err(why) => return BankBooking::refused(identifier, "INVALID_INPUT", why),
                };
                if let Some(waiting) = contents.waiting.remove(identifier) {
                    contents.ignored.insert(
                        identifier.to_owned(),
                        IgnoredTransaction {
                            item_identifier: waiting.item_identifier.clone(),
                            at: at.clone(),
                            by: by.clone(),
                            reason,
                            // Kept, so it can be listed and put back (011,
                            // the UI's item 1).
                            transaction: Some(waiting),
                        },
                    );
                    BankBooking::done(identifier, None)
                } else if contents.ignored.contains_key(identifier) {
                    BankBooking::refused(
                        identifier,
                        "ALREADY_IGNORED",
                        "this transaction was ignored already",
                    )
                } else {
                    BankBooking::refused(
                        identifier,
                        "NOT_IN_INBOX",
                        "no such transaction waits in the bank inbox",
                    )
                }
            })
            .collect::<Vec<_>>()
    });
    match outcome {
        Ok(bookings) => {
            // Counts only, as for booking: no reason a caller wrote is logged.
            let ignored = bookings.iter().filter(|booking| booking.ok).count();
            tracing::info!(
                ignored,
                not_ignored = bookings.len() - ignored,
                "bank transactions ignored"
            );
            Ok(bookings)
        }
        Err(error) => {
            let error = failed(error.into());
            Ok(items
                .iter()
                .map(|item| BankBooking::failed(&item.transaction_identifier, &error))
                .collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use crate::access_control::Role;
    use crate::bank_inbox::{IgnoredTransaction, InboxTransaction};
    use crate::graphql::plaid::tests::{code, mapped, operator, page, run, JOURNAL};
    use crate::plaid::tests::{self as mock, ITEM_IDENTIFIER};

    fn fetch() -> String {
        format!(
            r#"mutation {{ fetchBankTransactions(itemId: "{ITEM_IDENTIFIER}") {{ added updated dropped alreadyBooked alreadyInInbox skippedPending skippedUnmapped skippedBeforeStart needsReview {{ transactionId reason }} stoppedBy }} }}"#
        )
    }

    const INBOX: &str = "{ bankInbox { total transactions { transactionId itemId institutionName accountId accountName accountMask ledgerAccount date amount { number currency } payee description category fetchedAt } } }";

    fn plaid_entries(journal: &Value) -> usize {
        journal["data"]["journal"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| {
                entry["links"].as_array().is_some_and(|links| {
                    links
                        .iter()
                        .any(|link| link.as_str().unwrap_or("").starts_with("plaid-"))
                })
            })
            .count()
    }

    /// 008: a fetch puts a mapped account's posted transactions in the inbox
    /// — money out negative, as the bank's posting will carry it, with
    /// Plaid's payee, description and category — skips pending and unmapped
    /// ones, and writes nothing to the books; the inbox is on disk, and a
    /// second fetch adds nothing.
    ///
    /// Bug-catch: a fetch that writes entries is the old import under a new
    /// name — the bookkeeper never decides; one that keeps Plaid's sign shows
    /// every payment as a deposit.
    #[tokio::test]
    async fn a_fetch_fills_the_inbox_and_writes_nothing() {
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(page(
            vec![
                mock::synchronize_transaction("t1", "acc1", 12.34, "2026-11-01", false),
                mock::synchronize_transaction("t2", "acc1", 3.0, "2026-11-02", true),
                mock::synchronize_transaction("t3", "acc2", 50.0, "2026-11-02", false),
                mock::synchronize_transaction("t4", "acc1", -200.0, "2026-11-03", false),
            ],
            vec![],
            vec![],
        ));

        let body = operator(&fixture.schema, &fetch()).await;
        assert!(body["errors"].is_null(), "{body}");
        let counts = &body["data"]["fetchBankTransactions"];
        assert_eq!(counts["added"], 2, "{body}");
        assert_eq!(counts["skippedPending"], 1);
        assert_eq!(counts["skippedUnmapped"], 1);
        assert_eq!(plaid_entries(&operator(&fixture.schema, JOURNAL).await), 0);

        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert!(inbox["errors"].is_null(), "{inbox}");
        assert_eq!(inbox["data"]["bankInbox"]["total"], 2);
        let first = &inbox["data"]["bankInbox"]["transactions"][0];
        assert_eq!(first["transactionId"], "t1", "oldest first: {inbox}");
        assert_eq!(
            first["amount"],
            json!({ "number": "-12.34", "currency": "USD" })
        );
        assert_eq!(first["ledgerAccount"], "Assets:Bank:Checking");
        assert_eq!(first["payee"], "Corner Shop");
        assert_eq!(first["description"], "Payment t1");
        assert_eq!(first["category"], "FOOD_AND_DRINK");
        assert_eq!(first["date"], "2026-11-01");
        let deposit = &inbox["data"]["bankInbox"]["transactions"][1];
        assert_eq!(deposit["amount"]["number"], "200.0");

        let on_disk = crate::bank_inbox::BankInbox::open(fixture._directory.path()).unwrap();
        assert_eq!(on_disk.contents().waiting.len(), 2);

        // Plaid sends the same page again (a restart of its pages): nothing
        // is added twice.
        fixture.mock.synchronize_page(page(
            vec![
                mock::synchronize_transaction("t1", "acc1", 12.34, "2026-11-01", false),
                mock::synchronize_transaction("t4", "acc1", -200.0, "2026-11-03", false),
            ],
            vec![],
            vec![],
        ));
        let again = operator(&fixture.schema, &fetch()).await;
        let counts = &again["data"]["fetchBankTransactions"];
        assert_eq!(counts["added"], 0, "{again}");
        assert_eq!(counts["alreadyInInbox"], 2);
        assert_eq!(
            run(&fixture.schema, Role::Write, INBOX).await["data"]["bankInbox"]["total"],
            2
        );
    }

    /// 008: Plaid's change to a transaction still waiting is taken in the
    /// inbox, and a removed one is dropped from it; one Plaid sends again is
    /// not added twice.
    ///
    /// Bug-catch: an inbox that ignores Plaid's changes has the bookkeeper
    /// book an amount the bank has since corrected, or a transaction the bank
    /// reversed.
    #[tokio::test]
    async fn plaids_changes_reach_what_still_waits() {
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(page(
            vec![
                mock::synchronize_transaction("t1", "acc1", 12.34, "2026-11-01", false),
                mock::synchronize_transaction("t2", "acc1", 5.0, "2026-11-02", false),
            ],
            vec![],
            vec![],
        ));
        operator(&fixture.schema, &fetch()).await;
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                12.34,
                "2026-11-01",
                false,
            )],
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                15.0,
                "2026-11-01",
                false,
            )],
            vec!["t2"],
        ));

        let body = operator(&fixture.schema, &fetch()).await;
        let counts = &body["data"]["fetchBankTransactions"];
        assert_eq!(counts["updated"], 1, "{body}");
        assert_eq!(counts["dropped"], 1);
        assert_eq!(counts["alreadyInInbox"], 1);
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(inbox["data"]["bankInbox"]["total"], 1, "{inbox}");
        assert_eq!(
            inbox["data"]["bankInbox"]["transactions"][0]["amount"]["number"],
            "-15.0"
        );
    }

    /// 008: the inbox is a bookkeeper's — a write key lists it, a read key is
    /// refused — and fetching is an admin's.
    ///
    /// Bug-catch: the inbox under the read rule shows unbooked bank
    /// transactions to every viewer; a fetch open to write keys lets any
    /// bookkeeper move the bank's place at Plaid.
    #[tokio::test]
    async fn the_inbox_is_a_bookkeepers_and_fetching_an_admins() {
        let fixture = mapped(true).await;
        let read = run(&fixture.schema, Role::Read, INBOX).await;
        assert_eq!(code(&read), Some("FORBIDDEN"), "{read}");
        let write = run(&fixture.schema, Role::Write, INBOX).await;
        assert!(write["errors"].is_null(), "{write}");
        let fetch_as_write = run(&fixture.schema, Role::Write, &fetch()).await;
        assert_eq!(code(&fetch_as_write), Some("FORBIDDEN"), "{fetch_as_write}");
    }

    /// 008: a transaction waiting in the inbox is the bookkeeper's: when
    /// Plaid sends it again to `syncBank` (a restart of its pages), the sync
    /// leaves it there and writes nothing for it.
    ///
    /// Bug-catch: a sync that does not look at the inbox books a transaction
    /// the bookkeeper is about to book — two entries for one payment.
    #[tokio::test]
    async fn synchronize_bank_leaves_the_inbox_alone() {
        let fixture = mapped(true).await;
        let t1 = || {
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                12.34,
                "2026-11-01",
                false,
            )]
        };
        fixture.mock.synchronize_page(page(t1(), vec![], vec![]));
        operator(&fixture.schema, &fetch()).await;
        fixture.mock.synchronize_page(page(t1(), vec![], vec![]));

        let synchronize = format!(
            r#"mutation {{ syncBank(itemId: "{ITEM_IDENTIFIER}") {{ imported inInbox }} }}"#
        );
        let body = operator(&fixture.schema, &synchronize).await;
        assert!(body["errors"].is_null(), "{body}");
        assert_eq!(body["data"]["syncBank"]["imported"], 0, "{body}");
        assert_eq!(body["data"]["syncBank"]["inInbox"], 1);
        assert_eq!(plaid_entries(&operator(&fixture.schema, JOURNAL).await), 0);
    }

    /// 008: Plaid's changes to what waits in the inbox are taken whichever
    /// fetch reads them — `syncBank` too, as the two share the bank's place
    /// at Plaid — and a disconnected bank's waiting transactions leave the
    /// inbox.
    ///
    /// Bug-catch: a sync that reads Plaid's correction or reversal of a
    /// waiting transaction and does not take it stores the page's cursor, so
    /// the change never comes again and the bookkeeper books what the bank
    /// has undone.
    #[tokio::test]
    async fn synchronize_bank_takes_plaids_changes_to_what_waits() {
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(page(
            vec![
                mock::synchronize_transaction("t1", "acc1", 12.34, "2026-11-01", false),
                mock::synchronize_transaction("t2", "acc1", 5.0, "2026-11-02", false),
            ],
            vec![],
            vec![],
        ));
        operator(&fixture.schema, &fetch()).await;
        fixture.mock.synchronize_page(page(
            vec![],
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                15.0,
                "2026-11-01",
                false,
            )],
            vec!["t2"],
        ));
        let synchronize =
            format!(r#"mutation {{ syncBank(itemId: "{ITEM_IDENTIFIER}") {{ imported }} }}"#);
        let body = operator(&fixture.schema, &synchronize).await;
        assert!(body["errors"].is_null(), "{body}");
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(inbox["data"]["bankInbox"]["total"], 1, "{inbox}");
        assert_eq!(
            inbox["data"]["bankInbox"]["transactions"][0]["amount"]["number"],
            "-15.0"
        );

        let disconnect = format!(r#"mutation {{ disconnectBank(itemId: "{ITEM_IDENTIFIER}") }}"#);
        let body = operator(&fixture.schema, &disconnect).await;
        assert_eq!(body["data"]["disconnectBank"], true, "{body}");
        let on_disk = crate::bank_inbox::BankInbox::open(fixture._directory.path()).unwrap();
        assert!(
            on_disk.contents().waiting.is_empty(),
            "the bank's waiting transactions are dropped"
        );
    }

    /// 008: a transaction Plaid sends again with other values is taken as it
    /// is now while it waits; one the books hold is skipped and, when Plaid's
    /// date or amount differs from what was booked, reported.
    ///
    /// Bug-catch: a fetch that skips what the books hold without a look lets
    /// a booked payment differ from the bank unnoticed; one that does not
    /// skip it puts it in the inbox to be booked a second time.
    #[tokio::test]
    async fn a_transaction_sent_again_is_taken_as_it_is_now() {
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t9",
                "acc1",
                7.0,
                "2026-11-01",
                false,
            )],
            vec![],
            vec![],
        ));
        let synchronize =
            format!(r#"mutation {{ syncBank(itemId: "{ITEM_IDENTIFIER}") {{ imported }} }}"#);
        let body = operator(&fixture.schema, &synchronize).await;
        assert_eq!(body["data"]["syncBank"]["imported"], 1, "{body}");
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                10.0,
                "2026-11-01",
                false,
            )],
            vec![],
            vec![],
        ));
        operator(&fixture.schema, &fetch()).await;

        fixture.mock.synchronize_page(page(
            vec![
                mock::synchronize_transaction("t1", "acc1", 12.0, "2026-11-01", false),
                mock::synchronize_transaction("t9", "acc1", 8.0, "2026-11-01", false),
            ],
            vec![],
            vec![],
        ));
        let body = operator(&fixture.schema, &fetch()).await;
        let counts = &body["data"]["fetchBankTransactions"];
        assert_eq!(counts["updated"], 1, "{body}");
        assert_eq!(counts["alreadyBooked"], 1);
        assert_eq!(counts["added"], 0);
        assert!(
            counts["needsReview"]
                .as_array()
                .unwrap()
                .iter()
                .any(|note| note["transactionId"] == "t9"
                    && note["reason"]
                        .as_str()
                        .unwrap()
                        .contains("another date or amount")),
            "{body}"
        );
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(inbox["data"]["bankInbox"]["total"], 1, "{inbox}");
        assert_eq!(
            inbox["data"]["bankInbox"]["transactions"][0]["amount"]["number"],
            "-12.0"
        );
    }

    /// 008: a page's place at Plaid is stored only once the inbox holding its
    /// transactions is on disk: an inbox that cannot be written leaves the
    /// bank where it was, and the next fetch asks Plaid from there again.
    ///
    /// Bug-catch: the place stored before the inbox, or despite its failure,
    /// moves the bank past transactions the inbox never held — lost, as
    /// Plaid does not send them again.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_page_is_not_passed_until_the_inbox_holds_it() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                12.34,
                "2026-11-01",
                false,
            )],
            vec![],
            vec![],
        ));
        operator(&fixture.schema, &fetch()).await;
        let mut next = page(
            vec![mock::synchronize_transaction(
                "t2",
                "acc1",
                5.0,
                "2026-11-02",
                false,
            )],
            vec![],
            vec![],
        );
        next["next_cursor"] = json!("c2");
        fixture.mock.synchronize_page(next);

        let folder = fixture._directory.path();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        let body = operator(&fixture.schema, &fetch()).await;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(code(&body), Some("BANK_INBOX"), "{body}");

        operator(&fixture.schema, &fetch()).await;
        let bodies = fixture.mock.synchronize_bodies();
        assert_eq!(
            bodies[bodies.len() - 1]["cursor"],
            "c1",
            "asked from where the last stored page left it: {bodies:?}"
        );
    }

    /// A ledger with Plaid on, its checking account mapped, `Expenses:Office`
    /// open, and t1 (-12.34) and t4 (+200) waiting in the inbox.
    async fn waiting() -> crate::graphql::plaid::tests::Fixture {
        let fixture = mapped(true).await;
        let body = operator(
            &fixture.schema,
            r#"mutation { openAccount(name: "Expenses:Office", date: "2026-01-01") }"#,
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");
        fixture.mock.synchronize_page(page(
            vec![
                mock::synchronize_transaction("t1", "acc1", 12.34, "2026-11-01", false),
                mock::synchronize_transaction("t4", "acc1", -200.0, "2026-11-03", false),
            ],
            vec![],
            vec![],
        ));
        let body = operator(&fixture.schema, &fetch()).await;
        assert_eq!(body["data"]["fetchBankTransactions"]["added"], 2, "{body}");
        fixture
    }

    fn classify(items: &str) -> String {
        format!(
            "mutation {{ classifyBankTransactions(items: [{items}]) {{ transactionId ok txid code message }} }}"
        )
    }

    fn ignore(items: &str) -> String {
        format!(
            "mutation {{ ignoreBankTransactions(items: [{items}]) {{ transactionId ok code message }} }}"
        )
    }

    const BOOKED: &str =
        "{ journal { flag payee narration links enteredBy enteredAt postings { account amount { number currency } } } }";

    fn booked(journal: &Value, transaction_identifier: &str) -> Vec<Value> {
        journal["data"]["journal"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["links"] == json!([format!("plaid-{transaction_identifier}")]))
            .cloned()
            .collect()
    }

    /// 008: classifying books one entry — the bank's mapped account with the
    /// amount, the chosen account balancing it — flag `*`, Plaid's payee or
    /// the bookkeeper's, entered by the bookkeeper; the transaction leaves
    /// the inbox, and classifying it again is refused, nothing written twice.
    ///
    /// Bug-catch: a booking that leaves the transaction waiting lets a second
    /// bookkeeper book it again — two entries for one payment.
    #[tokio::test]
    async fn classifying_books_one_entry_and_empties_its_slot() {
        let fixture = waiting().await;
        let body = run(
            &fixture.schema,
            Role::Write,
            &classify(r#"{ transactionId: "t1", account: "Expenses:Office", narration: "Printer paper" }"#),
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");
        let result = &body["data"]["classifyBankTransactions"][0];
        assert_eq!(result["ok"], true, "{body}");
        assert!(result["txid"].is_string());

        let journal = operator(&fixture.schema, BOOKED).await;
        let entries = booked(&journal, "t1");
        assert_eq!(entries.len(), 1, "{journal}");
        let entry = &entries[0];
        assert_eq!(entry["flag"], "*");
        assert_eq!(entry["payee"], "Corner Shop");
        assert_eq!(entry["narration"], "Printer paper");
        assert_eq!(entry["enteredBy"], "u_0123456789abcdef");
        assert!(entry["enteredAt"].is_string(), "{entry}");
        let amount = |account: &str| {
            entry["postings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|posting| posting["account"] == account)
                .map(|posting| posting["amount"]["number"].as_str().unwrap().to_owned())
        };
        assert_eq!(amount("Assets:Bank:Checking").as_deref(), Some("-12.34"));
        assert_eq!(amount("Expenses:Office").as_deref(), Some("12.34"));
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(inbox["data"]["bankInbox"]["total"], 1, "{inbox}");

        let again = run(
            &fixture.schema,
            Role::Write,
            &classify(r#"{ transactionId: "t1", account: "Expenses:Uncategorized" }"#),
        )
        .await;
        assert_eq!(
            again["data"]["classifyBankTransactions"][0]["code"], "ALREADY_BOOKED",
            "{again}"
        );
        assert_eq!(
            booked(&operator(&fixture.schema, BOOKED).await, "t1").len(),
            1
        );
    }

    /// 008: one call books several, each on its own: an account not open,
    /// the bank's own account, and a transaction not in the inbox are each
    /// refused with their code, and the rest are booked.
    ///
    /// Bug-catch: one bad line refusing the whole list makes a bookkeeper
    /// working through a month start over at every typo; booking to the
    /// bank's own account writes an entry that moves no money.
    #[tokio::test]
    async fn a_bad_item_does_not_stop_the_others() {
        let fixture = waiting().await;
        let body = run(
            &fixture.schema,
            Role::Write,
            &classify(
                r#"{ transactionId: "t1", account: "Expenses:Nowhere" },
                   { transactionId: "t1", account: "Assets:Bank:Checking" },
                   { transactionId: "zz", account: "Expenses:Office" },
                   { transactionId: "t4", account: "Expenses:Office" }"#,
            ),
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");
        let results = body["data"]["classifyBankTransactions"].as_array().unwrap();
        assert_eq!(results[0]["code"], "ACCOUNT_NOT_OPEN", "{body}");
        assert_eq!(results[1]["code"], "INVALID_INPUT");
        assert_eq!(results[2]["code"], "NOT_IN_INBOX");
        assert_eq!(results[3]["ok"], true);
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(
            inbox["data"]["bankInbox"]["total"], 1,
            "t1 still waits: {inbox}"
        );
        assert_eq!(
            inbox["data"]["bankInbox"]["transactions"][0]["transactionId"],
            "t1"
        );
    }

    /// 007 and 008, after the first run against Plaid's sandbox: unmapping
    /// and mapping a bank account, booking and ignoring from the inbox each
    /// write a line at `INFO` — the bank and account mapped, how many were
    /// booked or ignored and how many not — and none carries a transaction's
    /// amount, payee or the reason a bookkeeper wrote.
    ///
    /// Bug-catch: drop any of the four lines (BI-R29, BI-R30, PL-R127,
    /// PL-R128) and the step that changes the books, or what the bank feeds
    /// into them, leaves no trace in the node's log but its request line.
    #[tokio::test]
    async fn mapping_booking_and_ignoring_each_write_a_line() {
        let fixture = waiting().await;
        let schema = &fixture.schema;
        // Every crate at INFO, as a node logs by default: the ledger's lines
        // must not carry the amount or the payee either.
        let ((), logged) = crate::test_support::capture_logs("info", async {
            let body = operator(
                schema,
                &format!(
                    r#"mutation {{ unmapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1") {{ itemId }} }}"#
                ),
            )
            .await;
            assert!(body["errors"].is_null(), "{body}");
            let body = operator(
                schema,
                &format!(
                    r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1", ledgerAccount: "Assets:Bank:Checking", importFrom: "2026-01-01") {{ itemId }} }}"#
                ),
            )
            .await;
            assert!(body["errors"].is_null(), "{body}");
            let body = run(
                schema,
                Role::Write,
                &classify(
                    r#"{ transactionId: "t1", account: "Expenses:Office" },
                       { transactionId: "zz", account: "Expenses:Office" }"#,
                ),
            )
            .await;
            assert!(body["errors"].is_null(), "{body}");
            let body = run(
                schema,
                Role::Write,
                &ignore(
                    r#"{ transactionId: "t4", reason: "a transfer entered by hand" },
                       { transactionId: "zz" }"#,
                ),
            )
            .await;
            assert!(body["errors"].is_null(), "{body}");
        })
        .await;
        let line = |text: &str| logged.lines().any(|line| line.contains(text));
        assert!(
            line(&format!(
                "bank account unmapped item_id={ITEM_IDENTIFIER} account_id=acc1"
            )),
            "{logged}"
        );
        assert!(
            line(&format!(
                "bank account mapped item_id={ITEM_IDENTIFIER} account_id=acc1 \
                 ledger_account=Assets:Bank:Checking import_from=2026-01-01"
            )),
            "{logged}"
        );
        assert!(
            line("bank transactions booked from the inbox booked=1 not_booked=1"),
            "{logged}"
        );
        assert!(
            line("bank transactions ignored ignored=1 not_ignored=1"),
            "{logged}"
        );
        for private in ["12.34", "Corner Shop", "a transfer entered by hand"] {
            assert!(!logged.contains(private), "{private} in {logged}");
        }
    }

    /// 008: an ignored transaction leaves the inbox with its reason, writes
    /// nothing, is not fetched again, and cannot be booked or ignored again.
    ///
    /// Bug-catch: an ignore that only hides a transaction has it fetched back
    /// at the next restart of Plaid's pages, and the bookkeeper sees it again
    /// for good.
    #[tokio::test]
    async fn an_ignored_transaction_is_gone_for_good() {
        let fixture = waiting().await;
        let body = run(
            &fixture.schema,
            Role::Write,
            &ignore(r#"{ transactionId: "t1", reason: "a transfer entered by hand" }"#),
        )
        .await;
        assert_eq!(
            body["data"]["ignoreBankTransactions"][0]["ok"], true,
            "{body}"
        );
        assert!(booked(&operator(&fixture.schema, BOOKED).await, "t1").is_empty());
        let on_disk = crate::bank_inbox::BankInbox::open(fixture._directory.path()).unwrap();
        let ignored = &on_disk.contents().ignored["t1"];
        assert_eq!(
            ignored.reason.as_deref(),
            Some("a transfer entered by hand")
        );
        assert_eq!(ignored.by, "u_0123456789abcdef");

        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                12.34,
                "2026-11-01",
                false,
            )],
            vec![],
            vec![],
        ));
        let body = operator(&fixture.schema, &fetch()).await;
        assert_eq!(
            body["data"]["fetchBankTransactions"]["alreadyInInbox"], 1,
            "{body}"
        );
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(inbox["data"]["bankInbox"]["total"], 1, "only t4: {inbox}");

        let again = run(
            &fixture.schema,
            Role::Write,
            &ignore(r#"{ transactionId: "t1" }"#),
        )
        .await;
        assert_eq!(
            again["data"]["ignoreBankTransactions"][0]["code"],
            "ALREADY_IGNORED"
        );
        let book = run(
            &fixture.schema,
            Role::Write,
            &classify(r#"{ transactionId: "t1", account: "Expenses:Office" }"#),
        )
        .await;
        assert_eq!(
            book["data"]["classifyBankTransactions"][0]["code"],
            "BANK_TRANSACTION_IGNORED"
        );
    }

    /// 008: a waiting transaction the books hold some other way — an entry
    /// carrying its link — is refused and leaves the inbox; booking needs a
    /// write key.
    ///
    /// Bug-catch: booking without a look at the books writes a second entry
    /// for a payment already there.
    #[tokio::test]
    async fn what_the_books_hold_is_not_booked_again() {
        let fixture = waiting().await;
        let by_hand = r#"mutation { appendTransaction(input: { date: "2026-11-01", flag: "*", narration: "by hand", links: ["plaid-t1"], postings: [{ account: "Assets:Bank:Checking", amount: { number: "-12.34", currency: "USD" } }, { account: "Expenses:Office" }] }) { txid } }"#;
        let body = operator(&fixture.schema, by_hand).await;
        assert!(body["errors"].is_null(), "{body}");

        let body = run(
            &fixture.schema,
            Role::Write,
            &classify(r#"{ transactionId: "t1", account: "Expenses:Office" }"#),
        )
        .await;
        assert_eq!(
            body["data"]["classifyBankTransactions"][0]["code"], "ALREADY_BOOKED",
            "{body}"
        );
        assert_eq!(
            booked(&operator(&fixture.schema, BOOKED).await, "t1").len(),
            1
        );
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(
            inbox["data"]["bankInbox"]["total"], 1,
            "t1 left the inbox: {inbox}"
        );

        let read = run(
            &fixture.schema,
            Role::Read,
            &classify(r#"{ transactionId: "t4", account: "Expenses:Office" }"#),
        )
        .await;
        assert_eq!(code(&read), Some("FORBIDDEN"), "{read}");
    }

    /// 008: one transaction listed twice in a call is booked once — the
    /// second refused as booked, though the call read the books before the
    /// first — and a call of more than 200 is refused whole.
    ///
    /// Bug-catch: a booking not remembered until the books are read again
    /// lets the same list book it a second time (the call read the books
    /// before its first booking); no cap lets one call hold the inbox for
    /// thousands of writes.
    #[tokio::test]
    async fn one_transaction_twice_in_a_call_is_booked_once() {
        let fixture = waiting().await;
        let body = run(
            &fixture.schema,
            Role::Write,
            &classify(
                r#"{ transactionId: "t1", account: "Expenses:Office" },
                   { transactionId: "t1", account: "Expenses:Uncategorized" }"#,
            ),
        )
        .await;
        let results = body["data"]["classifyBankTransactions"].as_array().unwrap();
        assert_eq!(results[0]["ok"], true, "{body}");
        assert_eq!(results[1]["code"], "ALREADY_BOOKED");
        assert_eq!(
            booked(&operator(&fixture.schema, BOOKED).await, "t1").len(),
            1
        );

        let many = vec![r#"{ transactionId: "t4", account: "Expenses:Office" }"#; 201].join(",");
        let body = run(&fixture.schema, Role::Write, &classify(&many)).await;
        assert_eq!(code(&body), Some("INVALID_INPUT"), "{body}");
        assert_eq!(
            run(&fixture.schema, Role::Write, INBOX).await["data"]["bankInbox"]["total"],
            1
        );
    }

    /// 008: a transaction booked while a fetch runs — the fetch read the
    /// books before it was booked — is not fetched back into the inbox when
    /// Plaid sends it again.
    ///
    /// Bug-catch: a fetch that knows only the books as they were at its
    /// start puts the transaction back in the inbox, and the bookkeeper books
    /// it a second time.
    #[tokio::test]
    async fn a_transaction_booked_while_a_fetch_runs_is_not_fetched_back() {
        let fixture = waiting().await;
        let syncs = || {
            fixture
                .mock
                .paths()
                .iter()
                .filter(|path| path.as_str() == "/transactions/sync")
                .count()
        };
        let before = syncs();
        fixture
            .mock
            .delay("/transactions/sync", std::time::Duration::from_millis(500));
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                12.34,
                "2026-11-01",
                false,
            )],
            vec![],
            vec![],
        ));
        let schema = fixture.schema.clone();
        let fetching = tokio::spawn(async move { operator(&schema, &fetch()).await });
        while syncs() == before {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let body = run(
            &fixture.schema,
            Role::Write,
            &classify(r#"{ transactionId: "t1", account: "Expenses:Office" }"#),
        )
        .await;
        assert_eq!(
            body["data"]["classifyBankTransactions"][0]["ok"], true,
            "{body}"
        );

        let fetched = fetching.await.unwrap();
        let counts = &fetched["data"]["fetchBankTransactions"];
        assert_eq!(counts["added"], 0, "{fetched}");
        assert_eq!(counts["alreadyBooked"], 1);
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(inbox["data"]["bankInbox"]["total"], 1, "only t4: {inbox}");
    }

    /// 008: what booking checks besides the books — a bank account no longer
    /// mapped is refused and left waiting; an empty narration leaves it out
    /// rather than taking the bank's; a reason too long or with a control
    /// character is refused, the others of the call ignored.
    ///
    /// Bug-catch: booking to the mapping kept at fetch time posts to an
    /// account the operator has since taken off the bank; a bad reason
    /// refusing the whole call loses the bookkeeper's other lines.
    #[tokio::test]
    async fn booking_checks_the_mapping_and_the_text() {
        let fixture = waiting().await;
        let body = run(
            &fixture.schema,
            Role::Write,
            &classify(r#"{ transactionId: "t1", account: "Expenses:Office", narration: " " }"#),
        )
        .await;
        assert_eq!(
            body["data"]["classifyBankTransactions"][0]["ok"], true,
            "{body}"
        );
        let entry = &booked(&operator(&fixture.schema, BOOKED).await, "t1")[0];
        assert!(
            entry["narration"].is_null() || entry["narration"] == "",
            "{entry}"
        );

        let long = "x".repeat(501);
        let body = run(
            &fixture.schema,
            Role::Write,
            &ignore(&format!(
                r#"{{ transactionId: "t4", reason: "{long}" }}, {{ transactionId: "t4", reason: "bell\u0007" }}, {{ transactionId: "zz" }}"#
            )),
        )
        .await;
        let results = body["data"]["ignoreBankTransactions"].as_array().unwrap();
        assert_eq!(results[0]["code"], "INVALID_INPUT", "{body}");
        assert_eq!(results[1]["code"], "INVALID_INPUT");
        assert_eq!(results[2]["code"], "NOT_IN_INBOX");

        let unmap = format!(
            r#"mutation {{ unmapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1") {{ itemId }} }}"#
        );
        let body = operator(&fixture.schema, &unmap).await;
        assert!(body["errors"].is_null(), "{body}");
        let body = run(
            &fixture.schema,
            Role::Write,
            &classify(r#"{ transactionId: "t4", account: "Expenses:Office" }"#),
        )
        .await;
        assert_eq!(
            body["data"]["classifyBankTransactions"][0]["code"], "ACCOUNT_NOT_MAPPED",
            "{body}"
        );
        assert_eq!(
            run(&fixture.schema, Role::Write, INBOX).await["data"]["bankInbox"]["total"],
            1
        );
    }

    /// Each ignored `(id, at)` given its time, through the ledger's own inbox.
    async fn set_ignored_at(
        fixture: &crate::graphql::plaid::tests::Fixture,
        times: &[(&str, &str)],
    ) {
        let plaid = fixture.plaid.clone().expect("Plaid on");
        plaid
            .open_inbox()
            .await
            .expect("open")
            .inbox
            .update(|contents| {
                for (identifier, at) in times {
                    contents.ignored.get_mut(*identifier).expect("ignored").at = (*at).to_owned();
                }
            })
            .expect("written");
    }

    const IGNORED: &str = "{ ignoredBankTransactions { total transactions { transactionId itemId ignoredAt ignoredBy reason transaction { transactionId date amount { number currency } accountId ledgerAccount } } } }";

    fn restore(identifiers: &str) -> String {
        format!(
            "mutation {{ restoreBankTransactions(transactionIds: [{identifiers}]) {{ transactionId ok code message }} }}"
        )
    }

    /// 011 (the UI's api-gaps item 1), as the Excluded tab calls it: what was
    /// ignored is listed, the latest first, with who, when, why and the
    /// transaction as it waited; *Undo* puts one back in the inbox, where it
    /// is booked as any other, and it is listed no more; restoring it twice
    /// is `NOT_IGNORED`; a read key may do neither.
    ///
    /// Bug-catch: WU-R128 (the details not kept on ignore), WU-R129 (the
    /// list oldest first), WU-R130 (a restore that forgets the ignore but
    /// puts nothing back), WU-R134 (the list open to a read key),
    /// WU-R135 (a tie of times ordered against Plaid's id).
    #[tokio::test]
    async fn an_ignored_transaction_is_listed_and_restored() {
        let fixture = waiting().await;
        let body = run(
            &fixture.schema,
            Role::Write,
            &ignore(r#"{ transactionId: "t1", reason: "a transfer" }"#),
        )
        .await;
        assert_eq!(
            body["data"]["ignoreBankTransactions"][0]["ok"], true,
            "{body}"
        );
        let body = run(
            &fixture.schema,
            Role::Write,
            &ignore(r#"{ transactionId: "t4" }"#),
        )
        .await;
        assert_eq!(
            body["data"]["ignoreBankTransactions"][0]["ok"], true,
            "{body}"
        );
        // Both within one second: the same time, so Plaid's id orders them.
        let order = |listed: &Value| -> Vec<String> {
            listed["data"]["ignoredBankTransactions"]["transactions"]
                .as_array()
                .expect("transactions")
                .iter()
                .map(|entry| entry["transactionId"].as_str().expect("id").to_owned())
                .collect()
        };
        set_ignored_at(
            &fixture,
            &[
                ("t1", "2026-11-20T10:00:00Z"),
                ("t4", "2026-11-20T10:00:00Z"),
            ],
        )
        .await;
        assert_eq!(
            order(&run(&fixture.schema, Role::Write, IGNORED).await),
            ["t1", "t4"],
            "a tie by Plaid's id"
        );
        set_ignored_at(&fixture, &[("t4", "2026-11-21T10:00:00Z")]).await;

        let listed = run(&fixture.schema, Role::Write, IGNORED).await;
        let page = &listed["data"]["ignoredBankTransactions"];
        assert_eq!(page["total"], 2, "{listed}");
        assert_eq!(
            page["transactions"][0]["transactionId"], "t4",
            "the latest first"
        );
        let transfer = &page["transactions"][1];
        assert_eq!(transfer["transactionId"], "t1");
        assert_eq!(transfer["reason"], "a transfer");
        assert_eq!(transfer["ignoredBy"], "u_0123456789abcdef");
        assert_eq!(transfer["itemId"], ITEM_IDENTIFIER);
        assert_eq!(
            transfer["transaction"]["amount"],
            json!({ "number": "-12.34", "currency": "USD" }),
            "as it waited: {transfer}"
        );
        assert_eq!(transfer["transaction"]["date"], "2026-11-01");
        assert_eq!(
            transfer["transaction"]["ledgerAccount"],
            "Assets:Bank:Checking"
        );
        let other_bank = run(
            &fixture.schema,
            Role::Write,
            r#"{ ignoredBankTransactions(itemId: "another-bank") { total } }"#,
        )
        .await;
        assert_eq!(other_bank["data"]["ignoredBankTransactions"]["total"], 0);

        let read = run(&fixture.schema, Role::Read, IGNORED).await;
        assert_eq!(code(&read), Some("FORBIDDEN"), "{read}");
        let read = run(&fixture.schema, Role::Read, &restore(r#""t1""#)).await;
        assert_eq!(code(&read), Some("FORBIDDEN"), "{read}");

        let body = run(&fixture.schema, Role::Write, &restore(r#""t1""#)).await;
        assert_eq!(
            body["data"]["restoreBankTransactions"][0]["ok"], true,
            "{body}"
        );
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(
            inbox["data"]["bankInbox"]["total"], 1,
            "t1 waits again: {inbox}"
        );
        assert_eq!(
            inbox["data"]["bankInbox"]["transactions"][0]["amount"]["number"],
            "-12.34"
        );
        let listed = run(&fixture.schema, Role::Write, IGNORED).await;
        assert_eq!(
            listed["data"]["ignoredBankTransactions"]["total"], 1,
            "{listed}"
        );
        let again = run(&fixture.schema, Role::Write, &restore(r#""t1""#)).await;
        assert_eq!(
            again["data"]["restoreBankTransactions"][0]["code"],
            "NOT_IGNORED"
        );

        let book = run(
            &fixture.schema,
            Role::Write,
            &classify(r#"{ transactionId: "t1", account: "Expenses:Office" }"#),
        )
        .await;
        assert_eq!(
            book["data"]["classifyBankTransactions"][0]["ok"], true,
            "{book}"
        );
        assert_eq!(
            booked(&operator(&fixture.schema, BOOKED).await, "t1").len(),
            1
        );
    }

    /// 011 (the UI's item 1): an ignore an older node wrote, which kept no
    /// details, is listed without its transaction and refused `NO_DETAILS`,
    /// staying ignored; and Plaid's changes reach an ignored transaction as
    /// a waiting one — modified, its kept details follow; removed, it leaves
    /// the ignored list.
    ///
    /// Bug-catch: WU-R131 (an old ignore restored as nothing, lost), WU-R132
    /// (Plaid's change not reaching an ignored one), WU-R133 (one Plaid
    /// removed kept as ignored).
    #[tokio::test]
    async fn old_ignores_stay_and_plaid_changes_reach_ignored_ones() {
        let fixture = waiting().await;
        let plaid = fixture.plaid.clone().expect("Plaid on");
        plaid
            .open_inbox()
            .await
            .expect("open")
            .inbox
            .update(|contents| {
                let waiting = contents.waiting.remove("t4").expect("t4 waits");
                contents.ignored.insert(
                    "t4".to_owned(),
                    crate::bank_inbox::IgnoredTransaction {
                        item_identifier: waiting.item_identifier,
                        at: "2026-11-02T09:00:00Z".to_owned(),
                        by: "operator".to_owned(),
                        reason: None,
                        transaction: None,
                    },
                );
            })
            .expect("written as an older node did");
        let listed = run(&fixture.schema, Role::Write, IGNORED).await;
        let old = &listed["data"]["ignoredBankTransactions"]["transactions"][0];
        assert_eq!(old["transactionId"], "t4", "{listed}");
        assert!(old["transaction"].is_null(), "no details kept: {old}");
        let refused = run(&fixture.schema, Role::Write, &restore(r#""t4""#)).await;
        assert_eq!(
            refused["data"]["restoreBankTransactions"][0]["code"], "NO_DETAILS",
            "{refused}"
        );
        let listed = run(&fixture.schema, Role::Write, IGNORED).await;
        assert_eq!(
            listed["data"]["ignoredBankTransactions"]["total"], 1,
            "still ignored"
        );

        let body = run(
            &fixture.schema,
            Role::Write,
            &ignore(r#"{ transactionId: "t1" }"#),
        )
        .await;
        assert_eq!(
            body["data"]["ignoreBankTransactions"][0]["ok"], true,
            "{body}"
        );
        fixture.mock.synchronize_page(page(
            vec![],
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                15.25,
                "2026-11-02",
                false,
            )],
            vec![],
        ));
        let body = operator(&fixture.schema, &fetch()).await;
        assert!(body["errors"].is_null(), "{body}");
        let listed = run(&fixture.schema, Role::Write, IGNORED).await;
        let modified = listed["data"]["ignoredBankTransactions"]["transactions"]
            .as_array()
            .expect("transactions")
            .iter()
            .find(|entry| entry["transactionId"] == "t1")
            .cloned()
            .expect("t1 ignored");
        assert_eq!(
            modified["transaction"]["amount"]["number"], "-15.25",
            "{modified}"
        );
        assert_eq!(modified["transaction"]["date"], "2026-11-02");

        fixture
            .mock
            .synchronize_page(page(vec![], vec![], vec!["t1"]));
        let body = operator(&fixture.schema, &fetch()).await;
        assert!(body["errors"].is_null(), "{body}");
        let listed = run(&fixture.schema, Role::Write, IGNORED).await;
        assert_eq!(
            listed["data"]["ignoredBankTransactions"]["total"], 1,
            "t1 removed by Plaid, t4 left: {listed}"
        );
    }

    /// 011 (found in review): a restore puts back only what can be booked
    /// and what fits. One of a bank since disconnected — its accounts and
    /// mappings gone — is refused `BANK_NOT_CONNECTED` and stays ignored;
    /// with the inbox at its cap, each is refused `BANK_INBOX_FULL` on its own,
    /// not the call as a whole.
    ///
    /// Bug-catch: WU-R136 (a disconnected bank's transaction put back, never
    /// to be booked), WU-R137 (the cap left to the write, which fails the
    /// whole call).
    #[tokio::test]
    async fn a_restore_needs_its_bank_and_room_in_the_inbox() {
        let fixture = waiting().await;
        let body = run(
            &fixture.schema,
            Role::Write,
            &ignore(r#"{ transactionId: "t1" }, { transactionId: "t4" }"#),
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");

        let plaid = fixture.plaid.clone().expect("Plaid on");
        plaid
            .open_inbox()
            .await
            .expect("open")
            .inbox
            .update(|contents| {
                for index in 0..crate::bank_inbox::MAXIMUM_WAITING {
                    let identifier = format!("full-{index}");
                    contents.waiting.insert(
                        identifier.clone(),
                        crate::bank_inbox::tests::waiting(&identifier, "-1.00"),
                    );
                }
            })
            .expect("the inbox filled to its cap");
        // Each answered on its own: one never ignored is still `NOT_IGNORED`
        // beside one refused for room (a call failed whole gives both the
        // inbox's `BANK_INBOX_FULL`).
        let full = run(
            &fixture.schema,
            Role::Write,
            &restore(r#""t1", "never-ignored""#),
        )
        .await;
        let codes: Vec<&str> = full["data"]["restoreBankTransactions"]
            .as_array()
            .unwrap_or_else(|| panic!("{full}"))
            .iter()
            .map(|result| result["code"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(codes, ["BANK_INBOX_FULL", "NOT_IGNORED"], "{full}");
        plaid
            .open_inbox()
            .await
            .expect("open")
            .inbox
            .update(|contents| {
                contents
                    .waiting
                    .retain(|identifier, _| !identifier.starts_with("full-"));
            })
            .expect("emptied");

        let body = operator(
            &fixture.schema,
            &format!(r#"mutation {{ disconnectBank(itemId: "{ITEM_IDENTIFIER}") }}"#),
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");
        let refused = run(&fixture.schema, Role::Write, &restore(r#""t1""#)).await;
        assert_eq!(
            refused["data"]["restoreBankTransactions"][0]["code"], "BANK_NOT_CONNECTED",
            "{refused}"
        );
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(
            inbox["data"]["bankInbox"]["total"], 0,
            "nothing put back: {inbox}"
        );
    }

    /// 011 unit 5b (the UI's item 5), as the Posted tab calls it: the bank
    /// feed's entries of one account are `journalPage(account, linkPrefix:
    /// "plaid-", newestFirst: true)`, newest first with their total, and not
    /// an entry typed by hand, one an invoice links, nor the feed's link on
    /// another account; `^plaid-` as `plaid-`; with `link` both hold;
    /// `journal` filters as its page does; an empty prefix keeps the entries
    /// with any link. A read key.
    ///
    /// Bug-catch: WU-R138 (the prefix ignored), WU-R139 (the prefix matched
    /// as a whole link), WU-R140 (`^` kept on the prefix), WU-R141 (`journal`
    /// dropping it).
    #[tokio::test]
    async fn the_posted_tab_lists_the_bank_feeds_entries_of_an_account() {
        let fixture = waiting().await;
        let body = run(
            &fixture.schema,
            Role::Write,
            &classify(
                r#"{ transactionId: "t1", account: "Expenses:Office", narration: "Paper" },
                   { transactionId: "t4", account: "Expenses:Office", narration: "Refund" }"#,
            ),
        )
        .await;
        for booking in body["data"]["classifyBankTransactions"].as_array().unwrap() {
            assert_eq!(booking["ok"], true, "{body}");
        }
        for (narration, links, from, to) in [
            ("By hand", "[]", "Assets:Bank:Checking", "Expenses:Office"),
            (
                "Invoice paid",
                r#"["inv-1"]"#,
                "Assets:Bank:Checking",
                "Expenses:Office",
            ),
            (
                "Elsewhere",
                r#"["plaid-x9"]"#,
                "Expenses:Uncategorized",
                "Expenses:Office",
            ),
        ] {
            let append = format!(
                r#"mutation {{ appendTransaction(input: {{ date: "2026-11-02", flag: "*", narration: "{narration}", links: {links}, postings: [{{ account: "{from}", amount: {{ number: "-5.00", currency: "USD" }} }}, {{ account: "{to}" }}] }}) {{ txid }} }}"#
            );
            let body = operator(&fixture.schema, &append).await;
            assert!(body["errors"].is_null(), "{body}");
        }
        let posted = |field: &'static str, arguments: &'static str| {
            let schema = &fixture.schema;
            async move {
                let query = if field == "journalPage" {
                    format!(
                        r#"{{ journalPage(account: "Assets:Bank:Checking", newestFirst: true, {arguments}) {{ total entries {{ narration links }} }} }}"#
                    )
                } else {
                    format!(
                        r#"{{ journal(account: "Assets:Bank:Checking", newestFirst: true, {arguments}) {{ narration links }} }}"#
                    )
                };
                let body = run(schema, Role::Read, &query).await;
                assert!(body["errors"].is_null(), "{body}");
                let (entries, total) = if field == "journalPage" {
                    (
                        &body["data"]["journalPage"]["entries"],
                        body["data"]["journalPage"]["total"].as_i64(),
                    )
                } else {
                    (&body["data"]["journal"], None)
                };
                let narrations: Vec<String> = entries
                    .as_array()
                    .unwrap_or_else(|| panic!("{body}"))
                    .iter()
                    .map(|entry| entry["narration"].as_str().unwrap().to_owned())
                    .collect();
                (narrations, total)
            }
        };
        let feed = (vec!["Refund".to_owned(), "Paper".to_owned()], Some(2));
        assert_eq!(
            posted("journalPage", r#"linkPrefix: "plaid-""#).await,
            feed,
            "the feed's two, newest first"
        );
        assert_eq!(
            posted("journalPage", r#"linkPrefix: "^plaid-""#).await,
            feed
        );
        assert_eq!(
            posted(
                "journalPage",
                r#"linkPrefix: "plaid-", limit: 1, offset: 1"#
            )
            .await,
            (vec!["Paper".to_owned()], Some(2)),
            "the total is the filters', whatever the page"
        );
        assert_eq!(
            posted("journalPage", r#"linkPrefix: "plaid-", link: "plaid-t1""#).await,
            (vec!["Paper".to_owned()], Some(1)),
            "with link, both hold"
        );
        assert_eq!(
            posted("journal", r#"linkPrefix: "plaid-""#).await,
            (feed.0.clone(), None),
            "journal filters as its page does"
        );
        assert_eq!(
            posted("journalPage", r#"linkPrefix: """#).await,
            (
                vec![
                    "Refund".to_owned(),
                    "Invoice paid".to_owned(),
                    "Paper".to_owned()
                ],
                Some(3)
            ),
            "an empty prefix keeps the entries with any link"
        );
        assert_eq!(
            posted("journalPage", "limit: 100").await.1,
            Some(4),
            "no prefix keeps every entry of the account"
        );
    }

    /// 011 unit 2d (the UI's item 2), as the account cards and the table call
    /// it: `bankInbox(accountId:)` gives one account's page and total, with
    /// how many wait in each account beside it — of every bank, or of
    /// `itemId`'s — whatever account was asked for; an account with none
    /// waiting is left out. `ignoredBankTransactions(accountId:)` gives one
    /// account's ignored; an ignore an older node wrote, which kept no
    /// account, is listed by its bank only.
    ///
    /// Bug-catch: WU-R142 (`accountId` ignored), WU-R143 (the counts narrowed
    /// to the account asked for), WU-R144 (`itemId` ignored, the counts
    /// with it), WU-R145 (the ignored list's `accountId` ignored), WU-R146 (an
    /// old ignore listed under every account).
    #[tokio::test]
    async fn the_inbox_answers_by_bank_account() {
        let fixture = waiting().await;
        // t1 and t4 wait in acc1; t3 in the same bank's acc2; t9 in another
        // bank's acc9; t8, of that bank, was ignored by an older node.
        let plaid = fixture.plaid.clone().expect("Plaid on");
        plaid
            .open_inbox()
            .await
            .expect("open")
            .inbox
            .update(|contents| {
                let first = contents.waiting["t1"].clone();
                let elsewhere = |identifier: &str, item: &str, account: &str| InboxTransaction {
                    transaction_identifier: identifier.to_owned(),
                    item_identifier: item.to_owned(),
                    account_identifier: account.to_owned(),
                    ..first.clone()
                };
                contents
                    .waiting
                    .insert("t3".to_owned(), elsewhere("t3", ITEM_IDENTIFIER, "acc2"));
                contents
                    .waiting
                    .insert("t9".to_owned(), elsewhere("t9", "item2", "acc9"));
                contents.ignored.insert(
                    "t8".to_owned(),
                    IgnoredTransaction {
                        item_identifier: "item2".to_owned(),
                        at: "2026-11-01T00:00:00Z".to_owned(),
                        by: "operator".to_owned(),
                        reason: None,
                        transaction: None,
                    },
                );
            })
            .expect("written");

        let inbox = |arguments: String| {
            let schema = &fixture.schema;
            async move {
                let query = format!(
                    "{{ bankInbox({arguments}) {{ total transactions {{ transactionId }} waitingByAccount {{ itemId accountId waiting }} }} }}"
                );
                let body = run(schema, Role::Write, &query).await;
                assert!(body["errors"].is_null(), "{body}");
                let page = &body["data"]["bankInbox"];
                let identifiers: Vec<String> = page["transactions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|entry| entry["transactionId"].as_str().unwrap().to_owned())
                    .collect();
                (
                    identifiers,
                    page["total"].clone(),
                    page["waitingByAccount"].clone(),
                )
            }
        };
        let count = |item: &str, account: &str, waiting: usize| json!({ "itemId": item, "accountId": account, "waiting": waiting });
        let every_account = json!([
            count(ITEM_IDENTIFIER, "acc1", 2),
            count(ITEM_IDENTIFIER, "acc2", 1),
            count("item2", "acc9", 1),
        ]);
        assert_eq!(
            inbox(r#"accountId: "acc1""#.to_owned()).await,
            (
                vec!["t1".to_owned(), "t4".to_owned()],
                json!(2),
                every_account.clone()
            ),
            "one account's page and total, every account's count"
        );
        assert_eq!(
            inbox(format!(r#"itemId: "{ITEM_IDENTIFIER}", accountId: "acc2""#)).await,
            (
                vec!["t3".to_owned()],
                json!(1),
                json!([
                    count(ITEM_IDENTIFIER, "acc1", 2),
                    count(ITEM_IDENTIFIER, "acc2", 1)
                ])
            ),
            "with itemId, that bank's counts"
        );
        assert_eq!(
            inbox(r#"itemId: "item2", accountId: "acc1""#.to_owned()).await,
            (Vec::new(), json!(0), json!([count("item2", "acc9", 1)])),
            "both hold"
        );
        assert_eq!(inbox("first: 1".to_owned()).await.1, json!(4));

        let body = run(
            &fixture.schema,
            Role::Write,
            &ignore(r#"{ transactionId: "t3" }"#),
        )
        .await;
        assert_eq!(
            body["data"]["ignoreBankTransactions"][0]["ok"], true,
            "{body}"
        );
        assert_eq!(
            inbox("first: 200".to_owned()).await.2,
            json!([count(ITEM_IDENTIFIER, "acc1", 2), count("item2", "acc9", 1)]),
            "an account with none waiting is left out"
        );

        let ignored = |arguments: &'static str| {
            let schema = &fixture.schema;
            async move {
                let query = format!(
                    "{{ ignoredBankTransactions({arguments}) {{ total transactions {{ transactionId }} }} }}"
                );
                let body = run(schema, Role::Write, &query).await;
                assert!(body["errors"].is_null(), "{body}");
                let page = &body["data"]["ignoredBankTransactions"];
                let identifiers: Vec<String> = page["transactions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|entry| entry["transactionId"].as_str().unwrap().to_owned())
                    .collect();
                (identifiers, page["total"].as_i64().unwrap())
            }
        };
        assert_eq!(
            ignored(r#"accountId: "acc2""#).await,
            (vec!["t3".to_owned()], 1)
        );
        assert_eq!(
            ignored(r#"accountId: "acc1""#).await,
            (Vec::new(), 0),
            "another account's ignore is not listed"
        );
        assert_eq!(
            ignored(r#"accountId: "acc9""#).await,
            (Vec::new(), 0),
            "an old ignore kept no account"
        );
        assert_eq!(
            ignored(r#"itemId: "item2""#).await,
            (vec!["t8".to_owned()], 1),
            "it is listed by its bank"
        );
        assert_eq!(ignored("first: 200").await.1, 2);
    }

    /// 017 unit 4, as the banking screen calls it for one ledger account:
    /// `bankInbox(ledgerAccount:)` gives the rows of the bank accounts
    /// mapped to it now, with every account's count beside them whatever
    /// was asked for, each saying its ledger account (null: not mapped). A
    /// ledger account no bank account is mapped to has no rows.
    /// `ignoredBankTransactions(ledgerAccount:)` likewise; an ignore that
    /// kept no transaction is listed by none. A feed's row has its `itemId`
    /// and `accountId`, as before.
    ///
    /// Bug-catch: IM-R60 (`ledgerAccount` ignored by the inbox), IM-R61 (the
    /// counts narrowed to the ledger account asked for), IM-R62 (a count
    /// without its ledger account), IM-R63 (`ledgerAccount` ignored by the
    /// ignored list).
    #[tokio::test]
    async fn the_inbox_answers_by_ledger_account() {
        const CHECKING: &str = "Assets:Bank:Checking";
        let fixture = waiting().await;
        // t1 and t4 wait in acc1, mapped to the checking account; t3 in
        // acc2, mapped to nothing; t8 was ignored by an older node.
        let plaid = fixture.plaid.clone().expect("Plaid on");
        plaid
            .open_inbox()
            .await
            .expect("open")
            .inbox
            .update(|contents| {
                let unmapped = InboxTransaction {
                    transaction_identifier: "t3".to_owned(),
                    account_identifier: "acc2".to_owned(),
                    ..contents.waiting["t1"].clone()
                };
                contents.waiting.insert("t3".to_owned(), unmapped);
                contents.ignored.insert(
                    "t8".to_owned(),
                    IgnoredTransaction {
                        item_identifier: ITEM_IDENTIFIER.to_owned(),
                        at: "2026-11-01T00:00:00Z".to_owned(),
                        by: "operator".to_owned(),
                        reason: None,
                        transaction: None,
                    },
                );
            })
            .expect("written");

        let inbox = |ledger_account: &'static str| {
            let schema = &fixture.schema;
            async move {
                let query = format!(
                    "{{ bankInbox(ledgerAccount: \"{ledger_account}\") {{ total \
                     transactions {{ transactionId itemId accountId ledgerAccount }} \
                     waitingByAccount {{ itemId accountId ledgerAccount waiting }} }} }}"
                );
                let body = run(schema, Role::Write, &query).await;
                assert!(body["errors"].is_null(), "{body}");
                body["data"]["bankInbox"].clone()
            }
        };
        let row = |identifier: &str| {
            json!({ "transactionId": identifier, "itemId": ITEM_IDENTIFIER,
                "accountId": "acc1", "ledgerAccount": CHECKING })
        };
        let counts = json!([
            { "itemId": ITEM_IDENTIFIER, "accountId": "acc1", "ledgerAccount": CHECKING,
              "waiting": 2 },
            { "itemId": ITEM_IDENTIFIER, "accountId": "acc2", "ledgerAccount": null,
              "waiting": 1 },
        ]);
        let of_checking = json!({ "total": 2, "transactions": [row("t1"), row("t4")],
            "waitingByAccount": counts });
        assert_eq!(inbox(CHECKING).await, of_checking);
        let of_another = json!({ "total": 0, "transactions": [], "waitingByAccount": counts });
        assert_eq!(inbox("Expenses:Office").await, of_another);

        let both = ignore(r#"{ transactionId: "t4" }, { transactionId: "t3" }"#);
        let body = run(&fixture.schema, Role::Write, &both).await;
        assert_eq!(
            body["data"]["ignoreBankTransactions"][1]["ok"], true,
            "{body}"
        );
        let ignored = |arguments: &'static str| {
            let schema = &fixture.schema;
            async move {
                let query = format!(
                    "{{ ignoredBankTransactions({arguments}) {{ total \
                     transactions {{ transactionId itemId }} }} }}"
                );
                let body = run(schema, Role::Write, &query).await;
                assert!(body["errors"].is_null(), "{body}");
                body["data"]["ignoredBankTransactions"].clone()
            }
        };
        let of_checking = json!({ "total": 1, "transactions": [
            { "transactionId": "t4", "itemId": ITEM_IDENTIFIER }] });
        assert_eq!(
            ignored(r#"ledgerAccount: "Assets:Bank:Checking""#).await,
            of_checking
        );
        assert_eq!(ignored("first: 200").await["total"], 3);
    }

    /// 017 unit 5a, on a server with a bank connected: a statement's rows
    /// wait beside the bank feed's, in one list by date, each saying where
    /// it came from; an account's two kinds are counted apart, the
    /// statement's with no bank ids. A bank asked for leaves the statement's
    /// rows out; the ledger account gives both. One call ignores a row of
    /// each, and one puts both back.
    ///
    /// Bug-catch: IM-R91 (a statement's rows not sorted among the feed's),
    /// IM-R80 (a statement's row can't be ignored), IM-R81 (nor put back),
    /// IM-R110 (a bank feed's rows listed for the statements), IM-R111 (a
    /// bank feed's ignored rows listed for the statements).
    #[tokio::test]
    async fn a_statements_rows_wait_beside_the_feeds() {
        const CHECKING: &str = "Assets:Bank:Checking";
        let fixture = waiting().await;
        let upload = format!(
            "mutation {{ uploadBankStatement(ledgerAccount: \"{CHECKING}\", name: \"nov.csv\", \
             rows: [{{ date: \"2026-11-02\", amount: \"-3.00\", currency: \"USD\", \
             description: \"FEE\" }}]) {{ id added }} }}"
        );
        let body = run(&fixture.schema, Role::Write, &upload).await;
        assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");

        let inbox = |arguments: &'static str| {
            let schema = &fixture.schema;
            async move {
                let query = format!(
                    "{{ bankInbox{arguments} {{ total transactions {{ transactionId source date }} \
                     waitingByAccount {{ itemId accountId ledgerAccount waiting }} }} }}"
                );
                let body = run(schema, Role::Write, &query).await;
                assert!(body["errors"].is_null(), "{body}");
                body["data"]["bankInbox"].clone()
            }
        };
        let page = inbox("").await;
        let rows = page["transactions"].as_array().expect("rows");
        let listed: Vec<(&str, &str)> = rows
            .iter()
            .map(|row| {
                let source = row["source"].as_str().expect("a source");
                (source, row["date"].as_str().expect("a date"))
            })
            .collect();
        let by_date = [
            ("FEED", "2026-11-01"),
            ("FILE", "2026-11-02"),
            ("FEED", "2026-11-03"),
        ];
        assert_eq!(listed, by_date, "{page}");
        let counts = json!([
            { "itemId": ITEM_IDENTIFIER, "accountId": "acc1", "ledgerAccount": CHECKING,
              "waiting": 2 },
            { "itemId": null, "accountId": null, "ledgerAccount": CHECKING, "waiting": 1 },
        ]);
        assert_eq!(page["waitingByAccount"], counts, "{page}");
        let of_the_account = inbox(r#"(ledgerAccount: "Assets:Bank:Checking")"#).await;
        assert_eq!(of_the_account["total"], 3);
        let of_the_bank = inbox(r#"(itemId: "item-1")"#).await;
        assert_eq!(of_the_bank["total"], 0);
        // By source, with every count beside either.
        for (source, rows) in [("(source: FEED)", 2), ("(source: FILE)", 1)] {
            let page = inbox(source).await;
            assert_eq!(
                json!([page["total"], page["waitingByAccount"]]),
                json!([rows, counts]),
                "{source}"
            );
        }
        let item = format!(
            r#"{{ bankInbox(itemId: "{ITEM_IDENTIFIER}") {{ total waitingByAccount {{ waiting }} }} }}"#
        );
        let body = run(&fixture.schema, Role::Write, &item).await;
        let of_the_bank = json!({ "total": 2, "waitingByAccount": [{ "waiting": 2 }] });
        assert_eq!(body["data"]["bankInbox"], of_the_bank, "{body}");

        // One call for a row of each kind.
        let file_row = rows[1]["transactionId"].as_str().expect("an id");
        let both = format!(r#"{{ transactionId: "t1" }}, {{ transactionId: "{file_row}" }}"#);
        let body = run(&fixture.schema, Role::Write, &ignore(&both)).await;
        let done: Vec<bool> = body["data"]["ignoreBankTransactions"]
            .as_array()
            .unwrap_or_else(|| panic!("{body}"))
            .iter()
            .map(|booking| booking["ok"] == true)
            .collect();
        assert_eq!(done, [true, true], "{body}");
        assert_eq!(inbox("").await["total"], 1);
        let ignored = format!(
            "{{ ignoredBankTransactions(ledgerAccount: \"{CHECKING}\") {{ total \
             transactions {{ transaction {{ source }} }} }} }}"
        );
        let body = run(&fixture.schema, Role::Write, &ignored).await;
        assert_eq!(
            body["data"]["ignoredBankTransactions"]["total"], 2,
            "{body}"
        );
        let of_the_statements = "{ ignoredBankTransactions(source: FILE) { total } }";
        let body = run(&fixture.schema, Role::Write, of_the_statements).await;
        assert_eq!(
            body["data"]["ignoredBankTransactions"]["total"], 1,
            "{body}"
        );
        let restore = format!(
            r#"mutation {{ restoreBankTransactions(transactionIds: ["t1", "{file_row}"]) {{ ok }} }}"#
        );
        let body = run(&fixture.schema, Role::Write, &restore).await;
        let restored = json!([{ "ok": true }, { "ok": true }]);
        assert_eq!(body["data"]["restoreBankTransactions"], restored, "{body}");
        assert_eq!(inbox("").await["total"], 3);
    }

    /// 017 unit 5b, on a server with a bank connected: a statement's entry
    /// needs no bank. Booked for an account no bank is mapped to, it is
    /// deleted as any entry, and its row is back among the statements'
    /// rows; a bank feed's entry on such an account is still refused.
    ///
    /// Bug-catch: IM-R109 (a statement's entry refused for want of a bank).
    #[tokio::test]
    async fn a_statements_entry_needs_no_bank() {
        let fixture = waiting().await;
        let upload = "mutation { uploadBankStatement(ledgerAccount: \"Expenses:Office\", \
            name: \"cash.csv\", rows: [{ date: \"2026-11-02\", amount: \"-3.00\", \
            currency: \"USD\", description: \"FEE\" }]) { id } }";
        let body = run(&fixture.schema, Role::Write, upload).await;
        assert!(body["errors"].is_null(), "{body}");
        let inbox = "{ bankInbox(source: FILE) { total transactions { transactionId } } }";
        let body = run(&fixture.schema, Role::Write, inbox).await;
        let row = body["data"]["bankInbox"]["transactions"][0]["transactionId"].clone();
        let row = row.as_str().unwrap_or_else(|| panic!("{body}"));
        let item = format!(r#"{{ transactionId: "{row}", account: "Assets:Bank:Checking" }}"#);
        let body = run(&fixture.schema, Role::Write, &classify(&item)).await;
        let booked = &body["data"]["classifyBankTransactions"][0];
        assert_eq!(booked["ok"], true, "{body}");
        let entry = booked["txid"].as_str().expect("a txid");
        let delete = format!(
            r#"mutation {{ deleteTransactions(items: [{{ txid: "{entry}" }}]) {{ ok code bankOutcome }} }}"#
        );
        let body = run(&fixture.schema, Role::Write, &delete).await;
        let back = json!({ "ok": true, "code": null, "bankOutcome": "IN_INBOX" });
        assert_eq!(body["data"]["deleteTransactions"][0], back, "{body}");
        let body = run(&fixture.schema, Role::Write, inbox).await;
        assert_eq!(body["data"]["bankInbox"]["total"], 1, "{body}");
    }

    /// 017 unit 5b: a bank feed's rows booked by a call stay answered as
    /// booked when the statements' rows can't be opened for the rest of it
    /// (here: the ledger is stopping). The rest is answered as the feed
    /// answered it.
    ///
    /// Bug-catch: IM-R115 (a call that booked from the feed answered as an
    /// error).
    #[tokio::test]
    async fn a_feeds_bookings_stand_when_the_statements_cant_be_opened() {
        let fixture = waiting().await;
        let statements = {
            let service = fixture.ledger.read().await;
            crate::statement_inbox::Statements::beside(service.file_path())
        };
        statements.close().await;
        let items = r#"{ transactionId: "t1", account: "Expenses:Office" },
            { transactionId: "nothing", account: "Expenses:Office" }"#;
        let body = run(&fixture.schema, Role::Write, &classify(items)).await;
        statements.reopen().await;
        assert!(body["errors"].is_null(), "{body}");
        let bookings = &body["data"]["classifyBankTransactions"];
        assert_eq!(
            json!([bookings[0]["ok"], bookings[1]["code"]]),
            json!([true, "NOT_IN_INBOX"]),
            "{body}"
        );
    }

    /// 017 unit 5c, on a server with a bank connected: the same payment
    /// come by the bank feed and by a statement waits twice, and each row is
    /// marked with the other; asked for one bank's rows too. Once one is
    /// booked, the other is marked with that entry.
    ///
    /// A bank's transaction alike another booked is another payment. A bank
    /// account mapped to nothing has its rows compared with nothing. A
    /// bank's page stands when the statements' rows can't be opened.
    ///
    /// Bug-catch: IM-R121 (rows of the two kinds alike not marked), IM-R124
    /// (a bank's rows not compared with the statements'), IM-R128 (a bank's
    /// transaction marked for another of the bank's), IM-R129 (a bank's
    /// page refused when the statements' rows can't be opened).
    #[tokio::test]
    async fn the_same_payment_by_the_feed_and_by_a_statement_is_marked() {
        const CHECKING: &str = "Assets:Bank:Checking";
        let fixture = waiting().await;
        // t1 is 12.34 out of the checking account on 2026-11-01.
        let upload = format!(
            "mutation {{ uploadBankStatement(ledgerAccount: \"{CHECKING}\", name: \"nov.csv\", \
             rows: [{{ date: \"2026-11-01\", amount: \"-12.34\", currency: \"USD\", \
             description: \"SHOP\" }}]) {{ added }} }}"
        );
        let body = run(&fixture.schema, Role::Write, &upload).await;
        assert_eq!(body["data"]["uploadBankStatement"]["added"], 1, "{body}");
        let inbox = |arguments: String| {
            let schema = &fixture.schema;
            async move {
                let query = format!(
                    "{{ bankInbox{arguments} {{ transactions {{ transactionId source \
                     possibleDuplicate {{ txid transactionId }} }} }} }}"
                );
                let body = run(schema, Role::Write, &query).await;
                assert!(body["errors"].is_null(), "{body}");
                body["data"]["bankInbox"]["transactions"].clone()
            }
        };
        let rows = inbox(String::new()).await;
        let of = |source: &str| {
            let rows = rows.as_array().expect("rows").iter();
            let mut of_it = rows.filter(|row| row["source"] == source);
            of_it.next().expect("a row").clone()
        };
        let (from_the_feed, from_the_file) = (of("FEED"), of("FILE"));
        let file_row = from_the_file["transactionId"].as_str().expect("an id");
        assert_eq!(from_the_feed["transactionId"], "t1", "{rows}");
        let the_file = json!({ "txid": null, "transactionId": file_row });
        assert_eq!(from_the_feed["possibleDuplicate"], the_file, "{rows}");
        let the_feed = json!({ "txid": null, "transactionId": "t1" });
        assert_eq!(from_the_file["possibleDuplicate"], the_feed, "{rows}");
        // t4, 200.00 in, looks like nothing.
        assert_eq!(rows[2]["possibleDuplicate"], Value::Null, "{rows}");
        // One bank's rows: the statement's row isn't listed, and still
        // counts.
        let of_the_bank = inbox(format!(r#"(itemId: "{ITEM_IDENTIFIER}")"#)).await;
        assert_eq!(
            of_the_bank[0]["possibleDuplicate"], the_file,
            "{of_the_bank}"
        );

        // A second transaction of the bank's alike t4, booked: t4 is
        // another payment, and looks like nothing. Nor does a row of a bank
        // account mapped to nothing.
        let alike = format!(
            "mutation {{ appendTransaction(input: {{ date: \"2026-11-03\", narration: \"In\", \
             links: [\"plaid-another\"], postings: [\
             {{ account: \"{CHECKING}\", amount: {{ number: \"200.00\", currency: \"USD\" }} }}, \
             {{ account: \"Expenses:Office\" }}] }}) {{ txid }} }}"
        );
        let body = run(&fixture.schema, Role::Write, &alike).await;
        assert!(body["errors"].is_null(), "{body}");
        let plaid = fixture.plaid.clone().expect("Plaid on");
        let unmapped = |contents: &mut crate::bank_inbox::InboxContents| {
            let row = InboxTransaction {
                transaction_identifier: "t3".to_owned(),
                account_identifier: "acc2".to_owned(),
                ..contents.waiting["t1"].clone()
            };
            contents.waiting.insert("t3".to_owned(), row);
        };
        let mut open = plaid.open_inbox().await.expect("open");
        open.inbox.update(unmapped).expect("written");
        drop(open);
        let rows = inbox(String::new()).await;
        // By id: two rows of one day are in the order of their ids, and a
        // statement's is the node's own making.
        let looks: std::collections::BTreeMap<String, bool> = rows
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| {
                let identifier = row["transactionId"].as_str().expect("an id");
                (identifier.to_owned(), row["possibleDuplicate"].is_null())
            })
            .collect();
        let neither = [("t1", false), ("t3", true), (file_row, false), ("t4", true)];
        let neither = neither.map(|(identifier, nothing)| (identifier.to_owned(), nothing));
        assert_eq!(looks, std::collections::BTreeMap::from(neither), "{rows}");
        // The statements' rows can't be opened: a bank's page stands, its
        // rows compared with the books alone.
        let statements = {
            let service = fixture.ledger.read().await;
            crate::statement_inbox::Statements::beside(service.file_path())
        };
        statements.close().await;
        let of_the_bank = inbox(format!(r#"(itemId: "{ITEM_IDENTIFIER}")"#)).await;
        statements.reopen().await;
        assert_eq!(
            of_the_bank[0]["possibleDuplicate"],
            Value::Null,
            "{of_the_bank}"
        );

        // The statement's row booked: the feed's looks like that entry.
        let item = format!(r#"{{ transactionId: "{file_row}", account: "Expenses:Office" }}"#);
        let body = run(&fixture.schema, Role::Write, &classify(&item)).await;
        let entry = body["data"]["classifyBankTransactions"][0]["txid"].clone();
        assert!(entry.is_string(), "{body}");
        let rows = inbox(String::new()).await;
        let the_entry = json!({ "txid": entry, "transactionId": null });
        assert_eq!(rows[0]["possibleDuplicate"], the_entry, "{rows}");
    }

    // ── Splitting a bank transaction (011 unit 4b) ────────────────────────

    fn split(items: &str) -> String {
        format!(
            "mutation {{ classifyBankTransactions(items: [{items}]) {{ transactionId ok txid code message notOpen {{ account openedOn }} }} }}"
        )
    }

    async fn open_on(fixture: &crate::graphql::plaid::tests::Fixture, account: &str, date: &str) {
        let body = operator(
            &fixture.schema,
            &format!(r#"mutation {{ openAccount(name: "{account}", date: "{date}") }}"#),
        )
        .await;
        assert_eq!(body["data"]["openAccount"], true, "{body}");
    }

    const SPLIT_BOOKED: &str = "{ journal { links narration postings { account amount { number currency } metadata { key value } } } }";

    /// 011 unit 4b: a split books one entry: the bank's posting, then a
    /// posting a line, in the order given, each line's amount (the bank's
    /// sign) negated, with its own metadata; a refund line and one account on
    /// two lines are fine; the transaction leaves the inbox.
    ///
    /// Bug-catch: WU-R213 (a line's amount not negated, so the entry doesn't
    /// balance and nothing books), WU-R214 (a line's metadata dropped).
    #[tokio::test]
    async fn a_split_books_one_entry_with_a_posting_a_line() {
        let fixture = waiting().await;
        open_on(&fixture, "Expenses:Meals", "2026-01-01").await;
        let body = run(
            &fixture.schema,
            Role::Write,
            &split(
                r#"{ transactionId: "t1", narration: "Paper and lunch", lines: [
                    { account: "Expenses:Office", amount: "-10.00", metadata: [{ key: "ui-memo", value: "paper" }] },
                    { account: "Expenses:Meals", amount: "-3.34" },
                    { account: "Expenses:Office", amount: "1.00" }
                ] }"#,
            ),
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");
        assert_eq!(
            body["data"]["classifyBankTransactions"][0]["ok"], true,
            "{body}"
        );

        let journal = operator(&fixture.schema, SPLIT_BOOKED).await;
        let entries = booked(&journal, "t1");
        assert_eq!(entries.len(), 1, "{journal}");
        assert_eq!(entries[0]["narration"], "Paper and lunch", "{journal}");
        let postings: Vec<(String, String, Value)> = entries[0]["postings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|posting| {
                (
                    posting["account"].as_str().unwrap().to_owned(),
                    posting["amount"]["number"].as_str().unwrap().to_owned(),
                    posting["metadata"].clone(),
                )
            })
            .collect();
        let none = json!([]);
        assert_eq!(
            postings,
            [
                (
                    "Assets:Bank:Checking".to_owned(),
                    "-12.34".to_owned(),
                    none.clone()
                ),
                (
                    "Expenses:Office".to_owned(),
                    "10.00".to_owned(),
                    json!([{ "key": "ui-memo", "value": "paper" }])
                ),
                ("Expenses:Meals".to_owned(), "3.34".to_owned(), none.clone()),
                ("Expenses:Office".to_owned(), "-1.00".to_owned(), none),
            ],
            "{journal}"
        );
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(inbox["data"]["bankInbox"]["total"], 1, "{inbox}");
    }

    /// 011 unit 4b: a split that is malformed or doesn't add up is refused,
    /// `INVALID_INPUT`, and writes nothing: both an account and lines, or
    /// neither; no lines; 101 lines; a zero line; a line on the bank's own
    /// account; a line's key the line rule refuses; lines a cent short (the
    /// message gives the difference). The transaction still waits.
    ///
    /// Bug-catch: WU-R215 (lines that don't add up let through, so the
    /// ledger's elision or balance check decides), WU-R216 (a zero line
    /// booked), WU-R217 (more than 100 lines taken), WU-R220 (a line on the
    /// bank's own account booked), WU-R221 (a line's keys not checked).
    #[tokio::test]
    async fn a_split_that_is_wrong_writes_nothing() {
        let fixture = waiting().await;
        // 101 lines that add up, so only the count refuses them.
        let mut many: Vec<String> = (0..100)
            .map(|_| r#"{ account: "Expenses:Office", amount: "-0.12" }"#.to_owned())
            .collect();
        many.push(r#"{ account: "Expenses:Office", amount: "-0.34" }"#.to_owned());
        let cases = [
            (
                r#"account: "Expenses:Office", lines: [{ account: "Expenses:Office", amount: "-12.34" }]"#
                    .to_owned(),
                "not both",
            ),
            (String::new(), "an account"),
            ("lines: []".to_owned(), "1 to 100 lines"),
            (format!("lines: [{}]", many.join(", ")), "1 to 100 lines"),
            (
                r#"lines: [{ account: "Expenses:Office", amount: "-12.34" }, { account: "Expenses:Office", amount: "0" }]"#
                    .to_owned(),
                "zero",
            ),
            (
                r#"lines: [{ account: "Assets:Bank:Checking", amount: "-12.34" }]"#.to_owned(),
                "the bank's own account",
            ),
            (
                r#"lines: [{ account: "Expenses:Office", amount: "-12.34", metadata: [{ key: "memo", value: "x" }] }]"#
                    .to_owned(),
                "line 1",
            ),
            (
                r#"lines: [{ account: "Expenses:Office", amount: "-12.33" }]"#.to_owned(),
                "a difference of -0.01",
            ),
        ];
        for (fields, says) in cases {
            let separator = if fields.is_empty() { "" } else { ", " };
            let body = run(
                &fixture.schema,
                Role::Write,
                &split(&format!(r#"{{ transactionId: "t1"{separator}{fields} }}"#)),
            )
            .await;
            assert!(body["errors"].is_null(), "{body}");
            let result = &body["data"]["classifyBankTransactions"][0];
            assert_eq!(result["code"], "INVALID_INPUT", "{fields}: {body}");
            assert!(
                result["message"].as_str().unwrap().contains(says),
                "{fields}: {body}"
            );
        }
        assert!(booked(&operator(&fixture.schema, BOOKED).await, "t1").is_empty());
        let inbox = run(&fixture.schema, Role::Write, INBOX).await;
        assert_eq!(inbox["data"]["bankInbox"]["total"], 2, "{inbox}");
    }

    /// 011 unit 4b: one refusal names every account not open yet on the
    /// transaction's date, the bank side's first, each once, with its first
    /// `open` (null for one never opened); once each is opened earlier, the
    /// split books. The one-account booking names both its sides the same
    /// way. An account closed by then is not named: the ledger refuses it,
    /// `ACCOUNT_CLOSED`, as before.
    ///
    /// Bug-catch: WU-R218 (the bank side left out of the check, so the
    /// ledger refuses it with nothing named), WU-R219 (a closed account named
    /// as not open, though the ledger may take it), WU-R222 (an account on two
    /// lines named twice).
    #[tokio::test]
    async fn every_account_not_open_is_named_at_once() {
        let fixture = waiting().await;
        // History older than the bank side's account: imported from before it
        // opened, as a bank feed's often is.
        let body = operator(
            &fixture.schema,
            &format!(
                r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1", ledgerAccount: "Assets:Bank:Checking", importFrom: "2025-12-01") {{ itemId }} }}"#
            ),
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t9",
                "acc1",
                12.34,
                "2025-12-15",
                false,
            )],
            vec![],
            vec![],
        ));
        let body = operator(&fixture.schema, &fetch()).await;
        assert_eq!(body["data"]["fetchBankTransactions"]["added"], 1, "{body}");
        open_on(&fixture, "Expenses:Late", "2026-12-01").await;

        let lines = r#"{ transactionId: "t9", lines: [
            { account: "Expenses:Late", amount: "-2" },
            { account: "Expenses:Nowhere", amount: "-7.34" },
            { account: "Expenses:Late", amount: "-3" }
        ] }"#;
        let body = run(&fixture.schema, Role::Write, &split(lines)).await;
        let result = &body["data"]["classifyBankTransactions"][0];
        assert_eq!(result["code"], "ACCOUNT_NOT_OPEN", "{body}");
        assert_eq!(
            result["notOpen"],
            json!([
                { "account": "Assets:Bank:Checking", "openedOn": "2026-01-01" },
                { "account": "Expenses:Late", "openedOn": "2026-12-01" },
                { "account": "Expenses:Nowhere", "openedOn": null },
            ]),
            "{body}"
        );

        let one = run(
            &fixture.schema,
            Role::Write,
            &split(r#"{ transactionId: "t9", account: "Expenses:Late" }"#),
        )
        .await;
        assert_eq!(
            one["data"]["classifyBankTransactions"][0]["notOpen"],
            json!([
                { "account": "Assets:Bank:Checking", "openedOn": "2026-01-01" },
                { "account": "Expenses:Late", "openedOn": "2026-12-01" },
            ]),
            "the one-account booking names both sides: {one}"
        );

        // A closed account is the ledger's to refuse, as before: not named,
        // since opening it earlier wouldn't help.
        open_on(&fixture, "Expenses:Shut", "2026-01-01").await;
        let body = operator(
            &fixture.schema,
            r#"mutation { closeAccount(name: "Expenses:Shut", date: "2026-06-01") }"#,
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");
        let closed = run(
            &fixture.schema,
            Role::Write,
            &split(r#"{ transactionId: "t1", account: "Expenses:Shut" }"#),
        )
        .await;
        let result = &closed["data"]["classifyBankTransactions"][0];
        assert_eq!(result["code"], "ACCOUNT_CLOSED", "{closed}");
        assert_eq!(result["notOpen"], json!([]), "{closed}");
        // Beside an account not open, a closed one is still not named.
        let both = run(
            &fixture.schema,
            Role::Write,
            &split(
                r#"{ transactionId: "t1", lines: [
                    { account: "Expenses:Nowhere", amount: "-2" },
                    { account: "Expenses:Shut", amount: "-10.34" }
                ] }"#,
            ),
        )
        .await;
        let result = &both["data"]["classifyBankTransactions"][0];
        assert_eq!(result["code"], "ACCOUNT_NOT_OPEN", "{both}");
        assert_eq!(
            result["notOpen"],
            json!([{ "account": "Expenses:Nowhere", "openedOn": null }]),
            "{both}"
        );

        for account in ["Assets:Bank:Checking", "Expenses:Late"] {
            let body = operator(
                &fixture.schema,
                &format!(
                    r#"mutation {{ openAccountEarlier(name: "{account}", date: "2025-12-01") }}"#
                ),
            )
            .await;
            assert_eq!(body["data"]["openAccountEarlier"], true, "{body}");
        }
        open_on(&fixture, "Expenses:Nowhere", "2025-12-01").await;
        let body = run(&fixture.schema, Role::Write, &split(lines)).await;
        assert_eq!(
            body["data"]["classifyBankTransactions"][0]["ok"], true,
            "{body}"
        );
    }

    /// The 0.9.0 review: naming the accounts not open must not come before
    /// the ledger's own checks of what a client sent. A malformed name is
    /// `INVALID_ACCOUNT_NAME`, as in 0.8.0, not an account "never opened"
    /// that `openAccount` would then refuse; a payee's control character is
    /// `INVALID_INPUT` beside an account not open. Each names no account and
    /// books nothing.
    ///
    /// Bug-catch: checking the accounts open before the ledger answers
    /// `ACCOUNT_NOT_OPEN` for each.
    #[tokio::test]
    async fn the_ledgers_own_refusals_keep_their_codes() {
        let fixture = waiting().await;
        let cases = [
            (
                r#"{ transactionId: "t1", account: "expenses:office" }"#,
                "INVALID_ACCOUNT_NAME",
            ),
            (
                r#"{ transactionId: "t1", lines: [
                    { account: "Expenses:Nowhere", amount: "-2" },
                    { account: "expenses:office", amount: "-10.34" }
                ] }"#,
                "INVALID_ACCOUNT_NAME",
            ),
            (
                r#"{ transactionId: "t1", account: "Expenses:Nowhere", payee: "Bad\u0007Payee" }"#,
                "INVALID_INPUT",
            ),
        ];
        for (item, code) in cases {
            let body = run(&fixture.schema, Role::Write, &split(item)).await;
            let result = &body["data"]["classifyBankTransactions"][0];
            assert_eq!(result["code"], code, "{item}: {body}");
            assert_eq!(result["notOpen"], json!([]), "{item}: {body}");
        }
        // The account not open is still named once the rest is well formed,
        // and the transaction still waits.
        let body = run(
            &fixture.schema,
            Role::Write,
            &split(r#"{ transactionId: "t1", account: "Expenses:Nowhere" }"#),
        )
        .await;
        let result = &body["data"]["classifyBankTransactions"][0];
        assert_eq!(result["code"], "ACCOUNT_NOT_OPEN", "{body}");
        assert_eq!(
            result["notOpen"],
            json!([{ "account": "Expenses:Nowhere", "openedOn": null }]),
            "{body}"
        );
    }
}
