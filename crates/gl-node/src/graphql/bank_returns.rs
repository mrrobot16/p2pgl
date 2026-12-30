//! A deleted entry from the bank feed goes back to the bank inbox
//! (`docs/build-log/014-corrections`, unit 4a).
//!
//! Any server may delete such an entry; only the one that holds the
//! company's banks has the inbox. That server puts the bank transaction back,
//! waiting to be booked again, or among the ignored when the delete excluded
//! it ([`EXCLUDED_FROM_INBOX`]). It does so lazily: before the inbox is read
//! or changed, and right after a delete made on it. Each delete is put back
//! once ([`InboxContents::returned`]), with every other delete of the same
//! version; one whose bank account no bank connection maps now, or that finds
//! the inbox full, waits.
//!
//! A deleted entry that is restored (016) takes its transaction out of the
//! inbox again, once, by the same note.
//!
//! What the bank did since it was booked decides what goes back (unit 4b,
//! [`InboxContents::bank_changes`]): the bank's version when it changed it,
//! nothing when it withdrew it.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use ledger::corrections::{BANK_LINK_PREFIX, EXCLUDED_FROM_INBOX};
use ledger::read_model::{DeletedEntry, ReadModel};

use super::SharedLedger;
use crate::bank_inbox::{
    BankInbox, IgnoredTransaction, InboxContents, InboxTransaction, MAXIMUM_IGNORED,
    MAXIMUM_WAITING,
};
use crate::plaid::{BankConnection, PlaidError, PlaidService};

/// Why an excluded transaction is among the ignored.
const EXCLUDED_REASON: &str = "Deleted from the books, and excluded from the bank inbox";

/// The bank account each mapped ledger account is, by ledger account: the
/// first by bank and account where several are mapped to one.
pub(super) type BankAccounts = BTreeMap<String, (String, String)>;

/// The ledger accounts `connections` map, each to its bank account.
pub(super) fn bank_accounts(connections: Vec<BankConnection>) -> BankAccounts {
    let mut owners = BankAccounts::new();
    for connection in connections {
        for account in connection.accounts {
            let Some(ledger_account) = account.ledger_account else {
                continue;
            };
            let owner = (
                connection.item_identifier.clone(),
                account.account_identifier,
            );
            let held = owners
                .entry(ledger_account)
                .or_insert_with(|| owner.clone());
            if owner < *held {
                *held = owner;
            }
        }
    }
    owners
}

/// A deleted entry from the bank feed not put back yet, and what its bank
/// transaction was.
struct Deleted {
    /// The deletes of the version deleted, which are handled together.
    deletes: Vec<String>,
    /// From the delete that deleted it.
    excluded: bool,
    at: String,
    by: Option<String>,
    account: String,
    transaction: InboxTransaction,
}

/// What a reconcile found: the deletes with nothing to put back, and the
/// entries to put back.
#[derive(Default)]
struct Found {
    settled: Vec<String>,
    deleted: Vec<Deleted>,
}

/// Put back the bank transactions of the entries from the bank feed deleted
/// since, into `inbox`, which the caller holds. Nothing on a server with no
/// bank connected. How many were put back.
///
/// It looks at the deletes not handled yet only: with none, a pass over the
/// deletes in the books, and no history is read.
///
/// A restored entry's transaction leaves the inbox first (016), and the
/// deletes are read from the same books: so a delete made after a restore
/// puts the transaction where that delete says, waiting or ignored.
pub(super) async fn put_back_deleted(
    plaid: &PlaidService,
    ledger: &SharedLedger,
    inbox: &mut BankInbox,
) -> Result<usize, PlaidError> {
    let owners = bank_accounts(plaid.connections().await?);
    // With no bank mapped, only a delete of what the bank withdrew is settled.
    let changes = &inbox.contents().bank_changes;
    let no_deletes =
        owners.is_empty() && changes.values().all(|change| change.transaction.is_some());
    let (restored, found) = {
        let service = ledger.read().await;
        let (read_model, returned) = (service.read_model(), &inbox.contents().returned);
        let found = if no_deletes {
            Found::default()
        } else {
            find(read_model, returned, BANK_LINK_PREFIX)
        };
        (restored(read_model, returned, BANK_LINK_PREFIX), found)
    };
    if restored.is_empty() && found.settled.is_empty() && found.deleted.is_empty() {
        return Ok(0);
    }
    let put_back = inbox.update(|contents| {
        take_out(contents, restored);
        put_back(contents, found, &owners)
    })?;
    for identifier in &put_back {
        inbox.forget_booked(identifier);
    }
    if !put_back.is_empty() {
        tracing::info!(
            put_back = put_back.len(),
            "deleted entries' bank transactions put back in the bank inbox"
        );
    }
    Ok(put_back.len())
}

