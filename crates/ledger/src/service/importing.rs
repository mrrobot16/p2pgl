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
/// writes, on it and on its lines, and each link of a bank
/// ([`crate::corrections::is_bank_link`]: a feed's or a statement's); how
/// many links that was.
///
/// With its link the entry would be a bank's entry in books whose bank
/// inbox never had its transaction: it couldn't be voided, and where no
/// bank maps its account neither deleted, nor the batch that entered it
/// undone. Without it the entry is a plain one, on every server.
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
        .retain(|link| !crate::corrections::is_bank_link(link));
    links - transaction.links.len()
}

/// The entry `input` and its own metadata describe, as the node writes an
/// entry, for an import's part (017 unit 3); or why it can't be kept: it
/// must read back as itself, which an entry with a name that is no account,
/// or a currency that is none, doesn't. Its tags and links are kept in the
/// order the node writes them, sorted; and a payee with no narration has an
/// empty one, as the node writes and reads that.
pub fn entry_as_text(input: TransactionInput, own: EntryMetadata) -> Result<String, ServiceError> {
    let mut entry = LedgerService::own_transaction(input, own, Entered::default())?;
    entry.tags.sort();
    entry.links.sort();
    if entry.payee.is_some() && entry.narration.is_none() {
        entry.narration = Some(String::new());
    }
    let directive = Directive::Transaction(entry);
    let written = crate::serialize::economic_canonical_serialize(&directive);
    let unreadable = |why: String| ServiceError::InvalidInput {
        message: format!("this entry can't be written as an entry: {why}"),
    };
    match crate::parse::parse_file(&written) {
        Ok(read) if read == [directive] => Ok(written),
        Ok(_) => Err(unreadable("it reads back as another".to_owned())),
        Err(errors) => {
            let first = errors.first();
            Err(unreadable(first.map_or_else(
                || "it can't be read back".to_owned(),
                |error| error.message.clone(),
            )))
        }
    }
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
