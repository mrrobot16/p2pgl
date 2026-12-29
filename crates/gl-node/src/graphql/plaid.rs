//! The Plaid fields (`docs/build-log/007-plaid-commitments`, steps 5 and 6):
//! `createPlaidLinkToken`, `connectBank`, `disconnectBank`, `mapBankAccount`
//! and `syncBank` (admin only: [`crate::access_control::ADMIN_FIELDS`]) and
//! `connectedBanks` (read). None of them ever returns an access token.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_graphql::{Context, ErrorExtensions, Result, SimpleObject};
use ledger::model::{Amount, Flag};
use ledger::service::{PostingInput, TransactionInput};

use super::SharedLedger;
use crate::access_control::{Caller, CallerIdentifier};
use crate::plaid::{BankConnection, PlaidError, PlaidService};

/// What the client app opens Plaid Link with. Short-lived (Plaid: 4 hours).
#[derive(SimpleObject, Debug, Clone)]
pub struct PlaidLinkToken {
    pub link_token: String,
    /// When Plaid stops accepting it (RFC 3339, from Plaid).
    pub expiration: String,
}

/// A bank connected through Plaid: its accounts as Plaid names them, with
/// only the last digits Plaid shows. Never a token or a full number.
#[derive(SimpleObject, Debug, Clone)]
pub struct ConnectedBank {
    /// Plaid's id for the connection; `disconnectBank` takes it.
    #[graphql(name = "itemId")]
    pub item_identifier: String,
    pub institution_name: Option<String>,
    /// The UTC date it was connected (`YYYY-MM-DD`); null when its
    /// description could not be stored or read.
    pub connected_on: Option<String>,
    /// When a sync of it last finished (RFC 3339, UTC); null before the first.
    pub last_synced_at: Option<String>,
    /// Plaid's error code from the last sync Plaid refused — above all
    /// `ITEM_LOGIN_REQUIRED`: open Link with `createPlaidLinkToken(itemId)`.
    /// Null once a sync finishes.
    pub last_error_code: Option<String>,
    pub accounts: Vec<BankAccount>,
    /// Plaid's last consent notice for it, from a webhook —
    /// `PENDING_EXPIRATION`, `PENDING_DISCONNECT` (log in again before access
    /// ends), `USER_PERMISSION_REVOKED`, `USER_ACCOUNT_REVOKED`. A sync leaves
    /// it; a repaired login clears it, as does logging in again through Link
    /// with the public token passed to `connectBank`.
    pub last_notice: Option<String>,
    /// When that notice came (RFC 3339, UTC).
    pub last_notice_at: Option<String>,
}

#[derive(SimpleObject, Debug, Clone)]
pub struct BankAccount {
    #[graphql(name = "accountId")]
    pub account_identifier: String,
    pub name: String,
    pub mask: Option<String>,
    /// Plaid's account type (`depository`, `credit`, `loan`, …).
    #[graphql(name = "type")]
    pub kind: String,
    pub subtype: Option<String>,
    /// The ledger account its transactions are imported to; null until an
    /// admin maps it (`mapBankAccount`), and nothing is imported until then.
    pub ledger_account: Option<String>,
    /// The first date imported (`mapBankAccount`'s `importFrom`).
    pub import_from: Option<super::scalars::DateScalar>,
    /// The bank's balance as Plaid last gave it (011 unit 3b), in the
    /// ledger's sign: a card's or a loan's (what is owed) negative, as its
    /// liability account shows it. Null until Plaid has given one. As fresh
    /// as the last connect, `refreshBankAccounts` or sync that listed it.
    pub current_balance: Option<super::types::Amount>,
    /// What the bank says can be spent or drawn now, as Plaid gives it (a
    /// card's unused credit, positive: not turned); often null.
    pub available_balance: Option<super::types::Amount>,
    /// When this node read the balance from Plaid (RFC 3339, UTC).
    pub balance_read_at: Option<String>,
    /// When the bank last updated it, when Plaid says (few banks do).
    pub balance_updated_at: Option<String>,
}

/// One of `account`'s balance figures, as `figure` picks it (011 unit 3b);
/// with `ledger_sign`, in the ledger's sign: Plaid gives a card's or a loan's
/// balance as what is owed, positive, which its liability account shows
/// negative. (What is available to spend is not a balance of the account,
/// and is shown as Plaid gives it.)
fn shown_balance(
    account: &crate::plaid::BankAccount,
    figure: impl Fn(&crate::plaid::BankBalance) -> Option<rust_decimal::Decimal>,
    ledger_sign: bool,
) -> Option<super::types::Amount> {
    let balance = account.balance.as_ref()?;
    let number = figure(balance)?;
    let owed = ledger_sign && matches!(account.kind.as_str(), "credit" | "loan");
    let mut shown = if owed { -number } else { number };
    // A card paid off is `0`, as its posted balance reads, never `-0`
    // (turning a zero keeps a sign on it).
    if shown.is_zero() {
        shown.set_sign_positive(true);
    }
    Some(super::types::Amount {
        number: super::scalars::DecimalScalar(shown),
        currency: balance.currency.clone(),
    })
}

impl From<BankConnection> for ConnectedBank {
    fn from(connection: BankConnection) -> Self {
        Self {
            item_identifier: connection.item_identifier,
            institution_name: connection.institution_name,
            connected_on: connection.connected_on,
            last_synced_at: connection.last_synced_at,
            last_error_code: connection.last_error_code,
            last_notice: connection.last_notice,
            last_notice_at: connection.last_notice_at,
            accounts: connection
                .accounts
                .into_iter()
                .map(|account| {
                    let current_balance = shown_balance(&account, |balance| balance.current, true);
                    let available_balance =
                        shown_balance(&account, |balance| balance.available, false);
                    let (balance_read_at, balance_updated_at) =
                        account.balance.map_or((None, None), |balance| {
                            (Some(balance.read_at), balance.updated_at)
                        });
                    BankAccount {
                        account_identifier: account.account_identifier,
                        name: account.name,
                        mask: account.mask,
                        kind: account.kind,
                        subtype: account.subtype,
                        ledger_account: account.ledger_account,
                        import_from: account.import_from.map(super::scalars::DateScalar),
                        current_balance,
                        available_balance,
                        balance_read_at,
                        balance_updated_at,
                    }
                })
                .collect(),
        }
    }
}

/// This ledger's Plaid service on this node, or the refusal every other node
/// gives.
pub(super) fn service<'a>(context: &Context<'a>) -> Result<&'a Arc<PlaidService>> {
    context.data_opt::<Arc<PlaidService>>().ok_or_else(|| {
        async_graphql::Error::new(
            "Plaid is not enabled for this ledger on this node: one node per company holds its \
             bank connections (plaid.enabled in that ledger's config)",
        )
        .extend_with(|_, extension| extension.set("code", "PLAID_NOT_ENABLED"))
    })
}

pub(super) fn failed(error: PlaidError) -> async_graphql::Error {
    let code = error.code();
    let plaid_code = error.plaid_code().map(str::to_owned);
    // A store failure names files on the node: logged here, not handed to a
    // caller who may hold only a read key.
    let message = match &error {
        PlaidError::Store(detail) => {
            tracing::warn!(error = %detail, "the secret store failed a Plaid request");
            "the node's secret store failed; its log says why".to_owned()
        }
        PlaidError::Inbox(
            detail @ (crate::bank_inbox::InboxError::Io { .. }
            | crate::bank_inbox::InboxError::Corrupt { .. }),
        ) => {
            tracing::warn!(error = %detail, "the bank inbox failed a request");
            "the node's bank inbox failed; its log says why".to_owned()
        }
        _ => error.to_string(),
    };
    async_graphql::Error::new(message).extend_with(|_, extension| {
        extension.set("code", code);
        if let Some(plaid_code) = &plaid_code {
            extension.set("plaidCode", plaid_code.as_str());
        }
    })
}

/// Plaid's `client_user_id` for the caller: their user id, or `operator`.
pub(super) fn client_user_identifier(context: &Context<'_>) -> String {
    match context.data_opt::<Caller>().map(|caller| &caller.who) {
        Some(CallerIdentifier::User(identifier)) => identifier.clone(),
        _ => "operator".to_owned(),
    }
}

pub(super) async fn create_link_token(
    context: &Context<'_>,
    item_identifier: Option<String>,
) -> Result<PlaidLinkToken> {
    let token = service(context)?
        .create_link_token(&client_user_identifier(context), item_identifier.as_deref())
        .await
        .map_err(failed)?;
    Ok(PlaidLinkToken {
        link_token: token.link_token,
        expiration: token.expiration,
    })
}

pub(super) async fn connect_bank(
    context: &Context<'_>,
    public_token: String,
) -> Result<ConnectedBank> {
    let connection = service(context)?
        .connect(public_token)
        .await
        .map_err(failed)?;
    Ok(connection.into())
}

pub(super) async fn refresh_bank_accounts(
    context: &Context<'_>,
    item_identifier: String,
) -> Result<ConnectedBank> {
    let connection = service(context)?
        .refresh_accounts(&item_identifier)
        .await
        .map_err(failed)?;
    Ok(connection.into())
}

pub(super) async fn unmap_bank_account(
    context: &Context<'_>,
    item_identifier: String,
    account_identifier: String,
) -> Result<ConnectedBank> {
    let connection = service(context)?
        .unmap_account(&item_identifier, &account_identifier)
        .await
        .map_err(failed)?;
    Ok(connection.into())
}

pub(super) async fn connect_sandbox_bank(
    context: &Context<'_>,
    institution_identifier: String,
) -> Result<ConnectedBank> {
    let connection = service(context)?
        .connect_sandbox(&institution_identifier)
        .await
        .map_err(failed)?;
    Ok(connection.into())
}

pub(super) async fn update_bank_webhooks(context: &Context<'_>) -> Result<i32> {
    let updated = service(context)?.update_webhooks().await.map_err(failed)?;
    Ok(i32::try_from(updated).unwrap_or(i32::MAX))
}

pub(super) async fn fire_sandbox_webhook(
    context: &Context<'_>,
    item_identifier: String,
    webhook_code: String,
) -> Result<bool> {
    service(context)?
        .fire_sandbox_webhook(&item_identifier, &webhook_code)
        .await
        .map_err(failed)?;
    Ok(true)
}

pub(super) async fn reset_sandbox_login(
    context: &Context<'_>,
    item_identifier: String,
) -> Result<bool> {
    service(context)?
        .reset_sandbox_login(&item_identifier)
        .await
        .map_err(failed)?;
    Ok(true)
}

