use async_graphql::InputObject;

use super::scalars::{DateScalar, DecimalScalar};
use super::types::MetadataEntryInput;

/// Input for a monetary amount.
#[derive(InputObject, Debug, Clone)]
pub struct AmountInput {
    pub number: DecimalScalar,
    pub currency: String,
}

/// Input for a single posting line.
///
/// Exactly one posting per transaction may omit `amount` (I2 — elided posting).
#[derive(InputObject, Debug, Clone)]
pub struct PostingInput {
    pub account: String,
    pub amount: Option<AmountInput>,
    pub cost: Option<AmountInput>,
    pub price: Option<AmountInput>,
    /// The line's own metadata, by the rule an entry's follows (011 unit 4).
    #[graphql(default)]
    pub metadata: Vec<MetadataEntryInput>,
}

/// Input for creating a new journal entry (FR-1).
#[derive(InputObject, Debug, Clone)]
pub struct TransactionInput {
    pub date: DateScalar,
    /// `"*"` (complete) or `"!"` (incomplete). Defaults to `"*"`.
    #[graphql(default_with = "String::from(\"*\")")]
    pub flag: String,
    pub payee: Option<String>,
    pub narration: Option<String>,
    #[graphql(default)]
    pub tags: Vec<String>,
    #[graphql(default)]
    pub links: Vec<String>,
    /// At least 2 postings; exactly one may omit `amount` (I2).
    pub postings: Vec<PostingInput>,
    /// The entry's own metadata (011 unit 4): `ui-` keys, as on `openAccount`
    /// (at most 100 characters, each once; a value of at most 1,000
    /// characters, not empty, no control character). Part of the entry's
    /// content, so of its txid.
    #[graphql(default)]
    pub metadata: Vec<MetadataEntryInput>,
}

/// A report period, both days included (011 unit 12).
#[derive(InputObject, Debug, Clone)]
pub struct PeriodInput {
    pub from: DateScalar,
    pub to: DateScalar,
}
