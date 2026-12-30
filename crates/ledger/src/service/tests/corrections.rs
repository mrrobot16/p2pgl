//! Corrections through the service (docs/build-log/014-corrections, unit 1):
//! who may write their keys, and the books after a restart.

use super::*;
use crate::corrections::{
    is_voided, reversal_of, ChangeKind, EXCLUDED_FROM_INBOX, FOLLOWS, NODE_KEYS, REPLACES,
    RESTORES, REVERSES, VOIDED,
};
use crate::corrections::{BATCH, COPY, UNDOES_BATCH};
use rust_decimal::Decimal;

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
        let clean = crate::serialize::clean_file_serialize(
            &service.current_directives(),
            &BTreeMap::new(),
            "Books",
        );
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
        let refused = service.append_transaction_staged_with(
            balanced_input(),
            own,
            Entered::default(),
            |_, _, _| None,
        );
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

// ── Unit 2: this node's own edits and deletes ────────────────────────────────

const AT: &str = "2026-12-08T10:00:00Z";

fn edit(
    service: &mut LedgerService,
    identifier: &str,
    input: TransactionInput,
) -> Result<EditOutcome, ServiceError> {
    edit_with(service, identifier, input, EntryMetadata::default())
}

fn edit_with(
    service: &mut LedgerService,
    identifier: &str,
    input: TransactionInput,
    own: EntryMetadata,
) -> Result<EditOutcome, ServiceError> {
    let writer = ChangeWriter {
        entered_by: None,
        corrected_at: AT,
        fits: &mut |_| Ok(()),
        sign: &|_, _, _| None,
        batch: None,
        undoes: None,
    };
    let outcome = service.edit_transaction_staged(identifier, input, own, writer)?;
    service.persist_or_reload().expect("commits");
    Ok(outcome)
}

fn delete(service: &mut LedgerService, identifiers: &[&str]) -> Vec<Result<String, ServiceError>> {
    let writer = ChangeWriter {
        entered_by: None,
        corrected_at: AT,
        fits: &mut |_| Ok(()),
        sign: &|_, _, _| None,
        batch: None,
        undoes: None,
    };
    let deletions: Vec<Deletion<'_>> = identifiers
        .iter()
        .map(|identifier| Deletion {
            identifier,
            excluded_from_inbox: false,
        })
        .collect();
    let outcomes = service.delete_transactions_staged(&deletions, writer);
    service.persist_or_reload().expect("commits");
    outcomes
}

fn appended(service: &mut LedgerService, input: TransactionInput) -> String {
    let outcome = service.append_transaction(input).expect("the entry");
    outcome.transaction_identifier
}

/// `number` USD from `Equity:Opening` to `Assets:Cash`.
fn cash_entry(date: NaiveDate, narration: &str, number: Decimal) -> TransactionInput {
    let mut input = balanced_input();
    input.date = date;
    input.narration = Some(narration.to_owned());
    for (posting, number) in input.postings.iter_mut().zip([number, -number]) {
        posting.amount.as_mut().expect("an amount").number = number;
    }
    input
}

fn record(service: &LedgerService, identifier: &str) -> Transaction {
    match service.get_directive(identifier) {
        Some(Directive::Transaction(transaction)) => transaction.clone(),
        other => panic!("{identifier}: {other:?}"),
    }
}

fn cash(service: &LedgerService) -> Option<Decimal> {
    let balance = service.read_model().account_balance("Assets:Cash", None);
    balance.and_then(|entry| entry.balances.get("USD").copied())
}

/// `transaction` as the API shows it, sent back: no cost date, a total price as
/// a unit price, and no metadata but what the caller adds.
fn as_the_api_shows(transaction: &Transaction) -> TransactionInput {
    let postings = transaction.postings.iter().map(|posting| PostingInput {
        account: posting.account.clone(),
        amount: posting.amount.clone(),
        cost: posting
            .cost
            .as_ref()
            .filter(|cost| cost.amount.is_some())
            .map(|cost| CostSpecification {
                amount: cost.amount.clone(),
                date: None,
            }),
        price: posting.price.as_ref().map(|price| match price {
            PriceSpecification::Unit(amount) | PriceSpecification::Total(amount) => {
                PriceSpecification::Unit(amount.clone())
            }
        }),
    });
    TransactionInput {
        date: transaction.date,
        flag: transaction.flag,
        payee: transaction.payee.clone(),
        narration: transaction.narration.clone(),
        tags: transaction.tags.clone(),
        links: transaction.links.clone(),
        postings: postings.collect(),
    }
}

/// An edit keeps what the API can't send: a typed entry's keys and its lines',
/// a cost's date, a total price. A line given another cost takes it and keeps
/// its keys; one sent without its amount keeps them too. `ui-` keys are the
/// client's to set, so one not sent goes.
///
/// Bug-catch: CO-R33 (the entry's keys dropped), CO-R34 (a line's), CO-R35
/// (the cost date and `@@` lost), CO-R36 (a changed cost put back), CO-R37 (a
/// line sent without its amount).
#[test]
fn an_edit_keeps_what_a_client_cannot_send() {
    let (mut service, path) = setup_with_accounts();
    append_to_file(
        &path,
        "\n2024-01-01 open Assets:Shares\n2024-01-01 open Assets:Euros\n\
         \n2024-03-01 * \"Broker\" \"Bought\"\n  invoice: \"17\"\n  ui-id: \"a\"\n\
         \x20 Assets:Shares  10 HOOL {20 USD, 2024-02-01}\n    lot: \"first\"\n\
         \x20 Assets:Euros  100 EUR @@ 110 USD\n    desk: \"fx\"\n\
         \x20 Assets:Cash  -310 USD\n    till: \"2\"\n",
    );
    let result = service.reconcile_file().expect("reconciles");
    assert_eq!(result.new_directives, 3, "{result:?}");
    let old = {
        let journal = service.read_model().journal(None, None, None, 10, 0);
        journal[0].transaction_identifier.clone()
    };
    let version = record(&service, &old);

    let mut input = as_the_api_shows(&version);
    input.narration = Some("Corrected".to_owned());
    input.postings[2].amount = None;
    let first = edit(&mut service, &old, input).expect("the edit");
    let corrected = record(&service, &first.transaction_identifier);
    assert_eq!(corrected.postings, version.postings);
    assert_eq!(corrected.metadata.get("invoice"), Some(&"17".to_owned()));
    assert_eq!(corrected.metadata.get("ui-id"), None);

    let mut input = as_the_api_shows(&corrected);
    let cost = input.postings[0].cost.as_mut().expect("a cost");
    cost.amount.as_mut().expect("an amount").number = dec!(21);
    input.postings[2].amount.as_mut().expect("an amount").number = dec!(-320);
    let second = edit(&mut service, &first.transaction_identifier, input).expect("the edit");
    let corrected = record(&service, &second.transaction_identifier);
    let cost = corrected.postings[0].cost.as_ref().expect("a cost");
    assert_eq!(cost.date, None);
    assert_eq!(
        cost.amount.as_ref().map(|amount| amount.number),
        Some(dec!(21))
    );
    let lot = corrected.postings[0].metadata.get("lot");
    assert_eq!(lot, Some(&"first".to_owned()));
    assert!(corrected.postings[2].metadata.is_empty(), "another amount");
    remove_ledger_and_journal(&path);
}

/// Two lines alike but for what the client may set keep each its own keys,
/// whatever order they are sent in.
///
/// Bug-catch: CO-R38 (lines matched by account and amount only).
#[test]
fn lines_alike_keep_each_its_own_keys() {
    let (mut service, path) = setup_with_accounts();
    append_to_file(
        &path,
        "\n2024-03-01 * \"Twice\"\n\
         \x20 Expenses:Food  5 USD\n    ui-product: \"tea\"\n    shelf: \"1\"\n\
         \x20 Expenses:Food  5 USD\n    ui-product: \"coffee\"\n    shelf: \"2\"\n\
         \x20 Assets:Cash  -10 USD\n",
    );
    service.reconcile_file().expect("reconciles");
    let old = {
        let journal = service.read_model().journal(None, None, None, 10, 0);
        journal[0].transaction_identifier.clone()
    };
    let product = |name: &str| BTreeMap::from([("ui-product".to_owned(), name.to_owned())]);
    let own = EntryMetadata {
        entry: BTreeMap::new(),
        postings: vec![product("coffee"), product("tea"), BTreeMap::new()],
    };
    let input = as_the_api_shows(&record(&service, &old));
    let outcome = edit_with(&mut service, &old, input, own).expect("the edit");
    let corrected = record(&service, &outcome.transaction_identifier);
    let shelves: Vec<_> = corrected
        .postings
        .iter()
        .map(|posting| posting.metadata.get("shelf").map(String::as_str))
        .collect();
    assert_eq!(shelves, [Some("2"), Some("1"), None]);
    remove_ledger_and_journal(&path);
}

/// An edit that changes nothing writes nothing, and so does a retry, until
/// the entry is changed again: then the version it names is an old one.
///
/// Bug-catch: CO-R39 (an unchanged entry written again), CO-R40 (a retry
/// refused), CO-R41 (an old version edited), CO-R58 (an old version's content
/// answered as already there).
#[test]
fn an_edit_is_made_once_and_from_the_current_version() {
    let (mut service, path) = setup_with_accounts();
    let date = make_date(2024, 1, 15);
    let mut tagged = cash_entry(date, "First", dec!(100));
    tagged.tags = vec!["one".to_owned(), "two".to_owned()];
    let old = appended(&mut service, tagged.clone());
    let before = service.dag().length();
    tagged.tags.reverse();
    tagged.postings[1].amount = None;
    let unchanged = edit(&mut service, &old, tagged).expect("unchanged");
    assert_eq!(
        (unchanged.transaction_identifier, unchanged.written),
        (old.clone(), vec![])
    );

    let second = cash_entry(date, "Second", dec!(80));
    let made = edit(&mut service, &old, second.clone()).expect("the edit");
    assert_eq!(service.dag().length(), before + 2);
    let retried = edit(&mut service, &old, second.clone()).expect("the retry");
    assert_eq!(retried.transaction_identifier, made.transaction_identifier);
    assert_eq!(retried.written, Vec::<String>::new());
    assert_eq!(service.dag().length(), before + 2);

    let third = cash_entry(date, "Third", dec!(70));
    let refused = edit(&mut service, &old, third.clone()).expect_err("an old version");
    let current = match refused {
        ServiceError::NotCurrent { current } => current,
        other => panic!("{other}"),
    };
    assert_eq!(current.as_ref(), Some(&made.transaction_identifier));
    let made = edit(&mut service, &made.transaction_identifier, third).expect("the edit");
    let late = edit(&mut service, &old, second).expect_err("a late retry");
    assert!(
        matches!(late, ServiceError::NotCurrent { current: Some(_) }),
        "{late}"
    );
    assert_eq!(cash(&service), Some(dec!(70)));

    // The content of an old version isn't in the books, so not "there already".
    let mut entered = cash_entry(date, "First", dec!(100));
    entered.tags = vec!["one".to_owned(), "two".to_owned()];
    let again = service.append_transaction(entered.clone());
    assert!(
        matches!(&again, Err(ServiceError::NotCurrent { current: Some(current) }) if *current == made.transaction_identifier),
        "{again:?}"
    );

    delete(&mut service, &[&made.transaction_identifier])
        .remove(0)
        .expect("the delete");
    assert_eq!(cash(&service), None);
    let again = delete(&mut service, &[&made.transaction_identifier]).remove(0);
    assert!(
        matches!(again, Err(ServiceError::NotCurrent { current: None })),
        "{again:?}"
    );
    // The very content of a deleted entry, any version of it: a late retry.
    let late = service.append_transaction(entered);
    assert!(matches!(late, Err(ServiceError::EntryDeleted)), "{late:?}");
    let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    assert_eq!(cash(&rebooted), None);
    remove_ledger_and_journal(&path);
}

/// The reversal names the corrected entry as its only parent, however many
/// heads there are, so a peer never takes it without.
///
/// Bug-catch: CO-R42 (its parents chosen among the heads).
#[test]
fn an_edits_reversal_follows_the_corrected_entry() {
    let (mut service, path) = setup_with_accounts();
    let date = make_date(2024, 1, 15);
    let old = appended(&mut service, cash_entry(date, "First", dec!(100)));
    for number in 0..=MAXIMUM_PARENTS {
        let mut head = record(&service, &old);
        head.narration = Some(format!("Head {number}"));
        head.metadata = BTreeMap::new();
        service
            .insert_remote_directive(from_a_peer(head, 5, ""))
            .expect("a head");
    }
    let outcome = edit(&mut service, &old, cash_entry(date, "Second", dec!(80))).expect("edited");
    let [replacement, reversal] = outcome.written.as_slice() else {
        panic!("{outcome:?}");
    };
    let reversal = record(&service, reversal);
    assert_eq!(reversal.parent_identifiers(), [replacement.as_str()]);
    remove_ledger_and_journal(&path);
}

/// An edit writes both of its records or neither: one stamp short of the
/// Lamport ceiling it is refused with nothing staged.
///
/// Bug-catch: CO-R43 (only the first stamp looked at).
#[test]
fn an_edit_with_room_for_one_record_writes_none() {
    let (mut service, path) = setup_with_accounts();
    let date = make_date(2024, 1, 15);
    let old = appended(&mut service, cash_entry(date, "First", dec!(100)));
    let before = service.dag().length();
    service.lamport_clock = LAMPORT_CEILING - 3;
    let refused = edit(&mut service, &old, cash_entry(date, "Second", dec!(80)));
    assert!(
        matches!(refused, Err(ServiceError::LamportCeiling { .. })),
        "{refused:?}"
    );
    assert_eq!(service.dag().length(), before);
    remove_ledger_and_journal(&path);
}

