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
//! A deleted entry from the bank feed that is booked again from the bank inbox
//! continues the entry: a version made from the deleted one ([`REPLACES`]) that
//! names the delete it follows ([`FOLLOWS`]), and is live once that delete
//! takes effect.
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

/// On a replacement, and on a delete's reversal: its server's Lamport time when
/// it was made; for a batch (016), when the batch was. Of two edits of one version, the higher is current; of an
/// entry's deletes, the highest is the one that deleted it.
pub const EDIT_ORDER: &str = "edit-order";

/// On a reversal: the txids of the other live versions its writer saw, with a
/// space between them, at most [`MAXIMUM_SETTLED`]. They stop being live.
pub const SETTLES: &str = "settles-txids";

/// How many versions one reversal settles; any past it are passed over.
pub const MAXIMUM_SETTLED: usize = 64;

/// On a reversal, and on an entry posted again: when the change was made, in
/// UTC.
pub const CORRECTED_AT: &str = "corrected-at";

/// On an entry from the bank feed posted again after it was deleted (unit 4a):
/// the txid of the delete it follows. With [`REPLACES`] naming the deleted
/// version and [`EDIT_ORDER`], it is the entry's next version.
pub const FOLLOWS: &str = "follows-txid";

/// On a delete's reversal (unit 4a): `true` when the bank transaction it
/// deletes is not to come back to the bank inbox.
pub const EXCLUDED_FROM_INBOX: &str = "excluded-from-inbox";

/// On a version that restores an entry (016): the txid of the earlier version
/// whose content it brings back. For a deleted entry that is the version
/// deleted, and the version also names the delete it follows ([`FOLLOWS`]).
pub const RESTORES: &str = "restores-txid";

/// On a version (016): `true` when the entry is voided. Every line of such a
/// version is at zero, with no cost or price; with any amount it isn't
/// voided, whatever the key says ([`is_voided`]).
pub const VOIDED: &str = "voided";

/// On every record a batch writes (016 unit 3): the batch's id, 32 lowercase
/// hex digits its server made up. A batch is the records that carry its id;
/// nothing trusts it: an undo judges each entry by its own history.
pub const BATCH: &str = "batch";

/// On every record of a batch that undoes another (016 unit 4): the id of
/// the batch it undoes.
pub const UNDOES_BATCH: &str = "undoes-batch";

/// On the second and later of several new entries one batch enters that are
/// alike in every field (017): which copy it is, from `2`. Records are known
/// by what they say, so without it the batch could hold only one of them.
pub const COPY: &str = "copy";

/// Whether `value` is a batch's id as the node writes one.
pub fn is_batch_identifier(value: &str) -> bool {
    crate::access_record::is_access_record_nonce(value)
}

/// How the link of an entry from the bank feed begins.
pub const BANK_LINK_PREFIX: &str = "plaid-";

/// How the link of an entry booked from a bank statement a person uploaded
/// begins (017 unit 5b). Not `file-`: a link a person types could begin so.
pub const STATEMENT_LINK_PREFIX: &str = "bankfile-";

/// Whether `link` is a bank's: a feed's transaction or a statement's row.
pub fn is_bank_link(link: &str) -> bool {
    link.starts_with(BANK_LINK_PREFIX) || link.starts_with(STATEMENT_LINK_PREFIX)
}

/// How a key a client may write begins. An edit sets these and keeps the
/// entry's other keys.
pub const CLIENT_KEY_PREFIX: &str = "ui-";

/// The keys of a correction. A client, or a line typed into the `.bean`, may
/// not set them.
pub const NODE_KEYS: [&str; 13] = [
    REVERSES,
    REPLACED_BY,
    REPLACES,
    EDIT_ORDER,
    SETTLES,
    CORRECTED_AT,
    FOLLOWS,
    EXCLUDED_FROM_INBOX,
    RESTORES,
    VOIDED,
    BATCH,
    UNDOES_BATCH,
    COPY,
];