/// Whether `entry` is the bank's by a link of the kind `prefix` begins: a
/// bank feed's, or a statement's (017 unit 5b), each put back by its own
/// inbox.
fn of_the_kind(entry: &ledger::model::Transaction, prefix: &str) -> bool {
    entry.links.iter().any(|link| link.starts_with(prefix))
}

/// The bank statements' side of [`put_back_deleted`] (017 unit 5b), into
/// the statements' rows, which the caller holds: a deleted entry booked
/// from a statement goes back among them, waiting, or ignored when its
/// delete said to exclude it; a restored one leaves. Only a row this server
/// remembers (`statement_rows`), with the upload that still has it, if one
/// does: a row whose statement was sent to another server is that
/// server's. How many went back.
pub(super) async fn put_back_statements(
    ledger: &SharedLedger,
    inbox: &mut BankInbox,
) -> Result<usize, crate::bank_inbox::InboxError> {
    let prefix = ledger::corrections::STATEMENT_LINK_PREFIX;
    let (restored, found) = {
        let service = ledger.read().await;
        let (read_model, returned) = (service.read_model(), &inbox.contents().returned);
        (
            restored(read_model, returned, prefix),
            find(read_model, returned, prefix),
        )
    };
    if restored.is_empty() && found.settled.is_empty() && found.deleted.is_empty() {
        return Ok(0);
    }
    inbox.update(|contents| {
        take_out(contents, restored);
        put_back_rows(contents, found)
    })
}

/// Put each statement's row of `found` back in `contents`, and note its
/// deletes (017 unit 5b): how many went back. A row this server never had,
/// or holds already, puts nothing back and its delete is handled.
fn put_back_rows(contents: &mut InboxContents, found: Found) -> usize {
    contents.returned.extend(found.settled);
    let mut put_back = 0;
    for mut deleted in found.deleted {
        let identifier = deleted.transaction.transaction_identifier.clone();
        let mut rows = contents.statement_rows.iter();
        let row = rows.find(|row| row.identifier == identifier);
        // One this server never had, or holds already: its delete is
        // handled, and nothing goes back.
        let Some(row) = row.filter(|_| !contents.holds(&identifier)) else {
            contents.returned.extend(deleted.deletes);
            continue;
        };
        deleted.transaction.ledger_account = Some(row.ledger_account.clone());
        deleted.transaction.upload = row.uploads.first().cloned();
        // With no room it waits for some, as a bank feed's does: the
        // delete is left for the next call, and the others go on.
        if deleted.excluded {
            if contents.ignored.len() >= MAXIMUM_IGNORED {
                continue;
            }
            let ignored = IgnoredTransaction {
                item_identifier: String::new(),
                at: deleted.at,
                by: deleted.by.unwrap_or_else(|| "operator".to_owned()),
                reason: Some(EXCLUDED_REASON.to_owned()),
                transaction: Some(deleted.transaction),
            };
            contents.ignored.insert(identifier, ignored);
        } else {
            if contents.waiting.len() >= MAXIMUM_WAITING {
                continue;
            }
            contents.waiting.insert(identifier, deleted.transaction);
        }
        contents.returned.extend(deleted.deletes);
        put_back += 1;
    }
    put_back
}

/// The restores of entries from the bank feed that `returned` doesn't hold
/// (016), each with its bank transaction's id. One deleted again since is
/// taken out too: that delete, read from the same books, puts it back.
fn restored(
    read_model: &ReadModel,
    returned: &BTreeSet<String>,
    prefix: &str,
) -> Vec<(String, Vec<String>)> {
    let restores = read_model.restores().filter(|version| {
        of_the_kind(&version.transaction, prefix)
            && !returned.contains(&version.transaction_identifier)
    });
    restores
        .map(|version| {
            let links = version.transaction.links.iter();
            // Every row of this inbox the entry has again (018 unit 3).
            let bank = links.filter_map(|link| link.strip_prefix(prefix));
            let identifier = version.transaction_identifier.clone();
            (identifier, bank.map(str::to_owned).collect())
        })
        .collect()
}

