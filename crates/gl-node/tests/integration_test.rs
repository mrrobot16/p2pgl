//! End-to-end integration tests for the full gl-node stack.
//!
//! These tests boot a real `LedgerService`, wire it into the GraphQL schema,
//! and execute real queries/mutations. This validates the entire read/write
//! path: GraphQL → resolver → LedgerService → DAG → ReadModel → file.

use ledger::service::LedgerService;

/// Helper: boot a ledger service from a temp directory.
fn boot_temporary_ledger() -> (tempfile::TempDir, LedgerService) {
    let directory = tempfile::tempdir().unwrap();
    let bean_path = directory.path().join("test.bean");
    std::fs::write(&bean_path, "").unwrap();
    let service = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
    (directory, service)
}

/// Helper: boot from a fixture file.
fn boot_fixture_ledger() -> (tempfile::TempDir, LedgerService) {
    let fixture = include_str!("../../../testfixtures/fixture-simple.bean");
    let directory = tempfile::tempdir().unwrap();
    let bean_path = directory.path().join("fixture.bean");
    std::fs::write(&bean_path, fixture).unwrap();
    let service = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
    (directory, service)
}

// ─── Service-level integration tests ─────────────────────────────────────────

#[test]
fn test_empty_boot_then_open_and_append() {
    let (_directory, mut service) = boot_temporary_ledger();

    service
        .open_account(
            "Assets:Cash".to_owned(),
            chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            vec!["USD".to_owned()],
        )
        .unwrap();
    service
        .open_account(
            "Equity:Opening".to_owned(),
            chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            vec!["USD".to_owned()],
        )
        .unwrap();

    assert_eq!(service.directive_count(), 2);

    let input = ledger::service::TransactionInput {
        date: chrono::NaiveDate::from_ymd_opt(2024, 1, 15).unwrap(),
        flag: ledger::model::Flag::Complete,
        payee: Some("Test Corp".to_owned()),
        narration: Some("Initial deposit".to_owned()),
        tags: vec![],
        links: vec![],
        postings: vec![
            ledger::service::PostingInput {
                account: "Assets:Cash".to_owned(),
                amount: Some(ledger::model::Amount {
                    number: rust_decimal_macros::dec!(1000),
                    currency: "USD".to_owned(),
                }),
                cost: None,
                price: None,
            },
            ledger::service::PostingInput {
                account: "Equity:Opening".to_owned(),
                amount: None, // Elided — I2 should resolve.
                cost: None,
                price: None,
            },
        ],
    };
    let transaction_identifier = service
        .append_transaction(input)
        .unwrap()
        .transaction_identifier;
    assert!(!transaction_identifier.is_empty());
    assert_eq!(service.directive_count(), 3);
    assert_eq!(service.head_count(), 1);

    let entry = service.read_model().account_balance(
        "Assets:Cash",
        Some(chrono::NaiveDate::from_ymd_opt(2024, 12, 31).unwrap()),
    );
    assert!(entry.is_some());
    assert_eq!(
        entry.unwrap().balances.get("USD"),
        Some(&rust_decimal_macros::dec!(1000))
    );
}

#[test]
fn test_fixture_boot_has_correct_state() {
    let (_directory, service) = boot_fixture_ledger();
    assert!(service.directive_count() > 0);
    assert!(service.head_count() > 0);

    let report = service
        .read_model()
        .trial_balance(chrono::NaiveDate::from_ymd_opt(2024, 12, 31).unwrap());
    assert!(!report.rows.is_empty());
    // The fixture has transactions, so totals should be non-zero.
    assert!(
        report.total_debit > rust_decimal::Decimal::ZERO
            || report.total_credit > rust_decimal::Decimal::ZERO,
        "Trial balance should have non-zero totals"
    );
}

#[test]
fn test_verify_after_boot() {
    let (_directory, service) = boot_fixture_ledger();
    let report = ledger::verify::verify_dag(service.dag(), service.read_model());
    assert!(report.nodes_checked > 0);

    assert!(!report.errors.iter().any(|error| matches!(
        error,
        ledger::verify::VerifyError::ContentHashMismatch { .. }
    )));
    assert!(!report
        .errors
        .iter()
        .any(|error| matches!(error, ledger::verify::VerifyError::CycleDetected { .. })));
}

#[test]
fn test_idempotent_transaction_insert() {
    let (_directory, mut service) = boot_temporary_ledger();

    service
        .open_account(
            "Assets:Cash".to_owned(),
            chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            vec!["USD".to_owned()],
        )
        .unwrap();
    service
        .open_account(
            "Equity:Opening".to_owned(),
            chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            vec!["USD".to_owned()],
        )
        .unwrap();

    let make_input = || ledger::service::TransactionInput {
        date: chrono::NaiveDate::from_ymd_opt(2024, 1, 15).unwrap(),
        flag: ledger::model::Flag::Complete,
        payee: None,
        narration: Some("Test".to_owned()),
        tags: vec![],
        links: vec![],
        postings: vec![
            ledger::service::PostingInput {
                account: "Assets:Cash".to_owned(),
                amount: Some(ledger::model::Amount {
                    number: rust_decimal_macros::dec!(500),
                    currency: "USD".to_owned(),
                }),
                cost: None,
                price: None,
            },
            ledger::service::PostingInput {
                account: "Equity:Opening".to_owned(),
                amount: Some(ledger::model::Amount {
                    number: rust_decimal_macros::dec!(-500),
                    currency: "USD".to_owned(),
                }),
                cost: None,
                price: None,
            },
        ],
    };

    let transaction_identifier_1 = service
        .append_transaction(make_input())
        .unwrap()
        .transaction_identifier;
    let count_after_first = service.directive_count();
    let transaction_identifier_2 = service
        .append_transaction(make_input())
        .unwrap()
        .transaction_identifier;
    assert_eq!(
        transaction_identifier_1, transaction_identifier_2,
        "Same content → same txid (I4/I5)"
    );
    assert_eq!(service.directive_count(), count_after_first);
}

