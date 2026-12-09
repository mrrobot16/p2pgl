//! Canonical serializer for Beancount directives (§3.3.2).
//!
//! Two modes:
//! - [`economic_canonical_serialize`]: single directive, no `openledger-*` metadata — for hashing.
//! - [`full_file_serialize`]: all directives, ordered, with envelope metadata — for `.bean` persistence.

use std::fmt::Write;

use chrono::NaiveDate;

use crate::hash::compute_content_identifier;
use crate::model::*;

// ─── Public API ──────────────────────────────────────────────────────────────

/// Serialize a single directive's economic canonical form (§3.3.2).
///
/// Omits every `openledger-*` metadata key. Includes a trailing `\n` after
/// the last line. Does **not** include the inter-directive blank line.
pub fn economic_canonical_serialize(directive: &Directive) -> String {
    let mut output = String::new();
    serialize_directive(&mut output, directive, false);
    output
}

/// Serialize the full ledger file in canonical order (§3.3.2).
///
/// Includes all metadata (envelope keys included), one blank line between
/// directives, and a final `\n`.
pub fn full_file_serialize(directives: &[Directive], leading_comments: &[String]) -> String {
    if directives.is_empty() && leading_comments.is_empty() {
        return String::new();
    }

    let mut output = String::new();

    // Leading comments (preserved at beginning of file).
    for comment in leading_comments {
        writeln!(output, "; {comment}").unwrap();
    }

    // Sort by (date, type priority, stable sort key, content id) — see
    // [`canonical_order`]. The last component is M-24's; the first three are
    // §3.3.2 unchanged.
    let sorted_indices = canonical_order(directives);

    // Emit directives with blank lines between.
    for (index, &directive_index) in sorted_indices.iter().enumerate() {
        if index > 0 || !leading_comments.is_empty() {
            output.push('\n'); // blank line separator
        }
        serialize_directive(&mut output, &directives[directive_index], true);
    }

    output
}

/// The books as a clean Beancount file (011 unit 8a): what an accountant or
/// Beancount's `bean-check` reads, from `directives`: the served set, as the
/// books are now ([`crate::service::LedgerService::current_directives`]).
///
/// It opens with two `option`s for Beancount's tools (011, the UI's item 24):
///
/// - **`title`:** `title`, the company's label or its ledger's name, with no
///   control character in it: the node refuses them in both.
/// - **`operating_currency`,** a line per currency, most used first, then by
///   name: those of the postings on `Income` and `Expenses` accounts, but
///   for a holding at cost; with none, those the open accounts allow, by how
///   many do; with none of those either, no line. Fava shows its reports in
///   these.
///
/// Then the directives, in the canonical order, without envelope metadata
/// (`openledger-*` keys), and with what Beancount refuses or the books don't
/// need taken out:
///
/// - **One `open` per account,** at its earliest `open`'s date, with the
///   union of every `open`'s currencies (none, meaning any, if one allows
///   any) and `account_metadata[account]` as its metadata: the account's
///   current keys, folded from its `open`s and `updateAccount`'s records.
/// - **At most one `close`,** the account's last lifecycle event when that is
///   a `close` dated after every `open` and nothing uses the account after
///   it (a posting, a `note`, a `pad`, a `balance`). Beancount has no
///   reopening, and a `close` the ledger holds postings after is inert
///   (decision 54). Of several on that date, the first in canonical order.
/// - **One `commodity` per currency,** the first in canonical order (the
///   earliest).
/// - **Left out:** access records (not books), account-metadata records
///   (folded in above), `document` directives (they name files the
///   download doesn't carry), and a correction's keys (014: they name
///   entries that aren't in it).
pub fn clean_file_serialize(
    directives: &[&Directive],
    account_metadata: &std::collections::BTreeMap<String, Metadata>,
    title: &str,
) -> String {
    let lifecycles = Lifecycles::of(directives);
    let mut opened: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut kept: Vec<Directive> = Vec::with_capacity(directives.len());
    for directive in directives {
        match directive {
            Directive::Open(open) => {
                if !opened.insert(open.account.as_str()) {
                    continue;
                }
                let lifecycle = &lifecycles.by_account[open.account.as_str()];
                kept.push(Directive::Open(Open {
                    date: lifecycle.first_open,
                    account: open.account.clone(),
                    // Sorted: the union follows the order the directives came in,
                    // which replicas need not share.
                    currencies: {
                        let mut currencies = lifecycle.currencies.clone().unwrap_or_default();
                        currencies.sort();
                        currencies
                    },
                    metadata: account_metadata
                        .get(&open.account)
                        .cloned()
                        .unwrap_or_default(),
                }));
            }
            Directive::Close(close) => {
                let Some(lifecycle) = lifecycles.by_account.get(close.account.as_str()) else {
                    continue;
                };
                // Every `close` on the kept date: the one written is the first in
                // the canonical order, below, the same on every replica.
                if lifecycle.kept_close() == Some(close.date) {
                    kept.push(Directive::Close(Close {
                        date: close.date,
                        account: close.account.clone(),
                        metadata: close.metadata.clone(),
                    }));
                }
            }
            Directive::Event(event)
                if event.event_type == crate::access_record::ACCESS_EVENT_TYPE
                    || event.event_type == crate::account_record::ACCOUNT_EVENT_TYPE => {}
            Directive::Document(_) => {}
            Directive::Transaction(transaction) => {
                let mut transaction = transaction.clone();
                transaction
                    .metadata
                    .retain(|key, _| !crate::corrections::NODE_KEYS.contains(&key.as_str()));
                kept.push(Directive::Transaction(transaction));
            }
            other => kept.push((*other).clone()),
        }
    }
    // One `close` an account and one `commodity` a currency (`bean-check`
    // refuses a second of either): the first in the canonical order, by date
    // then content id, so every replica writes the same file.
    let mut closed: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut declared: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut output = options(title, &kept, &lifecycles);
    for directive_index in canonical_order(&kept) {
        let directive = &kept[directive_index];
        let first = match directive {
            Directive::Close(close) => closed.insert(close.account.as_str()),
            Directive::Commodity(commodity) => declared.insert(commodity.currency.as_str()),
            _ => true,
        };
        if !first {
            continue;
        }
        output.push('\n');
        serialize_directive(&mut output, directive, false);
    }
    output
}

/// The clean file's `option` lines (011, the UI's item 24).
fn options(title: &str, kept: &[Directive], lifecycles: &Lifecycles<'_>) -> String {
    let mut output = format!("option \"title\" {}\n", quote_string(title));
    let mut used: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for directive in kept {
        let Directive::Transaction(transaction) = directive else {
            continue;
        };
        for posting in &transaction.postings {
            let root = posting.account.split(':').next().unwrap_or_default();
            let Some(amount) = &posting.amount else {
                continue;
            };
            if matches!(root, "Income" | "Expenses") && posting.cost.is_none() {
                *used.entry(amount.currency.as_str()).or_default() += 1;
            }
        }
    }
    if used.is_empty() {
        for directive in kept {
            let Directive::Open(open) = directive else {
                continue;
            };
            let lifecycle = &lifecycles.by_account[open.account.as_str()];
            if lifecycle.kept_close().is_none() {
                for currency in &open.currencies {
                    *used.entry(currency.as_str()).or_default() += 1;
                }
            }
        }
    }
    let mut currencies: Vec<(&str, usize)> = used.into_iter().collect();
    currencies.sort_by_key(|(currency, count)| (std::cmp::Reverse(*count), *currency));
    for (currency, _) in currencies {
        output.push_str(&format!(
            "option \"operating_currency\" {}\n",
            quote_string(currency)
        ));
    }
    output
}

/// Each account's `open`s, `close`s and postings, as the clean file needs
/// them (011 unit 8a).
struct Lifecycles<'a> {
    by_account: std::collections::HashMap<&'a str, Lifecycle>,
}

struct Lifecycle {
    first_open: NaiveDate,
    last_open: NaiveDate,
    /// The union of every `open`'s currencies; `None` once one allows any.
    currencies: Option<Vec<String>>,
    last_close: Option<NaiveDate>,
    /// The last date the account is used: a posting, a `note`, a `pad` (either
    /// side) or a `balance`. `bean-check` refuses any of them after a `close`.
    last_use: Option<NaiveDate>,
}

impl Lifecycle {
    /// The date of the one `close` the clean file keeps, if any.
    fn kept_close(&self) -> Option<NaiveDate> {
        self.last_close.filter(|close| {
            *close > self.last_open && self.last_use.is_none_or(|used| used <= *close)
        })
    }
}

