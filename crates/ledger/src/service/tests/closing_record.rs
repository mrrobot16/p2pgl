//! The closing date (`docs/build-log/023-closed-periods`): own writes are
//! held to it, what a peer or the file brings is not.

use super::*;

/// 023 unit 1: one server closes its books through January 31; another,
/// still open, wrote an entry of January 15 and opened its accounts then.
/// The closed server refuses its own entry and account of January, and
/// takes the other server's, as every server must keep the same books.
/// Restarted, it still has that entry and the closing date, and still
/// refuses its own.
///
/// Bug-catch: CP-R21 (the closing date held to what a peer sends).
#[test]
fn a_peers_entry_in_a_closed_period_is_taken() {
    let (mut open_books, open_path) = boot_empty();
    let opened: Vec<String> = ["Assets:Cash", "Equity:Opening", "Expenses:Food"]
        .into_iter()
        .map(|account| {
            open_books
                .open_account(
                    account.to_owned(),
                    make_date(2024, 1, 1),
                    vec!["USD".to_owned()],
                )
                .expect("opened")
        })
        .collect();
    let entry = open_books
        .append_transaction(balanced_input())
        .expect("entered")
        .transaction_identifier;
    let sent = |identifier: &str| open_books.get_directive(identifier).expect("held").clone();

    let (mut closed_books, closed_path) = boot_empty();
    for identifier in &opened {
        let taken = closed_books.insert_remote_directive(sent(identifier));
        assert!(matches!(taken, Ok(Some(_))), "{taken:?}");
    }
    closed_books
        .record_closing_date_staged(
            make_date(2024, 2, 1),
            Some(make_date(2024, 1, 31)),
            Metadata::from([(
                crate::access_record::ACCESS_RECORD_NONCE.to_owned(),
                "0123456789abcdef0123456789abcdef".to_owned(),
            )]),
            |_, _, _| None,
        )
        .expect("closed");
    closed_books.persist_or_reload().expect("durable");
    assert_eq!(
        closed_books.read_model().closing_date(),
        Some(make_date(2024, 1, 31))
    );

    let refused = |books: &mut LedgerService| {
        let own = books.append_transaction(balanced_input());
        assert!(
            matches!(own, Err(ServiceError::PeriodClosed { .. })),
            "{own:?}"
        );
        let own = books.open_account("Assets:Till".to_owned(), make_date(2024, 1, 20), vec![]);
        assert!(
            matches!(own, Err(ServiceError::PeriodClosed { .. })),
            "{own:?}"
        );
    };
    refused(&mut closed_books);
    let taken = closed_books.insert_remote_directive(sent(&entry));
    assert_eq!(taken.expect("taken"), Some(entry.clone()));

    let mut rebooted =
        LedgerService::boot(closed_path.clone(), "test-peer".to_owned()).expect("reboot");
    assert!(rebooted.get_directive(&entry).is_some());
    assert_eq!(
        rebooted.read_model().closing_date(),
        Some(make_date(2024, 1, 31))
    );
    refused(&mut rebooted);

    std::fs::remove_file(open_path).ok();
    std::fs::remove_file(closed_path).ok();
}

/// 023 unit 3: of a move of the closing date and a change made in the same
/// second, the records' clocks say which came first. One server enters an
/// entry and opens an account, each dated in January, then closes January,
/// all in one second. Another, apart, writes more first, then an entry and
/// an open of January in that second. Together, the first lists the
/// other's two, as written after its close, and not its own.
///
/// Bug-catch: CP-R46 (a first version judged without its clock), CP-R47 (an
/// `open` judged without its clock).
#[test]
fn of_a_move_and_a_change_in_one_second_the_clocks_say_which_came_first() {
    const AT: &str = "2026-12-30T10:00:00Z";
    let entered = || Entered {
        by: None,
        at: Some(AT),
    };
    let dated = |date: NaiveDate, narration: &str| TransactionInput {
        date,
        narration: Some(narration.to_owned()),
        ..balanced_input()
    };
    let (mut closing, closing_path) = boot_empty();
    let (mut apart, apart_path) = boot_empty();
    for account in ["Assets:Cash", "Equity:Opening"] {
        let opened = apart
            .open_account(account.to_owned(), make_date(2024, 1, 1), vec![])
            .expect("opened");
        let sent = apart.get_directive(&opened).expect("held").clone();
        let taken = closing.insert_remote_directive(sent);
        assert!(matches!(taken, Ok(Some(_))), "{taken:?}");
    }

    // The closing server: its own entry and open of January, then the close.
    closing
        .append_transaction_staged_with(
            dated(make_date(2024, 1, 15), "Own"),
            EntryMetadata::default(),
            entered(),
            |_, _, _| None,
        )
        .expect("entered");
    closing
        .open_account_staged_by(
            "Assets:Petty".to_owned(),
            make_date(2024, 1, 5),
            vec![],
            Metadata::new(),
            entered(),
            |_, _, _| None,
        )
        .expect("opened");
    closing.persist_or_reload().expect("durable");
    closing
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
    closing.persist_or_reload().expect("durable");

    // Apart: ten entries of March first, then one of January and an open.
    for index in 0..10 {
        apart
            .append_transaction(dated(make_date(2024, 3, 1), &format!("March {index}")))
            .expect("entered");
    }
    apart
        .append_transaction_staged_with(
            dated(make_date(2024, 1, 20), "Apart"),
            EntryMetadata::default(),
            entered(),
            |_, _, _| None,
        )
        .expect("entered");
    apart
        .open_account_staged_by(
            "Assets:Till".to_owned(),
            make_date(2024, 1, 10),
            vec![],
            Metadata::new(),
            entered(),
            |_, _, _| None,
        )
        .expect("opened");
    apart.persist_or_reload().expect("durable");
    // Sent parents first: by their clocks.
    let mut sent: Vec<Directive> = apart
        .dag()
        .identifiers()
        .filter_map(|identifier| apart.get_directive(identifier).cloned())
        .collect();
    sent.sort_by_key(Directive::lamport_clock);
    for directive in sent {
        closing.insert_remote_directive(directive).expect("taken");
    }

    let found = crate::closed_period::exceptions(closing.read_model(), closing.dag());
    let listed: Vec<_> = found
        .iter()
        .map(|change| (change.kind, change.date, change.account))
        .collect();
    use crate::closed_period::ExceptionKind::{AccountOpened, Added};
    assert_eq!(
        listed,
        vec![
            (AccountOpened, make_date(2024, 1, 10), Some("Assets:Till")),
            (Added, make_date(2024, 1, 20), None),
        ],
        "{found:?}"
    );
    std::fs::remove_file(closing_path).ok();
    std::fs::remove_file(apart_path).ok();
}