/// A change that would break a `balance` that is right is refused: an amount,
/// a date moved past it, a delete. One that leaves it right is taken, and so
/// is any change to one that is wrong already. Within one call, a delete that
/// makes an assertion right is looked at by the next.
///
/// Bug-catch: CO-R44 (an edit let through), CO-R45 (the dates not looked at),
/// CO-R46 (a delete let through), CO-R47 (the call's earlier deletes not).
#[test]
fn a_change_that_breaks_an_assertion_is_refused() {
    let (mut service, path) = setup_with_accounts();
    let (before, after) = (make_date(2024, 1, 15), make_date(2024, 2, 15));
    let right = appended(&mut service, cash_entry(before, "Right", dec!(100)));
    let late = appended(&mut service, cash_entry(after, "Late", dec!(7)));
    append_to_file(&path, "\n2024-02-01 balance Assets:Cash  100 USD\n");
    service.reconcile_file().expect("the assertion is taken");
    let breaks = |outcome: Result<EditOutcome, ServiceError>| {
        let refused = outcome.expect_err("refused");
        assert_eq!(refused.error_code(), "BREAKS_BALANCE_ASSERTION");
        assert!(refused.to_string().contains("Assets:Cash"), "{refused}");
    };
    breaks(edit(
        &mut service,
        &right,
        cash_entry(before, "Right", dec!(90)),
    ));
    breaks(edit(
        &mut service,
        &right,
        cash_entry(after, "Right", dec!(100)),
    ));
    breaks(edit(
        &mut service,
        &late,
        cash_entry(before, "Late", dec!(7)),
    ));
    let refused = delete(&mut service, &[&right]).remove(0);
    let refused = refused.expect_err("a delete that breaks it");
    assert_eq!(refused.error_code(), "BREAKS_BALANCE_ASSERTION");

    let moved = make_date(2024, 1, 20);
    edit(
        &mut service,
        &right,
        cash_entry(moved, "Renamed", dec!(100)),
    )
    .expect("still right");
    edit(&mut service, &late, cash_entry(after, "Late", dec!(8))).expect("after it");

    let wrong = appended(&mut service, cash_entry(before, "Wrong", dec!(5)));
    let more = appended(&mut service, cash_entry(before, "More", dec!(3)));
    let more = edit(&mut service, &more, cash_entry(before, "More", dec!(-5)));
    let more = more
        .expect("wrong before and right after")
        .transaction_identifier;
    let third = appended(&mut service, cash_entry(before, "Third", dec!(5)));
    // 100 + 5 - 5 + 5: the first delete makes it right, the second would not.
    let outcomes = delete(&mut service, &[&wrong, &more, &third]);
    let codes: Vec<_> = outcomes
        .iter()
        .map(|outcome| outcome.as_ref().err().map(ServiceError::error_code))
        .collect();
    let breaks = Some("BREAKS_BALANCE_ASSERTION");
    assert_eq!(codes, [None, breaks, breaks]);
    remove_ledger_and_journal(&path);
}

/// An entry typed into 2062 by mistake and corrected doesn't keep its account
/// open until then, and the close binds: an entry dated after it is refused.
/// An entry from before the close can still be corrected.
///
/// Bug-catch: CO-R48 (old versions and reversals counted).
#[test]
fn a_corrected_date_does_not_keep_an_account_open() {
    let (mut service, path) = setup_with_accounts();
    let (right, wrong) = (make_date(2024, 1, 15), make_date(2062, 1, 15));
    let close = make_date(2024, 6, 30);
    let old = appended(&mut service, cash_entry(wrong, "Typo", dec!(100)));
    let cash_account = "Assets:Cash".to_owned();
    let refused = service.close_account(cash_account.clone(), close);
    assert!(
        matches!(
            refused,
            Err(ServiceError::AccountHasLaterTransactions { .. })
        ),
        "{refused:?}"
    );
    let made = edit(&mut service, &old, cash_entry(right, "Typo", dec!(100))).expect("edited");
    service.close_account(cash_account, close).expect("closes");
    let mut rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    for service in [&mut service, &mut rebooted] {
        let after = service.append_transaction(cash_entry(wrong, "After", dec!(1)));
        assert!(
            matches!(
                after,
                Err(ServiceError::Validation(
                    ValidationError::AccountClosed { .. }
                ))
            ),
            "{after:?}"
        );
    }
    let last = &made.transaction_identifier;
    edit(&mut service, last, cash_entry(right, "Fixed", dec!(90))).expect("a closed account's");
    assert_eq!(cash(&service), Some(dec!(90)));
    remove_ledger_and_journal(&path);
}

/// After two servers edited one entry, deleting the current version deletes
/// the entry: the other edit doesn't come back. The reversal has its server's
/// Lamport time.
///
/// Bug-catch: CO-R49 (the reversal settling nothing), CO-R86 (no time on it).
#[test]
fn a_delete_settles_the_edit_that_lost() {
    let (mut service, path) = setup_with_accounts();
    let date = make_date(2024, 1, 15);
    let old = appended(&mut service, cash_entry(date, "First", dec!(100)));
    let version = record(&service, &old);
    let ours = edit(&mut service, &old, cash_entry(date, "Ours", dec!(80))).expect("edited");
    let mut theirs = version.clone();
    theirs.narration = Some("Theirs".to_owned());
    theirs.metadata = BTreeMap::from([
        (REPLACES.to_owned(), old.clone()),
        (crate::corrections::EDIT_ORDER.to_owned(), "900".to_owned()),
    ]);
    let theirs = service
        .insert_remote_directive(from_a_peer(theirs, 900, &old))
        .expect("their edit")
        .expect("new");
    let reversal = reversal_of(&version, &old, Some(&theirs), &[], AT);
    service
        .insert_remote_directive(from_a_peer(reversal, 901, &theirs))
        .expect("their reversal");
    assert_eq!(cash(&service), Some(dec!(100)), "theirs is the later");
    let refused = delete(&mut service, &[&ours.transaction_identifier]).remove(0);
    assert!(
        matches!(&refused, Err(ServiceError::NotCurrent { current: Some(current) }) if *current == theirs),
        "{refused:?}"
    );
    let deleted = delete(&mut service, &[&theirs]).remove(0).expect("deleted");
    assert_eq!(cash(&service), None);
    let reversal = record(&service, &deleted);
    let order = reversal.metadata.get(crate::corrections::EDIT_ORDER);
    let lamport = reversal.lamport_clock().map(|lamport| lamport.to_string());
    assert_eq!((order.is_some(), order), (true, lamport.as_ref()));
    remove_ledger_and_journal(&path);
}

/// The first entry of `text`, typed into the file.
fn typed(service: &mut LedgerService, path: &std::path::Path, text: &str) -> String {
    append_to_file(path, text);
    service.reconcile_file().expect("reconciles");
    let journal = service.read_model().journal(None, None, None, 10, 0);
    journal[0].transaction_identifier.clone()
}

/// The API shows a total price (`@@`) as it shows a unit price. Sent back as
/// it was, it stays one, on another account too; with another amount or
/// another price, or copied, it could mean either, so it is refused, or 110
/// USD for 100 EUR would become 110 USD for each. The line can be taken out,
/// and one with a price of its own added beside it.
///
/// Bug-catch: CO-R59 (a total price read as a unit price), CO-R60 (lost when
/// the account changes), CO-R67 (a copy read as a unit price).
#[test]
fn a_total_price_is_kept_whole_or_refused() {
    let (mut service, path) = setup_with_accounts();
    let old = typed(
        &mut service,
        &path,
        "\n2024-01-01 open Assets:Euros\n2024-01-01 open Assets:Other\n\
         \n2024-03-01 * \"Bought\"\n  Assets:Euros  100 EUR @@ 110 USD\n  Assets:Cash  -110 USD\n",
    );
    let shown = as_the_api_shows(&record(&service, &old));
    for changes_price in [false, true] {
        let mut input = shown.clone();
        if changes_price {
            let price = dec!(115);
            input.postings[0].price = Some(PriceSpecification::Unit(Amount {
                number: price,
                currency: "USD".to_owned(),
            }));
        } else {
            input.postings[0].amount.as_mut().expect("an amount").number = dec!(120);
        }
        input.postings[1].amount = None;
        let refused = edit(&mut service, &old, input).expect_err("either price");
        assert_eq!(refused.error_code(), "TOTAL_PRICE", "{changes_price}");
    }
    let mut copied = shown.clone();
    copied.postings[1].amount = None;
    copied.postings.push(shown.postings[0].clone());
    let refused = edit(&mut service, &old, copied.clone()).expect_err("a copy");
    assert_eq!(refused.error_code(), "TOTAL_PRICE");
    copied.postings[2].price = Some(PriceSpecification::Unit(Amount {
        number: dec!(1.1),
        currency: "USD".to_owned(),
    }));
    let both = edit(&mut service, &old, copied).expect("a price of its own");
    assert_eq!(cash(&service), Some(dec!(-220)));
    let old = both.transaction_identifier;

    let mut input = shown;
    input.postings[0].account = "Assets:Other".to_owned();
    input.postings[1].amount = None;
    let moved = edit(&mut service, &old, input).expect("another account");
    assert_eq!(cash(&service), Some(dec!(-110)));
    let mut input = as_the_api_shows(&record(&service, &moved.transaction_identifier));
    input.postings[0] = PostingInput {
        account: "Expenses:Food".to_owned(),
        amount: None,
        cost: None,
        price: None,
    };
    edit(&mut service, &moved.transaction_identifier, input).expect("without the line");
    remove_ledger_and_journal(&path);
}

/// A missing narration comes back from the file as an empty one: still no
/// change.
///
/// Bug-catch: CO-R61 (a missing text and an empty one taken for two).
#[test]
fn an_entry_without_a_narration_is_unchanged_after_a_restart() {
    let (mut service, path) = setup_with_accounts();
    let mut input = balanced_input();
    input.narration = None;
    let old = appended(&mut service, input.clone());
    let mut rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    let outcome = edit(&mut rebooted, &old, input).expect("unchanged");
    assert_eq!(outcome.written, Vec::<String>::new());
    remove_ledger_and_journal(&path);
}

/// What a change looks at: an assertion on an account only the corrected entry
/// uses, or on the entry's own day; not one in another currency. Two lines
/// that cancel out change nothing.
///
/// Bug-catch: CO-R62 (the corrected entry's accounts not looked at), CO-R63
/// (the entry's own day left out).
#[test]
fn an_assertion_on_any_account_of_the_change_counts() {
    let (mut service, path) = setup_with_accounts();
    let date = make_date(2024, 1, 15);
    let old = appended(&mut service, cash_entry(date, "First", dec!(100)));
    append_to_file(
        &path,
        "\n2024-01-15 balance Assets:Cash  100 USD\n2024-01-15 balance Assets:Cash  0 EUR\n\
         2024-01-20 balance Expenses:Food  0 USD\n",
    );
    service.reconcile_file().expect("the assertions are taken");
    let refused = delete(&mut service, &[&old]).remove(0);
    let refused = refused.expect_err("its own day's");
    assert_eq!(refused.error_code(), "BREAKS_BALANCE_ASSERTION");
    let mut food = cash_entry(date, "Food", dec!(100));
    food.postings[1].account = "Expenses:Food".to_owned();
    let refused = edit(&mut service, &old, food).expect_err("the new account's");
    assert!(refused.to_string().contains("Expenses:Food"), "{refused}");

    let mut twice = cash_entry(date, "Twice", dec!(100));
    for number in [dec!(5), dec!(-5)] {
        let mut line = twice.postings[0].clone();
        line.amount.as_mut().expect("an amount").number = number;
        twice.postings.push(line);
    }
    edit(&mut service, &old, twice).expect("the same balance");
    remove_ledger_and_journal(&path);
}

/// Another server takes an edit's two records as they were written, in Format
/// v2, and has the same books.
///
/// Bug-catch: CO-R64 (the corrected entry named by an id it doesn't get).
#[test]
fn another_server_takes_an_edit() {
    let (first_path, second_path) = (boot_empty().1, boot_empty().1);
    let boot = |path: &PathBuf, author: &str| {
        LedgerService::boot_emitting(path, author.to_owned(), RecordFormat::V2).expect("boots")
    };
    let (mut first, mut second) = (boot(&first_path, "one"), boot(&second_path, "two"));
    for account in ["Assets:Cash", "Equity:Opening"] {
        let open = first.open_account(account.to_owned(), make_date(2024, 1, 1), vec![]);
        open.expect("opens");
    }
    let date = make_date(2024, 1, 15);
    let old = appended(&mut first, cash_entry(date, "First", dec!(100)));
    let made = edit(&mut first, &old, cash_entry(date, "Second", dec!(80))).expect("edited");
    delete(&mut first, &[&made.transaction_identifier])
        .remove(0)
        .expect("deleted");
    let mut held = Vec::new();
    for directive in first.dag().directives() {
        let taken = second.insert_remote_directive(directive.clone());
        taken.expect("a record").expect("new");
        if matches!(directive, Directive::Transaction(_)) {
            held.push(cash(&second).unwrap_or_default());
        }
    }
    assert_eq!(held, [dec!(100), dec!(100), dec!(80), dec!(0)]);
    remove_ledger_and_journal(&first_path);
    remove_ledger_and_journal(&second_path);
}

/// The keys an edit keeps and those the node adds count towards the limit:
/// past it the edit is refused with nothing staged, or peers would refuse it.
///
/// Bug-catch: CO-R65 (the corrected entry held to the rules without what it
/// keeps).
#[test]
fn an_edit_with_too_many_keys_is_refused() {
    let (mut service, path) = setup_with_accounts();
    let keys: String = (0..95).map(|key| format!("  key{key}: \"x\"\n")).collect();
    let text =
        format!("\n2024-03-01 * \"Keys\"\n{keys}  Assets:Cash  5 USD\n  Equity:Opening  -5 USD\n");
    let old = typed(&mut service, &path, &text);
    let before = service.dag().length();
    let refused = edit(&mut service, &old, balanced_input()).expect_err("97 and the envelope");
    assert_eq!(refused.error_code(), "RESOURCE_LIMIT_EXCEEDED", "{refused}");
    assert_eq!(service.dag().length(), before);
    remove_ledger_and_journal(&path);
}

