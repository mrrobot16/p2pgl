//! Cleared marks through the API (`docs/build-log/019-cleared-marks`):
//! `setCleared` marks lines of the books as shown by the bank, and takes the
//! mark off. A mark is a record of its own (`ledger::cleared_record`), not an
//! edit: the entries keep their txids and their histories. Unmarking a
//! reconciled line sets it back (022): it is then neither reconciled nor
//! marked. Which lines are cleared is the books' one rule
//! (`ledger::cleared_record::ClearedMarks::lines`), which every read of a
//! line goes by (`Posting.cleared`).

use std::collections::HashMap;
use std::sync::Arc;

use async_graphql::{Context, InputObject, Result, SimpleObject};
use ledger::cleared_record::{
    is_clearable_account, line_names, LineStatus, MARKED_AT, MAXIMUM_LINES,
};
use ledger::corrections::{bank_lines, is_voided};
use ledger::model::Metadata;
use ledger::read_model::ReadModel;
use security::signing::{SignableMessage, SignatureProvider};

use super::mutation::{gossip_after_unlock, service_error_to_graphql};
use super::plaid::{ledger, refused};
use super::scalars::TransactionIdentifier;
use super::types::ClearedStatus;
use crate::access_control::{Caller, CallerIdentifier};
use crate::ledger_commit::{
    acquire_write_permit, commit_pending, prepare_or_recover, refuse_if_local_write_cannot_fit,
    LocalWrite,
};

/// One line to mark, or to take the mark off.
#[derive(InputObject, Debug, Clone)]
pub struct ClearedLineInput {
    /// The entry's current version.
    #[graphql(name = "txid")]
    pub entry_identifier: TransactionIdentifier,
    /// Which of its lines, counted from 0, as `Transaction.postings` lists
    /// them.
    pub line: usize,
    /// Cleared, or not.
    pub cleared: bool,
}

/// What `setCleared` did with one line.
#[derive(SimpleObject, Debug, Clone)]
pub struct ClearedLine {
    #[graphql(name = "txid")]
    pub entry_identifier: TransactionIdentifier,
    pub line: usize,
    /// The line is as asked: marked or unmarked by this call, or already so.
    pub ok: bool,
    /// What the line is once the call is done. Null where there is no such
    /// line.
    pub cleared: Option<ClearedStatus>,
    /// Why not, when `ok` is false: `NO_SUCH_TRANSACTION`; `NOT_CURRENT`
    /// (an entry's older version, a deleted entry, or a reversal: read the
    /// entry again); `NO_SUCH_LINE`; `VOIDED`; `NOT_A_CLEARABLE_ACCOUNT`
    /// (the line isn't on an `Assets:` or a `Liabilities:` account);
    /// `BANK_LINE` (a bank row is on the line, which is cleared for as long
    /// as it is); `GIVEN_TWICE` (the call names the line more than once).
    /// A reconciled line (020) is never refused: marked, it stays
    /// `RECONCILED` with nothing written; unmarked, it is set back (022).
    pub code: Option<String>,
    pub message: Option<String>,
}