/// Whether `entry` is from the bank: it has a bank's link ([`is_bank_link`]),
/// a feed's or, since 017 unit 5b, a statement's. One rule for both: what
/// the bank says of it (its date, its first line) stays, it isn't voided,
/// and deleted it goes back to the bank inbox.
pub fn is_from_the_bank_feed(entry: &Transaction) -> bool {
    entry.links.iter().any(|link| is_bank_link(link))
}

/// On a line (018): the bank's link of the row it was matched to. The entry
/// has that link too. A line with it is the bank's line for that row.
pub const BANK_ROW: &str = "bank-row";

/// On a matched line (018): the bank's own date for the row. The entry
/// keeps its own.
pub const BANK_DATE: &str = "bank-date";

/// On a matched line (018): the bank's description of the row, if it had
/// one.
pub const BANK_DESCRIPTION: &str = "bank-description";

/// On a matched line (018): the payee the bank named for the row, if any.
pub const BANK_PAYEE: &str = "bank-payee";

/// The keys of a matched line. A client, or a line typed into the `.bean`,
/// may not set them; an edit keeps them where the line's account and amount
/// stay.
pub const BANK_LINE_KEYS: [&str; 4] = [BANK_ROW, BANK_DATE, BANK_DESCRIPTION, BANK_PAYEE];

/// The bank's own date for the row matched to the line `posting` (018), if
/// a row was and its date reads as one.
pub fn bank_date(posting: &Posting) -> Option<chrono::NaiveDate> {
    posting.metadata.get(BANK_DATE)?.parse().ok()
}

/// Whether `metadata`, a line's, holds one of [`BANK_LINE_KEYS`].
pub fn has_bank_line_key(metadata: &Metadata) -> bool {
    BANK_LINE_KEYS.iter().any(|key| metadata.contains_key(*key))
}

/// One of an entry's lines that is the bank's (018).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BankLine<'a> {
    /// The bank's link of the row: a feed's or a statement's.
    pub link: &'a str,
    /// Which of the entry's lines.
    pub place: usize,
    /// The row was matched to an entry the books had. Not so: the entry was
    /// booked from the row.
    pub matched: bool,
}

/// The lines of `entry` that are the bank's, one for each of its bank links
/// (018), in the order of its links. The line marked with the link
/// ([`BANK_ROW`]) is that row's: the row was matched to it. A link no line
/// is marked with is the one the entry was booked from, and its line is the
/// first. A mark for a link the entry doesn't have counts for nothing.
///
/// The one rule for "the bank's line": what an edit must keep, what the API
/// marks, and what goes back to the bank inbox all read it.
pub fn bank_lines(entry: &Transaction) -> Vec<BankLine<'_>> {
    let links = entry.links.iter().filter(|link| is_bank_link(link));
    links
        .filter_map(|link| {
            let marked = |posting: &Posting| posting.metadata.get(BANK_ROW) == Some(link);
            let place = entry.postings.iter().position(marked);
            let matched = place.is_some();
            let place = place.or((!entry.postings.is_empty()).then_some(0))?;
            Some(BankLine {
                link,
                place,
                matched,
            })
        })
        .collect()
}

/// The line of `entry` a bank row of `account` and `amount` can be matched
/// to (018): the first on that account, of that amount and currency, that
/// isn't a bank row's already. None on a voided entry, whose lines are at
/// zero for good.
///
/// The one rule for "the row can be matched to this entry": the match
/// itself, and the entries the bank inbox suggests for a row, both read it.
pub fn matching_line(entry: &Transaction, account: &str, amount: &Amount) -> Option<usize> {
    if is_voided(entry) {
        return None;
    }
    let taken = bank_lines(entry);
    let taken = |place: usize| taken.iter().any(|line| line.place == place);
    let fits = |(place, line): (usize, &Posting)| {
        let same = line.amount.as_ref().is_some_and(|of_the_line| {
            of_the_line.number == amount.number && of_the_line.currency == amount.currency
        });
        (same && line.account == account && !taken(place)).then_some(place)
    };
    entry.postings.iter().enumerate().find_map(fits)
}