/// Take each of `restored` out of `contents`, waiting or ignored, and note
/// its restore: each is handled once.
fn take_out(contents: &mut InboxContents, restored: Vec<(String, Vec<String>)>) {
    for (restore, bank) in restored {
        for identifier in bank {
            contents.waiting.remove(&identifier);
            contents.ignored.remove(&identifier);
        }
        contents.returned.insert(restore);
    }
}

/// The deletes of entries from the bank feed that `returned` doesn't hold,
/// by the version each deletes: put back, or settled when the entry is in the
/// books again, the delete lost to another change, or another delete of the
/// version was handled.
fn find(read_model: &ReadModel, returned: &BTreeSet<String>, prefix: &str) -> Found {
    let mut handled = HashSet::new();
    let mut pending: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (reversal, version) in read_model.deletes() {
        if returned.contains(reversal) {
            handled.insert(version);
        } else {
            pending.entry(version).or_default().push(reversal);
        }
    }
    let fetched_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut found = Found::default();
    for (version, deletes) in pending {
        let record = read_model.transaction(version);
        if !record.is_some_and(|record| of_the_kind(&record.transaction, prefix)) {
            continue;
        }
        let mut deletes: Vec<String> = deletes.into_iter().map(str::to_owned).collect();
        deletes.sort_unstable();
        let entry = read_model.deleted_entry(version);
        let entry = entry.filter(|entry| entry.change.from == version);
        let rows = entry.map(|entry| deleted(read_model, &entry, &fetched_at, prefix));
        let mut rows = rows.unwrap_or_default();
        if rows.is_empty() || handled.contains(version) {
            found.settled.extend(deletes);
            continue;
        }
        if rows.len() == 1 {
            let row = rows.remove(0);
            found.deleted.push(Deleted { deletes, ..row });
            continue;
        }
        // Several rows of this inbox on one entry (018 unit 3): each is
        // noted by itself, so that one put back doesn't settle another that
        // waits for its account or for room; the delete, once all are. The
        // note names the version deleted, not the delete: another server's
        // delete of it, arriving later, finds the row handled.
        let mut left = 0;
        for row in rows {
            let of_the_row = format!("{version} {}", row.transaction.transaction_identifier);
            if returned.contains(&of_the_row) {
                continue;
            }
            left += 1;
            let deletes = vec![of_the_row];
            found.deleted.push(Deleted { deletes, ..row });
        }
        if left == 0 {
            found.settled.extend(deletes);
        }
    }
    left_by_matches(read_model, returned, prefix, &fetched_at, &mut found);
    found
}

/// What notes that the row `link` left the version `version` it was matched
/// to, in [`InboxContents::returned`]: handled once, like a delete.
fn match_left(version: &str, link: &str) -> String {
    format!("match {version} {link}")
}

