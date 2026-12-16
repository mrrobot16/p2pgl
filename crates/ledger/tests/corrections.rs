//! Which version of an entry is current, and that every reader of the books
//! uses only that one (`docs/build-log/014-corrections`, unit 1).

use chrono::NaiveDate;
use ledger::corrections::{
    reversal_of, ChangeKind, CORRECTED_AT, EDIT_ORDER, FOLLOWS, MAXIMUM_SETTLED, NODE_KEYS,
    REPLACED_BY, REPLACES, RESTORES, REVERSES, SETTLES, VOIDED,
};
use ledger::hash::compute_content_identifier;
use ledger::model::{
    Amount, CostSpecification, Directive, Flag, Metadata, Posting, PriceSpecification, Transaction,
};
use ledger::read_model::{CashFlowGroup, GroupLimits, JournalFilter, ReadModel, ReportGrouping};
use proptest::prelude::*;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use std::collections::BTreeMap;

const ACCOUNTS: [&str; 5] = [
    "Assets:Bank",
    "Assets:Bank:Savings",
    "Expenses:Food",
    "Expenses:Rent",
    "Income:Sales",
];

const AT: &str = "2026-03-01T10:00:00Z";

fn day(day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 1, day).expect("a day of January")
}

/// `number` from `from` to `to`, named `name`, at `lamport`.
fn entry(name: &str, on: u32, from: &str, to: &str, number: Decimal, lamport: u64) -> Transaction {
    let line = |account: &str, number: Decimal| Posting {
        account: account.to_owned(),
        amount: Some(Amount {
            number,
            currency: "USD".to_owned(),
        }),
        cost: None,
        price: None,
        metadata: Metadata::new(),
    };
    let entry = Transaction {
        date: day(on),
        flag: Flag::Complete,
        payee: Some(format!("payee of {name}")),
        narration: Some(name.to_owned()),
        tags: vec![],
        links: vec![format!("link-{name}")],
        postings: vec![line(to, number), line(from, -number)],
        metadata: Metadata::new(),
    };
    at(entry, lamport)
}

fn lunch(name: &str, number: Decimal, lamport: u64) -> Transaction {
    entry(name, 10, "Assets:Bank", "Expenses:Food", number, lamport)
}

fn at(mut transaction: Transaction, lamport: u64) -> Transaction {
    let metadata = &mut transaction.metadata;
    metadata.insert("openledger-lamport".to_owned(), lamport.to_string());
    transaction
}

fn identifier(transaction: &Transaction) -> String {
    compute_content_identifier(&Directive::Transaction(transaction.clone()))
}

/// `replacement` of `version`, its order its Lamport time, as the node writes.
fn replacing(mut replacement: Transaction, version: &Transaction) -> Transaction {
    let order = replacement.lamport_clock().unwrap_or_default();
    let metadata = &mut replacement.metadata;
    metadata.insert(EDIT_ORDER.to_owned(), order.to_string());
    metadata.insert(REPLACES.to_owned(), identifier(version));
    replacement
}

/// The reversal of `version`, for `replacement` or a delete, whose order is
/// its Lamport time, as the node writes.
fn reversing(
    version: &Transaction,
    replacement: Option<&Transaction>,
    settles: &[&Transaction],
    lamport: u64,
) -> Transaction {
    let settles: Vec<String> = settles.iter().map(|other| identifier(other)).collect();
    let replacement = replacement.map(identifier);
    let mut reversal = reversal_of(
        version,
        &identifier(version),
        replacement.as_deref(),
        &settles,
        AT,
    );
    if replacement.is_none() {
        let order = lamport.to_string();
        reversal.metadata.insert(EDIT_ORDER.to_owned(), order);
    }
    at(reversal, lamport)
}

/// `posted`, posted again after `delete` deleted `version`, as the node
/// writes it (unit 4a).
fn posting_again(
    mut posted: Transaction,
    version: &Transaction,
    delete: &Transaction,
) -> Transaction {
    let order = posted.lamport_clock().unwrap_or_default();
    let metadata = &mut posted.metadata;
    metadata.insert(EDIT_ORDER.to_owned(), order.to_string());
    metadata.insert(REPLACES.to_owned(), identifier(version));
    metadata.insert(FOLLOWS.to_owned(), identifier(delete));
    metadata.insert(CORRECTED_AT.to_owned(), AT.to_owned());
    posted
}

fn directives(records: &[Transaction]) -> Vec<Directive> {
    records
        .iter()
        .cloned()
        .map(Directive::Transaction)
        .collect()
}

/// The model `records` make, the same in every order they can arrive in
/// (every rotation, and each reversed) and built at once.
fn model(records: &[Transaction]) -> ReadModel {
    let built = ReadModel::build(&directives(records));
    for first in 0..records.len() {
        let mut order = directives(records);
        order.rotate_left(first);
        for _ in 0..2 {
            let mut live = ReadModel::default();
            for directive in &order {
                live.index_directive(directive);
            }
            assert_eq!(books(&live), books(&built), "from record {first}");
            order.reverse();
        }
    }
    built
}

fn names(model: &ReadModel) -> Vec<String> {
    let journal = model.journal(None, None, None, usize::MAX, 0);
    journal
        .iter()
        .map(|indexed| indexed.transaction.narration.clone().unwrap_or_default())
        .collect()
}

