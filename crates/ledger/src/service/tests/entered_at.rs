//! When an entry was entered (`docs/build-log/011-web-ui-on-gl-node`, unit 26):
//! signed with it, part of its txid, and never what makes a retry another entry.

use super::*;
use crate::access_record::{entered_at, is_node_key, ENTERED_AT};

const FIRST: &str = "2026-12-15T09:00:00Z";
const LATER: &str = "2026-12-15T09:00:01Z";
const ANA: &str = "u_000000000000000a";

fn enter(
    service: &mut LedgerService,
    input: TransactionInput,
    by: Option<&str>,
    at: Option<&str>,
) -> Result<AppendOutcome, ServiceError> {
    let entered = Entered { by, at };
    let own = EntryMetadata::default();
    let outcome = service.append_transaction_staged_with(input, own, entered, |_, _, _| None)?;
    service.persist_or_reload().expect("commits");
    Ok(outcome)
}

fn time_of<'a>(service: &'a LedgerService, identifier: &str) -> Option<&'a str> {
    let record = service.get_directive(identifier).expect("the entry");
    entered_at(record.metadata())
}

/// An entry sent again, later, is the one there, with its first time: in
/// memory and after a restart, whatever order the books hold them in, and for
/// one written before entries had times. Another person's is another entry.
///
/// Bug-catch: WU-R297 (a retry not looked for), WU-R298 (the index not moved
/// when the books are sorted at boot), WU-R299 (an entry without a time not
/// found).
#[test]
fn a_retry_is_the_first_entry_whenever_it_was_entered() {
    let (mut service, path) = setup_with_accounts();
    let input = |narration: &str| narrated_input(make_date(2024, 3, 9), narration);
    // One day's, so the books hold them as entered and the file by their text:
    // a restart reads them in one order and puts them in the other.
    let names = ["d", "b", "c", "a"];
    let first: Vec<String> = names
        .iter()
        .map(|name| {
            let outcome = enter(&mut service, input(name), Some(ANA), Some(FIRST));
            let outcome = outcome.expect("entered");
            assert!(!outcome.already_existed);
            outcome.transaction_identifier
        })
        .collect();
    let untimed = enter(&mut service, input("untimed"), Some(ANA), None).expect("entered");
    assert_eq!(time_of(&service, &untimed.transaction_identifier), None);

    for restarted in [false, true] {
        if restarted {
            service = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
        }
        let held = service.dag().length();
        for (name, identifier) in names.iter().zip(&first) {
            let retry = enter(&mut service, input(name), Some(ANA), Some(LATER)).expect("there");
            assert!(retry.already_existed, "{name}, restarted: {restarted}");
            assert_eq!(&retry.transaction_identifier, identifier, "{name}");
            assert_eq!(time_of(&service, identifier), Some(FIRST));
        }
        let retry = enter(&mut service, input("untimed"), Some(ANA), Some(LATER)).expect("there");
        assert_eq!(retry.transaction_identifier, untimed.transaction_identifier);
        assert!(retry.already_existed);
        assert_eq!(service.dag().length(), held, "restarted: {restarted}");
    }

    for by in [None, Some("u_000000000000000b")] {
        let theirs = enter(&mut service, input("d"), by, Some(FIRST)).expect("entered");
        assert!(!theirs.already_existed, "{by:?}");
    }
    remove_ledger_and_journal(&path);
}

/// An edit's version has the edit's time, and one that changes nothing is
/// still no edit. The old version's retry is refused as before, and so is a
/// deleted entry's.
///
/// Bug-catch: WU-R300 (an edit keeping the old version's time), CO-R51 and CO-R58 (a
/// retry of an entry changed since answered as if it were there).
#[test]
fn an_edit_has_its_own_time() {
    let (mut service, path) = setup_with_accounts();
    let old = enter(&mut service, balanced_input(), None, Some(FIRST)).expect("entered");
    let old = old.transaction_identifier;
    let edit = |service: &mut LedgerService, input: TransactionInput| {
        let writer = ChangeWriter {
            entered_by: None,
            corrected_at: LATER,
            fits: &mut |_| Ok(()),
            sign: &|_, _, _| None,
            batch: None,
            undoes: None,
        };
        let own = EntryMetadata::default();
        service
            .edit_transaction_staged(&old, input, own, writer)
            .expect("edited")
    };
    let same = edit(&mut service, balanced_input());
    assert!(same.written.is_empty(), "{same:?}");
    let changed = TransactionInput {
        narration: Some("Changed".to_owned()),
        ..balanced_input()
    };
    let current = edit(&mut service, changed).transaction_identifier;
    assert_eq!(time_of(&service, &old), Some(FIRST));
    assert_eq!(time_of(&service, &current), Some(LATER));

    let retry = enter(&mut service, balanced_input(), None, Some(LATER));
    assert!(
        matches!(&retry, Err(ServiceError::NotCurrent { current: Some(now) }) if *now == current),
        "{retry:?}"
    );
    let writer = ChangeWriter {
        entered_by: None,
        corrected_at: LATER,
        fits: &mut |_| Ok(()),
        sign: &|_, _, _| None,
        batch: None,
        undoes: None,
    };
    let deletion = Deletion {
        identifier: &current,
        excluded_from_inbox: false,
    };
    let deleted = service.delete_transactions_staged(&[deletion], writer);
    assert!(deleted[0].is_ok(), "{deleted:?}");
    let retry = enter(&mut service, balanced_input(), None, Some(LATER));
    assert!(
        matches!(retry, Err(ServiceError::EntryDeleted)),
        "{retry:?}"
    );
    remove_ledger_and_journal(&path);
}

