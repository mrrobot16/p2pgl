//! A company's bank-feed inbox (build-log 008): the bank transactions fetched
//! from Plaid that no one has booked yet, and the ones a bookkeeper ignored.
//!
//! One file per ledger folder, [`BANK_INBOX_FILE`], on the node that holds the
//! company's banks only: it is not part of the ledger and never replicates. A
//! transaction reaches the books — and the other nodes — only once a person
//! books it (`classifyBankTransactions`). Plain JSON, node-private like the
//! secret store (opened through [`ledger::journal::open_checked`] with
//! [`FileTrust::NodePrivate`]: no symlink, a regular file owned by this uid,
//! mode 0600), and backed up with the ledger's folder: the `.bean` holds the
//! same data once a transaction is booked (008 decision 5).
//!
//! Each change writes the whole file through a fresh temp file, fsync and
//! rename, so a crash leaves the old file or the new one, never half of one.
//! One [`BankInbox`] per folder at a time: `crate::plaid::PlaidService` holds
//! the ledger's one instance behind a mutex for as long as the ledger runs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

use ledger::journal::{open_checked, read_to_end_capped, FileTrust};

/// The inbox's file name inside a ledger folder.
pub(crate) const BANK_INBOX_FILE: &str = "bank-inbox.json";

/// The file of the rows a person uploaded from bank statements (017 unit
/// 5a), beside [`BANK_INBOX_FILE`] and written as it is. A file of its own:
/// a row with no bank item is one a 0.10.0 node can't read, and that node
/// reads [`BANK_INBOX_FILE`] at boot, so after a rollback it wouldn't serve
/// the company. It leaves this file alone.
pub(crate) const STATEMENT_INBOX_FILE: &str = "statement-inbox.json";

const FORMAT_VERSION: u32 = 1;

/// The most transactions waiting at once: months of a busy company's banks.
/// A fetch that would pass it stops before storing that page's place at Plaid,
/// so nothing is lost; it goes on once some are booked or ignored.
pub(crate) const MAXIMUM_WAITING: usize = 20_000;

/// The most ignored transactions kept (each one is remembered so it is not
/// fetched into the inbox again).
pub(crate) const MAXIMUM_IGNORED: usize = 50_000;

/// The largest inbox file written or read: room for the caps with ordinary
/// bank text (a transaction takes a few hundred bytes; an ignored one, which
/// keeps its transaction since 011, some 600: 50,000 ignored and 20,000
/// waiting come to about 40 MB, near the limit only if every ignore carries
/// a 500-character reason). A write past it is refused (`Full`) and changes
/// nothing: a write that shrinks the file (booking, restoring, Plaid's
/// removals) still goes through. A larger file is not read.
const MAXIMUM_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// A bank transaction waiting to be booked: what the bookkeeper sees, and all
/// booking needs. Only these fields of Plaid's answer are kept.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InboxTransaction {
    #[serde(rename = "transactionId")]
    pub transaction_identifier: String,
    /// The bank (Plaid item) and account it is from.
    #[serde(rename = "itemId")]
    pub item_identifier: String,
    #[serde(rename = "accountId")]
    pub account_identifier: String,
    /// The date the bank posted it.
    pub date: chrono::NaiveDate,
    /// As the bank account's posting will carry it: money out is negative
    /// (Plaid's own sign turned).
    pub amount: rust_decimal::Decimal,
    pub currency: String,
    /// Plaid's merchant name, when it has one.
    #[serde(default)]
    pub payee: Option<String>,
    /// The bank's description of it.
    #[serde(default)]
    pub description: Option<String>,
    /// Plaid's category (`FOOD_AND_DRINK`, …): a hint, never used to book.
    #[serde(default)]
    pub category: Option<String>,
    /// When it was fetched (RFC 3339, UTC).
    pub fetched_at: String,
    /// A statement's row (017 unit 5a): the ledger account it was uploaded
    /// for. None for a bank feed's, whose bank account's mapping says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledger_account: Option<String>,
    /// A statement's row: the upload it came with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload: Option<String>,
}