/// Everything the books answer, by every reader, with no txid in it.
fn books(model: &ReadModel) -> Vec<String> {
    let mut answers = vec![
        format!("{:?}", names(model)),
        format!("{:?}", model.trial_balance(day(31))),
        format!("{:?}", model.trial_balance(day(10))),
        format!("{:?}", model.balance_sheet(day(15))),
        format!("{:?}", model.income_statement(day(5), day(20))),
    ];
    let limits = GroupLimits {
        groups: 1_000,
        rows: 1_000,
    };
    let by_payee =
        model.try_grouped_income_statement(day(1), day(31), ReportGrouping::Payee, limits);
    answers.push(format!("{by_payee:?}"));
    let cash_flow = model.try_cash_flow_statements(&[(day(5), day(20))], |account| {
        if account == "Assets:Bank" {
            CashFlowGroup::Cash
        } else {
            CashFlowGroup::Operating
        }
    });
    answers.push(format!("{cash_flow:?}"));
    for account in ACCOUNTS {
        let on_account = JournalFilter {
            account: Some(account),
            ..JournalFilter::default()
        };
        answers.push(format!(
            "{account}: {:?} {:?} {:?} {:?} {}",
            model.latest_posting_date(account),
            model.account_balance(account, None),
            model.account_balance(account, Some(day(12))),
            model.accounts_with_lines_under(account),
            model.journal_page(&on_account, true, 3, 0).total,
        ));
        for line in model.try_register_lines(account).expect("in range") {
            answers.push(format!(
                "{account}: {:?} {} {:?}",
                line.transaction.narration, line.posting_index, line.balance
            ));
        }
    }
    let queries: Vec<(&str, NaiveDate)> = ACCOUNTS.map(|account| (account, day(14))).to_vec();
    answers.push(format!("{:?}", model.balances_at_dates(&queries)));
    answers
}

/// The books `model` should answer: its journal's entries alone, as if each
/// had been entered once, in that order, and never changed.
fn entered_once(model: &ReadModel) -> Vec<String> {
    let journal = model.journal(None, None, None, usize::MAX, 0);
    let entries: Vec<Transaction> = journal
        .iter()
        .zip(1..)
        .map(|(indexed, lamport)| {
            let mut transaction = at(indexed.transaction.clone(), lamport);
            let metadata = &mut transaction.metadata;
            metadata.retain(|key, _| !NODE_KEYS.contains(&key.as_str()));
            transaction
        })
        .collect();
    books(&ReadModel::build(&directives(&entries)))
}

/// The txids that count among `records`, by the rules as
/// `ledger::corrections` states them, read over the whole set at once.
fn counted_by_the_rules(records: &[Directive]) -> Vec<String> {
    let held: BTreeMap<String, &Transaction> = records
        .iter()
        .filter_map(|record| match record {
            Directive::Transaction(transaction) => Some((identifier(transaction), transaction)),
            _ => None,
        })
        .collect();
    let key = |record: &Transaction, key: &str| record.metadata.get(key).cloned();
    let version = |name: &str| {
        let record = held.get(name).copied();
        record.filter(|record| key(record, REVERSES).is_none())
    };
    let older = |name: &str| {
        let older = key(version(name)?, REPLACES)?;
        version(&older).map(|_| older)
    };
    let effective: Vec<&Transaction> = held
        .values()
        .copied()
        .filter(|record| {
            let Some(named) = key(record, REVERSES) else {
                return false;
            };
            let exact = version(&named).is_some_and(|old| {
                let exact = reversal_of(old, "", None, &[], "");
                (exact.date, exact.postings) == (record.date, record.postings.clone())
            });
            let replacement = key(record, REPLACED_BY);
            exact && replacement.is_none_or(|name| older(&name) == Some(named))
        })
        .collect();
    // Posted again after a delete that takes effect, of what it was made from.
    let follows = |record: &Transaction| {
        let Some(delete) = key(record, FOLLOWS) else {
            return false;
        };
        effective.iter().any(|reversal| {
            identifier(reversal) == delete
                && key(reversal, REPLACED_BY).is_none()
                && key(reversal, REVERSES) == key(record, REPLACES)
        })
    };
    let says = |name: &str, value: &str| {
        effective
            .iter()
            .filter_map(|record| key(record, name))
            .any(|named| named.split(' ').any(|named| named == value))
    };
    let mut current: BTreeMap<String, (Option<u64>, String)> = BTreeMap::new();
    let mut counted = Vec::new();
    for (name, record) in &held {
        if key(record, REVERSES).is_some() {
            if !effective.iter().any(|other| identifier(other) == *name) {
                counted.push(name.clone());
            }
            continue;
        }
        let replacement = key(record, REPLACES).is_some();
        if says(REVERSES, name)
            || (replacement && says(SETTLES, name))
            || (older(name).is_some() && !says(REPLACED_BY, name) && !follows(record))
        {
            continue;
        }
        let mut first = name.clone();
        while let Some(version) = older(&first) {
            first = version;
        }
        let order = key(record, EDIT_ORDER).and_then(|order| order.parse().ok());
        let place = (order, name.clone());
        let latest = current.entry(first).or_insert_with(|| place.clone());
        *latest = place.max(latest.clone());
    }
    counted.extend(current.into_values().map(|(_, name)| name));
    counted.sort();
    counted
}