impl<'a> Lifecycles<'a> {
    fn of(directives: &[&'a Directive]) -> Self {
        let mut by_account: std::collections::HashMap<&'a str, Lifecycle> =
            std::collections::HashMap::new();
        for directive in directives {
            if let Directive::Open(open) = directive {
                let lifecycle =
                    by_account
                        .entry(open.account.as_str())
                        .or_insert_with(|| Lifecycle {
                            first_open: open.date,
                            last_open: open.date,
                            currencies: Some(Vec::new()),
                            last_close: None,
                            last_use: None,
                        });
                lifecycle.first_open = lifecycle.first_open.min(open.date);
                lifecycle.last_open = lifecycle.last_open.max(open.date);
                if open.currencies.is_empty() {
                    lifecycle.currencies = None;
                } else if let Some(currencies) = &mut lifecycle.currencies {
                    for currency in &open.currencies {
                        if !currencies.contains(currency) {
                            currencies.push(currency.clone());
                        }
                    }
                }
            }
        }
        for directive in directives {
            match directive {
                Directive::Close(close) => {
                    if let Some(lifecycle) = by_account.get_mut(close.account.as_str()) {
                        lifecycle.last_close = lifecycle.last_close.max(Some(close.date));
                    }
                }
                Directive::Transaction(transaction) => {
                    for posting in &transaction.postings {
                        used(&mut by_account, &posting.account, transaction.date);
                    }
                }
                Directive::Note(note) => used(&mut by_account, &note.account, note.date),
                Directive::Balance(balance) => {
                    used(&mut by_account, &balance.account, balance.date)
                }
                Directive::Pad(pad) => {
                    used(&mut by_account, &pad.account, pad.date);
                    used(&mut by_account, &pad.source_account, pad.date);
                }
                _ => {}
            }
        }
        Self { by_account }
    }
}

/// Note that `account` is used on `date`, if it has an `open`.
fn used(
    by_account: &mut std::collections::HashMap<&str, Lifecycle>,
    account: &str,
    date: NaiveDate,
) {
    if let Some(lifecycle) = by_account.get_mut(account) {
        lifecycle.last_use = lifecycle.last_use.max(Some(date));
    }
}

// ─── Canonical order (§3.3.2 + M-24) ─────────────────────────────────────────

/// One directive decorated with its §3.3.2 sort position.
///
/// Built once per directive rather than once per comparison (the pre-M-24
/// comparator formatted two [`stable_sort_key`] strings on every compare).
struct OrderKey {
    date: NaiveDate,
    priority: u8,
    stable_key: String,
    /// Index into the caller's slice — carried, never compared.
    index: usize,
}

impl OrderKey {
    /// The §3.3.2 part of the key. Two directives agreeing here are a TIE, and
    /// a tie is the only thing M-24's discriminator is allowed to touch.
    fn primary(&self) -> (NaiveDate, u8, &str) {
        (self.date, self.priority, self.stable_key.as_str())
    }
}

/// The canonical order of `directives`, as indices into the slice.
///
/// The key is §3.3.2's ordering with one component appended (M-24):
///
/// ```text
/// (date, type priority, stable sort key, content id)
/// ```
///
/// and it is TOTAL by construction — which is the whole point. This mirrors
/// [`crate::accounts::LifecycleKey`], whose final component is the content id
/// for exactly the same reason (M-09).
///
/// ## Why the fourth component exists
///
/// [`stable_sort_key`] is not injective: for a transaction it is
/// `narration|payee`, which omits the postings, the amounts and the
/// currencies; for an `open` it is the account, which omits the currency list.
/// Two coffees bought from the same shop on the same day tie, and so do two
/// same-date `open Assets:Cash` with different currency lists — ORDINARY data,
/// no attacker. `sort_by` is a STABLE sort, so a tie fell through to the input
/// order, and on the persist path the input is `LedgerDag::insertion_order`,
/// i.e. ARRIVAL order. Two replicas holding the same directive set but having
/// received it in different orders therefore wrote different `.bean` bytes,
/// violating I7/C4 — the invariant `ct9_two_nodes_converge_after_partition`
/// states as *"After convergence, .bean files must be byte-identical"* — and
/// they did so permanently, because a reboot re-derives insertion order from
/// the file's own order, so each node re-persists its own divergence forever.
///
/// ## Why the content id, and nothing else
///
/// It is a pure function of the directive's economic body, so every replica
/// computes the same one for the same directive, and it is already the DAG's
/// notion of identity. The alternatives are all replica-local and must never
/// enter the key: arrival order and file position are accidents of transport,
/// and the envelope Lamport (which [`crate::accounts::LifecycleKey`] can
/// afford, because it orders one account's events) may differ per replica for
/// one content id under M-10.
///
/// ## Why the primary ordering is untouched
///
/// §3.3.2's (date, type priority, stable key) ordering is read well beyond this
/// function — boot's canonical order, `reconcile_content`'s sort, T44's journal
/// — so this appends a final discriminator to EXACT ties; it does not re-sort
/// the ledger. `test_m24_tie_free_file_is_byte_identical_to_the_pre_fix_serializer`
/// pins that with a golden captured from the pre-fix serializer.
///
/// ## Cost
///
/// The content id is a SHA-256 over a second serialization of the directive, so
/// it is computed for the members of a tie run and for nobody else: a tie-free
/// file pays nothing new, and it pays less than before, since decorating costs
/// n key strings where the old comparator cost 2 per comparison.
fn canonical_order(directives: &[Directive]) -> Vec<usize> {
    let mut order: Vec<OrderKey> = directives
        .iter()
        .enumerate()
        .map(|(index, directive)| OrderKey {
            date: directive.date(),
            priority: directive.type_priority(),
            stable_key: stable_sort_key(directive),
            index,
        })
        .collect();
    order.sort_by(|first, second| first.primary().cmp(&second.primary()));

    // Break the exact ties, and only those. Equal primaries are adjacent after
    // the sort above, so each run is one tie.
    let mut start = 0;
    while start < order.len() {
        let mut end = start + 1;
        while end < order.len() && order[end].primary() == order[start].primary() {
            end += 1;
        }
        if end - start > 1 {
            order[start..end].sort_by_cached_key(|key| tie_break_key(&directives[key.index]));
        }
        start = end;
    }

    order.into_iter().map(|key| key.index).collect()
}

/// The discriminator that makes the canonical order total (M-24).
///
/// The content id comes first: it is the envelope-independent half, so replicas
/// that disagree about an envelope (M-10) still agree about the order. The
/// emitted bytes come second so the key is total over what this function
/// actually decides — OUTPUT BYTES — even for a caller holding two entries with
/// one content id and different envelopes. The production path cannot build
/// that slice (`compaction_directives`' quarantine arm drops any entry whose id
/// the DAG already holds), but [`full_file_serialize`] is public, and a
/// totality that rests on a caller's invariant is precisely what M-24 was.
fn tie_break_key(directive: &Directive) -> (String, String) {
    let mut emitted = String::new();
    serialize_directive(&mut emitted, directive, true);
    (compute_content_identifier(directive), emitted)
}

// ─── Stable sort key (§3.3.2) ────────────────────────────────────────────────

fn stable_sort_key(directive: &Directive) -> String {
    match directive {
        Directive::Transaction(transaction) => {
            let narration = transaction.narration.as_deref().unwrap_or("");
            let payee = transaction.payee.as_deref().unwrap_or("");
            format!("{narration}|{payee}")
        }
        Directive::Open(open) => open.account.clone(),
        Directive::Close(close) => close.account.clone(),
        Directive::Balance(balance) => {
            format!(
                "{}|{} {}",
                balance.account, balance.amount.number, balance.amount.currency
            )
        }
        Directive::Pad(pad) => format!("{}|{}", pad.account, pad.source_account),
        Directive::Commodity(commodity) => commodity.currency.clone(),
        Directive::Price(price) => {
            format!(
                "{}|{} {}",
                price.currency, price.amount.number, price.amount.currency
            )
        }
        Directive::Note(note) => format!("{}|{}", note.account, note.comment),
        Directive::Document(document) => format!("{}|{}", document.account, document.path),
        Directive::Event(event) => format!("{}|{}", event.event_type, event.description),
    }
}

// ─── Directive dispatch ──────────────────────────────────────────────────────

fn serialize_directive(output: &mut String, directive: &Directive, include_envelope: bool) {
    match directive {
        Directive::Transaction(transaction) => {
            serialize_transaction(output, transaction, include_envelope)
        }
        Directive::Open(open) => serialize_open(output, open, include_envelope),
        Directive::Close(close) => serialize_close(output, close, include_envelope),
        Directive::Commodity(commodity) => serialize_commodity(output, commodity, include_envelope),
        Directive::Pad(pad) => serialize_pad(output, pad, include_envelope),
        Directive::Balance(balance) => serialize_balance(output, balance, include_envelope),
        Directive::Note(note) => serialize_note(output, note, include_envelope),
        Directive::Document(document) => serialize_document(output, document, include_envelope),
        Directive::Event(event) => serialize_event(output, event, include_envelope),
        Directive::Price(price) => serialize_price(output, price, include_envelope),
    }
}

// ─── Transaction ─────────────────────────────────────────────────────────────

fn serialize_transaction(output: &mut String, transaction: &Transaction, include_envelope: bool) {
    // Header: DATE FLAG ["payee"] ["narration"] [#tags] [^links]
    write!(
        output,
        "{} {}",
        transaction.date.format("%Y-%m-%d"),
        transaction.flag.as_char()
    )
    .unwrap();

    match (&transaction.payee, &transaction.narration) {
        (Some(payee), Some(narration)) => {
            write!(
                output,
                " {} {}",
                quote_string(payee),
                quote_string(narration)
            )
            .unwrap();
        }
        (None, Some(narration)) => {
            write!(output, " {}", quote_string(narration)).unwrap();
        }
        (Some(payee), None) => {
            // Payee without narration: emit an explicit empty narration slot so
            // this does not collide with a narration-only transaction carrying
            // the same string (L5). `"payee" ""` re-parses to payee + empty
            // narration, which serializes back to the same bytes (hash-stable);
            // the two are the same transaction, so that is correct.
            write!(output, " {} {}", quote_string(payee), quote_string("")).unwrap();
        }
        (None, None) => {}
    }

    // Tags sorted lexicographically (§3.3.2).
    let mut sorted_tags = transaction.tags.clone();
    sorted_tags.sort();
    for tag in &sorted_tags {
        write!(output, " #{tag}").unwrap();
    }

    // Links sorted lexicographically (§3.3.2).
    let mut sorted_links = transaction.links.clone();
    sorted_links.sort();
    for link in &sorted_links {
        write!(output, " ^{link}").unwrap();
    }

    output.push('\n');

    // Transaction-level metadata (2-space indent, sorted by key).
    serialize_metadata(output, &transaction.metadata, include_envelope, "  ");

    // Postings.
    for posting in &transaction.postings {
        serialize_posting(output, posting, include_envelope);
    }
}

// ─── Posting ─────────────────────────────────────────────────────────────────

fn serialize_posting(output: &mut String, posting: &Posting, include_envelope: bool) {
    let account_prefix = format!("  {}", posting.account);
    output.push_str(&account_prefix);

    if let Some(ref amount) = posting.amount {
        // Column 52 alignment: number starts at column 52 (1-based).
        // gap = spaces needed so that (prefix_len + gap) = 51,
        // putting the first digit/sign at position 52.
        let gap = if account_prefix.len() >= 51 {
            2 // minimum gap for very long account names
        } else {
            51 - account_prefix.len()
        };
        for _ in 0..gap {
            output.push(' ');
        }

        // Amount: NUMBER CURRENCY
        write!(output, "{} {}", amount.number, amount.currency).unwrap();

        // Optional cost: {NUMBER CURRENCY[, DATE]}
        if let Some(ref cost) = posting.cost {
            output.push_str(" {");
            if let Some(ref cost_amount) = cost.amount {
                write!(output, "{} {}", cost_amount.number, cost_amount.currency).unwrap();
                if let Some(ref date) = cost.date {
                    write!(output, ", {}", date.format("%Y-%m-%d")).unwrap();
                }
            }
            output.push('}');
        }

        // Optional price: @ or @@
        if let Some(ref price) = posting.price {
            match price {
                PriceSpecification::Unit(amount) => {
                    write!(output, " @ {} {}", amount.number, amount.currency).unwrap();
                }
                PriceSpecification::Total(amount) => {
                    write!(output, " @@ {} {}", amount.number, amount.currency).unwrap();
                }
            }
        }
    }
    // Elided posting: account name only, no amount.

    output.push('\n');

    // Posting-level metadata (4-space indent for subordination).
    serialize_metadata(output, &posting.metadata, include_envelope, "    ");
}

// ─── Non-transaction directives ──────────────────────────────────────────────

fn serialize_open(output: &mut String, open: &Open, include_envelope: bool) {
    write!(
        output,
        "{} open {}",
        open.date.format("%Y-%m-%d"),
        open.account
    )
    .unwrap();
    if !open.currencies.is_empty() {
        write!(output, " {}", open.currencies.join(", ")).unwrap();
    }
    output.push('\n');
    serialize_metadata(output, &open.metadata, include_envelope, "  ");
}

fn serialize_close(output: &mut String, close: &Close, include_envelope: bool) {
    writeln!(
        output,
        "{} close {}",
        close.date.format("%Y-%m-%d"),
        close.account
    )
    .unwrap();
    serialize_metadata(output, &close.metadata, include_envelope, "  ");
}

fn serialize_commodity(output: &mut String, commodity: &Commodity, include_envelope: bool) {
    writeln!(
        output,
        "{} commodity {}",
        commodity.date.format("%Y-%m-%d"),
        commodity.currency
    )
    .unwrap();
    serialize_metadata(output, &commodity.metadata, include_envelope, "  ");
}

fn serialize_pad(output: &mut String, pad: &Pad, include_envelope: bool) {
    writeln!(
        output,
        "{} pad {} {}",
        pad.date.format("%Y-%m-%d"),
        pad.account,
        pad.source_account
    )
    .unwrap();
    serialize_metadata(output, &pad.metadata, include_envelope, "  ");
}

fn serialize_balance(output: &mut String, balance: &Balance, include_envelope: bool) {
    writeln!(
        output,
        "{} balance {} {} {}",
        balance.date.format("%Y-%m-%d"),
        balance.account,
        balance.amount.number,
        balance.amount.currency
    )
    .unwrap();
    serialize_metadata(output, &balance.metadata, include_envelope, "  ");
}

fn serialize_note(output: &mut String, note: &Note, include_envelope: bool) {
    writeln!(
        output,
        "{} note {} {}",
        note.date.format("%Y-%m-%d"),
        note.account,
        quote_string(&note.comment)
    )
    .unwrap();
    serialize_metadata(output, &note.metadata, include_envelope, "  ");
}

fn serialize_document(output: &mut String, document: &Document, include_envelope: bool) {
    writeln!(
        output,
        "{} document {} {}",
        document.date.format("%Y-%m-%d"),
        document.account,
        quote_string(&document.path)
    )
    .unwrap();
    serialize_metadata(output, &document.metadata, include_envelope, "  ");
}

fn serialize_event(output: &mut String, event: &Event, include_envelope: bool) {
    writeln!(
        output,
        "{} event {} {}",
        event.date.format("%Y-%m-%d"),
        quote_string(&event.event_type),
        quote_string(&event.description)
    )
    .unwrap();
    serialize_metadata(output, &event.metadata, include_envelope, "  ");
}

fn serialize_price(output: &mut String, price: &Price, include_envelope: bool) {
    writeln!(
        output,
        "{} price {} {} {}",
        price.date.format("%Y-%m-%d"),
        price.currency,
        price.amount.number,
        price.amount.currency
    )
    .unwrap();
    serialize_metadata(output, &price.metadata, include_envelope, "  ");
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

/// Serialize metadata lines. BTreeMap iteration order is alphabetical by key.
fn serialize_metadata(
    output: &mut String,
    metadata: &Metadata,
    include_envelope: bool,
    indent: &str,
) {
    for (key, value) in metadata {
        if !include_envelope && key.starts_with("openledger-") {
            continue;
        }
        writeln!(output, "{indent}{key}: {}", quote_string(value)).unwrap();
    }
}

/// Double-quote a string, escaping `"` and `\` per §3.3.2.
fn quote_string(text: &str) -> String {
    let mut result = String::with_capacity(text.len() + 2);
    result.push('"');
    for character in text.chars() {
        match character {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            _ => result.push(character),
        }
    }
    result.push('"');
    result
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::compute_content_identifier;
    use crate::parse::parse_file;
    use chrono::NaiveDate;
    use rust_decimal::Decimal;
    use rust_decimal_macros::dec;
    use std::collections::BTreeMap;

    fn make_date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    // ── L-15: the two injectivity holes, demonstrated ────────────────────
    //
    // These are MECHANISM tests, not regressions: they pin that the serializer
    // still collapses both shapes, which is exactly why L-15 is closed by
    // REJECTING them at every ingress rather than by changing the emitted
    // bytes. The serialized form is the content-hash input, so a new spelling
    // for `{}`-with-a-date or for an elided-posting-with-a-cost would change
    // the id of nothing (both shapes are now unreachable) while risking the id
    // of everything. See `service::validate_posting_annotations`.

    fn elided(
        account: &str,
        cost: Option<CostSpecification>,
        price: Option<PriceSpecification>,
    ) -> Posting {
        Posting {
            account: account.to_owned(),
            amount: None,
            cost,
            price,
            metadata: BTreeMap::new(),
        }
    }

    #[test]
    fn test_l15_elided_posting_swallows_its_cost_and_price() {
        // (a) The whole `{...}`/`@` block sits inside `if let Some(amount)`, so
        // an elided posting emits its account name and nothing else — three
        // materially different postings, one line of output.
        let bare = elided("Assets:Stock", None, None);
        let with_cost = elided(
            "Assets:Stock",
            Some(CostSpecification {
                amount: Some(Amount {
                    number: dec!(150),
                    currency: "USD".to_owned(),
                }),
                date: None,
            }),
            None,
        );
        let with_price = elided(
            "Assets:Stock",
            None,
            Some(PriceSpecification::Unit(Amount {
                number: dec!(1.10),
                currency: "USD".to_owned(),
            })),
        );
        assert_ne!(bare, with_cost);
        assert_ne!(bare, with_price);

        let render = |posting: &Posting| {
            let mut output = String::new();
            serialize_posting(&mut output, posting, false);
            output
        };
        assert_eq!(render(&bare), "  Assets:Stock\n");
        assert_eq!(
            render(&bare),
            render(&with_cost),
            "distinct postings must not share a serialization"
        );
        assert_eq!(render(&bare), render(&with_price));
    }

    #[test]
    fn test_l15_empty_cost_swallows_its_date() {
        // (b) `cost.date` is written inside `if let Some(cost_amount)`, so an
        // amount-less `CostSpecification` drops its date and emits a bare `{}`.
        let dated = Posting {
            account: "Assets:Stock".to_owned(),
            amount: Some(Amount {
                number: dec!(10),
                currency: "AAPL".to_owned(),
            }),
            cost: Some(CostSpecification {
                amount: None,
                date: Some(make_date(2020, 3, 4)),
            }),
            price: None,
            metadata: BTreeMap::new(),
        };
        let undated = Posting {
            cost: Some(CostSpecification {
                amount: None,
                date: None,
            }),
            ..dated.clone()
        };
        assert_ne!(dated, undated);

        let render = |posting: &Posting| {
            let mut output = String::new();
            serialize_posting(&mut output, posting, false);
            output
        };
        assert!(render(&dated).contains(" {}"));
        assert!(
            !render(&dated).contains("2020-03-04"),
            "the date is silently dropped"
        );
        assert_eq!(render(&dated), render(&undated));
    }

    #[test]
    fn test_l15_collapsed_shapes_share_a_content_identifier() {
        // Why the holes matter: `compute_content_identifier` hashes the serialized
        // economic form, so two distinct directives get ONE id. In a G-Set DAG
        // keyed by that id the second arrival is a no-op "duplicate", and a
        // signature made over one body authenticates the other.
        let base = Transaction {
            date: make_date(2024, 1, 15),
            flag: Flag::Complete,
            payee: None,
            narration: Some("Collision".to_owned()),
            tags: vec![],
            links: vec![],
            postings: vec![
                Posting {
                    account: "Assets:Cash".to_owned(),
                    amount: Some(Amount {
                        number: dec!(100),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
                elided("Equity:Opening", None, None),
            ],
            metadata: BTreeMap::new(),
        };
        let mut annotated = base.clone();
        annotated.postings[1].cost = Some(CostSpecification {
            amount: Some(Amount {
                number: dec!(150),
                currency: "USD".to_owned(),
            }),
            date: None,
        });
        assert_ne!(base, annotated);
        assert_eq!(
            crate::hash::compute_content_identifier(&Directive::Transaction(base)),
            crate::hash::compute_content_identifier(&Directive::Transaction(annotated)),
            "two distinct transactions must not share a content id"
        );
    }

    // ── Column 52 alignment ──────────────────────────────────────────────

    #[test]
    fn test_posting_column_52_alignment() {
        let posting = Posting {
            account: "Assets:Cash".to_owned(),
            amount: Some(Amount {
                number: dec!(1000.00),
                currency: "USD".to_owned(),
            }),
            cost: None,
            price: None,
            metadata: BTreeMap::new(),
        };
        let mut output = String::new();
        serialize_posting(&mut output, &posting, false);

        // "  Assets:Cash" = 13 chars, gap = 38, number at column 52.
        let line = output.trim_end_matches('\n');
        assert_eq!(
            &line[51..58],
            "1000.00",
            "number must start at column 52 (index 51)"
        );
    }

    #[test]
    fn test_posting_long_account_minimum_gap() {
        let long_account = "Assets:VeryLongAccountNameThatExceedsFiftyCharacters:Sub";
        let posting = Posting {
            account: long_account.to_owned(),
            amount: Some(Amount {
                number: dec!(100),
                currency: "USD".to_owned(),
            }),
            cost: None,
            price: None,
            metadata: BTreeMap::new(),
        };
        let mut output = String::new();
        serialize_posting(&mut output, &posting, false);

        let line = output.trim_end_matches('\n');
        // Should have at least 2-space gap.
        let expected_prefix = format!("  {long_account}  ");
        assert!(
            line.starts_with(&expected_prefix),
            "long account must have at least 2-space gap"
        );
    }

    // ── Payee/narration injectivity (L5) ─────────────────────────────────

    fn balanced_transaction(payee: Option<&str>, narration: Option<&str>) -> Directive {
        Directive::Transaction(Transaction {
            date: make_date(2024, 1, 15),
            flag: Flag::Complete,
            payee: payee.map(str::to_owned),
            narration: narration.map(str::to_owned),
            tags: vec![],
            links: vec![],
            postings: vec![
                Posting {
                    account: "Assets:Cash".to_owned(),
                    amount: Some(Amount {
                        number: dec!(100),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
                Posting {
                    account: "Equity:Opening".to_owned(),
                    amount: Some(Amount {
                        number: dec!(-100),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
            ],
            metadata: BTreeMap::new(),
        })
    }

    #[test]
    fn test_payee_only_distinct_from_narration_only() {
        // L5 regression: a payee-only transaction must not hash-collide with a
        // narration-only transaction carrying the same string.
        use crate::hash::compute_content_identifier;
        let payee_only = balanced_transaction(Some("Acme"), None);
        let narration_only = balanced_transaction(None, Some("Acme"));
        assert_ne!(
            compute_content_identifier(&payee_only),
            compute_content_identifier(&narration_only),
            "payee-only and narration-only with the same string must have distinct txids"
        );
    }

    #[test]
    fn test_payee_only_hash_stable_across_reparse() {
        // The `"payee" ""` form round-trips: re-parsing and re-serializing must
        // produce the same content id (payee + empty narration is the same
        // transaction as payee-only).
        use crate::hash::compute_content_identifier;
        let payee_only = balanced_transaction(Some("Acme"), None);
        let identifier_before = compute_content_identifier(&payee_only);

        let body = economic_canonical_serialize(&payee_only);
        let reparsed = parse_file(&body).expect("payee-only body must re-parse");
        assert_eq!(reparsed.len(), 1);
        assert_eq!(
            compute_content_identifier(&reparsed[0]),
            identifier_before,
            "content id must be stable across a persist/reload round-trip"
        );
    }

    // ── Worked fixture (CT-3) ────────────────────────────────────────────

    #[test]
    fn test_economic_serialize_worked_fixture() {
        let transaction = Transaction {
            date: make_date(2024, 1, 15),
            flag: Flag::Complete,
            payee: Some("Acme Corp".to_owned()),
            narration: Some("Initial funding".to_owned()),
            tags: Vec::new(),
            links: Vec::new(),
            postings: vec![
                Posting {
                    account: "Assets:Cash".to_owned(),
                    amount: Some(Amount {
                        number: dec!(1000.00),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
                Posting {
                    account: "Equity:Opening-Balances".to_owned(),
                    amount: Some(Amount {
                        number: dec!(-1000.00),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
            ],
            metadata: BTreeMap::new(),
        };

        let canonical = economic_canonical_serialize(&Directive::Transaction(transaction));
        let expected = "\
2024-01-15 * \"Acme Corp\" \"Initial funding\"
  Assets:Cash                                      1000.00 USD
  Equity:Opening-Balances                          -1000.00 USD\n";

        assert_eq!(canonical, expected);
    }

    // ── Envelope exclusion ───────────────────────────────────────────────

    #[test]
    fn test_economic_serialize_excludes_envelope() {
        let mut metadata = BTreeMap::new();
        metadata.insert("openledger-author".to_owned(), "peer-1".to_owned());
        metadata.insert("openledger-lamport".to_owned(), "1".to_owned());
        metadata.insert("openledger-parents".to_owned(), "".to_owned());
        metadata.insert("category".to_owned(), "test".to_owned());

        let transaction = Transaction {
            date: make_date(2024, 1, 15),
            flag: Flag::Complete,
            payee: None,
            narration: Some("Test".to_owned()),
            tags: Vec::new(),
            links: Vec::new(),
            postings: vec![
                Posting {
                    account: "Assets:Cash".to_owned(),
                    amount: Some(Amount {
                        number: dec!(100),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
                Posting {
                    account: "Equity:Opening".to_owned(),
                    amount: Some(Amount {
                        number: dec!(-100),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
            ],
            metadata,
        };

        let economic = economic_canonical_serialize(&Directive::Transaction(transaction));
        // Should include "category" but NOT any "openledger-*" keys.
        assert!(economic.contains("category: \"test\""));
        assert!(!economic.contains("openledger-"));
    }

    #[test]
    fn test_full_serialize_includes_envelope() {
        let mut metadata = BTreeMap::new();
        metadata.insert("openledger-author".to_owned(), "peer-1".to_owned());

        let transaction = Transaction {
            date: make_date(2024, 1, 15),
            flag: Flag::Complete,
            payee: None,
            narration: Some("Test".to_owned()),
            tags: Vec::new(),
            links: Vec::new(),
            postings: vec![
                Posting {
                    account: "Assets:Cash".to_owned(),
                    amount: Some(Amount {
                        number: dec!(100),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
                Posting {
                    account: "Equity:Opening".to_owned(),
                    amount: Some(Amount {
                        number: dec!(-100),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
            ],
            metadata,
        };

        let full = full_file_serialize(&[Directive::Transaction(transaction)], &[]);
        assert!(full.contains("openledger-author: \"peer-1\""));
    }

    // ── Tags and links sorted ────────────────────────────────────────────

    #[test]
    fn test_tags_and_links_sorted() {
        let transaction = Transaction {
            date: make_date(2024, 1, 1),
            flag: Flag::Complete,
            payee: None,
            narration: Some("Test".to_owned()),
            tags: vec!["zebra".to_owned(), "apple".to_owned()],
            links: vec!["z-link".to_owned(), "a-link".to_owned()],
            postings: vec![
                Posting {
                    account: "Assets:Cash".to_owned(),
                    amount: Some(Amount {
                        number: dec!(100),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
                Posting {
                    account: "Equity:Opening".to_owned(),
                    amount: Some(Amount {
                        number: dec!(-100),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
            ],
            metadata: BTreeMap::new(),
        };

        let output = economic_canonical_serialize(&Directive::Transaction(transaction));
        let header = output.lines().next().unwrap();
        assert!(header.contains("#apple #zebra ^a-link ^z-link"));
    }

    // ── Directive ordering in full-file ──────────────────────────────────

    #[test]
    fn test_full_file_ordering() {
        let directives = vec![
            Directive::Close(Close {
                date: make_date(2024, 1, 1),
                account: "Expenses:Food".to_owned(),
                metadata: BTreeMap::new(),
            }),
            Directive::Open(Open {
                date: make_date(2024, 1, 1),
                account: "Assets:Cash".to_owned(),
                currencies: vec!["USD".to_owned()],
                metadata: BTreeMap::new(),
            }),
            Directive::Transaction(Transaction {
                date: make_date(2024, 1, 1),
                flag: Flag::Complete,
                payee: None,
                narration: Some("Test".to_owned()),
                tags: Vec::new(),
                links: Vec::new(),
                postings: vec![
                    Posting {
                        account: "Assets:Cash".to_owned(),
                        amount: Some(Amount {
                            number: dec!(100),
                            currency: "USD".to_owned(),
                        }),
                        cost: None,
                        price: None,
                        metadata: BTreeMap::new(),
                    },
                    Posting {
                        account: "Equity:Opening".to_owned(),
                        amount: Some(Amount {
                            number: dec!(-100),
                            currency: "USD".to_owned(),
                        }),
                        cost: None,
                        price: None,
                        metadata: BTreeMap::new(),
                    },
                ],
                metadata: BTreeMap::new(),
            }),
        ];

        let output = full_file_serialize(&directives, &[]);
        let lines: Vec<&str> = output.lines().collect();

        // open (priority 0) before transaction (priority 4) before close (priority 9).
        assert!(lines[0].contains("open"), "first should be open");
        let transaction_line = lines
            .iter()
            .position(|line| line.contains("* \"Test\""))
            .unwrap();
        let close_line = lines
            .iter()
            .position(|line| line.contains("close"))
            .unwrap();
        assert!(transaction_line < close_line, "txn before close");
    }

    // ── Non-transaction serialization ────────────────────────────────────

    #[test]
    fn test_serialize_open_with_currencies() {
        let open = Open {
            date: make_date(2024, 1, 1),
            account: "Assets:Cash".to_owned(),
            currencies: vec!["USD".to_owned(), "EUR".to_owned()],
            metadata: BTreeMap::new(),
        };
        let output = economic_canonical_serialize(&Directive::Open(open));
        assert_eq!(output, "2024-01-01 open Assets:Cash USD, EUR\n");
    }

    #[test]
    fn test_serialize_balance() {
        let balance = Balance {
            date: make_date(2024, 2, 1),
            account: "Assets:Cash".to_owned(),
            amount: Amount {
                number: dec!(1000.00),
                currency: "USD".to_owned(),
            },
            metadata: BTreeMap::new(),
        };
        let output = economic_canonical_serialize(&Directive::Balance(balance));
        assert_eq!(output, "2024-02-01 balance Assets:Cash 1000.00 USD\n");
    }

    #[test]
    fn test_serialize_event() {
        let event = Event {
            date: make_date(2024, 1, 1),
            event_type: "location".to_owned(),
            description: "New York".to_owned(),
            metadata: BTreeMap::new(),
        };
        let output = economic_canonical_serialize(&Directive::Event(event));
        assert_eq!(output, "2024-01-01 event \"location\" \"New York\"\n");
    }

    #[test]
    fn test_serialize_price_directive() {
        let price = Price {
            date: make_date(2024, 1, 1),
            currency: "EUR".to_owned(),
            amount: Amount {
                number: dec!(1.10),
                currency: "USD".to_owned(),
            },
            metadata: BTreeMap::new(),
        };
        let output = economic_canonical_serialize(&Directive::Price(price));
        assert_eq!(output, "2024-01-01 price EUR 1.10 USD\n");
    }

    // ── Cost and price serialization ─────────────────────────────────────

    #[test]
    fn test_serialize_posting_with_cost() {
        let posting = Posting {
            account: "Assets:Stock".to_owned(),
            amount: Some(Amount {
                number: dec!(10),
                currency: "AAPL".to_owned(),
            }),
            cost: Some(CostSpecification {
                amount: Some(Amount {
                    number: dec!(150.00),
                    currency: "USD".to_owned(),
                }),
                date: None,
            }),
            price: None,
            metadata: BTreeMap::new(),
        };
        let mut output = String::new();
        serialize_posting(&mut output, &posting, false);
        assert!(output.contains("10 AAPL {150.00 USD}"));
    }

    #[test]
    fn test_serialize_posting_with_price() {
        let posting = Posting {
            account: "Assets:Foreign".to_owned(),
            amount: Some(Amount {
                number: dec!(100.00),
                currency: "EUR".to_owned(),
            }),
            cost: None,
            price: Some(PriceSpecification::Unit(Amount {
                number: dec!(1.10),
                currency: "USD".to_owned(),
            })),
            metadata: BTreeMap::new(),
        };
        let mut output = String::new();
        serialize_posting(&mut output, &posting, false);
        assert!(output.contains("100.00 EUR @ 1.10 USD"));
    }

    #[test]
    fn test_serialize_elided_posting() {
        let posting = Posting {
            account: "Equity:Opening".to_owned(),
            amount: None,
            cost: None,
            price: None,
            metadata: BTreeMap::new(),
        };
        let mut output = String::new();
        serialize_posting(&mut output, &posting, false);
        assert_eq!(output, "  Equity:Opening\n");
    }

    // ── String escaping ──────────────────────────────────────────────────

    #[test]
    fn test_quote_string_escaping() {
        assert_eq!(quote_string("hello"), "\"hello\"");
        assert_eq!(quote_string("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(quote_string("path\\to"), "\"path\\\\to\"");
    }

    // ── Leading comments ─────────────────────────────────────────────────

    #[test]
    fn test_full_file_with_leading_comments() {
        let open = Open {
            date: make_date(2024, 1, 1),
            account: "Assets:Cash".to_owned(),
            currencies: Vec::new(),
            metadata: BTreeMap::new(),
        };
        let output = full_file_serialize(&[Directive::Open(open)], &["Header comment".to_owned()]);
        assert!(output.starts_with("; Header comment\n\n"));
        assert!(output.contains("open Assets:Cash"));
    }

    // ── Round-trip: serialize → parse → compare (CT-5) ───────────────────

    #[test]
    fn test_round_trip_serialize_parse() {
        let directives = vec![
            Directive::Open(Open {
                date: make_date(2024, 1, 1),
                account: "Assets:Cash".to_owned(),
                currencies: vec!["USD".to_owned()],
                metadata: BTreeMap::new(),
            }),
            Directive::Transaction(Transaction {
                date: make_date(2024, 1, 15),
                flag: Flag::Complete,
                payee: Some("Acme".to_owned()),
                narration: Some("Funding".to_owned()),
                tags: vec!["setup".to_owned()],
                links: vec!["ref-1".to_owned()],
                postings: vec![
                    Posting {
                        account: "Assets:Cash".to_owned(),
                        amount: Some(Amount {
                            number: dec!(1000.00),
                            currency: "USD".to_owned(),
                        }),
                        cost: None,
                        price: None,
                        metadata: BTreeMap::new(),
                    },
                    Posting {
                        account: "Equity:Opening".to_owned(),
                        amount: Some(Amount {
                            number: dec!(-1000.00),
                            currency: "USD".to_owned(),
                        }),
                        cost: None,
                        price: None,
                        metadata: BTreeMap::new(),
                    },
                ],
                metadata: BTreeMap::new(),
            }),
            Directive::Balance(Balance {
                date: make_date(2024, 2, 1),
                account: "Assets:Cash".to_owned(),
                amount: Amount {
                    number: dec!(1000.00),
                    currency: "USD".to_owned(),
                },
                metadata: BTreeMap::new(),
            }),
        ];

        let serialized = full_file_serialize(&directives, &[]);
        let reparsed = parse_file(&serialized).unwrap();

        assert_eq!(
            directives.len(),
            reparsed.len(),
            "directive count mismatch after round-trip"
        );

        for (original, parsed) in directives.iter().zip(reparsed.iter()) {
            assert_eq!(
                original, parsed,
                "directive mismatch after round-trip:\n  serialized text:\n{serialized}"
            );
        }
    }

    // ── Golden fixture round-trip (CT-6) ─────────────────────────────────

    #[test]
    fn test_golden_fixture_round_trip() {
        let fixture = include_str!("../../../testfixtures/fixture-simple.bean");
        let directives = parse_file(fixture).unwrap();
        let serialized = full_file_serialize(&directives, &[]);
        let reparsed = parse_file(&serialized).unwrap();

        assert_eq!(directives.len(), reparsed.len(), "directive count mismatch");
        for (index, (original, parsed)) in directives.iter().zip(reparsed.iter()).enumerate() {
            assert_eq!(
                original.date(),
                parsed.date(),
                "date mismatch at directive {index}"
            );
            assert_eq!(
                original.type_priority(),
                parsed.type_priority(),
                "type mismatch at directive {index}"
            );
        }
    }

    // ── Metadata sort order ──────────────────────────────────────────────

    #[test]
    fn test_metadata_sorted_alphabetically() {
        let mut metadata = BTreeMap::new();
        metadata.insert("zebra".to_owned(), "z".to_owned());
        metadata.insert("alpha".to_owned(), "a".to_owned());
        metadata.insert("middle".to_owned(), "m".to_owned());

        let open = Open {
            date: make_date(2024, 1, 1),
            account: "Assets:Cash".to_owned(),
            currencies: Vec::new(),
            metadata,
        };
        let output = economic_canonical_serialize(&Directive::Open(open));
        let lines: Vec<&str> = output.lines().collect();
        assert!(
            lines[1].contains("alpha:"),
            "alpha should be first metadata"
        );
        assert!(lines[2].contains("middle:"), "middle should be second");
        assert!(lines[3].contains("zebra:"), "zebra should be last");
    }

    // ── CT-13: Envelope idempotency ──────────────────────────────────────

    #[test]
    fn test_ct13_envelope_idempotency() {
        // Same economic body, different envelope → same economic canonical form.
        let make_transaction = |author: &str, lamport: &str| -> Transaction {
            let mut metadata = BTreeMap::new();
            metadata.insert("openledger-author".to_owned(), author.to_owned());
            metadata.insert("openledger-lamport".to_owned(), lamport.to_owned());
            Transaction {
                date: make_date(2024, 1, 15),
                flag: Flag::Complete,
                payee: Some("Acme".to_owned()),
                narration: Some("Test".to_owned()),
                tags: Vec::new(),
                links: Vec::new(),
                postings: vec![
                    Posting {
                        account: "Assets:Cash".to_owned(),
                        amount: Some(Amount {
                            number: dec!(100),
                            currency: "USD".to_owned(),
                        }),
                        cost: None,
                        price: None,
                        metadata: BTreeMap::new(),
                    },
                    Posting {
                        account: "Equity:Opening".to_owned(),
                        amount: Some(Amount {
                            number: dec!(-100),
                            currency: "USD".to_owned(),
                        }),
                        cost: None,
                        price: None,
                        metadata: BTreeMap::new(),
                    },
                ],
                metadata,
            }
        };

        let transaction_a = make_transaction("peer-1", "1");
        let transaction_b = make_transaction("peer-2", "42");

        let canonical_a = economic_canonical_serialize(&Directive::Transaction(transaction_a));
        let canonical_b = economic_canonical_serialize(&Directive::Transaction(transaction_b));

        assert_eq!(
            canonical_a, canonical_b,
            "envelope differences must not affect economic form"
        );
    }
    // ── M-24: the canonical order must be TOTAL ──────────────────────────
    //
    // `stable_sort_key` is `narration|payee` for a transaction and the account
    // for an `open`, so it omits the postings, the amounts and the currency
    // list — and `sort_by` is a STABLE sort, so before the fix a tie fell
    // through to the INPUT order. On the persist path the input is
    // `LedgerDag::insertion_order`, i.e. ARRIVAL order, so two replicas holding
    // the same directive set wrote different `.bean` bytes purely because the
    // directives reached them in different orders. That breaks I7/C4 — the
    // invariant `ct9_two_nodes_converge_after_partition` states as *"After
    // convergence, .bean files must be byte-identical"* — and it is permanent,
    // because a reboot re-derives insertion order from the file's own order, so
    // each node re-persists its own divergence forever.
    //
    // Both tie shapes below are ORDINARY data: no attacker, no collision
    // engineering. Each test builds the same set in both arrival orders and
    // demands one file, which is exactly what convergence asserts.

    /// Two coffees from the same shop on the same day — identical payee and
    /// narration, different amounts. The §3.3.2 key is `Coffee|Starbucks` for
    /// both.
    fn coffee(amount: Decimal) -> Directive {
        Directive::Transaction(Transaction {
            date: make_date(2024, 3, 7),
            flag: Flag::Complete,
            payee: Some("Starbucks".to_owned()),
            narration: Some("Coffee".to_owned()),
            tags: Vec::new(),
            links: Vec::new(),
            postings: vec![
                Posting {
                    account: "Expenses:Food".to_owned(),
                    amount: Some(Amount {
                        number: amount,
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
                Posting {
                    account: "Assets:Cash".to_owned(),
                    amount: Some(Amount {
                        number: -amount,
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
            ],
            metadata: BTreeMap::new(),
        })
    }

    /// A same-date `open` of one account with a given currency list.
    fn open_cash(currencies: &[&str]) -> Directive {
        Directive::Open(Open {
            date: make_date(2024, 1, 1),
            account: "Assets:Cash".to_owned(),
            currencies: currencies
                .iter()
                .map(|currency| (*currency).to_owned())
                .collect(),
            metadata: BTreeMap::new(),
        })
    }

    /// The two arrival orders of a two-directive set must produce ONE file.
    ///
    /// Asserted on the whole serialized string, not on a digest or a line
    /// count: byte-identity is the invariant, so bytes are what is compared,
    /// and a failure prints both files so the divergence is visible.
    fn assert_one_file_under_both_arrival_orders(
        first: &Directive,
        second: &Directive,
        what: &str,
    ) {
        let forward = full_file_serialize(&[first.clone(), second.clone()], &[]);
        let reverse = full_file_serialize(&[second.clone(), first.clone()], &[]);
        assert_eq!(
            forward, reverse,
            "M-24: {what} must serialize to the same bytes whatever order they \
             arrived in (I7/C4)\n── arrival order A,B ──\n{forward}\n── arrival \
             order B,A ──\n{reverse}"
        );
    }

    /// The tied pair must be emitted in CONTENT ID order, not in some other
    /// consistent order: the content id is the one discriminator every replica
    /// computes identically (arrival order, file position and the envelope
    /// Lamport are all replica-local — see M-10).
    fn assert_emitted_in_content_identifier_order(first: &Directive, second: &Directive) {
        let (low, high) = if compute_content_identifier(first) <= compute_content_identifier(second)
        {
            (first, second)
        } else {
            (second, first)
        };
        let file = full_file_serialize(&[first.clone(), second.clone()], &[]);
        // These fixtures carry no envelope metadata, so a directive's economic
        // form is byte-for-byte the block it occupies in the file.
        let position = |directive: &Directive| {
            file.find(&economic_canonical_serialize(directive))
                .expect("each directive appears in the file it was serialized from")
        };
        assert!(
            position(low) < position(high),
            "the smaller content id must be emitted first:\n{file}"
        );
    }

    #[test]
    fn test_m24_same_day_same_payee_transactions_are_order_insensitive() {
        let small = coffee(dec!(4.50));
        let large = coffee(dec!(6.25));
        assert_ne!(
            compute_content_identifier(&small),
            compute_content_identifier(&large),
            "the two coffees are distinct directives"
        );
        assert_eq!(
            stable_sort_key(&small),
            stable_sort_key(&large),
            "mechanism: the §3.3.2 key alone ties — amounts are not in it"
        );
        assert_one_file_under_both_arrival_orders(&small, &large, "two same-day coffees");
    }

    #[test]
    fn test_m24_same_date_opens_with_different_currencies_are_order_insensitive() {
        let usd = open_cash(&["USD"]);
        let eur = open_cash(&["EUR", "GBP"]);
        assert_ne!(
            compute_content_identifier(&usd),
            compute_content_identifier(&eur)
        );
        assert_eq!(
            stable_sort_key(&usd),
            stable_sort_key(&eur),
            "mechanism: the §3.3.2 key for an `open` is the account alone"
        );
        assert_one_file_under_both_arrival_orders(&usd, &eur, "two same-date opens of one account");
    }

    #[test]
    fn test_m24_tie_break_is_the_content_identifier() {
        assert_emitted_in_content_identifier_order(&coffee(dec!(4.50)), &coffee(dec!(6.25)));
        assert_emitted_in_content_identifier_order(
            &open_cash(&["USD"]),
            &open_cash(&["EUR", "GBP"]),
        );
    }

    #[test]
    fn test_m24_one_content_identifier_under_two_envelopes_still_has_one_order() {
        // The residual the emitted bytes close. Envelope metadata is outside
        // the content id — that is L-17's premise — so two entries can share an
        // id and still produce different bytes. `compaction_directives` cannot
        // build that slice (its quarantine arm drops any entry whose id the DAG
        // already holds), but `full_file_serialize` is public, and a totality
        // that rests on a caller's invariant is precisely what M-24 was.
        let stamped = |author: &str| -> Directive {
            let mut metadata = BTreeMap::new();
            metadata.insert("openledger-author".to_owned(), author.to_owned());
            Directive::Open(Open {
                date: make_date(2024, 1, 1),
                account: "Assets:Cash".to_owned(),
                currencies: vec!["USD".to_owned()],
                metadata,
            })
        };
        let peer_1 = stamped("peer-1");
        let peer_2 = stamped("peer-2");
        assert_eq!(
            compute_content_identifier(&peer_1),
            compute_content_identifier(&peer_2),
            "the envelope is outside the content id, so these tie on it too"
        );
        assert_one_file_under_both_arrival_orders(
            &peer_1,
            &peer_2,
            "one content id under two envelopes",
        );
    }

    #[test]
    fn test_m24_every_arrival_order_of_a_tied_set_yields_one_file() {
        // Ties of more than two members, and two independent tie runs in one
        // file: a discriminator that only fixed adjacent pairs would still
        // diverge here. Every permutation is an arrival order a replica can
        // legitimately see.
        let directives = vec![
            coffee(dec!(4.50)),
            coffee(dec!(6.25)),
            coffee(dec!(3.00)),
            open_cash(&["USD"]),
            open_cash(&["EUR", "GBP"]),
        ];
        let reference = full_file_serialize(&directives, &[]);
        let orders = permutations(&directives);
        assert_eq!(orders.len(), 120, "5 directives have 120 arrival orders");
        for order in orders {
            let file = full_file_serialize(&order, &[]);
            assert_eq!(
                file, reference,
                "M-24: an arrival order changed the file\n── reference ──\n{reference}\n── this order ──\n{file}"
            );
        }
    }

    /// Every ordering of `items`.
    fn permutations(items: &[Directive]) -> Vec<Vec<Directive>> {
        if items.len() <= 1 {
            return vec![items.to_vec()];
        }
        let mut orders = Vec::new();
        for index in 0..items.len() {
            let mut rest = items.to_vec();
            let chosen = rest.remove(index);
            for mut tail in permutations(&rest) {
                tail.insert(0, chosen.clone());
                orders.push(tail);
            }
        }
        orders
    }

    #[test]
    fn test_m24_tie_free_file_is_byte_identical_to_the_pre_fix_serializer() {
        // THE SAFETY PROPERTY. M-24 appends a discriminator to break exact
        // ties; it must change NOTHING else. §3.3.2's (date, type priority,
        // stable key) ordering is load-bearing well beyond this file — boot's
        // canonical order, `reconcile_content`'s sort and T44's journal all
        // read the same order — so re-sorting the ledger would be a far larger
        // change than the bug.
        //
        // `GOLDEN_TIE_FREE` is the output of the PRE-FIX serializer for the
        // golden fixture, captured verbatim before the change. The fixture is
        // tie-free (asserted below, so the golden keeps meaning what it says),
        // and a tie-free set must therefore serialize to exactly these bytes.
        let fixture = include_str!("../../../testfixtures/fixture-simple.bean");
        let directives = parse_file(fixture).unwrap();

        let mut keys: Vec<(NaiveDate, u8, String)> = directives
            .iter()
            .map(|directive| {
                (
                    directive.date(),
                    directive.type_priority(),
                    stable_sort_key(directive),
                )
            })
            .collect();
        keys.sort();
        let distinct = {
            let mut deduped = keys.clone();
            deduped.dedup();
            deduped.len()
        };
        assert_eq!(
            keys.len(),
            distinct,
            "the golden fixture must be tie-free for this golden to prove anything"
        );

        assert_eq!(
            full_file_serialize(&directives, &[]),
            GOLDEN_TIE_FREE,
            "a tie-free set must serialize exactly as it did before M-24"
        );
    }

    /// The pre-M-24 serialization of `testfixtures/fixture-simple.bean`.
    const GOLDEN_TIE_FREE: &str = r#"2024-01-01 open Assets:Cash USD, EUR

2024-01-01 open Assets:Stock AAPL

2024-01-01 open Equity:Opening USD

2024-01-01 open Expenses:Food USD

2024-01-01 open Income:Salary USD

2024-01-01 commodity EUR

2024-01-01 pad Assets:Cash Equity:Opening

2024-01-15 * "Acme Corp" "Initial funding" #setup ^opening-001
  openledger-author: "local"
  openledger-lamport: "1"
  openledger-parents: ""
  Assets:Cash                                      1000.00 USD
  Equity:Opening                                   -1000.00 USD

2024-01-20 ! "Pending refund"
  openledger-author: "local"
  openledger-lamport: "2"
  openledger-parents: "dd4a9ec5ec298be6edaa02c4408c0b1cb1b25eb51426599b7eda600cfc5fa88f"
  Assets:Cash                                      25.00 USD
  Expenses:Food                                    -25.00 USD

2024-02-01 balance Assets:Cash 1025.00 USD

2024-03-01 note Assets:Cash "Reconciled with bank statement"

2024-03-01 document Assets:Cash "/statements/2024-Q1.pdf"

2024-06-01 event "location" "San Francisco"

2024-06-15 * "Buy stock"
  Assets:Stock                                     10 AAPL {150.00 USD}
  Assets:Cash                                      -1500.00 USD

2024-12-01 price EUR 1.10 USD

2024-12-31 close Expenses:Food
"#;

    // ── The clean file (011 unit 8a) ──────────────────────────────────────

    /// What `bean-check` refuses in a file like ours: a second `open` or
    /// `close` of an account; a `close` before its `open`; a posting before
    /// its account's `open`, after its `close`, or in a currency its `open`
    /// doesn't allow; a metadata key Beancount can't read or the node's
    /// envelope; a `document` (its file isn't in the download); the node's
    /// access and account-metadata records.
    fn beancount_rule_breaks(directives: &[Directive]) -> Vec<String> {
        let mut breaks = Vec::new();
        let mut opens: BTreeMap<&str, Vec<&Open>> = BTreeMap::new();
        let mut closes: BTreeMap<&str, Vec<NaiveDate>> = BTreeMap::new();
        for directive in directives {
            match directive {
                Directive::Open(open) => opens.entry(&open.account).or_default().push(open),
                Directive::Close(close) => {
                    closes.entry(&close.account).or_default().push(close.date)
                }
                Directive::Document(document) => {
                    breaks.push(format!("a document of {}", document.account))
                }
                Directive::Event(event)
                    if event.event_type.starts_with("openledger-access")
                        || event.event_type == "openledger-account" =>
                {
                    breaks.push(format!("a node record: {}", event.event_type))
                }
                _ => {}
            }
        }
        for (account, list) in &opens {
            if list.len() > 1 {
                breaks.push(format!("{account} opened {} times", list.len()));
            }
        }
        for (account, list) in &closes {
            if list.len() > 1 {
                breaks.push(format!("{account} closed {} times", list.len()));
            }
            match opens.get(account) {
                Some(open) if open[0].date <= list[0] => {}
                _ => breaks.push(format!("{account} closed before it opens")),
            }
        }
        let metadata_breaks = |metadata: &Metadata, breaks: &mut Vec<String>| {
            for key in metadata.keys() {
                let readable = key
                    .chars()
                    .next()
                    .is_some_and(|first| first.is_ascii_lowercase())
                    && key
                        .chars()
                        .all(|each| each.is_ascii_alphanumeric() || each == '-' || each == '_');
                if key.starts_with("openledger-") || !readable {
                    breaks.push(format!("metadata key {key}"));
                }
            }
        };
        for directive in directives {
            match directive {
                Directive::Open(open) => metadata_breaks(&open.metadata, &mut breaks),
                Directive::Transaction(transaction) => {
                    metadata_breaks(&transaction.metadata, &mut breaks);
                    for posting in &transaction.postings {
                        let account = posting.account.as_str();
                        let Some(open) = opens.get(account).map(|list| list[0]) else {
                            breaks.push(format!("{account} never opened"));
                            continue;
                        };
                        if transaction.date < open.date {
                            breaks.push(format!("{account} used before it opens"));
                        }
                        if closes
                            .get(account)
                            .is_some_and(|list| list.iter().any(|close| *close < transaction.date))
                        {
                            breaks.push(format!("{account} used after it closes"));
                        }
                        if let Some(amount) = &posting.amount {
                            if !open.currencies.is_empty()
                                && !open.currencies.contains(&amount.currency)
                            {
                                breaks.push(format!("{account} in {}", amount.currency));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // A `note`, `pad` or `balance` is a use of its account too, inside its
        // `open` and `close`; and a currency is declared once.
        let mut used = Vec::new();
        let mut declared: BTreeMap<&str, usize> = BTreeMap::new();
        for directive in directives {
            match directive {
                Directive::Note(note) => used.push((note.account.as_str(), note.date)),
                Directive::Balance(balance) => used.push((balance.account.as_str(), balance.date)),
                Directive::Pad(pad) => {
                    used.push((pad.account.as_str(), pad.date));
                    used.push((pad.source_account.as_str(), pad.date));
                }
                Directive::Commodity(commodity) => {
                    *declared.entry(commodity.currency.as_str()).or_default() += 1;
                }
                _ => {}
            }
        }
        for (account, date) in used {
            match opens.get(account) {
                Some(open) if open[0].date <= date => {}
                _ => breaks.push(format!("{account} used on {date} before it opens")),
            }
            if closes
                .get(account)
                .is_some_and(|list| list.iter().any(|close| *close < date))
            {
                breaks.push(format!("{account} used on {date} after it closes"));
            }
        }
        for (currency, count) in declared {
            if count > 1 {
                breaks.push(format!("{currency} declared {count} times"));
            }
        }
        breaks
    }

    /// A company's books as the node keeps them: an account opened earlier
    /// with a second currency; one closed and opened again; one closed with a
    /// posting after (an inert `close`); one closed for good; envelope keys;
    /// an access record, an account-metadata record, a document, a label.
    const KEPT_BY_THE_NODE: &str = r#"2025-01-01 open Assets:Bank USD
  openledger-author: "node-1"

2025-03-01 open Assets:Bank EUR

2024-06-01 open Assets:Bank USD

2024-06-01 open Income:Sales

2025-01-01 open Assets:Old

2025-04-01 close Assets:Old

2025-05-01 open Assets:Old

2025-01-01 open Assets:Inert

2025-02-01 close Assets:Inert

2025-01-01 open Assets:Gone

2025-06-01 close Assets:Gone

2025-01-01 event "openledger-access" "grant"
  record: "0123456789abcdef0123456789abcdef"

2025-01-02 event "openledger-account" "Assets:Bank"
  ui-type: "bank"

2025-01-01 event "openledger-label" "Acme"

2025-01-01 document Assets:Bank "documents/statement.pdf"

2024-07-01 * "Sale"
  openledger-lamport: "3"
  Assets:Bank  10 USD
  Income:Sales  -10 USD

2025-03-05 * "Sale in euros"
  Assets:Bank  5 EUR
  Income:Sales  -5 EUR

2025-03-01 * "After an inert close"
  Assets:Inert  1 USD
  Income:Sales  -1 USD

2025-06-01 * "On the day it closed"
  Assets:Gone  2 USD
  Income:Sales  -2 USD

2024-12-01 open Assets:Any

2025-01-01 open Assets:Any USD

2025-02-01 * "In pounds, to the account any currency may use"
  Assets:Any  3 GBP
  Income:Sales  -3 GBP

2025-01-01 open Assets:Noted

2025-03-01 close Assets:Noted

2025-04-01 note Assets:Noted "Still in use"

2024-06-01 open Equity:Opening

2025-02-01 pad Assets:Bank Equity:Opening

2025-02-02 balance Assets:Bank 10 USD

2025-01-01 commodity USD

2024-01-01 commodity USD

2025-01-01 price STK 10 USD

2025-01-01 open Assets:Stock

2025-03-10 * "Shares bought"
  Assets:Stock  1 STK {10 USD}
  Assets:Bank  -10 USD

2025-01-01 event "openledger-fiscal-year" "07-01"

2025-01-01 event "ui-invoice" "INV-1"
"#;

    /// The clean file but for its `option` lines, which the node's parser
    /// doesn't read.
    fn directives_of(text: &str) -> String {
        let lines = text.lines().filter(|line| !line.starts_with("option "));
        lines.map(|line| format!("{line}\n")).collect()
    }

    fn options_of(books: &str, title: &str) -> Vec<String> {
        let kept = parse_file(books).expect("the books parse");
        let references: Vec<&Directive> = kept.iter().collect();
        let text = clean_file_serialize(&references, &BTreeMap::new(), title);
        let options = text.lines().take_while(|line| line.starts_with("option "));
        options.map(str::to_owned).collect()
    }

    /// 011, the UI's item 24: the clean file opens with its title, quoted as
    /// Beancount reads it, and its operating currencies: those of the income
    /// and expenses, most used first, then by name, but for a holding at
    /// cost; without any, those the open accounts allow; without those
    /// either, none.
    ///
    /// Bug-catch: WU-R291 (the title not quoted), WU-R292 (the least used
    /// first), WU-R293 (a holding at cost counted), WU-R294 (every account's
    /// currencies counted), WU-R295 (no currency from the open accounts), WU-R296
    /// (a closed account's counted).
    #[test]
    fn the_clean_file_names_its_title_and_currencies() {
        const ENTRIES: &str = r#"2024-01-01 open Assets:Bank
2024-01-01 open Assets:Brokerage
2024-01-01 open Income:Sales
2024-01-01 open Expenses:Fees

2024-02-01 * "Sale"
  Assets:Bank    10 USD
  Income:Sales  -10 USD

2024-02-02 * "Sale"
  Assets:Bank    5 CAD
  Income:Sales  -5 CAD

2024-02-03 * "Fee"
  Expenses:Fees   2 CAD
  Assets:Bank    -2 CAD

2024-02-04 * "Fee"
  Expenses:Fees   1 AUD
  Assets:Bank    -1 AUD

2024-02-05 * "Shares"
  Assets:Brokerage   1 ACME {500 EUR}
  Assets:Bank       -500 EUR

2024-02-06 * "Shares sold"
  Assets:Brokerage   -1 ACME {500 EUR}
  Assets:Bank       500 EUR
  Income:Sales      0 ACME {500 EUR}

2024-02-07 * "Other"
  Assets:Bank    1 USD
  Assets:Bank   -1 USD
"#;
        assert_eq!(
            options_of(ENTRIES, r#"Acme "Plumbing" \ LLC"#),
            [
                r#"option "title" "Acme \"Plumbing\" \\ LLC""#,
                r#"option "operating_currency" "CAD""#,
                r#"option "operating_currency" "AUD""#,
                r#"option "operating_currency" "USD""#,
            ]
        );
        const ACCOUNTS: &str = "2024-01-01 open Assets:Bank USD,EUR
2024-01-01 open Assets:Card EUR
2024-01-01 open Assets:Old GBP
2024-01-01 open Income:Sales
2024-06-01 close Assets:Old
";
        assert_eq!(
            options_of(ACCOUNTS, "Books"),
            [
                r#"option "title" "Books""#,
                r#"option "operating_currency" "EUR""#,
                r#"option "operating_currency" "USD""#,
            ]
        );
        let none = options_of("2024-01-01 open Assets:Bank\n", "Books");
        assert_eq!(none, [r#"option "title" "Books""#]);
    }

    /// 011 unit 8a: the clean file of the books above, read back by the
    /// node's parser, breaks none of `bean-check`'s rules (the books
    /// themselves break several), and keeps what it should: one `open` an
    /// account, at the earliest date, with every currency and the folded
    /// metadata; no `close` for the account opened again or the inert one;
    /// the `close` of the one closed for good; the label.
    ///
    /// Bug-catch: WU-R225 (every `open` kept), WU-R226 (an `open`'s own
    /// currencies, not the union), WU-R227 (an inert `close` kept), WU-R228
    /// (a `close` kept across a reopening), WU-R229 (access records kept),
    /// WU-R230 (documents kept), WU-R231 (the metadata not folded in),
    /// WU-R232 (account-metadata records kept), WU-R233 (an `open` allowing
    /// any currency outvoted), WU-R234 (a posting on the close date dropping
    /// the `close`), WU-R235 (a `note` after a `close` not counted),
    /// WU-R236 (every `commodity` kept).
    #[test]
    fn the_clean_file_keeps_to_bean_checks_rules() {
        let kept = parse_file(KEPT_BY_THE_NODE).expect("the books parse");
        assert!(!beancount_rule_breaks(&kept).is_empty(), "not vacuous");
        let mut metadata = BTreeMap::new();
        metadata.insert(
            "Assets:Bank".to_owned(),
            BTreeMap::from([("ui-type".to_owned(), "bank".to_owned())]),
        );
        let references: Vec<&Directive> = kept.iter().collect();
        let text = clean_file_serialize(&references, &metadata, "Acme");
        let clean = parse_file(&directives_of(&text)).expect("the clean file parses");
        assert_eq!(
            beancount_rule_breaks(&clean),
            Vec::<String>::new(),
            "{text}"
        );

        let open = |account: &str| -> Option<&Open> {
            clean.iter().find_map(|directive| match directive {
                Directive::Open(open) if open.account == account => Some(open),
                _ => None,
            })
        };
        let bank = open("Assets:Bank").expect("an open");
        assert_eq!(bank.date, make_date(2024, 6, 1));
        assert_eq!(bank.currencies, ["EUR", "USD"]);
        assert_eq!(
            bank.metadata.get("ui-type").map(String::as_str),
            Some("bank")
        );
        assert_eq!(
            open("Assets:Old").map(|open| open.date),
            Some(make_date(2025, 1, 1))
        );
        let closed: Vec<(&str, NaiveDate)> = clean
            .iter()
            .filter_map(|directive| match directive {
                Directive::Close(close) => Some((close.account.as_str(), close.date)),
                _ => None,
            })
            .collect();
        assert_eq!(closed, [("Assets:Gone", make_date(2025, 6, 1))], "{text}");
        assert!(
            text.contains(r#"event "openledger-label" "Acme""#),
            "{text}"
        );
        assert_eq!(
            open("Assets:Any").map(|open| open.currencies.len()),
            Some(0),
            "an `open` allowing any currency wins: {text}"
        );
        let commodities: Vec<NaiveDate> = clean
            .iter()
            .filter_map(|directive| match directive {
                Directive::Commodity(commodity) => Some(commodity.date),
                _ => None,
            })
            .collect();
        assert_eq!(commodities, [make_date(2024, 1, 1)], "the earliest: {text}");
        for kept in [
            r#"event "openledger-fiscal-year" "07-01""#,
            r#"event "ui-invoice" "INV-1""#,
            "price STK",
            "{10 USD}",
            "pad Assets:Bank Equity:Opening",
            "note Assets:Noted",
        ] {
            assert!(text.contains(kept), "{kept}: {text}");
        }
    }
}
