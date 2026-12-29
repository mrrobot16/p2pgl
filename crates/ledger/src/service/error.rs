//! `ServiceError` and its conversions.

use super::*;

// ─── Service error ───────────────────────────────────────────────────────────

#[derive(Debug)]
pub enum ServiceError {
    /// File parse errors on boot.
    Parse(Vec<ParseError>),
    /// Ledger invariant violation (I1–I3, I9).
    Validation(ValidationError),
    /// DAG structure error (cycle, missing parent).
    Dag(DagError),
    /// Filesystem I/O error.
    Io(std::io::Error),
    /// FR-3 AC1: account is already open.
    AccountAlreadyOpen { account: String },
    /// FR-3 AC2: account has transactions after the proposed close date.
    AccountHasLaterTransactions {
        account: String,
        latest_date: NaiveDate,
    },
    /// Account is not currently open (for close).
    AccountNotOpen { account: String },
    /// The account was never opened (011 unit 3: an account record names
    /// one).
    NoSuchAccount { account: String },
    /// 011 unit 3c: an earlier `open` of an account dated on or after its
    /// first.
    OpenNotEarlier {
        account: String,
        opened_on: NaiveDate,
        date: NaiveDate,
    },
    /// 011 unit 3c: an earlier `open` of an account with a `close` dated
    /// before its first `open`.
    ClosedBeforeOpened {
        account: String,
        closed_on: NaiveDate,
        opened_on: NaiveDate,
    },
    /// §3.12: a resource limit was exceeded.
    ResourceLimitExceeded { message: String },
    /// Account name violates §2.3.
    InvalidAccountName { account: String },
    /// Currency code violates §2.3.
    InvalidCurrency { currency: String },
    /// Tag name violates §2.3.
    InvalidTag { tag: String },
    /// Link name violates §2.3.
    InvalidLink { link: String },
    /// Payee/narration contains control characters (H-8).
    InvalidInput { message: String },
    /// H-04: a date outside the range the `.bean` file grammar can re-parse.
    DateOutOfRange { date: NaiveDate },
    /// H-06: an `openledger-*` key in the economic body, where the envelope
    /// rules permit none (unknown at directive level, or any at posting level).
    BodyEnvelopeKey { key: String },
    /// T44: the append-only commit journal could not be read — it is over
    /// budget, or corrupt in a way a crash cannot produce. Fails closed.
    Journal { message: String },
    /// T44: a durable commit prepared earlier has not been finished or
    /// recovered yet.
    ///
    /// Unreachable when callers honour the single-writer contract documented on
    /// [`LedgerService::prepare_commit`]; it exists so a caller that violates it
    /// gets a loud refusal instead of an interleaved write.
    CommitInFlight,
    /// H-07 / H-12: a Lamport value that is not legal under
    /// [`lamport_value_is_legal`] (`value + 1 >= LAMPORT_CEILING`). Stamping or
    /// adopting it would take this node's clock outside the range every peer
    /// accepts, so the write is refused rather than made invisibly.
    ///
    /// `author` names the author whose directive carried the value this far,
    /// where it is known (always on adoption; on a stamp, the author of the
    /// highest-lamport directive this node holds), because the remedy is
    /// mesh-wide and starts with that author — see the `Display` text.
    LamportCeiling { next: u64, author: Option<String> },
    /// T63 / H-12: the adoption ratchet. Adopting this directive would advance
    /// this node's clock from `local` by more than [`MAXIMUM_LAMPORT_ADVANCE`] in
    /// one step. State-dependent — it is judged against this node's clock, and
    /// becomes acceptable once the clock has caught up through the intervening
    /// history — so it is never a permanent verdict on the directive. It is,
    /// however, a pure function of `(remote, local)`: while the clock has not
    /// moved past `remote − MAXIMUM_LAMPORT_ADVANCE` the verdict cannot change,
    /// which is what lets the node skip re-fetching it (T72 / L-69). Whether
    /// the clock CAN get there is a property of the history, not of this
    /// node — see [`check_lamport_advance`] and [`BOOTSTRAP_JOIN_REMEDY`].
    LamportAdvance {
        remote: u64,
        local: u64,
        author: Option<String>,
    },
    /// L-114 (decision (41) (b)): every signature this node checked failed —
    /// its signature domain or key differs from the history's — so a record it
    /// wrote now would be signed under the wrong domain, and at the next boot
    /// would verify and hide that verdict. Refused unless the operator set the
    /// override ([`LedgerService::set_write_despite_signature_verdict`]).
    SignatureVerdict { failed: usize },
    /// 014: no transaction has the txid an edit or a delete names.
    NoSuchTransaction { identifier: String },
    /// 014: the version an edit or a delete names was changed since; `current`
    /// is the entry's version now, none if it was deleted.
    NotCurrent { current: Option<String> },
    /// 014: the record an edit or a delete names can't be changed.
    NotEditable { reason: &'static str },
    /// 014: a `balance` assertion that passes now would fail after the change.
    BreaksBalanceAssertion { account: String, date: NaiveDate },
    /// 023: a write of this node's own dated on or before the closing date:
    /// `date` is the one it would add, change or take away.
    PeriodClosed {
        date: NaiveDate,
        closing_date: NaiveDate,
    },
    /// 014: an edit changes a total price (`@@`), which the API can't write.
    TotalPrice,
    /// 014: an append of the very content of an entry deleted since.
    EntryDeleted,
    /// 016: a restore of an entry that is in the books and not voided;
    /// `current` is its version now.
    NotRestorable { current: String },
    /// 016: an edit or a void of a voided entry.
    Voided,
    /// 016: a void of an entry from the bank feed.
    NotVoidable,
    /// 016 unit 4: no record held says it is of the batch an undo names.
    NoSuchBatch { batch: String },
    /// 014 unit 4a, said by the node for a delete an undo would make: the
    /// entry is from the bank feed, and no bank of this server maps its
    /// account, so its transaction couldn't go back to the bank inbox.
    BankNotConnected,
    /// 014 unit 4a: an edit of an entry from the bank feed changes its date,
    /// its bank link or its first line, the bank's. Since 018, any line that
    /// is a bank row's: its account, its amount, or what says it is one.
    BankLineChanged,
    /// 018: a bank row matched to an entry with no line on the row's
    /// account, of its amount and currency, that isn't a bank row's already.
    NoMatchingLine,
    /// 018 unit 2: a match taken off an entry that has no line the row was
    /// matched to: the row isn't on it, or the entry was booked from it.
    NotMatched,
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServiceError::Parse(errors) => {
                write!(formatter, "Parse errors: ")?;
                for (index, error) in errors.iter().enumerate() {
                    if index > 0 {
                        write!(formatter, "; ")?;
                    }
                    write!(formatter, "{error}")?;
                }
                Ok(())
            }
            ServiceError::Validation(error) => write!(formatter, "Validation: {error}"),
            ServiceError::Dag(error) => write!(formatter, "DAG: {error}"),
            ServiceError::Io(error) => write!(formatter, "IO: {error}"),
            ServiceError::AccountAlreadyOpen { account } => {
                write!(formatter, "Account {account} is already open")
            }
            ServiceError::AccountHasLaterTransactions {
                account,
                latest_date,
            } => {
                write!(
                    formatter,
                    "Cannot close {account}: has transactions as late as {latest_date}"
                )
            }
            ServiceError::AccountNotOpen { account } => {
                write!(formatter, "Account {account} is not open")
            }
            ServiceError::NoSuchAccount { account } => {
                write!(formatter, "Account {account} was never opened")
            }
            ServiceError::OpenNotEarlier {
                account,
                opened_on,
                date,
            } => {
                write!(
                    formatter,
                    "Account {account} is open from {opened_on}: an earlier opening needs a date before that, not {date}"
                )
            }
            ServiceError::ClosedBeforeOpened {
                account,
                closed_on,
                opened_on,
            } => {
                write!(
                    formatter,
                    "Account {account} has a close dated {closed_on}, before it was opened on {opened_on}: an earlier opening would leave it closed inside its history"
                )
            }
            ServiceError::ResourceLimitExceeded { message } => {
                write!(formatter, "Resource limit exceeded: {message}")
            }
            ServiceError::InvalidAccountName { account } => {
                write!(formatter, "Invalid account name: {account}")
            }
            ServiceError::InvalidCurrency { currency } => {
                write!(formatter, "Invalid currency: {currency}")
            }
            ServiceError::InvalidTag { tag } => write!(formatter, "Invalid tag: {tag}"),
            ServiceError::InvalidLink { link } => write!(formatter, "Invalid link: {link}"),
            ServiceError::InvalidInput { message } => write!(formatter, "{message}"),
            ServiceError::NoSuchTransaction { identifier } => {
                write!(formatter, "No transaction {identifier}")
            }
            ServiceError::NotCurrent { current: Some(_) } => {
                write!(formatter, "This entry was changed since: load it again")
            }
            ServiceError::NotCurrent { current: None } => {
                write!(formatter, "This entry was deleted")
            }
            ServiceError::NotEditable { reason } => write!(formatter, "{reason}"),
            ServiceError::BreaksBalanceAssertion { account, date } => write!(
                formatter,
                "The balance of {account} asserted on {date} would no longer be right"
            ),
            ServiceError::PeriodClosed { date, closing_date } => write!(
                formatter,
                "The books are closed through {closing_date}: nothing dated {date} can be added, changed or taken away until an admin reopens the period"
            ),
            ServiceError::TotalPrice => write!(
                formatter,
                "A line of this entry has a total price (`@@`), which an edit can only keep as it \
                 is, with its amount: delete the entry and enter it again"
            ),
            ServiceError::NotRestorable { .. } => write!(
                formatter,
                "This entry is in the books and not voided, so there is nothing to restore"
            ),
            ServiceError::Voided => write!(
                formatter,
                "This entry is voided: restore it before changing it"
            ),
            ServiceError::NoSuchBatch { batch } => write!(formatter, "No batch {batch}"),
            ServiceError::BankNotConnected => write!(
                formatter,
                "This entry is from the bank feed, and no bank of this server maps its bank's \
                 account now, so it couldn't go back to the bank inbox: map the account again"
            ),
            ServiceError::NotVoidable => write!(
                formatter,
                "An entry from the bank feed can't be voided: delete it, and its bank \
                 transaction goes back to the bank inbox"
            ),
            ServiceError::EntryDeleted => write!(
                formatter,
                "This very entry was entered before and deleted since: nothing was written"
            ),
            ServiceError::BankLineChanged => write!(
                formatter,
                "This entry is from the bank feed: it keeps its date, its bank link, and the \
                 bank's line first with its account and amount; change the other lines, the payee \
                 or the narration. One matched to a bank row keeps the matched line's account \
                 and amount, and may change its date"
            ),
            ServiceError::NotMatched => write!(
                formatter,
                "This bank row wasn't matched to this entry: it isn't on it, or the entry was \
                 booked from it, and is deleted to send the row back"
            ),
            ServiceError::NoMatchingLine => write!(
                formatter,
                "This entry has no line on the bank row's account, of its amount and currency, \
                 that isn't a bank row's already: a match needs one"
            ),
            ServiceError::DateOutOfRange { date } => {
                write!(
                    formatter,
                    "date '{date}' is outside the supported range 0001-01-01..9999-12-31"
                )
            }
            ServiceError::BodyEnvelopeKey { key } => {
                write!(
                    formatter,
                    "metadata key '{key}' is not an envelope key permitted in this position"
                )
            }
            ServiceError::Journal { message } => write!(formatter, "{message}"),
            ServiceError::CommitInFlight => {
                write!(formatter, "a durable ledger commit is already in flight")
            }
            ServiceError::LamportCeiling { next, author } => {
                write!(
                    formatter,
                    "openledger-lamport {next} is past the last legal value {} (ceiling \
                     {LAMPORT_CEILING}): a directive stamped there is refused by every \
                     peer, so this node will not author or adopt one. ",
                    LAMPORT_CEILING - 2
                )?;
                match author {
                    Some(author) => write!(
                        formatter,
                        "The clock was carried there by a directive from author {author}. "
                    )?,
                    None => write!(
                        formatter,
                        "The author that carried the clock there is unknown. "
                    )?,
                }
                write!(
                    formatter,
                    "Remedy, mesh-wide: remove that author from the allowlist on every node, \
                     then stop every node and remove the directive(s) carrying that \
                     openledger-lamport from each node's .bean — removing it on one node \
                     alone is undone by the next anti-entropy round from any peer that still \
                     holds it (H-12). Removing an author whose directives are already in the \
                     history has a second consequence: {BOOTSTRAP_JOIN_REMEDY}"
                )
            }
            ServiceError::SignatureVerdict { failed } => write!(
                formatter,
                "refused: every signature this node checked failed ({failed} of them), so its \
                 signature domain (p2p.meshId, or p2p.swarmTopic when meshId is unset) or its \
                 node key differs from the one the history was signed under. A record written \
                 now would be signed under the wrong domain, and at the next boot it would \
                 verify and hide that verdict. Fix the domain or the key and restart — the \
                 history loads again — or set signing.allowWritesWhenEverySignatureFails to \
                 write anyway (L-114)"
            ),
            ServiceError::LamportAdvance {
                remote,
                local,
                author,
            } => {
                let author = author.as_deref().unwrap_or("(unknown)");
                write!(
                    formatter,
                    "openledger-lamport {remote} from author {author} would advance this \
                     node's clock from {local} by more than {MAXIMUM_LAMPORT_ADVANCE} in one step; \
                     refused (H-12 adoption ratchet). Honest traffic advances clocks one step \
                     at a time, so this is either a peer jumping the mesh toward the Lamport \
                     ceiling or history this node has not caught up with yet. In the second \
                     case it is accepted once this node's clock has climbed to within \
                     {MAXIMUM_LAMPORT_ADVANCE} of it through the intervening directives — which \
                     never happens when the gap below it was made by a directive this node \
                     refuses, such as one from an author since removed from the allowlist. \
                     {BOOTSTRAP_JOIN_REMEDY}"
                )
            }
        }
    }
}