/// An edit shows the replacement and not the old version or the reversal; a
/// delete shows nothing. A replacement whose reversal hasn't arrived isn't
/// shown, and one whose old version isn't held is an ordinary entry. The old
/// version stays readable by its txid, and no longer binds an account's
/// `close`.
///
/// Bug-catch: CO-R1 (a replacement counted alone), CO-R2 (a reversal shown),
/// CO-R3 (an old version still counted), CO-R23 (the journal listing it).
#[test]
fn an_edit_shows_the_replacement_and_a_delete_nothing() {
    let first = lunch("first", dec!(10), 1);
    let second = replacing(lunch("second", dec!(12.50), 2), &first);
    let edit = reversing(&first, Some(&second), &[], 3);
    let delete = reversing(&second, None, &[], 4);

    let half = model(&[first.clone(), second.clone()]);
    assert_eq!(names(&half), ["first"], "the edit's reversal isn't here");
    assert_eq!(names(&model(std::slice::from_ref(&second))), ["second"]);

    let edited = model(&[first.clone(), second.clone(), edit.clone()]);
    assert_eq!(names(&edited), ["second"]);
    assert!(edited.transaction(&identifier(&first)).is_some());
    assert!(!edited.counts(&identifier(&first)));

    let deleted = model(&[first, second, edit, delete]);
    assert_eq!(names(&deleted), Vec::<String>::new());
    assert!(deleted.trial_balance(day(31)).rows.is_empty());
    assert_eq!(deleted.latest_posting_date("Assets:Bank"), None);
}

/// A reversal that isn't exactly the old version negated changes nothing and
/// is an ordinary entry: another cost, price, amount, account, date or
/// currency, a line fewer. So is one naming a replacement made from another entry, a reversal
/// of a reversal, and a replacement of one.
///
/// Bug-catch: CO-R4 (any reversal taken), CO-R5 (another entry's replacement
/// taken), CO-R6 (a reversal taken for a version), CO-R26 (another cost
/// taken), CO-R27 (another price taken).
#[test]
fn a_reversal_that_is_not_exact_is_an_ordinary_entry() {
    let first = lunch("first", dec!(10), 1);
    let other = entry("other", 10, "Assets:Bank", "Expenses:Rent", dec!(7), 2);
    let exact = reversing(&first, None, &[], 3);
    let changes: [fn(&mut Transaction); 7] = [
        |reversal| {
            reversal.postings[0].cost = Some(CostSpecification {
                amount: None,
                date: None,
            });
        },
        |reversal| {
            let price = reversal.postings[1].amount.clone().expect("one");
            reversal.postings[0].price = Some(PriceSpecification::Unit(price));
        },
        |reversal| reversal.postings[0].amount.as_mut().expect("one").number += dec!(0.01),
        |reversal| reversal.postings[0].account = "Expenses:Rent".to_owned(),
        |reversal| reversal.date = day(11),
        |reversal| reversal.postings[1].amount.as_mut().expect("one").currency = "EUR".to_owned(),
        |reversal| {
            reversal.postings.pop();
        },
    ];
    for (index, change) in changes.iter().enumerate() {
        let mut inexact = exact.clone();
        change(&mut inexact);
        let changed = model(&[first.clone(), inexact]);
        assert_eq!(names(&changed), ["first", "Reversal"], "change {index}");
        assert_eq!(books(&changed), entered_once(&changed), "change {index}");
    }

    let of_other = replacing(lunch("of other", dec!(8), 4), &other);
    let stolen = reversing(&first, Some(&of_other), &[], 5);
    let books_with = model(&[first.clone(), other, of_other, stolen]);
    assert_eq!(names(&books_with), ["first", "other", "Reversal"]);

    let undone = reversing(&exact, None, &[], 6);
    let replaced = replacing(lunch("of a reversal", dec!(9), 7), &exact);
    assert_eq!(
        names(&model(&[first, exact, undone, replaced])),
        ["Reversal", "of a reversal"],
        "the delete stands"
    );
}

/// Two servers change one version before they sync. An edit wins over a
/// delete; of two edits, the later by its order number, however they arrive. The
/// next change settles the other, so a delete then deletes the entry. One
/// that didn't see the other leaves it.
///
/// Bug-catch: CO-R7 (the winner not the latest), CO-R8 (a settled version
/// coming back).
#[test]
fn two_servers_changes_leave_one_current_version() {
    let first = lunch("first", dec!(10), 1);
    let ours = replacing(lunch("ours", dec!(11), 9), &first);
    let theirs = replacing(lunch("theirs", dec!(12), 10), &first);
    let our_edit = reversing(&first, Some(&ours), &[], 11);
    let their_edit = reversing(&first, Some(&theirs), &[], 12);
    let delete = reversing(&first, None, &[], 20);

    let deleted_too = [first.clone(), ours.clone(), our_edit.clone(), delete];
    assert_eq!(names(&model(&deleted_too)), ["ours"]);

    let both = vec![first, ours.clone(), our_edit, theirs.clone(), their_edit];
    assert_eq!(names(&model(&both)), ["theirs"]);

    let with = |change: Transaction| [both.clone(), vec![change]].concat();
    let settled = reversing(&theirs, None, &[&ours], 21);
    assert_eq!(names(&model(&with(settled))), Vec::<String>::new());
    let unseen = reversing(&theirs, None, &[], 21);
    assert_eq!(names(&model(&with(unseen))), ["ours"]);
}

/// Two servers can hold one record with two Lamport times, which no txid
/// covers. The current version is the same on both: it goes by the number in
/// the record's signed content.
///
/// Bug-catch: CO-R9 (the winner by the envelope's Lamport time).
#[test]
fn an_envelopes_lamport_time_does_not_choose_the_current_version() {
    let first = lunch("first", dec!(10), 1);
    let ours = replacing(lunch("ours", dec!(11), 2), &first);
    let theirs = replacing(lunch("theirs", dec!(12), 3), &first);
    let our_edit = reversing(&first, Some(&ours), &[], 4);
    let their_edit = reversing(&first, Some(&theirs), &[], 5);
    let resent = at(ours.clone(), 30);
    assert_eq!(identifier(&resent), identifier(&ours));
    for ours in [ours, resent] {
        let records = [
            first.clone(),
            ours,
            theirs.clone(),
            our_edit.clone(),
            their_edit.clone(),
        ];
        assert_eq!(names(&model(&records)), ["theirs"]);
    }
}