// ── Unit 4a: entries from the bank feed ──────────────────────────────────────

fn writer(fits: &mut dyn FnMut(&[Directive]) -> Result<(), ServiceError>) -> ChangeWriter<'_> {
    ChangeWriter {
        entered_by: None,
        corrected_at: AT,
        fits,
        sign: &|_, _, _| None,
        batch: None,
        undoes: None,
    }
}

fn bank_entry(narration: &str, link: &str) -> TransactionInput {
    let mut input = cash_entry(make_date(2024, 1, 15), narration, dec!(25));
    input.links = vec![link.to_owned()];
    input
}

fn post_again(
    service: &mut LedgerService,
    identifier: &str,
    input: TransactionInput,
) -> Result<EditOutcome, ServiceError> {
    let fits = &mut |_: &[Directive]| Ok(());
    let outcome =
        service.post_again_staged(identifier, input, EntryMetadata::default(), writer(fits))?;
    service.persist_or_reload().expect("commits");
    Ok(outcome)
}

/// An entry from the bank feed is posted again only once it is deleted, with
/// its own bank link: the version posted names the version deleted and the
/// delete, and is current. Another entry isn't posted again. A delete that
/// excludes an entry from the bank feed from the inbox says so; another
/// entry's says nothing.
///
/// Bug-catch: CO-R111 (posted again beside a current version), CO-R112 (an
/// entry not from the bank feed posted again), CO-R113 (with another bank
/// link), CO-R114 (the exclusion written on any entry's delete).
#[test]
fn an_entry_from_the_bank_feed_is_posted_again_after_its_delete() {
    let (mut service, path) = setup_with_accounts();
    let bank = appended(&mut service, bank_entry("Bank", "plaid-t1"));
    let refused = post_again(&mut service, &bank, bank_entry("Again", "plaid-t1"));
    assert!(
        matches!(refused, Err(ServiceError::NotCurrent { current: Some(_) })),
        "{refused:?}"
    );

    let fits = &mut |_: &[Directive]| Ok(());
    let deletion = Deletion {
        identifier: &bank,
        excluded_from_inbox: true,
    };
    let deleted = service.delete_transactions_staged(&[deletion], writer(fits));
    let delete = deleted[0].as_ref().expect("deleted").clone();
    service.persist_or_reload().expect("commits");
    let excluded = record(&service, &delete)
        .metadata
        .get(EXCLUDED_FROM_INBOX)
        .cloned();
    assert_eq!(excluded.as_deref(), Some("true"));

    let refused = post_again(&mut service, &bank, bank_entry("Again", "plaid-t2"));
    assert!(
        matches!(refused, Err(ServiceError::BankLineChanged)),
        "{refused:?}"
    );
    let posted = post_again(&mut service, &bank, bank_entry("Again", "plaid-t1")).expect("posted");
    let again = record(&service, &posted.transaction_identifier);
    assert_eq!(again.metadata.get(REPLACES), Some(&bank));
    assert_eq!(again.metadata.get(FOLLOWS), Some(&delete));
    // 011 unit 26: entered when it was posted again.
    let entered_at = again.metadata.get(crate::access_record::ENTERED_AT);
    assert_eq!(entered_at.map(String::as_str), Some(AT));
    let current = service.read_model().current_version(&bank);
    assert_eq!(current, Some(posted.transaction_identifier.as_str()));
    assert_eq!(
        posted.written,
        std::slice::from_ref(&posted.transaction_identifier)
    );

    let plain = appended(
        &mut service,
        cash_entry(make_date(2024, 1, 16), "Plain", dec!(5)),
    );
    let fits = &mut |_: &[Directive]| Ok(());
    let deletion = Deletion {
        identifier: &plain,
        excluded_from_inbox: true,
    };
    let deleted = service.delete_transactions_staged(&[deletion], writer(fits));
    let delete = deleted[0].as_ref().expect("deleted").clone();
    service.persist_or_reload().expect("commits");
    assert!(!record(&service, &delete)
        .metadata
        .contains_key(EXCLUDED_FROM_INBOX));
    let refused = post_again(
        &mut service,
        &plain,
        cash_entry(make_date(2024, 1, 16), "Plain", dec!(5)),
    );
    assert!(
        matches!(refused, Err(ServiceError::NotEditable { .. })),
        "{refused:?}"
    );
    remove_ledger_and_journal(&path);
}

/// 023 unit 2 (found in review): an entry from the bank feed deleted
/// before the books were closed over it, then booked again dated after
/// them, changed nothing in the closed period: the version taken away was
/// already out of the books. Nor is its delete, made before the close by
/// the server that closed, in the same second (023 unit 3): nothing is
/// listed.
///
/// Bug-catch: CP-R36 (a booking again or a restore judged by the version
/// it puts back too).
#[test]
fn an_entry_booked_again_after_the_closing_date_is_no_change_in_the_period() {
    let (mut service, path) = setup_with_accounts();
    let bank = appended(&mut service, bank_entry("Bank", "plaid-t1"));
    let fits = &mut |_: &[Directive]| Ok(());
    let deletion = Deletion {
        identifier: &bank,
        excluded_from_inbox: true,
    };
    let deleted = service.delete_transactions_staged(&[deletion], writer(fits));
    deleted[0].as_ref().expect("deleted");
    service.persist_or_reload().expect("commits");
    service
        .record_closing_date_staged(
            make_date(2024, 2, 1),
            Some(make_date(2024, 1, 31)),
            Metadata::from([
                (crate::cleared_record::MARKED_AT.to_owned(), AT.to_owned()),
                (
                    crate::access_record::ACCESS_RECORD_NONCE.to_owned(),
                    "0123456789abcdef0123456789abcdef".to_owned(),
                ),
            ]),
            |_, _, _| None,
        )
        .expect("closed");
    service.persist_or_reload().expect("durable");

    let mut later = bank_entry("Again", "plaid-t1");
    later.date = make_date(2024, 2, 5);
    post_again(&mut service, &bank, later).expect("booked again after the closing date");

    let found = crate::closed_period::exceptions(service.read_model(), service.dag());
    let kinds: Vec<_> = found.iter().map(|change| change.kind).collect();
    assert_eq!(kinds, Vec::new(), "{found:?}");
    remove_ledger_and_journal(&path);
}

// ── 016 unit 1: restoring a deleted entry ────────────────────────────────────

fn restore(
    service: &mut LedgerService,
    identifiers: &[&str],
) -> Vec<Result<EditOutcome, ServiceError>> {
    let fits = &mut |_: &[Directive]| Ok(());
    let outcomes = service.restore_transactions_staged(identifiers, writer(fits));
    service.persist_or_reload().expect("commits");
    outcomes
}

fn restored(service: &mut LedgerService, identifier: &str) -> String {
    let outcome = restore(service, &[identifier]).remove(0).expect("restored");
    assert_eq!(outcome.written.len(), 1, "{outcome:?}");
    outcome.transaction_identifier
}

/// A deleted entry is restored as it was deleted, its own keys too: the same
/// entry, whose new version names the version deleted and the delete, and is
/// current, after a restart too. Its history says it was restored. Sent
/// again, the restore writes nothing; an entry in the books isn't restored;
/// and only the node writes the key.
///
/// Bug-catch: VR-R1 (the entry's own keys left behind), VR-R2 (the delete not
/// named, so the version doesn't count), VR-R3 (a retry written again), VR-R4
/// (shown as posted again), VR-R5 (a client's `restores-txid` taken), VR-R43
/// (the history doesn't say which version came back).
#[test]
fn a_deleted_entry_is_restored_as_it_was() {
    let (mut service, path) = setup_with_accounts();
    let own = EntryMetadata {
        entry: BTreeMap::from([("ui-id".to_owned(), "rent-1".to_owned())]),
        postings: vec![],
    };
    let input = cash_entry(make_date(2024, 1, 15), "Rent", dec!(40));
    let entry = service
        .append_transaction_staged_with(input, own, Entered::default(), |_, _, _| None)
        .expect("the entry")
        .transaction_identifier;
    service.persist_or_reload().expect("commits");
    let before = cash(&service);

    let refused = restore(&mut service, &[&entry]).remove(0);
    assert!(
        matches!(&refused, Err(ServiceError::NotRestorable { current }) if *current == entry),
        "{refused:?}"
    );
    let missing = restore(&mut service, &["0".repeat(64).as_str()]).remove(0);
    assert!(
        matches!(missing, Err(ServiceError::NoSuchTransaction { .. })),
        "{missing:?}"
    );

    let delete_record = delete(&mut service, &[&entry]).remove(0).expect("deleted");
    assert_ne!(cash(&service), before);
    let back = restored(&mut service, &entry);
    let (old, new) = (record(&service, &entry), record(&service, &back));
    assert_eq!(new.metadata.get(REPLACES), Some(&entry));
    assert_eq!(new.metadata.get(RESTORES), Some(&entry));
    assert_eq!(new.metadata.get(FOLLOWS), Some(&delete_record));
    assert_eq!(
        new.metadata.get("ui-id").map(String::as_str),
        Some("rent-1")
    );
    let entered_at = new.metadata.get(crate::access_record::ENTERED_AT);
    assert_eq!(entered_at.map(String::as_str), Some(AT));
    assert_eq!(
        (new.date, &new.narration, &new.postings),
        (old.date, &old.narration, &old.postings)
    );
    let held = service.dag().length();
    let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    for service in [&service, &rebooted] {
        assert_eq!(cash(service), before);
        let read_model = service.read_model();
        assert_eq!(read_model.current_version(&entry), Some(back.as_str()));
        let history = read_model.history(&entry).expect("its history");
        let changes: Vec<_> = history.changes.iter().map(|change| change.kind).collect();
        assert_eq!(changes, [ChangeKind::Deleted, ChangeKind::Restored]);
        assert!(history.changes.iter().all(|change| change.applied));
        assert_eq!(history.changes[1].to, Some(back.as_str()));
        assert_eq!(history.changes[1].restores, Some(entry.as_str()));
        assert_eq!(read_model.restores().count(), 1);
    }

    // A retry names the version it restored.
    let again = restore(&mut service, &[&entry]).remove(0).expect("a retry");
    assert_eq!(
        (again.transaction_identifier, again.written),
        (back.clone(), vec![])
    );
    assert_eq!(service.dag().length(), held);
    let refused = restore(&mut service, &[&back]).remove(0);
    assert!(
        matches!(refused, Err(ServiceError::NotRestorable { .. })),
        "{refused:?}"
    );

    // Deleted again, it is restored by the txid of any of its versions, as
    // it was deleted the last time.
    delete(&mut service, &[&back]).remove(0).expect("deleted");
    let second = restored(&mut service, &entry);
    assert_eq!(
        record(&service, &second).metadata.get(RESTORES),
        Some(&back)
    );
    assert_eq!(cash(&service), before);

    let own = EntryMetadata {
        entry: BTreeMap::from([(RESTORES.to_owned(), entry.clone())]),
        postings: vec![],
    };
    let input = cash_entry(make_date(2024, 1, 16), "Forged", dec!(1));
    let refused =
        service.append_transaction_staged_with(input, own, Entered::default(), |_, _, _| None);
    assert!(
        matches!(refused, Err(ServiceError::InvalidInput { .. })),
        "{refused:?}"
    );
    remove_ledger_and_journal(&path);
}

/// A restore is checked like any change: one that would break a balance
/// assertion that is right is refused, counting the restores made before it
/// in the same call; and one whose account was closed since is refused.
///
/// Bug-catch: VR-R6 (assertions not checked), VR-R7 (each restore checked
/// against the books before the call), VR-R8 (restored onto a closed account).
#[test]
fn a_restore_is_checked_like_any_change() {
    let (mut service, path) = setup_with_accounts();
    let day = make_date(2024, 1, 15);
    appended(&mut service, cash_entry(day, "Right", dec!(100)));
    let first = appended(&mut service, cash_entry(day, "First", dec!(5)));
    let second = appended(&mut service, cash_entry(day, "Second", dec!(5)));
    let late = appended(
        &mut service,
        cash_entry(make_date(2024, 7, 15), "Late", dec!(1)),
    );
    for deleted in delete(&mut service, &[&first, &second, &late]) {
        deleted.expect("deleted");
    }
    // Wrong now, at 100; right with one of the two back.
    append_to_file(&path, "\n2024-02-01 balance Assets:Cash  105 USD\n");
    service.reconcile_file().expect("the assertion is taken");
    let outcomes = restore(&mut service, &[&first, &second]);
    let codes: Vec<_> = outcomes
        .iter()
        .map(|outcome| outcome.as_ref().err().map(ServiceError::error_code))
        .collect();
    assert_eq!(codes, [None, Some("BREAKS_BALANCE_ASSERTION")]);
    let alone = restore(&mut service, &[&second]).remove(0);
    assert_eq!(
        alone.expect_err("still refused").error_code(),
        "BREAKS_BALANCE_ASSERTION"
    );
    assert_eq!(cash(&service), Some(dec!(105)));

    service
        .close_account("Assets:Cash".to_owned(), make_date(2024, 6, 30))
        .expect("closes");
    let closed = restore(&mut service, &[&late]).remove(0);
    assert!(
        matches!(
            closed,
            Err(ServiceError::Validation(
                ValidationError::AccountClosed { .. }
            ))
        ),
        "{closed:?}"
    );
    remove_ledger_and_journal(&path);
}

// ── 016 unit 2: voiding ──────────────────────────────────────────────────────

fn void(
    service: &mut LedgerService,
    identifiers: &[&str],
) -> Vec<Result<EditOutcome, ServiceError>> {
    let fits = &mut |_: &[Directive]| Ok(());
    let outcomes = service.void_transactions_staged(identifiers, writer(fits));
    service.persist_or_reload().expect("commits");
    outcomes
}