pub(super) async fn disconnect_bank(
    context: &Context<'_>,
    item_identifier: String,
) -> Result<bool> {
    let plaid = service(context)?;
    let disconnected = plaid
        .disconnect(item_identifier.clone())
        .await
        .map_err(failed)?;
    if disconnected {
        // Its transactions still waiting in the bank inbox (008) can no longer
        // be booked — the bank's accounts and mappings are gone — and would
        // count against the inbox's cap for good. Best effort: the bank is
        // disconnected whatever this does.
        let dropped = match plaid.open_inbox().await {
            Ok(mut open) => open.inbox.update(|contents| {
                let before = contents.waiting.len();
                contents
                    .waiting
                    .retain(|_, transaction| transaction.item_identifier != item_identifier);
                before - contents.waiting.len()
            }),
            Err(_) => Ok(0),
        };
        match dropped {
            Ok(0) => {}
            Ok(dropped) => {
                tracing::info!(item_id = %item_identifier, dropped, "a disconnected bank's waiting transactions were dropped from the bank inbox")
            }
            Err(error) => {
                tracing::warn!(item_id = %item_identifier, %error, "a disconnected bank's waiting transactions stay in the bank inbox")
            }
        }
    }
    Ok(disconnected)
}

pub(super) async fn connected_banks(context: &Context<'_>) -> Result<Vec<ConnectedBank>> {
    // None on a server without the company's bank connections (017 unit 4):
    // its banking screens show a file's rows, and no bank.
    let Some(plaid) = context.data_opt::<Arc<PlaidService>>() else {
        return Ok(Vec::new());
    };
    let connections = plaid.connections().await.map_err(failed)?;
    Ok(connections.into_iter().map(ConnectedBank::from).collect())
}

/// What one `syncBank` did.
#[derive(SimpleObject, Debug, Clone, Default)]
#[graphql(name = "BankSync")]
pub struct BankSynchronize {
    /// Entries written, each flagged `!` for review.
    pub imported: usize,
    /// Transactions whose entry (`^plaid-<transaction id>`) the books already
    /// hold: skipped.
    pub already_imported: usize,
    /// Transactions the bank inbox holds (008), waiting or ignored: left to the
    /// bookkeeper, not imported.
    pub in_inbox: usize,
    /// Pending transactions, skipped: imported once the bank posts them.
    pub skipped_pending: usize,
    /// Transactions of accounts not mapped to a ledger account: imported once
    /// `mapBankAccount` maps them.
    pub skipped_unmapped: usize,
    /// Transactions dated before their account's `importFrom`: skipped.
    pub skipped_before_start: usize,
    /// What the accountant should look at, one note per transaction: an
    /// imported one Plaid changed or removed since, one the ledger refused
    /// (and why), one without a currency or amount, one this node could not
    /// read. Nothing is reversed or retried for them; enter what is needed
    /// by hand.
    pub needs_review: Vec<BankSynchronizeNote>,
    /// Why the sync stopped before the end, when it stopped once a page was
    /// stored (Plaid unreachable, the node's disk): what it did is kept, and
    /// the next sync goes on from its last page. Null when it finished.
    pub stopped_by: Option<String>,
}

/// One transaction for review, and why.
#[derive(SimpleObject, Debug, Clone)]
#[graphql(name = "BankSyncNote")]
pub struct BankSynchronizeNote {
    /// Plaid's transaction id, when there is one this node can repeat.
    #[graphql(name = "transactionId")]
    pub transaction_identifier: Option<String>,
    pub reason: String,
}

/// Note `transaction_id` for review, once, and log it at once: a sync that
/// fails later still leaves the note in the node's log.
fn note(
    synchronize: &mut BankSynchronize,
    item_identifier: &str,
    transaction_identifier: Option<&str>,
    reason: impl Into<String>,
) {
    let note = BankSynchronizeNote {
        transaction_identifier: transaction_identifier.map(str::to_owned),
        reason: reason.into(),
    };
    if synchronize.needs_review.iter().any(|other| {
        other.transaction_identifier == note.transaction_identifier && other.reason == note.reason
    }) {
        return;
    }
    tracing::warn!(item_id = %item_identifier, transaction_id = note.transaction_identifier.as_deref().unwrap_or("-"), reason = %note.reason, "a bank transaction for review");
    synchronize.needs_review.push(note);
}

/// The codes `appendTransaction` gives when it refuses **this entry** for
/// what it says (its account, currency, balance, date, text). Such an entry is
/// noted and the sync goes on. Any other refusal — the disk, the journal, the
/// ledger's size cap, a commit in flight — stops the sync with its cursor
/// kept, so the entry is tried again next time instead of skipped for good.
const ENTRY_REFUSALS: &[&str] = &[
    "ACCOUNT_CLOSED",
    "ACCOUNT_CURRENCY_MISMATCH",
    "ACCOUNT_NOT_OPEN",
    "ELIDED_POSTING_INVALID",
    "INVALID_POSTING",
    "UNBALANCED_TRANSACTION",
    "INVALID_CURRENCY",
    "INVALID_INPUT",
    "INVALID_LINK",
    "INVALID_TAG",
    "INVALID_ACCOUNT_NAME",
    "DATE_OUT_OF_RANGE",
    // 023: dated on or before the closing date; `fetchBankTransactions`
    // puts such a row in the inbox, where it waits.
    "PERIOD_CLOSED",
    // 014: the entry was changed or deleted since the sync read the books.
    "NOT_CURRENT",
    "ENTRY_DELETED",
];

pub(super) fn refused(code: &'static str, message: String) -> async_graphql::Error {
    async_graphql::Error::new(message).extend_with(|_, extension| extension.set("code", code))
}

pub(super) fn ledger<'a>(context: &Context<'a>) -> Result<&'a SharedLedger> {
    context.data::<SharedLedger>().map_err(|_| {
        async_graphql::Error::new("Ledger service not initialized")
            .extend_with(|_, extension| extension.set("code", "INTERNAL"))
    })
}

/// The date `account` was opened, when it is open in the ledger now.
async fn opened_on(ledger: &SharedLedger, account: &str) -> Option<chrono::NaiveDate> {
    ledger
        .read()
        .await
        .accounts()
        .summaries()
        .into_iter()
        .find(|summary| summary.name == account && summary.closed_on.is_none())
        .map(|summary| summary.opened_on)
}

pub(super) async fn map_bank_account(
    context: &Context<'_>,
    item_identifier: String,
    account_identifier: String,
    ledger_account: String,
    import_from: Option<chrono::NaiveDate>,
) -> Result<ConnectedBank> {
    let plaid = service(context)?;
    if ledger_account == plaid.suspense_account() {
        return Err(refused(
            "INVALID_INPUT",
            format!(
                "{ledger_account} is plaid.suspenseAccount, the other side of every imported \
                 entry: map the bank account to an account of its own"
            ),
        ));
    }
    let Some(opened) = opened_on(ledger(context)?, &ledger_account).await else {
        return Err(refused(
            "ACCOUNT_NOT_OPEN",
            format!("{ledger_account} is not an open account of this ledger: open it first"),
        ));
    };
    let import_from = import_from.unwrap_or(opened);
    let connection = plaid
        .map_account(
            &item_identifier,
            &account_identifier,
            &ledger_account,
            import_from,
        )
        .await
        .map_err(failed)?;
    Ok(connection.into())
}

/// The link an imported transaction carries: how a repeated sync knows it.
pub(super) fn import_link(transaction_identifier: &str) -> String {
    format!("plaid-{transaction_identifier}")
}