/// What to do with one line asked for.
enum Decided {
    /// As asked already: nothing to write.
    AsAsked(LineStatus),
    /// The line named is to be marked, or unmarked.
    Write(String, bool),
    /// The reconciled line named is to be set back (022): unmarked, and no
    /// longer reconciled. What it is then: cleared when a bank row is on it.
    SetBack(String, LineStatus),
    /// Not done: the code, why, and what the line is now if there is one.
    Refused(&'static str, String, Option<LineStatus>),
}

/// The name of each line of an entry, and what the line is.
type Lines = Vec<(Option<String>, LineStatus)>;

/// What `asked` comes to, by the books `read_model` has now. `lines` holds
/// the lines of the entries this call has named so far.
fn decide<'a>(
    read_model: &ReadModel,
    asked: &'a ClearedLineInput,
    lines: &mut HashMap<&'a str, Lines>,
) -> Decided {
    let identifier = asked.entry_identifier.0.as_str();
    let Some(indexed) = read_model.transaction(identifier) else {
        let message = "no such transaction in these books".to_owned();
        return Decided::Refused("NO_SUCH_TRANSACTION", message, None);
    };
    let entry = &indexed.transaction;
    if !read_model.counts(identifier) {
        let message = "this isn't the entry as it is now: it was changed or deleted since, \
            or this is a reversal; read the entry again"
            .to_owned();
        return Decided::Refused("NOT_CURRENT", message, None);
    }
    let Some(posting) = entry.postings.get(asked.line) else {
        let message = format!(
            "the entry has {} lines, counted from 0; there is no line {}",
            entry.postings.len(),
            asked.line
        );
        return Decided::Refused("NO_SUCH_LINE", message, None);
    };
    if is_voided(entry) {
        let message = "a voided entry has no cleared lines".to_owned();
        return Decided::Refused("VOIDED", message, Some(LineStatus::NotCleared));
    }
    // An entry's names, and what each line is, are worked out once a call,
    // however many of its lines the call names.
    let lines = lines.entry(identifier).or_insert_with(|| {
        let entry_identifier = read_model.entry_identifier(identifier);
        let names = line_names(entry_identifier, entry);
        let statuses = read_model.cleared_lines(identifier);
        names.into_iter().zip(statuses).collect()
    });
    let line = lines.get(asked.line).cloned();
    let (name, now) = line.unwrap_or((None, LineStatus::NotCleared));
    // 022: a reconciled line marked is as asked; unmarked, it is set back.
    if now == LineStatus::Reconciled {
        if asked.cleared {
            return Decided::AsAsked(now);
        }
        let banked = bank_lines(entry)
            .iter()
            .any(|line| line.place == asked.line);
        let then = if banked {
            LineStatus::Cleared
        } else {
            LineStatus::NotCleared
        };
        if let Some(name) = name {
            return Decided::SetBack(name, then);
        }
    }
    if bank_lines(entry)
        .iter()
        .any(|line| line.place == asked.line)
    {
        if asked.cleared {
            return Decided::AsAsked(LineStatus::Cleared);
        }
        let message = "a bank row is on this line, which is cleared for as long as it is; \
            take the match off, or delete the entry, to end it"
            .to_owned();
        return Decided::Refused("BANK_LINE", message, Some(LineStatus::Cleared));
    }
    if !is_clearable_account(&posting.account) {
        let message = format!(
            "only a line on an Assets: or a Liabilities: account can be marked; this one is on {}",
            posting.account
        );
        return Decided::Refused(
            "NOT_A_CLEARABLE_ACCOUNT",
            message,
            Some(LineStatus::NotCleared),
        );
    }
    let Some(name) = name else {
        let message = "the line has no amount".to_owned();
        return Decided::Refused("NO_SUCH_LINE", message, Some(LineStatus::NotCleared));
    };
    if now.is_cleared() == asked.cleared {
        return Decided::AsAsked(now);
    }
    Decided::Write(name, asked.cleared)
}

/// Who is calling, as a record's `by` says it.
pub(super) fn caller_name(context: &Context<'_>) -> Result<String> {
    match context.data::<Caller>().map(|caller| &caller.who) {
        Ok(CallerIdentifier::User(user_identifier)) => Ok(user_identifier.clone()),
        Ok(CallerIdentifier::Operator) => Ok("operator".to_owned()),
        Err(_) => {
            let message = "no authenticated caller for this request".to_owned();
            Err(refused("FORBIDDEN", message))
        }
    }
}

