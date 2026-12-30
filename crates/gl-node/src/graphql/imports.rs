//! Importing a file's transactions through a review list
//! (`docs/build-log/017-imports`, unit 2).
//!
//! A file is sent in parts, read and judged whole, and staged: nothing is in
//! the books yet. A person approves some or all of its entries, which are
//! then written as one batch (016), or drops them. Where an entry stands is
//! read from the books each time: approved while the entry it wrote is in
//! them, waiting again once an undo of its approval deletes it, and approved
//! again by a restore of it (025). One a person deleted, or one the books
//! had or have deleted, is skipped: an import never writes back what a
//! person took out.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use async_graphql::{ComplexObject, Context, Enum, ErrorExtensions, Result, SimpleObject};
use ledger::model::Directive;
use ledger::read_model::ReadModel;
use ledger::service::{
    account_to_open, correction_key_of, entry_to_enter, keep_what_an_import_brings, ChangeWriter,
    ImportedAccounts, ImportedEntry, LedgerService, ServiceError,
};
use security::signing::{SignableMessage, SignatureProvider};
use sha2::{Digest, Sha256};

use super::batches::{said, RefusedChange};
use super::broadcast::TransactionBroadcast;
use super::mutation::{
    entered_by, entry_from, gossip_after_unlock, now_in_utc, service_error_to_graphql,
};
use super::query::{
    clamp_journal_limit, clamp_journal_offset, posting_to_graphql, shown_metadata,
    transaction_to_graphql,
};
use super::scalars::{DateScalar, TransactionIdentifier};
use super::types::{name_of, MetadataEntry, Posting, Transaction};
use super::SharedLedger;
use crate::import_store::{
    Begun, ImportError, ImportStore, StagedEntry, StagedFile, StagedOpen, MAXIMUM_ENTRIES,
};
use crate::ledger_commit::{
    acquire_write_permit, commit_pending, prepare_or_recover, room_for_changes,
};

/// The most entries one `approveImport` writes.
const MAXIMUM_APPROVED: usize = 2_000;

/// The most refusals one `finishImport` lists.
const MAXIMUM_REFUSALS: usize = 100;

/// The most accounts not open one `finishImport` lists: what `openAccounts`
/// takes.
const MAXIMUM_NOT_OPEN: usize = 500;

/// What `leftOut` calls the links of a bank, a feed's or a statement's,
/// left off a file's entries.
const BANK_LINKS_LEFT_OUT: &str = "bank-link";

/// A Beancount file, which the node reads: its parts are text.
const BEAN: &str = "bean";

/// The kinds of file an import takes: a Beancount file, and QuickBooks'
/// *Journal* and *Transaction List* exports, which the web app reads and
/// sends as entries.
const SOURCES: [&str; 3] = [BEAN, "quickbooks-journal", "quickbooks-transactions"];

/// The most entries one part of an import holds.
const MAXIMUM_ENTRIES_A_PART: usize = 5_000;

/// Where an entry of an import stands.
#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum StagedState {
    /// Not in the books: never approved, or what was written for it has been
    /// deleted since by an undo of its approval. Approving it again then
    /// restores that entry (025).
    Waiting,
    /// In the books: `txid` is the entry it wrote, as it is now.
    Approved,
    /// The books had it already: `txid` is that entry, as it is now, or the
    /// version deleted when it has been deleted since (025). An import never
    /// writes back what a person deleted, the entry it wrote included:
    /// restore it from the deleted entries to have it back.
    Skipped,
}

/// Where one entry stands, and the entry in the books it stands by; none for
/// an entry dropped from the list.
type Standing = Option<(StagedState, Option<String>)>;

/// A transaction as a file has it: not in the books, so with no txid.
#[derive(SimpleObject, Debug, Clone)]
pub struct StagedTransaction {
    pub date: DateScalar,
    pub flag: String,
    pub payee: Option<String>,
    pub narration: Option<String>,
    pub tags: Vec<String>,
    pub links: Vec<String>,
    pub postings: Vec<Posting>,
    pub metadata: Vec<MetadataEntry>,
}

/// One entry of an import.
#[derive(SimpleObject, Debug, Clone)]
#[graphql(name = "StagedEntry")]
pub struct ShownEntry {
    /// Its place in the import, from 0: what `approveImport` and
    /// `discardImport` take.
    pub place: i32,
    /// The line it starts on in the file sent, from 1; null for an entry
    /// the app read (017 unit 3).
    pub line: Option<i32>,
    pub state: StagedState,
    /// `APPROVED`: the entry it wrote, as it is now. `SKIPPED`: the entry
    /// the books had. Null while it waits.
    #[graphql(name = "txid")]
    pub transaction_identifier: Option<TransactionIdentifier>,
    pub entry: StagedTransaction,
}

/// A page of an import's entries.
#[derive(SimpleObject, Debug, Clone)]
pub struct StagedEntryPage {
    /// Entries in that state, before `limit` and `offset`.
    pub total: i32,
    pub entries: Vec<ShownEntry>,
}

/// How many directives of a kind an import left out.
#[derive(SimpleObject, Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// The directive's word: `balance`, `price`, `note`, `close`, `option`, …;
    /// or `bank-link`: a bank's link left off an entry, a feed's
    /// (`plaid-…`) or a statement's (`bankfile-…`).
    pub kind: String,
    pub count: i32,
}