/// A reversal settles at most [`MAXIMUM_SETTLED`] versions, however many it
/// names, and only replacements: it can't hide an entry never edited.
///
/// Bug-catch: CO-R28 (every name taken), CO-R29 (an unedited entry settled).
#[test]
fn a_reversal_settles_a_few_replacements_only() {
    let other = entry("other", 10, "Assets:Bank", "Expenses:Rent", dec!(7), 2);
    let first = lunch("first", dec!(10), 1);
    let settling = reversing(&first, None, &[&other], 3);
    let books_with = model(&[first.clone(), other, settling]);
    assert_eq!(names(&books_with), ["other"]);

    let ours = replacing(lunch("ours", dec!(11), 4), &first);
    let edit = reversing(&first, Some(&ours), &[], 5);
    for (before, expected) in [(MAXIMUM_SETTLED - 1, 0), (MAXIMUM_SETTLED, 1)] {
        let mut settling = reversing(&first, None, &[], 6);
        let named = format!("{}{}", "x ".repeat(before), identifier(&ours));
        settling.metadata.insert(SETTLES.to_owned(), named);
        let settled = model(&[first.clone(), ours.clone(), edit.clone(), settling]);
        assert_eq!(names(&settled).len(), expected, "after {before}");
    }
}

/// Every record `model` lists with `include_corrected`, in order.
fn every_record(model: &ReadModel) -> Vec<&str> {
    let filter = JournalFilter {
        include_corrected: true,
        ..JournalFilter::default()
    };
    let page = model.journal_page(&filter, false, usize::MAX, 0);
    let identifiers = page.entries.iter();
    identifiers
        .map(|indexed| indexed.transaction_identifier.as_str())
        .collect()
}

/// An edited entry keeps its first version's place within a day, in the
/// journal and the register, on another day too, and after the first version's
/// stored copy gets another Lamport time. The register gives each line its
/// entry's id. With `include_corrected` the old version and its reversal stand
/// beside the entry.
///
/// Bug-catch: CO-R68 (an edited entry moving to the end of its day), CO-R69
/// (a live correction not sorted in), CO-R70 (the old versions not listed), CO-R71
/// (a later version left where a stored copy's change put it).
#[test]
fn an_edited_entry_keeps_its_place_within_a_day() {
    let morning = lunch("morning", dec!(1), 1);
    let noon = lunch("noon", dec!(2), 2);
    let night = lunch("night", dec!(3), 3);
    let corrected = replacing(lunch("noon, corrected", dec!(4), 4), &noon);
    let edit = reversing(&noon, Some(&corrected), &[], 5);
    let records = [
        morning.clone(),
        noon.clone(),
        night.clone(),
        corrected.clone(),
        edit.clone(),
    ];
    let edited = model(&records);
    assert_eq!(names(&edited), ["morning", "noon, corrected", "night"]);
    let lines = edited.try_register_lines("Assets:Bank").expect("in range");
    let entries: Vec<&str> = lines.iter().map(|line| line.entry_identifier).collect();
    assert_eq!(entries, [&morning, &noon, &night].map(identifier));
    assert_eq!(
        every_record(&edited),
        [&morning, &noon, &corrected, &edit, &night].map(identifier)
    );

    let mut moved = lunch("moved", dec!(1), 6);
    moved.date = day(11);
    let moved = replacing(moved, &morning);
    let edit = reversing(&morning, Some(&moved), &[], 7);
    let mut early = lunch("early", dec!(5), 3);
    early.date = day(11);
    let mut live = model(&[morning.clone(), early, moved, edit]);
    assert_eq!(names(&live), ["moved", "early"]);
    live.reindex_directive(&Directive::Transaction(at(morning, 4)));
    assert_eq!(names(&live), ["early", "moved"]);

    // The old version arrives last, on a later day, and moves the correction.
    let mut late = lunch("late", dec!(1), 1);
    late.date = day(12);
    let other = lunch("other", dec!(5), 3);
    let corrected = replacing(lunch("corrected", dec!(2), 6), &late);
    let edit = reversing(&late, Some(&corrected), &[], 7);
    let mut live = ReadModel::default();
    for record in directives(&[other, corrected, late, edit]) {
        live.index_directive(&record);
    }
    assert_eq!(names(&live), ["corrected", "other"]);
}

