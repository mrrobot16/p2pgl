//! What a file's directives are to the calls that write them
//! (`docs/build-log/017-imports`, unit 2).

use super::*;
use crate::model::Open;

/// `transaction` as an entry to enter: its fields, and the keys of the entry
/// and of each line that the node doesn't write. A file's own `entered-by`
/// and envelope are dropped: whoever approves the import enters it. An
/// entry with a correction's key is not one to enter at all
/// ([`correction_key_of`]).
pub fn entry_to_enter(transaction: Transaction) -> (TransactionInput, EntryMetadata) {
    let own = |metadata: Metadata| -> Metadata {
        let kept = metadata.into_iter();
        kept.filter(|(key, _)| !crate::access_record::is_node_key(key))
            .collect()
    };
    let mut lines = Vec::with_capacity(transaction.postings.len());
    let mut postings = Vec::with_capacity(transaction.postings.len());
    for posting in transaction.postings {
        lines.push(own(posting.metadata));
        postings.push(PostingInput {
            account: posting.account,
            amount: posting.amount,
            cost: posting.cost,
            price: posting.price,
        });
    }
    let input = TransactionInput {
        date: transaction.date,
        flag: transaction.flag,
        payee: transaction.payee,
        narration: transaction.narration,
        tags: transaction.tags,
        links: transaction.links,
        postings,
    };
    let own = EntryMetadata {
        entry: own(transaction.metadata),
        postings: lines,
    };
    (input, own)
}

/// The key `transaction` has that only a node writes on a correction's
/// records ([`crate::corrections::NODE_KEYS`]), if it has one: it is from a
/// node's own file, where an entry's old versions and reversals are entries
/// too, and entering those as plain entries would count them twice.
pub fn correction_key_of(transaction: &Transaction) -> Option<&'static str> {
    let keys = crate::corrections::NODE_KEYS.iter();
    keys.copied()
        .find(|key| transaction.metadata.contains_key(*key))
}

/// Take off `transaction` what an import doesn't bring: the keys only a node
/// writes, on it and on its lines, and each link of a bank feed
/// ([`crate::corrections::BANK_LINK_PREFIX`]); how many links that was.
///
/// With its link the entry would be a bank-feed entry in books whose bank
/// inbox never had its transaction: where no bank maps its account it could
/// be neither deleted nor voided, nor the batch that entered it undone.
/// Without it the entry is a plain one, on every server.
pub fn keep_what_an_import_brings(transaction: &mut Transaction) -> usize {
    let own = |metadata: &mut Metadata| {
        metadata.retain(|key, _| !crate::access_record::is_node_key(key));
    };
    own(&mut transaction.metadata);
    for posting in &mut transaction.postings {
        own(&mut posting.metadata);
    }
    let links = transaction.links.len();
    transaction
        .links
        .retain(|link| !link.starts_with(crate::corrections::BANK_LINK_PREFIX));
    links - transaction.links.len()
}

/// `open` as an account to open, with the keys the node doesn't write.
pub fn account_to_open(open: Open) -> AccountToOpen {
    let fields = open.metadata.into_iter();
    AccountToOpen {
        name: open.account,
        date: open.date,
        currencies: open.currencies,
        fields: fields
            .filter(|(key, _)| !crate::access_record::is_node_key(key))
            .collect(),
        entries: Vec::new(),
    }
}