/// A file waiting to be approved (017): kept beside the books on the server
/// it was sent to. It is not in the books, and other servers don't have it.
#[derive(SimpleObject, Debug, Clone)]
#[graphql(complex)]
pub struct StagedImport {
    #[graphql(name = "id")]
    pub identifier: String,
    /// The file's name, as `beginImport` was told.
    pub name: String,
    /// The kind of file: `bean`, `quickbooks-journal` or
    /// `quickbooks-transactions`.
    pub source: String,
    /// The user id of who sent it; null: a node's operator key.
    pub by: Option<String>,
    /// When it was begun, in UTC.
    pub at: String,
    /// Entries not in the books, to approve or drop.
    pub waiting: i32,
    /// Entries in the books, written by an approval of this import.
    pub approved: i32,
    /// Entries the books had already: the same date, payee, narration and
    /// lines, as `changeTransactions`' `add` judges it.
    pub skipped: i32,
    /// What the file had that an import doesn't take, by kind.
    pub left_out: Vec<LeftOut>,
    /// The accounts the file opens that the books don't have, each on the
    /// earliest date the file opens it: opened by the first approval that
    /// writes an entry.
    pub accounts: Vec<String>,
    /// The batches its approvals made, the latest first: each is undone
    /// with `undoBatch`, and its entries then wait again.
    pub batches: Vec<String>,
    /// The file as staged, and where each entry stands.
    #[graphql(skip)]
    staged: Arc<StagedFile>,
    #[graphql(skip)]
    states: Arc<Vec<Standing>>,
    #[graphql(skip)]
    store: ImportStore,
}

#[ComplexObject]
impl StagedImport {
    /// The name of the person in `by`, as `Transaction.enteredByName`.
    async fn by_name(&self, context: &Context<'_>) -> Option<String> {
        name_of(context, self.by.as_ref()?).await
    }

    /// Its entries in `state`, in the file's order: at most 100 a page.
    async fn entries(
        &self,
        state: StagedState,
        #[graphql(default = 100)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> Result<StagedEntryPage> {
        let in_state = self
            .states
            .iter()
            .enumerate()
            .filter_map(|(place, standing)| {
                let (standing, written) = standing.as_ref()?;
                (*standing == state).then_some((place, written))
            });
        let in_state: Vec<(usize, &Option<String>)> = in_state.collect();
        let page = in_state
            .iter()
            .skip(clamp_journal_offset(offset))
            .take(clamp_journal_limit(limit).min(100));
        let page: Vec<&(usize, &Option<String>)> = page.collect();
        let staged: Vec<&StagedEntry> = page
            .iter()
            .map(|(place, _)| &self.staged.entries[*place])
            .collect();
        let texts = self
            .store
            .texts(&self.identifier, &staged)
            .map_err(failed)?;
        let entries = page.iter().zip(staged).zip(texts);
        let entries = entries.map(|(((place, written), staged), text)| {
            let entry = read(&text).ok_or_else(unreadable)?;
            Ok(ShownEntry {
                place: i32::try_from(*place).unwrap_or(i32::MAX),
                line: staged.line.and_then(|line| i32::try_from(line).ok()),
                state,
                transaction_identifier: (*written).clone().map(TransactionIdentifier),
                entry: StagedTransaction {
                    date: DateScalar(entry.date),
                    flag: match entry.flag {
                        ledger::model::Flag::Complete => "*".to_owned(),
                        ledger::model::Flag::Incomplete => "!".to_owned(),
                    },
                    payee: entry.payee.clone(),
                    narration: entry.narration.clone(),
                    tags: entry.tags.clone(),
                    links: entry.links.clone(),
                    postings: entry.postings.iter().map(posting_to_graphql).collect(),
                    metadata: shown_metadata(&entry.metadata),
                },
            })
        });
        Ok(StagedEntryPage {
            total: i32::try_from(in_state.len()).unwrap_or(i32::MAX),
            entries: entries.collect::<Result<_>>()?,
        })
    }
}

/// A line of a file an import can't take.
#[derive(SimpleObject, Debug, Clone, PartialEq, Eq)]
pub struct RefusedLine {
    /// The entry's place among the file's entries, from 0; null for a line
    /// that couldn't be read, and for an account.
    pub place: Option<i32>,
    /// Its line in the whole file, from 1; null for an account, and for the
    /// file as a whole.
    pub line: Option<i32>,
    /// `PARSE_ERROR` for a line that can't be read; `INVALID_INPUT` for a
    /// record of a correction, which only a node's own file has, and for a
    /// file with too many entries; else as `appendTransaction` or
    /// `openAccount` would refuse it: `ACCOUNT_NOT_OPEN`,
    /// `UNBALANCED_TRANSACTION`, `INVALID_CURRENCY`, `PERIOD_CLOSED` (023,
    /// with `closingDate`), …
    pub code: String,
    pub message: String,
    /// With `PERIOD_CLOSED`, the date the books are closed through.
    pub closing_date: Option<DateScalar>,
}

/// What a `finishImport` did.
#[derive(SimpleObject, Debug, Clone)]
pub struct ImportOutcome {
    /// The import, staged. Null with any refusal: nothing is staged then.
    pub import: Option<StagedImport>,
    /// The first 100 refusals, in the file's order.
    pub refused: Vec<RefusedLine>,
    /// How many refusals there are in all.
    pub refused_total: i32,
    /// True: this import was finished before, or this very file was and its
    /// import still has entries waiting; `import` is that one, and nothing
    /// new was staged.
    pub already_existed: bool,
    /// With a refusal of the file's entries, `ACCOUNT_NOT_OPEN` or another:
    /// every account they are on before it is open, over the whole file,
    /// each once, by name; the first 500. Open each earlier
    /// (`openAccountEarlier`, or `openAccount` on `firstDate` for one the
    /// books lack) and send the file again. Empty when every account is
    /// open in time, and with a file that couldn't be read.
    pub not_open: Vec<AccountNotOpen>,
    /// How many such accounts there are in all.
    pub not_open_total: i32,
}