/// The history of an entry two servers edited, then deleted: the same by any
/// of its records' txids, each change with whether it led to the entry as it
/// is, in the order they were made and not by the servers' clocks.
/// Nothing that names a reversal is in it.
///
/// Bug-catch: CO-R72 (the change that lost taken for applied), CO-R73 (a
/// reversal's txid finding nothing), CO-R74 (the changes by the clock), CO-R75
/// (a replacement alone listed as a version), CO-R84 (what names a reversal
/// listed).
#[test]
fn an_entrys_history_says_which_changes_led_to_it() {
    let first = lunch("first", dec!(10), 1);
    let ours = replacing(lunch("ours", dec!(11), 9), &first);
    let theirs = replacing(lunch("theirs", dec!(12), 10), &first);
    let our_edit = reversing(&first, Some(&ours), &[], 11);
    let their_edit = reversing(&first, Some(&theirs), &[], 12);
    let beaten = reversing(&first, None, &[], 13);
    // By a server whose clock is a month behind.
    let mut delete = reversing(&theirs, None, &[&ours], 14);
    let behind = "2026-02-01T10:00:00Z".to_owned();
    delete.metadata.insert(CORRECTED_AT.to_owned(), behind);
    let alone = replacing(lunch("alone", dec!(13), 20), &first);

    let edits = [&first, &ours, &theirs, &our_edit, &their_edit, &beaten].map(Clone::clone);
    let all = [edits.to_vec(), vec![delete.clone(), alone]].concat();
    for (records, current, deleted) in [(edits.to_vec(), Some(&theirs), 0), (all, None, 1)] {
        let model = model(&records);
        for record in &records {
            let history = model.history(&identifier(record)).expect("a history");
            assert_eq!(history.entry, identifier(&first));
            assert_eq!(history.current, current.map(identifier).as_deref());
            let versions = [&first, &ours, &theirs].map(identifier);
            assert_eq!(history.versions, versions);
            let changes: Vec<(&str, bool)> = history
                .changes
                .iter()
                .map(|change| (change.record, change.applied))
                .collect();
            let expected = [
                (&our_edit, false),
                (&their_edit, true),
                (&beaten, false),
                (&delete, true),
            ]
            .map(|(change, applied)| (identifier(change), applied));
            let expected = expected.iter().take(3 + deleted);
            let expected: Vec<(&str, bool)> = expected
                .map(|(change, applied)| (change.as_str(), *applied))
                .collect();
            assert_eq!(changes, expected);
        }
        let entries = model.deleted_entries();
        assert_eq!(entries.len(), deleted);
        for entry in entries {
            assert_eq!(entry.version.transaction, theirs);
            assert_eq!(entry.change.record, identifier(&delete));
        }
    }
    assert_eq!(model(&edits).history("absent"), None);
    let other = lunch("other", dec!(1), 1);
    let history = model(std::slice::from_ref(&other));
    let history = history.history(&identifier(&other)).expect("a history");
    assert_eq!(history.current, Some(identifier(&other).as_str()));
    assert_eq!((history.versions.len(), history.changes.len()), (1, 0));

    // A reversal of nothing held is an entry; what was made from it, another.
    let replaced = replacing(lunch("of a reversal", dec!(9), 2), &our_edit);
    let edited = replacing(lunch("edited", dec!(9), 3), &replaced);
    let edit = reversing(&replaced, Some(&edited), &[], 4);
    let model = model(&[our_edit.clone(), replaced, edited, edit]);
    let history = model.history(&identifier(&our_edit)).expect("a history");
    assert_eq!(history.versions, [identifier(&our_edit)]);
}

/// Two servers edit one version, and one deletes its own edit, the later.
/// After they sync the other's is current, and deleting it is what deleted the
/// entry: the deleted list and the history say so.
///
/// Bug-catch: CO-R83 (the last version's delete taken for the last delete).
#[test]
fn the_last_delete_is_the_one_that_deleted_the_entry() {
    let first = lunch("first", dec!(10), 1);
    let ours = replacing(lunch("ours", dec!(11), 5), &first);
    let theirs = replacing(lunch("theirs", dec!(12), 9), &first);
    let our_edit = reversing(&first, Some(&ours), &[], 6);
    let their_edit = reversing(&first, Some(&theirs), &[], 10);
    let their_delete = reversing(&theirs, None, &[], 11);
    let mut records = vec![
        first.clone(),
        ours.clone(),
        theirs,
        our_edit.clone(),
        their_edit,
        their_delete,
    ];
    assert_eq!(names(&model(&records)), ["ours"]);
    let delete = reversing(&ours, None, &[], 12);
    records.push(delete.clone());
    let model = model(&records);
    let entries = model.deleted_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].version.transaction, ours);
    assert_eq!(entries[0].change.record, identifier(&delete));
    let history = model.history(&identifier(&first)).expect("a history");
    let applied = history.changes.iter().filter(|change| change.applied);
    let applied: Vec<&str> = applied.map(|change| change.record).collect();
    assert_eq!(applied, [&our_edit, &delete].map(identifier));
}

/// An entry from the bank feed deleted and posted again from the bank inbox
/// (unit 4a) is the same entry, current again, and its history says it was
/// deleted and posted again. Deleted again, the deleted list names its last
/// version and the last delete. Posted after a reversal that isn't a delete,
/// or after the delete of another version, it isn't shown.
///
/// Bug-catch: CO-R87 (posting again not live), CO-R88 (posting again after
/// any reversal), CO-R89 (the change posting again made not in the history),
/// CO-R90 (the first delete taken for the one that deleted it), CO-R120
/// (after the delete of another version).
#[test]
fn an_entry_posted_again_continues_after_its_delete() {
    let first = lunch("first", dec!(10), 1);
    let delete = reversing(&first, None, &[], 2);
    let again = posting_again(lunch("again", dec!(10), 3), &first, &delete);
    let posted = model(&[first.clone(), delete.clone(), again.clone()]);
    assert_eq!(names(&posted), ["again"]);
    assert!(posted.deleted_entries().is_empty());
    assert_eq!(
        posted.entry_identifier(&identifier(&again)),
        identifier(&first)
    );
    let history = posted.history(&identifier(&again)).expect("a history");
    let changes: Vec<(ChangeKind, String, bool)> = history
        .changes
        .iter()
        .map(|change| (change.kind, change.record.to_owned(), change.applied))
        .collect();
    assert_eq!(
        changes,
        [
            (ChangeKind::Deleted, identifier(&delete), true),
            (ChangeKind::PostedAgain, identifier(&again), true),
        ]
    );
    assert_eq!(history.versions, [&first, &again].map(identifier));

    let second = reversing(&again, None, &[], 4);
    let records = [first.clone(), delete, again.clone(), second.clone()];
    let deleted = model(&records);
    assert!(names(&deleted).is_empty());
    let entries = deleted.deleted_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].version.transaction, again);
    assert_eq!(entries[0].change.record, identifier(&second));

    // After an edit's reversal, not a delete: nothing new is shown.
    let edited = replacing(lunch("edited", dec!(11), 5), &first);
    let edit = reversing(&first, Some(&edited), &[], 6);
    let stray = posting_again(lunch("stray", dec!(10), 7), &first, &edit);
    let records = [first.clone(), edited, edit, stray];
    assert_eq!(names(&model(&records)), ["edited"]);

    // Made from another entry, after this one's delete: that one stands.
    let other = lunch("other", dec!(12), 8);
    let delete = reversing(&first, None, &[], 9);
    let stray = posting_again(lunch("stray", dec!(12), 10), &other, &delete);
    assert_eq!(names(&model(&[first, other, delete, stray])), ["other"]);
}