/// What the bank said of a row, as the books keep it (018).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BankRow<'a> {
    pub date: chrono::NaiveDate,
    pub account: &'a str,
    pub amount: Option<&'a Amount>,
    pub payee: Option<&'a str>,
    pub description: Option<&'a str>,
}

/// The row `line` of `entry` is: for a matched line, what its keys say the
/// bank said; for the line an entry was booked from, the entry's own date,
/// payee and narration, which booking took from the bank.
pub fn bank_row<'a>(entry: &'a Transaction, line: &BankLine<'_>) -> Option<BankRow<'a>> {
    let posting = entry.postings.get(line.place)?;
    let key = |key: &str| posting.metadata.get(key).map(String::as_str);
    let said = key(BANK_DATE).and_then(|date| date.parse().ok());
    let (date, payee, description) = if line.matched {
        (
            said.unwrap_or(entry.date),
            key(BANK_PAYEE),
            key(BANK_DESCRIPTION),
        )
    } else {
        (
            entry.date,
            entry.payee.as_deref(),
            entry.narration.as_deref(),
        )
    };
    Some(BankRow {
        date,
        account: &posting.account,
        amount: posting.amount.as_ref(),
        payee,
        description,
    })
}

/// Whether `entry` is voided (016): it says so ([`VOIDED`]) and every line is
/// at zero.
pub fn is_voided(entry: &Transaction) -> bool {
    entry
        .metadata
        .get(VOIDED)
        .is_some_and(|value| value == "true")
        && entry.postings.iter().all(|posting| {
            let amount = posting.amount.as_ref();
            amount.is_some_and(|amount| amount.number.is_zero())
        })
}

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

/// An entry some correction names.
#[derive(Debug, Clone)]
struct Entry {
    /// Its first version, whose txid is the entry's id.
    first: String,
    /// How many versions of it are held.
    versions: usize,
    live: BTreeSet<Place>,
}

impl Entry {
    fn of(version: &str) -> Entry {
        Entry {
            first: version.to_owned(),
            versions: 1,
            live: BTreeSet::new(),
        }
    }
}

/// What a change did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Edited,
    Deleted,
    /// The deleted entry from the bank feed was booked again from the bank
    /// inbox (unit 4a).
    PostedAgain,
    /// The entry was brought back (016): a deleted one as it was deleted, a
    /// voided one as it was before the void.
    Restored,
    /// The entry was voided (016): every amount at zero.
    Voided,
    /// A bank row was matched to the entry (018): `to` has a bank link that
    /// `from` hasn't.
    Matched,
    /// A match was taken off the entry (018): `from` has a bank link that
    /// `to` hasn't.
    Unmatched,
    /// The entry was entered by a batch (017): `from` and `to` are both its
    /// first version. Only a batch's own list has it, not an entry's history.
    Added,
}

/// A change somebody made to an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change<'a> {
    pub kind: ChangeKind,
    /// The record that made it: the reversal, or for [`ChangeKind::PostedAgain`]
    /// and [`ChangeKind::Restored`] the version posted.
    pub record: &'a str,
    /// The version it was made to.
    pub from: &'a str,
    /// The version it made; none for a delete.
    pub to: Option<&'a str>,
    /// For [`ChangeKind::Restored`], the version it brought back.
    pub restores: Option<&'a str>,
    /// The batch that made it ([`BATCH`]), if one did.
    pub batch: Option<&'a str>,
    /// The batch it undoes ([`UNDOES_BATCH`]), if it is of an undo.
    pub undoes: Option<&'a str>,
    /// When, as its server wrote it ([`CORRECTED_AT`]).
    pub at: &'a str,
    /// Whether it led to the entry as it is now. If not, another server
    /// changed the same version, and that change won.
    pub applied: bool,
}

/// What became of an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct History<'a> {
    /// The entry's id: its first version's txid.
    pub entry: &'a str,
    /// None: deleted.
    pub current: Option<&'a str>,
    /// Every version, the first one first and then by order number.
    pub versions: Vec<&'a str>,
    /// Every change, by its order number, so no server's clock decides.
    pub changes: Vec<Change<'a>>,
}