fn kinds(service: &LedgerService, identifier: &str) -> Vec<ChangeKind> {
    let history = service.read_model().history(identifier).expect("a history");
    history.changes.iter().map(|change| change.kind).collect()
}

/// A voided entry stays in the books on its date, with its payee, narration
/// and own keys, every line at zero with no cost or price, and says so; the
/// balances no longer count it, after a restart too. A void sent again writes
/// nothing. A voided entry is neither voided again nor edited; restored, it
/// is as it was before the void, its price too, and the history says voided
/// and restored. One from the bank feed isn't voided, and only the node
/// writes the key.
///
/// Bug-catch: VR-R17 (an amount left), VR-R18 (a cost or price left on a
/// zero line), VR-R19 (not said to be voided), VR-R20 (a retry written
/// again), VR-R21 (a voided entry edited), VR-R22 (voided twice), VR-R23 (an
/// entry from the bank feed voided), VR-R24 (the history says a void was an
/// edit), VR-R25 (and a restore), VR-R26 (a client's `voided` taken).
#[test]
fn a_voided_entry_stays_at_zero_and_is_restored_as_it_was() {
    let (mut service, path) = setup_with_accounts();
    let day = make_date(2024, 1, 15);
    let cheque = typed(
        &mut service,
        &path,
        "\n2024-01-01 open Assets:Euros\n\n2024-01-15 * \"Landlord\" \"Rent\"\n  ui-id: \"rent-1\"\n  Assets:Euros  100 EUR @@ 110 USD\n  Assets:Cash  -110 USD\n",
    );
    let before = cash(&service);
    let voided = void(&mut service, &[&cheque]).remove(0).expect("voided");
    assert_eq!(voided.written.len(), 2, "{voided:?}");
    let zero = voided.transaction_identifier.clone();
    let (old, new) = (record(&service, &cheque), record(&service, &zero));
    assert!(is_voided(&new) && !is_voided(&old));
    assert_eq!(
        (new.date, &new.payee, &new.narration),
        (day, &old.payee, &old.narration)
    );
    assert_eq!(
        new.metadata.get("ui-id").map(String::as_str),
        Some("rent-1")
    );
    for (line, was) in new.postings.iter().zip(&old.postings) {
        let amount = line.amount.as_ref().expect("an amount");
        let currency = &was.amount.as_ref().expect("an amount").currency;
        assert_eq!((amount.number, &amount.currency), (dec!(0), currency));
        assert_eq!(
            (&line.account, &line.cost, &line.price),
            (&was.account, &None, &None)
        );
    }
    let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    for service in [&service, &rebooted] {
        assert_ne!(cash(service), before);
        assert_eq!(cash(service).unwrap_or_default(), dec!(0));
        assert_eq!(
            service.read_model().current_version(&cheque),
            Some(zero.as_str())
        );
        assert_eq!(kinds(service, &cheque), [ChangeKind::Voided]);
    }

    let again = void(&mut service, &[&cheque]).remove(0).expect("a retry");
    assert_eq!(
        (again.transaction_identifier, again.written),
        (zero.clone(), vec![])
    );
    let twice = void(&mut service, &[&zero]).remove(0);
    assert!(matches!(twice, Err(ServiceError::Voided)), "{twice:?}");
    let edited = edit(&mut service, &zero, cash_entry(day, "Rent", dec!(5)));
    assert!(matches!(edited, Err(ServiceError::Voided)), "{edited:?}");

    let back = restored_as(&mut service, &zero);
    let now = record(&service, &back);
    assert!(!is_voided(&now));
    assert_eq!(now.postings, old.postings);
    assert_eq!(now.metadata.get(RESTORES), Some(&cheque));
    assert_eq!(
        now.metadata.get("ui-id").map(String::as_str),
        Some("rent-1")
    );
    assert_eq!(cash(&service), before);
    assert_eq!(
        kinds(&service, &cheque),
        [ChangeKind::Voided, ChangeKind::Restored]
    );
    let history = service.read_model().history(&cheque).expect("a history");
    assert_eq!(history.changes[1].restores, Some(cheque.as_str()));
    let retried = restore(&mut service, &[&zero]).remove(0).expect("a retry");
    assert_eq!(
        (retried.transaction_identifier, retried.written),
        (back.clone(), vec![])
    );
    let refused = restore(&mut service, &[&back]).remove(0);
    assert!(
        matches!(refused, Err(ServiceError::NotRestorable { .. })),
        "{refused:?}"
    );

    let bank = appended(&mut service, bank_entry("Bank", "plaid-t1"));
    let refused = void(&mut service, &[&bank]).remove(0);
    assert!(
        matches!(refused, Err(ServiceError::NotVoidable)),
        "{refused:?}"
    );
    let own = EntryMetadata {
        entry: BTreeMap::from([(VOIDED.to_owned(), "true".to_owned())]),
        postings: vec![],
    };
    let refused = service.append_transaction_staged_with(
        cash_entry(day, "Forged", dec!(0)),
        own,
        Entered::default(),
        |_, _, _| None,
    );
    assert!(
        matches!(refused, Err(ServiceError::InvalidInput { .. })),
        "{refused:?}"
    );
    remove_ledger_and_journal(&path);
}

fn restored_as(service: &mut LedgerService, identifier: &str) -> String {
    let outcome = restore(service, &[identifier]).remove(0).expect("restored");
    assert!(!outcome.written.is_empty(), "{outcome:?}");
    outcome.transaction_identifier
}

/// A voided entry that is deleted and restored comes back voided, and a
/// second restore brings back its amounts: the version before the void, not
/// the one before the restore. A void that would break a balance assertion
/// is refused, counting the voids before it in the call.
///
/// That restore sent again late doesn't bring the amounts back; restoring a
/// voided entry is checked against the balance assertions; and a line typed
/// without its amount is voided in the currency it came to.
///
/// Bug-catch: VR-R27 (a voided entry restored after a delete comes back
/// unmarked), VR-R28 (un-voided to the voided version before it), VR-R29 (a
/// void's assertions not kept through the call), VR-R39 (a late retry
/// un-voids), VR-R41 (a voided entry's restore not checked).
#[test]
fn a_voided_entry_deleted_and_restored_is_voided_still() {
    let (mut service, path) = setup_with_accounts();
    let day = make_date(2024, 1, 15);
    let entry = appended(&mut service, cash_entry(day, "Rent", dec!(40)));
    let zero = void(&mut service, &[&entry]).remove(0).expect("voided");
    let zero = zero.transaction_identifier;
    delete(&mut service, &[&zero]).remove(0).expect("deleted");
    let back = restored_as(&mut service, &entry);
    assert!(is_voided(&record(&service, &back)));
    assert_eq!(cash(&service).unwrap_or_default(), dec!(0));
    // That restore sent again, with the entry's first txid or the version it
    // restored, writes nothing: only the current version un-voids.
    let late = restore(&mut service, &[&entry]).remove(0);
    assert!(
        matches!(&late, Err(ServiceError::NotCurrent { current: Some(current) }) if *current == back),
        "{late:?}"
    );
    let retried = restore(&mut service, &[&zero]).remove(0).expect("a retry");
    assert_eq!(
        (retried.transaction_identifier, retried.written),
        (back.clone(), vec![])
    );
    assert!(is_voided(&record(&service, &back)));
    let whole = restored_as(&mut service, &back);
    let now = record(&service, &whole);
    assert!(!is_voided(&now));
    assert_eq!(now.metadata.get(RESTORES), Some(&entry));
    assert_eq!(cash(&service), Some(dec!(40)));

    let first = appended(&mut service, cash_entry(day, "First", dec!(5)));
    let second = appended(&mut service, cash_entry(day, "Second", dec!(5)));
    // Wrong now, at 50; right with one of the two voided.
    append_to_file(&path, "\n2024-02-01 balance Assets:Cash  45 USD\n");
    service.reconcile_file().expect("the assertion is taken");
    let outcomes = void(&mut service, &[&first, &second]);
    let codes: Vec<_> = outcomes
        .iter()
        .map(|outcome| outcome.as_ref().err().map(ServiceError::error_code))
        .collect();
    assert_eq!(codes, [None, Some("BREAKS_BALANCE_ASSERTION")]);
    // Right at 45 with the first voided: restoring it would break it.
    let zero = outcomes[0]
        .as_ref()
        .expect("voided")
        .transaction_identifier
        .clone();
    let refused = restore(&mut service, &[&zero]).remove(0);
    assert_eq!(
        refused.expect_err("breaks it").error_code(),
        "BREAKS_BALANCE_ASSERTION"
    );

    // A line typed without its amount is at zero in the currency it came to.
    append_to_file(
        &path,
        "\n2024-03-01 * \"Elided\"\n  Assets:Cash  9 USD\n  Equity:Opening\n",
    );
    service.reconcile_file().expect("reconciles");
    let journal = service.read_model().journal(None, None, None, 100, 0);
    let elided = journal
        .iter()
        .find(|entry| entry.transaction.narration.as_deref() == Some("Elided"))
        .expect("typed");
    let elided = elided.transaction_identifier.clone();
    let voided = void(&mut service, &[&elided]).remove(0).expect("voided");
    let lines = record(&service, &voided.transaction_identifier).postings;
    let amounts: Vec<_> = lines.iter().map(|line| line.amount.clone()).collect();
    let zero = Some(Amount {
        number: dec!(0),
        currency: "USD".to_owned(),
    });
    assert_eq!(amounts, [zero.clone(), zero]);
    remove_ledger_and_journal(&path);
}

// ── 016 unit 3: batches ──────────────────────────────────────────────────────

const FIRST_BATCH: &str = "0123456789abcdef0123456789abcdef";
const SECOND_BATCH: &str = "fedcba9876543210fedcba9876543210";

fn batch(
    service: &mut LedgerService,
    identifier: &str,
    changes: Vec<BatchedChange<'_>>,
) -> BatchOutcome {
    let fits = &mut |_: &[Directive]| Ok(());
    let writer = ChangeWriter {
        batch: Some(identifier),
        ..writer(fits)
    };
    let outcome = service.change_transactions_staged(changes, writer);
    service.persist_or_reload().expect("commits");
    outcome.expect("staged")
}

fn edit_to<'a>(identifier: &'a str, narration: &str, number: Decimal) -> BatchedChange<'a> {
    BatchedChange::Edit {
        identifier,
        input: cash_entry(make_date(2024, 1, 15), narration, number),
        own: EntryMetadata::default(),
    }
}

fn remove(identifier: &str) -> BatchedChange<'_> {
    BatchedChange::Delete(Deletion {
        identifier,
        excluded_from_inbox: false,
    })
}

fn refusals(outcome: &BatchOutcome) -> Vec<(Option<usize>, &'static str)> {
    let refused = outcome.refused.iter();
    refused
        .map(|refusal| (refusal.place, refusal.error.error_code()))
        .collect()
}

