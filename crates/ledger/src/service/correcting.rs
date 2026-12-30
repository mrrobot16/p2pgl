//! Editing and deleting entries (`docs/build-log/014-corrections`, unit 2).
//!
//! A change is worked out and checked in full before anything of it is
//! staged, so an edit never leaves one of its two records. What the records
//! mean is [`crate::corrections`]'s.

use super::*;
use crate::corrections::{
    bank_lines, is_bank_link, is_batch_identifier, is_from_the_bank_feed, is_voided, matching_line,
    reversal_of, ChangeKind, BANK_DATE, BANK_DESCRIPTION, BANK_LINE_KEYS, BANK_PAYEE, BANK_ROW,
    BATCH, CLIENT_KEY_PREFIX, COPY, CORRECTED_AT, EDIT_ORDER, EXCLUDED_FROM_INBOX, FOLLOWS,
    MAXIMUM_SETTLED, REPLACES, RESTORES, REVERSES, UNDOES_BATCH, VOIDED,
};
use crate::read_model::ExactAmount;
use crate::weights::{resolve_elided, sum_weights};

/// Who makes a change and when, and what its records need from the node.
pub struct ChangeWriter<'a> {
    /// The person, as for an entry; none for the operator.
    pub entered_by: Option<&'a str>,
    /// The time, in UTC.
    pub corrected_at: &'a str,
    /// Refuses a change whose records don't fit in the ledger.
    pub fits: &'a mut dyn FnMut(&[Directive]) -> Result<(), ServiceError>,
    /// Signs a record, given its txid, parents and Lamport time.
    pub sign: &'a dyn Fn(&str, &str, &str) -> Option<String>,
    /// The batch its records belong to (016 unit 3): 32 lowercase hex digits
    /// of the node's. None for a change made on its own.
    pub batch: Option<&'a str>,
    /// The batch that batch undoes (016 unit 4), which each record says too.
    pub undoes: Option<&'a str>,
}

impl<'a> ChangeWriter<'a> {
    /// How the version this change makes was entered.
    fn entered(&self) -> Entered<'a> {
        Entered {
            by: self.entered_by,
            at: Some(self.corrected_at),
        }
    }

    /// Say on a record this change writes which batch it is of.
    fn mark(&self, metadata: &mut Metadata) {
        if let Some(batch) = self.batch {
            metadata.insert(BATCH.to_owned(), batch.to_owned());
        }
        if let Some(undone) = self.undoes {
            metadata.insert(UNDOES_BATCH.to_owned(), undone.to_owned());
        }
    }
}

/// One change of a batch (016 unit 3).
#[derive(Debug)]
pub enum BatchedChange<'a> {
    /// As [`LedgerService::edit_transaction_staged`].
    Edit {
        identifier: &'a str,
        input: TransactionInput,
        own: EntryMetadata,
    },
    /// As [`LedgerService::void_transactions_staged`].
    Void(&'a str),
    /// As [`LedgerService::delete_transactions_staged`].
    Delete(Deletion<'a>),
    /// As [`LedgerService::restore_transactions_staged`].
    Restore(&'a str),
    /// For an undo (016 unit 4): the entry whose current version is
    /// `identifier` as it was in its version `to`.
    Revert { identifier: &'a str, to: &'a str },
    /// A new entry (017), as [`LedgerService::append_transaction_staged_with`]
    /// takes one. One the books already have is passed over: as many of a
    /// batch's entries alike as the books have.
    Add {
        input: TransactionInput,
        own: EntryMetadata,
    },
}

impl BatchedChange<'_> {
    /// The txid it names; none for a new entry.
    pub fn identifier(&self) -> &str {
        match self {
            BatchedChange::Add { .. } => "",
            BatchedChange::Edit { identifier, .. }
            | BatchedChange::Void(identifier)
            | BatchedChange::Restore(identifier)
            | BatchedChange::Revert { identifier, .. } => identifier,
            BatchedChange::Delete(deletion) => deletion.identifier,
        }
    }
}

/// Why a batch wasn't made: the change at `place` is refused, or with no
/// place, what the changes come to together.
#[derive(Debug)]
pub struct BatchRefusal {
    pub place: Option<usize>,
    pub error: ServiceError,
}

/// What a batch did (016 unit 3).
#[derive(Debug, Default)]
pub struct BatchOutcome {
    /// The records written, in the order peers need them. None with a
    /// refusal, and none when every change was made already.
    pub written: Vec<String>,
    /// Every change refused. With any, nothing was written.
    pub refused: Vec<BatchRefusal>,
    /// With nothing written and nothing refused: the batch that made these
    /// very changes before, if one batch made them all (a retry).
    pub made_before: Option<String>,
    /// The places of the changes passed over: an entry as it was sent, a
    /// change made already, a new entry the books have.
    pub passed_over: Vec<usize>,
    /// Each new entry the batch enters: its place and its txid. With
    /// nothing staged, the txid it would have.
    pub entered: Vec<(usize, String)>,
    /// Each new entry passed over: its place, and the current version of
    /// the entry the books have for it.
    pub have: Vec<(usize, String)>,
}

/// The accounts an import opens with its entries (017 unit 2): those of them
/// the books don't have are opened in the same commit, before the entries,
/// which are judged as if they were open already.
pub struct ImportedAccounts<'a> {
    pub accounts: Vec<AccountToOpen>,
    /// Signs an `open`, given its id, parents and Lamport time.
    pub sign: &'a dyn Fn(&str, &str, &str) -> Option<String>,
}

/// One entry of an import's approval (025).
pub enum ImportedEntry<'a> {
    /// A new entry, as [`BatchedChange::Add`].
    New {
        input: TransactionInput,
        own: EntryMetadata,
    },
    /// The deleted version `0` of an entry the import wrote, put back as
    /// [`BatchedChange::Restore`] does: deleted by an undo of the import's
    /// approval, and approved again.
    Restore(&'a str),
}

/// What makes a batch an import's (017, 025): the accounts it opens, and
/// the entries its places stand for already, which its new entries are
/// never judged against.
struct Import<'a> {
    accounts: ImportedAccounts<'a>,
    claimed: &'a HashSet<String>,
}

/// What a new entry of a batch comes to.
enum Judged {
    /// The books have it: the entry's current version, and the batch that
    /// entered it, if one did.
    Have {
        current: String,
        batch: Option<String>,
    },
    /// It is to be entered, as this.
    Enter(Transaction),
}

/// What an undo did (016 unit 4).
#[derive(Debug, Default)]
pub struct UndoOutcome {
    /// What the undo's own batch did: its records, or why it wasn't made. A
    /// refusal's place is its entry's place in `undone`.
    pub outcome: BatchOutcome,
    /// The entries the undo set out to put back, by their ids, in the order
    /// of the batch's changes.
    pub undone: Vec<String>,
    /// The entries changed since the batch, left as they are: each one's id
    /// and its version now, none if it is deleted.
    pub changed_since: Vec<(String, Option<String>)>,
}

/// What a change writes, worked out and not yet staged.
struct Planned {
    /// Its records in the order they are staged, each with the one parent it
    /// names, if any.
    records: Vec<(Transaction, Option<String>)>,
    /// What it adds to the balances.
    added: Added,
}

/// What working one change of a batch out came to.
enum Step {
    /// It is kept, to be written with the batch.
    Written,
    /// Nothing to write: the entry is as sent already.
    AsSent,
    /// Nothing to write: the change was made before, from the txid sent, by
    /// this batch if any.
    MadeBefore(Option<String>),
    /// Nothing to write: the books have this new entry already, entered by
    /// this batch if a batch entered it.
    EnteredBefore(Option<String>),
}

/// How a change that is worked out is written.
enum Writing<'m> {
    /// At once, checked against the balance assertions as they stand.
    Now(&'m mut Assertions),
    /// With the rest of its batch, once every change of it is worked out:
    /// nothing in memory changes until then.
    Later(&'m mut Vec<Planned>),
}

/// A bank row to match to an entry (018): what the bank said of it.
#[derive(Debug, Clone, Copy)]
pub struct MatchedRow<'a> {
    /// The row's link: a bank feed's (`plaid-…`) or a statement's
    /// (`bankfile-…`).
    pub link: &'a str,
    /// The ledger account the row is of.
    pub account: &'a str,
    pub amount: &'a Amount,
    /// The bank's date for it.
    pub date: NaiveDate,
    pub description: Option<&'a str>,
    pub payee: Option<&'a str>,
}

/// An entry to delete.
#[derive(Debug, Clone, Copy)]
pub struct Deletion<'a> {
    /// Its current version.
    pub identifier: &'a str,
    /// For an entry from the bank feed: its bank transaction is not to come
    /// back to the bank inbox (unit 4a), which the reversal says.
    pub excluded_from_inbox: bool,
}

