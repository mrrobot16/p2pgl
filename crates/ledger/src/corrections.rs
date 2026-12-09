//! Corrections: which version of an entry is current
//! (`docs/build-log/014-corrections`).
//!
//! Nothing in the books is changed or removed. A change to an entry adds
//! ordinary transactions that name each other by txid, in keys only the node
//! writes ([`NODE_KEYS`]):
//!
//! * the **reversal**, every line of the old version negated, on its date. It
//!   names that version ([`REVERSES`]) and, for an edit, what replaces it
//!   ([`REPLACED_BY`]);
//! * for an edit, the **replacement**, the corrected entry, which names the
//!   version it was made from ([`REPLACES`]).
//!
//! The reversal is what makes a change count. A replacement without one counts
//! for nothing beside the version it was made from, so nobody sees half an
//! edit; where that version isn't held, it is an ordinary entry. A reversal that
//! isn't exactly the old version negated changes nothing, and is one too.
//!
//! A version that counts and that no reversal names is *live*. Two servers
//! that edited one version before they synced leave two: the later is current,
//! by the order number its server signed into it ([`EDIT_ORDER`]), then
//! txid. The next change settles the other ([`SETTLES`]), so deleting the
//! current one doesn't bring it back.
//!
//! All of it depends on the bodies of the records held: never on the order
//! they arrived in, and never on an envelope, which no txid covers, so two
//! servers may hold one record with two Lamport times. A txid covers the txids
//! a record names, so an entry's versions form a tree. A reversal is never a
//! version: a record that names one is an ordinary entry.
//!
//! A record that arrives costs what it names and, once, what already names it,
//! however large its entry is: peers send these, and they are worked out under
//! the ledger's write lock.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rust_decimal::Decimal;

use crate::model::{Amount, Metadata, Posting, Transaction};

/// On a reversal: the txid of the version it reverses.
pub const REVERSES: &str = "reverses-txid";

/// On an edit's reversal: the txid of the replacement. A delete has none.
pub const REPLACED_BY: &str = "replaced-by-txid";

/// On a replacement: the txid of the version it was made from.
pub const REPLACES: &str = "replaces-txid";

/// On a replacement: its server's Lamport time when it was made. Of two edits
/// of one version, the higher is current.
pub const EDIT_ORDER: &str = "edit-order";

/// On a reversal: the txids of the other live versions its writer saw, with a
/// space between them, at most [`MAXIMUM_SETTLED`]. They stop being live.
pub const SETTLES: &str = "settles-txids";

/// How many versions one reversal settles; any past it are passed over.
pub const MAXIMUM_SETTLED: usize = 64;

/// On a reversal: when the change was made, in UTC.
pub const CORRECTED_AT: &str = "corrected-at";

/// How a key a client may write begins. An edit sets these and keeps the
/// entry's other keys.
pub const CLIENT_KEY_PREFIX: &str = "ui-";

/// The six keys of a correction. A client, or a line typed into the `.bean`, may not set
/// them.
pub const NODE_KEYS: [&str; 6] = [
    REVERSES,
    REPLACED_BY,
    REPLACES,
    EDIT_ORDER,
    SETTLES,
    CORRECTED_AT,
];

/// Whether `metadata` holds one of [`NODE_KEYS`].
pub fn has_node_key(metadata: &Metadata) -> bool {
    NODE_KEYS.iter().any(|key| metadata.contains_key(*key))
}

/// The reversal of `version`, whose txid is `identifier`: replaced by
/// `replaced_by`, or deleted; made at `corrected_at`, by someone who saw
/// `settles` live beside it.
pub fn reversal_of(
    version: &Transaction,
    identifier: &str,
    replaced_by: Option<&str>,
    settles: &[String],
    corrected_at: &str,
) -> Transaction {
    let mut metadata = Metadata::new();
    metadata.insert(REVERSES.to_owned(), identifier.to_owned());
    metadata.insert(CORRECTED_AT.to_owned(), corrected_at.to_owned());
    if let Some(replacement) = replaced_by {
        metadata.insert(REPLACED_BY.to_owned(), replacement.to_owned());
    }
    if !settles.is_empty() {
        metadata.insert(SETTLES.to_owned(), settles.join(" "));
    }
    Transaction {
        date: version.date,
        flag: version.flag,
        payee: None,
        narration: Some("Reversal".to_owned()),
        tags: Vec::new(),
        links: Vec::new(),
        postings: version
            .postings
            .iter()
            .map(|posting| Posting {
                amount: posting.amount.as_ref().map(negated),
                metadata: Metadata::new(),
                ..posting.clone()
            })
            .collect(),
        metadata,
    }
}

