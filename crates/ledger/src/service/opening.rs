//! Opening many accounts in one call, with their first entries
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 27): all or none.

use super::*;
use crate::model::Open;

/// The most accounts one call opens, and the most entries it writes.
pub const MAXIMUM_ACCOUNTS_OPENED: usize = 500;

/// An account to open, as [`LedgerService::open_account_staged_by`] takes
/// one, with the entries to write if this call opens it.
#[derive(Debug, Clone)]
pub struct AccountToOpen {
    pub name: String,
    pub date: NaiveDate,
    pub currencies: Vec<String>,
    /// Its own metadata, which the node has checked a client may write.
    pub fields: Metadata,
    /// Entries of its own: an opening balance, say.
    pub entries: Vec<(TransactionInput, EntryMetadata)>,
}

/// Who opens the accounts and when, and what the records need of the node.
pub struct AccountsWriter<'a> {
    /// The person, as for an entry; none for the operator.
    pub entered_by: Option<&'a str>,
    /// The time the entries are entered at, in UTC.
    pub entered_at: &'a str,
    /// Refuses what doesn't fit in the ledger.
    pub fits: &'a mut dyn FnMut(&[Directive]) -> Result<(), ServiceError>,
    /// Signs a record, given its txid, parents, Lamport time and whether it
    /// is a transaction.
    pub sign: &'a dyn Fn(&str, &str, &str, bool) -> Option<String>,
}

/// Why a call opened nothing: the account at `place` is refused, or its
/// entry at `entry`; with no place, what the call comes to.
#[derive(Debug)]
pub struct OpeningRefusal {
    pub place: Option<usize>,
    pub entry: Option<usize>,
    pub error: ServiceError,
}

/// What a call to open accounts did.
#[derive(Debug, Default)]
pub struct AccountsOpened {
    /// The places of the accounts opened, in the order sent.
    pub opened: Vec<usize>,
    /// The places of the accounts the books had already, each with whether
    /// it is closed now. Neither they nor their entries are written.
    pub skipped: Vec<(usize, bool)>,
    /// Every refusal. With any, nothing was written.
    pub refused: Vec<OpeningRefusal>,
    /// The records written, in the order peers need them.
    pub written: Vec<String>,
    /// The entries written, in the order sent: not one the books held
    /// already.
    pub entries: Vec<String>,
}