/// One row of a ledger account's statements, as it is remembered for the
/// duplicate rule whatever became of it since (booked, ignored, still
/// waiting). A row two statements both have is one row, of both.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatementRowRecord {
    /// The row's id in the inbox.
    #[serde(rename = "id")]
    pub identifier: String,
    pub ledger_account: String,
    /// What it is, for a later upload to know it by: the bank's own id for
    /// it when the statement had one, else a digest of its date, amount,
    /// currency, description and payee.
    pub known_by: String,
    /// The uploads that had it, the first first. None: every upload that
    /// had it was taken back out after it was booked or ignored; it still
    /// counts.
    pub uploads: Vec<String>,
    /// What the row said (021): its date, its amount and its currency.
    /// Kept so that a later row with the bank's id for it is held against
    /// them after the row was booked. Not in a file an older node wrote,
    /// which reads and drops them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<chrono::NaiveDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<rust_decimal::Decimal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// The row whose bank id this one has while it says another date or
    /// another amount (021): the possible duplicate it is shown with. Not
    /// in a file an older node wrote, either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub met: Option<String>,
}

/// A bank statement a person uploaded for a ledger account (017 unit 5a).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatementUpload {
    #[serde(rename = "id")]
    pub identifier: String,
    pub ledger_account: String,
    /// The file's name, as the person's app said it.
    pub name: String,
    /// Who sent it (a user id; none: the operator), and when (RFC 3339, UTC).
    #[serde(default)]
    pub by: Option<String>,
    pub at: String,
    /// How many rows were sent; how many of them it brought to the inbox,
    /// and how many another upload of the account had already.
    pub sent: usize,
    pub added: usize,
    pub skipped: usize,
    /// The numbers of the calls it has had, of those that gave one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<u32>,
}

/// A transaction a bookkeeper ignored: never booked, never fetched again.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IgnoredTransaction {
    #[serde(rename = "itemId")]
    pub item_identifier: String,
    /// When (RFC 3339, UTC) and by whom (a user id, or `operator`).
    pub at: String,
    pub by: String,
    #[serde(default)]
    pub reason: Option<String>,
    /// The transaction as it waited (011, the UI's item 1), kept up to date
    /// with Plaid's changes, so it can be listed and put back. None in a file
    /// an older node wrote: it kept no details.
    #[serde(default)]
    pub transaction: Option<InboxTransaction>,
}

/// What the bank did to a transaction booked in the books (014 unit 4b): sent
/// it again with another date or amount, or withdrew it. The books keep what
/// was booked until a person deletes the entry; its transaction then goes back
/// to the inbox as the bank has it now, or not at all once withdrawn.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BankChange {
    /// The transaction as the bank has it now; none: withdrawn.
    #[serde(default)]
    pub transaction: Option<InboxTransaction>,
    /// When this node heard it (RFC 3339, UTC).
    pub heard_at: String,
}

/// What the bank did to booked transactions, by Plaid transaction id.
pub(crate) type BankChanges = BTreeMap<String, BankChange>;

/// What the books have of a bank transaction: its entry's date and the bank
/// line's amount (014 unit 4b).
pub(crate) type BookedAs = (chrono::NaiveDate, Option<rust_decimal::Decimal>);

/// What the inbox holds, by Plaid transaction id.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InboxContents {
    pub waiting: BTreeMap<String, InboxTransaction>,
    pub ignored: BTreeMap<String, IgnoredTransaction>,
    /// The deletes of entries from the bank feed whose bank transaction this
    /// node has put back, waiting or ignored (014 unit 4a), by the txid of the
    /// delete's reversal: each is put back once. And the restores of such
    /// entries it has taken out again (016), by the txid of the version that
    /// restored it. Not in a file an older node wrote, which reads and drops
    /// it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub returned: BTreeSet<String>,
    /// What the bank did to transactions the books hold (014 unit 4b). Not in
    /// a file an older node wrote, which reads and drops it.
    #[serde(
        default,
        rename = "bankChanges",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub bank_changes: BankChanges,
    /// The statements uploaded (017 unit 5a), the oldest first: in
    /// [`STATEMENT_INBOX_FILE`] only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uploads: Vec<StatementUpload>,
    /// Every row the uploads brought, in the order they came: there too.
    #[serde(
        default,
        rename = "statementRows",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub statement_rows: Vec<StatementRowRecord>,
}

impl InboxContents {
    /// Whether the inbox has `transaction_id` already: waiting or ignored.
    pub(crate) fn holds(&self, transaction_identifier: &str) -> bool {
        self.waiting.contains_key(transaction_identifier)
            || self.ignored.contains_key(transaction_identifier)
    }