/// A batch edits, voids, deletes and restores entries as one change: every
/// record it writes says which batch it is of, and the books list the batch,
/// with what it changed and when, after a restart too. With one change
/// refused nothing is written, and every refusal is said with its place. An
/// entry is named once. The same changes sent again are made by no second
/// batch, and the first is named; a change that changes nothing is passed
/// over.
///
/// Bug-catch: VR-R45 (a batch with a refusal writes the rest), VR-R46 (its
/// records don't say which batch), VR-R47 (an entry changed twice in one
/// batch), VR-R48 (a retry made again), VR-R49 (a retry's first batch not
/// named), VR-R50 (a batch not listed), VR-R51 (a change with no batch said
/// to be of one), VR-R52 (a batch without an id), VR-R53 (a client's `batch`
/// taken), VR-R69 (changes of two batches answered as one's retry), VR-R70
/// (some of a batch's changes answered as its retry), VR-R71 (an entry as it
/// is keeps a retry from being named), VR-R72 (a batch's changes in the
/// order its records were indexed).
#[test]
fn a_batch_is_made_whole_or_not_at_all() {
    let (mut service, path) = setup_with_accounts();
    let day = make_date(2024, 1, 15);
    let edited = appended(&mut service, cash_entry(day, "Edited", dec!(10)));
    let voided = appended(&mut service, cash_entry(day, "Voided", dec!(20)));
    let deleted = appended(&mut service, cash_entry(day, "Deleted", dec!(30)));
    let restored = appended(&mut service, cash_entry(day, "Restored", dec!(40)));
    let alone = appended(&mut service, cash_entry(day, "Alone", dec!(1)));
    delete(&mut service, &[&restored])
        .remove(0)
        .expect("deleted");
    let alone = edit(&mut service, &alone, cash_entry(day, "Alone", dec!(2)));
    let alone = alone.expect("edited").transaction_identifier;

    // Sent last first: a batch lists its changes in the journal's order.
    let first = vec![
        BatchedChange::Restore(&restored),
        remove(&deleted),
        BatchedChange::Void(&voided),
        edit_to(&edited, "Edited", dec!(11)),
    ];
    let made = batch(&mut service, FIRST_BATCH, first);
    assert!(made.refused.is_empty(), "{made:?}");
    assert_eq!(made.written.len(), 6);
    for record_identifier in &made.written {
        let said = record(&service, record_identifier)
            .metadata
            .get(BATCH)
            .cloned();
        assert_eq!(said.as_deref(), Some(FIRST_BATCH));
    }
    assert_eq!(cash(&service), Some(dec!(53)));
    let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    for service in [&service, &rebooted] {
        let read_model = service.read_model();
        assert_eq!(read_model.batches(), [(FIRST_BATCH, AT)]);
        let listed = read_model.batch(FIRST_BATCH).expect("the batch");
        assert_eq!(listed.at, AT);
        let kinds: Vec<_> = listed.changes.iter().map(|change| change.kind).collect();
        let all = [
            ChangeKind::Edited,
            ChangeKind::Voided,
            ChangeKind::Deleted,
            ChangeKind::Restored,
        ];
        assert_eq!(kinds, all);
        assert!(listed
            .changes
            .iter()
            .all(|change| change.batch == Some(FIRST_BATCH)));
        // A change made on its own is of no batch.
        let history = read_model.history(&alone).expect("a history");
        assert_eq!(history.changes[0].batch, None);
        assert!(read_model.batch(SECOND_BATCH).is_none());
    }
    let now = service
        .read_model()
        .current_version(&edited)
        .expect("current")
        .to_owned();
    let held = service.dag().length();

    // The same changes again: nothing to do, and the first batch made them.
    let again = vec![
        edit_to(&edited, "Edited", dec!(11)),
        BatchedChange::Void(&voided),
        remove(&deleted),
        BatchedChange::Restore(&restored),
    ];
    let retried = batch(&mut service, SECOND_BATCH, again);
    assert!(
        retried.written.is_empty() && retried.refused.is_empty(),
        "{retried:?}"
    );
    assert_eq!(retried.made_before.as_deref(), Some(FIRST_BATCH));
    // Beside an entry as it is, the first batch is still named. Some of its
    // changes alone are not that batch again.
    let with_one_as_it_is = vec![
        edit_to(&edited, "Edited", dec!(11)),
        BatchedChange::Void(&voided),
        remove(&deleted),
        BatchedChange::Restore(&restored),
        edit_to(&alone, "Alone", dec!(2)),
    ];
    let retried = batch(&mut service, SECOND_BATCH, with_one_as_it_is);
    assert_eq!(retried.made_before.as_deref(), Some(FIRST_BATCH));
    let some = vec![edit_to(&edited, "Edited", dec!(11)), remove(&deleted)];
    let partly = batch(&mut service, SECOND_BATCH, some);
    assert!(partly.written.is_empty() && partly.refused.is_empty());
    assert_eq!(partly.made_before, None);
    // An entry as it is: passed over, and no batch's retry.
    let same = batch(
        &mut service,
        SECOND_BATCH,
        vec![edit_to(&now, "Edited", dec!(11))],
    );
    assert!(
        same.written.is_empty() && same.refused.is_empty(),
        "{same:?}"
    );
    assert_eq!(same.made_before, None);

    // One refused: none made, and each refusal with its place.
    let missing = "0".repeat(64);
    let partly = vec![
        edit_to(&now, "Edited", dec!(12)),
        edit_to(&deleted, "Deleted", dec!(31)),
        remove(&missing),
        remove(&now),
    ];
    let refused = batch(&mut service, SECOND_BATCH, partly);
    assert_eq!(
        refusals(&refused),
        [
            (Some(1), "NOT_CURRENT"),
            (Some(2), "NO_SUCH_TRANSACTION"),
            (Some(3), "INVALID_INPUT"),
        ]
    );
    assert!(refused.written.is_empty());
    assert_eq!(service.dag().length(), held);
    assert_eq!(cash(&service), Some(dec!(53)));
    assert_eq!(service.read_model().batches().len(), 1);

    // With one to pass over, the rest are made.
    let mixed = vec![edit_to(&now, "Edited", dec!(11)), remove(&alone)];
    let made = batch(&mut service, SECOND_BATCH, mixed);
    assert_eq!((made.written.len(), made.refused.len()), (1, 0));
    assert_eq!(cash(&service), Some(dec!(51)));
    // Every change the first batch made, and one another batch made: no one
    // batch's retry.
    let third = "00112233445566778899aabbccddeeff";
    let of_two = vec![
        edit_to(&edited, "Edited", dec!(11)),
        BatchedChange::Void(&voided),
        remove(&deleted),
        BatchedChange::Restore(&restored),
        remove(&alone),
    ];
    let of_two = batch(&mut service, third, of_two);
    assert!(of_two.written.is_empty() && of_two.refused.is_empty());
    assert_eq!(of_two.made_before, None);

    let fits = &mut |_: &[Directive]| Ok(());
    let nameless = service.change_transactions_staged(vec![remove(&now)], writer(fits));
    assert!(
        matches!(nameless, Err(ServiceError::InvalidInput { .. })),
        "{nameless:?}"
    );
    let own = EntryMetadata {
        entry: BTreeMap::from([(BATCH.to_owned(), FIRST_BATCH.to_owned())]),
        postings: vec![],
    };
    let forged = service.append_transaction_staged_with(
        cash_entry(day, "Forged", dec!(1)),
        own,
        Entered::default(),
        |_, _, _| None,
    );
    assert!(
        matches!(forged, Err(ServiceError::InvalidInput { .. })),
        "{forged:?}"
    );
    remove_ledger_and_journal(&path);
}

/// A batch is checked on what it comes to: two edits that move an amount from
/// one entry to another pass a balance assertion either would break alone.
/// What breaks it, or doesn't fit, refuses the whole batch with no place. And
/// if staging fails part-way, which no refusal can cause, what was staged is
/// taken back: the books are as before, in memory and after a restart.
///
/// Bug-catch: VR-R55 (a batch not checked against the assertions), VR-R56
/// (nor against the room left), VR-R57 (half a batch left staged).
#[test]
fn a_batch_is_checked_together_and_never_left_half_made() {
    let (mut service, path) = setup_with_accounts();
    let day = make_date(2024, 1, 15);
    appended(&mut service, cash_entry(day, "Right", dec!(100)));
    let first = appended(&mut service, cash_entry(day, "First", dec!(5)));
    let second = appended(&mut service, cash_entry(day, "Second", dec!(5)));
    append_to_file(&path, "\n2024-02-01 balance Assets:Cash  110 USD\n");
    service.reconcile_file().expect("the assertion is taken");

    let breaks = vec![edit_to(&first, "First", dec!(7))];
    let refused = batch(&mut service, FIRST_BATCH, breaks);
    assert_eq!(refusals(&refused), [(None, "BREAKS_BALANCE_ASSERTION")]);
    let moves = vec![
        edit_to(&first, "First", dec!(7)),
        edit_to(&second, "Second", dec!(3)),
    ];
    let full = &mut |_: &[Directive]| {
        Err(ServiceError::InvalidInput {
            message: "no room".to_owned(),
        })
    };
    let writer_without_room = ChangeWriter {
        batch: Some(FIRST_BATCH),
        ..writer(full)
    };
    let refused = service
        .change_transactions_staged(moves, writer_without_room)
        .expect("refused");
    assert_eq!(refusals(&refused), [(None, "INVALID_INPUT")]);
    assert_eq!(service.read_model().batch_count(), 0);

    let held = service.dag().length();
    let moves = || {
        vec![
            edit_to(&first, "First", dec!(7)),
            edit_to(&second, "Second", dec!(3)),
        ]
    };
    crate::service::correcting::staging_fault::FAILS_AT.set(Some(1));
    let fits = &mut |_: &[Directive]| Ok(());
    let writer_of_the_batch = ChangeWriter {
        batch: Some(FIRST_BATCH),
        ..writer(fits)
    };
    let failed = service.change_transactions_staged(moves(), writer_of_the_batch);
    assert!(matches!(failed, Err(ServiceError::Io(_))), "{failed:?}");
    service.persist_or_reload().expect("nothing to commit");
    let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    for service in [&service, &rebooted] {
        assert_eq!(service.dag().length(), held);
        assert_eq!(cash(service), Some(dec!(110)));
        assert_eq!(
            service.read_model().current_version(&first),
            Some(first.as_str())
        );
        assert_eq!(service.read_model().batch_count(), 0);
    }

    let made = batch(&mut service, FIRST_BATCH, moves());
    assert!(made.refused.is_empty(), "{made:?}");
    assert_eq!(made.written.len(), 4);
    assert_eq!(cash(&service), Some(dec!(110)));
    remove_ledger_and_journal(&path);
}

// ── 016 unit 4: undoing a batch ──────────────────────────────────────────────

const THIRD_BATCH: &str = "00112233445566778899aabbccddeeff";

fn undo(
    service: &mut LedgerService,
    undone: &str,
    identifier: &str,
    may_delete: &dyn Fn(&str, bool) -> bool,
) -> Result<UndoOutcome, ServiceError> {
    let fits = &mut |_: &[Directive]| Ok(());
    let writer = ChangeWriter {
        batch: Some(identifier),
        undoes: Some(undone),
        ..writer(fits)
    };
    let outcome = service.undo_batch_staged(undone, may_delete, writer);
    service.persist_or_reload().expect("commits");
    outcome
}

fn kinds_of(service: &LedgerService, batch: &str) -> Vec<ChangeKind> {
    let made = service.read_model().batch(batch).expect("the batch");
    made.changes.iter().map(|change| change.kind).collect()
}

/// An undo puts back each entry its batch changed that is still as the batch
/// left it: an edit by an edit back, a void and a delete by a restore, a
/// restore of a deleted entry by a delete that says what the delete before it
/// said, a restore of a voided entry by its void. One changed since is left
/// and listed, also one deleted again by another delete. The undo is a batch
/// that says which it undoes, listed as that batch's undo, after a restart
/// too; undone in its turn, the first batch's changes are made again. The
/// node may refuse a delete the undo would make, and then nothing is undone.
///
/// Bug-catch: VR-R74 (an entry changed since overwritten), VR-R75 (an undo's
/// records don't say which batch they undo), VR-R76 (a void undone as an
/// edit), VR-R77 (a restore undone by a delete that forgets it was
/// excluded), VR-R78 (the node not asked about a delete), VR-R79 (an entry
/// deleted again by another delete taken for the batch's), VR-R80 (a batch
/// not said to be undone), VR-R81 (an edit undone as a restore), VR-R91 (a
/// client's `undoes-batch` taken).
#[test]
fn an_undo_puts_back_what_is_still_as_the_batch_left_it() {
    let (mut service, path) = setup_with_accounts();
    let day = make_date(2024, 1, 15);
    let edited = appended(&mut service, cash_entry(day, "Edited", dec!(10)));
    let voided = appended(&mut service, cash_entry(day, "Voided", dec!(20)));
    let deleted = appended(&mut service, cash_entry(day, "Deleted", dec!(30)));
    let restored = appended(&mut service, bank_entry("Restored", "plaid-t9"));
    let unvoided = appended(&mut service, cash_entry(day, "Unvoided", dec!(50)));
    let again = appended(&mut service, cash_entry(day, "Again", dec!(3)));
    let plain = appended(&mut service, cash_entry(day, "Plain", dec!(2)));
    let fits = &mut |_: &[Directive]| Ok(());
    let excluded = Deletion {
        identifier: &restored,
        excluded_from_inbox: true,
    };
    let gone = service.delete_transactions_staged(&[excluded], writer(fits));
    gone[0].as_ref().expect("deleted");
    service.persist_or_reload().expect("commits");
    let zero = void(&mut service, &[&unvoided]).remove(0).expect("voided");
    let zero = zero.transaction_identifier;

    let first = vec![
        edit_to(&edited, "Edited", dec!(11)),
        BatchedChange::Void(&voided),
        remove(&deleted),
        BatchedChange::Restore(&restored),
        BatchedChange::Restore(&zero),
        remove(&again),
        edit_to(&plain, "Plain", dec!(4)),
    ];
    let made = batch(&mut service, FIRST_BATCH, first);
    assert!(made.refused.is_empty(), "{made:?}");
    assert_eq!(cash(&service), Some(dec!(90)));
    let unknown = undo(&mut service, THIRD_BATCH, SECOND_BATCH, &|_, _| true);
    assert!(
        matches!(unknown, Err(ServiceError::NoSuchBatch { .. })),
        "{unknown:?}"
    );

    // Changed since: one edited again, one restored and deleted again.
    let now = service
        .read_model()
        .current_version(&edited)
        .expect("current")
        .to_owned();
    let later = edit(&mut service, &now, cash_entry(day, "Edited", dec!(12))).expect("edited");
    let back = restored_as(&mut service, &again);
    delete(&mut service, &[&back]).remove(0).expect("deleted");
    assert_eq!(cash(&service), Some(dec!(91)));

    // The node refuses the delete of the bank entry: nothing is undone.
    let held = service.dag().length();
    let refused = undo(&mut service, FIRST_BATCH, SECOND_BATCH, &|_, excluded| {
        !excluded
    });
    let refused = refused.expect("judged");
    assert_eq!(
        refusals(&refused.outcome),
        [(Some(2), "BANK_NOT_CONNECTED")]
    );
    assert_eq!(service.dag().length(), held);

    let undone = undo(&mut service, FIRST_BATCH, SECOND_BATCH, &|_, _| true).expect("undone");
    assert!(undone.outcome.refused.is_empty(), "{undone:?}");
    let left = [
        (edited.clone(), Some(later.transaction_identifier.clone())),
        (again.clone(), None),
    ];
    assert_eq!(undone.changed_since, left);
    assert_eq!(
        undone.undone,
        [&voided, &deleted, &restored, &unvoided, &plain].map(Clone::clone)
    );
    // 12 edited since, 20 and 30 back, the bank's 25 and the 50 gone again,
    // and the plain one at 2 again.
    assert_eq!(cash(&service), Some(dec!(64)));
    let plain_now = service
        .read_model()
        .current_version(&plain)
        .expect("current");
    assert!(!record(&service, plain_now).metadata.contains_key(RESTORES));
    for record_identifier in &undone.outcome.written {
        let keys = record(&service, record_identifier).metadata;
        assert_eq!(keys.get(BATCH).map(String::as_str), Some(SECOND_BATCH));
        assert_eq!(
            keys.get(UNDOES_BATCH).map(String::as_str),
            Some(FIRST_BATCH)
        );
    }
    let bank_delete = service
        .read_model()
        .deleted_entry(&restored)
        .expect("deleted");
    let said = record(&service, bank_delete.change.record).metadata;
    assert_eq!(
        said.get(EXCLUDED_FROM_INBOX).map(String::as_str),
        Some("true")
    );

    let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    for service in [&service, &rebooted] {
        let read_model = service.read_model();
        let undo = read_model.batch(SECOND_BATCH).expect("the undo");
        assert_eq!(undo.undoes, Some(FIRST_BATCH));
        assert_eq!(read_model.undoing(FIRST_BATCH), [SECOND_BATCH]);
        assert!(read_model.undoing(SECOND_BATCH).is_empty());
        let undoing = [
            ChangeKind::Restored,
            ChangeKind::Restored,
            ChangeKind::Deleted,
            ChangeKind::Voided,
            ChangeKind::Edited,
        ];
        assert_eq!(kinds_of(service, SECOND_BATCH), undoing);
        let first = read_model.batch(FIRST_BATCH).expect("the batch");
        assert!(first
            .changes
            .iter()
            .all(|change| !read_model.is_as_left_by(change)));
        assert!(undo
            .changes
            .iter()
            .all(|change| read_model.is_as_left_by(change)));
    }

    // The undo undone: the batch's changes again, but for those left.
    let redone = undo(&mut service, SECOND_BATCH, THIRD_BATCH, &|_, _| true).expect("redone");
    assert!(redone.outcome.refused.is_empty() && redone.changed_since.is_empty());
    assert_eq!(cash(&service), Some(dec!(91)));
    let redoing = [
        ChangeKind::Voided,
        ChangeKind::Deleted,
        ChangeKind::Restored,
        ChangeKind::Restored,
        ChangeKind::Edited,
    ];
    assert_eq!(kinds_of(&service, THIRD_BATCH), redoing);
    // The first batch has nothing left as it left it.
    let nothing = undo(
        &mut service,
        FIRST_BATCH,
        "ffeeddccbbaa99887766554433221100",
        &|_, _| true,
    );
    let nothing = nothing.expect("judged");
    assert!(nothing.outcome.written.is_empty() && nothing.undone.is_empty());
    assert_eq!(nothing.changed_since.len(), 7);
    // Only the node says which batch a record undoes.
    let own = EntryMetadata {
        entry: BTreeMap::from([(UNDOES_BATCH.to_owned(), FIRST_BATCH.to_owned())]),
        postings: vec![],
    };
    let forged = service.append_transaction_staged_with(
        cash_entry(day, "Forged", dec!(1)),
        own,
        Entered::default(),
        |_, _, _| None,
    );
    assert!(
        matches!(forged, Err(ServiceError::InvalidInput { .. })),
        "{forged:?}"
    );
    remove_ledger_and_journal(&path);
}