/// An account a file's entries are on before it is open, as the import
/// would have it: with the books' accounts and the file's own `open`s.
#[derive(SimpleObject, Debug, Clone, PartialEq, Eq)]
#[graphql(name = "ImportAccountNotOpen")]
pub struct AccountNotOpen {
    pub account: String,
    /// The books' first `open` of it, later than `firstDate`; null: the
    /// books don't have the account, and the file doesn't open it by
    /// `firstDate`.
    pub opened_on: Option<DateScalar>,
    /// The date of the file's first entry on it.
    pub first_date: DateScalar,
}

/// What an `approveImport` did.
#[derive(SimpleObject, Debug, Clone)]
pub struct ImportApproval {
    /// The id of the batch the approval made, for `undoBatch` and
    /// `transactionBatch`; null if a refusal stopped it, or if the books had
    /// every entry already.
    #[graphql(name = "batchId")]
    pub batch_identifier: Option<String>,
    /// How many entries it wrote to the books, or restored (025: one this
    /// import wrote, deleted by an undo of its approval).
    pub entered: i32,
    /// With any, nothing was written. `place` is the entry's place in the
    /// import; null for what the entries come to together.
    pub refused: Vec<RefusedChange>,
    /// The import after it, with how many still wait.
    pub import: StagedImport,
}

/// A store's failure as the API says it.
fn failed(error: ImportError) -> async_graphql::Error {
    let (code, message) = match error {
        ImportError::NoSuchImport => ("NO_SUCH_IMPORT", "No such import".to_owned()),
        ImportError::Refused(why) => ("INVALID_INPUT", why),
        ImportError::Io(io_error) => {
            tracing::error!(%io_error, "I/O error in the import store");
            ("INTERNAL", "internal storage error".to_owned())
        }
    };
    async_graphql::Error::new(message).extend_with(|_, extension| extension.set("code", code))
}

fn ledger_of<'a>(context: &'a Context<'_>) -> Result<&'a SharedLedger> {
    context.data::<SharedLedger>().map_err(|_| {
        async_graphql::Error::new("Ledger service not initialized")
            .extend_with(|_, extension| extension.set("code", "INTERNAL"))
    })
}

async fn store_of(context: &Context<'_>) -> Result<ImportStore> {
    let service = ledger_of(context)?.read().await;
    Ok(ImportStore::beside(service.file_path()))
}

/// An import's entry that can't be read back, as the API says it.
fn unreadable() -> async_graphql::Error {
    let error = std::io::Error::other("an import's entry can't be read back");
    failed(ImportError::Io(error))
}

/// Each account of `first_dates`, the file's first date on it, that isn't
/// open by then: in the books, or failing them by `opens`, the file's own.
fn accounts_not_open(
    service: &LedgerService,
    first_dates: &BTreeMap<String, chrono::NaiveDate>,
    opens: &[ledger::model::Open],
) -> Vec<AccountNotOpen> {
    let accounts = service.accounts();
    let opens: HashMap<&str, chrono::NaiveDate> = opens
        .iter()
        .map(|open| (open.account.as_str(), open.date))
        .collect();
    let not_open = first_dates.iter().filter_map(|(account, first)| {
        let books = accounts.first_opening(account).map(|opening| opening.0);
        let from = books.or_else(|| opens.get(account.as_str()).copied());
        from.is_none_or(|from| from > *first)
            .then(|| AccountNotOpen {
                account: account.clone(),
                opened_on: books.map(DateScalar),
                first_date: DateScalar(*first),
            })
    });
    not_open.collect()
}

/// An entry of a file to enter, as an import's batch takes a new one.
fn new_entry<'a>(
    (input, own): (
        ledger::service::TransactionInput,
        ledger::service::EntryMetadata,
    ),
) -> ImportedEntry<'a> {
    ImportedEntry::New { input, own }
}

/// The one transaction `text` is, as the node wrote it into an import.
fn read(text: &str) -> Option<ledger::model::Transaction> {
    match ledger::parse::parse_file(text).ok()?.pop()? {
        Directive::Transaction(entry) => Some(entry),
        _ => None,
    }
}

/// Where each entry of `staged` stands, by the books: none for one dropped.
///
/// 025: the entry an approval wrote, deleted since, waits again only when an
/// undo of one of the import's batches deleted it; deleted by a person, it
/// is skipped, as one the books had and have deleted since is: by the
/// version deleted.
fn states(read_model: &ReadModel, staged: &StagedFile) -> Vec<Standing> {
    let now = |held: &Option<String>| {
        let held = held.as_ref()?;
        read_model.current_version(held).map(str::to_owned)
    };
    let deleted = |held: &Option<String>| read_model.deleted_entry(held.as_deref()?);
    let by_its_undo = |deleted: &ledger::read_model::DeletedEntry<'_>| {
        let undoes = deleted.change.undoes;
        undoes.is_some_and(|batch| staged.batches.iter().any(|own| own == batch))
    };
    let version = |deleted: ledger::read_model::DeletedEntry<'_>| {
        Some(deleted.version.transaction_identifier.clone())
    };
    let standing = staged.entries.iter().map(|entry| {
        if entry.discarded {
            return None;
        }
        Some(if let Some(written) = now(&entry.written) {
            (StagedState::Approved, Some(written))
        } else if let Some(gone) = deleted(&entry.written) {
            if by_its_undo(&gone) {
                (StagedState::Waiting, None)
            } else {
                (StagedState::Skipped, version(gone))
            }
        } else if let Some(have) = now(&entry.have) {
            (StagedState::Skipped, Some(have))
        } else if let Some(gone) = deleted(&entry.have) {
            (StagedState::Skipped, version(gone))
        } else {
            (StagedState::Waiting, None)
        })
    });
    standing.collect()
}

