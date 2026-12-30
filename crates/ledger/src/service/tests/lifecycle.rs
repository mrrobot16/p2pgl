//! Account lifecycle: opens, closes and their order (T29 / M-09, T98).

use super::*;

// ── T29 / M-09: deterministic account lifecycle ──────────────────────

/// T98 (M-09 remainder, decision (54)): an ingested `close` is data — never
/// refused — and it binds only this node's own writes, and only over an
/// interval that holds no transaction. A `close` before the account's
/// `open` closes nothing; one inside the interval a held transaction sits
/// in is accepted and inert there, for a peer's posting and for this
/// node's; a forward `close` with nothing after it refuses a local write,
/// until a peer's posting dated after it makes it inert too. Before T98 the
/// middle `close` was refused (`ACCOUNT_HAS_LATER_TRANSACTIONS`), so which
/// of it and the posting a replica held depended on which arrived first.
///
/// Bug-catch: judge peer data by the authoring fold again and the peer's
/// posting after the forward `close` is refused; drop the inert-`close`
/// test from the authoring rule and the local write beside a held
/// posting is refused.
#[test]
fn t98_an_ingested_close_is_data_and_binds_only_this_nodes_own_writes() {
    let (mut service, path) = setup_with_accounts();
    service.append_transaction(balanced_input()).unwrap(); // 2024-01-15
    let local = |day: (u32, u32), narration: &str| {
        let mut input = balanced_input();
        input.date = make_date(2024, day.0, day.1);
        input.narration = Some(narration.to_owned());
        input
    };

    let before_the_open = remote_close("Assets:Cash", make_date(1970, 1, 1), 9);
    assert!(
        service
            .stage_remote_directive(before_the_open)
            .unwrap()
            .is_some(),
        "a close before the open closes nothing"
    );
    service
        .append_transaction(local((1, 20), "after the inert close"))
        .expect("local writes go on");

    let inside = remote_close("Assets:Cash", make_date(2024, 1, 18), 10);
    assert!(
        service.stage_remote_directive(inside).unwrap().is_some(),
        "a close inside a held transaction's interval is data, not refused"
    );
    service
        .append_transaction(local((2, 10), "beside the held 01-20"))
        .expect("the close is inert where a transaction is held");

    let forward = remote_close("Assets:Cash", make_date(2024, 6, 1), 11);
    assert!(service.stage_remote_directive(forward).unwrap().is_some());
    let refused = service
        .append_transaction(local((6, 15), "after the forward close"))
        .unwrap_err();
    assert!(
        matches!(
            refused,
            ServiceError::Validation(ValidationError::AccountClosed { .. })
        ),
        "a close with nothing held after it binds this node's own write: {refused}"
    );

    let mut peer = remote_transaction("a peer's posting after the close", false);
    peer.date = make_date(2024, 6, 20);
    peer.metadata
        .insert("openledger-lamport".to_owned(), "12".to_owned());
    assert!(
        service
            .stage_remote_directive(Directive::Transaction(peer))
            .unwrap()
            .is_some(),
        "no close refuses a peer's transaction"
    );
    service
        .append_transaction(local((6, 25), "after the peer's posting"))
        .expect("a held posting makes the forward close inert too");
    std::fs::remove_file(path).ok();
}

/// M-09 write-DoS: one allowlisted peer's backdated `close` used to be
/// applied unconditionally (`let _ =`), shutting the account on every
/// replica and failing every later local append to it. Since T98
/// (decision (54)) the `close` is accepted as data — refusing it made the
/// replicas' verdicts depend on arrival order — and it is inert over the
/// interval the held transaction sits in, so local writes still go on.
#[test]
fn test_remote_backdated_close_is_data_and_local_writes_go_on() {
    let (mut service, path) = setup_with_accounts();
    service.append_transaction(balanced_input()).unwrap(); // 2024-01-15

    let poison = remote_close("Assets:Cash", make_date(2024, 1, 10), 9);
    let poison_identifier = LedgerService::content_identifier(&poison);
    assert!(service.stage_remote_directive(poison).unwrap().is_some());
    assert!(
        service.get_directive(&poison_identifier).is_some(),
        "a close is data"
    );

    // The consequence that mattered: local writes still work.
    let mut later = balanced_input();
    later.date = make_date(2024, 2, 1);
    later.narration = Some("after the poison close".to_owned());
    service
        .append_transaction(later)
        .expect("local append must still succeed");

    std::fs::remove_file(path).ok();
}