/// A voided entry (016 unit 2) is in the journal and on its accounts'
/// registers, and in no sum: every reader answers as if only the other
/// entries had amounts, in whatever order the void's records arrive, and
/// again once it is restored or deleted. A version that says `voided` and has
/// an amount is summed like any other.
///
/// Bug-catch: VR-R36 (a voided entry's zero lines in the sums), VR-R37 (a
/// version with the key and an amount left out of them), VR-R38 (a void that
/// arrives before what it replaces counted differently).
#[test]
fn a_voided_entry_is_listed_and_not_summed_in_any_order() {
    let voided = |name: &str, number: Decimal, lamport: u64, of: &Transaction| {
        let mut zero = entry(name, 10, "Assets:Bank", "Expenses:Rent", number, lamport);
        zero.metadata.insert(VOIDED.to_owned(), "true".to_owned());
        replacing(zero, of)
    };
    let kept = lunch("kept", dec!(10), 1);
    let rent = entry("rent", 10, "Assets:Bank", "Expenses:Rent", dec!(40), 2);
    let zero = voided("rent", dec!(0), 3, &rent);
    let void = reversing(&rent, Some(&zero), &[], 4);
    let records = [kept.clone(), rent.clone(), zero.clone(), void.clone()];
    let first = model(&records);
    assert_eq!(names(&first), ["kept", "rent"]);
    let answers = books(&first);
    let text = answers.join("\n");
    assert!(text.contains("\"Expenses:Food\""), "{text}");
    // The register lists it, and nothing else names the account.
    let rent_lines: Vec<&String> = answers
        .iter()
        .filter(|answer| answer.contains("Expenses:Rent"))
        .collect();
    assert_eq!(rent_lines.len(), 2, "{rent_lines:?}");
    assert!(rent_lines
        .iter()
        .all(|line| line.starts_with("Expenses:Rent: ")));
    assert_eq!(
        first
            .try_register_lines("Expenses:Rent")
            .expect("lines")
            .len(),
        1
    );
    assert!(first.account_balance("Expenses:Rent", None).is_none());
    for order in [[3, 2, 1, 0], [2, 3, 0, 1], [1, 0, 3, 2], [3, 0, 2, 1]] {
        let arrived: Vec<Transaction> = order.iter().map(|&place| records[place].clone()).collect();
        assert_eq!(books(&model(&arrived)), answers, "{order:?}");
    }

    // Restored: summed again, as if never voided.
    let mut back = replacing(
        entry("rent", 10, "Assets:Bank", "Expenses:Rent", dec!(40), 5),
        &zero,
    );
    back.metadata.insert(RESTORES.to_owned(), identifier(&rent));
    let restore = reversing(&zero, Some(&back), &[], 6);
    let mut restored = records.to_vec();
    restored.extend([back, restore]);
    let plain = books(&model(&[kept.clone(), rent.clone()]));
    assert_eq!(books(&model(&restored)), plain);
    restored.reverse();
    assert_eq!(books(&model(&restored)), plain);
    // Deleted: gone from the lists too.
    let delete = reversing(&zero, None, &[], 7);
    let mut deleted = records.to_vec();
    deleted.push(delete);
    assert_eq!(
        books(&model(&deleted)),
        books(&model(std::slice::from_ref(&kept)))
    );

    // The key with an amount is no void.
    let stray = voided("rent", dec!(7), 3, &rent);
    let edit = reversing(&rent, Some(&stray), &[], 4);
    let summed = model(&[kept, rent, stray, edit]);
    let balance = summed
        .account_balance("Expenses:Rent", None)
        .expect("a balance");
    assert_eq!(balance.balances.get("USD"), Some(&dec!(7)));
}

/// What to do to an entry: which (of those there are), to what day, between
/// which accounts, and the new amount, or `None` to delete it.
type Change = (usize, u32, usize, usize, Option<(i64, u32)>);

fn change() -> impl Strategy<Value = Change> {
    let amount = prop::option::weighted(0.8, (1i64..100_000, 0u32..4));
    (0usize..100, 1u32..31, 0usize..5, 0usize..5, amount)
}

