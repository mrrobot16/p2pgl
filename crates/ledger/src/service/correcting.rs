//! Editing and deleting entries (`docs/build-log/014-corrections`, unit 2).
//!
//! A change is worked out and checked in full before anything of it is
//! staged, so an edit never leaves one of its two records. What the records
//! mean is [`crate::corrections`]'s.

use super::*;
use crate::corrections::{
    is_from_the_bank_feed, is_voided, reversal_of, ChangeKind, BANK_LINK_PREFIX, CLIENT_KEY_PREFIX,
    CORRECTED_AT, EDIT_ORDER, EXCLUDED_FROM_INBOX, FOLLOWS, MAXIMUM_SETTLED, REPLACES, RESTORES,
    REVERSES, VOIDED,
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
}

impl<'a> ChangeWriter<'a> {
    /// How the version this change makes was entered.
    fn entered(&self) -> Entered<'a> {
        Entered {
            by: self.entered_by,
            at: Some(self.corrected_at),
        }
    }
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
        writer: ChangeWriter<'_>,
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
        let accounts = accounts_of([&version, &replacement]);
        let mut assertions = Assertions::on(self, &accounts);
        let mut writer = writer;
        self.replace(
            identifier,
            &version,
            replacement,
            &mut assertions,
            &mut writer,
        )
    }

    /// Make `replacement` the next version of the entry whose current version
    /// is `version`, with the txid `identifier`: the replacement and then the
    /// reversal of `version`, both checked before either is staged.
    fn replace(
        &mut self,
        identifier: &str,
        version: &Transaction,
        mut replacement: Transaction,
        assertions: &mut Assertions,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<EditOutcome, ServiceError> {
        // The reversal is stamped right after the replacement.
        self.stamp_in(2)?;
        let order = self.next_stamp()?;
        let keys = &mut replacement.metadata;
        keys.insert(REPLACES.to_owned(), identifier.to_owned());
        keys.insert(EDIT_ORDER.to_owned(), order.to_string());
        let mut replacement = self.resolve_own_transaction(replacement)?;
        self.stamp_identity(&mut replacement.metadata);
        let replacement_record = Directive::Transaction(replacement.clone());
        let replaced_by = compute_content_identifier(&replacement_record);
        let reversal = self.reversal(identifier, version, Some(&replaced_by), false, writer)?;

        let added = added(Some(version), Some(&replacement));
        assertions.check(&added)?;
        (writer.fits)(&[replacement_record, Directive::Transaction(reversal.clone())])?;

        self.stage_own_transaction(replacement.clone(), None, writer.sign)?;
        // Its only parent, so a peer never takes the reversal without it.
        let reversed = self.stage_own_transaction(reversal, Some(&replaced_by), writer.sign)?;
        assertions.keep(&added);
        Ok(EditOutcome {
            transaction_identifier: replaced_by.clone(),
            written: vec![replaced_by, reversed.transaction_identifier],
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
        identifiers
            .iter()
            .map(|identifier| self.void_one(identifier, &mut assertions, &mut writer))
            .collect()
    }

    fn void_one(
        &mut self,
        identifier: &str,
        assertions: &mut Assertions,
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
        // A line typed without its amount is at zero in the currency it came to.
        if let Ok((sums, 1)) = sum_weights(&voided.postings) {
            if let Ok(amount) = resolve_elided(&sums) {
                let elided = voided
                    .postings
                    .iter_mut()
                    .find(|line| line.amount.is_none());
                if let Some(line) = elided {
                    line.amount = Some(amount);
                }
            }
        }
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
        self.replace(identifier, &version, voided, assertions, writer)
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
        deletions
            .iter()
            .map(|deletion| self.delete_one(*deletion, &mut assertions, &mut writer))
            .collect()
    }

    fn delete_one(
        &mut self,
        deletion: Deletion<'_>,
        assertions: &mut Assertions,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<String, ServiceError> {
        let identifier = deletion.identifier;
        let version = self.version_to_change(identifier)?.clone();
        self.require_current(identifier)?;
        let excluded = deletion.excluded_from_inbox && is_from_the_bank_feed(&version);
        let reversal = self.reversal(identifier, &version, None, excluded, writer)?;
        let added = added(Some(&version), None);
        assertions.check(&added)?;
        (writer.fits)(&[Directive::Transaction(reversal.clone())])?;
        let reversed = self.stage_own_transaction(reversal, None, writer.sign)?;
        assertions.keep(&added);
        Ok(reversed.transaction_identifier)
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
        if bank_links(&posted) != bank_links(&version) {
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
        identifiers
            .iter()
            .map(|identifier| self.restore_one(identifier, &mut assertions, &mut writer))
            .collect()
    }

    fn restore_one(
        &mut self,
        identifier: &str,
        assertions: &mut Assertions,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<EditOutcome, ServiceError> {
        let (deleted, delete) = match self.standing(identifier)? {
            Standing::Current(current) => {
                return self.restore_voided(identifier, current, assertions, writer);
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
        restored.metadata.extend([
            (REPLACES.to_owned(), deleted.clone()),
            (FOLLOWS.to_owned(), delete.clone()),
            (RESTORES.to_owned(), deleted),
            (EDIT_ORDER.to_owned(), order.to_string()),
            (CORRECTED_AT.to_owned(), writer.corrected_at.to_owned()),
        ]);
        // As it would be entered now: an account closed since refuses it.
        let restored = self.resolve_own_transaction(restored)?;
        let added = added(None, Some(&restored));
        assertions.check(&added)?;
        (writer.fits)(&[Directive::Transaction(restored.clone())])?;
        // Its parent the delete, so a peer never takes it without that.
        let outcome = self.stage_own_transaction(restored.clone(), Some(&delete), writer.sign)?;
        assertions.keep(&added);
        Ok(EditOutcome {
            transaction_identifier: outcome.transaction_identifier.clone(),
            written: vec![outcome.transaction_identifier],
        })
    }

    /// Restore the entry in the books as `current`, if it is voided: an edit
    /// back to the version the void replaced, which the new version names
    /// ([`RESTORES`]). `identifier` is the txid sent.
    fn restore_voided(
        &mut self,
        identifier: &str,
        current: String,
        assertions: &mut Assertions,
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
        self.replace(&current, &now, restored, assertions, writer)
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

/// An entry's links from the bank feed, sorted.
fn bank_links(entry: &Transaction) -> Vec<&str> {
    let links = entry.links.iter().map(String::as_str);
    let mut links: Vec<&str> = links
        .filter(|link| link.starts_with(BANK_LINK_PREFIX))
        .collect();
    links.sort_unstable();
    links
}

/// Refuse an edit of an entry from the bank feed that changes what the bank
/// says (unit 4a): its date, its bank links, or its first line, the bank's,
/// which stays first with its account and amount. Nor may an edit make an
/// entry one from the bank feed.
fn keeps_the_bank_line(
    version: &Transaction,
    replacement: &Transaction,
) -> Result<(), ServiceError> {
    if !is_from_the_bank_feed(version) && !is_from_the_bank_feed(replacement) {
        return Ok(());
    }
    let bank_line = |entry: &Transaction| {
        let line = entry.postings.first();
        line.map(|line| (line.account.clone(), line.amount.clone()))
    };
    if version.date != replacement.date
        || bank_links(version) != bank_links(replacement)
        || bank_line(version) != bank_line(replacement)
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
type Added<'a> = HashMap<(&'a str, &'a str), Vec<(NaiveDate, ExactAmount)>>;

fn added<'a>(old: Option<&'a Transaction>, new: Option<&'a Transaction>) -> Added<'a> {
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
            let sums = added
                .entry((&posting.account, &amount.currency))
                .or_default();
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
    fn check(&self, added: &Added<'_>) -> Result<(), ServiceError> {
        for ((account, currency), sums) in added {
            let asserted = self.0.get(*account).and_then(|held| held.get(*currency));
            let broken = asserted.into_iter().flatten().find(|assertion| {
                assertion.off_by.is_zero() && !off_by_after(assertion, sums).is_zero()
            });
            if let Some(assertion) = broken {
                return Err(ServiceError::BreaksBalanceAssertion {
                    account: (*account).to_owned(),
                    date: assertion.date,
                });
            }
        }
        Ok(())
    }

    /// The change is made.
    fn keep(&mut self, added: &Added<'_>) {
        for ((account, currency), sums) in added {
            let asserted = self.0.get_mut(*account);
            let asserted = asserted.and_then(|held| held.get_mut(*currency));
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