/// The deleted version of the entry `staged`'s approval wrote, when it waits
/// again because an undo deleted it (025): approved again by restoring it.
fn to_restore(read_model: &ReadModel, staged: &StagedEntry) -> Option<String> {
    let written = staged.written.as_deref()?;
    let deleted = read_model.deleted_entry(written)?;
    Some(deleted.version.transaction_identifier.clone())
}

/// Of `places`, chosen while the books were only read, and `to_enter`, one
/// for each, those that still wait now the books are held for writing
/// (025). The entries this import wrote are its own, never judged as what
/// the books had, so one chosen that no longer waits (restored by hand
/// meanwhile, say) is left out here rather than written again.
pub(super) fn still_waiting<T>(
    read_model: &ReadModel,
    staged: &StagedFile,
    places: &[usize],
    to_enter: Vec<T>,
) -> (Vec<usize>, Vec<T>) {
    let now = states(read_model, staged);
    let waits = |place: &usize| {
        let standing = now.get(*place).and_then(Option::as_ref);
        standing.is_some_and(|(state, _)| *state == StagedState::Waiting)
    };
    let still: Vec<bool> = places.iter().map(waits).collect();
    let places = places.iter().zip(&still);
    let places = places.filter_map(|(place, still)| still.then_some(*place));
    let to_enter = to_enter.into_iter().zip(&still);
    let to_enter = to_enter.filter_map(|(new, still)| still.then_some(new));
    (places.collect(), to_enter.collect())
}

/// `staged` as the API shows it, read against the books.
fn view(service: &LedgerService, store: &ImportStore, staged: StagedFile) -> StagedImport {
    let states = states(service.read_model(), &staged);
    let count = |state: StagedState| {
        let standing = states.iter().flatten();
        let standing = standing.filter(|(standing, _)| *standing == state);
        i32::try_from(standing.count()).unwrap_or(i32::MAX)
    };
    let opens = staged.opens.iter();
    let accounts = service.accounts();
    let new = opens.filter(|open| accounts.first_opening(&open.account).is_none());
    StagedImport {
        identifier: staged.identifier.clone(),
        name: staged.name.clone(),
        source: staged.source.clone(),
        by: staged.by.clone(),
        at: staged.at.clone(),
        waiting: count(StagedState::Waiting),
        approved: count(StagedState::Approved),
        skipped: count(StagedState::Skipped),
        left_out: staged
            .left_out
            .iter()
            .map(|(kind, count)| LeftOut {
                kind: kind.clone(),
                count: i32::try_from(*count).unwrap_or(i32::MAX),
            })
            .collect(),
        accounts: new.map(|open| open.account.clone()).collect(),
        batches: staged.batches.clone(),
        states: Arc::new(states),
        staged: Arc::new(staged),
        store: store.clone(),
    }
}

/// `beginImport`.
pub(super) async fn begin_import(
    context: &Context<'_>,
    name: String,
    source: String,
) -> Result<String> {
    if !SOURCES.contains(&source.as_str()) || name.chars().count() > 200 {
        return Err(service_error_to_graphql(ServiceError::InvalidInput {
            message: format!(
                "an import's source is one of {SOURCES:?}, and its name at most 200 characters"
            ),
        }));
    }
    let store = store_of(context).await?;
    let identifier = crate::access_list::new_record_nonce();
    let begun = Begun {
        name,
        source,
        by: entered_by(context),
        at: now_in_utc(),
    };
    store.begin(&identifier, &begun).map_err(failed)?;
    Ok(identifier)
}

/// `entries`, a part of an import the app read, as the text kept of it: each
/// as the node writes an entry, one after another. An entry that a client
/// may not send, or that doesn't read back as itself, refuses them all,
/// saying which it is (`place`, beside the code).
fn kept_of(entries: Vec<super::inputs::TransactionInput>) -> Result<String> {
    if entries.len() > MAXIMUM_ENTRIES_A_PART {
        return Err(service_error_to_graphql(ServiceError::InvalidInput {
            message: format!(
                "a part is at most {MAXIMUM_ENTRIES_A_PART} entries; this one has {}",
                entries.len()
            ),
        }));
    }
    let mut kept = String::new();
    for (place, entry) in entries.into_iter().enumerate() {
        let written = entry_from(entry).and_then(|(input, own)| {
            ledger::service::entry_as_text(input, own).map_err(service_error_to_graphql)
        });
        let written = written.map_err(|mut error| {
            error.message = format!("entry {place} of the part: {}", error.message);
            let place = i32::try_from(place).unwrap_or(i32::MAX);
            error.extend_with(|_, extension| extension.set("place", place))
        })?;
        kept.push_str(&written);
        kept.push('\n');
    }
    Ok(kept)
}

/// `addToImport`.
pub(super) async fn add_to_import(
    context: &Context<'_>,
    identifier: &str,
    part: i32,
    text: Option<String>,
    entries: Option<Vec<super::inputs::TransactionInput>>,
) -> Result<bool> {
    let store = store_of(context).await?;
    let part = u32::try_from(part).map_err(|_| {
        service_error_to_graphql(ServiceError::InvalidInput {
            message: "a part's number is not below 0".to_owned(),
        })
    })?;
    let begun = store.begun(identifier).map_err(failed)?;
    let wrong = |message: &str| {
        let message = message.to_owned();
        service_error_to_graphql(ServiceError::InvalidInput { message })
    };
    let kept = match (begun.source == BEAN, text, entries) {
        (true, Some(text), None) => text,
        (true, ..) => return Err(wrong("a part of a `bean` import is `text`, and only that")),
        (false, None, Some(entries)) => kept_of(entries)?,
        (false, ..) => return Err(wrong("a part of this import is `entries`, and only that")),
    };
    store
        .add_part(identifier, part, kept.as_bytes())
        .map_err(failed)?;
    Ok(true)
}