/// A remote close that does not predate the account's transactions is still
/// accepted — the guard is targeted, not a blanket refusal.
#[test]
fn test_remote_forward_dated_close_is_accepted() {
    let (mut service, path) = setup_with_accounts();
    service.append_transaction(balanced_input()).unwrap(); // 2024-01-15

    let close = remote_close("Assets:Cash", make_date(2024, 6, 1), 9);
    assert!(service.stage_remote_directive(close).unwrap().is_some());
    assert!(!service.accounts().is_open("Assets:Cash"));
    assert!(
        service
            .accounts()
            .is_open_at("Assets:Cash", make_date(2024, 1, 15)),
        "the close does not retroactively invalidate the earlier transaction"
    );
    std::fs::remove_file(path).ok();
}

/// T41: `latest_posting_date` is served from the read model's per-account
/// index instead of a full DAG scan. The index is only sound if EVERY path
/// that puts a transaction into the DAG also indexes it, so this walks all
/// four of them and compares the index against a brute-force scan after
/// each — which is exactly what the old implementation did.
///
/// The comparison is the point: a future insert path that forgets
/// `index_directive` would leave the close rule reading a stale date and
/// silently admit a backdated close, with no other test noticing.
#[test]
fn latest_posting_date_index_agrees_with_a_full_dag_scan_on_every_path() {
    /// The pre-T41 implementation, kept here as the oracle.
    fn scan(service: &LedgerService, account: &str) -> Option<NaiveDate> {
        let mut latest: Option<NaiveDate> = None;
        for directive in service.dag().directives() {
            if let Directive::Transaction(transaction) = directive {
                if transaction
                    .postings
                    .iter()
                    .any(|posting| posting.account == account)
                {
                    latest = Some(latest.map_or(transaction.date, |latest_date| {
                        latest_date.max(transaction.date)
                    }));
                }
            }
        }
        latest
    }
    fn assert_agrees(service: &LedgerService, stage: &str) {
        for account in ["Assets:Cash", "Equity:Opening", "Expenses:Food"] {
            assert_eq!(
                service.latest_posting_date(account),
                scan(service, account),
                "index disagrees with a full scan for {account} after {stage}"
            );
        }
    }

    // (1) Boot: `ReadModel::build` over the whole file.
    let path = test_file_path();
    std::fs::write(
        &path,
        concat!(
            "2024-01-01 open Assets:Cash USD\n\n",
            "2024-01-01 open Equity:Opening\n\n",
            "2024-01-01 open Expenses:Food USD\n\n",
            "2024-03-05 * \"Acme\" \"Booted\"\n",
            "  Assets:Cash  100 USD\n",
            "  Equity:Opening  -100 USD\n",
        ),
    )
    .unwrap();
    let mut service = LedgerService::boot(path.clone(), "test-peer".to_owned()).unwrap();
    assert_eq!(
        service.latest_posting_date("Assets:Cash"),
        scan(&service, "Assets:Cash")
    );
    assert_eq!(
        service.latest_posting_date("Assets:Cash"),
        Some(make_date(2024, 3, 5)),
        "the boot-loaded transaction must be visible to the close rule"
    );
    assert_agrees(&service, "boot");

    // (2) Local append.
    let mut later = balanced_input();
    later.date = make_date(2024, 4, 9);
    service.append_transaction(later).unwrap();
    assert_eq!(
        service.latest_posting_date("Assets:Cash"),
        Some(make_date(2024, 4, 9))
    );
    assert_agrees(&service, "a local append");

    // An EARLIER append must not move the max backwards.
    let mut earlier = balanced_input();
    earlier.date = make_date(2024, 2, 2);
    earlier.narration = Some("backdated".to_owned());
    service.append_transaction(earlier).unwrap();
    assert_eq!(
        service.latest_posting_date("Assets:Cash"),
        Some(make_date(2024, 4, 9))
    );
    assert_agrees(&service, "a backdated local append");

    // (3) Remote ingest through `stage_remote_directive`.
    let remote = Directive::Transaction(Transaction {
        date: make_date(2024, 7, 20),
        flag: Flag::Complete,
        payee: None,
        narration: Some("from a peer".to_owned()),
        tags: Vec::new(),
        links: Vec::new(),
        postings: vec![
            Posting {
                account: "Expenses:Food".to_owned(),
                amount: Some(Amount {
                    number: dec!(7),
                    currency: "USD".to_owned(),
                }),
                cost: None,
                price: None,
                metadata: BTreeMap::new(),
            },
            Posting {
                account: "Assets:Cash".to_owned(),
                amount: Some(Amount {
                    number: dec!(-7),
                    currency: "USD".to_owned(),
                }),
                cost: None,
                price: None,
                metadata: BTreeMap::new(),
            },
        ],
        metadata: remote_envelope(41),
    });
    service.insert_remote_directive(remote).unwrap();
    assert_eq!(
        service.latest_posting_date("Expenses:Food"),
        Some(make_date(2024, 7, 20))
    );
    assert_agrees(&service, "a remote ingest");

    // (4) Reconcile of a hand edit.
    let mut content = std::fs::read_to_string(&path).unwrap();
    content.push_str(
        "\n2024-09-30 * \"Acme\" \"Hand edit\"\n  Assets:Cash  5 USD\n  Equity:Opening  -5 USD\n",
    );
    std::fs::write(&path, content).unwrap();
    service.reconcile_file().unwrap();
    assert_eq!(
        service.latest_posting_date("Assets:Cash"),
        Some(make_date(2024, 9, 30))
    );
    assert_agrees(&service, "a reconcile");

    // And the whole thing survives a reboot from the canonical file.
    let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).unwrap();
    for account in ["Assets:Cash", "Equity:Opening", "Expenses:Food"] {
        assert_eq!(
            rebooted.latest_posting_date(account),
            service.latest_posting_date(account),
            "the live index and a fresh boot must agree for {account}"
        );
    }
    assert_agrees(&rebooted, "a reboot");

    std::fs::remove_file(path).ok();
}