/// Fetch what Plaid has for bank `item_id` since the last sync and write one
/// entry per posted transaction of a mapped account dated on or after its
/// `importFrom` and the suspense account's open date (decisions 6–10): its
/// date, payee and narration from Plaid, flag `!`, link `^plaid-<id>`, the
/// mapped account with the amount (Plaid counts money out as positive, so the
/// sign is turned) and the suspense account balancing it. Each entry goes
/// through `appendTransaction`'s path; one the ledger refuses for what it says
/// is noted and skipped. Page by page: a page's cursor is stored once its
/// entries are written, so a sync cut short (the request timeout, a node
/// failure) goes on from the last page written next time, and writes nothing
/// twice. A sync that stops once a page is stored answers with what it did
/// and `stoppedBy`, so the notes of the pages it stored are not lost.
pub(super) async fn synchronize_bank(
    context: &Context<'_>,
    item_identifier: String,
) -> Result<BankSynchronize> {
    let plaid = service(context)?;
    let ledger = ledger(context)?;
    let suspense = plaid.suspense_account().to_owned();
    let Some(suspense_opened) = opened_on(ledger, &suspense).await else {
        return Err(refused(
            "ACCOUNT_NOT_OPEN",
            format!(
                "{suspense} (plaid.suspenseAccount) is not an open account of this ledger: open \
                 it first; nothing was imported"
            ),
        ));
    };
    let Some(_syncing) = plaid.begin_synchronize(&item_identifier) else {
        return Err(refused(
            "SYNC_IN_PROGRESS",
            format!("bank {item_identifier} is being synced or fetched already; try again once that ends"),
        ));
    };
    let mut session = plaid.begin_fetch(&item_identifier).await.map_err(failed)?;
    // The first day an entry can be written: on or after the mapping's
    // `importFrom`, and not before the suspense account was opened (it is
    // one side of every entry).
    let mapped: HashMap<String, (String, chrono::NaiveDate)> = session
        .connection
        .accounts
        .iter()
        .filter_map(|account| {
            let start = account
                .import_from
                .map_or(suspense_opened, |first| first.max(suspense_opened));
            Some((
                account.account_identifier.clone(),
                (account.ledger_account.clone()?, start),
            ))
        })
        .collect();
    let mut held = held_imports(ledger, &suspense).await;
    let mut synchronize = BankSynchronize::default();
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
                return stopped(synchronize, &item_identifier, stored_a_page, failed(error));
            }
        };
        synchronize.skipped_pending += page.pending;
        for (identifier, reason) in &page.unreadable {
            note(
                &mut synchronize,
                &item_identifier,
                identifier.as_deref(),
                reason.clone(),
            );
        }
        for transaction in &page.added {
            let identifier = transaction.transaction_identifier.as_str();
            let Some((account, start)) = mapped.get(&transaction.account_identifier) else {
                synchronize.skipped_unmapped += 1;
                continue;
            };
            if transaction.date < *start {
                synchronize.skipped_before_start += 1;
                continue;
            }
            let link = import_link(identifier);
            if let Some(entry) = held.get(&link) {
                synchronize.already_imported += 1;
                // Sent again with another date or amount (a restart from an
                // earlier cursor, or Plaid revising it): the books keep what
                // was written, the accountant is told.
                if entry.date != transaction.date
                    || entry
                        .amount
                        .is_some_and(|amount| amount != -transaction.amount)
                {
                    note(
                        &mut synchronize,
                        &item_identifier,
                        Some(identifier),
                        "changed at Plaid after it was imported (another date or amount)",
                    );
                }
                continue;
            }
            let Some(currency) = &transaction.currency else {
                note(
                    &mut synchronize,
                    &item_identifier,
                    Some(identifier),
                    "no currency from Plaid: not imported",
                );
                continue;
            };
            if transaction.amount.is_zero() {
                note(
                    &mut synchronize,
                    &item_identifier,
                    Some(identifier),
                    "a zero amount: nothing to book",
                );
                continue;
            }
            // The bank inbox (008), held until the entry is written: a
            // transaction it holds is the bookkeeper's, and one booked from
            // it since this sync read the books is not imported again.
            let open = match plaid.open_inbox().await {
                Ok(open) => open,
                Err(error) => {
                    return stopped(synchronize, &item_identifier, stored_a_page, failed(error))
                }
            };
            if open.inbox.contents().holds(identifier) {
                synchronize.in_inbox += 1;
                continue;
            }
            if open.inbox.booked_lately(identifier) {
                synchronize.already_imported += 1;
                continue;
            }
            let entry = TransactionInput {
                date: transaction.date,
                flag: Flag::Incomplete,
                payee: transaction.merchant_name.clone(),
                narration: transaction.name.clone(),
                tags: Vec::new(),
                links: vec![link.clone()],
                postings: vec![
                    PostingInput {
                        account: account.clone(),
                        amount: Some(Amount {
                            number: -transaction.amount,
                            currency: currency.clone(),
                        }),
                        cost: None,
                        price: None,
                    },
                    PostingInput {
                        account: suspense.clone(),
                        amount: None,
                        cost: None,
                        price: None,
                    },
                ],
            };
            // An import has no time (011 unit 26). A server restored from
            // a backup may import it again before its peers send back the
            // first, and alike, the two are one record.
            match super::mutation::append_transaction_input(
                context,
                ledger,
                entry,
                Default::default(),
                None,
            )
            .await
            {
                Ok(appended) if appended.already_existed => synchronize.already_imported += 1,
                Ok(_) => synchronize.imported += 1,
                Err(error) => {
                    let code = error
                        .extensions
                        .as_ref()
                        .and_then(|extension| extension.get("code"))
                        .and_then(|code| match code {
                            async_graphql::Value::String(code) => Some(code.clone()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    if !ENTRY_REFUSALS.contains(&code.as_str()) {
                        return stopped(synchronize, &item_identifier, stored_a_page, error);
                    }
                    note(
                        &mut synchronize,
                        &item_identifier,
                        Some(identifier),
                        format!("refused by the ledger ({code}): {}", error.message),
                    );
                    continue;
                }
            }
            held.insert(
                link,
                HeldImport {
                    date: transaction.date,
                    amount: Some(-transaction.amount),
                    version: String::new(),
                    deleted: false,
                    matched: false,
                },
            );
        }
        for identifier in &page.changed {
            if held.contains_key(&import_link(identifier)) {
                note(
                    &mut synchronize,
                    &item_identifier,
                    Some(identifier),
                    "changed or removed at Plaid after it was imported",
                );
            }
        }
        // What waits in the bank inbox is the bookkeeper's, but Plaid's changes
        // to it come to whichever fetch runs (008): taken here too, before the
        // page's place at Plaid is stored, or they would never come again.
        let taken = match plaid.open_inbox().await {
            Ok(mut open) => {
                let booked =
                    super::bank_inbox::booked_on_page(ledger, &suspense, &held, &open.inbox, &page)
                        .await;
                let heard_at =
                    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                let taken = open.inbox.update(|contents| {
                    contents.note_bank_changes(
                        &item_identifier,
                        page.added.iter().chain(&page.modified),
                        &page.removed,
                        |identifier| booked.get(identifier).copied(),
                        &heard_at,
                    );
                    contents
                        .take_plaid_changes(page.added.iter().chain(&page.modified), &page.removed)
                });
                taken.map_err(PlaidError::from)
            }
            Err(error) => Err(error),
        };
        match taken {
            Ok((0, 0)) => {}
            Ok((updated, dropped)) => {
                tracing::info!(item_id = %item_identifier, updated, dropped, "Plaid's changes taken in the bank inbox")
            }
            Err(error) => {
                return stopped(synchronize, &item_identifier, stored_a_page, failed(error))
            }
        }
        match plaid.commit_page(&mut session, &page).await {
            Ok(true) => stored_a_page = true,
            Ok(false) => break,
            Err(error) => {
                return stopped(synchronize, &item_identifier, stored_a_page, failed(error))
            }
        }
    }
    // Only a sync that read Plaid to the end clears the bank's error code:
    // one ended by a disconnect or a moved cursor says nothing of its health.
    if finished {
        plaid.note_health(&item_identifier, None).await;
    }
    tracing::info!(
        item_id = %item_identifier,
        imported = synchronize.imported,
        already_imported = synchronize.already_imported,
        skipped_pending = synchronize.skipped_pending,
        skipped_unmapped = synchronize.skipped_unmapped,
        skipped_before_start = synchronize.skipped_before_start,
        needs_review = synchronize.needs_review.len(),
        restarted = session.restarted,
        "bank synced"
    );
    Ok(synchronize)
}

/// An imported entry as the books hold it: its date and the bank leg.
pub(super) struct HeldImport {
    pub(super) date: chrono::NaiveDate,
    pub(super) amount: Option<rust_decimal::Decimal>,
    /// A version of it: the current one, or one deleted.
    pub(super) version: String,
    /// Whether the entry is deleted (014): its transaction goes back to the
    /// bank inbox, and booked from there, continues it (unit 4a).
    pub(super) deleted: bool,
    /// Whether the row was matched to this version (018), not booked as
    /// it. Booked from the inbox again, such a row is a new entry: the one
    /// a person typed and the bank's row were two things.
    pub(super) matched: bool,
}

/// Every entry in the books carrying an import link, by link, deleted ones
/// too: what a sync and a fetch skip, and compare what Plaid sends again with.
pub(super) async fn held_imports(
    ledger: &SharedLedger,
    suspense: &str,
) -> HashMap<String, HeldImport> {
    held_by_link(ledger, ledger::corrections::BANK_LINK_PREFIX, suspense).await
}

/// [`held_imports`] for the links that begin with `prefix`: a bank feed's,
/// or a statement's (017 unit 5b).
pub(super) async fn held_by_link(
    ledger: &SharedLedger,
    prefix: &str,
    suspense: &str,
) -> HashMap<String, HeldImport> {
    let ledger = ledger.read().await;
    let read_model = ledger.read_model();
    let records = read_model.with_link_prefix(prefix);
    let mut held: HashMap<String, HeldImport> = HashMap::new();
    // The links a record in the books carries: any other is a deleted
    // entry's. The date and the amount are a version's: an edit keeps them,
    // posting again needn't (014 unit 4b), so the counted record's are taken.
    let mut in_the_books = HashSet::new();
    for indexed in records {
        let transaction = &indexed.transaction;
        let counted = read_model.counts(&indexed.transaction_identifier);
        for link in &transaction.links {
            if !link.starts_with(prefix) {
                continue;
            }
            if counted {
                in_the_books.insert(link);
            }
            // A row matched to the entry (018) is the bank's by its own
            // line, with the bank's date for it, not the entry's.
            let lines = ledger::corrections::bank_lines(transaction);
            let line = lines.iter().find(|line| line.matched && line.link == link);
            let row = line.and_then(|line| ledger::corrections::bank_row(transaction, line));
            let (date, amount) = match row {
                Some(row) => (row.date, row.amount.map(|amount| amount.number)),
                None => (transaction.date, bank_amount(transaction, suspense)),
            };
            let this = HeldImport {
                date,
                amount,
                version: indexed.transaction_identifier.clone(),
                deleted: true,
                matched: line.is_some(),
            };
            match held.entry(link.clone()) {
                std::collections::hash_map::Entry::Vacant(vacant) => {
                    vacant.insert(this);
                }
                std::collections::hash_map::Entry::Occupied(mut occupied) => {
                    // The one in the books; else one booked from the row
                    // before one the row was matched to, which booking
                    // again continues.
                    if counted || (occupied.get().matched && !this.matched) {
                        occupied.insert(this);
                    }
                }
            }
        }
    }
    for (link, held) in &mut held {
        held.deleted = !in_the_books.contains(link);
    }
    held
}

/// The amount of an imported entry's bank line: its first line not on the
/// suspense account.
pub(super) fn bank_amount(
    transaction: &ledger::model::Transaction,
    suspense: &str,
) -> Option<rust_decimal::Decimal> {
    let line = transaction
        .postings
        .iter()
        .find(|posting| posting.account != suspense);
    line.and_then(|posting| posting.amount.as_ref())
        .map(|amount| amount.number)
}

/// A sync that cannot go on: an error while nothing is stored (the next sync
/// does it all again), or — once a page is stored — what it did, with
/// `stoppedBy`, so the notes of the pages stored are not lost with it.
fn stopped(
    mut synchronize: BankSynchronize,
    item_identifier: &str,
    stored_a_page: bool,
    error: async_graphql::Error,
) -> Result<BankSynchronize> {
    tracing::warn!(item_id = %item_identifier, error = %error.message, "a bank sync stopped; the pages written are kept, the next sync goes on from there");
    if !stored_a_page {
        return Err(error);
    }
    synchronize.stopped_by = Some(error.message);
    Ok(synchronize)
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::Value;
    use tokio::sync::RwLock;

    use crate::access_control::{Caller, CallerIdentifier, Role};
    use crate::graphql::broadcast::TransactionBroadcast;
    use crate::graphql::{build_schema_with_access, ApplicationSchema, SharedLedger};
    use crate::plaid::tests::{
        self as mock, MockPlaid, ACCESS_TOKEN, ERROR_MESSAGE_MARKER, ITEM_IDENTIFIER,
    };
    use crate::plaid::PlaidService;

    pub(in crate::graphql) struct Fixture {
        pub(in crate::graphql) _directory: tempfile::TempDir,
        pub(in crate::graphql) schema: ApplicationSchema,
        pub(in crate::graphql) mock: MockPlaid,
        pub(in crate::graphql) plaid: Option<Arc<PlaidService>>,
        pub(in crate::graphql) ledger: SharedLedger,
        /// The ledger's task list a webhook's work joins.
        tasks: crate::ledger_runtime::Tasks,
    }

    /// A ledger's schema, with Plaid on (against a mock) or off.
    pub(in crate::graphql) async fn fixture(plaid_on: bool) -> Fixture {
        fixture_with(plaid_on.then(mock::enabled)).await
    }

    /// [`fixture`] with Plaid on under `config`, or off.
    pub(in crate::graphql) async fn fixture_with(
        configuration: Option<crate::config::PlaidConfiguration>,
    ) -> Fixture {
        let directory = tempfile::tempdir().unwrap();
        let service = ledger::service::LedgerService::boot(
            directory.path().join("ledger.bean"),
            "test-node".to_owned(),
        )
        .unwrap();
        let ledger: SharedLedger = Arc::new(RwLock::new(service));
        let mock = MockPlaid::default();
        let plaid = if let Some(configuration) = configuration {
            let url = mock.serve().await;
            let service = PlaidService::start_at(
                "acme",
                directory.path(),
                &configuration,
                &mock::environment(),
                &url,
            )
            .unwrap();
            Some(Arc::new(service))
        } else {
            None
        };
        let schema = build_schema_with_access(
            Arc::clone(&ledger),
            TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            Arc::new(security::signing::DisabledSignatureProvider),
            false,
            None,
            None,
            plaid.clone(),
            None,
            crate::config::DEFAULT_LEDGER,
        );
        Fixture {
            _directory: directory,
            schema,
            mock,
            plaid,
            ledger,
            tasks: crate::ledger_runtime::Tasks::default(),
        }
    }

    pub(in crate::graphql) async fn run(
        schema: &ApplicationSchema,
        role: Role,
        query: &str,
    ) -> Value {
        let caller = Caller {
            who: CallerIdentifier::User("u_0123456789abcdef".to_owned()),
            role,
        };
        let response = schema
            .execute(async_graphql::Request::new(query).data(caller))
            .await;
        serde_json::to_value(&response).unwrap()
    }

    pub(in crate::graphql) fn code(body: &Value) -> Option<&str> {
        body["errors"][0]["extensions"]["code"].as_str()
    }

    const CONNECT: &str = r#"mutation { connectBank(publicToken: "public-sandbox-xyz") { itemId institutionName accounts { accountId name mask type subtype } } }"#;
    const LINK: &str = "mutation { createPlaidLinkToken { linkToken expiration } }";
    const BANKS: &str =
        "{ connectedBanks { itemId institutionName connectedOn accounts { name mask } } }";

    /// Opening Link, connecting and disconnecting need an admin key; listing
    /// the banks needs only read.
    ///
    /// Bug-catch: leaving `connectBank` out of `ADMIN_FIELDS` lets any write
    /// key connect a bank to the company.
    #[tokio::test]
    async fn plaid_mutations_need_an_admin_key() {
        let fixture = fixture(true).await;
        let disconnect = format!(r#"mutation {{ disconnectBank(itemId: "{ITEM_IDENTIFIER}") }}"#);
        let map = format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1", ledgerAccount: "Assets:Bank") {{ itemId }} }}"#
        );
        let synchronize = synchronize();
        let refresh = format!(
            r#"mutation {{ refreshBankAccounts(itemId: "{ITEM_IDENTIFIER}") {{ itemId }} }}"#
        );
        let unmap = format!(
            r#"mutation {{ unmapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1") {{ itemId }} }}"#
        );
        let sandbox = "mutation { connectSandboxBank { itemId } }";
        let reset = format!(r#"mutation {{ resetSandboxLogin(itemId: "{ITEM_IDENTIFIER}") }}"#);
        let webhooks = "mutation { updateBankWebhooks }";
        let fire = format!(r#"mutation {{ fireSandboxWebhook(itemId: "{ITEM_IDENTIFIER}") }}"#);
        for query in [
            LINK,
            CONNECT,
            disconnect.as_str(),
            map.as_str(),
            synchronize.as_str(),
            refresh.as_str(),
            unmap.as_str(),
            sandbox,
            reset.as_str(),
            webhooks,
            fire.as_str(),
        ] {
            let body = run(&fixture.schema, Role::Write, query).await;
            assert_eq!(code(&body), Some("FORBIDDEN"), "{query}: {body}");
        }
        assert!(
            fixture.mock.paths().is_empty(),
            "{:?}",
            fixture.mock.paths()
        );

        let body = run(&fixture.schema, Role::Read, BANKS).await;
        assert!(body["errors"].is_null(), "{body}");
        let body = run(&fixture.schema, Role::Admin, CONNECT).await;
        assert!(body["errors"].is_null(), "{body}");
    }

    /// On a node without Plaid for the ledger every field that makes or
    /// changes a bank connection is refused, naming the rule. The list of
    /// banks is not (017 unit 4): such a node has none, and says so, so a
    /// banking screen can be shown on a server that only takes files;
    /// `me.bankFeed` tells the two apart.
    ///
    /// Bug-catch: a node without the service connecting a bank as if it
    /// held the company's connections; IM-R66 (the list refused there).
    #[tokio::test]
    async fn plaid_fields_are_refused_where_plaid_is_off() {
        let fixture = fixture(false).await;
        let disconnect = format!(r#"mutation {{ disconnectBank(itemId: "{ITEM_IDENTIFIER}") }}"#);
        for query in [LINK, CONNECT, disconnect.as_str()] {
            let body = run(&fixture.schema, Role::Admin, query).await;
            assert_eq!(code(&body), Some("PLAID_NOT_ENABLED"), "{query}: {body}");
        }
        let body = run(&fixture.schema, Role::Admin, BANKS).await;
        assert_eq!(
            body["data"]["connectedBanks"],
            serde_json::json!([]),
            "{body}"
        );
    }

    /// The whole flow — link token, connect, list, disconnect — never puts the
    /// access token in a response. What it logs, at every level, is scanned
    /// too; that half is best effort: tracing's interest cache is global, so
    /// tests running beside this one can hide some lines from its subscriber.
    /// (`Secret`'s redaction and Plaid errors carrying only codes are pinned
    /// on their own: `secret_store`, `crate::plaid`.)
    ///
    /// Bug-catch: a token written into the bank's stored description reaches
    /// every `connectedBanks` caller, read keys included.
    #[tokio::test]
    async fn no_response_carries_the_access_token() {
        use tracing_subscriber::layer::SubscriberExt;
        #[derive(Clone, Default)]
        struct Buffer(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Buffer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let logs = Buffer::default();
        let writer = logs.clone();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_subscriber::EnvFilter::new("trace"))
            .with(
                tracing_subscriber::fmt::layer()
                    .with_writer(move || writer.clone())
                    .with_ansi(false),
            );
        // Call sites other tests reached first, with no subscriber on their
        // thread, are cached as uninteresting: with idle dispatchers alive
        // beside this one (010) that no longer happens, and the rebuild judges
        // any reached before them again under this one.
        crate::test_support::keep_two_dispatchers();
        let _guard = tracing::subscriber::set_default(subscriber);
        tracing::callsite::rebuild_interest_cache();

        let fixture = fixture(true).await;
        let disconnect = format!(r#"mutation {{ disconnectBank(itemId: "{ITEM_IDENTIFIER}") }}"#);
        let mut bodies = Vec::new();
        for query in [LINK, CONNECT, BANKS, disconnect.as_str(), BANKS] {
            let body = run(&fixture.schema, Role::Admin, query).await;
            assert!(body["errors"].is_null(), "{query}: {body}");
            bodies.push(body);
        }
        assert_eq!(
            bodies[1]["data"]["connectBank"]["institutionName"],
            "First Platypus Bank"
        );
        assert_eq!(
            bodies[2]["data"]["connectedBanks"][0]["accounts"][1]["mask"],
            "1111"
        );
        assert_eq!(bodies[3]["data"]["disconnectBank"], true);
        assert_eq!(bodies[4]["data"]["connectedBanks"], serde_json::json!([]));

        for body in &bodies {
            assert!(!body.to_string().contains(ACCESS_TOKEN), "{body}");
        }
        let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
        assert!(!text.contains(ACCESS_TOKEN), "token logged");
        assert!(!text.contains(mock::CLIENT_SECRET), "secret logged");
    }

    /// A Plaid refusal reaches the caller as Plaid's code, never its message.
    ///
    /// Bug-catch: passing Plaid's `error_message` through to the client.
    #[tokio::test]
    async fn a_plaid_refusal_reaches_the_caller_as_its_code() {
        let fixture = fixture(true).await;
        fixture
            .mock
            .fail("/item/public_token/exchange", 400, "INVALID_PUBLIC_TOKEN");
        let body = run(&fixture.schema, Role::Admin, CONNECT).await;
        assert_eq!(code(&body), Some("PLAID_ERROR"), "{body}");
        assert_eq!(
            body["errors"][0]["extensions"]["plaidCode"],
            "INVALID_PUBLIC_TOKEN"
        );
        assert!(!body.to_string().contains(ERROR_MESSAGE_MARKER), "{body}");
    }

    pub(in crate::graphql) async fn operator(schema: &ApplicationSchema, query: &str) -> Value {
        let response = schema
            .execute(async_graphql::Request::new(query).data(Caller::operator()))
            .await;
        serde_json::to_value(&response).unwrap()
    }

    /// A ledger with Plaid on, its bank connected, `Assets:Bank:Checking`
    /// (and, when `suspense`, `Expenses:Uncategorized`) open since 2026-01-01,
    /// and the bank's checking account mapped to it.
    pub(in crate::graphql) async fn mapped(suspense: bool) -> Fixture {
        mapped_with(suspense, mock::enabled()).await
    }

    /// [`mapped`] with Plaid on under `config`.
    pub(in crate::graphql) async fn mapped_with(
        suspense: bool,
        configuration: crate::config::PlaidConfiguration,
    ) -> Fixture {
        let fixture = fixture_with(Some(configuration)).await;
        let mut accounts = vec!["Assets:Bank:Checking"];
        if suspense {
            accounts.push("Expenses:Uncategorized");
        }
        for account in accounts {
            let body = operator(
                &fixture.schema,
                &format!(r#"mutation {{ openAccount(name: "{account}", date: "2026-01-01") }}"#),
            )
            .await;
            assert!(body["errors"].is_null(), "{body}");
        }
        let body = operator(&fixture.schema, CONNECT).await;
        assert!(body["errors"].is_null(), "{body}");
        let map = format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1", ledgerAccount: "Assets:Bank:Checking") {{ accounts {{ accountId ledgerAccount }} }} }}"#
        );
        let body = operator(&fixture.schema, &map).await;
        assert!(body["errors"].is_null(), "{body}");
        assert_eq!(
            body["data"]["mapBankAccount"]["accounts"][0]["ledgerAccount"],
            "Assets:Bank:Checking"
        );
        fixture
    }

    fn synchronize() -> String {
        format!(
            r#"mutation {{ syncBank(itemId: "{ITEM_IDENTIFIER}") {{ imported alreadyImported skippedPending skippedUnmapped skippedBeforeStart needsReview {{ transactionId reason }} stoppedBy }} }}"#
        )
    }

    pub(in crate::graphql) const JOURNAL: &str =
        "{ journal { date flag payee narration links postings { account amount { number currency } } } }";

    pub(in crate::graphql) fn page(
        added: Vec<Value>,
        changed: Vec<Value>,
        removed: Vec<&str>,
    ) -> Value {
        serde_json::json!({
            "added": added, "modified": changed,
            "removed": removed.iter().map(|identifier| serde_json::json!({ "transaction_id": identifier })).collect::<Vec<_>>(),
            "next_cursor": "c1", "has_more": false,
        })
    }

    /// A sync writes one entry per posted transaction of a mapped account:
    /// flagged `!`, linked `^plaid-<id>`, money out of the bank as a negative
    /// posting to it, the suspense account balancing it; pending and unmapped
    /// transactions are skipped and counted.
    ///
    /// Bug-catch: keeping Plaid's sign posts every payment as a deposit.
    #[tokio::test]
    async fn a_synchronize_writes_one_entry_per_posted_transaction() {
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

        let body = operator(&fixture.schema, &synchronize()).await;
        assert!(body["errors"].is_null(), "{body}");
        let counts = &body["data"]["syncBank"];
        assert_eq!(counts["imported"], 2, "{body}");
        assert_eq!(counts["skippedPending"], 1);
        assert_eq!(counts["skippedUnmapped"], 1);

        let journal = operator(&fixture.schema, JOURNAL).await;
        let entries = journal["data"]["journal"].as_array().unwrap().clone();
        let coffee = entries
            .iter()
            .find(|entry| entry["links"] == serde_json::json!(["plaid-t1"]))
            .unwrap_or_else(|| panic!("t1 imported: {journal}"));
        assert_eq!(coffee["flag"], "!");
        assert_eq!(coffee["date"], "2026-11-01");
        assert_eq!(coffee["payee"], "Corner Shop");
        let posting = |account: &str| {
            coffee["postings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|posting| posting["account"] == account)
                .map(|posting| posting["amount"]["number"].as_str().unwrap().to_owned())
        };
        assert_eq!(posting("Assets:Bank:Checking").as_deref(), Some("-12.34"));
        assert_eq!(posting("Expenses:Uncategorized").as_deref(), Some("12.34"));
        let deposit = entries
            .iter()
            .find(|entry| entry["links"] == serde_json::json!(["plaid-t4"]))
            .expect("t4 imported");
        let bank_leg = deposit["postings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|posting| posting["account"] == "Assets:Bank:Checking")
            .map(|posting| posting["amount"]["number"].as_str().unwrap().to_owned())
            .unwrap();
        let bank_leg: rust_decimal::Decimal = bank_leg.parse().unwrap();
        assert_eq!(
            bank_leg,
            rust_decimal::Decimal::from(200),
            "a deposit adds to the bank"
        );
    }

    /// A transaction the books already hold is skipped: syncing again, or
    /// after a mapping sent the bank's history again, imports nothing twice —
    /// also when someone else syncs, whose entry would be another record.
    ///
    /// Bug-catch: without the link check, a second admin's sync doubles the
    /// books (the content id alone only catches the same person twice).
    #[tokio::test]
    async fn a_repeated_synchronize_imports_nothing_twice() {
        let fixture = mapped(true).await;
        let added = || {
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                12.34,
                "2026-11-01",
                false,
            )]
        };
        fixture.mock.synchronize_page(page(added(), vec![], vec![]));
        fixture.mock.synchronize_page(page(added(), vec![], vec![]));

        let first = operator(&fixture.schema, &synchronize()).await;
        assert_eq!(first["data"]["syncBank"]["imported"], 1, "{first}");
        let second = run(&fixture.schema, Role::Admin, &synchronize()).await;
        assert_eq!(second["data"]["syncBank"]["imported"], 0, "{second}");
        assert_eq!(second["data"]["syncBank"]["alreadyImported"], 1);
        let journal = operator(&fixture.schema, JOURNAL).await;
        let imported = journal["data"]["journal"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["links"] == serde_json::json!(["plaid-t1"]))
            .count();
        assert_eq!(imported, 1);
    }

    /// A transaction dated before its account's `importFrom` — by default the
    /// day the ledger account was opened — is skipped, not refused.
    ///
    /// Bug-catch: without the start date, Plaid's months of history before
    /// the account was opened are refused one by one.
    #[tokio::test]
    async fn a_transaction_before_the_start_date_is_skipped() {
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(page(
            vec![
                mock::synchronize_transaction("t1", "acc1", 1.0, "2026-11-01", false),
                mock::synchronize_transaction("t2", "acc1", 2.0, "2025-06-01", false),
            ],
            vec![],
            vec![],
        ));

        let body = operator(&fixture.schema, &synchronize()).await;
        assert!(body["errors"].is_null(), "{body}");
        assert_eq!(body["data"]["syncBank"]["imported"], 1, "{body}");
        assert_eq!(body["data"]["syncBank"]["skippedBeforeStart"], 1);
        assert_eq!(
            body["data"]["syncBank"]["needsReview"],
            serde_json::json!([])
        );
    }

    /// An entry the ledger refuses for what it says is noted, with Plaid's id
    /// and the reason, and the sync goes on and stores its cursor.
    ///
    /// Bug-catch: stopping at the refused entry leaves the cursor where it
    /// was, and every later sync of the bank stops at the same entry.
    #[tokio::test]
    async fn an_entry_the_ledger_refuses_is_noted_and_the_synchronize_goes_on() {
        let fixture = mapped(true).await;
        let open = r#"mutation { openAccount(name: "Assets:Bank:Dollars", date: "2026-01-01", currencies: ["USD"]) }"#;
        let body = operator(&fixture.schema, open).await;
        assert!(body["errors"].is_null(), "{body}");
        let map = format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1", ledgerAccount: "Assets:Bank:Dollars") {{ itemId }} }}"#
        );
        let body = operator(&fixture.schema, &map).await;
        assert!(body["errors"].is_null(), "{body}");
        let mut euros = mock::synchronize_transaction("t2", "acc1", 2.0, "2026-10-01", false);
        euros["iso_currency_code"] = serde_json::json!("EUR");
        fixture.mock.synchronize_page(page(
            vec![
                euros,
                mock::synchronize_transaction("t1", "acc1", 1.0, "2026-11-01", false),
            ],
            vec![],
            vec![],
        ));

        let body = operator(&fixture.schema, &synchronize()).await;
        assert!(body["errors"].is_null(), "{body}");
        let synchronize_result = &body["data"]["syncBank"];
        assert_eq!(synchronize_result["imported"], 1, "{body}");
        assert_eq!(synchronize_result["needsReview"][0]["transactionId"], "t2");
        assert!(
            synchronize_result["needsReview"][0]["reason"]
                .as_str()
                .unwrap()
                .contains("ACCOUNT_CURRENCY_MISMATCH"),
            "{body}"
        );
        operator(&fixture.schema, &synchronize()).await;
        let bodies = fixture.mock.synchronize_bodies();
        assert_eq!(bodies[1]["cursor"], "c1", "the cursor was stored");
    }

    /// 023 unit 1: the books closed through October, a bank's entry of
    /// October is noted with `PERIOD_CLOSED`, as any entry the ledger
    /// refuses for what it says, and the sync goes on with November's.
    ///
    /// Bug-catch: CP-R23 (`PERIOD_CLOSED` not among a sync's entry
    /// refusals) stops every sync of the bank at that entry.
    #[tokio::test]
    async fn a_banks_entry_in_a_closed_period_is_noted_and_the_synchronize_goes_on() {
        let fixture = mapped(true).await;
        let open = r#"mutation { openAccount(name: "Assets:Bank:Dollars", date: "2026-01-01", currencies: ["USD"]) }"#;
        let body = operator(&fixture.schema, open).await;
        assert!(body["errors"].is_null(), "{body}");
        let map = format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1", ledgerAccount: "Assets:Bank:Dollars") {{ itemId }} }}"#
        );
        let body = operator(&fixture.schema, &map).await;
        assert!(body["errors"].is_null(), "{body}");
        let close = r#"mutation { setClosingDate(date: "2026-10-31") { closingDate } }"#;
        let body = operator(&fixture.schema, close).await;
        assert!(body["errors"].is_null(), "{body}");
        fixture.mock.synchronize_page(page(
            vec![
                mock::synchronize_transaction("t2", "acc1", 2.0, "2026-10-01", false),
                mock::synchronize_transaction("t1", "acc1", 1.0, "2026-11-01", false),
            ],
            vec![],
            vec![],
        ));

        let body = operator(&fixture.schema, &synchronize()).await;
        assert!(body["errors"].is_null(), "{body}");
        let synchronize_result = &body["data"]["syncBank"];
        assert_eq!(synchronize_result["imported"], 1, "{body}");
        assert_eq!(synchronize_result["needsReview"][0]["transactionId"], "t2");
        let reason = synchronize_result["needsReview"][0]["reason"].as_str();
        assert!(
            reason.unwrap_or_default().contains("PERIOD_CLOSED"),
            "{body}"
        );
    }

    /// Imported transactions Plaid later changes or removes are noted for
    /// review, once each; nothing is reversed.
    ///
    /// Bug-catch: noting every removed id, pending ones included, buries the
    /// ones that matter.
    #[tokio::test]
    async fn changed_imported_transactions_are_counted_for_review() {
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                1.0,
                "2026-11-01",
                false,
            )],
            vec![],
            vec![],
        ));
        fixture.mock.synchronize_page(page(
            vec![],
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                1.5,
                "2026-11-01",
                false,
            )],
            vec!["t1", "pending-never-imported"],
        ));
        operator(&fixture.schema, &synchronize()).await;
        let body = operator(&fixture.schema, &synchronize()).await;
        let review = body["data"]["syncBank"]["needsReview"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(review.len(), 1, "t1 once, modified and removed: {body}");
        assert_eq!(review[0]["transactionId"], "t1");
        assert_eq!(body["data"]["syncBank"]["imported"], 0);
    }

    /// No sync without an open suspense account, and no mapping to an account
    /// the ledger has not opened.
    ///
    /// Bug-catch: syncing anyway asks Plaid for the history and then refuses
    /// every entry, one by one.
    #[tokio::test]
    async fn a_synchronize_and_a_mapping_need_open_accounts() {
        let fixture = mapped(false).await;
        let body = operator(&fixture.schema, &synchronize()).await;
        assert_eq!(code(&body), Some("ACCOUNT_NOT_OPEN"), "{body}");
        assert!(fixture.mock.synchronize_bodies().is_empty());

        let map = format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc2", ledgerAccount: "Assets:Bank:Savings") {{ itemId }} }}"#
        );
        let body = operator(&fixture.schema, &map).await;
        assert_eq!(code(&body), Some("ACCOUNT_NOT_OPEN"), "{body}");
    }

    /// A zero amount is noted, not written (an entry of nothing would not
    /// balance against the suspense account anyway).
    ///
    /// Bug-catch: writing it gets the ledger's refusal instead of saying why.
    #[tokio::test]
    async fn a_zero_amount_is_noted() {
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                0.0,
                "2026-11-01",
                false,
            )],
            vec![],
            vec![],
        ));
        let body = operator(&fixture.schema, &synchronize()).await;
        assert_eq!(body["data"]["syncBank"]["imported"], 0, "{body}");
        let reason = body["data"]["syncBank"]["needsReview"][0]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(reason.contains("zero amount"), "{body}");
    }

    /// A sync cut short keeps the pages it wrote: the next one goes on from
    /// the last page stored, not from the beginning. It answers with what it
    /// did and why it stopped, the notes of the stored page included.
    ///
    /// Bug-catch: storing the cursor only at the end makes a history longer
    /// than the request timeout start over at every sync, and never arrive;
    /// answering with the error alone loses the stored page's notes for good.
    #[tokio::test]
    async fn a_synchronize_cut_short_goes_on_from_its_last_page() {
        let fixture = mapped(true).await;
        let mut euros = mock::synchronize_transaction("t0", "acc1", 2.0, "2026-10-01", false);
        euros["iso_currency_code"] = serde_json::json!("EUR");
        let open = r#"mutation { openAccount(name: "Assets:Bank:Dollars", date: "2026-01-01", currencies: ["USD"]) }"#;
        assert!(operator(&fixture.schema, open).await["errors"].is_null());
        let map = format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1", ledgerAccount: "Assets:Bank:Dollars") {{ itemId }} }}"#
        );
        assert!(operator(&fixture.schema, &map).await["errors"].is_null());
        fixture.mock.synchronize_page(serde_json::json!({
            "added": [euros, mock::synchronize_transaction("t1", "acc1", 1.0, "2026-11-01", false)],
            "modified": [], "removed": [], "next_cursor": "c1", "has_more": true,
        }));
        fixture.mock.synchronize_error(500, "INTERNAL_SERVER_ERROR");

        let body = operator(&fixture.schema, &synchronize()).await;
        assert!(body["errors"].is_null(), "{body}");
        let result = &body["data"]["syncBank"];
        assert!(
            result["stoppedBy"]
                .as_str()
                .unwrap_or_default()
                .contains("INTERNAL_SERVER_ERROR"),
            "{body}"
        );
        assert_eq!(result["needsReview"][0]["transactionId"], "t0", "{body}");
        let journal = operator(&fixture.schema, JOURNAL).await;
        assert!(
            journal.to_string().contains("plaid-t1"),
            "page one written: {journal}"
        );
        operator(&fixture.schema, &synchronize()).await;
        let bodies = fixture.mock.synchronize_bodies();
        assert_eq!(bodies.last().unwrap()["cursor"], "c1", "{bodies:?}");
    }

    /// Nothing is imported from before the suspense account was opened, even
    /// when the bank account was opened earlier: it is one side of every
    /// entry.
    ///
    /// Bug-catch: starting at the bank account's open date alone has the
    /// ledger refuse every transaction in between, each one noted for review
    /// and none ever importable.
    #[tokio::test]
    async fn nothing_is_imported_from_before_the_suspense_account_opened() {
        let fixture = fixture(true).await;
        for (account, date) in [
            ("Assets:Bank:Checking", "2026-01-01"),
            ("Expenses:Uncategorized", "2026-06-01"),
        ] {
            let open = format!(r#"mutation {{ openAccount(name: "{account}", date: "{date}") }}"#);
            let body = operator(&fixture.schema, &open).await;
            assert!(body["errors"].is_null(), "{body}");
        }
        operator(&fixture.schema, CONNECT).await;
        let map = format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1", ledgerAccount: "Assets:Bank:Checking") {{ itemId }} }}"#
        );
        assert!(operator(&fixture.schema, &map).await["errors"].is_null());
        fixture.mock.synchronize_page(page(
            vec![
                mock::synchronize_transaction("t1", "acc1", 1.0, "2026-03-01", false),
                mock::synchronize_transaction("t2", "acc1", 1.0, "2026-07-01", false),
            ],
            vec![],
            vec![],
        ));

        let body = operator(&fixture.schema, &synchronize()).await;
        let result = &body["data"]["syncBank"];
        assert_eq!(result["imported"], 1, "{body}");
        assert_eq!(result["skippedBeforeStart"], 1);
        assert_eq!(result["needsReview"], serde_json::json!([]));
    }

    /// A bank account cannot be mapped to the suspense account itself.
    ///
    /// Bug-catch: such entries net to nothing on one account, and every
    /// transaction of the bank vanishes from the books.
    #[tokio::test]
    async fn a_bank_account_is_not_mapped_to_the_suspense_account() {
        let fixture = mapped(true).await;
        let map = format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc2", ledgerAccount: "Expenses:Uncategorized") {{ itemId }} }}"#
        );
        let body = operator(&fixture.schema, &map).await;
        assert_eq!(code(&body), Some("INVALID_INPUT"), "{body}");
    }

    /// A description longer than the ledger takes is cut, and imported.
    ///
    /// Bug-catch: passing it whole has the ledger refuse it for its size, a
    /// refusal that stops every later sync of the bank at that entry.
    #[tokio::test]
    async fn an_over_long_description_is_cut_and_imported() {
        let fixture = mapped(true).await;
        let mut long = mock::synchronize_transaction("t1", "acc1", 1.0, "2026-11-01", false);
        // One byte, then two-byte characters: the cut at 10,000 bytes falls
        // inside one, and must step back to its start.
        long["name"] = serde_json::json!(format!("a{}", "é".repeat(8_000)));
        long["merchant_name"] = serde_json::json!("m".repeat(5_000));
        fixture
            .mock
            .synchronize_page(page(vec![long], vec![], vec![]));

        let body = operator(&fixture.schema, &synchronize()).await;
        assert_eq!(body["data"]["syncBank"]["imported"], 1, "{body}");
        let journal = operator(&fixture.schema, JOURNAL).await;
        let entry = &journal["data"]["journal"].as_array().unwrap()[0];
        assert!(entry["narration"].as_str().unwrap().len() <= 10_000);
        assert!(entry["payee"].as_str().unwrap().len() <= 1_000);
    }

    fn more(added: Vec<Value>, cursor: &str) -> Value {
        serde_json::json!({
            "added": added, "modified": [], "removed": [],
            "next_cursor": cursor, "has_more": true,
        })
    }

    /// Every page of one sync is written and stored, the last one included:
    /// the next sync starts after it.
    ///
    /// Bug-catch: a page stored without the session noting it makes the next
    /// page's store look like a cursor moved under the sync, which then stops
    /// after one page while answering as if it had finished.
    #[tokio::test]
    async fn a_synchronize_stores_every_page() {
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(more(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                1.0,
                "2026-11-01",
                false,
            )],
            "c1",
        ));
        fixture.mock.synchronize_page(serde_json::json!({
            "added": [mock::synchronize_transaction("t2", "acc1", 2.0, "2026-11-02", false)],
            "modified": [], "removed": [], "next_cursor": "c2", "has_more": false,
        }));

        let body = operator(&fixture.schema, &synchronize()).await;
        assert_eq!(body["data"]["syncBank"]["imported"], 2, "{body}");
        assert!(body["data"]["syncBank"]["stoppedBy"].is_null());
        operator(&fixture.schema, &synchronize()).await;
        assert_eq!(
            fixture.mock.synchronize_bodies().last().unwrap()["cursor"],
            "c2"
        );
    }

    /// When Plaid restarts the pages, a transaction written before the
    /// restart that comes back with another amount is noted for review.
    ///
    /// Bug-catch: taking it for already imported keeps the old amount in the
    /// books with no word to the accountant.
    #[tokio::test]
    async fn a_restart_notes_what_changed_under_it() {
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(more(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                10.0,
                "2026-11-01",
                false,
            )],
            "c1",
        ));
        fixture
            .mock
            .synchronize_error(400, "TRANSACTIONS_SYNC_MUTATION_DURING_PAGINATION");
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                12.0,
                "2026-11-01",
                false,
            )],
            vec![],
            vec![],
        ));

        let body = operator(&fixture.schema, &synchronize()).await;
        let result = &body["data"]["syncBank"];
        assert_eq!(result["imported"], 1, "{body}");
        assert_eq!(result["alreadyImported"], 1);
        assert_eq!(result["needsReview"][0]["transactionId"], "t1", "{body}");
        assert!(
            fixture.mock.synchronize_bodies()[2].get("cursor").is_none(),
            "restarted"
        );
    }

    /// A restart goes back to the cursor of the last finished series, not to
    /// a page cursor a sync cut short stored.
    ///
    /// Bug-catch: restarting from a mid-series cursor, which Plaid keeps valid
    /// only within its series, can fail every later sync of the bank.
    #[tokio::test]
    async fn a_restart_goes_back_to_the_last_finished_series() {
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(page(vec![], vec![], vec![]));
        operator(&fixture.schema, &synchronize()).await;
        fixture.mock.synchronize_page(more(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                1.0,
                "2026-11-01",
                false,
            )],
            "c2",
        ));
        fixture.mock.synchronize_error(500, "INTERNAL_SERVER_ERROR");
        operator(&fixture.schema, &synchronize()).await;
        fixture
            .mock
            .synchronize_error(400, "TRANSACTIONS_SYNC_MUTATION_DURING_PAGINATION");

        operator(&fixture.schema, &synchronize()).await;
        let bodies = fixture.mock.synchronize_bodies();
        let count = bodies.len();
        assert_eq!(
            bodies[count - 2]["cursor"],
            "c2",
            "went on from its last page"
        );
        assert_eq!(
            bodies[count - 1]["cursor"],
            "c1",
            "restarted from the finished series"
        );
    }

    /// `createPlaidLinkToken(itemId:)` answers with a link token and no
    /// access token, and is admin only like the rest.
    ///
    /// Bug-catch: an update-mode token open to a write key lets anyone with
    /// one re-authorise the company's bank.
    #[tokio::test]
    async fn a_login_again_link_token_over_graphql() {
        let fixture = fixture(true).await;
        assert!(operator(&fixture.schema, CONNECT).await["errors"].is_null());
        let query = format!(
            r#"mutation {{ createPlaidLinkToken(itemId: "{ITEM_IDENTIFIER}") {{ linkToken expiration }} }}"#
        );

        let body = run(&fixture.schema, Role::Write, &query).await;
        assert_eq!(code(&body), Some("FORBIDDEN"), "{body}");
        let body = operator(&fixture.schema, &query).await;
        assert_eq!(
            body["data"]["createPlaidLinkToken"]["linkToken"], "link-sandbox-abc",
            "{body}"
        );
        assert!(!body.to_string().contains(ACCESS_TOKEN));
        let unknown = r#"mutation { createPlaidLinkToken(itemId: "nope") { linkToken } }"#;
        assert_eq!(
            code(&operator(&fixture.schema, unknown).await),
            Some("NO_SUCH_BANK")
        );
    }

    const HEALTH: &str = "{ connectedBanks { itemId lastSyncedAt lastErrorCode } }";

    /// `connectedBanks` shows when a bank last synced, and the code of a sync
    /// Plaid refused until one finishes again.
    ///
    /// Bug-catch: a sync that does not record a refusal leaves the app
    /// showing a bank as fine while its login has expired.
    #[tokio::test]
    async fn connected_banks_show_how_each_bank_synced() {
        let fixture = mapped(true).await;
        let banks = operator(&fixture.schema, HEALTH).await;
        assert!(
            banks["data"]["connectedBanks"][0]["lastSyncedAt"].is_null(),
            "{banks}"
        );

        operator(&fixture.schema, &synchronize()).await;
        let banks = operator(&fixture.schema, HEALTH).await;
        assert!(
            banks["data"]["connectedBanks"][0]["lastSyncedAt"].is_string(),
            "{banks}"
        );

        fixture.mock.synchronize_error(400, "ITEM_LOGIN_REQUIRED");
        let body = operator(&fixture.schema, &synchronize()).await;
        assert_eq!(
            body["errors"][0]["extensions"]["plaidCode"],
            "ITEM_LOGIN_REQUIRED"
        );
        let banks = operator(&fixture.schema, HEALTH).await;
        assert_eq!(
            banks["data"]["connectedBanks"][0]["lastErrorCode"], "ITEM_LOGIN_REQUIRED",
            "{banks}"
        );

        operator(&fixture.schema, &synchronize()).await;
        let banks = operator(&fixture.schema, HEALTH).await;
        assert!(
            banks["data"]["connectedBanks"][0]["lastErrorCode"].is_null(),
            "{banks}"
        );
    }

    /// The whole demo over GraphQL: a sandbox bank connected without Link,
    /// mapped, synced; its login reset and a login-again token made; its
    /// accounts read again and one unmapped.
    ///
    /// Bug-catch: any field of the demo missing from the schema stops a demo
    /// user at that step.
    #[tokio::test]
    async fn a_sandbox_demo_runs_end_to_end() {
        let fixture = fixture(true).await;
        for (account, date) in [
            ("Assets:Bank:Checking", "2026-01-01"),
            ("Expenses:Uncategorized", "2026-01-01"),
        ] {
            let open = format!(r#"mutation {{ openAccount(name: "{account}", date: "{date}") }}"#);
            assert!(operator(&fixture.schema, &open).await["errors"].is_null());
        }
        let body = operator(
            &fixture.schema,
            "mutation { connectSandboxBank { itemId institutionName accounts { accountId } } }",
        )
        .await;
        assert_eq!(
            body["data"]["connectSandboxBank"]["itemId"], ITEM_IDENTIFIER,
            "{body}"
        );
        let map = format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1", ledgerAccount: "Assets:Bank:Checking") {{ itemId }} }}"#
        );
        assert!(operator(&fixture.schema, &map).await["errors"].is_null());
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                4.5,
                "2026-11-01",
                false,
            )],
            vec![],
            vec![],
        ));
        let body = operator(&fixture.schema, &synchronize()).await;
        assert_eq!(body["data"]["syncBank"]["imported"], 1, "{body}");

        let reset = format!(r#"mutation {{ resetSandboxLogin(itemId: "{ITEM_IDENTIFIER}") }}"#);
        assert_eq!(
            operator(&fixture.schema, &reset).await["data"]["resetSandboxLogin"],
            true
        );
        let relink = format!(
            r#"mutation {{ createPlaidLinkToken(itemId: "{ITEM_IDENTIFIER}") {{ linkToken }} }}"#
        );
        assert!(operator(&fixture.schema, &relink).await["errors"].is_null());
        let refresh = format!(
            r#"mutation {{ refreshBankAccounts(itemId: "{ITEM_IDENTIFIER}") {{ accounts {{ accountId ledgerAccount }} }} }}"#
        );
        let body = operator(&fixture.schema, &refresh).await;
        assert_eq!(
            body["data"]["refreshBankAccounts"]["accounts"][0]["ledgerAccount"],
            "Assets:Bank:Checking",
            "{body}"
        );
        let unmap = format!(
            r#"mutation {{ unmapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1") {{ accounts {{ ledgerAccount }} }} }}"#
        );
        let body = operator(&fixture.schema, &unmap).await;
        assert!(
            body["data"]["unmapBankAccount"]["accounts"][0]["ledgerAccount"].is_null(),
            "{body}"
        );
        assert!(!body.to_string().contains(ACCESS_TOKEN));
    }

    /// A signed webhook body for `item_id`, and its `Plaid-Verification`
    /// header, the key set in the mock.
    fn signed_webhook(
        fixture: &Fixture,
        kind: &str,
        code: &str,
        error: Option<&str>,
    ) -> (axum::http::HeaderMap, axum::body::Bytes) {
        // A key of its own each time: the node caches a key by its id, as it
        // should, so a second key under one id would be refused.
        static KEYS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let number = KEYS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let signer = crate::plaid_webhook::tests::Signer::new(&format!("k{number}"));
        *fixture.mock.webhook_key.lock().unwrap() = Some(signer.jwk(None));
        let mut body = serde_json::json!({
            "webhook_type": kind, "webhook_code": code, "item_id": ITEM_IDENTIFIER,
            "environment": "sandbox",
        });
        if let Some(error) = error {
            body["error"] = serde_json::json!({ "error_code": error });
        }
        let body = body.to_string().into_bytes();
        let token = signer.token(&body, chrono::Utc::now().timestamp());
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("plaid-verification", token.parse().unwrap());
        (headers, axum::body::Bytes::from(body))
    }

    /// Deliver a webhook as Plaid does, once the node has its key: the first
    /// delivery of a key the node has not fetched is refused while the key is
    /// fetched, and Plaid redelivers.
    async fn deliver(
        fixture: &Fixture,
        headers: &axum::http::HeaderMap,
        body: axum::body::Bytes,
    ) -> axum::http::StatusCode {
        let plaid = Arc::clone(fixture.plaid.as_ref().expect("Plaid on"));
        let client = std::net::IpAddr::from([192, 0, 2, 1]);
        let token = headers
            .get("plaid-verification")
            .and_then(|token| token.to_str().ok());
        let _ = crate::plaid_webhook::tests::verify_settled(
            &plaid,
            token,
            &body,
            chrono::Utc::now().timestamp(),
            client,
        )
        .await;
        crate::plaid_webhook::handle(
            plaid,
            fixture.schema.clone(),
            fixture.tasks.clone(),
            client,
            headers,
            body,
        )
        .await
        .status()
    }

    /// Wait (up to two seconds) for `done` to hold.
    async fn eventually(mut done: impl AsyncFnMut() -> bool) -> bool {
        for _ in 0..100 {
            if done().await {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        false
    }

    /// By default (`plaid.webhookImport` left out), Plaid's "new
    /// transactions" webhook fetches into the bank-feed inbox on its own (008
    /// unit 3): the transaction waits there for a bookkeeper, and the books
    /// are unchanged.
    ///
    /// Bug-catch: a webhook that still runs `syncBank` writes `!` entries
    /// for a company that chose to have every transaction booked by a person.
    #[tokio::test]
    async fn a_webhook_fills_the_inbox_by_default() {
        let fixture = mapped(true).await;
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                3.0,
                "2026-11-01",
                false,
            )],
            vec![],
            vec![],
        ));
        let (headers, body) =
            signed_webhook(&fixture, "TRANSACTIONS", "SYNC_UPDATES_AVAILABLE", None);
        assert_eq!(
            deliver(&fixture, &headers, body).await,
            axum::http::StatusCode::OK
        );
        let plaid = Arc::clone(fixture.plaid.as_ref().unwrap());
        let waiting = eventually(async || {
            plaid
                .open_inbox()
                .await
                .is_ok_and(|open| open.inbox.contents().waiting.contains_key("t1"))
        })
        .await;
        assert!(waiting, "the webhook fetched t1 into the inbox");
        let journal = operator(&fixture.schema, "{ journal { links } }").await;
        assert!(!journal.to_string().contains("plaid-t1"), "{journal}");
    }

    /// With `plaid.webhookImport: "entries"`, Plaid's "new transactions"
    /// webhook syncs the bank on its own; its entries carry no `enteredBy`, as
    /// no person made them.
    ///
    /// Bug-catch: a webhook that only answers 200 imports nothing until an
    /// admin syncs, which is what webhooks were added to end.
    #[tokio::test]
    async fn a_webhook_syncs_the_bank_on_its_own() {
        let fixture = mapped_with(
            true,
            crate::config::PlaidConfiguration {
                webhook_import: crate::config::WebhookImport::Entries,
                ..mock::enabled()
            },
        )
        .await;
        fixture.mock.synchronize_page(page(
            vec![mock::synchronize_transaction(
                "t1",
                "acc1",
                3.0,
                "2026-11-01",
                false,
            )],
            vec![],
            vec![],
        ));
        let (headers, body) =
            signed_webhook(&fixture, "TRANSACTIONS", "SYNC_UPDATES_AVAILABLE", None);

        assert_eq!(
            deliver(&fixture, &headers, body).await,
            axum::http::StatusCode::OK
        );
        let journal = "{ journal { links enteredBy enteredAt } }";
        let imported = eventually(async || {
            operator(&fixture.schema, journal)
                .await
                .to_string()
                .contains("plaid-t1")
        })
        .await;
        assert!(imported, "the webhook's sync imported t1");
        let body = operator(&fixture.schema, journal).await;
        let entry = body["data"]["journal"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["links"] == serde_json::json!(["plaid-t1"]))
            .unwrap()
            .clone();
        assert!(entry["enteredBy"].is_null(), "{entry}");
        assert!(entry["enteredAt"].is_null(), "{entry}");
    }

    /// Plaid's error webhook keeps its code on the bank, for the app.
    ///
    /// Bug-catch: a broken login Plaid reported stays invisible until the
    /// next sync fails.
    #[tokio::test]
    async fn an_error_webhook_marks_the_bank() {
        let fixture = mapped(true).await;
        let (headers, body) =
            signed_webhook(&fixture, "ITEM", "ERROR", Some("ITEM_LOGIN_REQUIRED"));

        assert_eq!(
            deliver(&fixture, &headers, body).await,
            axum::http::StatusCode::OK
        );
        let marked = eventually(async || {
            operator(&fixture.schema, HEALTH).await["data"]["connectedBanks"][0]["lastErrorCode"]
                == "ITEM_LOGIN_REQUIRED"
        })
        .await;
        assert!(marked);
    }

    /// A webhook that is not Plaid's — unsigned, or its body changed — is
    /// refused with 401 and does nothing.
    ///
    /// Bug-catch: acting before verifying lets anyone start syncs and mark
    /// banks broken.
    #[tokio::test]
    async fn an_unverified_webhook_does_nothing() {
        let fixture = mapped(true).await;
        let (headers, _) = signed_webhook(&fixture, "ITEM", "ERROR", Some("ITEM_LOGIN_REQUIRED"));
        let forged = axum::body::Bytes::from(
            serde_json::json!({
                "webhook_type": "ITEM", "webhook_code": "ERROR", "item_id": ITEM_IDENTIFIER,
                "error": { "error_code": "FORGED" },
            })
            .to_string(),
        );
        assert_eq!(
            deliver(&fixture, &headers, forged.clone()).await,
            axum::http::StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            deliver(&fixture, &axum::http::HeaderMap::new(), forged).await,
            axum::http::StatusCode::UNAUTHORIZED
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let banks = operator(&fixture.schema, HEALTH).await;
        assert!(
            banks["data"]["connectedBanks"][0]["lastErrorCode"].is_null(),
            "{banks}"
        );
    }

    const NOTICE: &str = "{ connectedBanks { lastNotice lastNoticeAt lastErrorCode } }";

    /// A consent notice from a webhook is kept apart from the error code: a
    /// sync that finishes leaves it, a repaired login clears it. The webhook's
    /// work is one of the ledger's tasks.
    ///
    /// Bug-catch: a notice kept as the error code is wiped by the next sync,
    /// days before the bank's access ends; work outside the ledger's tasks
    /// goes on writing after the ledger stops.
    #[tokio::test]
    async fn a_consent_notice_outlives_a_synchronize() {
        let fixture = mapped(true).await;
        let (headers, body) = signed_webhook(&fixture, "ITEM", "PENDING_EXPIRATION", None);
        assert_eq!(
            deliver(&fixture, &headers, body).await,
            axum::http::StatusCode::OK
        );
        assert_eq!(
            fixture.tasks.lock().unwrap().len(),
            1,
            "one of the ledger's tasks"
        );
        let noted = eventually(async || {
            operator(&fixture.schema, NOTICE).await["data"]["connectedBanks"][0]["lastNotice"]
                == "PENDING_EXPIRATION"
        })
        .await;
        assert!(noted);

        operator(&fixture.schema, &synchronize()).await;
        let banks = operator(&fixture.schema, NOTICE).await;
        assert_eq!(
            banks["data"]["connectedBanks"][0]["lastNotice"], "PENDING_EXPIRATION",
            "{banks}"
        );
        assert!(banks["data"]["connectedBanks"][0]["lastNoticeAt"].is_string());

        let (headers, body) = signed_webhook(&fixture, "ITEM", "LOGIN_REPAIRED", None);
        assert_eq!(
            deliver(&fixture, &headers, body).await,
            axum::http::StatusCode::OK
        );
        let cleared = eventually(async || {
            operator(&fixture.schema, NOTICE).await["data"]["connectedBanks"][0]["lastNotice"]
                .is_null()
        })
        .await;
        assert!(cleared);
    }

    /// A bank with a consent notice, the notice kept by a webhook.
    async fn noticed() -> Fixture {
        let fixture = mapped(true).await;
        let (headers, body) = signed_webhook(&fixture, "ITEM", "PENDING_EXPIRATION", None);
        assert_eq!(
            deliver(&fixture, &headers, body).await,
            axum::http::StatusCode::OK
        );
        let noted = eventually(async || {
            operator(&fixture.schema, NOTICE).await["data"]["connectedBanks"][0]["lastNotice"]
                == "PENDING_EXPIRATION"
        })
        .await;
        assert!(noted);
        fixture
    }

    /// The public token of a login done again in Link's update mode, passed
    /// to `connectBank`, clears the bank's consent notice: Plaid sends no
    /// webhook for a renewal made that way.
    ///
    /// Bug-catch: a notice not cleared there stays on the bank after the
    /// person renewed it, and the app asks them to renew it forever.
    #[tokio::test]
    async fn a_login_done_again_clears_the_notice() {
        let fixture = noticed().await;
        let again = r#"mutation { connectBank(publicToken: "public-sandbox-xyz") { itemId lastNotice lastNoticeAt } }"#;
        let body = operator(&fixture.schema, again).await;
        assert!(body["errors"].is_null(), "{body}");
        assert!(
            body["data"]["connectBank"]["lastNotice"].is_null(),
            "{body}"
        );
        let banks = operator(&fixture.schema, NOTICE).await;
        assert!(
            banks["data"]["connectedBanks"][0]["lastNotice"].is_null(),
            "{banks}"
        );
        assert!(banks["data"]["connectedBanks"][0]["lastNoticeAt"].is_null());
    }

    /// `LOGIN_REPAIRED` clears the notice even with a webhook sync of the
    /// bank queued already, and has that sync go once more.
    ///
    /// Bug-catch: the clearing done only with a sync of its own is lost
    /// whenever a sync is queued, and the notice stays.
    #[tokio::test]
    async fn a_repaired_login_clears_the_notice_with_a_synchronize_queued() {
        let fixture = noticed().await;
        let plaid = Arc::clone(fixture.plaid.as_ref().unwrap());
        let mut queued = plaid
            .queue_webhook_synchronize(ITEM_IDENTIFIER)
            .expect("free");
        let (headers, body) = signed_webhook(&fixture, "ITEM", "LOGIN_REPAIRED", None);
        assert_eq!(
            deliver(&fixture, &headers, body).await,
            axum::http::StatusCode::OK
        );
        let banks = operator(&fixture.schema, NOTICE).await;
        assert!(
            banks["data"]["connectedBanks"][0]["lastNotice"].is_null(),
            "{banks}"
        );
        assert!(queued.go_again(), "the queued sync goes once more");
    }

    /// 011 unit 3b (the UI's item 3), as the account cards call it: a bank
    /// connected with balances shows them on `connectedBanks` — a checking
    /// account's as Plaid gives it, a card's current balance turned to the
    /// ledger's sign (what is owed, negative) and its unused credit as given
    /// — with when they were read and, where Plaid says, when the bank
    /// updated them; an account whose balance does not read has none; a
    /// loan paid off reads `0`, never `-0`. A sync page listing an account
    /// brings its new balance; one it lists unreadably, or not at all, keeps
    /// its own. `refreshBankAccounts` reads them again — Plaid's `-0.0` as a
    /// zero without a sign — and an unreadable one there keeps the last.
    ///
    /// Bug-catch: WU-R155 (`/accounts/get`'s balances dropped), WU-R156 (a
    /// sync page's balances dropped), WU-R157 (a page's balances not
    /// stored), WU-R158 (a card's balance in Plaid's sign), WU-R159 (a
    /// card's unused credit turned too), WU-R160 (a refresh's unreadable
    /// balance wiping the last), WU-R161 (a turned zero shown `-0`).
    #[tokio::test]
    async fn the_bank_balances_plaid_sends_are_kept() {
        const BANKS: &str = "{ connectedBanks { accounts { accountId currentBalance { number currency } availableBalance { number currency } balanceReadAt balanceUpdatedAt } } }";
        let fixture = fixture(true).await;
        let accounts = |checking: Value, card: Value| {
            serde_json::json!([
                { "account_id": "acc1", "name": "Plaid Checking", "mask": "0000",
                  "type": "depository", "subtype": "checking", "balances": checking },
                { "account_id": "acc2", "name": "Plaid Credit Card", "mask": "3333",
                  "type": "credit", "subtype": "credit card", "balances": card },
                { "account_id": "acc3", "name": "Plaid Saving", "mask": "1111",
                  "type": "depository", "subtype": "savings",
                  "balances": { "current": "a lot", "iso_currency_code": "USD" } },
                { "account_id": "acc4", "name": "Plaid Money Market", "mask": "4444",
                  "type": "depository", "subtype": "money market",
                  "balances": { "current": 2500, "iso_currency_code": "USD" } },
                { "account_id": "acc5", "name": "Plaid Student Loan", "mask": "5555",
                  "type": "loan", "subtype": "student",
                  "balances": { "current": 0, "iso_currency_code": "USD" } },
            ])
        };
        *fixture.mock.accounts.lock().unwrap() = Some(accounts(
            serde_json::json!({ "current": 110.5, "available": 100, "iso_currency_code": "USD",
                "last_updated_datetime": "2026-11-30T12:00:00Z" }),
            serde_json::json!({ "current": 500.25, "available": 1499.75,
                "iso_currency_code": "USD" }),
        ));
        for account in ["Assets:Bank:Checking", "Expenses:Uncategorized"] {
            let body = operator(
                &fixture.schema,
                &format!(r#"mutation {{ openAccount(name: "{account}", date: "2026-01-01") }}"#),
            )
            .await;
            assert!(body["errors"].is_null(), "{body}");
        }
        let body = operator(&fixture.schema, CONNECT).await;
        assert!(body["errors"].is_null(), "{body}");
        let map = format!(
            r#"mutation {{ mapBankAccount(itemId: "{ITEM_IDENTIFIER}", accountId: "acc1", ledgerAccount: "Assets:Bank:Checking") {{ accounts {{ accountId }} }} }}"#
        );
        let body = operator(&fixture.schema, &map).await;
        assert!(body["errors"].is_null(), "{body}");

        let shown = |body: &Value, account: &str| -> Value {
            body["data"]["connectedBanks"][0]["accounts"]
                .as_array()
                .unwrap_or_else(|| panic!("{body}"))
                .iter()
                .find(|shown| shown["accountId"] == account)
                .cloned()
                .unwrap_or_else(|| panic!("{account}: {body}"))
        };
        let usd = |number: &str| serde_json::json!({ "number": number, "currency": "USD" });
        let banks = operator(&fixture.schema, BANKS).await;
        let checking = shown(&banks, "acc1");
        assert_eq!(checking["currentBalance"], usd("110.5"), "{banks}");
        assert_eq!(checking["availableBalance"], usd("100"));
        assert_eq!(checking["balanceUpdatedAt"], "2026-11-30T12:00:00+00:00");
        assert!(checking["balanceReadAt"].is_string());
        let card = shown(&banks, "acc2");
        assert_eq!(
            card["currentBalance"],
            usd("-500.25"),
            "owed: the ledger's sign"
        );
        assert_eq!(
            card["availableBalance"],
            usd("1499.75"),
            "unused credit, as given"
        );
        assert!(card["balanceUpdatedAt"].is_null());
        let saving = shown(&banks, "acc3");
        assert!(saving["currentBalance"].is_null(), "{banks}");
        assert!(saving["balanceReadAt"].is_null());
        assert_eq!(
            shown(&banks, "acc5")["currentBalance"],
            usd("0"),
            "a loan paid off: 0, as its posted balance reads, not -0"
        );

        let mut synchronize_page_answer = page(vec![], vec![], vec![]);
        synchronize_page_answer["accounts"] = serde_json::json!([
            { "account_id": "acc1", "balances": { "current": 90, "iso_currency_code": "USD" } },
            { "account_id": "acc2", "balances": { "current": null, "iso_currency_code": "USD" } },
        ]);
        fixture.mock.synchronize_page(synchronize_page_answer);
        let body = operator(&fixture.schema, &synchronize()).await;
        assert!(body["errors"].is_null(), "{body}");
        let banks = operator(&fixture.schema, BANKS).await;
        assert_eq!(
            shown(&banks, "acc1")["currentBalance"],
            usd("90"),
            "{banks}"
        );
        assert!(
            shown(&banks, "acc1")["availableBalance"].is_null(),
            "the page's balance as a whole"
        );
        assert_eq!(
            shown(&banks, "acc2")["currentBalance"],
            usd("-500.25"),
            "unreadable on the page: kept"
        );
        assert_eq!(
            shown(&banks, "acc4")["currentBalance"],
            usd("2500"),
            "not on the page: kept"
        );

        *fixture.mock.accounts.lock().unwrap() = Some(accounts(
            serde_json::json!({ "current": -0.0, "iso_currency_code": "USD" }),
            serde_json::json!({ "current": "owed", "iso_currency_code": "USD" }),
        ));
        let refresh = format!(
            r#"mutation {{ refreshBankAccounts(itemId: "{ITEM_IDENTIFIER}") {{ itemId }} }}"#
        );
        let body = operator(&fixture.schema, &refresh).await;
        assert!(body["errors"].is_null(), "{body}");
        let banks = operator(&fixture.schema, BANKS).await;
        assert_eq!(
            shown(&banks, "acc1")["currentBalance"],
            usd("0.0"),
            "Plaid's -0.0: a zero without a sign: {banks}"
        );
        assert_eq!(
            shown(&banks, "acc2")["currentBalance"],
            usd("-500.25"),
            "unreadable on a refresh: kept"
        );
    }
}