/// `finishImport`.
pub(super) async fn finish_import(
    context: &Context<'_>,
    identifier: &str,
) -> Result<ImportOutcome> {
    let ledger = ledger_of(context)?;
    let store = store_of(context).await?;
    let _changing = store.changing().await;
    // Finished already, and the answer lost on its way: the import it made.
    if let Ok(staged) = store.load(identifier) {
        let service = ledger.read().await;
        return Ok(ImportOutcome {
            import: Some(view(&service, &store, staged)),
            refused: Vec::new(),
            refused_total: 0,
            already_existed: true,
            not_open: Vec::new(),
            not_open_total: 0,
        });
    }
    let (begun, bytes) = store.joined(identifier).map_err(failed)?;
    let digest = hex::encode(Sha256::digest(&bytes));
    let refused_whole = |line: Option<i32>, code: &str, message: String| ImportOutcome {
        import: None,
        refused: vec![RefusedLine {
            place: None,
            line,
            code: code.to_owned(),
            message,
            closing_date: None,
        }],
        refused_total: 1,
        already_existed: false,
        not_open: Vec::new(),
        not_open_total: 0,
    };
    // The same file again, while its import still has entries waiting.
    {
        let service = ledger.read().await;
        let same = store
            .list()
            .into_iter()
            .filter(|staged| staged.digest == digest && staged.source == begun.source);
        let mut same = same.map(|staged| view(&service, &store, staged));
        if let Some(waiting) = same.find(|staged| staged.waiting > 0) {
            store.drop_begun(identifier);
            return Ok(ImportOutcome {
                import: Some(waiting),
                refused: Vec::new(),
                refused_total: 0,
                already_existed: true,
                not_open: Vec::new(),
                not_open_total: 0,
            });
        }
    }
    store.has_room().map_err(failed)?;
    let Ok(text) = String::from_utf8(bytes) else {
        store.drop_begun(identifier);
        return Ok(refused_whole(
            None,
            "PARSE_ERROR",
            "The file is not UTF-8 text".to_owned(),
        ));
    };
    let file = ledger::import::read_bean(&text, MAXIMUM_REFUSALS, MAXIMUM_ENTRIES);
    if file.too_many {
        store.drop_begun(identifier);
        let message = format!("an import is at most {MAXIMUM_ENTRIES} entries");
        return Ok(refused_whole(None, "INVALID_INPUT", message));
    }
    if file.error_total > 0 {
        store.drop_begun(identifier);
        // A line of the kept text means nothing to an app that sent entries.
        let with_lines = begun.source == BEAN;
        let refused = file.errors.into_iter().map(|error| RefusedLine {
            place: None,
            line: i32::try_from(error.line).ok().filter(|_| with_lines),
            code: "PARSE_ERROR".to_owned(),
            message: error.message,
            closing_date: None,
        });
        return Ok(ImportOutcome {
            import: None,
            refused: refused.collect(),
            refused_total: i32::try_from(file.error_total).unwrap_or(i32::MAX),
            already_existed: false,
            not_open: Vec::new(),
            not_open_total: 0,
        });
    }
    // What is kept of each entry: its own, as the node writes it.
    let mut kept = String::new();
    let mut entries = Vec::with_capacity(file.entries.len());
    let mut to_enter = Vec::with_capacity(file.entries.len());
    let mut unfit = Vec::new();
    let mut unfit_total: usize = 0;
    // The file's first date on each account, and how many links of a bank
    // feed were left off its entries.
    let mut first_dates: BTreeMap<String, chrono::NaiveDate> = BTreeMap::new();
    let mut links_left_off = 0;
    let mut refuse = |place: usize, line: Option<usize>, code: &str, message: String| {
        unfit_total += 1;
        if unfit.len() < MAXIMUM_REFUSALS {
            unfit.push(RefusedLine {
                place: i32::try_from(place).ok(),
                line: line.and_then(|line| i32::try_from(line).ok()),
                code: code.to_owned(),
                message,
                closing_date: None,
            });
        }
    };
    for (place, (line, mut entry)) in file.entries.into_iter().enumerate() {
        // Entries the app read came from no line of a file.
        let line = (begun.source == BEAN).then_some(line);
        // A node's own file has every old version and reversal as entries:
        // entered as plain ones, they would be counted twice.
        if let Some(key) = correction_key_of(&entry) {
            let message = format!(
                "This entry has the key '{key}', which only a node writes, on a correction: \
                 the file is a node's own. Send the books' clean download instead"
            );
            refuse(place, line, "INVALID_INPUT", message);
            continue;
        }
        links_left_off += keep_what_an_import_brings(&mut entry);
        // A line written without its amount is kept with the one it comes
        // to, as the books would hold it.
        if let Ok((sums, 1)) = ledger::weights::sum_weights(&entry.postings) {
            if let Ok(amount) = ledger::weights::resolve_elided(&sums) {
                let mut lines = entry.postings.iter_mut();
                if let Some(line) = lines.find(|line| line.amount.is_none()) {
                    line.amount = Some(amount);
                }
            }
        }
        let written =
            ledger::serialize::economic_canonical_serialize(&Directive::Transaction(entry.clone()));
        // What is judged is what an approval will read back.
        let Some(entry) = read(&written) else {
            let message = "This entry can't be kept as the node writes entries".to_owned();
            refuse(place, line, "PARSE_ERROR", message);
            continue;
        };
        entries.push(StagedEntry {
            line,
            date: entry.date,
            offset: kept.len() as u64,
            length: u32::try_from(written.len()).unwrap_or(u32::MAX),
            have: None,
            written: None,
            discarded: false,
        });
        kept.push_str(&written);
        kept.push('\n');
        for line in &entry.postings {
            let first = first_dates
                .entry(line.account.clone())
                .or_insert(entry.date);
            *first = entry.date.min(*first);
        }
        to_enter.push(entry_to_enter(entry));
    }
    if unfit_total > 0 {
        store.drop_begun(identifier);
        return Ok(ImportOutcome {
            import: None,
            refused: unfit,
            refused_total: i32::try_from(unfit_total).unwrap_or(i32::MAX),
            already_existed: false,
            not_open: Vec::new(),
            not_open_total: 0,
        });
    }
    let lines: Vec<Option<usize>> = entries.iter().map(|entry| entry.line).collect();
    let opens: Vec<ledger::model::Open> = file.opens.into_iter().map(|(_, open)| open).collect();
    // Judged as an approval of all of it would be, with nothing staged.
    let batch = crate::access_list::new_record_nonce();
    let by = entered_by(context);
    let (judged, not_open) = {
        let mut service = ledger.write().await;
        let writer = ChangeWriter {
            entered_by: by.as_deref(),
            corrected_at: &begun.at,
            fits: &mut |_| Ok(()),
            sign: &|_, _, _| None,
            batch: Some(&batch),
            undoes: None,
        };
        let accounts = ImportedAccounts {
            accounts: opens.iter().cloned().map(account_to_open).collect(),
            sign: &|_, _, _| None,
        };
        let to_enter = to_enter.into_iter().map(new_entry).collect();
        // A new import has no place that stands for an entry yet.
        let claimed = HashSet::new();
        let judged = service.import_staged(accounts, to_enter, &claimed, writer, false);
        (judged, accounts_not_open(&service, &first_dates, &opens))
    };
    let judged = judged.map_err(service_error_to_graphql)?;
    if !judged.refused.is_empty() {
        store.drop_begun(identifier);
        let not_open_total = i32::try_from(not_open.len()).unwrap_or(i32::MAX);
        let total = judged.refused.len();
        let refused = judged.refused.into_iter().take(MAXIMUM_REFUSALS);
        let refused = refused.map(|refusal| RefusedLine {
            place: refusal.place.and_then(|place| i32::try_from(place).ok()),
            line: refusal
                .place
                .and_then(|place| lines.get(place).copied().flatten())
                .and_then(|line| i32::try_from(line).ok()),
            code: refusal.error.error_code().to_owned(),
            message: refusal.error.to_string(),
            closing_date: super::closing::closing_date_of(Some(&refusal.error)),
        });
        return Ok(ImportOutcome {
            import: None,
            refused: refused.collect(),
            refused_total: i32::try_from(total).unwrap_or(i32::MAX),
            already_existed: false,
            not_open: not_open.into_iter().take(MAXIMUM_NOT_OPEN).collect(),
            not_open_total,
        });
    }
    let mut left_out = file.left_out;
    if links_left_off > 0 {
        *left_out.entry(BANK_LINKS_LEFT_OUT.to_owned()).or_default() += links_left_off;
    }
    for (place, have) in judged.have {
        entries[place].have = Some(have);
    }
    let staged = StagedFile {
        identifier: identifier.to_owned(),
        name: begun.name,
        source: begun.source,
        by: begun.by,
        at: begun.at,
        digest,
        left_out,
        opens: opens
            .into_iter()
            .map(|open| StagedOpen {
                account: open.account,
                date: open.date,
                currencies: open.currencies,
                fields: open
                    .metadata
                    .into_iter()
                    .filter(|(key, _)| !ledger::access_record::is_node_key(key))
                    .collect(),
            })
            .collect(),
        batches: Vec::new(),
        entries,
    };
    store.stage(&staged, &kept).map_err(failed)?;
    store.drop_begun(identifier);
    let service = ledger.read().await;
    Ok(ImportOutcome {
        import: Some(view(&service, &store, staged)),
        refused: Vec::new(),
        refused_total: 0,
        already_existed: false,
        not_open: Vec::new(),
        not_open_total: 0,
    })
}

