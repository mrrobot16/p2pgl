//! Which section of the statement of cash flows each balance sheet account
//! belongs to (`docs/build-log/011-web-ui-on-gl-node`, unit 12b).
//!
//! The first rule that knows the account decides: its `ui-cash-flow` key, then
//! QuickBooks' rule for the `ui-type` the UI writes, then the kind of the bank
//! account it is mapped to on this node, then its root. A value no rule knows
//! is passed over to the next, so a typo can't hide an account.

use std::collections::{BTreeMap, HashMap};

use ledger::model::Metadata;
use ledger::read_model::CashFlowGroup;

/// An account's own choice of section: `cash`, `operating`, `investing` or
/// `financing`, set with `updateAccount`.
pub const CASH_FLOW_KEY: &str = "ui-cash-flow";

/// The QuickBooks account type the UI writes on an account (`bank`,
/// `fixed-asset`, …).
pub const ACCOUNT_TYPE_KEY: &str = "ui-type";

/// Sorts this ledger's accounts, from their metadata and this node's bank
/// mappings.
pub struct CashFlowGroups {
    metadata: BTreeMap<String, Metadata>,
    /// Ledger account → the Plaid kind of the bank account mapped to it.
    bank_kinds: HashMap<String, String>,
}

impl CashFlowGroups {
    pub fn new(metadata: BTreeMap<String, Metadata>, bank_kinds: HashMap<String, String>) -> Self {
        Self {
            metadata,
            bank_kinds,
        }
    }

    /// The section of `account`, an Assets, Liabilities or Equity account.
    pub fn group_of(&self, account: &str) -> CashFlowGroup {
        let metadata = self.metadata.get(account);
        let value = |key: &str| metadata.and_then(|metadata| metadata.get(key));
        value(CASH_FLOW_KEY)
            .and_then(|chosen| by_name(chosen))
            .or_else(|| value(ACCOUNT_TYPE_KEY).and_then(|kind| by_account_type(kind)))
            .or_else(|| {
                self.bank_kinds
                    .get(account)
                    .and_then(|kind| by_bank_kind(kind))
            })
            .unwrap_or_else(|| by_root(account))
    }
}

/// Each ledger account and the Plaid kind of the bank accounts mapped to it,
/// from `(ledger account, kind)` pairs. A ledger account two bank accounts of
/// different kinds are mapped to (a checking and a card on one account) is
/// left out, so its root decides, not whichever bank came last.
pub fn bank_kinds(mappings: impl IntoIterator<Item = (String, String)>) -> HashMap<String, String> {
    let mut kinds: HashMap<String, Option<String>> = HashMap::new();
    for (account, kind) in mappings {
        kinds
            .entry(account)
            .and_modify(|known| {
                if known.as_deref() != Some(kind.as_str()) {
                    *known = None;
                }
            })
            .or_insert(Some(kind));
    }
    kinds
        .into_iter()
        .filter_map(|(account, kind)| Some((account, kind?)))
        .collect()
}

/// `ui-cash-flow`'s values.
fn by_name(chosen: &str) -> Option<CashFlowGroup> {
    match chosen {
        "cash" => Some(CashFlowGroup::Cash),
        "operating" => Some(CashFlowGroup::Operating),
        "investing" => Some(CashFlowGroup::Investing),
        "financing" => Some(CashFlowGroup::Financing),
        _ => None,
    }
}

/// QuickBooks' rule for its balance sheet account types.
fn by_account_type(kind: &str) -> Option<CashFlowGroup> {
    match kind {
        "bank" => Some(CashFlowGroup::Cash),
        "accounts-receivable"
        | "other-current-asset"
        | "credit-card"
        | "accounts-payable"
        | "other-current-liability" => Some(CashFlowGroup::Operating),
        "fixed-asset" | "other-asset" => Some(CashFlowGroup::Investing),
        "long-term-liability" | "equity" => Some(CashFlowGroup::Financing),
        _ => None,
    }
}

/// A mapped bank account's Plaid kind.
fn by_bank_kind(kind: &str) -> Option<CashFlowGroup> {
    match kind {
        "depository" => Some(CashFlowGroup::Cash),
        "credit" => Some(CashFlowGroup::Operating),
        "loan" => Some(CashFlowGroup::Financing),
        "investment" | "brokerage" => Some(CashFlowGroup::Investing),
        _ => None,
    }
}