// ── 017 unit 1: new entries in a batch ───────────────────────────────────────

fn enter(narration: &str, number: Decimal) -> BatchedChange<'static> {
    BatchedChange::Add {
        input: cash_entry(make_date(2024, 1, 15), narration, number),
        own: EntryMetadata::default(),
    }
}

/// A batch enters new entries beside its other changes, each saying which
/// batch it is of, and lists them as added. One the books already have,
/// whoever entered it and with whatever notes, is passed over, copy for
/// copy: two alike are both entered into books with none, and the second
/// says which it is. An entry edited or voided since still counts, by what it
/// was; a deleted one is entered again. The same batch again is that batch's
/// retry. Its undo deletes the entries it entered, and that undo's undo
/// brings them back. A new entry beside a change of the same transaction is
/// refused, as is one that can't be entered, and the balance assertions are
/// checked on what the new entries come to together.
///
/// Bug-catch: VR-R93 (an entry the books have entered again), VR-R94 (two
/// alike entered as one), VR-R95 (an entered entry missing from its batch's
/// list), VR-R96 (an undo that leaves the entries a batch entered), VR-R97
/// (an entry's notes make it another transaction), VR-R99 (the books' entry
/// not found after a restart), VR-R100 (an entry edited since entered
/// again), VR-R101 (a deleted entry keeps the file's from coming back),
/// VR-R102 (the books' copies not counted), VR-R103 (a new entry beside a
/// change of the same transaction), VR-R104 (entries from elsewhere keep a
/// retry from being named), VR-R105 (what was passed over not said).
#[test]
fn a_batch_enters_new_entries_and_its_undo_deletes_them() {
    let (mut service, path) = setup_with_accounts();
    let day = make_date(2024, 1, 15);
    let edited = appended(&mut service, cash_entry(day, "Edited", dec!(1)));
    // Entered by a person, on its own, with a note and a flag of its own:
    // the batch below sends the same transaction without them.
    let mut noted = cash_entry(day, "Held", dec!(5.00));
    noted.flag = Flag::Incomplete;
    noted.tags = vec!["trip".to_owned()];
    let own = EntryMetadata {
        entry: BTreeMap::from([("ui-id".to_owned(), "held-1".to_owned())]),
        postings: vec![],
    };
    let entered = Entered {
        by: Some("u_ana"),
        at: Some("2024-02-01T09:00:00Z"),
    };
    let by_ana = service
        .append_transaction_staged_with(noted, own, entered, |_, _, _| None)
        .expect("the entry");
    service.persist_or_reload().expect("commits");
    let held = service.dag().length();
    let import = || {
        vec![
            enter("Rent", dec!(10)),
            enter("Phone", dec!(20)),
            enter("Rent", dec!(10)),
            enter("Held", dec!(5)),
            edit_to(&edited, "Edited", dec!(2)),
        ]
    };
    let made = batch(&mut service, FIRST_BATCH, import());
    assert!(made.refused.is_empty(), "{made:?}");
    // Three new entries, the two alike both, and the edit's two records.
    assert_eq!(made.written.len(), 5);
    assert_eq!(made.passed_over, [3]);
    assert_eq!(service.dag().length(), held + 5);
    assert_eq!(cash(&service), Some(dec!(47)));
    let mut copies = Vec::new();
    for record_identifier in &made.written {
        let keys = record(&service, record_identifier).metadata;
        assert_eq!(keys.get(BATCH).map(String::as_str), Some(FIRST_BATCH));
        copies.extend(keys.get(COPY).cloned());
    }
    assert_eq!(copies, ["2"]);
    assert!(!record(&service, &by_ana.transaction_identifier)
        .metadata
        .contains_key(BATCH));
    let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    for service in [&service, &rebooted] {
        let listed = [
            ChangeKind::Edited,
            ChangeKind::Added,
            ChangeKind::Added,
            ChangeKind::Added,
        ];
        assert_eq!(kinds_of(service, FIRST_BATCH), listed);
        let read_model = service.read_model();
        let batch = read_model.batch(FIRST_BATCH).expect("the batch");
        let entered = &batch.changes[1];
        assert_eq!(
            (Some(entered.from), entered.record),
            (entered.to, entered.from)
        );
        assert!(batch
            .changes
            .iter()
            .all(|change| read_model.is_as_left_by(change)));
        // The books' entry is found by what it is, after a restart too.
        let found = read_model.entries_alike(&record(service, &by_ana.transaction_identifier));
        let found: Vec<(&str, bool)> = found
            .iter()
            .map(|(entry, live)| (entry.transaction_identifier.as_str(), *live))
            .collect();
        assert_eq!(found, [(by_ana.transaction_identifier.as_str(), true)]);
    }

    // The same again: that batch's retry, and nothing written. The entry
    // from elsewhere doesn't keep it from being named.
    let retried = batch(&mut service, SECOND_BATCH, import());
    assert!(
        retried.written.is_empty() && retried.refused.is_empty(),
        "{retried:?}"
    );
    assert_eq!(retried.made_before.as_deref(), Some(FIRST_BATCH));
    assert_eq!(retried.passed_over, [0, 1, 2, 3, 4]);

    // Categorised since, and voided since: still the books', by what they
    // were. One more alike than the books have is entered.
    let rents = service.read_model().journal(None, None, None, 100, 0);
    let named = |name: &str| {
        let alike = rents.iter();
        let alike = alike.filter(|entry| entry.transaction.narration.as_deref() == Some(name));
        alike
            .map(|entry| entry.transaction_identifier.clone())
            .collect::<Vec<_>>()
    };
    let (rent, phone) = (named("Rent"), named("Phone"));
    assert_eq!((rent.len(), phone.len()), (2, 1));
    let mut moved = cash_entry(day, "Rent, office", dec!(10));
    moved.tags = vec!["office".to_owned()];
    edit(&mut service, &rent[0], moved).expect("edited");
    void(&mut service, &[&phone[0]]).remove(0).expect("voided");
    let before = service.dag().length();
    let more = vec![
        enter("Rent", dec!(10)),
        enter("Rent", dec!(10)),
        enter("Phone", dec!(20)),
        enter("Rent", dec!(10)),
    ];
    let third = batch(&mut service, SECOND_BATCH, more);
    assert!(third.refused.is_empty(), "{third:?}");
    assert_eq!(
        (third.written.len(), third.passed_over.as_slice()),
        (1, &[0, 1, 2][..])
    );
    assert_eq!(service.dag().length(), before + 1);
    assert_eq!(cash(&service), Some(dec!(37)));

    // A deleted one is not the books' any more: the file's comes in again.
    delete(&mut service, &[&rent[1]])
        .remove(0)
        .expect("deleted");
    let again = batch(
        &mut service,
        THIRD_BATCH,
        (0..3).map(|_| enter("Rent", dec!(10))).collect(),
    );
    assert_eq!(
        (again.written.len(), again.passed_over.as_slice()),
        (1, &[0, 1][..])
    );
    assert_eq!(cash(&service), Some(dec!(37)));

    // A new entry beside a change of the same transaction, or one that
    // can't be entered, refuses the batch.
    let fourth = "ffeeddccbbaa99887766554433221100";
    let mut nowhere = cash_entry(day, "Nowhere", dec!(1));
    nowhere.postings[0].account = "Assets:Nowhere".to_owned();
    let wrong = vec![
        enter("Water", dec!(3)),
        BatchedChange::Add {
            input: nowhere,
            own: EntryMetadata::default(),
        },
        remove(&by_ana.transaction_identifier),
        enter("Held", dec!(5)),
    ];
    let held = service.dag().length();
    let refused = batch(&mut service, fourth, wrong);
    assert_eq!(
        refusals(&refused),
        [(Some(1), "ACCOUNT_NOT_OPEN"), (Some(3), "INVALID_INPUT")]
    );
    assert_eq!(service.dag().length(), held);

    // The first batch's undo deletes what it entered and is still as it
    // left it, and its undo brings that back.
    let undone = undo(&mut service, FIRST_BATCH, fourth, &|_, _| true).expect("undone");
    assert!(undone.outcome.refused.is_empty(), "{undone:?}");
    // The rent edited since, the phone voided since, the rent deleted since.
    assert_eq!(undone.changed_since.len(), 3);
    assert_eq!(kinds_of(&service, fourth), [ChangeKind::Edited]);

    let fifth = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
    let entered = batch(
        &mut service,
        fifth,
        vec![enter("Gas", dec!(4)), enter("Tea", dec!(2))],
    );
    assert_eq!(entered.written.len(), 2);
    let sixth = "00ff11ee22dd33cc44bb55aa66997788";
    let undone = undo(&mut service, fifth, sixth, &|_, _| true).expect("undone");
    assert!(undone.outcome.refused.is_empty() && undone.changed_since.is_empty());
    assert_eq!(
        kinds_of(&service, sixth),
        [ChangeKind::Deleted, ChangeKind::Deleted]
    );
    let cash_without = cash(&service);
    let seventh = "8877665544332211ffeeddccbbaa0099";
    let redone = undo(&mut service, sixth, seventh, &|_, _| true).expect("redone");
    assert!(redone.outcome.refused.is_empty(), "{redone:?}");
    assert_eq!(
        kinds_of(&service, seventh),
        [ChangeKind::Restored, ChangeKind::Restored]
    );
    let with = cash_without.unwrap_or_default() + dec!(6);
    assert_eq!(cash(&service), Some(with));

    // New entries are checked together against a balance assertion.
    append_to_file(
        &path,
        &format!("\n2024-02-01 balance Assets:Cash  {with} USD\n"),
    );
    service.reconcile_file().expect("the assertion is taken");
    let eighth = "1234567890abcdef1234567890abcdef";
    let breaks = batch(&mut service, eighth, vec![enter("Oil", dec!(4))]);
    assert_eq!(refusals(&breaks), [(None, "BREAKS_BALANCE_ASSERTION")]);
    let evens = vec![enter("Oil", dec!(4)), enter("Refund", dec!(-4))];
    let evens = batch(&mut service, eighth, evens);
    assert!(evens.refused.is_empty(), "{evens:?}");
    assert_eq!(evens.written.len(), 2);
    remove_ledger_and_journal(&path);
}

// ── 017 unit 2: an import's accounts and entries ─────────────────────────────

fn import(
    service: &mut LedgerService,
    accounts: Vec<AccountToOpen>,
    entries: Vec<TransactionInput>,
    stages: bool,
) -> BatchOutcome {
    let fits = &mut |_: &[Directive]| Ok(());
    let writer = ChangeWriter {
        batch: Some(FIRST_BATCH),
        ..writer(fits)
    };
    let accounts = ImportedAccounts {
        accounts,
        sign: &|_, _, _| None,
    };
    let entries = entries.into_iter();
    let entries = entries.map(|input| ImportedEntry::New {
        input,
        own: EntryMetadata::default(),
    });
    let claimed = std::collections::HashSet::new();
    let outcome = service.import_staged(accounts, entries.collect(), &claimed, writer, stages);
    service.persist_or_reload().expect("commits");
    outcome.expect("judged")
}

