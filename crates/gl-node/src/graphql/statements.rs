//! Bank statements over GraphQL (`docs/build-log/017-imports`, unit 5a):
//! `uploadBankStatement` puts the rows a person's app read from a statement
//! in the bank inbox, for a ledger account; `statementUploads` lists what
//! was uploaded; `removeStatementUpload` takes an upload's waiting rows back
//! out. Nothing here writes to the books.

use async_graphql::{ComplexObject, Context, Enum, InputObject, Result, SimpleObject};
use ledger::service::ServiceError;

use super::mutation::{entered_by, now_in_utc, service_error_to_graphql};
use super::plaid::{ledger, refused};
use super::scalars::{DateScalar, DecimalScalar};
use super::types::name_of;
use crate::bank_inbox::{InboxContents, InboxError};
use crate::statement_inbox::{
    OpenStatements, Refused, StatementRow, Statements, StatementsError, Uploading,
};

/// The most rows one `uploadBankStatement` takes.
const MAXIMUM_ROWS: usize = 5_000;

/// The most characters of a row's description, payee or bank id, and of a
/// statement's name.
const MAXIMUM_TEXT_CHARS: usize = 500;

/// Where a row of the bank inbox came from.
#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxSource {
    /// A bank connected through Plaid.
    Feed,
    /// A bank statement a person uploaded (017 unit 5a).
    File,
}

/// A row of a bank statement, as the app read it.
#[derive(InputObject, Debug, Clone)]
#[graphql(name = "StatementRow")]
pub struct StatementRowInput {
    pub date: DateScalar,
    /// As the bank account's line will carry it: money out is negative.
    pub amount: DecimalScalar,
    pub currency: String,
    /// The bank's text for it.
    pub description: Option<String>,
    pub payee: Option<String>,
    /// The bank's own id for the transaction, when the statement has one
    /// (an OFX `FITID`): a later upload knows the row by it where its
    /// date, amount and currency are the same, whatever its words (021).
    #[graphql(name = "bankId")]
    pub bank_identifier: Option<String>,
}

/// A bank statement uploaded for a ledger account (017 unit 5a): kept on the
/// server it was sent to, as the bank inbox is.
#[derive(SimpleObject, Debug, Clone, PartialEq, Eq)]
#[graphql(complex)]
pub struct StatementUpload {
    #[graphql(name = "id")]
    pub identifier: String,
    pub ledger_account: String,
    /// The file's name, as `uploadBankStatement` was told.
    pub name: String,
    /// The user id of who sent it; null: a node's operator key.
    pub by: Option<String>,
    /// When it was begun, in UTC.
    pub at: String,
    /// The rows sent, over every call of the upload.
    pub sent: i32,
    /// Those it brought to the inbox.
    pub added: i32,
    /// Those the account's statements had already when they were sent: by
    /// the bank's id with the same date, amount and currency, or with no
    /// id the same date, amount, currency, description and payee, copy for
    /// copy. Such a row is this upload's
    /// too.
    pub skipped: i32,
    /// Its rows still waiting in the inbox now, not yet booked or ignored:
    /// those it brought, and those it shares.
    pub waiting: i32,
}

#[ComplexObject]
impl StatementUpload {
    /// The name of the person in `by`, as `Transaction.enteredByName`.
    async fn by_name(&self, context: &Context<'_>) -> Option<String> {
        name_of(context, self.by.as_ref()?).await
    }
}

fn count(number: usize) -> i32 {
    i32::try_from(number).unwrap_or(i32::MAX)
}

/// The upload at `place` of `contents`, as the API shows it.
fn shown(contents: &InboxContents, place: usize) -> StatementUpload {
    let upload = &contents.uploads[place];
    StatementUpload {
        identifier: upload.identifier.clone(),
        ledger_account: upload.ledger_account.clone(),
        name: upload.name.clone(),
        by: upload.by.clone(),
        at: upload.at.clone(),
        sent: count(upload.sent),
        added: count(upload.added),
        skipped: count(upload.skipped),
        waiting: count(crate::statement_inbox::waiting_of(contents, upload)),
    }
}

/// The store's failure as the API says it.
pub(super) fn store_failed(error: impl Into<StatementsError>) -> async_graphql::Error {
    match error.into() {
        StatementsError::Stopping => {
            let stopping = crate::plaid::PlaidError::Closing;
            refused(stopping.code(), stopping.to_string())
        }
        StatementsError::Store(InboxError::Full(why)) => refused("BANK_INBOX_FULL", why.to_owned()),
        StatementsError::Store(other) => {
            tracing::error!(error = %other, "the statement rows could not be read or written");
            refused("INTERNAL", "internal storage error".to_owned())
        }
    }
}

/// The statement rows of the request's ledger.
async fn statements_of(context: &Context<'_>) -> Result<Statements> {
    let service = ledger(context)?.read().await;
    Ok(Statements::beside(service.file_path()))
}

/// The statements' rows, held, and as the books leave them: a deleted
/// entry's row back among them, a restored one's gone (017 unit 5b). Every
/// read or change of them begins here, so none sees them as they were
/// before the books changed. A failure to put back is logged: the next
/// call tries again.
pub(super) async fn open_statements(context: &Context<'_>) -> Result<OpenStatements> {
    let statements = statements_of(context).await?;
    let mut open = statements.open().await.map_err(store_failed)?;
    let put_back = super::bank_returns::put_back_statements(ledger(context)?, &mut open.inbox);
    if let Err(error) = put_back.await {
        tracing::warn!(%error, "deleted entries' statement rows not put back yet");
    }
    Ok(open)
}