/// `stagedImports`.
pub(super) async fn staged_imports(context: &Context<'_>) -> Result<Vec<StagedImport>> {
    let store = store_of(context).await?;
    let staged = store.list();
    let service = ledger_of(context)?.read().await;
    let staged = staged.into_iter();
    Ok(staged
        .map(|staged| view(&service, &store, staged))
        .collect())
}

/// `stagedImport`.
pub(super) async fn staged_import(
    context: &Context<'_>,
    identifier: &str,
) -> Result<Option<StagedImport>> {
    let store = store_of(context).await?;
    let Ok(staged) = store.load(identifier) else {
        return Ok(None);
    };
    let service = ledger_of(context)?.read().await;
    Ok(Some(view(&service, &store, staged)))
}

/// The places `sent` names, or with none the first of those waiting by date
/// and then by place; or why not.
fn chosen(
    states: &[Standing],
    staged: &StagedFile,
    sent: Option<Vec<i32>>,
) -> std::result::Result<Vec<usize>, String> {
    let waits = |place: usize| {
        let standing = states.get(place).and_then(Option::as_ref);
        standing.is_some_and(|(standing, _)| *standing == StagedState::Waiting)
    };
    let Some(sent) = sent else {
        let mut waiting: Vec<usize> = (0..states.len()).filter(|place| waits(*place)).collect();
        waiting.sort_by_key(|place| (staged.entries[*place].date, *place));
        waiting.truncate(MAXIMUM_APPROVED);
        return Ok(waiting);
    };
    if sent.len() > MAXIMUM_APPROVED {
        return Err(format!("at most {MAXIMUM_APPROVED} entries a call"));
    }
    let mut places = Vec::with_capacity(sent.len());
    for place in sent {
        let place = usize::try_from(place).ok().filter(|place| waits(*place));
        let Some(place) = place.filter(|place| !places.contains(place)) else {
            return Err("each place names an entry of the import that waits, once".to_owned());
        };
        places.push(place);
    }
    Ok(places)
}