fn negated(amount: &Amount) -> Amount {
    Amount {
        // Zero stays positive, or it would be written `-0`.
        number: if amount.number.is_zero() {
            amount.number
        } else {
            -amount.number
        },
        currency: amount.currency.clone(),
    }
}

/// Whether `record` can be a version of an entry: any but a reversal.
fn is_version(record: &Transaction) -> bool {
    !record.metadata.contains_key(REVERSES)
}

/// Whether `reversal` is exactly `version` negated, on its date.
fn is_exact(reversal: &Transaction, version: &Transaction) -> bool {
    let number = |posting: &Posting| posting.amount.as_ref().map(|amount| amount.number);
    let currency = |posting: &Posting| {
        let amount = posting.amount.as_ref();
        amount.map(|amount| amount.currency.clone())
    };
    reversal.date == version.date
        && reversal.postings.len() == version.postings.len()
        && reversal
            .postings
            .iter()
            .zip(&version.postings)
            .all(|(own, old)| {
                own.account == old.account
                    && own.cost == old.cost
                    && own.price == old.price
                    && currency(own) == currency(old)
                    && number(own) == number(old).map(|number: Decimal| -number)
            })
}

/// A live version's place among its entry's: the last is current.
type Place = (Option<u64>, String);

/// What the records held say about each other.
#[derive(Debug, Clone, Default)]
pub(crate) struct Corrections {
    /// Reversals, by the version they reverse.
    reversals: HashMap<String, Vec<String>>,
    /// Reversals, by the replacement they name.
    edits: HashMap<String, Vec<String>>,
    /// Replacements, by the version they were made from.
    replacements: HashMap<String, Vec<String>>,
    /// The reversals that take effect, and what they do: the versions they
    /// reverse, the replacements they bring in and the versions they settle.
    effective: HashSet<String>,
    reversed: HashSet<String>,
    brought_in: HashSet<String>,
    settled: HashSet<String>,
    /// Each version joined to another of its entry, towards the one that
    /// stands for the entry.
    joined: HashMap<String, String>,
    /// An entry's live versions, by the version that stands for it.
    live: HashMap<String, BTreeSet<Place>>,
}