    /// Take what Plaid sent of transactions still waiting — by either fetch,
    /// as they share the bank's place at Plaid: one sent again (a restart of
    /// Plaid's pages) or modified, as it is now; one removed, dropped. A
    /// booked one is never here: the books are not changed by the node. How
    /// many waiting ones were updated and dropped.
    ///
    /// An ignored one with its details kept follows Plaid the same way (011,
    /// the UI's item 1): modified, its details are updated; removed, it is
    /// dropped from the ignored, as Plaid will not send it again. Not counted.
    pub(crate) fn take_plaid_changes<'a>(
        &mut self,
        sent: impl IntoIterator<Item = &'a crate::plaid::PostedTransaction>,
        removed: &[String],
    ) -> (usize, usize) {
        let mut updated = 0;
        for transaction in sent {
            if let Some(waiting) = self.waiting.get_mut(&transaction.transaction_identifier) {
                if let Some(now) = as_plaid_sent(waiting, transaction) {
                    if *waiting != now {
                        *waiting = now;
                        updated += 1;
                    }
                }
            } else if let Some(kept) = self
                .ignored
                .get_mut(&transaction.transaction_identifier)
                .and_then(|ignored| ignored.transaction.as_mut())
            {
                if let Some(now) = as_plaid_sent(kept, transaction) {
                    *kept = now;
                }
            }
        }
        let mut dropped = 0;
        for identifier in removed {
            if self.waiting.remove(identifier).is_some() {
                dropped += 1;
            }
            self.ignored.remove(identifier);
        }
        (updated, dropped)
    }
}

impl InboxContents {
    /// Note what the bank did to transactions the books hold, before Plaid's
    /// changes are taken (014 unit 4b): one of `sent` whose date or amount
    /// isn't what `booked` says the books have, as it is now; one `removed`,
    /// withdrawn. One sent as the books have it clears what was noted; one
    /// sent as noted already keeps when it was first heard. One the inbox
    /// holds is [`Self::take_plaid_changes`]'s. How many were noted.
    pub(crate) fn note_bank_changes<'a>(
        &mut self,
        item_identifier: &str,
        sent: impl IntoIterator<Item = &'a crate::plaid::PostedTransaction>,
        removed: &[String],
        booked: impl Fn(&str) -> Option<BookedAs>,
        heard_at: &str,
    ) -> usize {
        let mut noted = 0;
        for transaction in sent {
            let identifier = &transaction.transaction_identifier;
            if self.holds(identifier) {
                continue;
            }
            let Some((date, amount)) = booked(identifier) else {
                continue;
            };
            let now = -transaction.amount;
            if date == transaction.date && amount.is_none_or(|amount| amount == now) {
                self.bank_changes.remove(identifier);
                continue;
            }
            let Some(currency) = &transaction.currency else {
                continue;
            };
            let transaction = InboxTransaction {
                transaction_identifier: identifier.clone(),
                item_identifier: item_identifier.to_owned(),
                account_identifier: transaction.account_identifier.clone(),
                date: transaction.date,
                amount: now,
                currency: currency.clone(),
                payee: transaction.merchant_name.clone(),
                description: transaction.name.clone(),
                category: transaction.category.clone(),
                fetched_at: heard_at.to_owned(),
                ledger_account: None,
                upload: None,
            };
            let heard = self.bank_changes.get(identifier);
            let heard = heard.and_then(|change| change.transaction.as_ref());
            if heard.is_some_and(|heard| {
                let fetched_at = heard.fetched_at.clone();
                *heard
                    == InboxTransaction {
                        fetched_at,
                        ..transaction.clone()
                    }
            }) {
                continue;
            }
            let change = BankChange {
                transaction: Some(transaction),
                heard_at: heard_at.to_owned(),
            };
            self.bank_changes.insert(identifier.clone(), change);
            noted += 1;
        }
        for identifier in removed {
            if self.holds(identifier) || booked(identifier).is_none() {
                continue;
            }
            let heard = self.bank_changes.get(identifier);
            if heard.is_some_and(|change| change.transaction.is_none()) {
                continue;
            }
            let change = BankChange {
                transaction: None,
                heard_at: heard_at.to_owned(),
            };
            self.bank_changes.insert(identifier.clone(), change);
            noted += 1;
        }
        noted
    }
}