/// `PERIOD_CLOSED` (023) when anything of `staged` still to be written, an
/// entry waiting or an account the books haven't opened, is dated on or
/// before the closing date: with `closingDate`, how many (`entries`) and
/// the latest such date (`latestDate`).
fn refuse_if_any_is_closed(
    service: &ledger::service::LedgerService,
    staged: &StagedFile,
) -> Result<()> {
    let read_model = service.read_model();
    let Some(closing_date) = read_model.closing_date() else {
        return Ok(());
    };
    let standing = states(read_model, staged);
    let waiting = staged.entries.iter().zip(&standing);
    let waiting = waiting.filter(|(_, standing)| {
        standing
            .as_ref()
            .is_some_and(|(state, _)| *state == StagedState::Waiting)
    });
    let entries = waiting.map(|(entry, _)| entry.date);
    let unopened = staged.opens.iter();
    let unopened =
        unopened.filter(|open| service.accounts().first_opening(&open.account).is_none());
    let dates = entries.chain(unopened.map(|open| open.date));
    let closed: Vec<chrono::NaiveDate> = dates.filter(|date| *date <= closing_date).collect();
    let Some(latest) = closed.iter().max().copied() else {
        return Ok(());
    };
    let count = closed.len();
    let message = format!(
        "the books are closed through {closing_date}, and {count} of this import's entries and accounts waiting are dated on or before it, the latest {latest}: nothing was approved"
    );
    Err(
        async_graphql::Error::new(message).extend_with(|_, extension| {
            extension.set("code", "PERIOD_CLOSED");
            extension.set("closingDate", closing_date.to_string());
            extension.set("entries", i32::try_from(count).unwrap_or(i32::MAX));
            extension.set("latestDate", latest.to_string());
        }),
    )
}