/// Add to `found` the rows of matches that are off their entries (018 unit
/// 2), to go back to the inbox as deleted entries' rows do: a match taken
/// off (`unmatchBankTransactions`, on any server), and one that lost to
/// another server's change of the same version. Each version a row was
/// matched to is looked at once it isn't current:
///
/// * the entry's current version has the row still: the match lives on, and
///   this version is settled;
/// * the entry is deleted with the row on it: the delete puts the row back
///   (above), not this;
/// * else the row is off the entry. If another entry has it by now it is
///   that entry's, and settled; if none has, it goes back as the bank sent
///   it, from what the version's line says.
fn left_by_matches(
    read_model: &ReadModel,
    returned: &BTreeSet<String>,
    prefix: &str,
    fetched_at: &str,
    found: &mut Found,
) {
    for version in read_model.matched_versions() {
        let identifier = version.transaction_identifier.as_str();
        // A version that is current has its row: one look-up, and no more.
        let current = read_model.current_version(identifier);
        if current == Some(identifier) {
            continue;
        }
        let entry = &version.transaction;
        let lines = ledger::corrections::bank_lines(entry);
        let matched_here = |line: &&ledger::corrections::BankLine<'_>| {
            line.matched && line.link.starts_with(prefix)
        };
        for line in lines.iter().filter(matched_here) {
            let note = match_left(identifier, line.link);
            if returned.contains(&note) {
                continue;
            }
            let has_it = |other: &ledger::model::Transaction| {
                other.links.iter().any(|link| link == line.link)
            };
            let on_the_entry = match current {
                Some(current) => {
                    let current = read_model.transaction(current);
                    if current.is_some_and(|current| has_it(&current.transaction)) {
                        found.settled.push(note);
                        continue;
                    }
                    false
                }
                None => {
                    let deleted = read_model.deleted_entry(identifier);
                    let with_the_row =
                        deleted.filter(|deleted| has_it(&deleted.version.transaction));
                    // Once that delete is handled this version is too: a
                    // restore makes a version of its own. So what is looked
                    // at again is only what still has something to do.
                    let handled = with_the_row.as_ref();
                    let handled =
                        handled.is_some_and(|deleted| returned.contains(deleted.change.record));
                    if handled {
                        found.settled.push(note);
                        continue;
                    }
                    with_the_row.is_some()
                }
            };
            if on_the_entry {
                continue;
            }
            let bank_identifier = line.link.strip_prefix(prefix);
            let bank_identifier = bank_identifier.filter(|rest| !rest.is_empty());
            let row = ledger::corrections::bank_row(entry, line);
            let sent = row
                .as_ref()
                .zip(bank_identifier)
                .and_then(|(row, bank_identifier)| {
                    let sent = as_the_bank_sent(row, bank_identifier, fetched_at)?;
                    Some((row.account.to_owned(), sent))
                });
            let Some((on_account, transaction)) = sent else {
                found.settled.push(note);
                continue;
            };
            if read_model.has_link(line.link) {
                found.settled.push(note);
                continue;
            }
            found.deleted.push(Deleted {
                deletes: vec![note],
                excluded: false,
                at: fetched_at.to_owned(),
                by: None,
                account: on_account,
                transaction,
            });
        }
    }
}

/// What `entry` puts back, but for the deletes it handles.
fn deleted(
    read_model: &ReadModel,
    entry: &DeletedEntry<'_>,
    fetched_at: &str,
    prefix: &str,
) -> Vec<Deleted> {
    let version = &entry.version.transaction;
    let Some(reversal) = read_model.transaction(entry.change.record) else {
        return Vec::new();
    };
    let metadata = &reversal.transaction.metadata;
    // Each row's line by the books' one rule (018): the first of an entry
    // booked from the row, the line a row was matched to, with what the
    // bank said of it there. An entry between two bank accounts has a row
    // on each (unit 3).
    let lines = ledger::corrections::bank_lines(version);
    let lines = lines.iter().filter(|line| line.link.starts_with(prefix));
    let rows = lines.filter_map(|line| {
        let identifier = line.link.strip_prefix(prefix);
        let identifier = identifier.filter(|rest| !rest.is_empty())?;
        let row = ledger::corrections::bank_row(version, line)?;
        let transaction = as_the_bank_sent(&row, identifier, fetched_at)?;
        Some(Deleted {
            deletes: Vec::new(),
            excluded: metadata
                .get(EXCLUDED_FROM_INBOX)
                .is_some_and(|value| value == "true"),
            at: entry.change.at.to_owned(),
            by: metadata.get(ledger::access_record::ENTERED_BY).cloned(),
            account: row.account.to_owned(),
            transaction,
        })
    });
    rows.collect()
}

/// `row`, a bank row as the books keep it, as the inbox holds one, with the
/// id `identifier`: what goes back to wait. On no bank's account yet.
fn as_the_bank_sent(
    row: &ledger::corrections::BankRow<'_>,
    identifier: &str,
    fetched_at: &str,
) -> Option<InboxTransaction> {
    let amount = row.amount?;
    Some(InboxTransaction {
        transaction_identifier: identifier.to_owned(),
        item_identifier: String::new(),
        account_identifier: String::new(),
        date: row.date,
        amount: amount.number,
        currency: amount.currency.clone(),
        payee: row.payee.map(str::to_owned),
        description: row.description.map(str::to_owned),
        category: None,
        fetched_at: fetched_at.to_owned(),
        ledger_account: None,
        upload: None,
    })
}