/// What an edit did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditOutcome {
    /// The entry's current version.
    pub transaction_identifier: String,
    /// The records written, in the order peers need them. None: the entry was
    /// like that already.
    pub written: Vec<String>,
}

impl LedgerService {
    /// Make `input`, with `own`, the entry whose current version is
    /// `identifier`, in memory only, like [`Self::append_transaction_staged`].
    ///
    /// An edit that changes nothing writes nothing, and neither does one made
    /// already from that version, if it is still the current one: a retry.
    pub fn edit_transaction_staged(
        &mut self,
        identifier: &str,
        input: TransactionInput,
        own: EntryMetadata,
        mut writer: ChangeWriter<'_>,
    ) -> Result<EditOutcome, ServiceError> {
        self.edit_one(identifier, input, own, None, &mut writer)
    }

    /// [`Self::edit_transaction_staged`], written at once against the
    /// assertions it reads itself, or `later` with its batch.
    fn edit_one(
        &mut self,
        identifier: &str,
        input: TransactionInput,
        own: EntryMetadata,
        later: Option<&mut Vec<Planned>>,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<EditOutcome, ServiceError> {
        let version = self.version_to_change(identifier)?.clone();
        if is_voided(&version) {
            return Err(ServiceError::Voided);
        }
        let replacement = Self::own_transaction(input, own, writer.entered())?;
        // Its size before its lines are matched, which costs their number
        // squared; again below, with what it keeps.
        let directive = Directive::Transaction(replacement);
        enforce_resource_limits_as_stamped(&directive, self.stamps_format())?;
        let Directive::Transaction(mut replacement) = directive else {
            unreachable!("constructed as a transaction directly above")
        };
        keep_what_a_client_cannot_send(&version, &mut replacement)?;
        keeps_the_bank_line(&version, &replacement)?;

        let current = self.read_model.current_version(identifier);
        if let Some(indexed) = current.and_then(|current| self.read_model.transaction(current)) {
            let now = &indexed.transaction;
            let made_from = now.metadata.get(REPLACES).map(String::as_str);
            if (current == Some(identifier) || made_from == Some(identifier))
                && is_same_entry(&replacement, now)
            {
                return Ok(EditOutcome {
                    transaction_identifier: indexed.transaction_identifier.clone(),
                    written: Vec::new(),
                });
            }
        }
        self.require_current(identifier)?;
        if let Some(later) = later {
            let mut writing = Writing::Later(later);
            return self.replace(identifier, &version, replacement, &mut writing, writer);
        }
        let accounts = accounts_of([&version, &replacement]);
        let mut assertions = Assertions::on(self, &accounts);
        let mut writing = Writing::Now(&mut assertions);
        self.replace(identifier, &version, replacement, &mut writing, writer)
    }

    /// Write what a change comes to, or keep it for its batch: the txids of
    /// its records either way.
    fn write(
        &mut self,
        mut planned: Planned,
        writing: &mut Writing<'_>,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<Vec<String>, ServiceError> {
        for (record, _) in &mut planned.records {
            self.stamp_identity(&mut record.metadata);
        }
        match writing {
            Writing::Now(assertions) => {
                assertions.check(&planned.added)?;
                let records = planned.records.iter();
                let records: Vec<Directive> = records
                    .map(|(record, _)| Directive::Transaction(record.clone()))
                    .collect();
                (writer.fits)(&records)?;
                let written = self.stage(planned.records, writer)?;
                assertions.keep(&planned.added);
                Ok(written)
            }
            Writing::Later(batch) => {
                let records = planned.records.iter();
                let written = records
                    .map(|(record, _)| {
                        compute_content_identifier(&Directive::Transaction(record.clone()))
                    })
                    .collect();
                batch.push(planned);
                Ok(written)
            }
        }
    }

    /// Stage `records`, each a child of the parent it names: their txids.
    fn stage(
        &mut self,
        records: Vec<(Transaction, Option<String>)>,
        writer: &ChangeWriter<'_>,
    ) -> Result<Vec<String>, ServiceError> {
        let mut written = Vec::with_capacity(records.len());
        for (record, parent) in records {
            let staged = self.stage_own_transaction(record, parent.as_deref(), writer.sign)?;
            written.push(staged.transaction_identifier);
        }
        Ok(written)
    }

    /// Make every one of `changes` or none (016 unit 3), in memory only. Each
    /// is worked out and checked as on its own, with nothing staged; then
    /// what they come to together is checked against the balance assertions
    /// and the room left; and only then are their records staged, all saying
    /// which batch they are of (`writer.batch`).
    ///
    /// A change that changes nothing, or was made already, is passed over; so
    /// is a delete of an entry deleted already as the version sent, whoever
    /// deleted it.
    /// An entry may be named once. An error is a failure while staging, which
    /// shouldn't happen: everything staged and not yet committed is then
    /// taken back, and nothing of the batch is written.
    pub fn change_transactions_staged(
        &mut self,
        changes: Vec<BatchedChange<'_>>,
        writer: ChangeWriter<'_>,
    ) -> Result<BatchOutcome, ServiceError> {
        self.batch(changes, writer, true, None)
    }

    /// Enter an import's entries as one batch (017 unit 2), each new one as
    /// [`BatchedChange::Add`] enters one, opening first those of its accounts
    /// the books don't have; all or none, in memory only. With `stages`
    /// false nothing is staged whatever the answer: what would be refused,
    /// what the books have already, and the txid each entry would get.
    ///
    /// 025: an import's new entry passes over the books' entries alike
    /// whether in the books or deleted, so an import never writes back what
    /// a person deleted; but never over `claimed`, the entries (each by its
    /// first version) the import's other places stand for already: those it
    /// wrote, which are its own, and those the books had for one, which
    /// that one passed over. An entry of `entries` that is
    /// [`ImportedEntry::Restore`] puts back one the import wrote, deleted by
    /// an undo of its approval.
    pub fn import_staged(
        &mut self,
        accounts: ImportedAccounts<'_>,
        entries: Vec<ImportedEntry<'_>>,
        claimed: &HashSet<String>,
        writer: ChangeWriter<'_>,
        stages: bool,
    ) -> Result<BatchOutcome, ServiceError> {
        let changes = entries.into_iter().map(|entry| match entry {
            ImportedEntry::New { input, own } => BatchedChange::Add { input, own },
            ImportedEntry::Restore(identifier) => BatchedChange::Restore(identifier),
        });
        let import = Import { accounts, claimed };
        self.batch(changes.collect(), writer, stages, Some(import))
    }

    /// Why `changes` wouldn't be made as a batch, with nothing staged
    /// whatever the answer: for a caller that refuses one of the batch's
    /// changes itself, and still owes every other refusal. Each refusal's
    /// place is its change's place in `changes`.
    pub fn refusals_of_a_batch(
        &mut self,
        changes: Vec<BatchedChange<'_>>,
        writer: ChangeWriter<'_>,
    ) -> Result<Vec<BatchRefusal>, ServiceError> {
        Ok(self.batch(changes, writer, false, None)?.refused)
    }

    fn batch(
        &mut self,
        changes: Vec<BatchedChange<'_>>,
        mut writer: ChangeWriter<'_>,
        stages: bool,
        import: Option<Import<'_>>,
    ) -> Result<BatchOutcome, ServiceError> {
        let (imported, claimed) = match import {
            Some(Import { accounts, claimed }) => (Some(accounts), Some(claimed)),
            None => (None, None),
        };
        if !writer.batch.is_some_and(is_batch_identifier) {
            return Err(ServiceError::InvalidInput {
                message: "a batch needs an id of 32 lowercase hex digits".to_owned(),
            });
        }
        let mut outcome = BatchOutcome::default();
        // An import's accounts the books don't have: judged, and open for
        // its entries, before any of them is.
        let mut with_them = None;
        let mut to_open = Vec::new();
        let mut opens = Vec::new();
        let sign_open = imported.as_ref().map(|imported| imported.sign);
        let mut named = HashSet::new();
        for account in imported.into_iter().flat_map(|imported| imported.accounts) {
            // Named twice, an account is opened once, as it was first named.
            if !named.insert(account.name.clone()) {
                continue;
            }
            match self.open_as_it_would_be(&account, writer.entered()) {
                Ok(None) => {}
                Ok(Some(open)) => {
                    let directive = Directive::Open(open.clone());
                    let identifier = compute_content_identifier(&directive);
                    let accounts = with_them.get_or_insert_with(|| self.accounts.clone());
                    accounts.record_open(&open, &identifier);
                    opens.push(directive);
                    to_open.push(account);
                }
                Err(error) => outcome.refused.push(BatchRefusal { place: None, error }),
            }
        }
        let mut planned = Vec::new();
        let mut entries = HashSet::new();
        // How many new entries alike the batch has had so far, by what each
        // is: the books' are passed over one for one, and the rest entered.
        let mut entered = HashMap::new();
        // Each new entry's place, with the entries that are or were the same
        // transaction: none of them may be changed by the same batch.
        let mut alike: Vec<(usize, Vec<String>)> = Vec::new();
        // Of each change made already: the batch that made it, if one did.
        let mut made_before: Vec<Option<String>> = Vec::new();
        // Of each new entry the books have: the batch that entered it.
        let mut entered_before: Vec<Option<String>> = Vec::new();
        for (place, change) in changes.into_iter().enumerate() {
            let identifier = change.identifier().to_owned();
            let entry = self.read_model.entry_identifier(&identifier).to_owned();
            let step = if let BatchedChange::Add { input, own } = change {
                let accounts = with_them.as_ref().unwrap_or(&self.accounts);
                let new =
                    Self::own_transaction(input, own, writer.entered()).and_then(|mut new| {
                        writer.mark(&mut new.metadata);
                        self.judge_new(new, &mut entered, accounts, claimed)
                    });
                match new {
                    Err(error) => Err(error),
                    Ok((judged, same)) => {
                        alike.push((place, same));
                        match judged {
                            Judged::Have { current, batch } => {
                                outcome.have.push((place, current));
                                Ok(Step::EnteredBefore(batch))
                            }
                            Judged::Enter(new) => {
                                let made = Planned {
                                    added: added(None, Some(&new)),
                                    records: vec![(new, None)],
                                };
                                let mut later = Writing::Later(&mut planned);
                                self.write(made, &mut later, &mut writer)
                                    .map(|mut written| {
                                        outcome.entered.push((place, written.remove(0)));
                                        Step::Written
                                    })
                            }
                        }
                    }
                }
            } else if entries.insert(entry) {
                self.plan(change, &mut planned, &mut writer)
            } else {
                Err(ServiceError::InvalidInput {
                    message: "this entry is named twice in the batch".to_owned(),
                })
            };
            match step {
                Ok(Step::Written) => {}
                Ok(Step::AsSent) => outcome.passed_over.push(place),
                Ok(Step::MadeBefore(made)) => {
                    outcome.passed_over.push(place);
                    made_before.push(made);
                }
                Ok(Step::EnteredBefore(made)) => {
                    outcome.passed_over.push(place);
                    entered_before.push(made);
                }
                Err(error) => outcome.refused.push(BatchRefusal {
                    place: Some(place),
                    error,
                }),
            }
        }
        // A new entry beside a change to an entry that is the same
        // transaction: which the books should end with can't be told.
        for (place, same) in alike {
            if same.iter().any(|entry| entries.contains(entry)) {
                outcome.refused.push(BatchRefusal {
                    place: Some(place),
                    error: ServiceError::InvalidInput {
                        message: "this batch also changes an entry that is this same transaction"
                            .to_owned(),
                    },
                });
            }
        }
        outcome.refused.sort_by_key(|refusal| refusal.place);
        if !outcome.refused.is_empty() {
            return Ok(outcome);
        }
        if !stages {
            return Ok(outcome);
        }
        if planned.is_empty() {
            outcome.made_before = self.made_before(&made_before, &entered_before);
            return Ok(outcome);
        }
        // Together: moving an amount from one entry to another passes.
        let mut together = Added::new();
        let mut records = Vec::new();
        for change in &planned {
            for (key, sums) in &change.added {
                let held: &mut Vec<(NaiveDate, ExactAmount)> =
                    together.entry(key.clone()).or_default();
                for (date, sum) in sums {
                    match held.iter_mut().find(|(other, _)| other == date) {
                        Some((_, total)) => *total = total.plus(*sum),
                        None => held.push((*date, *sum)),
                    }
                }
            }
            let written = change.records.iter();
            records.extend(written.map(|(record, _)| Directive::Transaction(record.clone())));
        }
        let accounts = together
            .keys()
            .map(|(account, _)| account.clone())
            .collect();
        records.extend(opens);
        let steps = u64::try_from(records.len()).unwrap_or(u64::MAX);
        let fits = Assertions::on(self, &accounts)
            .check(&together)
            .and_then(|()| (writer.fits)(&records))
            .and_then(|()| self.stamp_in(steps).map(|_| ()));
        if let Err(error) = fits {
            outcome.refused.push(BatchRefusal { place: None, error });
            return Ok(outcome);
        }
        // An import's accounts first, so every entry finds its own open.
        for account in to_open {
            let sign = sign_open.unwrap_or(&|_, _, _| None);
            let opened = self.open_account_staged_by(
                account.name,
                account.date,
                account.currencies,
                account.fields,
                writer.entered(),
                sign,
            );
            match opened {
                Ok(written) => outcome.written.push(written),
                Err(error) => {
                    self.discard_staged_writes();
                    return Err(error);
                }
            }
        }
        for (place, change) in planned.into_iter().enumerate() {
            let staged = self.stage(change.records, &writer);
            #[cfg(test)]
            let staged = staging_fault::at(place, staged);
            #[cfg(not(test))]
            let _ = place;
            match staged {
                Ok(written) => outcome.written.extend(written),
                Err(error) => {
                    self.discard_staged_writes();
                    return Err(error);
                }
            }
        }
        Ok(outcome)
    }

    /// Undo the batch `batch` (016 unit 4), in memory only: each entry it
    /// changed that is still as it left it goes back to what it was before,
    /// as one batch (`writer.batch`) whose records say which batch they undo.
    /// An edit is undone by an edit back, a void by a restore, a delete by a
    /// restore, a restore of a deleted entry by a delete that says what the
    /// delete before it said, and a restore of a voided entry by its void.
    ///
    /// An entry changed since is left as it is and listed (`changed_since`),
    /// with its version now. `may_delete` is asked for each delete the undo
    /// would make, with whether it keeps the bank transaction out of the
    /// inbox: the node refuses one that couldn't go back to it. What is left
    /// to undo is made all or none, as any batch: a refusal among it is in
    /// the outcome's `refused`, by its place in `undone`.
    pub fn undo_batch_staged(
        &mut self,
        batch: &str,
        may_delete: &dyn Fn(&str, bool) -> bool,
        writer: ChangeWriter<'_>,
    ) -> Result<UndoOutcome, ServiceError> {
        if writer.undoes != Some(batch) {
            return Err(ServiceError::InvalidInput {
                message: "an undo's records say which batch they undo".to_owned(),
            });
        }
        let Some(made) = self.read_model.batch(batch) else {
            return Err(ServiceError::NoSuchBatch {
                batch: batch.chars().take(64).collect(),
            });
        };
        // What undoes each change still to undo, with the txid it names.
        enum Undo {
            Revert { current: String, to: String },
            Restore(String),
            Delete { current: String, excluded: bool },
        }
        let mut undone = Vec::new();
        let mut steps = Vec::new();
        let mut changed_since = Vec::new();
        let mut refused_before = Vec::new();
        for change in &made.changes {
            let entry = self.read_model.entry_identifier(change.from).to_owned();
            if !self.read_model.is_as_left_by(change) {
                let current = self.read_model.current_version(change.from);
                changed_since.push((entry, current.map(str::to_owned)));
                continue;
            }
            let step = match (change.kind, change.to) {
                (ChangeKind::Deleted, _) | (ChangeKind::Voided, None) => {
                    Undo::Restore(change.from.to_owned())
                }
                (ChangeKind::Voided, Some(voided)) => Undo::Restore(voided.to_owned()),
                // A restore of a deleted entry is the version it made, as an
                // entry the batch entered is: undone by a delete.
                (
                    ChangeKind::Restored | ChangeKind::PostedAgain | ChangeKind::Added,
                    Some(made),
                ) if change.record == made => {
                    let delete = self.version_to_change(made)?.metadata.get(FOLLOWS);
                    let delete = delete.and_then(|delete| self.read_model.transaction(delete));
                    let excluded = delete.is_some_and(|delete| {
                        let said = delete.transaction.metadata.get(EXCLUDED_FROM_INBOX);
                        said.is_some_and(|said| said == "true")
                    });
                    if !may_delete(made, excluded) {
                        refused_before.push(BatchRefusal {
                            place: Some(undone.len()),
                            error: ServiceError::BankNotConnected,
                        });
                    }
                    Undo::Delete {
                        current: made.to_owned(),
                        excluded,
                    }
                }
                (_, Some(made)) => Undo::Revert {
                    current: made.to_owned(),
                    to: change.from.to_owned(),
                },
                (_, None) => continue,
            };
            undone.push(entry);
            steps.push(step);
        }
        let changes = steps.iter().map(|step| match step {
            Undo::Revert { current, to } => BatchedChange::Revert {
                identifier: current,
                to,
            },
            Undo::Restore(identifier) => BatchedChange::Restore(identifier),
            Undo::Delete { current, excluded } => BatchedChange::Delete(Deletion {
                identifier: current,
                excluded_from_inbox: *excluded,
            }),
        });
        let changes: Vec<BatchedChange<'_>> = changes.collect();
        let mut outcome = if refused_before.is_empty() {
            self.batch(changes, writer, true, None)?
        } else {
            self.batch(changes, writer, false, None)?
        };
        refused_before.append(&mut outcome.refused);
        outcome.refused = refused_before;
        outcome.refused.sort_by_key(|refusal| refusal.place);
        Ok(UndoOutcome {
            outcome,
            undone,
            changed_since,
        })
    }

    /// Judge a new entry of a batch (017), against `accounts`: the books', or
    /// those with an import's own open. The books' entries that are the same
    /// transaction are passed over one for one, by `entered`, which counts
    /// those alike the batch has had; the rest are to be entered. Also, each
    /// entry that is or was the same transaction.
    ///
    /// For an import (`claimed`, 025), a deleted entry alike counts as had
    /// too, and those its other places stand for already don't count at all.
    fn judge_new(
        &self,
        mut entry: Transaction,
        entered: &mut HashMap<[u8; 32], usize>,
        accounts: &AccountState,
        claimed: Option<&HashSet<String>>,
    ) -> Result<(Judged, Vec<String>), ServiceError> {
        let mut alike = self.read_model.entries_alike(&entry);
        if let Some(claimed) = claimed {
            alike.retain(|(held, _)| !claimed.contains(&held.transaction_identifier));
        }
        let same: Vec<String> = alike
            .iter()
            .map(|(held, _)| held.transaction_identifier.clone())
            .collect();
        let counts = |live: bool| live || claimed.is_some();
        let mut had = alike.iter().filter(|(_, live)| counts(*live));
        // The books' entries alike are passed over one for one: a file with
        // two payments alike, into books that have one, enters one.
        let before = entered.entry(crate::hash::own_digest(&entry)).or_insert(0);
        *before += 1;
        if let Some((held, _)) = had.nth(*before - 1) {
            let keys = &held.transaction.metadata;
            let batch = keys.get(BATCH).filter(|_| !keys.contains_key(REPLACES));
            let first = &held.transaction_identifier;
            // A deleted one by its first version: the import shows it by the
            // version deleted (025).
            let current = self.read_model.current_version(first).unwrap_or(first);
            let have = Judged::Have {
                current: current.to_owned(),
                batch: batch.cloned(),
            };
            return Ok((have, same));
        }
        // The second of two alike that this batch enters says which it is,
        // or the two would be one record.
        let copy = *before - alike.iter().filter(|(_, live)| counts(*live)).count();
        if copy > 1 {
            entry.metadata.insert(COPY.to_owned(), copy.to_string());
        }
        let entry = self.resolve_own_transaction_on(entry, accounts)?;
        Ok((Judged::Enter(entry), same))
    }

    /// The batch a call with nothing to write is the retry of: the one batch
    /// that made every change of it made before, and entered every new entry
    /// of it that a batch entered, if those are all that batch made. New
    /// entries the books had from elsewhere don't count either way.
    fn made_before(
        &self,
        made_before: &[Option<String>],
        entered_before: &[Option<String>],
    ) -> Option<String> {
        let names = |batch: &str| {
            let made = made_before.iter().chain(entered_before);
            made.filter(|made| made.as_deref() == Some(batch)).count()
        };
        let whole = |batch: &&String| {
            let all = self.read_model.batch(batch);
            all.is_some_and(|all| all.changes.len() == names(batch))
        };
        // Every change made before names one batch, or none was.
        let mut changed = made_before.iter();
        let first = changed.next();
        if let Some(first) = first {
            let first = first.as_ref()?;
            let one_batch = changed.all(|made| made.as_ref() == Some(first));
            return one_batch.then_some(first).filter(whole).cloned();
        }
        // Only new entries: the one batch whose entries these all are.
        let mut batches: Vec<&String> = entered_before.iter().flatten().collect();
        batches.sort_unstable();
        batches.dedup();
        let mut whole_batches = batches.into_iter().filter(whole);
        let only = whole_batches.next()?;
        whole_batches.next().is_none().then(|| only.clone())
    }

    /// Work one change of a batch out into `planned`.
    fn plan(
        &mut self,
        change: BatchedChange<'_>,
        planned: &mut Vec<Planned>,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<Step, ServiceError> {
        let sent = change.identifier().to_owned();
        let made = match change {
            BatchedChange::Edit {
                identifier,
                input,
                own,
            } => self.edit_one(identifier, input, own, Some(planned), writer)?,
            BatchedChange::Void(identifier) => {
                self.void_one(identifier, &mut Writing::Later(planned), writer)?
            }
            BatchedChange::Restore(identifier) => {
                self.restore_one(identifier, &mut Writing::Later(planned), writer)?
            }
            // A new entry is worked out by its batch, which counts those
            // alike.
            BatchedChange::Add { .. } => {
                return Err(ServiceError::InvalidInput {
                    message: "a new entry is entered by its batch".to_owned(),
                });
            }
            BatchedChange::Revert { identifier, to } => {
                let version = self.version_to_change(identifier)?.clone();
                self.require_current(identifier)?;
                let earlier = self.version_to_change(to)?;
                let as_it_was = self.as_now(earlier, writer)?;
                let mut writing = Writing::Later(planned);
                self.replace(identifier, &version, as_it_was, &mut writing, writer)?
            }
            BatchedChange::Delete(deletion) => {
                let deleted = self.delete_one(deletion, &mut Writing::Later(planned), writer);
                let Err(ServiceError::NotCurrent { current: None }) = deleted else {
                    return deleted.map(|_| Step::Written);
                };
                // Deleted already, as this very version: a retry.
                let refused = Err(ServiceError::NotCurrent { current: None });
                return match self.standing(deletion.identifier)? {
                    Standing::Deleted { version, delete } if version == deletion.identifier => {
                        Ok(Step::MadeBefore(self.batch_of(&delete)))
                    }
                    _ => refused,
                };
            }
        };
        if !made.written.is_empty() {
            return Ok(Step::Written);
        }
        // The entry as it is, sent as it is; or made from the txid sent.
        if made.transaction_identifier == sent {
            return Ok(Step::AsSent);
        }
        Ok(Step::MadeBefore(
            self.batch_of(&made.transaction_identifier),
        ))
    }

    /// The batch the record `identifier` says it is of.
    fn batch_of(&self, identifier: &str) -> Option<String> {
        let record = self.read_model.transaction(identifier)?;
        record.transaction.metadata.get(BATCH).cloned()
    }

    /// Make `replacement` the next version of the entry whose current version
    /// is `version`, with the txid `identifier`: the replacement and then the
    /// reversal of `version`, both checked before either is staged.
    fn replace(
        &mut self,
        identifier: &str,
        version: &Transaction,
        mut replacement: Transaction,
        writing: &mut Writing<'_>,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<EditOutcome, ServiceError> {
        // The reversal is stamped right after the replacement.
        self.stamp_in(2)?;
        let order = self.next_stamp()?;
        writer.mark(&mut replacement.metadata);
        let keys = &mut replacement.metadata;
        keys.insert(REPLACES.to_owned(), identifier.to_owned());
        keys.insert(EDIT_ORDER.to_owned(), order.to_string());
        let mut replacement = self.resolve_own_transaction(replacement)?;
        self.stamp_identity(&mut replacement.metadata);
        let replaced_by = compute_content_identifier(&Directive::Transaction(replacement.clone()));
        let reversal = self.reversal(identifier, version, Some(&replaced_by), false, writer)?;

        let planned = Planned {
            added: added(Some(version), Some(&replacement)),
            // The replacement is the reversal's only parent, so a peer never
            // takes the reversal without it.
            records: vec![(replacement, None), (reversal, Some(replaced_by.clone()))],
        };
        let written = self.write(planned, writing, writer)?;
        Ok(EditOutcome {
            transaction_identifier: replaced_by,
            written,
        })
    }

    /// Void the entries whose current versions are `identifiers`, each on its
    /// own (016): an edit whose new version keeps everything but the amounts,
    /// which are zero, with no cost or price, and says so ([`VOIDED`]). In
    /// memory only, like [`Self::delete_transactions_staged`].
    ///
    /// An entry from the bank feed isn't voided: the bank says the money
    /// moved. A void made already from that version writes nothing.
    pub fn void_transactions_staged(
        &mut self,
        identifiers: &[&str],
        mut writer: ChangeWriter<'_>,
    ) -> Vec<Result<EditOutcome, ServiceError>> {
        let versions = identifiers
            .iter()
            .filter_map(|identifier| self.version_to_change(identifier).ok());
        let accounts = accounts_of(versions);
        let mut assertions = Assertions::on(self, &accounts);
        let mut writing = Writing::Now(&mut assertions);
        identifiers
            .iter()
            .map(|identifier| self.void_one(identifier, &mut writing, &mut writer))
            .collect()
    }

    fn void_one(
        &mut self,
        identifier: &str,
        writing: &mut Writing<'_>,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<EditOutcome, ServiceError> {
        let version = self.version_to_change(identifier)?.clone();
        let current = self.read_model.current_version(identifier);
        if let Some(indexed) = current.and_then(|current| self.read_model.transaction(current)) {
            let now = &indexed.transaction;
            let made_from = now.metadata.get(REPLACES).map(String::as_str);
            // A retry: the void of that very version is the last change.
            if made_from == Some(identifier) && is_voided(now) && !is_voided(&version) {
                return Ok(EditOutcome {
                    transaction_identifier: indexed.transaction_identifier.clone(),
                    written: Vec::new(),
                });
            }
        }
        self.require_current(identifier)?;
        if is_voided(&version) {
            return Err(ServiceError::Voided);
        }
        if is_from_the_bank_feed(&version) {
            return Err(ServiceError::NotVoidable);
        }
        let mut voided = self.as_now(&version, writer)?;
        voided.metadata.insert(VOIDED.to_owned(), "true".to_owned());
        // Every line has its amount: one typed without is given it when the
        // file is read.
        for line in &mut voided.postings {
            let Some(amount) = &mut line.amount else {
                return Err(ServiceError::NotEditable {
                    reason: "A line of this entry has no amount, so it can't be voided",
                });
            };
            amount.number = rust_decimal::Decimal::ZERO;
            line.cost = None;
            line.price = None;
        }
        self.replace(identifier, &version, voided, writing, writer)
    }

    /// Match bank rows to entries the books have (018), each on its own: an
    /// edit whose new version has the row's link, and on the line the row
    /// is, what says so and what the bank said of it ([`BANK_LINE_KEYS`]).
    /// Nothing else of the entry changes: its date, its amounts, its words.
    /// In memory only, like [`Self::void_transactions_staged`].
    ///
    /// The line is the first on the row's account, of its amount and
    /// currency, that isn't a bank row's already; with none, refused. A
    /// match made already from that version writes nothing.
    pub fn match_bank_rows_staged(
        &mut self,
        matches: &[(&str, MatchedRow<'_>)],
        mut writer: ChangeWriter<'_>,
    ) -> Vec<Result<EditOutcome, ServiceError>> {
        let versions = matches
            .iter()
            .filter_map(|(identifier, _)| self.version_to_change(identifier).ok());
        let accounts = accounts_of(versions);
        let mut assertions = Assertions::on(self, &accounts);
        let mut writing = Writing::Now(&mut assertions);
        matches
            .iter()
            .map(|(identifier, row)| self.match_one(identifier, row, &mut writing, &mut writer))
            .collect()
    }

    fn match_one(
        &mut self,
        identifier: &str,
        row: &MatchedRow<'_>,
        writing: &mut Writing<'_>,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<EditOutcome, ServiceError> {
        let version = self.version_to_change(identifier)?.clone();
        let is_matched = |entry: &Transaction| {
            let mut lines = bank_lines(entry).into_iter();
            lines.any(|line| line.matched && line.link == row.link)
        };
        let current = self.read_model.current_version(identifier);
        if let Some(indexed) = current.and_then(|current| self.read_model.transaction(current)) {
            let now = &indexed.transaction;
            let made_from = now.metadata.get(REPLACES).map(String::as_str);
            // A retry: the match is the last change, or the entry has it.
            let of_this = current == Some(identifier) || made_from == Some(identifier);
            if of_this && is_matched(now) {
                return Ok(EditOutcome {
                    transaction_identifier: indexed.transaction_identifier.clone(),
                    written: Vec::new(),
                });
            }
        }
        self.require_current(identifier)?;
        if is_voided(&version) {
            return Err(ServiceError::Voided);
        }
        // 023: a bank row dated in a closed period waits, matched or not.
        self.refuse_if_closed(row.date)?;
        let place = matching_line(&version, row.account, row.amount);
        let place = place.ok_or(ServiceError::NoMatchingLine)?;

        let mut matched = self.as_now(&version, writer)?;
        matched.links.push(row.link.to_owned());
        let keys = &mut matched.postings[place].metadata;
        keys.retain(|key, _| !BANK_LINE_KEYS.contains(&key.as_str()));
        keys.insert(BANK_ROW.to_owned(), row.link.to_owned());
        keys.insert(BANK_DATE.to_owned(), row.date.to_string());
        let words = [(BANK_DESCRIPTION, row.description), (BANK_PAYEE, row.payee)];
        for (key, value) in words {
            if let Some(value) = value.filter(|value| !value.is_empty()) {
                keys.insert(key.to_owned(), value.to_owned());
            }
        }
        self.replace(identifier, &version, matched, writing, writer)
    }

    /// Take matches off entries (018 unit 2), each on its own: an edit whose
    /// new version has neither the row's `link` nor, on the line the row
    /// was, what said so ([`BANK_LINE_KEYS`]). Nothing else of the entry
    /// changes. In memory only, like [`Self::match_bank_rows_staged`].
    ///
    /// Only a match comes off: the row an entry was booked from is the
    /// entry, which is deleted to send it back. One taken off already from
    /// that version writes nothing.
    pub fn unmatch_bank_rows_staged(
        &mut self,
        matches: &[(&str, &str)],
        mut writer: ChangeWriter<'_>,
    ) -> Vec<Result<EditOutcome, ServiceError>> {
        let versions = matches
            .iter()
            .filter_map(|(identifier, _)| self.version_to_change(identifier).ok());
        let accounts = accounts_of(versions);
        let mut assertions = Assertions::on(self, &accounts);
        let mut writing = Writing::Now(&mut assertions);
        matches
            .iter()
            .map(|(identifier, link)| self.unmatch_one(identifier, link, &mut writing, &mut writer))
            .collect()
    }

    fn unmatch_one(
        &mut self,
        identifier: &str,
        link: &str,
        writing: &mut Writing<'_>,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<EditOutcome, ServiceError> {
        let version = self.version_to_change(identifier)?.clone();
        let matched_at = |entry: &Transaction| {
            let mut lines = bank_lines(entry).into_iter();
            let line = lines.find(|line| line.matched && line.link == link);
            line.map(|line| line.place)
        };
        let has_link = |entry: &Transaction| entry.links.iter().any(|held| held == link);
        let place = matched_at(&version);
        let current = self.read_model.current_version(identifier);
        if let Some(indexed) = current.and_then(|current| self.read_model.transaction(current)) {
            let now = &indexed.transaction;
            let made_from = now.metadata.get(REPLACES).map(String::as_str);
            // A retry: the match came off that very version by the last
            // change.
            if place.is_some() && made_from == Some(identifier) && !has_link(now) {
                return Ok(EditOutcome {
                    transaction_identifier: indexed.transaction_identifier.clone(),
                    written: Vec::new(),
                });
            }
        }
        self.require_current(identifier)?;
        let place = place.ok_or(ServiceError::NotMatched)?;
        let mut unmatched = self.as_now(&version, writer)?;
        leave_bank_row(&mut unmatched, link, Some(place));
        self.replace(identifier, &version, unmatched, writing, writer)
    }

    /// `version` as this change enters it again: its lines and its own keys,
    /// by who makes the change and when.
    fn as_now(
        &self,
        version: &Transaction,
        writer: &ChangeWriter<'_>,
    ) -> Result<Transaction, ServiceError> {
        let mut metadata = entered_by_metadata(writer.entered_by)?;
        let own = own_keys(&version.metadata);
        metadata.extend(own.map(|(key, value)| (key.clone(), value.clone())));
        let at = writer.corrected_at.to_owned();
        metadata.insert(crate::access_record::ENTERED_AT.to_owned(), at);
        if is_voided(version) {
            metadata.insert(VOIDED.to_owned(), "true".to_owned());
        }
        Ok(Transaction {
            metadata,
            ..version.clone()
        })
    }

    /// Delete the entries whose current versions are `identifiers`, each on
    /// its own, in memory only: the txid of each one's reversal, or why it is
    /// refused.
    pub fn delete_transactions_staged(
        &mut self,
        deletions: &[Deletion<'_>],
        mut writer: ChangeWriter<'_>,
    ) -> Vec<Result<String, ServiceError>> {
        let versions = deletions
            .iter()
            .filter_map(|deletion| self.version_to_change(deletion.identifier).ok());
        let accounts = accounts_of(versions);
        // Read once for them all, then kept up with each delete.
        let mut assertions = Assertions::on(self, &accounts);
        let mut writing = Writing::Now(&mut assertions);
        deletions
            .iter()
            .map(|deletion| self.delete_one(*deletion, &mut writing, &mut writer))
            .collect()
    }

    fn delete_one(
        &mut self,
        deletion: Deletion<'_>,
        writing: &mut Writing<'_>,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<String, ServiceError> {
        let identifier = deletion.identifier;
        let version = self.version_to_change(identifier)?.clone();
        self.require_current(identifier)?;
        let excluded = deletion.excluded_from_inbox && is_from_the_bank_feed(&version);
        let reversal = self.reversal(identifier, &version, None, excluded, writer)?;
        let planned = Planned {
            added: added(Some(&version), None),
            records: vec![(reversal, None)],
        };
        let mut written = self.write(planned, writing, writer)?;
        Ok(written.remove(0))
    }

    /// Post `input`, with `own`, as the next version of the deleted entry
    /// `identifier` is a version of (unit 4a): an entry from the bank feed,
    /// booked again from the bank inbox. It is made from the version deleted
    /// and follows that delete, so it continues the entry: the same id, and
    /// its history says so. In memory only, like [`Self::edit_transaction_staged`].
    pub fn post_again_staged(
        &mut self,
        identifier: &str,
        input: TransactionInput,
        own: EntryMetadata,
        writer: ChangeWriter<'_>,
    ) -> Result<EditOutcome, ServiceError> {
        let (deleted, delete) = match self.standing(identifier)? {
            Standing::Current(current) => {
                return Err(ServiceError::NotCurrent {
                    current: Some(current),
                });
            }
            Standing::Deleted { version, delete } => (version, delete),
            Standing::Neither => {
                return Err(ServiceError::NotEditable {
                    reason: "Only a deleted entry can be posted again",
                });
            }
        };
        let version = self.version_to_change(&deleted)?.clone();
        if !is_from_the_bank_feed(&version) {
            return Err(ServiceError::NotEditable {
                reason: "Only an entry from the bank feed can be posted again",
            });
        }
        let posted = Self::own_transaction(input, own, writer.entered())?;
        // 018 unit 3: with the links of the rows the entry was booked from,
        // which it continues. A row that was matched to it isn't the
        // entry's own: it is back in the inbox by itself, and stays off.
        let mut booked: Vec<&str> = bank_lines(&version)
            .into_iter()
            .filter(|line| !line.matched)
            .map(|line| line.link)
            .collect();
        booked.sort_unstable();
        if bank_links(&posted) != booked {
            return Err(ServiceError::BankLineChanged);
        }
        let order = self.next_stamp()?;
        let mut posted = posted;
        let keys = &mut posted.metadata;
        keys.insert(REPLACES.to_owned(), deleted);
        keys.insert(FOLLOWS.to_owned(), delete.clone());
        keys.insert(EDIT_ORDER.to_owned(), order.to_string());
        keys.insert(CORRECTED_AT.to_owned(), writer.corrected_at.to_owned());
        let posted = self.resolve_own_transaction(posted)?;
        let record = Directive::Transaction(posted.clone());
        let accounts = accounts_of([&posted]);
        Assertions::on(self, &accounts).check(&added(None, Some(&posted)))?;
        (writer.fits)(std::slice::from_ref(&record))?;
        // Its parent the delete, so a peer never takes it without that.
        let outcome = self.stage_own_transaction(posted, Some(&delete), writer.sign)?;
        let written = if outcome.already_existed {
            Vec::new()
        } else {
            vec![outcome.transaction_identifier.clone()]
        };
        Ok(EditOutcome {
            transaction_identifier: outcome.transaction_identifier,
            written,
        })
    }

    /// Bring back the deleted entries `identifiers` are versions of, each on
    /// its own, as it was deleted (016): the same entry, whose next version
    /// has the deleted one's content and follows the delete, as one posted
    /// again does. In memory only, like [`Self::delete_transactions_staged`].
    ///
    /// A voided entry in the books is named by its current version, and comes
    /// back as it was before the void.
    ///
    /// A restore made already, sent again with the version it was made from
    /// (the one deleted, or the voided one), writes nothing while that restore
    /// is the entry's last change.
    pub fn restore_transactions_staged(
        &mut self,
        identifiers: &[&str],
        mut writer: ChangeWriter<'_>,
    ) -> Vec<Result<EditOutcome, ServiceError>> {
        // What each brings back: the version deleted, or the one before a void.
        let back = identifiers.iter().filter_map(|identifier| {
            let version = match self.standing(identifier).ok()? {
                Standing::Deleted { version, .. } => version,
                Standing::Current(current) => {
                    let now = self.version_to_change(&current).ok()?;
                    return self.before_the_void(now).map(|(_, before)| before.clone());
                }
                Standing::Neither => return None,
            };
            self.version_to_change(&version).ok().cloned()
        });
        let back: Vec<Transaction> = back.collect();
        let accounts = accounts_of(&back);
        // Read once for them all, then kept up with each restore.
        let mut assertions = Assertions::on(self, &accounts);
        let mut writing = Writing::Now(&mut assertions);
        identifiers
            .iter()
            .map(|identifier| self.restore_one(identifier, &mut writing, &mut writer))
            .collect()
    }

    fn restore_one(
        &mut self,
        identifier: &str,
        writing: &mut Writing<'_>,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<EditOutcome, ServiceError> {
        let (deleted, delete) = match self.standing(identifier)? {
            Standing::Current(current) => {
                return self.restore_voided(identifier, current, writing, writer);
            }
            Standing::Deleted { version, delete } => (version, delete),
            Standing::Neither => {
                return Err(ServiceError::NotEditable {
                    reason: "Only a deleted or a voided entry can be restored",
                });
            }
        };
        let version = self.version_to_change(&deleted)?.clone();
        let order = self.next_stamp()?;
        let mut restored = self.as_now(&version, writer)?;
        // 018 unit 2: a bank row another entry has by now is that entry's.
        // This one comes back without it, as an entry with no word of the
        // bank; the person sees both, and deletes the one too many.
        let lines = bank_lines(&version);
        for line in lines {
            if self.read_model.has_link(line.link) {
                let place = line.matched.then_some(line.place);
                leave_bank_row(&mut restored, line.link, place);
            }
        }
        restored.metadata.extend([
            (REPLACES.to_owned(), deleted.clone()),
            (FOLLOWS.to_owned(), delete.clone()),
            (RESTORES.to_owned(), deleted),
            (EDIT_ORDER.to_owned(), order.to_string()),
            (CORRECTED_AT.to_owned(), writer.corrected_at.to_owned()),
        ]);
        writer.mark(&mut restored.metadata);
        // As it would be entered now: an account closed since refuses it.
        let restored = self.resolve_own_transaction(restored)?;
        let planned = Planned {
            added: added(None, Some(&restored)),
            // Its parent the delete, so a peer never takes it without that.
            records: vec![(restored, Some(delete))],
        };
        let written = self.write(planned, writing, writer)?;
        Ok(EditOutcome {
            transaction_identifier: written[0].clone(),
            written,
        })
    }

    /// Restore the entry in the books as `current`, if it is voided: an edit
    /// back to the version the void replaced, which the new version names
    /// ([`RESTORES`]). `identifier` is the txid sent.
    fn restore_voided(
        &mut self,
        identifier: &str,
        current: String,
        writing: &mut Writing<'_>,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<EditOutcome, ServiceError> {
        let now = self.version_to_change(&current)?.clone();
        let made_from = now.metadata.get(REPLACES).map(String::as_str);
        // A retry: the restore from that very version is the last change.
        if now.metadata.contains_key(RESTORES) && made_from == Some(identifier) {
            return Ok(EditOutcome {
                transaction_identifier: current,
                written: Vec::new(),
            });
        }
        if !is_voided(&now) {
            return Err(ServiceError::NotRestorable { current });
        }
        // Only its current version names a voided entry to restore: an older
        // txid may be the late retry of the restore that brought it back
        // voided, which must not bring its amounts back too.
        if identifier != current {
            return Err(ServiceError::NotCurrent {
                current: Some(current),
            });
        }
        let Some((target, before)) = self.before_the_void(&now) else {
            return Err(ServiceError::NotEditable {
                reason: "This voided entry's version before the void isn't held",
            });
        };
        let mut restored = self.as_now(before, writer)?;
        restored
            .metadata
            .insert(RESTORES.to_owned(), target.to_owned());
        self.replace(&current, &now, restored, writing, writer)
    }

    /// The version the voided entry `now` had before it was voided, with its
    /// txid. A voided entry deleted and restored is voided still, so it may
    /// be further back than the version before.
    fn before_the_void<'a>(&'a self, now: &'a Transaction) -> Option<(&'a str, &'a Transaction)> {
        let mut before = now;
        loop {
            let older = before.metadata.get(REPLACES)?;
            before = self.version_to_change(older).ok()?;
            if !is_voided(before) {
                return Some((older, before));
            }
        }
    }

    /// Where the entry `identifier` is a version of stands: in the books, or
    /// deleted, and by which delete of which version.
    fn standing(&self, identifier: &str) -> Result<Standing, ServiceError> {
        let Some(history) = self.read_model.history(identifier) else {
            return Err(ServiceError::NoSuchTransaction {
                identifier: identifier.to_owned(),
            });
        };
        if let Some(current) = history.current {
            return Ok(Standing::Current(current.to_owned()));
        }
        let is_delete = |change: &&crate::corrections::Change<'_>| {
            change.applied && change.kind == ChangeKind::Deleted
        };
        let delete = history.changes.iter().rev().find(is_delete);
        Ok(
            delete.map_or(Standing::Neither, |delete| Standing::Deleted {
                version: delete.from.to_owned(),
                delete: delete.record.to_owned(),
            }),
        )
    }

    /// The record `identifier`, if it can be a version of an entry.
    fn version_to_change(&self, identifier: &str) -> Result<&Transaction, ServiceError> {
        let Some(Directive::Transaction(version)) = self.dag.get(identifier) else {
            return Err(ServiceError::NoSuchTransaction {
                identifier: identifier.to_owned(),
            });
        };
        if version.metadata.contains_key(REVERSES) {
            return Err(ServiceError::NotEditable {
                reason: "This is the reversal of an entry, which can't be changed",
            });
        }
        Ok(version)
    }

    fn require_current(&self, identifier: &str) -> Result<(), ServiceError> {
        match self.read_model.current_version(identifier) {
            Some(current) if current == identifier => Ok(()),
            current => Err(ServiceError::NotCurrent {
                current: current.map(str::to_owned),
            }),
        }
    }

    /// The reversal of `version`, as it will be stored but for its envelope.
    /// It also settles the versions a conflict left live beside it, the latest
    /// [`MAXIMUM_SETTLED`].
    fn reversal(
        &self,
        identifier: &str,
        version: &Transaction,
        replaced_by: Option<&str>,
        excluded_from_inbox: bool,
        writer: &ChangeWriter<'_>,
    ) -> Result<Transaction, ServiceError> {
        let others = self.read_model.others_live(identifier);
        let settles: Vec<String> = others.take(MAXIMUM_SETTLED).map(str::to_owned).collect();
        let at = writer.corrected_at;
        // 023: the version taken away, dated in a closed period.
        self.refuse_if_closed(version.date)?;
        let mut reversal = reversal_of(version, identifier, replaced_by, &settles, at);
        if replaced_by.is_none() {
            let order = self.next_stamp()?.to_string();
            reversal.metadata.insert(EDIT_ORDER.to_owned(), order);
        }
        if excluded_from_inbox {
            let excluded = (EXCLUDED_FROM_INBOX.to_owned(), "true".to_owned());
            reversal.metadata.extend([excluded]);
        }
        let entered_by = entered_by_metadata(writer.entered_by)?;
        reversal.metadata.extend(entered_by);
        writer.mark(&mut reversal.metadata);
        self.stamp_identity(&mut reversal.metadata);
        let directive = Directive::Transaction(reversal);
        enforce_resource_limits_as_stamped(&directive, self.stamps_format())?;
        enforce_economic_bean_limit(&directive)?;
        let Directive::Transaction(reversal) = directive else {
            unreachable!("constructed as a transaction directly above")
        };
        // As peers judge it: an account closed since doesn't stop the change.
        Ok(validate_transaction_as_data(&reversal, &self.accounts)?)
    }
}

/// Where an entry stands.
enum Standing {
    /// In the books, as this version.
    Current(String),
    /// Deleted: the version deleted, and the delete that took effect.
    Deleted { version: String, delete: String },
    /// Neither: no version of it counts, and no delete made it so.
    Neither,
}

fn accounts_of<'a>(entries: impl IntoIterator<Item = &'a Transaction>) -> HashSet<String> {
    let postings = entries.into_iter().flat_map(|entry| &entry.postings);
    postings.map(|posting| posting.account.clone()).collect()
}

/// The keys of an entry or a line that the node doesn't write.
fn own_keys(metadata: &Metadata) -> impl Iterator<Item = (&String, &String)> {
    metadata
        .iter()
        .filter(|(key, _)| !crate::access_record::is_node_key(key))
}

fn is_client_key((key, _): &(&String, &String)) -> bool {
    key.starts_with(CLIENT_KEY_PREFIX)
}

/// Whether two versions are one entry, whoever entered them. No text is the
/// same as an empty one: the file gives back `""` for a missing narration
/// after a payee.
fn is_same_entry(first: &Transaction, second: &Transaction) -> bool {
    let sorted = |names: &[String]| {
        let mut names = names.to_vec();
        names.sort();
        names
    };
    let text = |text: &Option<String>| text.clone().unwrap_or_default();
    first.date == second.date
        && first.flag == second.flag
        && text(&first.payee) == text(&second.payee)
        && text(&first.narration) == text(&second.narration)
        && sorted(&first.tags) == sorted(&second.tags)
        && sorted(&first.links) == sorted(&second.links)
        && first.postings == second.postings
        && own_keys(&first.metadata).eq(own_keys(&second.metadata))
}

/// Take the bank row `link` off `entry`: its link, and what said the line at
/// `place` was the row's, where the row was matched to a line.
fn leave_bank_row(entry: &mut Transaction, link: &str, place: Option<usize>) {
    entry.links.retain(|held| held != link);
    if let Some(line) = place.and_then(|place| entry.postings.get_mut(place)) {
        line.metadata
            .retain(|key, _| !BANK_LINE_KEYS.contains(&key.as_str()));
    }
}

/// An entry's links from the bank, a feed's or a statement's, sorted.
fn bank_links(entry: &Transaction) -> Vec<&str> {
    let links = entry.links.iter().map(String::as_str);
    let mut links: Vec<&str> = links.filter(|link| is_bank_link(link)).collect();
    links.sort_unstable();
    links
}

/// Refuse an edit of an entry from the bank feed that changes what the bank
/// says (unit 4a): its bank links, or a line that is a bank row's
/// ([`bank_lines`], 018), which keeps its account, its amount and what says
/// which row it is. The line an entry was booked from stays first, and such
/// an entry keeps its date, the bank's; a line a row was matched to may
/// move, and an entry with only those has a date of its own. Nor may an
/// edit make an entry one from the bank feed.
fn keeps_the_bank_line(
    version: &Transaction,
    replacement: &Transaction,
) -> Result<(), ServiceError> {
    if !is_from_the_bank_feed(version) && !is_from_the_bank_feed(replacement) {
        return Ok(());
    }
    let lines = |entry: &Transaction| {
        let lines = bank_lines(entry).into_iter().map(|line| {
            let posting = &entry.postings[line.place];
            let keys = posting.metadata.iter();
            let keys = keys.filter(|(key, _)| BANK_LINE_KEYS.contains(&key.as_str()));
            let keys: Vec<(String, String)> = keys
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            // Where the row was matched to the line, the line may move.
            let place = (!line.matched).then_some(line.place);
            let account = posting.account.clone();
            (
                line.link.to_owned(),
                place,
                account,
                posting.amount.clone(),
                keys,
            )
        });
        let mut lines: Vec<_> = lines.collect();
        lines.sort_by(|first, second| first.0.cmp(&second.0));
        lines
    };
    let booked = bank_lines(version).iter().any(|line| !line.matched);
    if (booked && version.date != replacement.date)
        || bank_links(version) != bank_links(replacement)
        || lines(version) != lines(replacement)
    {
        return Err(ServiceError::BankLineChanged);
    }
    Ok(())
}

/// Give `replacement` what the API can't send back of `version`: its keys
/// other than `ui-`, and each line's, where the account and the amount stay.
/// A line sent back with the amount, cost and price the API showed keeps them
/// whole, on another account too: the API shows no cost date, and a total
/// price (`@@`) as it shows a unit price.
///
/// So a price sent for an `@@` line that isn't sent back as it was, or for a
/// copy of one, could mean either, 110 USD for them all or for each: refused.
fn keep_what_a_client_cannot_send(
    version: &Transaction,
    replacement: &mut Transaction,
) -> Result<(), ServiceError> {
    keep_keys(&version.metadata, &mut replacement.metadata);
    let lines = &mut replacement.postings;
    let written: Vec<usize> = (0..lines.len())
        .filter(|&index| lines[index].amount.is_some())
        .collect();

    let mut old: Vec<&Posting> = version.postings.iter().collect();
    let same_place = |old: &Posting, line: &Posting| {
        old.amount == line.amount
            && old.account == line.account
            && shown_costs(old) == shown_costs(line)
    };
    let priced = |old: &Posting, line: &Posting| {
        old.amount == line.amount
            && shown_costs(line) != (None, None)
            && shown_costs(old) == shown_costs(line)
    };
    let mut changed = written;
    let same_keys =
        |old: &Posting, line: &Posting| same_place(old, line) && same_client_keys(old, line);
    let passes: [Alike<'_>; 3] = [&same_keys, &same_place, &priced];
    for alike in passes {
        changed = match_lines(&mut old, lines, changed, alike, |old, line| {
            line.cost = old.cost.clone();
            line.price = old.price.clone();
        });
    }
    let is_total = |old: &&Posting| matches!(old.price, Some(PriceSpecification::Total(_)));
    let total_changed = old.iter().any(is_total);
    let may_be_total = changed.iter().any(|&index| {
        let line = &lines[index];
        let copies = |old: &Posting| shown_costs(old) == shown_costs(line);
        line.price.is_some()
            && (total_changed || version.postings.iter().filter(is_total).any(copies))
    });
    if may_be_total {
        return Err(ServiceError::TotalPrice);
    }

    // A line sent without its amount is compared by the amount it comes to.
    if let Ok((sums, 1)) = sum_weights(lines) {
        if let Ok(amount) = resolve_elided(&sums) {
            let elided = lines.iter_mut().find(|line| line.amount.is_none());
            if let Some(line) = elided {
                line.amount = Some(amount);
            }
        }
    }
    let mut old: Vec<&Posting> = version.postings.iter().collect();
    let same_line =
        |old: &Posting, line: &Posting| old.amount == line.amount && old.account == line.account;
    let mut rest = (0..lines.len()).collect();
    let passes: [Alike<'_>; 3] = [&same_keys, &same_place, &same_line];
    for alike in passes {
        rest = match_lines(&mut old, lines, rest, alike, |old, line| {
            keep_keys(&old.metadata, &mut line.metadata);
        });
    }
    Ok(())
}

type Alike<'a> = &'a dyn Fn(&Posting, &Posting) -> bool;

/// Give each of `lines` what it keeps of the first `old` line `alike`, which
/// is then used up: the lines left without one.
fn match_lines(
    old: &mut Vec<&Posting>,
    postings: &mut [Posting],
    mut lines: Vec<usize>,
    alike: Alike<'_>,
    keep: impl Fn(&Posting, &mut Posting),
) -> Vec<usize> {
    lines.retain(|&index| {
        let line = &mut postings[index];
        match old.iter().position(|old| alike(old, line)) {
            Some(found) => {
                keep(old.remove(found), line);
                false
            }
            None => true,
        }
    });
    lines
}

fn same_client_keys(old: &Posting, line: &Posting) -> bool {
    let keys = own_keys(&old.metadata).filter(is_client_key);
    keys.eq(&line.metadata)
}

fn keep_keys(old: &Metadata, new: &mut Metadata) {
    let kept = own_keys(old).filter(|entry| !is_client_key(entry));
    new.extend(kept.map(|(key, value)| (key.clone(), value.clone())));
    // 018: and what says a line is a bank row's, which is the node's.
    let bank = old.iter();
    let bank = bank.filter(|(key, _)| BANK_LINE_KEYS.contains(&key.as_str()));
    new.extend(bank.map(|(key, value)| (key.clone(), value.clone())));
}

/// A line's cost and price as the API shows them.
fn shown_costs(posting: &Posting) -> (Option<&Amount>, Option<&Amount>) {
    let cost = posting.cost.as_ref().and_then(|cost| cost.amount.as_ref());
    let price = posting.price.as_ref().map(|price| match price {
        PriceSpecification::Unit(amount) | PriceSpecification::Total(amount) => amount,
    });
    (cost, price)
}

/// What a change adds to each account's balance in each currency: what `old`
/// held, taken back from its date on, and what `new` holds from its own.
type Added = HashMap<(String, String), Vec<(NaiveDate, ExactAmount)>>;

fn added(old: Option<&Transaction>, new: Option<&Transaction>) -> Added {
    let mut added = Added::new();
    for (entry, takes_back) in [(old, true), (new, false)] {
        let Some(entry) = entry else {
            continue;
        };
        for posting in &entry.postings {
            let Some(amount) = &posting.amount else {
                continue;
            };
            let number = ExactAmount::from_decimal(amount.number);
            let number = if takes_back { number.negated() } else { number };
            let key = (posting.account.clone(), amount.currency.clone());
            let sums = added.entry(key).or_default();
            match sums.iter_mut().find(|(date, _)| *date == entry.date) {
                Some((_, sum)) => *sum = sum.plus(number),
                None => sums.push((entry.date, number)),
            }
        }
    }
    added
}

/// The `balance` assertions on some accounts, by account and currency, each
/// account's by date.
struct Assertions(HashMap<String, HashMap<String, Vec<Assertion>>>);

struct Assertion {
    date: NaiveDate,
    claim: ExactAmount,
    /// What the account holds on that date, less the claim: zero when the
    /// assertion is right.
    off_by: ExactAmount,
}

impl Assertions {
    /// One pass over the books, and memory for the assertions alone: a peer
    /// can add any number of those, and of currencies.
    fn on(service: &LedgerService, accounts: &HashSet<String>) -> Self {
        let mut assertions = Assertions(HashMap::new());
        for directive in service.dag.directives() {
            let Directive::Balance(balance) = directive else {
                continue;
            };
            if accounts.contains(&balance.account) {
                let account = assertions.0.entry(balance.account.clone()).or_default();
                let currency = account.entry(balance.amount.currency.clone());
                currency.or_default().push(Assertion {
                    date: balance.date,
                    claim: ExactAmount::from_decimal(balance.amount.number),
                    off_by: ExactAmount::ZERO,
                });
            }
        }
        if assertions.0.is_empty() {
            return assertions;
        }
        for asserted in assertions.0.values_mut().flat_map(HashMap::values_mut) {
            asserted.sort_by_key(|assertion| assertion.date);
        }
        // First what each account gained since the assertion before, then the
        // running sum of that.
        for indexed in service.read_model.counted() {
            let entry = &indexed.transaction;
            for posting in &entry.postings {
                let Some(amount) = &posting.amount else {
                    continue;
                };
                let asserted = assertions.0.get_mut(&posting.account);
                let Some(asserted) = asserted.and_then(|held| held.get_mut(&amount.currency))
                else {
                    continue;
                };
                let first = asserted.partition_point(|assertion| assertion.date < entry.date);
                if let Some(assertion) = asserted.get_mut(first) {
                    let number = ExactAmount::from_decimal(amount.number);
                    assertion.off_by = assertion.off_by.plus(number);
                }
            }
        }
        for asserted in assertions.0.values_mut().flat_map(HashMap::values_mut) {
            let mut held = ExactAmount::ZERO;
            for assertion in asserted {
                held = held.plus(assertion.off_by);
                assertion.off_by = held.plus(assertion.claim.negated());
            }
        }
        assertions
    }

    /// Refuse a change after which an assertion that is right wouldn't be.
    fn check(&self, added: &Added) -> Result<(), ServiceError> {
        for ((account, currency), sums) in added {
            let asserted = self.0.get(account).and_then(|held| held.get(currency));
            let broken = asserted.into_iter().flatten().find(|assertion| {
                assertion.off_by.is_zero() && !off_by_after(assertion, sums).is_zero()
            });
            if let Some(assertion) = broken {
                return Err(ServiceError::BreaksBalanceAssertion {
                    account: account.clone(),
                    date: assertion.date,
                });
            }
        }
        Ok(())
    }

    /// The change is made.
    fn keep(&mut self, added: &Added) {
        for ((account, currency), sums) in added {
            let asserted = self.0.get_mut(account);
            let asserted = asserted.and_then(|held| held.get_mut(currency));
            for assertion in asserted.into_iter().flatten() {
                assertion.off_by = off_by_after(assertion, sums);
            }
        }
    }
}

fn off_by_after(assertion: &Assertion, sums: &[(NaiveDate, ExactAmount)]) -> ExactAmount {
    let since = sums.iter().filter(|(date, _)| *date <= assertion.date);
    since.fold(assertion.off_by, |off_by, (_, sum)| off_by.plus(*sum))
}

/// A test's way to fail the staging of a batch part-way, which nothing else
/// can: every refusal is found before any record is staged.
#[cfg(test)]
pub(super) mod staging_fault {
    use super::ServiceError;
    use std::cell::Cell;

    thread_local! {
        /// The change of the next batch on this thread whose staging fails.
        pub(crate) static FAILS_AT: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub(super) fn at(
        place: usize,
        staged: Result<Vec<String>, ServiceError>,
    ) -> Result<Vec<String>, ServiceError> {
        if FAILS_AT.get() == Some(place) {
            FAILS_AT.set(None);
            return Err(ServiceError::Io(std::io::Error::other("a test's fault")));
        }
        staged
    }
}