/// An import's entries are judged with the accounts it opens open, and
/// written with them, the opens first: all or none. Judged only, nothing is
/// written, and each entry's txid is the one it then gets. With an entry
/// refused, neither it nor an account is written. An account the books have
/// is not opened again, and one named twice is opened once, as first named.
/// A record of a correction is no entry to enter.
///
/// Bug-catch: IM-R22 (an import's entries judged without its accounts),
/// IM-R23 (an account opened though an entry was refused), IM-R24 (an
/// account named twice stops the import), IM-R25 (judging an import writes
/// it), IM-R26 (a correction's record not told from an entry).
#[test]
fn an_import_opens_its_accounts_with_its_entries_or_writes_nothing() {
    let (mut service, path) = setup_with_accounts();
    let travel = |day: u32| AccountToOpen {
        name: "Expenses:Travel".to_owned(),
        date: make_date(2024, 1, day),
        currencies: Vec::new(),
        fields: Metadata::new(),
        entries: Vec::new(),
    };
    let cash = AccountToOpen {
        name: "Assets:Cash".to_owned(),
        ..travel(1)
    };
    let to = |account: &str| {
        let mut entry = cash_entry(make_date(2024, 1, 15), "Train", dec!(-20));
        entry.postings[1].account = account.to_owned();
        entry
    };
    let held = service.dag().length();
    let opened = |service: &LedgerService| {
        let accounts = service.accounts();
        accounts.first_opening("Expenses:Travel").map(|open| open.0)
    };

    let judged = import(
        &mut service,
        vec![travel(10)],
        vec![to("Expenses:Travel")],
        false,
    );
    assert!(judged.refused.is_empty(), "{judged:?}");
    assert!(judged.written.is_empty(), "{judged:?}");
    assert_eq!(judged.entered.len(), 1);
    assert_eq!((service.dag().length(), opened(&service)), (held, None));

    let entries = vec![to("Expenses:Travel"), to("Expenses:Nowhere")];
    let refused = import(&mut service, vec![travel(10)], entries, true);
    assert_eq!(refusals(&refused), [(Some(1), "ACCOUNT_NOT_OPEN")]);
    assert_eq!((service.dag().length(), opened(&service)), (held, None));
    // Without its account an entry of the import is refused too.
    let alone = import(&mut service, Vec::new(), vec![to("Expenses:Travel")], true);
    assert_eq!(refusals(&alone), [(Some(0), "ACCOUNT_NOT_OPEN")]);

    let accounts = vec![travel(10), cash, travel(12)];
    let made = import(&mut service, accounts, vec![to("Expenses:Travel")], true);
    assert!(made.refused.is_empty(), "{made:?}");
    assert_eq!(made.written.len(), 2);
    assert_eq!(made.entered, judged.entered);
    assert_eq!(made.written[1], made.entered[0].1);
    assert!(matches!(
        service.get_directive(&made.written[0]),
        Some(Directive::Open(_))
    ));
    let on = Some(make_date(2024, 1, 10));
    assert_eq!((service.dag().length(), opened(&service)), (held + 2, on));

    let mut plain = record(&service, &made.entered[0].1);
    plain.metadata.remove(BATCH);
    assert_eq!(correction_key_of(&plain), None);
    for key in NODE_KEYS {
        let mut corrected = plain.clone();
        corrected.metadata.insert(key.to_owned(), "x".to_owned());
        assert_eq!(correction_key_of(&corrected), Some(key));
    }
    remove_ledger_and_journal(&path);
}

/// 017 unit 3: an entry the app read is kept as the node writes one, and
/// only if that reads back as the entry sent: with its payee, tags, links,
/// keys and a line without its amount. One with a name that is no account,
/// or a currency that is none, is refused; so is one whose words would
/// read back as lines of their own, or as another entry. A payee with no
/// narration is kept, with an empty one.
///
/// Bug-catch: IM-R51 (an entry that reads back as another kept), IM-R55 (a
/// payee with no narration refused).
#[test]
fn an_entry_the_web_application_read_is_kept_only_if_it_reads_back_as_itself() {
    let whole = || {
        let mut input = cash_entry(make_date(2024, 1, 15), "Dinner", dec!(20));
        input.payee = Some("Chez \"Nous\"".to_owned());
        input.tags = vec!["trip".to_owned(), "food".to_owned()];
        input.links = vec!["plaid-abc123".to_owned(), "invoice-7".to_owned()];
        input.postings[1].amount = None;
        input
    };
    let own = EntryMetadata {
        entry: BTreeMap::from([("ui-id".to_owned(), "d1".to_owned())]),
        postings: vec![
            BTreeMap::from([("ui-dim-project".to_owned(), "P-1".to_owned())]),
            BTreeMap::new(),
        ],
    };
    let written = entry_as_text(whole(), own).expect("kept");
    let read = crate::parse::parse_file(&written).expect("read back");
    let [Directive::Transaction(read)] = read.as_slice() else {
        panic!("one entry: {read:?}");
    };
    assert_eq!(read.payee.as_deref(), Some("Chez \"Nous\""));
    assert_eq!(read.links, ["invoice-7", "plaid-abc123"]);
    assert_eq!(read.tags, ["food", "trip"]);
    assert_eq!(read.metadata.get("ui-id").map(String::as_str), Some("d1"));
    let project = read.postings[0].metadata.get("ui-dim-project");
    assert_eq!(project.map(String::as_str), Some("P-1"));
    assert_eq!(read.postings[1].amount, None);
    // A payee and no narration, as a row with a name and no memo has.
    let mut named = whole();
    named.narration = None;
    let written = entry_as_text(named, EntryMetadata::default()).expect("kept");
    let read = crate::parse::parse_file(&written).expect("read back");
    let [Directive::Transaction(read)] = read.as_slice() else {
        panic!("one entry: {read:?}");
    };
    let (payee, narration) = (read.payee.as_deref(), read.narration.as_deref());
    assert_eq!((payee, narration), (Some("Chez \"Nous\""), Some("")));

    let refused = |change: &dyn Fn(&mut TransactionInput)| {
        let mut input = whole();
        change(&mut input);
        let kept = entry_as_text(input, EntryMetadata::default());
        assert!(
            matches!(kept, Err(ServiceError::InvalidInput { .. })),
            "{kept:?}"
        );
    };
    refused(&|input| input.postings[0].account = "not an account".to_owned());
    refused(&|input| {
        let amount = input.postings[0].amount.as_mut().expect("an amount");
        amount.currency = "us dollars".to_owned();
    });
    refused(&|input| {
        input.narration = Some("x\"\n  Assets:Cash  5 USD\n  Equity:Opening".to_owned());
    });
    // These are read, as another entry: a link that reads as a link and a
    // tag, and an account whose end reads as a comment.
    refused(&|input| input.links = vec!["invoice #paid".to_owned()]);
    refused(&|input| input.postings[0].account = "Assets:Cash ;x".to_owned());
}

/// 017 unit 5b: an entry booked from a bank statement is the bank's as one
/// from the bank feed is, by its link. It isn't voided; an edit keeps its
/// date, its link and its first line; a delete that excludes it from the
/// inbox says so; deleted, it is posted again with its own link and no
/// other. An import leaves either bank's link off, and keeps the entry's
/// other links.
///
/// Bug-catch: IM-R97 (a statement's entry not the bank's), IM-R98 (a
/// statement's link changed by an edit), IM-R99 (a statement's link kept
/// by an import).
#[test]
fn a_statements_entry_is_the_banks_as_a_feeds_is() {
    use crate::corrections::{is_bank_link, is_from_the_bank_feed, STATEMENT_LINK_PREFIX};
    let (mut service, path) = setup_with_accounts();
    let link = format!("{STATEMENT_LINK_PREFIX}0123456789abcdef0123456789abcdef");
    let other = format!("{STATEMENT_LINK_PREFIX}fedcba9876543210fedcba9876543210");
    let booked = appended(&mut service, bank_entry("Fee", &link));
    assert!(is_from_the_bank_feed(&record(&service, &booked)));

    let refused = void(&mut service, &[&booked]).remove(0);
    assert!(
        matches!(refused, Err(ServiceError::NotVoidable)),
        "{refused:?}"
    );
    // An edit of the narration alone passes; of the link, it doesn't.
    let renamed = edit(&mut service, &booked, bank_entry("Bank fee", &link));
    let booked = renamed
        .expect("an edit of its words")
        .transaction_identifier;
    let refused = edit(&mut service, &booked, bank_entry("Bank fee", &other));
    assert!(
        matches!(refused, Err(ServiceError::BankLineChanged)),
        "{refused:?}"
    );

    let fits = &mut |_: &[Directive]| Ok(());
    let deletion = Deletion {
        identifier: &booked,
        excluded_from_inbox: true,
    };
    let deleted = service.delete_transactions_staged(&[deletion], writer(fits));
    let delete = deleted[0].as_ref().expect("deleted").clone();
    service.persist_or_reload().expect("commits");
    let excluded = record(&service, &delete).metadata;
    assert_eq!(
        excluded.get(EXCLUDED_FROM_INBOX).map(String::as_str),
        Some("true")
    );
    let refused = post_again(&mut service, &booked, bank_entry("Again", &other));
    assert!(
        matches!(refused, Err(ServiceError::BankLineChanged)),
        "{refused:?}"
    );
    post_again(&mut service, &booked, bank_entry("Again", &link)).expect("posted again");

    // An import brings neither bank's link.
    let mut from_a_file = record(&service, &booked);
    from_a_file.links = vec![link.clone(), "invoice-7".to_owned(), "plaid-t1".to_owned()];
    assert!(
        from_a_file
            .links
            .iter()
            .filter(|link| is_bank_link(link))
            .count()
            == 2
    );
    assert_eq!(keep_what_an_import_brings(&mut from_a_file), 2);
    assert_eq!(from_a_file.links, ["invoice-7"]);
    remove_ledger_and_journal(&path);
}

// ── 018: a bank row matched to an entry ──────────────────────────────────────

fn matched(
    service: &mut LedgerService,
    identifier: &str,
    row: MatchedRow<'_>,
) -> Result<EditOutcome, ServiceError> {
    let fits = &mut |_: &[Directive]| Ok(());
    let mut outcomes = service.match_bank_rows_staged(&[(identifier, row)], writer(fits));
    service.persist_or_reload().expect("commits");
    outcomes.remove(0)
}

/// 018 unit 1: a bank row is matched to an entry the books have. The new
/// version has the row's link and, on the line the row is, which row and
/// what the bank said; its date, amounts and words are the entry's own, and
/// the balances don't move. The history says matched. A match sent again
/// writes nothing. The line must be on the row's account, of its amount,
/// and no row's already; an entry's other line takes the row of its own
/// account, as a transfer's does. A matched entry isn't voided; an edit
/// keeps its links and its matched lines, with their keys, and may change
/// its words and its date. An import leaves the keys off with the links,
/// and only the node writes them: not a client, nor a typed line.
///
/// Bug-catch: MB-R1 (a match on a line of another amount), MB-R2 (a line
/// given two rows), MB-R3 (a retry written again), MB-R4 (what the bank
/// said not kept), MB-R5 (the history says a match was an edit), MB-R6 (a
/// matched line's amount edited), MB-R7 (a matched line's keys lost to an
/// edit), MB-R8 (a matched entry's date locked), MB-R9 (a matched line's
/// keys kept by an import), MB-R10 (a typed line's keys taken), MB-R11 (the
/// first line taken for a matched row's).
#[test]
fn a_bank_row_is_matched_to_a_line_of_an_entry() {
    use crate::corrections::{
        bank_lines, bank_row, has_bank_line_key, BankLine, BANK_DATE, BANK_DESCRIPTION, BANK_ROW,
    };
    let (mut service, path) = setup_with_accounts();
    let cheque = cash_entry(make_date(2024, 1, 15), "Cheque 101", dec!(25));
    let entered = appended(&mut service, cheque);
    let amount = Amount {
        number: dec!(-25.00),
        currency: "USD".to_owned(),
    };
    let row = MatchedRow {
        link: "plaid-t1",
        account: "Equity:Opening",
        amount: &amount,
        date: make_date(2024, 1, 18),
        description: Some("CHECK 101"),
        payee: None,
    };
    let less = Amount {
        number: dec!(-24),
        ..amount.clone()
    };
    let wrong = [
        MatchedRow {
            amount: &less,
            ..row
        },
        MatchedRow {
            account: "Expenses:Food",
            ..row
        },
    ];
    for wrong in wrong {
        let refused = matched(&mut service, &entered, wrong);
        assert!(
            matches!(refused, Err(ServiceError::NoMatchingLine)),
            "{refused:?}"
        );
    }

    let outcome = matched(&mut service, &entered, row).expect("matched");
    let now = outcome.transaction_identifier.clone();
    assert_eq!(outcome.written.len(), 2, "the version and the reversal");
    let entry = record(&service, &now);
    assert_eq!(entry.links, ["plaid-t1"]);
    let own = (entry.date, entry.narration.as_deref());
    assert_eq!(own, (make_date(2024, 1, 15), Some("Cheque 101")));
    let lines = bank_lines(&entry);
    let second = BankLine {
        link: "plaid-t1",
        place: 1,
        matched: true,
    };
    assert_eq!(lines, [second]);
    let said = bank_row(&entry, &lines[0]).expect("the row");
    assert_eq!(
        (said.date, said.account, said.description, said.payee),
        (
            make_date(2024, 1, 18),
            "Equity:Opening",
            Some("CHECK 101"),
            None
        )
    );
    assert!(!has_bank_line_key(&entry.postings[0].metadata));
    assert_eq!(cash(&service), Some(dec!(25)));
    assert_eq!(kinds(&service, &now), [ChangeKind::Matched]);
    for from in [&entered, &now] {
        let again = matched(&mut service, from, row).expect("a retry");
        assert_eq!(
            (again.transaction_identifier, again.written),
            (now.clone(), vec![])
        );
    }
    // The line holds its row: another row alike finds no line.
    let another = MatchedRow {
        link: "plaid-t2",
        ..row
    };
    let refused = matched(&mut service, &now, another);
    assert!(
        matches!(refused, Err(ServiceError::NoMatchingLine)),
        "{refused:?}"
    );
    // The other line takes the row of its own account, a statement's.
    let received = Amount {
        number: dec!(25),
        ..amount.clone()
    };
    let other_side = MatchedRow {
        link: "bankfile-0123456789abcdef0123456789abcdef",
        account: "Assets:Cash",
        amount: &received,
        date: make_date(2024, 1, 16),
        description: None,
        payee: Some("Savings"),
    };
    let both = matched(&mut service, &now, other_side).expect("the other side");
    let both = both.transaction_identifier;
    let places = |entry: &Transaction| {
        let lines = bank_lines(entry).into_iter();
        let mut places: Vec<(usize, bool)> = lines.map(|line| (line.place, line.matched)).collect();
        places.sort_unstable();
        places
    };
    assert_eq!(places(&record(&service, &both)), [(0, true), (1, true)]);

    // The bank's rules: not voided; its words and its date change, and the
    // matched lines stay as they are, keys and all.
    let refused = void(&mut service, &[&both]).remove(0);
    assert!(
        matches!(refused, Err(ServiceError::NotVoidable)),
        "{refused:?}"
    );
    let mut reworded = as_the_api_shows(&record(&service, &both));
    reworded.narration = Some("Cheque 101, rent".to_owned());
    reworded.date = make_date(2024, 1, 14);
    let edited = edit(&mut service, &both, reworded).expect("an edit of its words and date");
    let edited = edited.transaction_identifier;
    let entry = record(&service, &edited);
    assert_eq!(entry.date, make_date(2024, 1, 14));
    assert_eq!(places(&entry), [(0, true), (1, true)]);
    let key = |key: &str| entry.postings[1].metadata.get(key).map(String::as_str);
    assert_eq!(
        (key(BANK_ROW), key(BANK_DATE), key(BANK_DESCRIPTION)),
        (Some("plaid-t1"), Some("2024-01-18"), Some("CHECK 101"))
    );
    let mut another_amount = as_the_api_shows(&entry);
    for (posting, number) in another_amount
        .postings
        .iter_mut()
        .zip([dec!(24), dec!(-24)])
    {
        posting.amount.as_mut().expect("an amount").number = number;
    }
    let mut without_links = as_the_api_shows(&entry);
    without_links.links.clear();
    for input in [another_amount, without_links] {
        let refused = edit(&mut service, &edited, input);
        assert!(
            matches!(refused, Err(ServiceError::BankLineChanged)),
            "{refused:?}"
        );
    }

    let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    assert_eq!(places(&record(&rebooted, &edited)), [(0, true), (1, true)]);
    assert_eq!(cash(&rebooted), Some(dec!(25)));

    // An import brings neither the links nor what says a line is a row's.
    let mut from_a_file = entry.clone();
    assert_eq!(keep_what_an_import_brings(&mut from_a_file), 2);
    let mut lines = from_a_file.postings.iter();
    assert!(lines.all(|line| !has_bank_line_key(&line.metadata)));
    // Nor does a client, or a typed line.
    let own = EntryMetadata {
        entry: BTreeMap::new(),
        postings: vec![
            BTreeMap::from([(BANK_ROW.to_owned(), "plaid-t9".to_owned())]),
            BTreeMap::new(),
        ],
    };
    let refused = service.append_transaction_staged_with(
        balanced_input(),
        own,
        Entered::default(),
        |_, _, _| None,
    );
    assert!(
        matches!(refused, Err(ServiceError::InvalidInput { .. })),
        "{refused:?}"
    );
    let typed = "\n2024-01-15 * \"Typed\"\n  Assets:Cash  -100 USD\n    bank-row: \"plaid-t9\"\n  Equity:Opening  100 USD\n";
    append_to_file(&path, typed);
    let result = service.reconcile_file().expect("reconciles");
    assert_eq!(result.new_directives, 0, "{result:?}");
    remove_ledger_and_journal(&path);
}

