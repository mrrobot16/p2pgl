//! Corrections through the service (docs/build-log/014-corrections, unit 1):
//! who may write their keys, and the books after a restart.

use super::*;
use crate::corrections::{reversal_of, NODE_KEYS, REPLACES, REVERSES};

/// `transaction` as another server's record at `lamport`, a child of `parent`.
fn from_a_peer(mut transaction: Transaction, lamport: u64, parent: &str) -> Directive {
    for (key, value) in [
        ("openledger-author", "peer-remote"),
        ("openledger-lamport", &lamport.to_string()),
        ("openledger-parents", parent),
    ] {
        transaction
            .metadata
            .insert(key.to_owned(), value.to_owned());
    }
    Directive::Transaction(transaction)
}

/// Another server's edit: the books, `verify`'s assertion and the clean file
/// have the corrected entry only, with no correction key in the file, before
/// and after a restart. The node's own file keeps all three records.
///
/// Bug-catch: CO-R18 (the clean file made from every record), CO-R19 (the
/// correction keys left in it).
#[test]
fn a_peers_edit_is_in_the_books_after_a_restart() {
    let (mut service, path) = setup_with_accounts();
    append_to_file(&path, "\n2024-02-01 balance Assets:Cash  80 USD\n");
    service.reconcile_file().expect("the assertion is taken");
    let old = service
        .append_transaction(balanced_input())
        .expect("the entry")
        .transaction_identifier;
    let Some(Directive::Transaction(version)) = service.get_directive(&old).cloned() else {
        panic!("a transaction");
    };
    let mut replacement = version.clone();
    replacement.narration = Some("Corrected".to_owned());
    replacement.metadata = BTreeMap::from([(REPLACES.to_owned(), old.clone())]);
    for (posting, number) in replacement.postings.iter_mut().zip([dec!(80), dec!(-80)]) {
        posting.amount.as_mut().expect("an amount").number = number;
    }
    let new = service
        .insert_remote_directive(from_a_peer(replacement, 20, &old))
        .expect("the replacement")
        .expect("new");
    let cash = |service: &LedgerService| {
        let balance = service.read_model().account_balance("Assets:Cash", None);
        balance.and_then(|entry| entry.balances.get("USD").copied())
    };
    assert_eq!(cash(&service), Some(dec!(100)), "half an edit");
    let reversal = reversal_of(&version, &old, Some(&new), &[], "2026-12-08T10:00:00Z");
    service
        .insert_remote_directive(from_a_peer(reversal, 21, &new))
        .expect("the reversal");

    let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    for (when, service) in [("live", &service), ("rebooted", &rebooted)] {
        assert_eq!(cash(service), Some(dec!(80)), "{when}");
        let report = crate::verify::verify_dag(service.dag(), service.read_model());
        assert!(
            report.ok && report.assertions.passed() == 1,
            "{when}: {report:?}"
        );
        let clean =
            crate::serialize::clean_file_serialize(&service.current_directives(), &BTreeMap::new());
        assert_eq!(clean.matches(" * ").count(), 1, "{when}: {clean}");
        assert!(clean.contains("Corrected"), "{when}: {clean}");
        assert!(clean.contains("balance Assets:Cash"), "{when}: {clean}");
        assert!(!clean.contains("-txid"), "{when}: {clean}");
    }
    let file = std::fs::read_to_string(&path).expect("the node's file");
    assert!(
        file.contains("Funding") && file.contains(REVERSES),
        "{file}"
    );
    remove_ledger_and_journal(&path);
}

/// Only the node writes a correction's keys: a client's entry with one is
/// refused, and so is a typed one, live and at boot. Either could otherwise
/// take an entry out of the books with no check.
///
/// Bug-catch: CO-R20 (a client's key taken), CO-R21 (a typed one taken).
#[test]
fn only_the_node_writes_a_corrections_keys() {
    let (mut service, path) = setup_with_accounts();
    let old = service
        .append_transaction(balanced_input())
        .expect("the entry")
        .transaction_identifier;
    let before = service.dag().length();
    for key in NODE_KEYS {
        let own = EntryMetadata {
            entry: BTreeMap::from([(key.to_owned(), old.clone())]),
            postings: vec![],
        };
        let refused =
            service.append_transaction_staged_with(balanced_input(), own, None, |_, _, _| None);
        assert!(
            matches!(refused, Err(ServiceError::InvalidInput { .. })),
            "{key}"
        );

        let typed = format!(
            "\n2024-01-15 * \"Typed\"\n  {key}: \"{old}\"\n  Assets:Cash  -100 USD\n  Equity:Opening  100 USD\n"
        );
        append_to_file(&path, &typed);
        let result = service.reconcile_file().expect("reconciles");
        assert_eq!(result.new_directives, 0, "{key}: {result:?}");
        append_to_file(&path, &typed);
        let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
        assert_eq!(rebooted.dag().length(), before, "{key} at boot");
    }
    assert!(service.read_model().counts(&old));
    remove_ledger_and_journal(&path);
}