/// No client sends the time, and one that isn't a time as the node writes it,
/// which anyone may type into the file, is not read as one.
///
/// Bug-catch: WU-R301 (a client's key taken), WU-R303 (any text read as a
/// time).
#[test]
fn no_client_says_when_an_entry_was_entered() {
    let (mut service, path) = setup_with_accounts();
    let own = EntryMetadata {
        entry: BTreeMap::from([(ENTERED_AT.to_owned(), FIRST.to_owned())]),
        postings: vec![],
    };
    let entered = Entered::default();
    let refused =
        service.append_transaction_staged_with(balanced_input(), own, entered, |_, _, _| None);
    assert!(matches!(refused, Err(ServiceError::InvalidInput { .. })));
    let refused = enter(&mut service, balanced_input(), None, Some("noon"));
    assert!(matches!(refused, Err(ServiceError::InvalidInput { .. })));

    let read = |value: &str| {
        let metadata = BTreeMap::from([(ENTERED_AT.to_owned(), value.to_owned())]);
        entered_at(&metadata).map(str::to_owned)
    };
    assert_eq!(read(FIRST).as_deref(), Some(FIRST));
    for not_a_time in [
        "",
        "noon",
        "2026-12-15",
        "2026-12-15 09:00:00Z",
        "2026-12-15T9:00:00Z",
        "2026-12-15T09:00:00+01:00",
        "2026-12-15T09:00:00.5Z",
        "2026-02-30T09:00:00Z",
    ] {
        assert_eq!(read(not_a_time), None, "{not_a_time:?}");
    }
    for key in ["entered-by", "entered-at", "replaces-txid", "openledger-x"] {
        assert!(is_node_key(key), "{key}");
    }
    assert!(!is_node_key("ui-id"));
    remove_ledger_and_journal(&path);
}

/// The documented repair of a damaged record, its `openledger-` lines removed
/// from the file, gives an entry with a time its id back.
#[test]
fn a_repaired_entry_is_the_same_with_its_time() {
    let (mut service, path) = setup_with_accounts();
    let entry = enter(&mut service, balanced_input(), None, Some(FIRST)).expect("entered");
    let identifier = entry.transaction_identifier;
    drop(service);
    let record = text_of_the_entry(&path);
    let repaired: String = record
        .lines()
        .filter(|line| !line.trim_start().starts_with("openledger-"))
        .map(|line| format!("{line}\n"))
        .collect();
    replace_in_the_file(&path, &record, &repaired);
    let service = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    assert_eq!(time_of(&service, &identifier), Some(FIRST));
    remove_ledger_and_journal(&path);
}

/// An entry the node holds back, here because its parent is gone, and that is
/// sent again meanwhile is that entry, with its time: one record, not two once
/// the other is repaired.
///
/// Bug-catch: WU-R302 (a second entry beside the one held back).
#[test]
fn an_entry_held_back_and_sent_again_is_one() {
    for (at, kept) in [(Some(FIRST), Some(FIRST)), (None, None)] {
        let (mut service, path) = setup_with_accounts();
        let entry = enter(&mut service, balanced_input(), Some(ANA), at).expect("entered");
        let identifier = entry.transaction_identifier;
        drop(service);
        let record = text_of_the_entry(&path);
        let line = record
            .lines()
            .find(|line| line.contains("openledger-parents"))
            .expect("its parents");
        let gone = format!("  openledger-parents: \"{}\"", "f".repeat(64));
        replace_in_the_file(&path, &record, &record.replace(line, &gone));

        let mut service =
            LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
        assert!(service.get_directive(&identifier).is_none(), "held back");
        assert_eq!(service.quarantined_count(), 1);
        let again = enter(&mut service, balanced_input(), Some(ANA), Some(LATER)).expect("sent");
        assert!(!again.already_existed, "it wasn't in the books");
        assert_eq!(again.transaction_identifier, identifier, "{at:?}");
        assert_eq!(time_of(&service, &identifier), kept);
        assert_eq!(service.quarantined_count(), 0);
        remove_ledger_and_journal(&path);
    }
}

/// The one transaction in the ledger file, as it is written there.
fn text_of_the_entry(path: &Path) -> String {
    let text = std::fs::read_to_string(path).expect("the file");
    let block = text
        .split("\n\n")
        .find(|block| block.contains(" * ") && block.contains("Assets:Cash"));
    block.expect("the entry").trim_end().to_owned() + "\n"
}

fn replace_in_the_file(path: &Path, old: &str, new: &str) {
    let text = std::fs::read_to_string(path).expect("the file");
    assert_eq!(text.matches(old).count(), 1, "{old}");
    std::fs::write(path, text.replace(old, new)).expect("written");
}