impl std::error::Error for ServiceError {}

impl ServiceError {
    /// §2.8 error code for GraphQL error extensions.
    pub fn error_code(&self) -> &'static str {
        match self {
            ServiceError::Parse(_) => "PARSE_ERROR",
            ServiceError::Validation(validation) => validation.error_code(),
            ServiceError::Dag(DagError::CycleDetected { .. }) => "CYCLE_DETECTED",
            ServiceError::Dag(DagError::MissingParent { .. }) => "MISSING_PARENT",
            // L-14: the acyclicity check gave up on a crafted parent graph. It
            // is a refusal to answer, not a proven cycle, so it gets its own
            // code rather than being reported as CYCLE_DETECTED.
            ServiceError::Dag(DagError::CycleCheckExhausted { .. }) => "CYCLE_CHECK_EXHAUSTED",
            ServiceError::Io(_) => "IO_ERROR",
            ServiceError::AccountAlreadyOpen { .. } => "ACCOUNT_ALREADY_OPEN",
            ServiceError::AccountHasLaterTransactions { .. } => "ACCOUNT_HAS_LATER_TRANSACTIONS",
            ServiceError::AccountNotOpen { .. } => "ACCOUNT_NOT_OPEN",
            ServiceError::NoSuchAccount { .. } => "NO_SUCH_ACCOUNT",
            ServiceError::OpenNotEarlier { .. } => "OPEN_NOT_EARLIER",
            ServiceError::ClosedBeforeOpened { .. } => "CLOSED_BEFORE_OPENED",
            ServiceError::ResourceLimitExceeded { .. } => "RESOURCE_LIMIT_EXCEEDED",
            ServiceError::InvalidAccountName { .. } => "INVALID_ACCOUNT_NAME",
            ServiceError::InvalidCurrency { .. } => "INVALID_CURRENCY",
            ServiceError::InvalidTag { .. } => "INVALID_TAG",
            ServiceError::InvalidLink { .. } => "INVALID_LINK",
            ServiceError::InvalidInput { .. } => "INVALID_INPUT",
            ServiceError::DateOutOfRange { .. } => "DATE_OUT_OF_RANGE",
            ServiceError::BodyEnvelopeKey { .. } => "BODY_ENVELOPE_KEY",
            ServiceError::Journal { .. } => "LEDGER_JOURNAL",
            ServiceError::CommitInFlight => "COMMIT_IN_FLIGHT",
            ServiceError::LamportCeiling { .. } => "LAMPORT_CEILING",
            ServiceError::LamportAdvance { .. } => "LAMPORT_ADVANCE",
            ServiceError::SignatureVerdict { .. } => "EVERY_SIGNATURE_FAILED",
            ServiceError::NoSuchTransaction { .. } => "NO_SUCH_TRANSACTION",
            ServiceError::NotCurrent { .. } => "NOT_CURRENT",
            ServiceError::NotEditable { .. } => "NOT_EDITABLE",
            ServiceError::BreaksBalanceAssertion { .. } => "BREAKS_BALANCE_ASSERTION",
            ServiceError::PeriodClosed { .. } => "PERIOD_CLOSED",
            ServiceError::TotalPrice => "TOTAL_PRICE",
            ServiceError::EntryDeleted => "ENTRY_DELETED",
            ServiceError::NotRestorable { .. } => "NOT_RESTORABLE",
            ServiceError::Voided => "VOIDED",
            ServiceError::NotVoidable => "NOT_VOIDABLE",
            ServiceError::NoSuchBatch { .. } => "NO_SUCH_BATCH",
            ServiceError::BankNotConnected => "BANK_NOT_CONNECTED",
            ServiceError::BankLineChanged => "BANK_LINE_CHANGED",
            ServiceError::NoMatchingLine => "NO_MATCHING_LINE",
            ServiceError::NotMatched => "NOT_MATCHED",
        }
    }
}

impl From<ValidationError> for ServiceError {
    fn from(error: ValidationError) -> Self {
        ServiceError::Validation(error)
    }
}

impl From<DagError> for ServiceError {
    fn from(error: DagError) -> Self {
        ServiceError::Dag(error)
    }
}

impl From<std::io::Error> for ServiceError {
    fn from(error: std::io::Error) -> Self {
        ServiceError::Io(error)
    }
}

impl From<crate::journal::JournalError> for ServiceError {
    fn from(journal_error: crate::journal::JournalError) -> Self {
        match journal_error {
            // An unreadable journal is an unreadable ledger: it is routed to the
            // same `Io` arm the `.bean` uses so the L-13 reload path and the
            // GraphQL error mapping (which redacts paths, L3) treat it alike.
            crate::journal::JournalError::Io(error) => ServiceError::Io(error),
            other => ServiceError::Journal {
                message: other.to_string(),
            },
        }
    }
}