/// `kept` as Plaid sends it now: its date, amount, payee, description and
/// category from `transaction`, the rest as it was; none when Plaid sent no
/// currency.
fn as_plaid_sent(
    kept: &InboxTransaction,
    transaction: &crate::plaid::PostedTransaction,
) -> Option<InboxTransaction> {
    let currency = transaction.currency.as_ref()?;
    Some(InboxTransaction {
        date: transaction.date,
        amount: -transaction.amount,
        currency: currency.clone(),
        payee: transaction.merchant_name.clone(),
        description: transaction.name.clone(),
        category: transaction.category.clone(),
        ..kept.clone()
    })
}

#[derive(Serialize, Deserialize)]
struct InboxFile {
    version: u32,
    #[serde(flatten)]
    contents: InboxContents,
}

#[derive(Debug)]
pub(crate) enum InboxError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Corrupt {
        path: PathBuf,
        detail: String,
    },
    /// The change would pass [`MAXIMUM_WAITING`] or [`MAXIMUM_IGNORED`]; nothing was
    /// changed.
    Full(&'static str),
}

impl fmt::Display for InboxError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(formatter, "{}: {source}", path.display()),
            Self::Corrupt { path, detail } => write!(
                formatter,
                "{} is not a bank inbox this node can read: {detail}",
                path.display()
            ),
            Self::Full(what) => write!(formatter, "the bank inbox is full: {what}"),
        }
    }
}

impl std::error::Error for InboxError {}

/// How many bookings [`BankInbox::booked_lately`] remembers: far more than are
/// made while one fetch runs.
const BOOKED_LATELY: usize = 100_000;

/// A ledger's bank inbox, as on disk.
pub(crate) struct BankInbox {
    path: PathBuf,
    contents: InboxContents,
    /// Transactions booked since this node started, newest last (in memory
    /// only): a fetch or `syncBank` running meanwhile read the books before
    /// they were booked, and checks here so it does not take one again, and
    /// compares what the bank sends with what was booked (014 unit 4b).
    booked: HashMap<String, BookedAs>,
    booked_order: std::collections::VecDeque<String>,
    /// [`InboxContents::bank_changes`] as last written, for readers that
    /// don't take the inbox (`Transaction.bankChange`).
    published: Arc<RwLock<Arc<BankChanges>>>,
}

impl fmt::Debug for BankInbox {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BankInbox")
            .field("path", &self.path)
            .field("waiting", &self.contents.waiting.len())
            .field("ignored", &self.contents.ignored.len())
            .finish()
    }
}

impl BankInbox {
    /// Open `folder`'s inbox. No file is an empty inbox (nothing is written
    /// until a change). Temp files a crashed write left are deleted first.
    pub(crate) fn open(folder: &Path) -> Result<Self, InboxError> {
        Self::open_named(folder, BANK_INBOX_FILE)
    }

    /// Open `folder`'s statement rows (017 unit 5a): the same store, in
    /// [`STATEMENT_INBOX_FILE`].
    pub(crate) fn open_statements(folder: &Path) -> Result<Self, InboxError> {
        Self::open_named(folder, STATEMENT_INBOX_FILE)
    }

    fn open_named(folder: &Path, file_name: &str) -> Result<Self, InboxError> {
        sweep_leftover_temporary_files(folder, file_name);
        let path = folder.join(file_name);
        let contents = read_inbox_file(&path)?.unwrap_or_default();
        let published = Arc::new(RwLock::new(Arc::new(contents.bank_changes.clone())));
        Ok(Self {
            path,
            contents,
            booked: HashMap::new(),
            booked_order: std::collections::VecDeque::new(),
            published,
        })
    }

    /// Where [`InboxContents::bank_changes`] is published as it is written.
    pub(crate) fn published_bank_changes(&self) -> Arc<RwLock<Arc<BankChanges>>> {
        Arc::clone(&self.published)
    }

    pub(crate) fn contents(&self) -> &InboxContents {
        &self.contents
    }