/// `setCleared`: each of `lines` marked or unmarked, or refused, on its own;
/// those that change written as one record, or none of them if it can't be
/// written. A call that changes nothing writes nothing.
pub(super) async fn set_cleared(
    context: &Context<'_>,
    lines: Vec<ClearedLineInput>,
) -> Result<Vec<ClearedLine>> {
    if lines.len() > MAXIMUM_LINES {
        let message = format!(
            "at most {MAXIMUM_LINES} lines a call; this one has {}",
            lines.len()
        );
        return Err(refused("INVALID_INPUT", message));
    }
    let ledger = ledger(context)?;
    let by = caller_name(context)?;
    let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();

    let permit = acquire_write_permit(ledger).await;
    let mut service = ledger.write().await;
    let mut answers = Vec::with_capacity(lines.len());
    let (mut marked, mut unmarked, mut set_back) = (Vec::new(), Vec::new(), Vec::new());
    // Each line named so far, with what it is once this call is done.
    let mut given: HashMap<(&str, usize), Option<ClearedStatus>> = HashMap::new();
    let mut entries = HashMap::new();
    for asked in &lines {
        let answer = |ok: bool, cleared: Option<ClearedStatus>| ClearedLine {
            entry_identifier: asked.entry_identifier.clone(),
            line: asked.line,
            ok,
            cleared,
            code: None,
            message: None,
        };
        let line = (asked.entry_identifier.0.as_str(), asked.line);
        if let Some(now) = given.get(&line) {
            answers.push(ClearedLine {
                code: Some("GIVEN_TWICE".to_owned()),
                message: Some("the call names this line more than once".to_owned()),
                ..answer(false, *now)
            });
            continue;
        }
        let answered = match decide(service.read_model(), asked, &mut entries) {
            Decided::AsAsked(now) => answer(true, Some(ClearedStatus::of(now))),
            Decided::Write(name, cleared) => {
                let written = if cleared { &mut marked } else { &mut unmarked };
                written.push(name);
                let now = if cleared {
                    ClearedStatus::Cleared
                } else {
                    ClearedStatus::NotCleared
                };
                answer(true, Some(now))
            }
            Decided::SetBack(name, then) => {
                unmarked.push(name.clone());
                set_back.push(name);
                answer(true, Some(ClearedStatus::of(then)))
            }
            Decided::Refused(code, message, now) => ClearedLine {
                code: Some(code.to_owned()),
                message: Some(message),
                ..answer(false, now.map(ClearedStatus::of))
            },
        };
        given.insert(line, answered.cleared);
        answers.push(answered);
    }
    if marked.is_empty() && unmarked.is_empty() {
        return Ok(answers);
    }

    let date = chrono::Utc::now().date_naive();
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut fields = Metadata::new();
    fields.insert("by".to_owned(), by);
    fields.insert(MARKED_AT.to_owned(), at);
    fields.insert(
        ledger::access_record::ACCESS_RECORD_NONCE.to_owned(),
        crate::access_list::new_record_nonce(),
    );
    // T77 / L-71: see `append_transaction`. Sized as it will be written,
    // with the longest order a record can have.
    let (description, mut sized) = ledger::cleared_record::body(&marked, &unmarked, &set_back);
    sized.extend(fields.clone());
    sized.insert(
        ledger::cleared_record::MARK_ORDER.to_owned(),
        u64::MAX.to_string(),
    );
    refuse_if_local_write_cannot_fit(
        &service,
        LocalWrite::Event {
            date,
            event_type: ledger::cleared_record::CLEARED_EVENT_TYPE,
            description: &description,
            fields: &sized,
        },
        None,
        signer.as_deref(),
    )
    .map_err(service_error_to_graphql)?;
    let content_identifier = service
        .record_cleared_event_staged(
            date,
            &marked,
            &unmarked,
            &set_back,
            fields,
            |identifier, parents, lamport| {
                signer.as_ref().and_then(|provider| {
                    provider.sign(&SignableMessage {
                        content_identifier: identifier,
                        is_transaction: false,
                        parents,
                        lamport,
                    })
                })
            },
        )
        .map_err(service_error_to_graphql)?;
    // M-39: see `append_transaction`.
    let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
        .await
        .map_err(service_error_to_graphql)?;
    let written = service.get_directive(&content_identifier).cloned();
    drop(service);
    commit_pending(ledger, pending, permit)
        .await
        .map_err(service_error_to_graphql)?;
    tracing::info!(
        marked = marked.len(),
        unmarked = unmarked.len(),
        set_back = set_back.len(),
        "lines marked as cleared, or the mark taken off"
    );
    // L-18: gossip after the lock is dropped, as every mutation does.
    gossip_after_unlock(context, written).await;
    Ok(answers)
}
