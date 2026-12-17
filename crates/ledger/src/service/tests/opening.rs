//! Opening many accounts in one call, with their first entries
//! (docs/build-log/011-web-ui-on-gl-node, unit 27).

use super::*;
use rust_decimal::Decimal;

const AT: &str = "2026-12-16T10:00:00Z";

fn account(name: &str, entries: Vec<TransactionInput>) -> AccountToOpen {
    AccountToOpen {
        name: name.to_owned(),
        date: make_date(2024, 1, 1),
        currencies: vec![],
        fields: Metadata::from([("ui-type".to_owned(), "bank".to_owned())]),
        entries: entries
            .into_iter()
            .map(|entry| (entry, EntryMetadata::default()))
            .collect(),
    }
}

/// `number` USD into `into`, out of `Equity:Opening-Balances`.
fn opening_balance(into: &str, number: Decimal) -> TransactionInput {
    let mut entry = balanced_input();
    entry.narration = Some("Opening balance".to_owned());
    let accounts = [into, "Equity:Opening-Balances"];
    for ((posting, account), number) in entry
        .postings
        .iter_mut()
        .zip(accounts)
        .zip([number, -number])
    {
        posting.account = account.to_owned();
        posting.amount.as_mut().expect("an amount").number = number;
    }
    entry
}

fn opened(
    service: &mut LedgerService,
    accounts: Vec<AccountToOpen>,
    stages: bool,
) -> Result<AccountsOpened, ServiceError> {
    let writer = AccountsWriter {
        entered_by: None,
        entered_at: AT,
        fits: &mut |_| Ok(()),
        sign: &|_, _, _, _| None,
    };
    let outcome = service.open_accounts_staged(accounts, writer, stages);
    service.persist_or_reload().expect("commits");
    outcome
}

fn balance(service: &LedgerService, account: &str) -> Option<Decimal> {
    let balance = service.read_model().account_balance(account, None);
    balance.and_then(|entry| entry.balances.get("USD").copied())
}