fn changed(name: usize, (_, on, from, to, amount): Change, lamport: u64) -> Transaction {
    let (mantissa, scale) = amount.unwrap_or((100, 2));
    let number = Decimal::new(mantissa, scale);
    let (from, to) = (ACCOUNTS[from], ACCOUNTS[to]);
    entry(&format!("entry {name}"), on, from, to, number, lamport)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    /// One server's changes, in any order of arrival: the journal is each
    /// entry as it was last left, every reader answers as if only those had
    /// ever been entered, down to how a balance is spelled, and the balances
    /// are the plain sums of every record, which is what Beancount makes of
    /// the node's own file.
    ///
    /// Bug-catch: CO-R3, CO-R10 (what is taken back not dropped from a sum),
    /// CO-R11 (the register reading old versions), CO-R12 (`verify`'s sweep
    /// reading them), CO-R13, CO-R24 and CO-R25 (the reports), CO-R14 (accounts with nothing
    /// left on them listed).
    #[test]
    fn the_books_are_each_entry_as_it_was_last_left(
        entries in prop::collection::vec(change(), 1..5),
        changes in prop::collection::vec(change(), 0..8),
        order in any::<prop::sample::Index>(),
    ) {
        let mut lamport = 0;
        let mut next = || {
            lamport += 1;
            lamport
        };
        let mut current: Vec<Transaction> = Vec::new();
        for (name, entered) in entries.into_iter().enumerate() {
            current.push(changed(name, entered, next()));
        }
        let mut records = current.clone();
        for (index, change) in changes.into_iter().enumerate() {
            if current.is_empty() {
                break;
            }
            let version = current.swap_remove(change.0 % current.len());
            let replacement = change.4.map(|_| {
                replacing(changed(100 + index, change, next()), &version)
            });
            records.extend(replacement.clone());
            records.push(reversing(&version, replacement.as_ref(), &[], next()));
            current.extend(replacement);
        }
        let mut arrival = directives(&records);
        let start = order.index(arrival.len());
        arrival.rotate_left(start);
        arrival.reverse();
        let mut live = ReadModel::default();
        for directive in &arrival {
            live.index_directive(directive);
        }

        let mut expected: Vec<String> =
            current.iter().filter_map(|entry| entry.narration.clone()).collect();
        let mut shown = names(&live);
        expected.sort();
        shown.sort();
        prop_assert_eq!(shown, expected);
        prop_assert_eq!(books(&live), entered_once(&live));
        prop_assert_eq!(books(&live), books(&ReadModel::build(&arrival)));
        for account in ACCOUNTS {
            let plain: Decimal = records
                .iter()
                .flat_map(|record| &record.postings)
                .filter(|posting| posting.account == account)
                .filter_map(|posting| Some(posting.amount.as_ref()?.number))
                .sum();
            let balance = live.account_balance(account, None);
            let shown = balance.and_then(|entry| entry.balances.get("USD").copied());
            prop_assert_eq!(shown.unwrap_or_default(), plain, "{}", account);
        }
    }

    /// Any records that name each other, conflicts and nonsense included
    /// (halves of edits, reversals of reversals, both keys on one record):
    /// after each arrival the books are those built at once from what has
    /// arrived, and the entries in them those the rules give, read over all
    /// the records at once. So is each entry's history, the list of deleted
    /// entries, and every record's place.
    ///
    /// Bug-catch: CO-R6, CO-R15 (the versions of one entry not joined), CO-R16
    /// (a late old version not looked at), CO-R30 (nor a late replacement).
    #[test]
    fn the_books_depend_on_the_records_and_not_on_their_order(
        steps in prop::collection::vec((change(), 0u8..12, 0usize..100, 0u64..4), 1..14),
        keys in prop::collection::vec(any::<u32>(), 32),
    ) {
        let mut records = vec![changed(0, (0, 10, 0, 2, Some((1000, 2))), 1)];
        for (index, (change, kind, other, lamport)) in steps.into_iter().enumerate() {
            let version = records[change.0 % records.len()].clone();
            let another = records[other % records.len()].clone();
            let replacement = replacing(changed(index + 1, change, lamport), &version);
            match kind {
                0 => records.push(changed(index + 1, change, lamport)),
                1 => records.push(replacement),
                2 => records.push(reversing(&version, None, &[], lamport)),
                3 => records.push(reversing(&version, None, &[&another], lamport)),
                4 => records.push(reversing(&version, Some(&another), &[], lamport)),
                5 => {
                    let mut both = replacement;
                    both.metadata.insert(REVERSES.to_owned(), identifier(&another));
                    both.metadata.insert(REPLACED_BY.to_owned(), identifier(&version));
                    records.push(both);
                }
                10 | 11 => {
                    // Posted again after a reversal, mostly a delete, of the
                    // version it names; else after `another`, of `version`.
                    let reversals: Vec<&Transaction> = records
                        .iter()
                        .filter(|record| record.metadata.contains_key(REVERSES))
                        .collect();
                    let delete = match reversals.len() {
                        0 => another.clone(),
                        count => reversals[other % count].clone(),
                    };
                    let named = delete.metadata.get(REVERSES).cloned().unwrap_or_default();
                    let deleted = records.iter().find(|record| identifier(record) == named);
                    let deleted = match deleted {
                        Some(deleted) if kind == 10 => deleted.clone(),
                        _ => version,
                    };
                    let posted = changed(index + 1, change, lamport);
                    records.push(posting_again(posted, &deleted, &delete));
                }
                _ => {
                    // Half the edits settle a replacement made before.
                    let replacements: Vec<Transaction> = records
                        .iter()
                        .filter(|record| record.metadata.contains_key(REPLACES))
                        .cloned()
                        .collect();
                    let settled = (kind > 7 && !replacements.is_empty())
                        .then(|| &replacements[other % replacements.len()]);
                    let settles: Vec<&Transaction> = settled.into_iter().collect();
                    records.push(reversing(&version, Some(&replacement), &settles, lamport));
                    records.push(replacement);
                }
            }
        }
        let mut arrival: Vec<(u32, Directive)> = directives(&records)
            .into_iter()
            .enumerate()
            .map(|(index, directive)| (keys[index % keys.len()], directive))
            .collect();
        arrival.sort_by_key(|(key, _)| *key);
        let arrival: Vec<Directive> = arrival.into_iter().map(|(_, record)| record).collect();
        let mut live = ReadModel::default();
        for (index, directive) in arrival.iter().enumerate() {
            live.index_directive(directive);
            let built = ReadModel::build(&arrival[..=index]);
            prop_assert_eq!(books(&live), books(&built), "after {}", index);
            let journal = live.journal(None, None, None, usize::MAX, 0);
            let mut shown: Vec<String> = journal
                .iter()
                .map(|indexed| indexed.transaction_identifier.clone())
                .collect();
            shown.sort();
            prop_assert_eq!(shown, counted_by_the_rules(&arrival[..=index]));
            prop_assert_eq!(every_record(&live), every_record(&built));
            for record in every_record(&live) {
                let history = live.history(record);
                prop_assert_eq!(&history, &built.history(record));
                let history = history.expect("a history");
                prop_assert!(history.current.is_none_or(|current| live.counts(current)));
                prop_assert!(!live.counts(record) || history.current == Some(record));
            }
            let deleted = |model: &ReadModel| -> Vec<String> {
                let entries = model.deleted_entries();
                entries.iter().map(|entry| format!("{:?}", entry.change)).collect()
            };
            prop_assert_eq!(deleted(&live), deleted(&built));
        }
    }
}