/// Put each of `found` back in `contents`, and note its deletes: the ids of
/// those put back. One the inbox holds already is left as it is. Booking
/// refuses one whose link another entry in the books holds
/// (`ALREADY_BOOKED`), and drops it from the inbox.
///
/// One the bank withdrew isn't put back; one it changed goes back as the bank
/// has it now (unit 4b). A change is forgotten once handled; a withdrawal is
/// kept (016 unit 2), for the deleted list and a restore.
fn put_back(contents: &mut InboxContents, found: Found, owners: &BankAccounts) -> Vec<String> {
    contents.returned.extend(found.settled);
    let mut put_back = Vec::new();
    for mut deleted in found.deleted {
        let identifier = deleted.transaction.transaction_identifier.clone();
        let change = contents.bank_changes.get(&identifier);
        let withdrawn = change.is_some_and(|change| change.transaction.is_none());
        if contents.holds(&identifier) || withdrawn {
            // A withdrawal is kept (016 unit 2): the deleted entry says so,
            // and so does the entry if it is restored.
            if !withdrawn {
                contents.bank_changes.remove(&identifier);
            }
            contents.returned.extend(deleted.deletes);
            continue;
        }
        // Waits until its account is mapped again.
        let Some((item, account)) = owners.get(&deleted.account) else {
            continue;
        };
        if let Some(now) = change.and_then(|change| change.transaction.clone()) {
            deleted.transaction = now;
        }
        // The bank as it is mapped now: it may have been connected again.
        deleted.transaction.item_identifier = item.clone();
        deleted.transaction.account_identifier = account.clone();
        if deleted.excluded {
            if contents.ignored.len() >= MAXIMUM_IGNORED {
                continue;
            }
            let ignored = IgnoredTransaction {
                item_identifier: item.clone(),
                at: deleted.at,
                by: deleted.by.unwrap_or_else(|| "operator".to_owned()),
                reason: Some(EXCLUDED_REASON.to_owned()),
                transaction: Some(deleted.transaction),
            };
            contents.ignored.insert(identifier.clone(), ignored);
        } else {
            if contents.waiting.len() >= MAXIMUM_WAITING {
                continue;
            }
            contents
                .waiting
                .insert(identifier.clone(), deleted.transaction);
        }
        contents.bank_changes.remove(&identifier);
        contents.returned.extend(deleted.deletes);
        put_back.push(identifier);
    }
    put_back
}

/// [`put_back_deleted`] with the inbox opened for it, for a read of the inbox
/// or after a delete. A failure is logged: the next read tries again.
pub(super) async fn put_back_deleted_now(plaid: &PlaidService, ledger: &SharedLedger) {
    let outcome = match plaid.open_inbox().await {
        Ok(mut open) => put_back_deleted(plaid, ledger, &mut open.inbox).await,
        Err(error) => Err(error),
    };
    if let Err(error) = outcome {
        tracing::warn!(%error, "deleted entries' bank transactions not put back yet");
    }
}

