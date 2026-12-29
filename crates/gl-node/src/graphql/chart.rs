//! A chart of accounts opened in one call, with each account's first entries
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 27): all or none.

use std::sync::Arc;

use async_graphql::{Context, ErrorExtensions, InputObject, Result, SimpleObject};
use ledger::model::Directive;
use ledger::service::{AccountsWriter, EntryMetadata, ServiceError, TransactionInput};
use security::signing::{SignableMessage, SignatureProvider};

use super::broadcast::TransactionBroadcast;
use super::mutation::{
    entered_by, entry_from, gossip_after_unlock, now_in_utc, service_error_to_graphql,
};
use super::query::transaction_to_graphql;
use super::scalars::{DateScalar, TransactionIdentifier};
use super::types::{MetadataEntryInput, Transaction};
use super::{inputs, SharedLedger};
use crate::account_metadata::Clearing;
use crate::ledger_commit::{
    acquire_write_permit, commit_pending, prepare_or_recover, room_for_changes,
};

/// An account to open, as `openAccount`'s arguments, with its first entries.
#[derive(InputObject, Debug, Clone)]
pub struct AccountToOpen {
    pub name: String,
    pub date: DateScalar,
    /// The currencies it holds; none, or empty, for any.
    pub currencies: Option<Vec<String>>,
    /// Its `ui-` keys, as `openAccount` takes them.
    pub metadata: Option<Vec<MetadataEntryInput>>,
    /// Entries written only if this call opens the account: its opening
    /// balance, say. They may use any account of the call.
    pub entries: Option<Vec<inputs::TransactionInput>>,
}

/// An account of an `openAccounts` the books had already.
#[derive(SimpleObject, Debug, Clone, PartialEq, Eq)]
pub struct SkippedAccount {
    /// Its place in `accounts`, from 0.
    pub place: i32,
    pub name: String,
    /// True: it is closed now. A name is never used twice.
    pub closed: bool,
}

/// What keeps an `openAccounts` from being made.
#[derive(SimpleObject, Debug, Clone, PartialEq, Eq)]
pub struct RefusedAccount {
    /// The account's place in `accounts`, from 0. Null: no one account, but
    /// what the call comes to (the room left in the ledger).
    pub place: Option<i32>,
    /// Its name as sent; null with no place.
    pub name: Option<String>,
    /// For an entry of the account, its place among `entries`, from 0; null
    /// when the account itself is refused.
    pub entry: Option<i32>,
    /// As `openAccount` or `appendTransaction` would refuse it:
    /// `INVALID_ACCOUNT_NAME`, `INVALID_CURRENCY`, `INVALID_INPUT` (a name
    /// twice in the call, a key a client may not write), `ACCOUNT_NOT_OPEN`,
    /// `UNBALANCED_TRANSACTION`, `PERIOD_CLOSED` (023, with `closingDate`),
    /// `RESOURCE_LIMIT_EXCEEDED`, …
    pub code: String,
    pub message: String,
    /// With `PERIOD_CLOSED`, the date the books are closed through.
    pub closing_date: Option<DateScalar>,
}

/// What an `openAccounts` did.
#[derive(SimpleObject, Debug, Clone, Default)]
pub struct AccountsOpened {
    /// The accounts opened, by name, in the order sent. Empty with any
    /// refusal.
    pub opened: Vec<String>,
    /// The accounts the books had already: left as they are, their entries
    /// not written.
    pub skipped: Vec<SkippedAccount>,
    /// Every refusal. With any, nothing was written.
    pub refused: Vec<RefusedAccount>,
    /// The txids of the entries written, in the order sent. An entry the
    /// books held already is not written again, and not listed.
    pub entries: Vec<TransactionIdentifier>,
}

/// The code an error of this API carries, or `INVALID_INPUT`.
fn code_of(error: &async_graphql::Error) -> String {
    let code = error.extensions.as_ref();
    let code = code.and_then(|extensions| match extensions.get("code") {
        Some(async_graphql::Value::String(code)) => Some(code.clone()),
        _ => None,
    });
    code.unwrap_or_else(|| "INVALID_INPUT".to_owned())
}