/// An edit on 120,000 entries costs what its own lines do, not a walk over
/// the books: a thousand of them take under a fifth of the time to build the books.
///
/// Bug-catch: CO-R17 (the balances built again for each change).
#[test]
fn a_correction_does_not_rescan_the_books() {
    let entries: Vec<Transaction> = (0..120_000u64)
        .map(|index| lunch(&index.to_string(), dec!(1.25), index + 1))
        .collect();
    let building = std::time::Instant::now();
    let mut model = ReadModel::build(&directives(&entries));
    let built_in = building.elapsed();

    let changes: Vec<Directive> = entries[..1_000]
        .iter()
        .flat_map(|version| {
            let replacement = replacing(lunch("edited", dec!(2), 200_000), version);
            let reversal = reversing(version, Some(&replacement), &[], 200_001);
            directives(&[replacement, reversal])
        })
        .collect();
    let correcting = std::time::Instant::now();
    for change in &changes {
        model.index_directive(change);
    }
    let corrected_in = correcting.elapsed();
    println!("built in {built_in:?}; 1,000 edits in {corrected_in:?}");
    assert!(
        corrected_in < built_in / 5,
        "{corrected_in:?} of {built_in:?}"
    );
    let balance = model.account_balance("Expenses:Food", None);
    assert_eq!(
        balance.expect("a balance").balances.get("USD"),
        Some(&dec!(150750.00))
    );
}

/// A record that joins an entry costs the same however many the entry has:
/// peers send these, and they are taken in under the write lock. 20,000 edits
/// in a row, newest first and oldest first; 20,000 deletes of one entry; and
/// 10,000 servers' edits of one version, its older versions arriving after.
/// Then the last version's entry is found, every record listed in its place,
/// and the history read.
///
/// Bug-catch: CO-R31 (each record walking back to the first version), CO-R32
/// (the many live versions moved to the few), CO-R76 (the larger entry put
/// under the smaller).
#[test]
fn a_record_costs_the_same_however_large_its_entry_is() {
    let mut version = lunch("first", dec!(1), 1);
    let first = version.clone();
    let mut edits = vec![first.clone()];
    for order in 2..20_002 {
        let replacement = replacing(lunch("edited", dec!(2), order), &version);
        edits.push(replacement.clone());
        edits.push(reversing(&version, Some(&replacement), &[], order));
        version = replacement;
    }
    let mut newest_first = edits.clone();
    newest_first.reverse();
    let mut deleted = vec![reversing(&version, None, &[], 30_000)];
    deleted.extend(newest_first.iter().cloned());
    // `edits` holds each replacement followed by the reversal bringing it in.
    let (older, shared) = (&edits[..19_999], &edits[19_999]);
    let mut many_live: Vec<Transaction> = (0..10_000)
        .flat_map(|order| {
            let replacement = replacing(lunch("shared", dec!(3), order), shared);
            let edit = reversing(shared, Some(&replacement), &[], order);
            [replacement, edit]
        })
        .collect();
    many_live.extend([edits[20_000].clone(), shared.clone()]);
    many_live.extend(older.iter().rev().cloned());
    let deletes: Vec<Transaction> = std::iter::once(first.clone())
        .chain((0..20_000).map(|index| {
            let mut delete = reversing(&first, None, &[], 2);
            delete.narration = Some(index.to_string());
            delete
        }))
        .collect();
    let (latest, first_one) = (identifier(&version), identifier(&first));
    let one_of_many = identifier(&many_live[0]);
    for (case, records, shown, latest) in [
        ("oldest first", edits, 1, &latest),
        ("newest first", newest_first, 1, &latest),
        ("deleted, newest first", deleted, 0, &latest),
        ("deletes", deletes, 0, &first_one),
        ("many live", many_live, 1, &one_of_many),
    ] {
        let records = directives(&records);
        let started = std::time::Instant::now();
        let mut model = ReadModel::default();
        for record in &records {
            model.index_directive(record);
        }
        println!(
            "{case}: {} records in {:?}",
            records.len(),
            started.elapsed()
        );
        assert!(
            started.elapsed().as_secs() < 20,
            "{case}: {:?}",
            started.elapsed()
        );
        let finding = std::time::Instant::now();
        for _ in 0..1_000 {
            assert_eq!(model.entry_identifier(latest), first_one);
        }
        assert!(finding.elapsed().as_secs() < 3, "{case}: {finding:?}");
        assert_eq!(names(&model).len(), shown, "{case}");
        assert_eq!(every_record(&model).len(), records.len(), "{case}");
        let history = model.history(&identifier(&first)).expect("a history");
        assert_eq!(history.current.is_some(), shown == 1, "{case}");
        println!("{case}: read too after {:?}", started.elapsed());
    }
}