/// The core M-09 invariant at the service level: staging the same lifecycle
/// directives in opposite orders gives the same state — and the same state
/// again after a reboot, which rebuilds it from the file alone.
#[test]
fn test_lifecycle_state_is_order_insensitive_and_survives_reboot() {
    let forward = [
        remote_open("Assets:Vault", make_date(2024, 1, 1), 1),
        remote_close("Assets:Vault", make_date(2024, 2, 1), 2),
        remote_open("Assets:Vault", make_date(2024, 3, 1), 3),
        remote_close("Assets:Vault", make_date(2024, 4, 1), 4),
    ];
    let probes = [
        make_date(2024, 1, 15),
        make_date(2024, 2, 15),
        make_date(2024, 3, 15),
        make_date(2024, 4, 15),
    ];

    let mut snapshots = Vec::new();
    let mut files = Vec::new();
    let mut paths = Vec::new();
    for reversed in [false, true] {
        let (mut service, path) = boot_empty();
        let mut order: Vec<&Directive> = forward.iter().collect();
        if reversed {
            order.reverse();
        }
        for directive in order {
            service.stage_remote_directive(directive.clone()).unwrap();
        }
        service.persist_or_reload().unwrap();

        let live: Vec<bool> = probes
            .iter()
            .map(|probe| service.accounts().is_open_at("Assets:Vault", *probe))
            .chain(std::iter::once(service.accounts().is_open("Assets:Vault")))
            .collect();

        // Reboot: the state must be a pure function of the persisted set.
        let rebooted = LedgerService::boot(path.clone(), "test-peer".to_owned()).unwrap();
        let after_reboot: Vec<bool> = probes
            .iter()
            .map(|probe| rebooted.accounts().is_open_at("Assets:Vault", *probe))
            .chain(std::iter::once(rebooted.accounts().is_open("Assets:Vault")))
            .collect();
        assert_eq!(
            live, after_reboot,
            "reboot must reproduce the live lifecycle state"
        );

        files.push(std::fs::read(&path).unwrap());
        snapshots.push(live);
        paths.push(path);
    }

    assert_eq!(
        snapshots[0], snapshots[1],
        "arrival order must not change the lifecycle state"
    );
    assert_eq!(
        files[0], files[1],
        "arrival order must not change the persisted bytes"
    );
    assert_eq!(
        snapshots[0],
        vec![true, false, true, false, false],
        "open/closed/open/closed, and closed at the end"
    );

    for path in paths {
        std::fs::remove_file(path).ok();
    }
}