    /// Remember that `transaction_id` was just booked, `as` (see
    /// [`Self::booked_lately`]).
    pub(crate) fn note_booked(&mut self, transaction_identifier: &str, booked: BookedAs) {
        let earlier = self
            .booked
            .insert(transaction_identifier.to_owned(), booked);
        if earlier.is_none() {
            self.booked_order
                .push_back(transaction_identifier.to_owned());
            if self.booked_order.len() > BOOKED_LATELY {
                if let Some(oldest) = self.booked_order.pop_front() {
                    self.booked.remove(&oldest);
                }
            }
        }
    }

    /// Forget that `transaction_identifier` was booked: its entry was deleted and it
    /// is back in the inbox (014 unit 4a), to be booked again.
    pub(crate) fn forget_booked(&mut self, transaction_identifier: &str) {
        if self.booked.remove(transaction_identifier).is_some() {
            self.booked_order
                .retain(|booked| booked != transaction_identifier);
        }
    }

    /// Whether `transaction_id` was booked since this node started — after a
    /// fetch running now read the books.
    pub(crate) fn booked_lately(&self, transaction_identifier: &str) -> bool {
        self.booked.contains_key(transaction_identifier)
    }

    /// What was booked of `transaction_identifier` since this node started
    /// (014 unit 4b).
    pub(crate) fn booked_as(&self, transaction_identifier: &str) -> Option<BookedAs> {
        self.booked.get(transaction_identifier).copied()
    }

    /// Change the inbox and store it: `change` works on a copy, which
    /// replaces the inbox only once it is on disk, so a refused or failed
    /// write changes nothing.
    pub(crate) fn update<T>(
        &mut self,
        change: impl FnOnce(&mut InboxContents) -> T,
    ) -> Result<T, InboxError> {
        let mut next = self.contents.clone();
        let result = change(&mut next);
        if next == self.contents {
            return Ok(result);
        }
        if next.waiting.len() > MAXIMUM_WAITING && next.waiting.len() > self.contents.waiting.len()
        {
            return Err(InboxError::Full(
                "too many transactions waiting; book or ignore some first",
            ));
        }
        if next.ignored.len() > MAXIMUM_IGNORED && next.ignored.len() > self.contents.ignored.len()
        {
            return Err(InboxError::Full("too many ignored transactions"));
        }
        self.persist(&next)?;
        if next.bank_changes != self.contents.bank_changes {
            let changes = Arc::new(next.bank_changes.clone());
            match self.published.write() {
                Ok(mut published) => *published = changes,
                Err(poisoned) => *poisoned.into_inner() = changes,
            }
        }
        self.contents = next;
        Ok(result)
    }