fn unmatched(
    service: &mut LedgerService,
    identifier: &str,
    link: &str,
) -> Result<EditOutcome, ServiceError> {
    let fits = &mut |_: &[Directive]| Ok(());
    let mut outcomes = service.unmatch_bank_rows_staged(&[(identifier, link)], writer(fits));
    service.persist_or_reload().expect("commits");
    outcomes.remove(0)
}

/// 018 unit 2: a match is taken off. The new version has neither the row's
/// link nor the line's keys, and is otherwise the entry; the history says
/// unmatched, and the entry can be voided again. Sent again, it writes
/// nothing. Only a match comes off: not a row the entry doesn't have, nor
/// the row an entry was booked from. The versions a row was matched to are
/// listed, old ones too, for the server that has the row. A deleted entry
/// restored comes back with its row, unless another entry has the row by
/// then: it comes back without it.
///
/// Bug-catch: MB-R24 (a match taken off leaves its link), MB-R25 (or the
/// line's keys), MB-R26 (a row booked from taken off), MB-R27 (an unmatch
/// sent again not known for one, and refused), MB-R28 (a restored entry keeps a row another
/// entry has), MB-R29 (a matched version not listed).
#[test]
fn a_match_is_taken_off_and_a_restored_entry_leaves_a_row_another_has() {
    use crate::corrections::{bank_lines, has_bank_line_key};
    let (mut service, path) = setup_with_accounts();
    let amount = Amount {
        number: dec!(-25),
        currency: "USD".to_owned(),
    };
    let row = |link: &'static str| MatchedRow {
        link,
        account: "Equity:Opening",
        amount: &amount,
        date: make_date(2024, 1, 18),
        description: Some("CHECK 101"),
        payee: None,
    };
    let cheque = |narration: &str| cash_entry(make_date(2024, 1, 15), narration, dec!(25));
    let entered = appended(&mut service, cheque("Cheque 101"));
    let now = matched(&mut service, &entered, row("plaid-t1")).expect("matched");
    let now = now.transaction_identifier;

    let refused = unmatched(&mut service, &now, "plaid-t2");
    assert!(
        matches!(refused, Err(ServiceError::NotMatched)),
        "{refused:?}"
    );
    let booked = appended(&mut service, bank_entry("Fee", "plaid-b1"));
    let refused = unmatched(&mut service, &booked, "plaid-b1");
    assert!(
        matches!(refused, Err(ServiceError::NotMatched)),
        "{refused:?}"
    );

    let outcome = unmatched(&mut service, &now, "plaid-t1").expect("unmatched");
    let free = outcome.transaction_identifier.clone();
    assert_eq!(outcome.written.len(), 2);
    let entry = record(&service, &free);
    assert!(entry.links.is_empty(), "{entry:?}");
    assert!(bank_lines(&entry).is_empty());
    let mut lines = entry.postings.iter();
    assert!(lines.all(|line| !has_bank_line_key(&line.metadata)));
    let own = (entry.date, entry.narration.as_deref());
    assert_eq!(own, (make_date(2024, 1, 15), Some("Cheque 101")));
    assert_eq!(cash(&service), Some(dec!(50)));
    assert_eq!(
        kinds(&service, &free),
        [ChangeKind::Matched, ChangeKind::Unmatched]
    );
    let again = unmatched(&mut service, &now, "plaid-t1").expect("a retry");
    assert_eq!(
        (again.transaction_identifier, again.written),
        (free.clone(), vec![])
    );
    let refused = unmatched(&mut service, &free, "plaid-t1");
    assert!(
        matches!(refused, Err(ServiceError::NotMatched)),
        "{refused:?}"
    );
    let listed: Vec<&str> = service
        .read_model()
        .matched_versions()
        .map(|version| version.transaction_identifier.as_str())
        .collect();
    assert_eq!(listed, [now.as_str()]);
    void(&mut service, &[&free])
        .remove(0)
        .expect("voided, as any entry");

    // Restored with its row; and without it, once another entry has it.
    let first = appended(&mut service, cheque("Cheque 102"));
    let first = matched(&mut service, &first, row("plaid-t3")).expect("matched");
    let first = first.transaction_identifier;
    delete(&mut service, &[&first]).remove(0).expect("deleted");
    let with_its_row = restored(&mut service, &first);
    assert_eq!(record(&service, &with_its_row).links, ["plaid-t3"]);
    assert_eq!(bank_lines(&record(&service, &with_its_row)).len(), 1);
    delete(&mut service, &[&with_its_row])
        .remove(0)
        .expect("deleted again");
    let second = appended(&mut service, cheque("Cheque 103"));
    let second = matched(&mut service, &second, row("plaid-t3")).expect("the row, to another");
    let without = restored(&mut service, &with_its_row);
    let entry = record(&service, &without);
    assert!(entry.links.is_empty(), "{entry:?}");
    let mut lines = entry.postings.iter();
    assert!(lines.all(|line| !has_bank_line_key(&line.metadata)));
    assert_eq!(entry.narration.as_deref(), Some("Cheque 102"));
    let other = record(&service, &second.transaction_identifier);
    assert_eq!(other.links, ["plaid-t3"]);
    remove_ledger_and_journal(&path);
}

// ── 025 unit 2: a match's records in every order of arrival ──────────────────

/// Every record `from` holds sent to `to`, in `from`'s order: those `to`
/// holds already are taken as known, and change nothing.
fn synchronize(from: &LedgerService, to: &mut LedgerService) {
    for directive in from.dag().directives() {
        to.insert_remote_directive(directive.clone())
            .expect("a record");
    }
}

/// What a read model built from `records`, in the order of `order`, says:
/// the records counted, by txid, and the current version of `entry`. After
/// each record, as a query would read it then, the history's current
/// version is the entry's, and counted.
fn read_in(records: &[Directive], order: &[usize], entry: &str) -> (Vec<String>, Option<String>) {
    let mut model = crate::read_model::ReadModel::default();
    for index in order {
        model.index_directive(&records[*index]);
        let current = model.current_version(entry);
        let history = model.history(entry).and_then(|history| history.current);
        assert_eq!(history, current, "the history's after {index} of {order:?}");
        let counted = current.is_none_or(|current| model.counts(current));
        assert!(
            counted,
            "{current:?} not counted after {index} of {order:?}"
        );
    }
    let mut counted: Vec<String> = model
        .counted()
        .map(|indexed| indexed.transaction_identifier.clone())
        .collect();
    counted.sort();
    let current = model.current_version(entry).map(str::to_owned);
    (counted, current)
}

/// 025 unit 2: the records of 018's match test, on two servers: a match,
/// an edit, the match taken off; then apart, a match on one and two edits
/// on the other, the edits winning; then matched again. Read in a thousand
/// orders of arrival, every one counts the same records, and the entry's
/// current version is the match made again and counted: the servers can't
/// disagree on what is from the bank. (018's test, which once found C
/// otherwise, read C's books between two records: see `settled` in
/// `shipped_binary.rs`.)
///
/// Bug-catch: CO-R155 (a version that arrives before the one it replaces
/// never joined to it when that one comes), CO-R156 (a version not joined
/// to the one it replaces, held already).
#[test]
fn a_match_lost_and_made_again_counts_alike_in_every_order() {
    let (first_path, second_path) = (boot_empty().1, boot_empty().1);
    let boot = |path: &PathBuf, author: &str| {
        LedgerService::boot_emitting(path, author.to_owned(), RecordFormat::V2).expect("boots")
    };
    let (mut one, mut two) = (boot(&first_path, "one"), boot(&second_path, "two"));
    for account in ["Assets:Cash", "Equity:Opening"] {
        let open = one.open_account(account.to_owned(), make_date(2024, 1, 1), vec![]);
        open.expect("opens");
    }
    synchronize(&one, &mut two);
    let date = make_date(2024, 1, 15);
    let cheque = appended(&mut two, cash_entry(date, "Cheque 101", dec!(25)));
    synchronize(&two, &mut one);
    let amount = Amount {
        number: dec!(-25.00),
        currency: "USD".to_owned(),
    };
    let link = "bankfile-r1";
    let row = MatchedRow {
        link,
        account: "Equity:Opening",
        amount: &amount,
        date: make_date(2024, 1, 18),
        description: Some("CHECK 101"),
        payee: None,
    };
    let made = matched(&mut one, &cheque, row).expect("matched");
    synchronize(&one, &mut two);
    let mut march = cash_entry(date, "March", dec!(25));
    march.links = vec![link.to_owned()];
    let made = edit(&mut two, &made.transaction_identifier, march).expect("edited");
    synchronize(&two, &mut one);
    let off = unmatched(&mut one, &made.transaction_identifier, link).expect("taken off");
    let off = off.transaction_identifier;
    synchronize(&one, &mut two);

    // Apart: a match on one, two edits on two; the edits win.
    matched(&mut one, &off, row).expect("matched apart");
    let once = edit(&mut two, &off, cash_entry(date, "Edited", dec!(25))).expect("edited");
    let again = cash_entry(date, "Edited again", dec!(25));
    let twice = edit(&mut two, &once.transaction_identifier, again).expect("edited again");
    let twice = twice.transaction_identifier;
    synchronize(&one, &mut two);
    synchronize(&two, &mut one);
    assert_eq!(
        one.read_model().current_version(&cheque),
        Some(twice.as_str())
    );
    let stands = matched(&mut one, &twice, row).expect("matched again");
    let stands = stands.transaction_identifier;

    let records: Vec<Directive> = one
        .dag()
        .directives()
        .into_iter()
        .filter(|directive| matches!(directive, Directive::Transaction(_)))
        .cloned()
        .collect();
    let as_held = (0..records.len()).collect::<Vec<usize>>();
    let (counted, current) = read_in(&records, &as_held, &cheque);
    assert_eq!(current.as_deref(), Some(stands.as_str()));
    assert!(counted.contains(&stands), "{counted:?}");
    let mut seed: u64 = 25;
    for _ in 0..1000 {
        let mut order = as_held.clone();
        for place in (1..order.len()).rev() {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let other = usize::try_from(seed >> 33).expect("fits") % (place + 1);
            order.swap(place, other);
        }
        let read = read_in(&records, &order, &cheque);
        assert_eq!(
            read,
            (counted.clone(), current.clone()),
            "in the order {order:?}"
        );
    }
    remove_ledger_and_journal(&first_path);
    remove_ledger_and_journal(&second_path);
}
