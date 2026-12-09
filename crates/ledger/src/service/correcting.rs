//! Editing and deleting entries (`docs/build-log/014-corrections`, unit 2).
//!
//! A change is worked out and checked in full before anything of it is
//! staged, so an edit never leaves one of its two records. What the records
//! mean is [`crate::corrections`]'s.

use super::*;
use crate::corrections::{
    reversal_of, CLIENT_KEY_PREFIX, EDIT_ORDER, MAXIMUM_SETTLED, NODE_KEYS, REPLACES, REVERSES,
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
        let replacement = Self::own_transaction(input, own, writer.entered_by)?;
        // Its size before its lines are matched, which costs their number
        // squared; again below, with what it keeps.
        let directive = Directive::Transaction(replacement);
        enforce_resource_limits_as_stamped(&directive, self.stamps_format())?;
        let Directive::Transaction(mut replacement) = directive else {
            unreachable!("constructed as a transaction directly above")
        };
        keep_what_a_client_cannot_send(&version, &mut replacement)?;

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
        let reversal = self.reversal(identifier, &version, Some(&replaced_by), &writer)?;

        let accounts = accounts_of([&version, &replacement]);
        Assertions::on(self, &accounts).check(&added(&version, Some(&replacement)))?;
        (writer.fits)(&[replacement_record, Directive::Transaction(reversal.clone())])?;

        self.stage_own_transaction(replacement, None, writer.sign)?;
        // Its only parent, so a peer never takes the reversal without it.
        let reversed = self.stage_own_transaction(reversal, Some(&replaced_by), writer.sign)?;
        Ok(EditOutcome {
            transaction_identifier: replaced_by.clone(),
            written: vec![replaced_by, reversed.transaction_identifier],
        })
    }

    /// Delete the entries whose current versions are `identifiers`, each on
    /// its own, in memory only: the txid of each one's reversal, or why it is
    /// refused.
    pub fn delete_transactions_staged(
        &mut self,
        identifiers: &[&str],
        mut writer: ChangeWriter<'_>,
    ) -> Vec<Result<String, ServiceError>> {
        let versions = identifiers
            .iter()
            .filter_map(|identifier| self.version_to_change(identifier).ok());
        let accounts = accounts_of(versions);
        // Read once for them all, then kept up with each delete.
        let mut assertions = Assertions::on(self, &accounts);
        identifiers
            .iter()
            .map(|identifier| self.delete_one(identifier, &mut assertions, &mut writer))
            .collect()
    }

    fn delete_one(
        &mut self,
        identifier: &str,
        assertions: &mut Assertions,
        writer: &mut ChangeWriter<'_>,
    ) -> Result<String, ServiceError> {
        let version = self.version_to_change(identifier)?.clone();
        self.require_current(identifier)?;
        let reversal = self.reversal(identifier, &version, None, writer)?;
        let added = added(&version, None);
        assertions.check(&added)?;
        (writer.fits)(&[Directive::Transaction(reversal.clone())])?;
        let reversed = self.stage_own_transaction(reversal, None, writer.sign)?;
        assertions.keep(&added);
        Ok(reversed.transaction_identifier)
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
        // Until the bank feed knows about changes (unit 4): a deleted one
        // would be in neither the books nor the inbox.
        if version.links.iter().any(|link| link.starts_with("plaid-")) {
            return Err(ServiceError::NotEditable {
                reason: "An entry from the bank feed can't be changed yet",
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

fn accounts_of<'a>(entries: impl IntoIterator<Item = &'a Transaction>) -> HashSet<String> {
    let postings = entries.into_iter().flat_map(|entry| &entry.postings);
    postings.map(|posting| posting.account.clone()).collect()
}

/// The keys of an entry or a line that the node doesn't write.
fn own_keys(metadata: &Metadata) -> impl Iterator<Item = (&String, &String)> {
    metadata.iter().filter(|(key, _)| {
        !key.starts_with("openledger-")
            && *key != crate::access_record::ENTERED_BY
            && !NODE_KEYS.contains(&key.as_str())
    })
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

fn added<'a>(old: &'a Transaction, new: Option<&'a Transaction>) -> Added<'a> {
    let mut added = Added::new();
    for (entry, takes_back) in [(Some(old), true), (new, false)] {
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