/// [`put_back_deleted`] into an inbox the caller holds, before it reads or
/// changes it. A failure is logged: the next call tries again.
pub(super) async fn put_back_into(
    plaid: &PlaidService,
    ledger: &SharedLedger,
    inbox: &mut BankInbox,
) {
    if let Err(error) = put_back_deleted(plaid, ledger, inbox).await {
        tracing::warn!(%error, "deleted entries' bank transactions not put back yet");
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ledger::corrections::{reversal_of, EDIT_ORDER, STATEMENT_LINK_PREFIX};
    use ledger::hash::compute_content_identifier;
    use ledger::model::{Amount, Directive, Flag, Metadata, Posting, Transaction};
    use ledger::read_model::ReadModel;
    use rust_decimal_macros::dec;

    use super::*;
    use crate::bank_inbox::StatementRowRecord;
    use crate::plaid::BankAccount;

    fn line(account: &str, number: rust_decimal::Decimal) -> Posting {
        Posting {
            account: account.to_owned(),
            amount: Some(Amount {
                number,
                currency: "USD".to_owned(),
            }),
            cost: None,
            price: None,
            metadata: Metadata::new(),
        }
    }

    fn identifier(transaction: &Transaction) -> String {
        compute_content_identifier(&Directive::Transaction(transaction.clone()))
    }

    /// t1 booked, and deleted by two servers before they synced: the version,
    /// and the two deletes.
    fn deleted_twice() -> (Transaction, Transaction, Transaction) {
        let version = Transaction {
            date: chrono::NaiveDate::from_ymd_opt(2026, 11, 1).expect("a date"),
            flag: Flag::Complete,
            payee: Some("Corner Shop".to_owned()),
            narration: None,
            tags: Vec::new(),
            links: vec!["plaid-t1".to_owned()],
            postings: vec![
                line("Assets:Bank:Checking", dec!(-12.34)),
                line("Expenses:Office", dec!(12.34)),
            ],
            metadata: Metadata::new(),
        };
        let delete = |at: &str, order: &str| {
            let mut reversal = reversal_of(&version, &identifier(&version), None, &[], at);
            let order = (EDIT_ORDER.to_owned(), order.to_owned());
            reversal.metadata.extend([order]);
            reversal
        };
        let ours = delete("2026-12-01T10:00:00Z", "7");
        let theirs = delete("2026-12-01T09:00:00Z", "5");
        (version, ours, theirs)
    }

    fn books(records: &[&Transaction]) -> ReadModel {
        let records = records
            .iter()
            .map(|record| Directive::Transaction((*record).clone()));
        ReadModel::build(&records.collect::<Vec<_>>())
    }

    /// Two servers deleted one version. Once one delete was handled, the other,
    /// arriving later, puts nothing back; before, both are handled at once.
    ///
    /// Bug-catch: CO-R116 (a version's other delete put back again).
    #[test]
    fn two_deletes_of_one_version_put_it_back_once() {
        let (version, ours, theirs) = deleted_twice();
        let read_model = books(&[&version, &ours, &theirs]);
        let found = find(
            &read_model,
            &BTreeSet::from([identifier(&ours)]),
            BANK_LINK_PREFIX,
        );
        assert!(found.deleted.is_empty());
        assert_eq!(found.settled, [identifier(&theirs)]);

        let found = find(&read_model, &BTreeSet::new(), BANK_LINK_PREFIX);
        assert!(found.settled.is_empty());
        assert_eq!(found.deleted.len(), 1);
        let mut deletes = found.deleted[0].deletes.clone();
        deletes.sort();
        let mut expected = vec![identifier(&ours), identifier(&theirs)];
        expected.sort();
        assert_eq!(deletes, expected);
    }

    fn owners() -> BankAccounts {
        let account = ("item".to_owned(), "acc1".to_owned());
        BankAccounts::from([("Assets:Bank:Checking".to_owned(), account)])
    }

    /// With the inbox full, waiting or ignored, a delete waits: nothing is put
    /// back and the delete isn't marked handled.
    ///
    /// Bug-catch: CO-R117 (put back past the waiting limit), CO-R118 (past the
    /// ignored limit).
    #[test]
    fn a_full_inbox_leaves_the_delete_waiting() {
        let (version, ours, _) = deleted_twice();
        let read_model = books(&[&version, &ours]);
        let found = find(&read_model, &BTreeSet::new(), BANK_LINK_PREFIX);
        let template = found.deleted[0].transaction.clone();
        let mut contents = InboxContents::default();
        for index in 0..MAXIMUM_WAITING {
            let identifier = format!("w{index}");
            let transaction = InboxTransaction {
                transaction_identifier: identifier.clone(),
                ..template.clone()
            };
            contents.waiting.insert(identifier, transaction);
        }
        assert!(put_back(&mut contents, found, &owners()).is_empty());
        assert!(contents.returned.is_empty());

        let mut excluded = ours.clone();
        let mark = (EXCLUDED_FROM_INBOX.to_owned(), "true".to_owned());
        excluded.metadata.extend([mark]);
        let read_model = books(&[&version, &excluded]);
        let found = find(&read_model, &BTreeSet::new(), BANK_LINK_PREFIX);
        let mut contents = InboxContents::default();
        for index in 0..MAXIMUM_IGNORED {
            let ignored = IgnoredTransaction {
                item_identifier: "item".to_owned(),
                at: String::new(),
                by: String::new(),
                reason: None,
                transaction: None,
            };
            contents.ignored.insert(format!("i{index}"), ignored);
        }
        assert!(put_back(&mut contents, found, &owners()).is_empty());
        assert!(contents.returned.is_empty());
    }

    /// 025 (017 unit 5b's note): an entry booked from a statement's row,
    /// deleted, with the inbox full, waiting or ignored: the row waits for
    /// room, its delete left for the next call; with room it goes back, by
    /// its account and first upload, and the delete is handled.
    ///
    /// Bug-catch: IM-R134 (a statement's row put back past the waiting
    /// limit), IM-R135 (past the ignored limit).
    #[test]
    fn a_full_inbox_leaves_a_statements_row_waiting() {
        let (mut version, _, _) = deleted_twice();
        version.links = vec![format!("{STATEMENT_LINK_PREFIX}r1")];
        let version_identifier = identifier(&version);
        let at = "2026-12-01T10:00:00Z";
        let mut ours = reversal_of(&version, &version_identifier, None, &[], at);
        ours.metadata
            .extend([(EDIT_ORDER.to_owned(), "7".to_owned())]);
        let found = |delete: &Transaction| {
            let read_model = books(&[&version, delete]);
            find(&read_model, &BTreeSet::new(), STATEMENT_LINK_PREFIX)
        };
        let row = found(&ours).deleted[0]
            .transaction
            .transaction_identifier
            .clone();
        let with_the_row = || InboxContents {
            statement_rows: vec![StatementRowRecord {
                identifier: row.clone(),
                ledger_account: "Assets:Bank:Checking".to_owned(),
                known_by: "digest".to_owned(),
                uploads: vec!["upload-1".to_owned()],
                date: None,
                amount: None,
                currency: None,
                met: None,
            }],
            ..InboxContents::default()
        };

        let mut full = with_the_row();
        let template = found(&ours).deleted[0].transaction.clone();
        for index in 0..MAXIMUM_WAITING {
            let identifier = format!("w{index}");
            let transaction = InboxTransaction {
                transaction_identifier: identifier.clone(),
                ..template.clone()
            };
            full.waiting.insert(identifier, transaction);
        }
        assert_eq!(put_back_rows(&mut full, found(&ours)), 0, "no room");
        assert!(full.returned.is_empty(), "the delete waits");

        let mut room = with_the_row();
        assert_eq!(put_back_rows(&mut room, found(&ours)), 1, "with room");
        let back = &room.waiting[&row];
        assert_eq!(back.ledger_account.as_deref(), Some("Assets:Bank:Checking"));
        assert_eq!(back.upload.as_deref(), Some("upload-1"));
        assert_eq!(room.returned.len(), 1, "the delete handled");

        let mark = (EXCLUDED_FROM_INBOX.to_owned(), "true".to_owned());
        ours.metadata.extend([mark]);
        let mut full = with_the_row();
        for index in 0..MAXIMUM_IGNORED {
            let ignored = IgnoredTransaction {
                item_identifier: String::new(),
                at: String::new(),
                by: String::new(),
                reason: None,
                transaction: None,
            };
            full.ignored.insert(format!("i{index}"), ignored);
        }
        assert_eq!(
            put_back_rows(&mut full, found(&ours)),
            0,
            "no room, ignored"
        );
        assert!(full.returned.is_empty(), "the delete waits");
    }

    /// 018 unit 3: an entry with a row on each of two bank accounts, deleted.
    /// Each row goes back by itself: the one whose account is mapped at
    /// once, the other when its account is, and only then is the delete
    /// settled. A row put back and booked since isn't put back again when
    /// another server's delete of the same version arrives.
    ///
    /// Bug-catch: MB-R48 (a row noted by the delete, so that another delete
    /// puts it back again), MB-R49 (the first row back settling the delete
    /// for the row that waits), MB-R50 (the delete settled while a row
    /// waits).
    #[test]
    fn each_row_of_an_entry_goes_back_by_itself() {
        use ledger::corrections::BANK_ROW;
        let (mut version, _, _) = deleted_twice();
        version.links = vec!["plaid-t1".to_owned(), "plaid-t2".to_owned()];
        version.postings = vec![
            line("Assets:Bank:Checking", dec!(-50)),
            line("Assets:Bank:Savings", dec!(50)),
        ];
        for (posting, link) in version.postings.iter_mut().zip(["plaid-t1", "plaid-t2"]) {
            let mark = (BANK_ROW.to_owned(), link.to_owned());
            posting.metadata.extend([mark]);
        }
        let delete = |at: &str, order: &str| {
            let mut reversal = reversal_of(&version, &identifier(&version), None, &[], at);
            let order = (EDIT_ORDER.to_owned(), order.to_owned());
            reversal.metadata.extend([order]);
            reversal
        };
        let ours = delete("2026-12-01T10:00:00Z", "7");
        let theirs = delete("2026-12-01T09:00:00Z", "5");
        let waiting = |contents: &InboxContents| -> Vec<String> {
            contents.waiting.keys().cloned().collect()
        };

        // Only the checking account is mapped: its row goes back, the other
        // waits, and the delete isn't settled.
        let mut contents = InboxContents::default();
        let read_model = books(&[&version, &ours]);
        let found = find(&read_model, &contents.returned, BANK_LINK_PREFIX);
        assert_eq!(found.deleted.len(), 2);
        assert_eq!(put_back(&mut contents, found, &owners()), ["t1"]);
        assert!(!contents.returned.contains(&identifier(&ours)));

        // The row is booked from the inbox, and another server's delete of
        // the version arrives: the row isn't put back again.
        contents.waiting.remove("t1");
        let read_model = books(&[&version, &ours, &theirs]);
        let found = find(&read_model, &contents.returned, BANK_LINK_PREFIX);
        assert!(put_back(&mut contents, found, &owners()).is_empty());
        assert!(waiting(&contents).is_empty());
        assert!(!contents.returned.contains(&identifier(&ours)));

        // The savings account mapped: its row goes back, and the deletes are
        // settled by the pass after.
        let mut both = owners();
        let savings = ("item".to_owned(), "acc2".to_owned());
        both.insert("Assets:Bank:Savings".to_owned(), savings);
        let found = find(&read_model, &contents.returned, BANK_LINK_PREFIX);
        assert_eq!(put_back(&mut contents, found, &both), ["t2"]);
        let found = find(&read_model, &contents.returned, BANK_LINK_PREFIX);
        assert!(found.deleted.is_empty());
        assert!(put_back(&mut contents, found, &both).is_empty());
        for delete in [&ours, &theirs] {
            assert!(contents.returned.contains(&identifier(delete)));
        }
        // With the deletes settled, the versions' own notes are (018 unit
        // 2), and then nothing is left to look at.
        let found = find(&read_model, &contents.returned, BANK_LINK_PREFIX);
        assert!(found.deleted.is_empty());
        assert!(put_back(&mut contents, found, &both).is_empty());
        let found = find(&read_model, &contents.returned, BANK_LINK_PREFIX);
        assert!(found.deleted.is_empty() && found.settled.is_empty());
        assert_eq!(waiting(&contents), ["t2"]);
    }

    /// Two bank accounts mapped to one ledger account: the first by bank id,
    /// then account id, whatever order the banks are listed in.
    ///
    /// Bug-catch: CO-R119 (the first listed taken).
    #[test]
    fn of_two_bank_accounts_the_first_by_identifier_is_taken() {
        let connection = |item: &str, account: &str| BankConnection {
            item_identifier: item.to_owned(),
            institution_name: None,
            connected_on: None,
            accounts: vec![BankAccount {
                account_identifier: account.to_owned(),
                name: String::new(),
                mask: None,
                kind: String::new(),
                subtype: None,
                ledger_account: Some("Assets:Bank:Checking".to_owned()),
                import_from: None,
                balance: None,
            }],
            last_synced_at: None,
            last_error_code: None,
            last_notice: None,
            last_notice_at: None,
        };
        let owners = bank_accounts(vec![connection("b", "acc1"), connection("a", "acc9")]);
        let first = ("a".to_owned(), "acc9".to_owned());
        assert_eq!(owners.get("Assets:Bank:Checking"), Some(&first));
    }
}