/// `openAccounts`.
pub(super) async fn open_accounts(
    context: &Context<'_>,
    accounts: Vec<AccountToOpen>,
) -> Result<AccountsOpened> {
    // Counted as sent, before anything is refused.
    let most = ledger::service::MAXIMUM_ACCOUNTS_OPENED;
    let entries = accounts
        .iter()
        .filter_map(|account| account.entries.as_ref());
    let entries: usize = entries.map(Vec::len).sum();
    if accounts.len() > most || entries > most {
        return Err(service_error_to_graphql(ServiceError::InvalidInput {
            message: format!(
                "at most {most} accounts and {most} entries a call; this one has {} and {entries}",
                accounts.len()
            ),
        }));
    }
    let names: Vec<String> = accounts
        .iter()
        .map(|account| account.name.clone())
        .collect();
    let place = |place: usize| i32::try_from(place).ok();
    // What the API itself refuses, in its place; the account still goes to
    // the ledger, without what was refused, so the rest is judged as if it
    // would open, with nothing written.
    let mut refused = Vec::new();
    let mut to_open = Vec::with_capacity(accounts.len());
    // For each account, the places as sent of the entries handed on.
    let mut handed_on: Vec<Vec<usize>> = Vec::with_capacity(accounts.len());
    for (index, account) in accounts.into_iter().enumerate() {
        let mut refuse = |entry: Option<usize>, error: &async_graphql::Error| {
            refused.push(RefusedAccount {
                place: place(index),
                name: Some(names[index].clone()),
                entry: entry.and_then(place),
                code: code_of(error),
                message: error.message.clone(),
                // Only the call's own reading of what was sent: never
                // `PERIOD_CLOSED`, which the ledger's refusals below carry.
                closing_date: None,
            });
        };
        let requested = account.metadata.unwrap_or_default();
        let fields = super::account::requested(requested, Clearing::Refused);
        let fields = fields.unwrap_or_else(|error| {
            refuse(None, &error);
            ledger::model::Metadata::new()
        });
        let mut entries: Vec<(TransactionInput, EntryMetadata)> = Vec::new();
        let mut sent = Vec::new();
        for (entry, input) in account.entries.unwrap_or_default().into_iter().enumerate() {
            match entry_from(input) {
                Ok(ready) => {
                    entries.push(ready);
                    sent.push(entry);
                }
                Err(error) => refuse(Some(entry), &error),
            }
        }
        handed_on.push(sent);
        to_open.push(ledger::service::AccountToOpen {
            name: account.name,
            date: account.date.0,
            currencies: account.currencies.unwrap_or_default(),
            fields,
            entries,
        });
    }
    let ledger = context.data::<SharedLedger>().map_err(|_| {
        async_graphql::Error::new("Ledger service not initialized")
            .extend_with(|_, extension| extension.set("code", "INTERNAL"))
    })?;
    let permit = acquire_write_permit(ledger).await;
    let mut service = ledger.write().await;
    let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();
    let entered_by = entered_by(context);
    let entered_at = now_in_utc();
    let stages = refused.is_empty();
    let made = {
        let mut fits = room_for_changes(&service);
        let writer = AccountsWriter {
            entered_by: entered_by.as_deref(),
            entered_at: &entered_at,
            fits: &mut fits,
            sign: &|identifier, parents, lamport, is_transaction| {
                signer.as_ref()?.sign(&SignableMessage {
                    content_identifier: identifier,
                    is_transaction,
                    parents,
                    lamport,
                })
            },
        };
        service.open_accounts_staged(to_open, writer, stages)
    };
    let made = made.map_err(service_error_to_graphql)?;
    // With nothing written too: see `corrections::change`.
    let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
        .await
        .map_err(service_error_to_graphql)?;
    let records: Vec<(Option<Transaction>, Option<Directive>)> = made
        .written
        .iter()
        .map(|identifier| {
            let record = service.get_directive(identifier).cloned();
            let shown = match &record {
                Some(Directive::Transaction(entry)) => Some(transaction_to_graphql(
                    service.read_model(),
                    entry,
                    identifier.clone(),
                    true,
                )),
                _ => None,
            };
            (shown, record)
        })
        .collect();
    drop(service);
    commit_pending(ledger, pending, permit)
        .await
        .map_err(service_error_to_graphql)?;
    let (shown, records): (Vec<_>, Vec<_>) = records.into_iter().unzip();
    if let Ok(broadcast) = context.data::<TransactionBroadcast>() {
        for shown in shown.into_iter().flatten() {
            broadcast.publish(shown);
        }
    }
    for record in records {
        gossip_after_unlock(context, record).await;
    }

    for refusal in made.refused {
        let message = match &refusal.error {
            ServiceError::Io(io_error) => {
                tracing::error!(%io_error, "ledger I/O error judging accounts to open");
                "internal storage error".to_owned()
            }
            error => error.to_string(),
        };
        let entry = refusal.place.zip(refusal.entry);
        let entry = entry.and_then(|(account, entry)| handed_on[account].get(entry).copied());
        refused.push(RefusedAccount {
            place: refusal.place.and_then(place),
            name: refusal.place.map(|account| names[account].clone()),
            entry: entry.and_then(place),
            code: refusal.error.error_code().to_owned(),
            message,
            closing_date: super::closing::closing_date_of(Some(&refusal.error)),
        });
    }
    refused.sort_by_key(|refusal| (refusal.place.unwrap_or(i32::MAX), refusal.entry));
    let skipped = made.skipped.into_iter();
    Ok(AccountsOpened {
        opened: made
            .opened
            .iter()
            .map(|&account| names[account].clone())
            .collect(),
        skipped: skipped
            .filter_map(|(account, closed)| {
                Some(SkippedAccount {
                    place: place(account)?,
                    name: names[account].clone(),
                    closed,
                })
            })
            .collect(),
        refused,
        entries: made
            .entries
            .into_iter()
            .map(TransactionIdentifier)
            .collect(),
    })
}