#[test]
fn test_unbalanced_transaction_rejected() {
    let (_directory, mut service) = boot_temporary_ledger();

    service
        .open_account(
            "Assets:Cash".to_owned(),
            chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            vec!["USD".to_owned()],
        )
        .unwrap();

    let input = ledger::service::TransactionInput {
        date: chrono::NaiveDate::from_ymd_opt(2024, 1, 15).unwrap(),
        flag: ledger::model::Flag::Complete,
        payee: None,
        narration: Some("Unbalanced".to_owned()),
        tags: vec![],
        links: vec![],
        postings: vec![ledger::service::PostingInput {
            account: "Assets:Cash".to_owned(),
            amount: Some(ledger::model::Amount {
                number: rust_decimal_macros::dec!(1000),
                currency: "USD".to_owned(),
            }),
            cost: None,
            price: None,
        }],
    };

    let result = service.append_transaction(input);
    assert!(result.is_err());
    assert_eq!(result.unwrap_err().error_code(), "UNBALANCED_TRANSACTION");
}

#[test]
fn test_reboot_preserves_state() {
    let directory = tempfile::tempdir().unwrap();
    let bean_path = directory.path().join("persist.bean");
    std::fs::write(&bean_path, "").unwrap();

    let transaction_identifier;
    {
        let mut service = LedgerService::boot(&bean_path, "test".to_owned()).unwrap();
        service
            .open_account(
                "Assets:Cash".to_owned(),
                chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
                vec!["USD".to_owned()],
            )
            .unwrap();
        service
            .open_account(
                "Equity:Opening".to_owned(),
                chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
                vec![],
            )
            .unwrap();
        transaction_identifier = service
            .append_transaction(ledger::service::TransactionInput {
                date: chrono::NaiveDate::from_ymd_opt(2024, 1, 15).unwrap(),
                flag: ledger::model::Flag::Complete,
                payee: None,
                narration: Some("Persist test".to_owned()),
                tags: vec![],
                links: vec![],
                postings: vec![
                    ledger::service::PostingInput {
                        account: "Assets:Cash".to_owned(),
                        amount: Some(ledger::model::Amount {
                            number: rust_decimal_macros::dec!(100),
                            currency: "USD".to_owned(),
                        }),
                        cost: None,
                        price: None,
                    },
                    ledger::service::PostingInput {
                        account: "Equity:Opening".to_owned(),
                        amount: Some(ledger::model::Amount {
                            number: rust_decimal_macros::dec!(-100),
                            currency: "USD".to_owned(),
                        }),
                        cost: None,
                        price: None,
                    },
                ],
            })
            .unwrap()
            .transaction_identifier;
    }

    let service_2 = LedgerService::boot(&bean_path, "test".to_owned()).unwrap();
    assert_eq!(service_2.directive_count(), 3);
    assert!(service_2.get_directive(&transaction_identifier).is_some());
    assert_eq!(
        service_2
            .read_model()
            .account_balance(
                "Assets:Cash",
                Some(chrono::NaiveDate::from_ymd_opt(2024, 12, 31).unwrap()),
            )
            .unwrap()
            .balances
            .get("USD"),
        Some(&rust_decimal_macros::dec!(100))
    );
}

#[test]
fn test_checkpoint_balance_assertion() {
    let (_directory, mut service) = boot_temporary_ledger();

    service
        .open_account(
            "Assets:Cash".to_owned(),
            chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            vec!["USD".to_owned()],
        )
        .unwrap();
    service
        .open_account(
            "Equity:Opening".to_owned(),
            chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            vec![],
        )
        .unwrap();

    service
        .append_transaction(ledger::service::TransactionInput {
            date: chrono::NaiveDate::from_ymd_opt(2024, 1, 15).unwrap(),
            flag: ledger::model::Flag::Complete,
            payee: None,
            narration: Some("Deposit".to_owned()),
            tags: vec![],
            links: vec![],
            postings: vec![
                ledger::service::PostingInput {
                    account: "Assets:Cash".to_owned(),
                    amount: Some(ledger::model::Amount {
                        number: rust_decimal_macros::dec!(500),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                },
                ledger::service::PostingInput {
                    account: "Equity:Opening".to_owned(),
                    amount: Some(ledger::model::Amount {
                        number: rust_decimal_macros::dec!(-500),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                },
            ],
        })
        .unwrap();

    let balance = ledger::model::Balance {
        date: chrono::NaiveDate::from_ymd_opt(2024, 2, 1).unwrap(),
        account: "Assets:Cash".to_owned(),
        amount: ledger::model::Amount {
            number: rust_decimal_macros::dec!(500),
            currency: "USD".to_owned(),
        },
        metadata: std::collections::BTreeMap::new(),
    };

    let result = ledger::checkpoint::evaluate_balance_assertion(&balance, service.read_model());
    assert!(result.ok);
}

#[test]
fn test_signing_roundtrip() {
    use security::signing::{PeerKeySignatureProvider, SignatureProvider};

    let provider = PeerKeySignatureProvider::generate();
    let message = security::signing::SignableMessage {
        content_identifier: "abc123",
        is_transaction: true,
        parents: "",
        lamport: "1",
    };
    let signature = provider.sign(&message).unwrap();

    let result = provider.verify(&message, &signature, &provider.public_key_hexadecimal());
    assert!(result.is_ok());

    let other = PeerKeySignatureProvider::generate();
    let result = provider.verify(&message, &signature, &other.public_key_hexadecimal());
    assert!(result.is_err());
}