/// A hand-edited file adding a backdated `close` is adopted by reconcile as
/// data, as a peer's is since T98 (decision (54)): it is inert over the
/// interval the held transaction sits in, which stays served, and local
/// writes go on.
#[test]
fn test_reconcile_adopts_a_backdated_close_as_data() {
    let (mut service, path) = setup_with_accounts();
    let held = service
        .append_transaction(balanced_input())
        .unwrap()
        .transaction_identifier; // 2024-01-15

    let mut content = std::fs::read_to_string(&path).unwrap();
    content.push_str("\n2024-01-10 close Assets:Cash\n");
    std::fs::write(&path, &content).unwrap();

    let result = service.reconcile_file().unwrap();
    assert_eq!(result.new_directives, 1);
    assert_eq!(result.rejected, 0, "the backdated close is data");
    assert!(service.contains_directive(&held));
    let mut later = balanced_input();
    later.date = make_date(2024, 2, 1);
    later.narration = Some("after the hand close".to_owned());
    service
        .append_transaction(later)
        .expect("the close is inert beside the held transaction");

    std::fs::remove_file(path).ok();
}

#[test]
fn test_remote_insert_rejects_missing_parent() {
    let (mut service, path) = setup_with_accounts();
    service.append_transaction(balanced_input()).unwrap();

    let mut metadata = BTreeMap::new();
    metadata.insert("openledger-author".to_owned(), "peer-remote".to_owned());
    metadata.insert("openledger-lamport".to_owned(), "9".to_owned());
    metadata.insert(
        "openledger-parents".to_owned(),
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    );
    let remote = Directive::Transaction(Transaction {
        date: make_date(2024, 1, 16),
        flag: Flag::Complete,
        payee: None,
        narration: Some("orphan child".to_owned()),
        tags: vec![],
        links: vec![],
        postings: vec![
            Posting {
                account: "Assets:Cash".to_owned(),
                amount: Some(Amount {
                    number: dec!(10),
                    currency: "USD".to_owned(),
                }),
                cost: None,
                price: None,
                metadata: BTreeMap::new(),
            },
            Posting {
                account: "Equity:Opening".to_owned(),
                amount: Some(Amount {
                    number: dec!(-10),
                    currency: "USD".to_owned(),
                }),
                cost: None,
                price: None,
                metadata: BTreeMap::new(),
            },
        ],
        metadata,
    });

    let missing = service.missing_parent_identifiers(&remote);
    assert_eq!(missing.len(), 1);
    let error = service.insert_remote_directive(remote).unwrap_err();
    assert_eq!(error.error_code(), "MISSING_PARENT");
    std::fs::remove_file(path).ok();
}

#[test]
fn test_remote_insert_rejects_oversized_narration() {
    let (mut service, path) = setup_with_accounts();
    let mut metadata = BTreeMap::new();
    metadata.insert("openledger-author".to_owned(), "peer-remote".to_owned());
    metadata.insert("openledger-lamport".to_owned(), "1".to_owned());
    metadata.insert("openledger-parents".to_owned(), String::new());
    let remote = Directive::Transaction(Transaction {
        date: make_date(2024, 1, 16),
        flag: Flag::Complete,
        payee: None,
        narration: Some("x".repeat(MAXIMUM_NARRATION_LENGTH + 1)),
        tags: vec![],
        links: vec![],
        postings: vec![
            Posting {
                account: "Assets:Cash".to_owned(),
                amount: Some(Amount {
                    number: dec!(10),
                    currency: "USD".to_owned(),
                }),
                cost: None,
                price: None,
                metadata: BTreeMap::new(),
            },
            Posting {
                account: "Equity:Opening".to_owned(),
                amount: Some(Amount {
                    number: dec!(-10),
                    currency: "USD".to_owned(),
                }),
                cost: None,
                price: None,
                metadata: BTreeMap::new(),
            },
        ],
        metadata,
    });
    let error = service.insert_remote_directive(remote).unwrap_err();
    assert_eq!(error.error_code(), "RESOURCE_LIMIT_EXCEEDED");
    std::fs::remove_file(path).ok();
}