/// A chart of accounts is opened in one call with its opening balances, each
/// entry checked against the accounts the call itself opens, after a restart
/// too. An account the books have is skipped with its entries, so the same
/// call again writes nothing. With one account or entry refused nothing is
/// opened, and every refusal is said with its place. A name is opened once.
///
/// Bug-catch: WU-R309 (half a chart left by a refusal), WU-R310 (an entry
/// judged before the call's accounts are open), WU-R311 (a skipped account's
/// entries judged), WU-R312 (a name twice in one call), WU-R313 (a
/// closed account opened again), WU-R314 (what doesn't fit staged anyway),
/// WU-R315 (asked only to judge, and written), WU-R318 (no limit on the
/// entries), WU-R319 (an entry deleted before found only when it is staged),
/// WU-R320 (an entry the books hold listed as written), WU-R321 (a refused
/// account's entries not judged), WU-R322 (every entry that names a refused
/// account refused too).
///
/// Not tested: a failure while staging, which the checks before it leave no
/// way to cause; and the signature verdict, which they ask about first.
#[test]
fn a_chart_of_accounts_is_opened_whole_or_not_at_all() {
    let (mut service, path) = boot_empty();
    service
        .open_account("Assets:Old".to_owned(), make_date(2024, 1, 1), vec![])
        .expect("opened");
    service
        .close_account("Assets:Old".to_owned(), make_date(2024, 6, 30))
        .expect("closed");
    let held = service.dag().length();
    // The closed account's balance is dated after its close: entered, it
    // would be refused. It is neither judged nor written.
    let mut after_the_close = opening_balance("Assets:Old", dec!(7));
    after_the_close.date = make_date(2024, 7, 15);
    let chart = || {
        vec![
            account(
                "Assets:Bank",
                vec![opening_balance("Assets:Bank", dec!(100))],
            ),
            account("Assets:Old", vec![after_the_close.clone()]),
            account("Equity:Opening-Balances", vec![]),
            account("Expenses:Rent", vec![]),
        ]
    };

    // Refused: an entry on an account nobody opens, a bad name, a name twice.
    let mut wrong = chart();
    wrong[0].entries.push((
        opening_balance("Assets:Nowhere", dec!(5)),
        EntryMetadata::default(),
    ));
    wrong.push(account("not an account", vec![]));
    wrong.push(account("Expenses:Rent", vec![]));
    let refused = opened(&mut service, wrong, true).expect("judged");
    let said: Vec<_> = refused
        .refused
        .iter()
        .map(|refusal| (refusal.place, refusal.entry, refusal.error.error_code()))
        .collect();
    assert_eq!(
        said,
        [
            (Some(0), Some(1), "ACCOUNT_NOT_OPEN"),
            (Some(4), None, "INVALID_ACCOUNT_NAME"),
            (Some(5), None, "INVALID_INPUT"),
        ]
    );
    assert!(refused.opened.is_empty() && refused.written.is_empty());
    assert_eq!(service.dag().length(), held);
    assert!(!service.accounts().is_open("Assets:Bank"));

    // Asked only to judge: nothing is written though nothing is refused.
    let judged = opened(&mut service, chart(), false).expect("judged");
    assert!(judged.refused.is_empty() && judged.written.is_empty());
    assert_eq!(service.dag().length(), held);
    // What doesn't fit is refused with no place.
    let full = AccountsWriter {
        entered_by: None,
        entered_at: AT,
        fits: &mut |_| {
            Err(ServiceError::ResourceLimitExceeded {
                message: "no room".to_owned(),
            })
        },
        sign: &|_, _, _, _| None,
    };
    let refused = service
        .open_accounts_staged(chart(), full, true)
        .expect("judged");
    assert_eq!(refused.refused.len(), 1);
    assert_eq!((refused.refused[0].place, refused.opened.len()), (None, 0));
    assert_eq!(service.dag().length(), held);

    let made = opened(&mut service, chart(), true).expect("opened");
    assert!(made.refused.is_empty(), "{made:?}");
    assert_eq!(made.opened, [0, 2, 3]);
    assert_eq!(made.skipped, [(1, true)]);
    assert_eq!((made.written.len(), made.entries.len()), (4, 1));
    let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    for service in [&service, &rebooted] {
        assert_eq!(balance(service, "Assets:Bank"), Some(dec!(100)));
        assert_eq!(balance(service, "Assets:Old"), None);
        assert!(service.accounts().is_open("Expenses:Rent"));
        assert!(!service.accounts().is_open("Assets:Old"));
        assert_eq!(service.dag().length(), held + 4);
    }

    // The same chart again: every account skipped, no balance written twice.
    let again = opened(&mut service, chart(), true).expect("judged");
    assert!(again.opened.is_empty() && again.written.is_empty() && again.refused.is_empty());
    assert_eq!(
        again.skipped,
        [(0, false), (1, true), (2, false), (3, false)]
    );
    assert_eq!(balance(&service, "Assets:Bank"), Some(dec!(100)));

    // An entry the books hold already is not written again; one that was
    // deleted since is refused, and nothing is opened.
    let second = vec![account(
        "Assets:Second",
        vec![opening_balance("Assets:Bank", dec!(100))],
    )];
    let made = opened(&mut service, second, true).expect("opened");
    assert_eq!(
        (made.opened.len(), made.entries.len(), made.written.len()),
        (1, 0, 1)
    );
    assert_eq!(balance(&service, "Assets:Bank"), Some(dec!(100)));
    let entry = service.read_model().journal(None, None, None, 10, 0);
    let entry = entry[0].transaction_identifier.clone();
    let writer = ChangeWriter {
        entered_by: None,
        corrected_at: AT,
        fits: &mut |_| Ok(()),
        sign: &|_, _, _| None,
        batch: None,
        undoes: None,
    };
    let deletion = Deletion {
        identifier: &entry,
        excluded_from_inbox: false,
    };
    let deleted = service.delete_transactions_staged(&[deletion], writer);
    deleted[0].as_ref().expect("deleted");
    service.persist_or_reload().expect("commits");
    let third = vec![account(
        "Assets:Third",
        vec![opening_balance("Assets:Bank", dec!(100))],
    )];
    let refused = opened(&mut service, third, true).expect("judged");
    let said: Vec<_> = refused
        .refused
        .iter()
        .map(|refusal| (refusal.place, refusal.entry, refusal.error.error_code()))
        .collect();
    assert_eq!(said, [(Some(0), Some(0), "ENTRY_DELETED")]);
    assert!(!service.accounts().is_open("Assets:Third"));

    // An account refused for its currency: one refusal, and the entries
    // that use it are judged as if it would open.
    let mut equity = account("Equity:Fresh", vec![]);
    equity.currencies = vec!["usd".to_owned()];
    let mut balance_of_it = opening_balance("Assets:Fourth", dec!(5));
    balance_of_it.postings[1].account = "Equity:Fresh".to_owned();
    let mut nowhere = opening_balance("Assets:Nowhere", dec!(1));
    nowhere.postings[1].account = "Equity:Fresh".to_owned();
    equity.entries = vec![(nowhere, EntryMetadata::default())];
    let fourth = vec![account("Assets:Fourth", vec![balance_of_it]), equity];
    let refused = opened(&mut service, fourth, true).expect("judged");
    let said: Vec<_> = refused
        .refused
        .iter()
        .map(|refusal| (refusal.place, refusal.entry, refusal.error.error_code()))
        .collect();
    assert_eq!(
        said,
        [
            (Some(1), None, "INVALID_CURRENCY"),
            (Some(1), Some(0), "ACCOUNT_NOT_OPEN"),
        ]
    );
    assert!(!service.accounts().is_open("Assets:Fourth"));

    let mut crowded = account("Assets:Crowded", vec![]);
    let one = (
        opening_balance("Assets:Crowded", dec!(1)),
        EntryMetadata::default(),
    );
    crowded.entries = vec![one; MAXIMUM_ACCOUNTS_OPENED + 1];
    let too_many = opened(&mut service, vec![crowded], true);
    assert!(
        matches!(too_many, Err(ServiceError::InvalidInput { .. })),
        "{too_many:?}"
    );
    let many =
        (0..=MAXIMUM_ACCOUNTS_OPENED).map(|index| account(&format!("Assets:A{index}"), vec![]));
    let too_many = opened(&mut service, many.collect(), true);
    assert!(
        matches!(too_many, Err(ServiceError::InvalidInput { .. })),
        "{too_many:?}"
    );
    remove_ledger_and_journal(&path);
}