/// The last rule: Equity is financing, Assets and Liabilities operating.
fn by_root(account: &str) -> CashFlowGroup {
    if account.split(':').next() == Some("Equity") {
        CashFlowGroup::Financing
    } else {
        CashFlowGroup::Operating
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups(accounts: &[(&str, &[(&str, &str)])], banks: &[(&str, &str)]) -> CashFlowGroups {
        CashFlowGroups::new(
            accounts
                .iter()
                .map(|(account, keys)| {
                    (
                        (*account).to_owned(),
                        keys.iter()
                            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                            .collect(),
                    )
                })
                .collect(),
            banks
                .iter()
                .map(|(account, kind)| ((*account).to_owned(), (*kind).to_owned()))
                .collect(),
        )
    }

    /// 011 unit 12b: each rule in its order. `ui-cash-flow` before `ui-type`,
    /// `ui-type` before the bank mapping, the mapping before the root; and a
    /// value a rule doesn't know is passed over to the next.
    ///
    /// Bug-catch: WU-R207 (`ui-type` before `ui-cash-flow`, so an account's
    /// own choice is ignored), WU-R208 (the bank mapping not read).
    #[test]
    fn the_first_rule_that_knows_an_account_sorts_it() {
        let groups = groups(
            &[
                (
                    "Assets:Savings",
                    &[("ui-type", "other-current-asset"), ("ui-cash-flow", "cash")],
                ),
                ("Assets:Gear", &[("ui-type", "fixed-asset")]),
                ("Assets:Petty", &[("ui-type", "bank")]),
                ("Liabilities:Loan", &[("ui-type", "long-term-liability")]),
                ("Liabilities:Card", &[("ui-type", "credit-card")]),
                ("Equity:Owner", &[("ui-type", "equity")]),
                ("Assets:Mapped", &[("ui-type", "fixed-asset")]),
                (
                    "Assets:Typo",
                    &[("ui-cash-flow", "cahs"), ("ui-type", "bank")],
                ),
                ("Assets:Strange", &[("ui-type", "income")]),
            ],
            &[
                ("Assets:Mapped", "depository"),
                ("Assets:Checking", "depository"),
                ("Liabilities:Visa", "credit"),
                ("Liabilities:Mortgage", "loan"),
                ("Assets:Brokerage", "investment"),
                ("Assets:Legacy", "brokerage"),
                ("Assets:Other", "other"),
            ],
        );
        let cases = [
            ("Assets:Savings", CashFlowGroup::Cash),
            ("Assets:Gear", CashFlowGroup::Investing),
            ("Assets:Petty", CashFlowGroup::Cash),
            ("Liabilities:Loan", CashFlowGroup::Financing),
            ("Liabilities:Card", CashFlowGroup::Operating),
            ("Equity:Owner", CashFlowGroup::Financing),
            ("Assets:Mapped", CashFlowGroup::Investing),
            ("Assets:Typo", CashFlowGroup::Cash),
            ("Assets:Strange", CashFlowGroup::Operating),
            ("Assets:Checking", CashFlowGroup::Cash),
            ("Liabilities:Visa", CashFlowGroup::Operating),
            ("Liabilities:Mortgage", CashFlowGroup::Financing),
            ("Assets:Brokerage", CashFlowGroup::Investing),
            ("Assets:Legacy", CashFlowGroup::Investing),
            ("Assets:Other", CashFlowGroup::Operating),
            ("Assets:Unknown", CashFlowGroup::Operating),
            ("Liabilities:Unknown", CashFlowGroup::Operating),
            ("Equity:Unknown", CashFlowGroup::Financing),
        ];
        for (account, expected) in cases {
            assert_eq!(groups.group_of(account), expected, "{account}");
        }
    }

    /// 011 unit 12b's review: a ledger account mapped from bank accounts of
    /// one kind keeps it; one mapped from two kinds is left out, whatever
    /// order the banks come in, so its root decides.
    ///
    /// Bug-catch: WU-R211 (the last bank's kind kept).
    #[test]
    fn a_ledger_account_two_kinds_are_mapped_to_is_left_out() {
        let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|(account, kind)| ((*account).to_owned(), (*kind).to_owned()))
                .collect()
        };
        for order in [
            [("Assets:Mixed", "depository"), ("Assets:Mixed", "credit")],
            [("Assets:Mixed", "credit"), ("Assets:Mixed", "depository")],
        ] {
            let mut mappings = pairs(&order);
            mappings.extend(pairs(&[
                ("Assets:Checking", "depository"),
                ("Assets:Checking", "depository"),
            ]));
            let kinds = bank_kinds(mappings);
            assert_eq!(kinds.get("Assets:Mixed"), None, "{order:?}");
            assert_eq!(
                kinds.get("Assets:Checking").map(String::as_str),
                Some("depository")
            );
        }
    }
}