/// 006 (`docs/build-log/006-list-accounts`): the chart of accounts lists
/// only what the node serves. A signed `open` edited by hand fails its
/// signature at boot and is quarantined; the list leaves its account out,
/// at that boot and at the next one, after the compaction a starting node
/// runs, while the untouched accounts stay.
///
/// Bug-catch: keep the old account state when the quarantine rebuilds the
/// DAG (`rebuild_dag` without its `self.accounts = accounts`) and the
/// quarantined `Expenses:Food` is listed.
#[test]
fn a_quarantined_open_is_not_in_the_chart_of_accounts() {
    let (mut service, path) = setup_with_signed_accounts();
    service.compact().unwrap();
    drop(service);
    let content = std::fs::read_to_string(&path).unwrap();
    let edited = content.replacen(
        "2024-01-01 open Expenses:Food",
        "2024-01-03 open Expenses:Food",
        1,
    );
    assert_ne!(content, edited, "premise: the open line was found");
    std::fs::write(&path, edited).unwrap();

    for boot in ["first boot", "after a restart"] {
        let mut service = t85_boot(&path);
        assert_eq!(service.quarantined_count(), 1, "{boot}: the edited open");
        let names: Vec<String> = service
            .accounts()
            .summaries()
            .into_iter()
            .map(|summary| summary.name)
            .collect();
        assert_eq!(names, vec!["Assets:Cash", "Equity:Opening"], "{boot}");
        service.compact().unwrap();
        drop(service);
    }
    remove_ledger_and_journal(&path);
}

// ── 011 unit 3c: an account opened earlier ───────────────────────────

/// A transaction on `date` from `Assets:Cash` to `Income:Late`, which the
/// tests open on 2024-06-01 (USD only).
fn late_income(date: NaiveDate) -> TransactionInput {
    TransactionInput {
        date,
        flag: Flag::Complete,
        payee: Some("Client".to_owned()),
        narration: Some("Before the account".to_owned()),
        tags: vec![],
        links: vec![],
        postings: vec![
            posting_input("Assets:Cash", dec!(100), "USD"),
            posting_input("Income:Late", dec!(-100), "USD"),
        ],
    }
}

/// `openAccountEarlier` (011 unit 3c): history older than an account is
/// refused until a second `open`, dated earlier, admits it; that `open`
/// repeats the first's currencies, survives a restart from the file without
/// being quarantined, and a peer that receives it admits the same history.
///
/// Bug-catch: WU-R184 (the second `open` refused as already open), WU-R185
/// (the currencies not repeated, so the earlier `open` admits any currency
/// from its date on).
#[test]
fn an_earlier_open_admits_history_older_than_the_account() {
    let (mut service, path) = setup_with_accounts();
    service
        .open_account(
            "Income:Late".to_owned(),
            make_date(2024, 6, 1),
            vec!["USD".to_owned()],
        )
        .unwrap();
    let history = make_date(2024, 3, 1);
    assert!(matches!(
        service.append_transaction(late_income(history)),
        Err(ServiceError::Validation(
            ValidationError::AccountNotOpen { .. }
        ))
    ));

    let earlier = service
        .open_account_earlier_staged_by(
            "Income:Late".to_owned(),
            make_date(2024, 2, 1),
            Entered {
                by: Some("u_000000000000000a"),
                at: None,
            },
            |_, _, _| None,
        )
        .expect("an earlier open");
    service.persist_or_reload().unwrap();
    let Some(Directive::Open(open)) = service.get_directive(&earlier).cloned() else {
        panic!("an open");
    };
    assert_eq!(open.currencies, ["USD"], "the first open's currencies");
    assert_eq!(
        open.metadata.get("entered-by").map(String::as_str),
        Some("u_000000000000000a")
    );
    let summary = |service: &LedgerService| {
        service
            .accounts()
            .summaries()
            .into_iter()
            .find(|summary| summary.name == "Income:Late")
            .expect("listed")
    };
    assert_eq!(summary(&service).opened_on, make_date(2024, 2, 1));
    assert_eq!(summary(&service).currencies, ["USD"]);
    let mut euros = late_income(history);
    euros.postings = vec![
        posting_input("Assets:Foreign", dec!(100), "EUR"),
        posting_input("Income:Late", dec!(-100), "EUR"),
    ];
    service
        .open_account("Assets:Foreign".to_owned(), make_date(2024, 1, 1), vec![])
        .unwrap();
    assert!(
        matches!(
            service.append_transaction(euros),
            Err(ServiceError::Validation(
                ValidationError::AccountCurrencyMismatch { .. }
            ))
        ),
        "no currency the first open refused"
    );
    let booked = service
        .append_transaction(late_income(history))
        .expect("history before the first open is admitted")
        .transaction_identifier;
    let count = service.directive_count();
    drop(service);

    let service = LedgerService::boot(path.clone(), "test-peer".to_owned()).expect("reboot");
    assert_eq!(service.directive_count(), count, "nothing quarantined");
    assert_eq!(summary(&service).opened_on, make_date(2024, 2, 1));
    assert!(service.accounts().is_open_at("Income:Late", history));

    let (mut peer, peer_path) = boot_empty();
    let lamport = |identifier: &String| {
        let metadata = match service.get_directive(identifier) {
            Some(Directive::Open(open)) => &open.metadata,
            Some(Directive::Transaction(transaction)) => &transaction.metadata,
            other => panic!("an open or a transaction, not {other:?}"),
        };
        metadata["openledger-lamport"].parse::<u64>().unwrap()
    };
    let mut in_order: Vec<String> = service.all_directive_identifiers().into_iter().collect();
    in_order.sort_by_key(lamport);
    for identifier in in_order
        .iter()
        .filter(|identifier| **identifier != earlier && **identifier != booked)
    {
        peer.insert_remote_directive(service.get_directive(identifier).cloned().unwrap())
            .unwrap();
    }
    assert!(
        peer.accounts()
            .check_account_opened_by("Income:Late", history)
            .is_err(),
        "the peer refuses the history without the earlier open"
    );
    for identifier in [&earlier, &booked] {
        peer.insert_remote_directive(service.get_directive(identifier).cloned().unwrap())
            .expect("the peer admits the earlier open, then the history");
    }
    assert!(peer.accounts().is_open_at("Income:Late", history));
    remove_ledger_and_journal(&path);
    remove_ledger_and_journal(&peer_path);
}