    /// Write `contents` through a fresh node-private temp file in the same
    /// folder, fsync it, rename it over the inbox, then fsync the folder.
    fn persist(&self, contents: &InboxContents) -> Result<(), InboxError> {
        let file = InboxFile {
            version: FORMAT_VERSION,
            contents: contents.clone(),
        };
        let bytes = serde_json::to_vec(&file).map_err(|error| InboxError::Corrupt {
            path: self.path.clone(),
            detail: error.to_string(),
        })?;
        if bytes.len() as u64 > MAXIMUM_FILE_BYTES {
            return Err(InboxError::Full("the inbox file would be too large"));
        }
        let folder = match self.path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let random = crate::access_list::random_bytes();
        let file_name = self.path.file_name().and_then(|name| name.to_str());
        let temporary = folder.join(format!(
            ".{}.{}.tmp",
            file_name.unwrap_or(BANK_INBOX_FILE),
            hex::encode(&random[..8])
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let written = open_checked(&temporary, &options, FileTrust::NodePrivate, "bank inbox")
            .and_then(|mut checked| {
                checked.file.write_all(&bytes)?;
                checked.file.sync_all()?;
                std::fs::rename(&temporary, &self.path)
            });
        if let Err(source) = written {
            let _ = std::fs::remove_file(&temporary);
            return Err(InboxError::Io {
                path: temporary,
                source,
            });
        }
        if let Ok(directory) = std::fs::File::open(folder) {
            let _ = directory.sync_all();
        }
        Ok(())
    }
}

/// Read and parse the inbox file at `path`, node-private; `Ok(None)` when
/// there is none.
fn read_inbox_file(path: &Path) -> Result<Option<InboxContents>, InboxError> {
    let io_error = |source| InboxError::Io {
        path: path.to_owned(),
        source,
    };
    let checked = match open_checked(
        path,
        std::fs::OpenOptions::new().read(true),
        FileTrust::NodePrivate,
        "bank inbox",
    ) {
        Ok(checked) => checked,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(source)),
    };
    let bytes = read_to_end_capped(checked.file, checked.metadata.len(), MAXIMUM_FILE_BYTES)
        .map_err(io_error)?;
    let corrupt = |detail| InboxError::Corrupt {
        path: path.to_owned(),
        detail,
    };
    let file: InboxFile =
        serde_json::from_slice(&bytes).map_err(|error| corrupt(error.to_string()))?;
    if file.version != FORMAT_VERSION {
        return Err(corrupt(format!(
            "format version {} (this build reads {FORMAT_VERSION})",
            file.version
        )));
    }
    Ok(Some(file.contents))
}

/// The name of a temp file a crashed write of `file_name` left:
/// `.bank-inbox.json.<hex>.tmp`.
fn is_leftover_temporary_file(name: &str, file_name: &str) -> bool {
    name.strip_prefix(&format!(".{file_name}."))
        .and_then(|rest| rest.strip_suffix(".tmp"))
        .is_some_and(|middle| {
            !middle.is_empty() && middle.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

/// Delete the temp files a crashed write of `file_name` left in `folder`:
/// regular files this uid owns only.
fn sweep_leftover_temporary_files(folder: &Path, file_name: &str) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| is_leftover_temporary_file(name, file_name))
        {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.file_type().is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.uid() != ledger::journal::effective_uid() {
                continue;
            }
        }
        if let Err(error) = std::fs::remove_file(&path) {
            tracing::warn!(path = %path.display(), %error, "could not delete a temp file a crashed bank inbox write left");
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn waiting(identifier: &str, amount: &str) -> InboxTransaction {
        InboxTransaction {
            transaction_identifier: identifier.to_owned(),
            item_identifier: "item".to_owned(),
            account_identifier: "acc1".to_owned(),
            date: chrono::NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
            amount: amount.parse().unwrap(),
            currency: "USD".to_owned(),
            payee: Some("Staples".to_owned()),
            description: Some("STAPLES #1234".to_owned()),
            category: Some("GENERAL_MERCHANDISE".to_owned()),
            fetched_at: "2026-11-14T10:00:00Z".to_owned(),
            ledger_account: None,
            upload: None,
        }
    }

    /// 008: what the inbox holds survives a reopen — the waiting
    /// transactions with their amounts as written, the ignored ones — and the
    /// file is the node's alone (0600); no file is an empty inbox.
    ///
    /// Bug-catch: an inbox kept in memory only loses every fetched
    /// transaction at a restart, while Plaid's place-marker has moved past
    /// them, so they are never fetched again.
    #[test]
    fn the_inbox_survives_a_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let mut inbox = BankInbox::open(directory.path()).unwrap();
        assert!(inbox.contents().waiting.is_empty());
        inbox
            .update(|contents| {
                contents
                    .waiting
                    .insert("t1".to_owned(), waiting("t1", "-45.20"));
                contents.ignored.insert(
                    "t2".to_owned(),
                    IgnoredTransaction {
                        item_identifier: "item".to_owned(),
                        at: "2026-11-14T10:00:00Z".to_owned(),
                        by: "u1".to_owned(),
                        reason: Some("a transfer".to_owned()),
                        transaction: Some(waiting("t2", "-12.00")),
                    },
                );
            })
            .unwrap();

        let reopened = BankInbox::open(directory.path()).unwrap();
        assert_eq!(reopened.contents(), inbox.contents());
        assert_eq!(
            reopened.contents().waiting["t1"].amount.to_string(),
            "-45.20"
        );
        assert!(reopened.contents().holds("t2"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(directory.path().join(BANK_INBOX_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    /// 014 unit 4b: what the bank did to booked transactions is noted (one
    /// changed, one withdrawn), not of one the inbox holds or the books don't,
    /// is published as written, and survives a reopen. Sent again as noted, it
    /// keeps when it was first heard; sent as the books have it, with no
    /// currency, it is cleared.
    ///
    /// Bug-catch: CO-R134 (a change noted of one the inbox holds), CO-R138 (a
    /// withdrawal), CO-R135 (not published), CO-R136 (not published at a
    /// reopen), CO-R139 (a change heard again), CO-R145 (a withdrawal heard
    /// again), CO-R140 (not cleared without a currency).
    #[test]
    fn what_the_bank_did_is_noted_published_and_kept() {
        let directory = tempfile::tempdir().unwrap();
        let mut inbox = BankInbox::open(directory.path()).unwrap();
        let published = inbox.published_bank_changes();
        let date = |day| chrono::NaiveDate::from_ymd_opt(2026, 11, day).unwrap();
        let posted =
            |identifier: &str, amount: rust_decimal::Decimal| crate::plaid::PostedTransaction {
                transaction_identifier: identifier.to_owned(),
                account_identifier: "acc1".to_owned(),
                amount,
                currency: Some("USD".to_owned()),
                date: date(2),
                name: None,
                merchant_name: None,
                category: None,
            };
        let sent = [
            posted("t1", rust_decimal_macros::dec!(15.5)),
            posted("t2", rust_decimal_macros::dec!(3)),
        ];
        let removed = ["t2".to_owned(), "t3".to_owned(), "t9".to_owned()];
        let booked = |identifier: &str| {
            (identifier != "t9").then_some((date(1), Some(rust_decimal_macros::dec!(-12.34))))
        };
        let noted = inbox
            .update(|contents| {
                contents
                    .waiting
                    .insert("t2".to_owned(), waiting("t2", "-3.00"));
                contents.note_bank_changes("item", &sent, &removed, booked, "2026-12-01T10:00:00Z")
            })
            .unwrap();
        assert_eq!(noted, 2);
        let changes = std::sync::Arc::clone(&published.read().unwrap());
        assert_eq!(changes.keys().collect::<Vec<_>>(), ["t1", "t3"]);
        let now = changes["t1"]
            .transaction
            .as_ref()
            .expect("the bank's version");
        assert_eq!(now.amount.to_string(), "-15.5");
        assert_eq!(now.date, date(2));
        assert_eq!(changes["t3"].transaction, None);

        let reopened = BankInbox::open(directory.path()).unwrap();
        assert_eq!(reopened.contents().bank_changes, *changes);
        let published = reopened.published_bank_changes();
        assert_eq!(*published.read().unwrap().as_ref(), *changes);

        let removed = ["t3".to_owned()];
        let later = "2026-12-02T10:00:00Z";
        let again = inbox.update(|contents| {
            contents.note_bank_changes("item", &sent[..1], &removed, booked, later)
        });
        assert_eq!(again.unwrap(), 0);
        assert_eq!(inbox.contents().bank_changes, *changes);
        let mut agreeing = posted("t1", rust_decimal_macros::dec!(12.34));
        (agreeing.date, agreeing.currency) = (date(1), None);
        let cleared = inbox
            .update(|contents| contents.note_bank_changes("item", [&agreeing], &[], booked, later));
        assert_eq!(cleared.unwrap(), 0);
        let keys: Vec<_> = inbox.contents().bank_changes.keys().collect();
        assert_eq!(keys, ["t3"]);
    }

    /// 008: a file that is not an inbox of this format is refused, not read
    /// as an empty one; a change past the cap is refused and changes
    /// nothing, on disk or in memory.
    ///
    /// Bug-catch: a damaged file read as empty would let every transaction it
    /// held be lost silently; a cap not held lets a stuck bookkeeping queue
    /// grow the file without bound.
    #[test]
    fn a_foreign_file_or_a_full_inbox_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(BANK_INBOX_FILE);
        std::fs::write(&path, br#"{"version":7,"waiting":{},"ignored":{}}"#).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert!(matches!(
            BankInbox::open(directory.path()),
            Err(InboxError::Corrupt { .. })
        ));
        std::fs::write(&path, b"not json").unwrap();
        assert!(matches!(
            BankInbox::open(directory.path()),
            Err(InboxError::Corrupt { .. })
        ));

        std::fs::remove_file(&path).unwrap();
        let mut inbox = BankInbox::open(directory.path()).unwrap();
        let full = inbox.update(|contents| {
            for number in 0..=MAXIMUM_WAITING {
                let identifier = format!("t{number}");
                contents
                    .waiting
                    .insert(identifier.clone(), waiting(&identifier, "-1"));
            }
        });
        assert!(matches!(full, Err(InboxError::Full(_))));
        assert!(inbox.contents().waiting.is_empty());
        assert!(!path.exists());
    }
}
