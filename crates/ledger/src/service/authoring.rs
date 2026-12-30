//! This node's own writes: the input types, the `append` / `open` / `close`
//! mutations, and envelope stamping (§3.3.1, §3.4.2).

use super::*;

// ─── Input types ─────────────────────────────────────────────────────────────

/// Input for appending a transaction (domain-level; GraphQL layer converts to this).
#[derive(Debug, Clone)]
pub struct TransactionInput {
    pub date: NaiveDate,
    pub flag: Flag,
    pub payee: Option<String>,
    pub narration: Option<String>,
    pub tags: Vec<String>,
    pub links: Vec<String>,
    pub postings: Vec<PostingInput>,
}

/// An entry's own metadata and its lines', beside a [`TransactionInput`]
/// (`docs/build-log/011-web-ui-on-gl-node`, unit 4): `entry` for the
/// transaction, `postings` one per posting in order, or empty for none. Kept
/// apart from the input so the many callers that write none are unchanged.
/// Which keys a client may write is the node's rule, checked before; here
/// the keys are held to the body rules every key is.
#[derive(Debug, Clone, Default)]
pub struct EntryMetadata {
    pub entry: Metadata,
    pub postings: Vec<Metadata>,
}

/// Who enters an entry, and when: the keys the node writes into its body.
#[derive(Debug, Clone, Copy, Default)]
pub struct Entered<'a> {
    /// The person ([`crate::access_record::ENTERED_BY`]); none for the
    /// operator.
    pub by: Option<&'a str>,
    /// The time, in UTC ([`crate::access_record::ENTERED_AT`]).
    pub at: Option<&'a str>,
}

/// A single posting in a transaction input.
#[derive(Debug, Clone)]
pub struct PostingInput {
    pub account: String,
    pub amount: Option<Amount>,
    pub cost: Option<CostSpecification>,
    pub price: Option<PriceSpecification>,
}

/// What a local append actually did (§3.5 write path, M-10 interim signal).
///
/// The content id hashes the economic body only — every `openledger-*` envelope
/// key (author, parents, lamport, signature) is excluded — so an append whose
/// body is already in the DAG is a no-op that keeps the *existing* entry's
/// envelope. That entry may have been authored by another peer, which is the
/// M-10 authorship-squatting shape; it may equally be a legitimately distinct
/// but identical event (two identical same-day coffees) collapsed into one
/// posting. Either way the caller must be able to tell the two apart from a
/// fresh insert, so the append path reports it instead of returning the
/// pre-existing txid as if it had just been created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppendOutcome {
    /// The transaction's content id — newly inserted, or the pre-existing one.
    pub transaction_identifier: String,
    /// `true` when this exact economic body was already in the ledger and
    /// nothing new was recorded.
    pub already_existed: bool,
}

impl LedgerService {
    // ── Mutations ────────────────────────────────────────────────────────

    /// Append a new transaction to the ledger (§3.5 write path).
    ///
    /// Validates I1 (balance), I2 (elision), I3 (lifecycle), I9 (currency),
    /// stamps envelope metadata, inserts into DAG, and persists to file.
    /// Returns the `txid` together with whether the body was already present
    /// ([`AppendOutcome`], M-10).
    pub fn append_transaction(
        &mut self,
        input: TransactionInput,
    ) -> Result<AppendOutcome, ServiceError> {
        self.append_transaction_signing(input, |_, _, _| None)
    }