/// `openAccountEarlier`'s refusals (011 unit 3c) stage nothing and leave the
/// clock where it was: an account never opened, a name that is not an
/// account's, a date on or after the first `open`, a `close` (here a peer's)
/// dated before the first `open`, and a date the file can't hold.
///
/// Bug-catch: WU-R186 (a date on or after the first `open` let through),
/// WU-R187 (a `close` before the first `open` not looked for), WU-R189 (the
/// name left unchecked, so it answers `NO_SUCH_ACCOUNT`).
#[test]
fn an_earlier_open_is_refused_unless_it_is_earlier_and_nothing_closed_before() {
    let (mut service, path) = setup_with_accounts();
    service
        .open_account(
            "Income:Late".to_owned(),
            make_date(2024, 6, 1),
            vec!["USD".to_owned()],
        )
        .unwrap();
    service
        .open_account("Income:Odd".to_owned(), make_date(2024, 6, 1), vec![])
        .unwrap();
    service
        .insert_remote_directive(remote_close("Income:Odd", make_date(2024, 3, 1), 50))
        .unwrap();
    let clock = service.lamport_clock();
    let count = service.directive_count();
    let mut refuse = |account: &str, date: NaiveDate| {
        let error = service
            .open_account_earlier_staged_by(
                account.to_owned(),
                date,
                Entered::default(),
                |_, _, _| None,
            )
            .unwrap_err();
        assert_eq!(service.lamport_clock(), clock, "{error}: the clock moved");
        assert_eq!(service.directive_count(), count, "{error}: a record staged");
        error
    };
    assert!(matches!(
        refuse("Income:Never", make_date(2024, 1, 1)),
        ServiceError::NoSuchAccount { .. }
    ));
    assert!(matches!(
        refuse("Income", make_date(2024, 1, 1)),
        ServiceError::InvalidAccountName { .. }
    ));
    for not_earlier in [make_date(2024, 6, 1), make_date(2024, 7, 1)] {
        let error = refuse("Income:Late", not_earlier);
        assert_eq!(error.error_code(), "OPEN_NOT_EARLIER", "{error}");
        assert_eq!(
            error.to_string(),
            format!("Account Income:Late is open from 2024-06-01: an earlier opening needs a date before that, not {not_earlier}")
        );
    }
    let error = refuse("Income:Odd", make_date(2024, 1, 1));
    assert_eq!(error.error_code(), "CLOSED_BEFORE_OPENED", "{error}");
    assert!(
        error
            .to_string()
            .contains("a close dated 2024-03-01, before it was opened on 2024-06-01"),
        "{error}"
    );
    assert!(matches!(
        refuse("Income:Late", NaiveDate::from_ymd_opt(0, 12, 31).unwrap()),
        ServiceError::DateOutOfRange { .. }
    ));
    remove_ledger_and_journal(&path);
}