/// `approveImport`.
pub(super) async fn approve_import(
    context: &Context<'_>,
    identifier: &str,
    entries: Option<Vec<i32>>,
) -> Result<ImportApproval> {
    let ledger = ledger_of(context)?;
    let store = store_of(context).await?;
    let _changing = store.changing().await;
    let mut staged = store.load(identifier).map_err(failed)?;
    let places = {
        let service = ledger.read().await;
        let states = states(service.read_model(), &staged);
        chosen(&states, &staged, entries)
    };
    let places = places
        .map_err(|message| service_error_to_graphql(ServiceError::InvalidInput { message }))?;
    let chosen_entries: Vec<&StagedEntry> =
        places.iter().map(|place| &staged.entries[*place]).collect();
    let texts = store.texts(identifier, &chosen_entries).map_err(failed)?;
    let mut to_enter = Vec::with_capacity(texts.len());
    for text in &texts {
        let entry = read(text).ok_or_else(unreadable)?;
        to_enter.push(entry_to_enter(entry));
    }
    let opens = staged.opens.iter().cloned().map(|open| {
        account_to_open(ledger::model::Open {
            date: open.date,
            account: open.account,
            currencies: open.currencies,
            metadata: open.fields,
        })
    });
    let opens: Vec<ledger::service::AccountToOpen> = opens.collect();

    let permit = acquire_write_permit(ledger).await;
    let mut service = ledger.write().await;
    // 023: an import with anything waiting dated in a closed period is
    // refused whole, whichever entries this call names, so none of it is
    // approved when the rest can't follow.
    refuse_if_any_is_closed(&service, &staged)?;
    let (places, to_enter) = still_waiting(service.read_model(), &staged, &places, to_enter);
    // An entry this import wrote, deleted by an undo of its approval, is
    // approved again by restoring it, never by a copy.
    let restores: Vec<Option<String>> = places
        .iter()
        .map(|place| to_restore(service.read_model(), &staged.entries[*place]))
        .collect();
    // The entries the import's places stand for already, which no other
    // place is judged against: those it wrote, and those the books had for
    // one, so a file with two alike into books with one writes one, approved
    // together or one at a time.
    let claimed: HashSet<String> = staged
        .entries
        .iter()
        .filter(|entry| !entry.discarded)
        .flat_map(|entry| [entry.written.as_deref(), entry.have.as_deref()])
        .flatten()
        .map(|held| service.read_model().entry_identifier(held).to_owned())
        .collect();
    let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();
    let by = entered_by(context);
    let at = now_in_utc();
    let batch = crate::access_list::new_record_nonce();
    let sign = |is_transaction: bool| {
        let signer = signer.clone();
        move |identifier: &str, parents: &str, lamport: &str| {
            signer.as_ref()?.sign(&SignableMessage {
                content_identifier: identifier,
                is_transaction,
                parents,
                lamport,
            })
        }
    };
    let made = {
        let mut fits = room_for_changes(&service);
        let writer = ChangeWriter {
            entered_by: by.as_deref(),
            corrected_at: &at,
            fits: &mut fits,
            sign: &sign(true),
            batch: Some(&batch),
            undoes: None,
        };
        let accounts = ImportedAccounts {
            accounts: opens,
            sign: &sign(false),
        };
        let to_enter = to_enter.into_iter().zip(&restores);
        let to_enter = to_enter.map(|(new, restore)| match restore {
            Some(version) => ImportedEntry::Restore(version),
            None => new_entry(new),
        });
        service.import_staged(accounts, to_enter.collect(), &claimed, writer, true)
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
    let nowhere: Vec<String> = places.iter().map(|_| String::new()).collect();
    let dated = vec![None; places.len()];
    let refusals = made.refused.into_iter();
    let refused: Vec<RefusedChange> = refusals
        .map(|refusal| {
            let place = refusal.place;
            let mut refused = said(&service, place, &nowhere, &dated, refusal.error);
            let place = place.and_then(|place| places.get(place));
            refused.place = place.and_then(|place| i32::try_from(*place).ok());
            refused
        })
        .collect();
    drop(service);
    commit_pending(ledger, pending, permit)
        .await
        .map_err(service_error_to_graphql)?;
    let (shown_records, records): (Vec<_>, Vec<_>) = records.into_iter().unzip();
    if let Ok(broadcast) = context.data::<TransactionBroadcast>() {
        for shown in shown_records.into_iter().flatten() {
            broadcast.publish(shown);
        }
    }
    for record in records {
        gossip_after_unlock(context, record).await;
    }
    // What was written, and what the books had after all, noted on the
    // import once it is in the books and told. If the note can't be kept
    // the approval still stands: its entries are found in the books by the
    // next one, and shown as skipped.
    for (place, written) in &made.entered {
        if refused.is_empty() {
            staged.entries[places[*place]].written = Some(written.clone());
        }
    }
    for (place, have) in &made.have {
        staged.entries[places[*place]].have = Some(have.clone());
    }
    // 025: a restore made is written too, as an entry entered is.
    let restored = restores
        .iter()
        .enumerate()
        .filter(|(place, restore)| restore.is_some() && !made.passed_over.contains(place))
        .count();
    let written_count = made.entered.len() + restored;
    let wrote = refused.is_empty() && written_count > 0;
    if wrote {
        staged.batches.insert(0, batch.clone());
    }
    if let Err(error) = store.save(&staged) {
        tracing::error!(
            ?error,
            identifier,
            "an approval is in the books and could not be noted on its import"
        );
    }
    let service = ledger.read().await;
    let entered = if wrote { written_count } else { 0 };
    Ok(ImportApproval {
        batch_identifier: wrote.then_some(batch),
        entered: i32::try_from(entered).unwrap_or(i32::MAX),
        refused,
        import: view(&service, &store, staged),
    })
}

/// `discardImport`.
pub(super) async fn discard_import(
    context: &Context<'_>,
    identifier: &str,
    entries: Option<Vec<i32>>,
) -> Result<Option<StagedImport>> {
    let store = store_of(context).await?;
    let _changing = store.changing().await;
    let Some(entries) = entries else {
        store.remove(identifier).map_err(failed)?;
        return Ok(None);
    };
    let mut staged = store.load(identifier).map_err(failed)?;
    let service = ledger_of(context)?.read().await;
    let read_model = service.read_model();
    let standing = states(read_model, &staged);
    let places = chosen(&standing, &staged, Some(entries))
        .map_err(|message| service_error_to_graphql(ServiceError::InvalidInput { message }))?;
    for place in places {
        staged.entries[place].discarded = true;
    }
    store.save(&staged).map_err(failed)?;
    Ok(Some(view(&service, &store, staged)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With no places named, an approval takes the first 2,000 that wait, by
    /// date and then by place in the file, so the same call again takes the
    /// next. Named places must wait, each once, at most 2,000.
    ///
    /// Bug-catch: IM-R17 (no limit on an approval), IM-R18 (the first waiting
    /// taken in the file's order, not by date).
    #[test]
    fn an_approval_takes_the_first_two_thousand_by_date() {
        let day = |day: u32| chrono::NaiveDate::from_ymd_opt(2026, 1, day).expect("a date");
        let entry = |date| StagedEntry {
            line: None,
            date,
            offset: 0,
            length: 0,
            have: None,
            written: None,
            discarded: false,
        };
        // The file has its newest first: 2,500 on the 2nd, then 3 on the 1st.
        let mut entries = vec![entry(day(2)); 2_500];
        entries.extend(vec![entry(day(1)); 3]);
        let staged = StagedFile {
            identifier: String::new(),
            name: String::new(),
            source: "bean".to_owned(),
            by: None,
            at: String::new(),
            digest: String::new(),
            left_out: Default::default(),
            opens: Vec::new(),
            batches: Vec::new(),
            entries,
        };
        let mut states = vec![Some((StagedState::Waiting, None)); 2_503];
        states[0] = Some((StagedState::Skipped, None));
        states[2_501] = None;
        let first = chosen(&states, &staged, None).expect("chosen");
        assert_eq!(first.len(), MAXIMUM_APPROVED);
        assert_eq!(first[..4], [2_500, 2_502, 1, 2]);
        assert_eq!(chosen(&states, &staged, Some(vec![5, 1])), Ok(vec![5, 1]));
        for refused in [vec![0], vec![2_501], vec![1, 1], vec![-1], vec![9_999]] {
            assert!(
                chosen(&states, &staged, Some(refused.clone())).is_err(),
                "{refused:?}"
            );
        }
        let too_many = (1..=2_001).collect();
        assert!(chosen(&states, &staged, Some(too_many)).is_err());
    }
}