/// What the records held say about each other.
#[derive(Debug, Clone, Default)]
pub(crate) struct Corrections {
    /// Reversals, by the version they reverse.
    reversals: HashMap<String, Vec<String>>,
    /// Reversals, by the replacement they name.
    edits: HashMap<String, Vec<String>>,
    /// Versions posted again, by the delete they follow.
    follows: HashMap<String, Vec<String>>,
    /// Replacements, by the version they were made from.
    replacements: HashMap<String, Vec<String>>,
    /// The reversals that take effect, with the version each reverses, and
    /// what they do: the versions they reverse, the replacements they bring in
    /// and the versions they settle.
    effective: HashMap<String, String>,
    reversed: HashSet<String>,
    brought_in: HashSet<String>,
    settled: HashSet<String>,
    /// Each version joined to another of its entry, towards the one that
    /// stands for the entry.
    joined: HashMap<String, String>,
    /// The entries, by the version that stands for each.
    entries: HashMap<String, Entry>,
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
            if let Some(delete) = record.metadata.get(FOLLOWS) {
                add(&mut self.follows, delete, identifier);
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
            if self.effective.contains_key(&reversal) {
                continue;
            }
            if let Some((version, record)) = taking_effect(&reversal, held) {
                self.reversed.insert(version.to_owned());
                versions.push(version.to_owned());
                if let Some(replacement) = record.metadata.get(REPLACED_BY) {
                    self.brought_in.insert(replacement.clone());
                    versions.push(replacement.clone());
                }
                versions.extend(self.follows.get(&reversal).into_iter().flatten().cloned());
                let settled = record.metadata.get(SETTLES).into_iter();
                for other in settled
                    .flat_map(|others| others.split(' '))
                    .take(MAXIMUM_SETTLED)
                {
                    self.settled.insert(other.to_owned());
                    versions.push(other.to_owned());
                }
                counts.insert(reversal.clone(), false);
                self.effective.insert(reversal, version.to_owned());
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
            let versions = self.entries.entry(entry.clone());
            let versions = &mut versions.or_insert_with(|| Entry::of(&entry)).live;
            if live {
                versions.insert(place);
            } else {
                versions.remove(&place);
            }
            entries.insert(entry);
        }
        for entry in entries {
            if let Some(current) = self.current_of(&entry) {
                counts.insert(current.to_owned(), true);
            }
        }
        counts
    }