    /// Append a transaction, attaching `openledger-signature` before the first persist (M-11).
    ///
    /// Durable when it returns: this is
    /// [`Self::append_transaction_staged`] followed by an inline
    /// [`Self::persist_or_reload`]. Callers that want the fsync off the ledger
    /// write lock (T44) use the staged form and drive the commit themselves.
    pub fn append_transaction_signing(
        &mut self,
        input: TransactionInput,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<AppendOutcome, ServiceError> {
        let outcome = self.append_transaction_staged(input, sign)?;
        // A duplicate body staged nothing, so this is a no-op for it (T44:
        // `prepare_commit` returns `None` when there is nothing to write and
        // nobody has touched the file).
        self.persist_or_reload()?;
        Ok(outcome)
    }

    /// Append a transaction into **memory only** — no file write (T44).
    ///
    /// Everything [`Self::append_transaction_signing`] does except the durable
    /// write: validate, stamp, sign, insert, index. The directive is recorded
    /// as pending, so the next [`Self::prepare_commit`] carries it to disk.
    ///
    /// The caller owes the ledger a commit. Until one lands, in-memory state is
    /// ahead of disk — which is exactly the window L-13 exists to close, and is
    /// why the node layer takes the single-writer gate around the whole
    /// stage → prepare → commit → finish sequence.
    pub fn append_transaction_staged(
        &mut self,
        input: TransactionInput,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<AppendOutcome, ServiceError> {
        self.append_transaction_staged_by(input, None, sign)
    }

    /// [`Self::append_transaction_staged`] for a write a person made:
    /// `entered_by` is stamped as [`crate::access_record::ENTERED_BY`] in the
    /// body, so it is part of the id — the same person entering the same entry
    /// twice is one record, two people entering it are two.
    pub fn append_transaction_staged_by(
        &mut self,
        input: TransactionInput,
        entered_by: Option<&str>,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<AppendOutcome, ServiceError> {
        let entered = Entered {
            by: entered_by,
            at: None,
        };
        self.append_transaction_staged_with(input, EntryMetadata::default(), entered, sign)
    }

    /// [`Self::append_transaction_staged_by`] with the entry's and its lines'
    /// own metadata (011 unit 4), part of the body and so of the id. So is
    /// when it was entered (unit 26), but not for a retry: an entry that
    /// differs from one held by its time alone is that one.
    pub fn append_transaction_staged_with(
        &mut self,
        input: TransactionInput,
        own: EntryMetadata,
        entered: Entered<'_>,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<AppendOutcome, ServiceError> {
        let transaction = Self::own_transaction(input, own, entered)?;
        let mut resolved = self.resolve_own_transaction(transaction)?;
        let Some(held) = self.held_entry(&resolved) else {
            self.take_the_time_held_back(&mut resolved);
            return self.stage_own_transaction(resolved, None, sign);
        };
        // 014: the content of an entry changed or deleted since is held, but
        // it isn't in the books, so "already there" would be wrong.
        match self.read_model.current_version(held) {
            Some(current) if current == held => Ok(AppendOutcome {
                transaction_identifier: held.to_owned(),
                already_existed: true,
            }),
            None => Err(ServiceError::EntryDeleted),
            current => Err(ServiceError::NotCurrent {
                current: current.map(str::to_owned),
            }),
        }
    }

    /// The txid of the entry held that `transaction` would only repeat: its
    /// content, entered by the same person on this node, whenever that was
    /// (011 unit 26).
    pub fn held_entry(&self, transaction: &Transaction) -> Option<&str> {
        let mut stamped = transaction.clone();
        self.stamp_identity(&mut stamped.metadata);
        self.read_model.entry_but_for_its_time(&stamped)
    }

    /// Where this node's quarantine holds `transaction` but for its time, give
    /// it that time (011 unit 26). It is then the same record, which takes the
    /// place of the one held back, and not a second entry once that is repaired.
    fn take_the_time_held_back(&self, transaction: &mut Transaction) {
        let key = crate::access_record::ENTERED_AT;
        if self.quarantined.is_empty() || !transaction.metadata.contains_key(key) {
            return;
        }
        let mut stamped = transaction.clone();
        self.stamp_identity(&mut stamped.metadata);
        let digest = crate::hash::untimed_digest(&stamped);
        let time = self
            .live_quarantine()
            .find_map(|(_, directive)| match directive {
                Directive::Transaction(held)
                    if held.date == transaction.date
                        && held.narration == transaction.narration
                        && crate::hash::untimed_digest(held) == digest =>
                {
                    Some(held.metadata.get(key).cloned())
                }
                _ => None,
            });
        match time {
            Some(Some(time)) => {
                transaction.metadata.insert(key.to_owned(), time);
            }
            Some(None) => {
                transaction.metadata.remove(key);
            }
            None => {}
        }
    }

    /// The entry `input` and its own metadata describe, entered as `entered`
    /// says, with no envelope yet.
    pub(super) fn own_transaction(
        input: TransactionInput,
        own: EntryMetadata,
        entered: Entered<'_>,
    ) -> Result<Transaction, ServiceError> {
        let mut metadata = entered_metadata(entered)?;
        add_own_keys(&mut metadata, own.entry)?;
        if !own.postings.is_empty() && own.postings.len() != input.postings.len() {
            return Err(ServiceError::InvalidInput {
                message: format!(
                    "{} lines of metadata for {} postings",
                    own.postings.len(),
                    input.postings.len()
                ),
            });
        }
        let mut posting_metadata = Vec::with_capacity(input.postings.len());
        let mut own_postings = own.postings.into_iter();
        for _ in &input.postings {
            let mut line = Metadata::new();
            add_own_keys(&mut line, own_postings.next().unwrap_or_default())?;
            posting_metadata.push(line);
        }
        // Build the Transaction from the input up-front (no envelope yet), so
        // every check runs on exactly the value that will be hashed, stamped,
        // inserted and persisted.
        Ok(Transaction {
            date: input.date,
            flag: input.flag,
            payee: input.payee,
            narration: input.narration,
            tags: input.tags,
            links: input.links,
            postings: input
                .postings
                .into_iter()
                .zip(posting_metadata)
                .map(|(posting, line)| Posting {
                    account: posting.account,
                    amount: posting.amount,
                    cost: posting.cost,
                    price: posting.price,
                    metadata: line,
                })
                .collect(),
            metadata,
        })
    }

    /// Hold an entry this node is about to write, with no envelope yet, to
    /// every rule for one: its elided amount filled in, or why it is refused.
    pub(super) fn resolve_own_transaction(
        &self,
        transaction: Transaction,
    ) -> Result<Transaction, ServiceError> {
        self.resolve_own_transaction_on(transaction, &self.accounts)
    }

    /// 023: refuse a write of this node's own that would add, change or take
    /// away something dated `date`, on or before the closing date. Peers'
    /// records, the `.bean` and records let out of quarantine never come
    /// here.
    pub(super) fn refuse_if_closed(&self, date: NaiveDate) -> Result<(), ServiceError> {
        match self.read_model.closing_date() {
            Some(closing_date) if date <= closing_date => {
                Err(ServiceError::PeriodClosed { date, closing_date })
            }
            _ => Ok(()),
        }
    }

    /// [`Self::resolve_own_transaction`] against `accounts`: the books'
    /// accounts, or those with the accounts a call is about to open (011 unit
    /// 27).
    pub(super) fn resolve_own_transaction_on(
        &self,
        transaction: Transaction,
        accounts: &AccountState,
    ) -> Result<Transaction, ServiceError> {
        // H-04: a date the file grammar cannot read back would brick the next
        // boot, so refuse it before anything is stamped or persisted.
        validate_ledger_date(transaction.date)?;
        // 023: the version this node would write, dated in a closed period.
        self.refuse_if_closed(transaction.date)?;

        // The shared `&Directive` validators the remote path uses run here
        // unchanged (L-02).
        let directive = Directive::Transaction(transaction);
        // 011 unit 4: the keys of the entry and its lines, as the peer path
        // holds them: control characters and the metadata-key charset. Only
        // the metadata here: the other fields keep their own refusals below.
        if let Directive::Transaction(transaction) = &directive {
            validate_metadata_strings(&transaction.metadata)?;
            for posting in &transaction.postings {
                validate_metadata_strings(&posting.metadata)?;
            }
        }

        // §3.12: resource limit checks — the same `enforce_resource_limits` the
        // peer-ingest path runs, rather than a second copy of the same five
        // comparisons against the same five constants (L-02).
        enforce_resource_limits_as_stamped(&directive, self.stamps_format())?;
        // L-02: and the wire size cap, so this node cannot author a directive
        // every peer is obliged to refuse.
        enforce_economic_bean_limit(&directive)?;

        let Directive::Transaction(transaction) = &directive else {
            unreachable!("constructed as a transaction directly above")
        };

        if let Some(ref narration) = transaction.narration {
            reject_control_characters("narration", narration)
                .map_err(|message| ServiceError::InvalidInput { message })?;
        }
        if let Some(ref payee) = transaction.payee {
            reject_control_characters("payee", payee)
                .map_err(|message| ServiceError::InvalidInput { message })?;
        }
        for tag in &transaction.tags {
            validate_tag(tag).map_err(|_| ServiceError::InvalidTag { tag: tag.clone() })?;
        }
        for link in &transaction.links {
            validate_link(link).map_err(|_| ServiceError::InvalidLink { link: link.clone() })?;
        }
        for posting in &transaction.postings {
            validate_account_name(&posting.account).map_err(|_| {
                ServiceError::InvalidAccountName {
                    account: posting.account.clone(),
                }
            })?;
            if let Some(ref amount) = posting.amount {
                validate_currency(&amount.currency).map_err(|_| ServiceError::InvalidCurrency {
                    currency: amount.currency.clone(),
                })?;
            }
            if let Some(ref cost) = posting.cost {
                if let Some(ref cost_amount) = cost.amount {
                    validate_currency(&cost_amount.currency).map_err(|_| {
                        ServiceError::InvalidCurrency {
                            currency: cost_amount.currency.clone(),
                        }
                    })?;
                }
                // H-04: cost dates serialize as `%Y-%m-%d` too.
                if let Some(cost_date) = cost.date {
                    validate_ledger_date(cost_date)?;
                }
            }
            if let Some(ref price) = posting.price {
                let currency = match price {
                    PriceSpecification::Unit(amount) | PriceSpecification::Total(amount) => {
                        &amount.currency
                    }
                };
                validate_currency(currency).map_err(|_| ServiceError::InvalidCurrency {
                    currency: currency.clone(),
                })?;
            }
        }

        // Validate (I1, I2, I3, I9). Returns resolved txn with elided posting filled.
        Ok(self.validate_own_transaction_on(transaction, accounts)?)
    }

    /// Stamp, sign and insert an entry already held to every rule, in memory
    /// only. `parent` is the one record it names as its parent; without one
    /// they are chosen ([`Self::choose_parents`]).
    pub(super) fn stage_own_transaction(
        &mut self,
        mut resolved: Transaction,
        parent: Option<&str>,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<AppendOutcome, ServiceError> {
        // Tags and links in the order the file has them (§3.3.2), which is
        // how every other server, and this one after a restart, holds the
        // record: so what is answered from memory here is what they answer
        // (018 unit 5: a transfer's two bank links, in the order matched).
        resolved.tags.sort();
        resolved.links.sort();
        // The content id hashes the economic body only — the envelope stamped
        // next is excluded — so it is known before stamping, and the stamp
        // needs it to choose parents that cannot close a cycle (L-40).
        // Format v2: except the author and the marker, which a v2 id covers;
        // they are stamped first.
        self.stamp_identity(&mut resolved.metadata);
        let content_identifier =
            compute_content_identifier(&Directive::Transaction(resolved.clone()));

        // Stamp envelope metadata (§3.3.1, §3.4.2). Refuses at the Lamport
        // ceiling (H-07); nothing has been mutated yet, so the refusal costs
        // the caller an error and nothing else.
        self.stamp_transaction_envelope(&mut resolved.metadata, &content_identifier)?;
        if let Some(parent) = parent {
            resolved
                .metadata
                .insert(ENVELOPE_KEY_PARENTS.to_owned(), parent.to_owned());
        }

        let (parents, lamport) = Self::envelope_parents_and_lamport(&resolved.metadata);
        if let Some(signature_hexadecimal) = sign(&content_identifier, parents, lamport) {
            resolved
                .metadata
                .insert(ENVELOPE_KEY_SIGNATURE.to_owned(), signature_hexadecimal);
        }

        // T64 / H-16: the fan-in cap every peer applies, as an invariant on the
        // local insert. `choose_parents` already names at most `MAXIMUM_PARENTS`,
        // so this cannot fire today; it is here because the only fan-in check
        // this path used to reach was the FILE one at the next boot, which is
        // how an over-cap append was accepted locally, refused everywhere, and
        // then quarantined out of this node's own DAG. A refusal here has moved
        // the clock by one unused value, which is harmless: gaps never collide.
        let directive = Directive::Transaction(resolved);
        validate_parent_fan_in(&directive)?;

        // Insert into DAG.
        let content_identifier = match self.dag.insert(directive.clone(), false)? {
            InsertResult::Inserted { content_identifier } => content_identifier,
            InsertResult::Duplicate { content_identifier } => {
                // FR-1 AC4: idempotent by content. Nothing is inserted, nothing
                // is persisted, and the envelope just stamped above is thrown
                // away — the entry that stays is whichever one landed first,
                // with *its* author and signature. M-10: say so rather than
                // handing the caller a pre-existing txid that looks fresh.
                return Ok(AppendOutcome {
                    transaction_identifier: content_identifier,
                    already_existed: true,
                });
            }
        };

        // Update read model incrementally.
        self.read_model.index_directive(&directive);

        // T44: durable on the next commit, not before this call returns.
        self.pending_identifiers.push(content_identifier.clone());

        Ok(AppendOutcome {
            transaction_identifier: content_identifier,
            already_existed: false,
        })
    }

    /// Open a new account (FR-3 AC1).
    ///
    /// Validates that the account is not already open, creates the directive,
    /// stamps envelope, inserts into DAG, and persists.
    /// Returns the `directiveId`.
    pub fn open_account(
        &mut self,
        account: String,
        date: NaiveDate,
        currencies: Vec<String>,
    ) -> Result<String, ServiceError> {
        self.open_account_signing(account, date, currencies, |_, _, _| None)
    }

    /// Open an account, attaching `openledger-signature` before the first persist (M-11).
    ///
    /// Durable when it returns — see [`Self::append_transaction_signing`].
    pub fn open_account_signing(
        &mut self,
        account: String,
        date: NaiveDate,
        currencies: Vec<String>,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        let content_identifier = self.open_account_staged(account, date, currencies, sign)?;
        self.persist_or_reload()?;
        Ok(content_identifier)
    }

    /// Open an account into **memory only** — no file write (T44).
    ///
    /// See [`Self::append_transaction_staged`] for the contract.
    pub fn open_account_staged(
        &mut self,
        account: String,
        date: NaiveDate,
        currencies: Vec<String>,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        self.open_account_staged_by(
            account,
            date,
            currencies,
            Metadata::new(),
            Entered::default(),
            sign,
        )
    }

    /// [`Self::open_account_staged`] for a write a person made; see
    /// [`Self::append_transaction_staged_by`]. `fields` is the account's own
    /// metadata (011 unit 3): which keys a client may write is the node's
    /// rule, checked before this is called; here they are held to the body
    /// rules every key is.
    pub fn open_account_staged_by(
        &mut self,
        account: String,
        date: NaiveDate,
        currencies: Vec<String>,
        fields: Metadata,
        entered: Entered<'_>,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        let mut metadata = entered_metadata(entered)?;
        add_own_keys(&mut metadata, fields)?;
        validate_account_name(&account).map_err(|_| ServiceError::InvalidAccountName {
            account: account.clone(),
        })?;
        // H-04: refuse an unrepresentable date before any state change.
        validate_ledger_date(date)?;
        for currency in &currencies {
            validate_currency(currency).map_err(|_| ServiceError::InvalidCurrency {
                currency: currency.clone(),
            })?;
        }

        // FR-3 AC1: opening an already-open account errors.
        if self.accounts.is_open(&account) {
            return Err(ServiceError::AccountAlreadyOpen {
                account: account.clone(),
            });
        }
        // 023. A start-over's new books start open: they keep no move
        // of the closing date, so its kept accounts pass.
        self.refuse_if_closed(date)?;
        self.stage_open(account, date, currencies, metadata, sign)
    }

    /// A second `open` of `account`, dated `date`, before its first (011 unit
    /// 3c): the account then takes entries from `date` on. Nothing held is
    /// rewritten — the account's `open`s are a set (M-09), and a peer's
    /// second `open` already joins it on every release — and nothing held
    /// changes meaning: the account held nothing before its first `open`, and
    /// this one repeats that `open`'s currencies, so every verdict from that
    /// date on is the one it was.
    ///
    /// Refused, with nothing staged and the clock unmoved, when the account
    /// was never opened (`NoSuchAccount`), when `date` is not before its first
    /// `open` (`OpenNotEarlier`), and when a `close` of it is dated before its
    /// first `open` (`ClosedBeforeOpened`: the new `open` would leave a closed
    /// stretch inside its history). Memory only, as
    /// [`Self::open_account_staged_by`].
    pub fn open_account_earlier_staged_by(
        &mut self,
        account: String,
        date: NaiveDate,
        entered: Entered<'_>,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        validate_account_name(&account).map_err(|_| ServiceError::InvalidAccountName {
            account: account.clone(),
        })?;
        let metadata = entered_metadata(entered)?;
        let Some((opened_on, currencies)) = self.accounts.first_opening(&account) else {
            return Err(ServiceError::NoSuchAccount { account });
        };
        if let Some(closed_on) = self.accounts.closed_before_first_open(&account) {
            return Err(ServiceError::ClosedBeforeOpened {
                account,
                closed_on,
                opened_on,
            });
        }
        if date >= opened_on {
            return Err(ServiceError::OpenNotEarlier {
                account,
                opened_on,
                date,
            });
        }
        // H-04: refuse an unrepresentable date before any state change.
        validate_ledger_date(date)?;
        self.refuse_if_closed(date)?;
        self.stage_open(account, date, currencies, metadata, sign)
    }

    /// Stage an `open` whose account, date, currencies and metadata the caller
    /// has checked: the body and size rules, then the envelope, the signature,
    /// the DAG and the account's lifecycle.
    fn stage_open(
        &mut self,
        account: String,
        date: NaiveDate,
        currencies: Vec<String>,
        metadata: Metadata,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        // Build the Open directive with an EMPTY envelope so the size checks
        // below can run before `stamp_directive_envelope` moves the Lamport
        // clock — a refused write must leave the clock exactly where it was
        // (L-02, same rejection-ordering rule as H-04's).
        let mut directive = Directive::Open(Open {
            date,
            account: account.clone(),
            currencies,
            metadata,
        });
        // 011 unit 3: the account's own keys, as the peer path holds them:
        // control characters and the metadata-key charset.
        validate_body_strings(&directive)?;
        enforce_resource_limits_as_stamped(&directive, self.stamps_format())?;
        // L-02: `currencies` has no cardinality cap and currency codes are 24
        // bytes each, so an `open` is as able to exceed the wire limit as a
        // transaction is.
        enforce_economic_bean_limit(&directive)?;

        let Directive::Open(open) = &mut directive else {
            unreachable!("constructed as an open directly above")
        };
        self.stamp_directive_envelope(&mut open.metadata)?;

        let content_identifier = compute_content_identifier(&directive);
        let Directive::Open(open) = &mut directive else {
            unreachable!("constructed as an open directly above")
        };
        let (parents, lamport) = Self::envelope_parents_and_lamport(&open.metadata);
        if let Some(signature_hexadecimal) = sign(&content_identifier, parents, lamport) {
            open.metadata
                .insert(ENVELOPE_KEY_SIGNATURE.to_owned(), signature_hexadecimal);
        }

        // Insert into DAG.
        let content_identifier = match self.dag.insert(directive.clone(), false)? {
            InsertResult::Inserted { content_identifier } => content_identifier,
            InsertResult::Duplicate { content_identifier } => return Ok(content_identifier),
        };

        // Update account state (M-09): record the event under the content id
        // and envelope the DAG just stored, so that this node's live state and
        // its state after a reboot from the same file are identical.
        self.accounts
            .record_lifecycle(&directive, &content_identifier);

        // T44: durable on the next commit.
        self.pending_identifiers.push(content_identifier.clone());

        Ok(content_identifier)
    }

    /// Close an account (FR-3 AC2).
    ///
    /// Validates that the account is open and has no transactions after the close date.
    /// Returns the `directiveId`.
    pub fn close_account(
        &mut self,
        account: String,
        date: NaiveDate,
    ) -> Result<String, ServiceError> {
        self.close_account_signing(account, date, |_, _, _| None)
    }

    /// Close an account, attaching `openledger-signature` before the first persist (M-11).
    ///
    /// Durable when it returns — see [`Self::append_transaction_signing`].
    pub fn close_account_signing(
        &mut self,
        account: String,
        date: NaiveDate,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        let content_identifier = self.close_account_staged(account, date, sign)?;
        self.persist_or_reload()?;
        Ok(content_identifier)
    }

    /// Close an account into **memory only** — no file write (T44).
    ///
    /// See [`Self::append_transaction_staged`] for the contract.
    pub fn close_account_staged(
        &mut self,
        account: String,
        date: NaiveDate,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        self.close_account_staged_by(account, date, Entered::default(), sign)
    }

    /// [`Self::close_account_staged`] for a write a person made; see
    /// [`Self::append_transaction_staged_by`].
    pub fn close_account_staged_by(
        &mut self,
        account: String,
        date: NaiveDate,
        entered: Entered<'_>,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        let metadata = entered_metadata(entered)?;
        validate_account_name(&account).map_err(|_| ServiceError::InvalidAccountName {
            account: account.clone(),
        })?;
        // H-04: refuse an unrepresentable date before any state change.
        validate_ledger_date(date)?;

        // Must be currently open.
        if !self.accounts.is_open(&account) {
            return Err(ServiceError::AccountNotOpen {
                account: account.clone(),
            });
        }
        // 023: after `AccountNotOpen`, as an open's check comes after
        // `AccountAlreadyOpen`.
        self.refuse_if_closed(date)?;

        // FR-3 AC2: no transactions after the close date.
        if let Some(latest) = self.latest_posting_date(&account) {
            if latest > date {
                return Err(ServiceError::AccountHasLaterTransactions {
                    account: account.clone(),
                    latest_date: latest,
                });
            }
        }

        // Build the Close directive with an EMPTY envelope — see
        // `open_account_signing` for why the size checks precede the stamp.
        let mut directive = Directive::Close(Close {
            date,
            account: account.clone(),
            metadata,
        });
        enforce_resource_limits_as_stamped(&directive, self.stamps_format())?;
        // L-02: a `close` is bounded by its account name, which has a charset
        // but no length limit of its own.
        enforce_economic_bean_limit(&directive)?;

        let Directive::Close(close) = &mut directive else {
            unreachable!("constructed as a close directly above")
        };
        self.stamp_directive_envelope(&mut close.metadata)?;

        let content_identifier = compute_content_identifier(&directive);
        let Directive::Close(close) = &mut directive else {
            unreachable!("constructed as a close directly above")
        };
        let (parents, lamport) = Self::envelope_parents_and_lamport(&close.metadata);
        if let Some(signature_hexadecimal) = sign(&content_identifier, parents, lamport) {
            close
                .metadata
                .insert(ENVELOPE_KEY_SIGNATURE.to_owned(), signature_hexadecimal);
        }

        // Insert into DAG.
        let content_identifier = match self.dag.insert(directive.clone(), false)? {
            InsertResult::Inserted { content_identifier } => content_identifier,
            InsertResult::Duplicate { content_identifier } => return Ok(content_identifier),
        };

        // Update account state (M-09) — see `open_account_staged`.
        self.accounts
            .record_lifecycle(&directive, &content_identifier);

        // T44: durable on the next commit.
        self.pending_identifiers.push(content_identifier.clone());

        Ok(content_identifier)
    }

    /// Record an access record (`crate::access_record`) into **memory only** —
    /// durable on the next commit, like [`Self::open_account_staged`]
    /// (`docs/build-log/002-users-and-roles`). `action` is the event's
    /// description (`grant`, `revoke`); `fields` are its own metadata — user,
    /// role, key hash, expiry, the granting admin — and may not use the
    /// `openledger-` envelope prefix, which is stamped here as on every record
    /// this node writes. They must carry a fresh
    /// [`crate::access_record::ACCESS_RECORD_NONCE`], so no two access records
    /// share an id; a record that would duplicate an existing one is refused,
    /// never reported as written. Whether the caller may change access, and
    /// whether the fields make sense, is the node's decision, made before this
    /// is called.
    pub fn record_access_event_staged(
        &mut self,
        date: NaiveDate,
        action: &str,
        fields: Metadata,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        self.record_node_event_staged(
            date,
            crate::access_record::ACCESS_EVENT_TYPE,
            action,
            fields,
            sign,
            "access record",
        )
    }

    /// Record a label record (`crate::label_record`) into **memory only**, as
    /// [`Self::record_access_event_staged`] records an access record (011
    /// unit 2): `label` is the event's description, `fields` its own metadata
    /// — who set it — with a fresh [`crate::access_record::ACCESS_RECORD_NONCE`],
    /// so setting a label the company had before is a new record, not a
    /// duplicate of the old one that would leave the newer label current.
    /// Whether the caller may set it, and whether the label is one a company
    /// may carry, is the node's decision, made before this is called.
    pub fn record_label_event_staged(
        &mut self,
        date: NaiveDate,
        label: &str,
        fields: Metadata,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        self.record_node_event_staged(
            date,
            crate::label_record::LABEL_EVENT_TYPE,
            label,
            fields,
            sign,
            "label record",
        )
    }

    /// Record a fiscal year record (`crate::fiscal_year_record`) into **memory
    /// only**, as [`Self::record_label_event_staged`] records a label (011
    /// unit 7a): `start`, `MM-DD`, is the event's description, `fields` who
    /// set it, with a fresh [`crate::access_record::ACCESS_RECORD_NONCE`].
    /// Whether the caller may set it, and whether the start is one a company
    /// may have, is the node's decision, made before this is called.
    pub fn record_fiscal_year_event_staged(
        &mut self,
        date: NaiveDate,
        start: &str,
        fields: Metadata,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        self.record_node_event_staged(
            date,
            crate::fiscal_year_record::FISCAL_YEAR_EVENT_TYPE,
            start,
            fields,
            sign,
            "fiscal year record",
        )
    }

    /// Record one of the UI's records (`crate::ui_record`) into **memory
    /// only**, as [`Self::record_label_event_staged`] records a label (011
    /// unit 5): an `event` of `event_type`, which must start with
    /// [`crate::ui_record::UI_RECORD_PREFIX`], so a client can never write
    /// one of the node's own (`openledger-…`) records; `fields` its keys and
    /// who wrote it, with a fresh [`crate::access_record::ACCESS_RECORD_NONCE`].
    /// What the type means, and whether the caller may write it, is decided
    /// before this is called.
    pub fn record_ui_event_staged(
        &mut self,
        date: NaiveDate,
        event_type: &str,
        description: &str,
        fields: Metadata,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        if !event_type.starts_with(crate::ui_record::UI_RECORD_PREFIX) {
            return Err(ServiceError::InvalidInput {
                message: format!(
                    "a UI record's type must start with `{}`, got `{event_type}`",
                    crate::ui_record::UI_RECORD_PREFIX
                ),
            });
        }
        self.record_node_event_staged(date, event_type, description, fields, sign, "record")
    }

    /// Record an account record (`crate::account_record`) into **memory
    /// only**, as [`Self::record_label_event_staged`] records a label (011
    /// unit 3): `account` is the event's description, `fields` the keys it
    /// changes and who changed them, with a fresh
    /// [`crate::access_record::ACCESS_RECORD_NONCE`]. Refused with
    /// [`ServiceError::NoSuchAccount`] for an account never opened; a closed
    /// one may change. Which keys a client may write, and whether the caller
    /// may, is the node's decision, made before this is called.
    pub fn record_account_event_staged(
        &mut self,
        date: NaiveDate,
        account: &str,
        fields: Metadata,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        if !self.accounts.has_open(account) {
            return Err(ServiceError::NoSuchAccount {
                account: account.to_owned(),
            });
        }
        self.record_node_event_staged(
            date,
            crate::account_record::ACCOUNT_EVENT_TYPE,
            account,
            fields,
            sign,
            "account record",
        )
    }

    /// Record cleared marks (`crate::cleared_record`) into **memory only**,
    /// as [`Self::record_label_event_staged`] records a label (019): one
    /// record that marks the lines named in `marked` and takes the mark off
    /// those in `unmarked`, each a [`crate::cleared_record::line_name`],
    /// and sets back the reconciled lines in `set_back` (022), each in
    /// `unmarked` too. `fields` say who made it and when, with a fresh
    /// [`crate::access_record::ACCESS_RECORD_NONCE`]; its place among the
    /// other records of marks is stamped here, from the clock an edit's
    /// order is from. Which lines may be marked, and whether the caller may,
    /// is decided before this is called.
    pub fn record_cleared_event_staged(
        &mut self,
        date: NaiveDate,
        marked: &[String],
        unmarked: &[String],
        set_back: &[String],
        mut fields: Metadata,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        use crate::cleared_record::{CLEARED_EVENT_TYPE, MARK_ORDER, MAXIMUM_LINES};
        let unmarked_names: std::collections::HashSet<&String> = unmarked.iter().collect();
        if set_back.iter().any(|name| !unmarked_names.contains(name)) {
            return Err(ServiceError::InvalidInput {
                message: "a line set back is unmarked in the same record".to_owned(),
            });
        }
        let lines = marked.len() + unmarked.len();
        let spaced = marked.iter().chain(unmarked);
        let spaced = spaced.filter(|name| name.is_empty() || name.contains(char::is_whitespace));
        if lines == 0 || lines > MAXIMUM_LINES || spaced.count() > 0 {
            return Err(ServiceError::InvalidInput {
                message: format!(
                    "a record of cleared marks names 1 to {MAXIMUM_LINES} lines, none with a space in its name; this one names {lines}"
                ),
            });
        }
        // After every record held that names one of these lines, so that
        // this one says: a record typed into the `.bean` can have an order
        // the clock hasn't reached.
        let held = self.read_model.cleared_marks();
        let after = held.order_after(marked.iter().chain(unmarked));
        // 022: a set-back stands after every reconciliation naming its lines.
        let after = after.max(held.reconciled_order_after(set_back.iter()));
        let order = self.next_stamp()?.max(after);
        if order > crate::cleared_record::MAXIMUM_ORDER {
            return Err(ServiceError::InvalidInput {
                message: format!(
                    "a record in these books names one of these lines with the highest `{MARK_ORDER}` there is, so no later record can follow it; correct that record in the ledger file"
                ),
            });
        }
        fields.insert(MARK_ORDER.to_owned(), order.to_string());
        let (description, named) = crate::cleared_record::body(marked, unmarked, set_back);
        fields.extend(named);
        self.record_node_event_staged(
            date,
            CLEARED_EVENT_TYPE,
            &description,
            fields,
            sign,
            "record of cleared marks",
        )
    }

    /// Record a reconciliation (`crate::reconciliation_record`, 020) into
    /// **memory only**: `account` reconciled to a statement dated `date` of
    /// `ending_balance`, the lines `names` (each a
    /// [`crate::cleared_record::line_name`]) reconciled by it. One record
    /// for each 1,000 lines, all with the id `reconciliation` and one order,
    /// which is past every reconciliation held that names one of the lines.
    /// All of them are staged, or none: `fits` is asked once for them all
    /// before the first, and a part that can't be staged takes the others
    /// back out. `fields` say who made it and when; `nonce` gives each
    /// record its fresh [`crate::access_record::ACCESS_RECORD_NONCE`].
    /// Which lines a statement takes, whether they add up, and whether the
    /// caller may, is decided before this is called. Returns the records'
    /// ids, the parts in order.
    #[allow(clippy::too_many_arguments)]
    pub fn record_reconciliation_staged(
        &mut self,
        date: NaiveDate,
        reconciliation: &str,
        account: &str,
        ending_balance: &Amount,
        names: &[String],
        fields: &Metadata,
        nonce: &mut dyn FnMut() -> String,
        fits: &mut dyn FnMut(&[Directive]) -> Result<(), ServiceError>,
        sign: &dyn Fn(&str, &str, &str) -> Option<String>,
    ) -> Result<Vec<String>, ServiceError> {
        use crate::cleared_record::{is_clearable_account, MARK_ORDER, MAXIMUM_LINES};
        use crate::reconciliation_record::{
            body, parts, MAXIMUM_STATEMENT_LINES, RECONCILED_EVENT_TYPE,
        };
        let spaced = |text: &str| text.is_empty() || text.contains(char::is_whitespace);
        if names.len() > MAXIMUM_STATEMENT_LINES
            || names.iter().any(|name| spaced(name))
            || spaced(account)
            || spaced(reconciliation)
            || crate::parse::validate_currency(&ending_balance.currency).is_err()
            || !is_clearable_account(account)
        {
            return Err(ServiceError::InvalidInput {
                message: format!(
                    "a reconciliation is of an Assets: or a Liabilities: account, in a currency written as one, and names at most {MAXIMUM_STATEMENT_LINES} lines, with no space in a name or in its id; this one, of {account}, names {}",
                    names.len()
                ),
            });
        }
        let lines = names.len();
        let parts = parts(lines);
        let mut chunks = names.chunks(MAXIMUM_LINES);
        let mut records = Vec::with_capacity(parts);
        for part in 1..=parts {
            let names = chunks.next().unwrap_or_default();
            let place = (part, parts);
            let (description, said) =
                body(reconciliation, place, account, ending_balance, names, lines);
            let mut fields = fields.clone();
            fields.extend(said);
            fields.insert(
                crate::access_record::ACCESS_RECORD_NONCE.to_owned(),
                nonce(),
            );
            records.push((description, fields));
        }
        // T77 / L-71: sized as they will be written, with the longest order
        // a record can have, and before the clock is read.
        let sized = records.iter().map(|(description, fields)| {
            let mut fields = fields.clone();
            fields.insert(MARK_ORDER.to_owned(), u64::MAX.to_string());
            Directive::Event(Event {
                date,
                event_type: RECONCILED_EVENT_TYPE.to_owned(),
                description: description.clone(),
                metadata: fields,
            })
        });
        fits(&sized.collect::<Vec<_>>())?;
        // After every reconciliation held that names one of these lines, as
        // a mark's record is after every mark's.
        let after = self.read_model.cleared_marks();
        let after = after.reconciled_order_after(names.iter());
        let order = self.next_stamp()?.max(after);
        if order > crate::cleared_record::MAXIMUM_ORDER {
            return Err(ServiceError::InvalidInput {
                message: format!(
                    "a reconciliation in these books names one of these lines with the highest `{MARK_ORDER}` there is, so no later record can follow it; correct that record in the ledger file"
                ),
            });
        }
        let mut written = Vec::with_capacity(parts);
        for (description, mut fields) in records {
            fields.insert(MARK_ORDER.to_owned(), order.to_string());
            let staged = self.record_node_event_staged(
                date,
                RECONCILED_EVENT_TYPE,
                &description,
                fields,
                sign,
                "reconciliation",
            );
            match staged {
                Ok(identifier) => written.push(identifier),
                Err(error) => {
                    self.discard_staged_writes();
                    return Err(error);
                }
            }
        }
        Ok(written)
    }

    /// Record an undo (`crate::reconciliation_record`, 022) into **memory
    /// only**: the reconciliations `undone` of `account` in `currency`, the
    /// one chosen first, undone in one record dated `date`. `fields` say
    /// who made it and when, with a fresh
    /// [`crate::access_record::ACCESS_RECORD_NONCE`]. Which reconciliations
    /// an undo takes, and whether the caller may, is decided before this is
    /// called.
    pub fn record_undo_staged(
        &mut self,
        date: NaiveDate,
        account: &str,
        currency: &str,
        undone: &[String],
        mut fields: Metadata,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        use crate::cleared_record::MAXIMUM_LINES;
        use crate::reconciliation_record::{undo_body, UNDONE_EVENT_TYPE};
        let spaced = |text: &str| text.is_empty() || text.contains(char::is_whitespace);
        if undone.is_empty()
            || undone.len() > MAXIMUM_LINES
            || undone.iter().any(|identifier| spaced(identifier))
            || spaced(account)
            || crate::parse::validate_currency(currency).is_err()
        {
            return Err(ServiceError::InvalidInput {
                message: format!(
                    "an undo names 1 to {MAXIMUM_LINES} reconciliations of an account in a currency written as one, none with a space in its id; this one, of {account}, names {}",
                    undone.len()
                ),
            });
        }
        let (description, said) = undo_body(account, currency, undone);
        fields.extend(said);
        self.record_node_event_staged(
            date,
            UNDONE_EVENT_TYPE,
            &description,
            fields,
            sign,
            "undo of a reconciliation",
        )
    }

    /// Record a move of the closing date (023) into **memory only**: the
    /// books closed through `closed_through`, or every period opened with
    /// none, in a record dated `date`, after every move held. `fields` say
    /// who made it and when, with a fresh
    /// [`crate::access_record::ACCESS_RECORD_NONCE`]. Whether the caller may
    /// is decided before this is called; a date past the day after `date`
    /// is refused here too, since no server would take it.
    pub fn record_closing_date_staged(
        &mut self,
        date: NaiveDate,
        closed_through: Option<NaiveDate>,
        mut fields: Metadata,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
    ) -> Result<String, ServiceError> {
        use crate::closing_record::{body, may_close_through, CLOSING_EVENT_TYPE, CLOSING_ORDER};
        if let Some(through) = closed_through {
            validate_ledger_date(through)?;
            if !may_close_through(date, through) {
                return Err(ServiceError::InvalidInput {
                    message: format!(
                        "a closing date is at most the day after the one it is set on; {through} is past {date}'s"
                    ),
                });
            }
        }
        // After every move held, so that this one says: a record typed into
        // the `.bean` can have an order the clock hasn't reached.
        let after = self
            .read_model
            .closing_dates()
            .highest_order()
            .saturating_add(1);
        let order = self.next_stamp()?.max(after);
        if order > crate::cleared_record::MAXIMUM_ORDER {
            return Err(ServiceError::InvalidInput {
                message: format!(
                    "a move of the closing date in these books has the highest `{CLOSING_ORDER}` there is, so no later one can follow it; correct that record in the ledger file"
                ),
            });
        }
        fields.insert(CLOSING_ORDER.to_owned(), order.to_string());
        let (description, named) = body(closed_through);
        fields.extend(named);
        self.record_node_event_staged(
            date,
            CLOSING_EVENT_TYPE,
            &description,
            fields,
            sign,
            "move of the closing date",
        )
    }

    /// An `event` of `event_type` this node writes for its own records
    /// (access, label, account, the UI's): `what` names it in a refusal.
    fn record_node_event_staged(
        &mut self,
        date: NaiveDate,
        event_type: &str,
        description: &str,
        fields: Metadata,
        sign: impl FnOnce(&str, &str, &str) -> Option<String>,
        what: &str,
    ) -> Result<String, ServiceError> {
        // H-04 / L-02: every refusal before the clock moves.
        validate_ledger_date(date)?;
        if !fields
            .get(crate::access_record::ACCESS_RECORD_NONCE)
            .is_some_and(|nonce| crate::access_record::is_access_record_nonce(nonce))
        {
            return Err(ServiceError::InvalidInput {
                message: format!("every {what} needs a `record` field of 32 random lowercase hex digits, so that it is unique"),
            });
        }
        let mut directive = Directive::Event(Event {
            date,
            event_type: event_type.to_owned(),
            description: description.to_owned(),
            metadata: fields,
        });
        validate_body_envelope_keys(&directive, &[])?;
        // L-26 / T41: control characters and the metadata-key charset, as on
        // the peer path — keys are written to the file unquoted.
        validate_body_strings(&directive)?;
        enforce_resource_limits_as_stamped(&directive, self.stamps_format())?;
        enforce_economic_bean_limit(&directive)?;

        let Directive::Event(event) = &mut directive else {
            unreachable!("constructed as an event directly above")
        };
        self.stamp_directive_envelope(&mut event.metadata)?;
        let content_identifier = compute_content_identifier(&directive);
        let Directive::Event(event) = &mut directive else {
            unreachable!("constructed as an event directly above")
        };
        let (parents, lamport) = Self::envelope_parents_and_lamport(&event.metadata);
        if let Some(signature_hexadecimal) = sign(&content_identifier, parents, lamport) {
            event
                .metadata
                .insert(ENVELOPE_KEY_SIGNATURE.to_owned(), signature_hexadecimal);
        }

        let content_identifier = match self.dag.insert(directive.clone(), false)? {
            InsertResult::Inserted { content_identifier } => content_identifier,
            InsertResult::Duplicate { content_identifier } => {
                return Err(ServiceError::InvalidInput {
                    message: format!("{what} {content_identifier} already exists; a new {what} needs a fresh `record` value"),
                });
            }
        };
        self.read_model.index_directive(&directive);
        // T44: durable on the next commit.
        self.pending_identifiers.push(content_identifier.clone());
        Ok(content_identifier)
    }

    // ── Envelope stamping (§3.3.1, §3.4.2) ───────────────────────────────

    /// Stamp transaction-level envelope metadata (parents + author + lamport).
    ///
    /// Writes only keys from [`ENVELOPE_KEYS`] — the closed set every ingest
    /// path enforces.
    ///
    /// Refuses — rather than saturating — when the value to be stamped is not
    /// legal under [`lamport_value_is_legal`] (H-07, H-12): the largest value
    /// this node stamps is `LAMPORT_CEILING - 2`, the largest every peer's wire
    /// check and every peer's adoption accept. A directive stamped past that is
    /// not a degraded write, it is an invisible one: this node would return
    /// success while every peer refused the result forever. The caller is told
    /// at the point of writing instead. The check runs before any mutation, so
    /// a refusal leaves the clock and the metadata exactly as they were — the
    /// same rejection-ordering rule H-04 and L-02 follow.
    ///
    /// `content_id` is the id the transaction will be stored under; parents are
    /// chosen by [`Self::choose_parents`] (L-40, and at most [`MAXIMUM_PARENTS`] of
    /// them since T64).
    pub(super) fn stamp_transaction_envelope(
        &mut self,
        metadata: &mut Metadata,
        content_identifier: &str,
    ) -> Result<(), ServiceError> {
        let parents = self.choose_parents(content_identifier);
        self.lamport_clock = self.next_stamp()?;
        metadata.insert(
            ENVELOPE_KEY_AUTHOR.to_owned(),
            self.author_identifier.clone(),
        );
        metadata.insert(
            ENVELOPE_KEY_LAMPORT.to_owned(),
            self.lamport_clock.to_string(),
        );
        metadata.insert(ENVELOPE_KEY_PARENTS.to_owned(), parents);
        Ok(())
    }

    /// The `openledger-parents` value for a transaction this node stamps, whose
    /// content id will be `content_id` (§3.3.1, L-40, T64 / H-16).
    ///
    /// The current heads this transaction can name without closing a cycle
    /// ([`LedgerDag::heads_admissible_as_parents_of`]), sorted ascending, and —
    /// since T64 — **at most [`MAXIMUM_PARENTS`] of them**, picked by
    /// [`select_parents`]: author diversity first, then smallest id. The rest
    /// stay heads and are merged by later appends.
    ///
    /// Before T64 this named every admissible head. One allowlisted peer
    /// sending 257 valid parentless transactions therefore made the victim's
    /// next append name 257 parents: it returned success, was refused by every
    /// peer (`openledger-parents has 257 entries`), and was quarantined out of
    /// the victim's own DAG at its next boot — its own posting gone from its
    /// own balances — while the planted heads stayed heads, so it happened
    /// again. Naming fewer parents loses nothing: parents record what the
    /// author had seen, and any subset of the heads is a valid, acyclic choice
    /// (a subset of an admissible set is admissible). The choice is a pure
    /// function of the head set, so two replicas holding the same heads name
    /// the same parents.
    ///
    /// Shared by every site that stamps parents — the local append and the file
    /// path's adoption of a parentless operator entry — so they cannot drift.
    pub(super) fn choose_parents(&self, content_identifier: &str) -> String {
        choose_parents_in(&self.dag, content_identifier)
    }

    /// [`Self::choose_parents`] for a line adopted from the FILE: the heads
    /// among records a commit has already written, never a write staged and
    /// not yet committed (T93 / M-65, decision (43)).
    ///
    /// A hand edit is adopted inside the `prepare` of whatever write comes
    /// next. Its parents used to be every head, the write staged in that same
    /// call included; if that commit then failed, the recovery reload found a
    /// kept hand-line envelope naming a record the rebuild lacked and refused
    /// to install (M-59) — so memory, with the write whose call had just
    /// returned an error, was kept, counted and served, and on an over-cap
    /// ledger every later write staged, failed and was kept too. A staged
    /// head is replaced by its own parents, walked back to what is committed,
    /// and a candidate that a committed record already names is dropped, so
    /// the choice is exactly the heads of the committed DAG.
    ///
    /// T100 / L-149: the staged set and the committed records it names are
    /// computed once per staged set ([`Self::staged_frontier`]), not per
    /// adopted line — an adoption pass stages nothing — so a large hand edit
    /// adopted beside a large staged batch costs the lines plus the batch, not
    /// their product.
    pub(super) fn choose_committed_parents(&self, content_identifier: &str) -> String {
        if self.pending_identifiers.is_empty() {
            return self.choose_parents(content_identifier);
        }
        let frontier = self.staged_frontier();
        let (pending, named_by_staged) = (&frontier.0, &frontier.1);
        let mut committed: BTreeSet<&str> = self
            .dag
            .heads_admissible_as_parents_of(content_identifier)
            .into_iter()
            .filter(|head| !pending.contains(*head))
            .collect();
        committed.extend(
            named_by_staged
                .iter()
                .map(String::as_str)
                .filter(|identifier| *identifier != content_identifier),
        );
        committed.retain(|identifier| {
            self.dag.children_of(identifier).is_none_or(|children| {
                children
                    .iter()
                    .all(|child| pending.contains(child.as_str()) || child == content_identifier)
            })
        });
        let mut candidates: Vec<(&str, Option<&str>)> = committed
            .into_iter()
            .map(|head| (head, self.dag.get(head).and_then(directive_author)))
            .collect();
        select_parents(&mut candidates).join(",")
    }

    /// The staged ids and the committed records a staged transaction names as
    /// a parent (T100 / L-149), cached under the staged count and last id —
    /// `pending_identifiers` only grows by staging and is emptied by a commit, and a
    /// rebuild that shrinks it resets the cache.
    pub(super) fn staged_frontier(&self) -> std::sync::Arc<(HashSet<String>, Vec<String>)> {
        let key = (
            self.pending_identifiers.len(),
            self.pending_identifiers.last().cloned(),
        );
        let mut cache = self
            .staged_frontier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((cached, frontier)) = cache.as_ref() {
            if *cached == key {
                return std::sync::Arc::clone(frontier);
            }
        }
        let pending: HashSet<String> = self.pending_identifiers.iter().cloned().collect();
        let mut named: BTreeSet<String> = BTreeSet::new();
        for identifier in &self.pending_identifiers {
            if let Some(Directive::Transaction(transaction)) = self.dag.get(identifier) {
                named.extend(
                    transaction
                        .parent_identifiers()
                        .into_iter()
                        .filter(|parent| {
                            !pending.contains(*parent) && self.dag.get(parent).is_some()
                        })
                        .map(str::to_owned),
                );
            }
        }
        let frontier = std::sync::Arc::new((pending, named.into_iter().collect()));
        *cache = Some((key, std::sync::Arc::clone(&frontier)));
        frontier
    }

    /// The value this node stamps next, checked against the one Lamport rule
    /// (H-07, H-12) — see [`checked_lamport`].
    ///
    /// On a refusal the error names the author of the highest-lamport
    /// directive this node holds (DAG or quarantine): that is the directive
    /// that carried the clock to the ceiling, and its author is the first thing
    /// the mesh-wide remedy needs. Found by a scan, on the refusal path only —
    /// a node that reaches it can no longer author, so the scan costs nothing
    /// that matters, and no extra state has to survive reloads.
    ///
    /// L-114 (decision (41) (b)): refused first while every signature this
    /// node checked failed — a write now would be signed under the wrong
    /// domain and hide that verdict at the next boot — unless the operator
    /// set the override. Every record this node writes is stamped here: an
    /// API write is refused with the error; a typed line (boot's
    /// `finalize_operator_input`, the live reconcile) is held in the file as
    /// written and adopted at the first boot under the right domain.
    pub(super) fn next_stamp(&self) -> Result<u64, ServiceError> {
        if !self.write_despite_signature_verdict && self.every_checked_signature_failed() {
            return Err(ServiceError::SignatureVerdict {
                failed: self.signature_failed_total,
            });
        }
        self.stamp_in(1)
    }

    /// The value `steps` writes from now stamps, checked as [`Self::next_stamp`].
    pub(super) fn stamp_in(&self, steps: u64) -> Result<u64, ServiceError> {
        let next = self.lamport_clock.saturating_add(steps);
        checked_lamport(next, None).map_err(|_| ServiceError::LamportCeiling {
            next,
            author: self.highest_lamport_author(),
        })
    }

    /// Author to name for the clock's height (H-12 / H-19 diagnostics; refusal
    /// and warning paths only, both gated or terminal, so the scan is free).
    ///
    /// The highest-lamport directive this node holds, in the DAG or in the
    /// quarantine, **preferring one not authored by this node** when any
    /// exists (T72 (d)). Once this node has authored on top of a peer's jump
    /// its own record is the highest of all, and naming it named the victim;
    /// the peer that carried the clock there is the one the remedy starts
    /// with. A node holding only its own records names itself, which is then
    /// the truth.
    pub(super) fn highest_lamport_author(&self) -> Option<String> {
        self.dag
            .directives()
            .into_iter()
            .chain(self.quarantined.values())
            .filter_map(|directive| {
                let author = directive_author(directive)?;
                Some((directive.lamport_clock()?, author))
            })
            // L-91 (T80): and what boot saw outside the DAG — envelopes held
            // in unparsable text are in neither map above.
            .chain(
                self.boot_outside_dag_lamports
                    .iter()
                    .map(|(author, lamport)| (*lamport, author.as_str())),
            )
            .map(|(lamport, author)| {
                (
                    !is_own_author(author, &self.author_identifier),
                    lamport,
                    author,
                )
            })
            .max_by_key(|(foreign, lamport, _)| (*foreign, *lamport))
            // T89 / L-96: the placeholder is this node — name it by its id.
            .map(|(foreign, _, author)| {
                if foreign {
                    author.to_owned()
                } else {
                    self.author_identifier.clone()
                }
            })
    }

    /// T72 / H-19 (T83 / L-94, L-83): warn when an adoption opens a lamport
    /// gap in the history — see [`LAMPORT_GAP_WARN`]. A gap is opened by
    /// exactly one adoption (the one whose lamport sits that far above the
    /// clock before it), so this fires once per jump without any gating, names
    /// the author of the jumping directive itself, and never fires on an
    /// adoption BELOW the clock — however high this node's own records outside
    /// the ledger carried the clock (L-83).
    pub(super) fn warn_if_adoption_opens_a_lamport_gap(
        &self,
        clock_before: u64,
        lamport: Option<u64>,
        author: Option<&str>,
    ) {
        let Some(lamport) = lamport else {
            return;
        };
        let gap = lamport.saturating_sub(clock_before);
        if gap < LAMPORT_GAP_WARN {
            return;
        }
        warn!(
            gap,
            below = clock_before,
            top = lamport,
            threshold = LAMPORT_GAP_WARN,
            author = author.unwrap_or("(unknown)"),
            "an adopted directive opened a lamport gap in the history no honest mesh makes; \
             this node is unaffected. {}",
            lamport_gap_verdict(gap, gap)
        );
    }

    /// Stamp non-transaction directive envelope (author + lamport, no parents).
    ///
    /// Writes only keys from [`ENVELOPE_KEYS`]. Refuses at [`LAMPORT_CEILING`]
    /// for the reason spelled out on [`Self::stamp_transaction_envelope`]
    /// (H-07) — opens, closes and every other kind are stamped from the same
    /// clock and are refused by peers on the same bound.
    pub(super) fn stamp_directive_envelope(
        &mut self,
        metadata: &mut Metadata,
    ) -> Result<(), ServiceError> {
        self.lamport_clock = self.next_stamp()?;
        metadata.insert(
            ENVELOPE_KEY_AUTHOR.to_owned(),
            self.author_identifier.clone(),
        );
        metadata.insert(
            ENVELOPE_KEY_LAMPORT.to_owned(),
            self.lamport_clock.to_string(),
        );
        self.stamp_identity(metadata);
        Ok(())
    }

    /// Whether this node's writes carry `openledger-format` (a v2 node): the
    /// marker [`Self::stamp_identity`] adds, which the size checks count
    /// before the clock moves (011 unit 4's review).
    pub fn stamps_format(&self) -> bool {
        self.emit_format == RecordFormat::V2
    }

    /// Format v2: on a node writing v2 records, stamp the author and
    /// `openledger-format: "2"` — the two envelope values a v2 id is computed
    /// over. Nothing on a v1 node.
    pub(super) fn stamp_identity(&self, metadata: &mut Metadata) {
        if self.stamps_format() {
            metadata.insert(
                ENVELOPE_KEY_AUTHOR.to_owned(),
                self.author_identifier.clone(),
            );
            metadata.insert(
                ENVELOPE_KEY_FORMAT.to_owned(),
                crate::hash::FORMAT_V2.to_owned(),
            );
        }
    }

    pub(super) fn envelope_parents_and_lamport(metadata: &Metadata) -> (&str, &str) {
        (
            metadata
                .get("openledger-parents")
                .map(String::as_str)
                .unwrap_or(""),
            metadata
                .get("openledger-lamport")
                .map(String::as_str)
                .unwrap_or(""),
        )
    }
}

/// The body metadata a write carries for `entered_by` (step 4): nothing for
/// the operator, or [`crate::access_record::ENTERED_BY`] — refused before
/// anything is stamped if it holds a control character or is blank, since it
/// is written to the file as a quoted value like any other.
/// `fields`, a record's own metadata (011 units 3 and 4), added to
/// `metadata`: never a key only the node writes
/// ([`crate::access_record::is_node_key`]).
pub(super) fn add_own_keys(metadata: &mut Metadata, fields: Metadata) -> Result<(), ServiceError> {
    for (key, value) in fields {
        if crate::access_record::is_node_key(&key) {
            return Err(ServiceError::InvalidInput {
                message: format!("a record's own metadata may not set `{key}`: the node writes it"),
            });
        }
        metadata.insert(key, value);
    }
    Ok(())
}

/// Who wrote a record and when (`entered-by`, `entered-at`): an entry's, and
/// from 023 an `open`'s and a `close`'s too, so a change made after the books
/// were closed can be told by its time.
pub(super) fn entered_metadata(entered: Entered<'_>) -> Result<Metadata, ServiceError> {
    let mut metadata = entered_by_metadata(entered.by)?;
    if let Some(at) = entered.at {
        if !crate::access_record::is_time(at) {
            return Err(ServiceError::InvalidInput {
                message: format!("not a time in UTC, as 2026-12-15T20:41:40Z is: {at:?}"),
            });
        }
        let key = crate::access_record::ENTERED_AT.to_owned();
        metadata.insert(key, at.to_owned());
    }
    Ok(metadata)
}

pub(super) fn entered_by_metadata(entered_by: Option<&str>) -> Result<Metadata, ServiceError> {
    let mut metadata = Metadata::new();
    if let Some(who) = entered_by {
        if who.trim().is_empty() {
            return Err(ServiceError::InvalidInput {
                message: "entered-by is blank".to_owned(),
            });
        }
        reject_control_characters(crate::access_record::ENTERED_BY, who)
            .map_err(|message| ServiceError::InvalidInput { message })?;
        metadata.insert(crate::access_record::ENTERED_BY.to_owned(), who.to_owned());
    }
    Ok(metadata)
}