fn invalid(message: String) -> async_graphql::Error {
    service_error_to_graphql(ServiceError::InvalidInput { message })
}

/// Whether `text` is one a row or an upload may carry.
fn fits(text: Option<&str>) -> bool {
    text.is_none_or(|text| {
        text.chars().count() <= MAXIMUM_TEXT_CHARS && !text.chars().any(char::is_control)
    })
}

/// `rows` as the store takes them, or the first that can't be taken, by its
/// place.
fn rows_from(rows: Vec<StatementRowInput>) -> Result<Vec<StatementRow>> {
    let mut taken = Vec::with_capacity(rows.len());
    for (place, row) in rows.into_iter().enumerate() {
        let texts = [&row.description, &row.payee, &row.bank_identifier];
        let currency = ledger::parse::validate_currency(&row.currency);
        let why = if let Err(why) = currency {
            Some(why)
        } else if texts.iter().all(|text| fits(text.as_deref())) {
            None
        } else {
            Some(format!(
                "a description, payee or bank id is at most {MAXIMUM_TEXT_CHARS} characters, \
                 without control characters"
            ))
        };
        if let Some(why) = why {
            return Err(invalid(format!("row {place}: {why}")));
        }
        let blank = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
        taken.push(StatementRow {
            date: row.date.0,
            amount: row.amount.0,
            currency: row.currency,
            description: blank(row.description),
            payee: blank(row.payee),
            bank_identifier: blank(row.bank_identifier),
        });
    }
    Ok(taken)
}

/// `uploadBankStatement`.
pub(super) async fn upload_bank_statement(
    context: &Context<'_>,
    (ledger_account, name, rows): (String, String, Vec<StatementRowInput>),
    going_on: Option<String>,
    part: Option<i32>,
) -> Result<StatementUpload> {
    let part = match part.map(u32::try_from) {
        Some(Err(_)) => return Err(invalid("a part's number is not below 0".to_owned())),
        Some(Ok(part)) => Some(part),
        None => None,
    };
    if rows.is_empty() || rows.len() > MAXIMUM_ROWS {
        return Err(invalid(format!(
            "a call takes from 1 to {MAXIMUM_ROWS} rows; this one has {}",
            rows.len()
        )));
    }
    if name.trim().is_empty() || !fits(Some(&name)) {
        return Err(invalid(format!(
            "a statement's name is not blank, at most {MAXIMUM_TEXT_CHARS} characters, without \
             control characters"
        )));
    }
    let rows = rows_from(rows)?;
    {
        let service = ledger(context)?.read().await;
        // An account open now, as a bank account is mapped to one: a row
        // dated before it opened is told so when it is booked.
        let accounts = service.accounts().summaries().into_iter();
        let mut open_now = accounts.filter(|account| account.closed_on.is_none());
        if !open_now.any(|account| account.name == ledger_account) {
            return Err(service_error_to_graphql(ServiceError::AccountNotOpen {
                account: ledger_account,
            }));
        }
    }
    let by = entered_by(context);
    let at = now_in_utc();
    let fresh = crate::access_list::new_record_nonce();
    let uploading = Uploading {
        ledger_account: &ledger_account,
        name: name.trim(),
        by: by.as_deref(),
        at: &at,
        going_on: going_on.as_deref(),
        fresh: &fresh,
        part,
    };
    let mut open = open_statements(context).await?;
    let taken = open.inbox.update(|contents| {
        crate::statement_inbox::take(
            contents,
            &uploading,
            rows,
            crate::access_list::new_record_nonce,
        )
    });
    match taken.map_err(store_failed)? {
        Ok(place) => {
            let upload = shown(open.inbox.contents(), place);
            // Counts only: no row's amount or text reaches the log.
            tracing::info!(
                sent = upload.sent,
                added = upload.added,
                skipped = upload.skipped,
                "a bank statement's rows taken into the inbox"
            );
            Ok(upload)
        }
        Err(Refused::NoSuchUpload) => Err(refused(
            "NO_SUCH_UPLOAD",
            "no such upload of that account to go on with".to_owned(),
        )),
    }
}

/// `removeStatementUpload`: how many rows left the inbox.
pub(super) async fn remove_statement_upload(
    context: &Context<'_>,
    identifier: &str,
) -> Result<i32> {
    let mut open = open_statements(context).await?;
    let removed = open
        .inbox
        .update(|contents| crate::statement_inbox::remove(contents, identifier));
    match removed.map_err(store_failed)? {
        Some(left) => Ok(count(left)),
        None => Err(refused("NO_SUCH_UPLOAD", "no such upload".to_owned())),
    }
}

/// `statementUploads`: the latest first.
pub(super) async fn statement_uploads(
    context: &Context<'_>,
    ledger_account: Option<String>,
) -> Result<Vec<StatementUpload>> {
    let open = open_statements(context).await?;
    let contents = open.inbox.contents();
    let places = (0..contents.uploads.len()).rev();
    let uploads = places.map(|place| shown(contents, place));
    let of_the_account = uploads.filter(|upload| {
        ledger_account
            .as_ref()
            .is_none_or(|account| &upload.ledger_account == account)
    });
    Ok(of_the_account.collect())
}