impl Corrections {
    /// Take in `record`, which has just arrived and is held: which records
    /// count from now on, and which no longer do.
    pub(crate) fn arrived<'a>(
        &mut self,
        identifier: &str,
        record: &Transaction,
        held: &impl Fn(&str) -> Option<&'a Transaction>,
    ) -> BTreeMap<String, bool> {
        let mut counts = BTreeMap::new();
        // The reversals that may take effect now, and the versions that may
        // have started or stopped being live.
        let mut reversals = Vec::new();
        let mut versions = Vec::new();
        if let Some(version) = record.metadata.get(REVERSES) {
            add(&mut self.reversals, version, identifier);
            if let Some(replacement) = record.metadata.get(REPLACED_BY) {
                add(&mut self.edits, replacement, identifier);
            }
            reversals.push(identifier.to_owned());
        } else {
            for named_by in [&self.reversals, &self.edits] {
                reversals.extend(named_by.get(identifier).into_iter().flatten().cloned());
            }
            if let Some(older) = record.metadata.get(REPLACES) {
                add(&mut self.replacements, older, identifier);
                versions.push(identifier.to_owned());
                if held(older).is_some_and(is_version) {
                    self.join(identifier, older, &mut counts);
                    versions.push(older.clone());
                }
            }
            if let Some(replacements) = self.replacements.get(identifier).cloned() {
                versions.push(identifier.to_owned());
                for replacement in replacements {
                    self.join(&replacement, identifier, &mut counts);
                    versions.push(replacement);
                }
            }
        }
        for reversal in reversals {
            if self.effective.contains(&reversal) {
                continue;
            }
            if let Some((version, record)) = taking_effect(&reversal, held) {
                self.reversed.insert(version.to_owned());
                versions.push(version.to_owned());
                if let Some(replacement) = record.metadata.get(REPLACED_BY) {
                    self.brought_in.insert(replacement.clone());
                    versions.push(replacement.clone());
                }
                let settled = record.metadata.get(SETTLES).into_iter();
                for other in settled
                    .flat_map(|others| others.split(' '))
                    .take(MAXIMUM_SETTLED)
                {
                    self.settled.insert(other.to_owned());
                    versions.push(other.to_owned());
                }
                counts.insert(reversal.clone(), false);
                self.effective.insert(reversal);
            }
        }
        // What was current stops counting, and then what is current counts.
        let mut entries = BTreeSet::new();
        for identifier in versions {
            let Some(version) = held(&identifier).filter(|record| is_version(record)) else {
                continue;
            };
            let entry = self.entry_of(&identifier);
            self.stop_counting(&entry, &mut counts);
            counts.insert(identifier.clone(), false);
            let live = self.is_live(&identifier, version, held);
            let place = (edit_order(version), identifier);
            let versions = self.live.entry(entry.clone()).or_default();
            if live {
                versions.insert(place);
            } else {
                versions.remove(&place);
            }
            entries.insert(entry);
        }
        for entry in entries {
            match self.live.get(&entry).and_then(BTreeSet::last) {
                Some((_, current)) => {
                    counts.insert(current.clone(), true);
                }
                None => {
                    self.live.remove(&entry);
                }
            }
        }
        counts
    }

    /// Whether the version is live: not reversed, and for a replacement, not
    /// settled, and brought in by a reversal if what it was made from is held.
    fn is_live<'a>(
        &self,
        identifier: &str,
        version: &Transaction,
        held: &impl Fn(&str) -> Option<&'a Transaction>,
    ) -> bool {
        if self.reversed.contains(identifier) {
            return false;
        }
        let Some(older) = version.metadata.get(REPLACES) else {
            return true;
        };
        !self.settled.contains(identifier)
            && (self.brought_in.contains(identifier) || !held(older).is_some_and(is_version))
    }

    /// The version that stands for the entry `identifier` is one of.
    fn entry_of(&mut self, identifier: &str) -> String {
        let mut entry = identifier.to_owned();
        while let Some(next) = self.joined.get(&entry).cloned() {
            // Shorten the way for the next search.
            if let Some(after) = self.joined.get(&next).cloned() {
                self.joined.insert(entry, after);
            }
            entry = next;
        }
        entry
    }

    /// The live versions of the entry `identifier` is one of, the current one
    /// first. None for an entry no correction names.
    pub(crate) fn live_versions(&self, identifier: &str) -> impl Iterator<Item = &str> {
        let mut entry = identifier;
        while let Some(next) = self.joined.get(entry) {
            entry = next;
        }
        let versions = self.live.get(entry).into_iter().flatten().rev();
        versions.map(|(_, version)| version.as_str())
    }

    /// `replacement` and `older` are versions of one entry: the fewer live
    /// versions move to the more.
    fn join(&mut self, replacement: &str, older: &str, counts: &mut BTreeMap<String, bool>) {
        let (mut from, mut to) = (self.entry_of(replacement), self.entry_of(older));
        for entry in [&from, &to] {
            self.stop_counting(entry, counts);
        }
        let live = |entry: &str| self.live.get(entry).map_or(0, BTreeSet::len);
        if live(&from) > live(&to) {
            std::mem::swap(&mut from, &mut to);
        }
        if let Some(versions) = self.live.remove(&from) {
            self.live.entry(to.clone()).or_default().extend(versions);
        }
        self.joined.insert(from, to);
    }

    fn stop_counting(&self, entry: &str, counts: &mut BTreeMap<String, bool>) {
        if let Some((_, current)) = self.live.get(entry).and_then(BTreeSet::last) {
            counts.insert(current.clone(), false);
        }
    }
}

fn add(named_by: &mut HashMap<String, Vec<String>>, named: &str, identifier: &str) {
    let records = named_by.entry(named.to_owned()).or_default();
    records.push(identifier.to_owned());
}

fn edit_order(version: &Transaction) -> Option<u64> {
    version.metadata.get(EDIT_ORDER)?.parse().ok()
}

/// The version `reversal` reverses, and its own record, if it takes effect:
/// the version is held and it is exactly that negated, and the replacement it
/// names, if any, is held and was made from that version.
fn taking_effect<'a>(
    reversal: &str,
    held: &impl Fn(&str) -> Option<&'a Transaction>,
) -> Option<(&'a str, &'a Transaction)> {
    let record = held(reversal)?;
    let identifier = record.metadata.get(REVERSES)?;
    let version = held(identifier).filter(|version| is_version(version))?;
    let replaced = match record.metadata.get(REPLACED_BY) {
        Some(replacement) => held(replacement).is_some_and(|replacement| {
            is_version(replacement) && replacement.metadata.get(REPLACES) == Some(identifier)
        }),
        None => true,
    };
    (replaced && is_exact(record, version)).then_some((identifier.as_str(), record))
}