impl LedgerService {
    /// Open every one of `accounts` the books don't have, and write its
    /// entries, or nothing (011 unit 27), in memory only. Every account and
    /// every entry is checked first, the entries against the accounts as they
    /// would be with all of them open; then what they come to against the
    /// room left; and only then is anything staged. With `stages` false
    /// nothing is staged whatever the answer: for a caller that refuses an
    /// account itself and still owes every other refusal.
    ///
    /// An error is a failure while staging, which shouldn't happen:
    /// everything staged and not yet committed is then taken back.
    pub fn open_accounts_staged(
        &mut self,
        accounts: Vec<AccountToOpen>,
        writer: AccountsWriter<'_>,
        stages: bool,
    ) -> Result<AccountsOpened, ServiceError> {
        let entries: usize = accounts.iter().map(|account| account.entries.len()).sum();
        if accounts.len() > MAXIMUM_ACCOUNTS_OPENED || entries > MAXIMUM_ACCOUNTS_OPENED {
            return Err(ServiceError::InvalidInput {
                message: format!(
                    "at most {MAXIMUM_ACCOUNTS_OPENED} accounts and {MAXIMUM_ACCOUNTS_OPENED} \
                     entries a call; this one has {} and {entries}",
                    accounts.len()
                ),
            });
        }
        let mut outcome = AccountsOpened::default();
        let entered = Entered {
            by: writer.entered_by,
            at: Some(writer.entered_at),
        };
        // The books' accounts with those of the call open too.
        let mut with_them = self.accounts.clone();
        let mut names = HashSet::new();
        let mut records = Vec::new();
        // The accounts whose entries are judged: all but those skipped.
        let mut judged_places = Vec::new();
        for (place, account) in accounts.iter().enumerate() {
            let twice = !names.insert(account.name.as_str());
            let judged = if twice {
                Err(ServiceError::InvalidInput {
                    message: format!("{} is named twice in the call", account.name),
                })
            } else {
                self.open_as_it_would_be(account, writer.entered_by)
            };
            match judged {
                Err(error) => {
                    // Its entries, and the others' that use it, are judged as
                    // if it would open once put right: one refusal, not one
                    // for every entry that names it.
                    let named = validate_account_name(&account.name).is_ok();
                    let dated = validate_ledger_date(account.date).is_ok();
                    let new = self.accounts.first_opening(&account.name).is_none();
                    if named && dated && new && !twice {
                        let open = Open {
                            date: account.date,
                            account: account.name.clone(),
                            currencies: Vec::new(),
                            metadata: Metadata::new(),
                        };
                        let identifier = compute_content_identifier(&Directive::Open(open.clone()));
                        with_them.record_open(&open, &identifier);
                    }
                    judged_places.push(place);
                    outcome.refused.push(OpeningRefusal {
                        place: Some(place),
                        entry: None,
                        error,
                    });
                }
                Ok(None) => {
                    let closed = !self.accounts.is_open(&account.name);
                    outcome.skipped.push((place, closed));
                }
                Ok(Some(open)) => {
                    let directive = Directive::Open(open);
                    let identifier = compute_content_identifier(&directive);
                    if let Directive::Open(open) = &directive {
                        with_them.record_open(open, &identifier);
                    }
                    records.push(directive);
                    judged_places.push(place);
                    outcome.opened.push(place);
                }
            }
        }
        // Each entry of an account this call would open, as it would be
        // entered.
        for &place in &judged_places {
            for (entry, (input, own)) in accounts[place].entries.iter().enumerate() {
                let resolved = Self::own_transaction(input.clone(), own.clone(), entered)
                    .and_then(|entry| self.resolve_own_transaction_on(entry, &with_them))
                    .and_then(|entry| {
                        // The very entry, held and no longer in the books:
                        // refused now, as entering it would be.
                        let held = self.held_entry(&entry);
                        match held.map(|held| (held, self.read_model.current_version(held))) {
                            Some((held, Some(current))) if current != held => {
                                Err(ServiceError::NotCurrent {
                                    current: Some(current.to_owned()),
                                })
                            }
                            Some((_, None)) => Err(ServiceError::EntryDeleted),
                            _ => Ok(entry),
                        }
                    });
                match resolved {
                    Ok(resolved) => records.push(Directive::Transaction(resolved)),
                    Err(error) => outcome.refused.push(OpeningRefusal {
                        place: Some(place),
                        entry: Some(entry),
                        error,
                    }),
                }
            }
        }
        outcome
            .refused
            .sort_by_key(|refusal| (refusal.place, refusal.entry));
        if !outcome.refused.is_empty() || !stages {
            outcome.opened.clear();
            return Ok(outcome);
        }
        let steps = u64::try_from(records.len()).unwrap_or(u64::MAX);
        // The room left, the clock's ceiling, and whether this node may
        // write at all (`next_stamp`): what staging would refuse for.
        let fits = (writer.fits)(&records)
            .and_then(|()| self.stamp_in(steps).map(|_| ()))
            .and_then(|()| self.next_stamp().map(|_| ()));
        if let Err(error) = fits {
            outcome.opened.clear();
            outcome.refused.push(OpeningRefusal {
                place: None,
                entry: None,
                error,
            });
            return Ok(outcome);
        }
        // The accounts first, so every entry finds its accounts open.
        let opened = outcome.opened.clone();
        let mut accounts: Vec<Option<AccountToOpen>> = accounts.into_iter().map(Some).collect();
        let mut to_enter = Vec::new();
        let staged = (|| {
            for place in opened {
                let Some(account) = accounts[place].take() else {
                    continue;
                };
                let written = self.open_account_staged_by(
                    account.name,
                    account.date,
                    account.currencies,
                    account.fields,
                    writer.entered_by,
                    |identifier, parents, lamport| {
                        (writer.sign)(identifier, parents, lamport, false)
                    },
                )?;
                outcome.written.push(written);
                to_enter.extend(account.entries);
            }
            for (input, own) in to_enter {
                let written = self.append_transaction_staged_with(
                    input,
                    own,
                    entered,
                    |identifier, parents, lamport| {
                        (writer.sign)(identifier, parents, lamport, true)
                    },
                )?;
                // One the books hold already, or sent twice, is written once.
                if !written.already_existed {
                    outcome.written.push(written.transaction_identifier.clone());
                    outcome.entries.push(written.transaction_identifier);
                }
            }
            Ok(())
        })();
        if let Err(error) = staged {
            self.discard_staged_writes();
            return Err(error);
        }
        Ok(outcome)
    }

    /// The `open` this call would write for `account`, checked as
    /// [`Self::open_account_staged_by`] checks one, with no envelope; none
    /// for a name the books have already, open or closed.
    pub(super) fn open_as_it_would_be(
        &self,
        account: &AccountToOpen,
        entered_by: Option<&str>,
    ) -> Result<Option<Open>, ServiceError> {
        let mut metadata = entered_by_metadata(entered_by)?;
        add_own_keys(&mut metadata, account.fields.clone())?;
        validate_account_name(&account.name).map_err(|_| ServiceError::InvalidAccountName {
            account: account.name.clone(),
        })?;
        validate_ledger_date(account.date)?;
        for currency in &account.currencies {
            validate_currency(currency).map_err(|_| ServiceError::InvalidCurrency {
                currency: currency.clone(),
            })?;
        }
        if self.accounts.first_opening(&account.name).is_some() {
            return Ok(None);
        }
        // 023: an account opened in a closed period.
        self.refuse_if_closed(account.date)?;
        let directive = Directive::Open(Open {
            date: account.date,
            account: account.name.clone(),
            currencies: account.currencies.clone(),
            metadata,
        });
        validate_body_strings(&directive)?;
        enforce_resource_limits_as_stamped(&directive, self.stamps_format())?;
        enforce_economic_bean_limit(&directive)?;
        let Directive::Open(open) = directive else {
            unreachable!("constructed as an open directly above")
        };
        Ok(Some(open))
    }
}