    /// Whether the version is live: not reversed, and for a replacement, not
    /// settled, and brought in by a reversal, or posted again after the delete
    /// of what it was made from, if that is held.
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
            && (self.is_brought_in(identifier, version, held)
                || !held(older).is_some_and(is_version))
    }

    /// Whether the replacement `identifier` takes the place of what it was
    /// made from: a reversal brought it in, or it follows the delete of it.
    fn is_brought_in<'a>(
        &self,
        identifier: &str,
        version: &Transaction,
        held: &impl Fn(&str) -> Option<&'a Transaction>,
    ) -> bool {
        self.brought_in.contains(identifier) || self.follows_the_delete(version, held).is_some()
    }

    /// The delete `version` follows, if it was posted again after it: one that
    /// takes effect, of the version it was made from.
    fn follows_the_delete<'a, 'b>(
        &self,
        version: &'b Transaction,
        held: &impl Fn(&str) -> Option<&'a Transaction>,
    ) -> Option<&'b str> {
        let delete = version.metadata.get(FOLLOWS)?;
        let reversed = self.effective.get(delete);
        let is_delete =
            held(delete).is_some_and(|record| !record.metadata.contains_key(REPLACED_BY));
        (is_delete && reversed.is_some() && reversed == version.metadata.get(REPLACES))
            .then_some(delete.as_str())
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
        let entry = self.entries.get(self.standing_for(identifier));
        let versions = entry.into_iter().flat_map(|entry| entry.live.iter().rev());
        versions.map(|(_, version)| version.as_str())
    }

    /// [`Self::entry_of`] for a reader: a few steps, since [`Self::join`] puts
    /// the smaller entry under the larger.
    fn standing_for<'a>(&'a self, identifier: &'a str) -> &'a str {
        let mut entry = identifier;
        while let Some(next) = self.joined.get(entry) {
            entry = next;
        }
        entry
    }

    /// The first version of the entry `identifier` is a version of, or the
    /// reversal of one: itself, for a record no correction names.
    pub(crate) fn first_version<'a>(&'a self, identifier: &'a str) -> &'a str {
        let version = self.effective.get(identifier);
        let version = version.map_or(identifier, String::as_str);
        let entry = self.entries.get(self.standing_for(version));
        entry.map_or(version, |entry| entry.first.as_str())
    }

    /// `replacement`, so far the first version of its entry, was made from
    /// `older`: the two are one entry. The smaller goes under the larger, and
    /// the fewer live versions move to the more.
    fn join(&mut self, replacement: &str, older: &str, counts: &mut BTreeMap<String, bool>) {
        let (mut from, mut to) = (self.entry_of(replacement), self.entry_of(older));
        for entry in [&from, &to] {
            self.stop_counting(entry, counts);
        }
        let mut take = |entry: &str| {
            let held = self.entries.remove(entry);
            held.unwrap_or_else(|| Entry::of(entry))
        };
        let (mut newer, mut joined) = (take(&from), take(&to));
        if newer.versions > joined.versions {
            std::mem::swap(&mut from, &mut to);
        }
        joined.versions += newer.versions;
        if newer.live.len() > joined.live.len() {
            std::mem::swap(&mut newer.live, &mut joined.live);
        }
        joined.live.extend(newer.live);
        self.entries.insert(to.clone(), joined);
        self.joined.insert(from, to);
    }

    /// The current version of the entry `entry` stands for.
    fn current_of(&self, entry: &str) -> Option<&str> {
        let (_, current) = self.entries.get(entry)?.live.last()?;
        Some(current)
    }

    fn stop_counting(&self, entry: &str, counts: &mut BTreeMap<String, bool>) {
        if let Some(current) = self.current_of(entry) {
            counts.insert(current.to_owned(), false);
        }
    }

    /// The history of the entry `identifier` is a version of, or the reversal
    /// of one. A replacement no reversal has brought in is left out. Costs
    /// what the entry has.
    pub(crate) fn history<'a>(
        &'a self,
        identifier: &'a str,
        held: &impl Fn(&str) -> Option<&'a Transaction>,
    ) -> History<'a> {
        let entry = self.first_version(identifier);
        let named = |by: &'a HashMap<String, Vec<String>>, version: &str| {
            by.get(version).into_iter().flatten().map(String::as_str)
        };
        let mut versions = Vec::new();
        let mut next = vec![entry];
        while let Some(version) = next.pop() {
            let brought_in =
                held(version).is_some_and(|record| self.is_brought_in(version, record, held));
            if version == entry || brought_in {
                versions.push(version);
            }
            // What names a reversal is an entry of its own.
            if held(version).is_some_and(is_version) {
                next.extend(named(&self.replacements, version));
            }
        }
        versions.sort_by_cached_key(|version| {
            let order = held(version).and_then(edit_order);
            (*version != entry, order, *version)
        });
        let mut changes = Vec::new();
        for version in &versions {
            for reversal in named(&self.reversals, version) {
                let Some(record) = held(reversal).filter(|_| self.effective.contains_key(reversal))
                else {
                    continue;
                };
                let value = |key: &str| record.metadata.get(key).map(String::as_str);
                let to = value(REPLACED_BY);
                let order = match to {
                    Some(to) => held(to).and_then(edit_order),
                    None => edit_order(record),
                };
                let made = to.and_then(held);
                let restores = made.and_then(|made| made.metadata.get(RESTORES));
                let voids = made.is_some_and(is_voided) && !held(version).is_some_and(is_voided);
                // An edit keeps an entry's bank links: only a match adds
                // one, and only an unmatch takes one off.
                let bank_links = |entry: Option<&'a Transaction>| -> BTreeSet<&'a str> {
                    let links = entry.into_iter().flat_map(|entry| &entry.links);
                    let links = links.filter(|link| is_bank_link(link));
                    links.map(String::as_str).collect()
                };
                let (before, after) = (bank_links(held(version)), bank_links(made));
                let matches = after.difference(&before).next().is_some();
                let unmatches = before.difference(&after).next().is_some();
                let change = Change {
                    kind: match to {
                        Some(_) if restores.is_some() => ChangeKind::Restored,
                        Some(_) if voids => ChangeKind::Voided,
                        Some(_) if matches => ChangeKind::Matched,
                        Some(_) if unmatches => ChangeKind::Unmatched,
                        Some(_) => ChangeKind::Edited,
                        None => ChangeKind::Deleted,
                    },
                    record: reversal,
                    from: version,
                    to,
                    restores: restores.map(String::as_str),
                    batch: value(BATCH),
                    undoes: value(UNDOES_BATCH),
                    at: value(CORRECTED_AT).unwrap_or_default(),
                    applied: false,
                };
                changes.push((order, change));
            }
            // Posted again after a delete of the version it was made from.
            let Some(record) = held(version) else {
                continue;
            };
            let older = record.metadata.get(REPLACES).map(String::as_str);
            if let (Some(_), Some(from)) = (self.follows_the_delete(record, held), older) {
                let at = record.metadata.get(CORRECTED_AT).map(String::as_str);
                let change = Change {
                    kind: if record.metadata.contains_key(RESTORES) {
                        ChangeKind::Restored
                    } else {
                        ChangeKind::PostedAgain
                    },
                    record: version,
                    from,
                    to: Some(version),
                    restores: record.metadata.get(RESTORES).map(String::as_str),
                    batch: record.metadata.get(BATCH).map(String::as_str),
                    undoes: record.metadata.get(UNDOES_BATCH).map(String::as_str),
                    at: at.unwrap_or_default(),
                    applied: false,
                };
                changes.push((edit_order(record), change));
            }
        }
        changes.sort_by_key(|(order, change)| (*order, change.to.is_none(), change.record));
        let mut changes: Vec<Change<'_>> = changes.into_iter().map(|(_, change)| change).collect();
        let current = match self.entries.get(self.standing_for(entry)) {
            Some(_) => self.current_of(self.standing_for(entry)),
            None => Some(entry),
        };
        // The version the last delete deleted.
        let deletes = changes.iter().rev().find(|change| change.to.is_none());
        let deleted = deletes.map(|change| change.from);
        // The way from the first version to the entry as it is now, and the
        // deletes on it that a version posted again follows.
        let mut way = HashSet::new();
        let mut followed = HashSet::new();
        let mut last = current.or(deleted);
        while let Some(version) = last {
            way.insert(version);
            let record = held(version);
            followed.extend(record.and_then(|record| self.follows_the_delete(record, held)));
            let older = record.and_then(|version| version.metadata.get(REPLACES));
            last = older.map(String::as_str).filter(|_| version != entry);
        }
        for change in &mut changes {
            change.applied = match change.to {
                Some(to) => way.contains(to),
                None => {
                    (current.is_none() && deleted == Some(change.from))
                        || followed.contains(change.record)
                }
            };
        }
        History {
            entry,
            current,
            versions,
            changes,
        }
    }

    /// The reversals that take effect, each with the version it reverses, in
    /// no order.
    pub(crate) fn effective(&self) -> impl Iterator<Item = (&str, &str)> {
        let effective = self.effective.iter();
        effective.map(|(reversal, version)| (reversal.as_str(), version.as_str()))
    }

    /// The versions that follow a delete, posted again or restored, in no
    /// order.
    pub(crate) fn following(&self) -> impl Iterator<Item = &str> {
        self.follows.values().flatten().map(String::as_str)
    }

    /// The first versions of the entries with no live version, in no order.
    pub(crate) fn deleted(&self) -> impl Iterator<Item = &str> {
        let deleted = self.entries.values().filter(|entry| entry.live.is_empty());
        deleted.map(|entry| entry.first.as_str())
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
