//! Bank statements a person uploads (`docs/build-log/017-imports`, unit 5a).
//!
//! A statement's rows wait in the bank inbox beside a bank feed's, for a
//! ledger account and not for a bank's. They are kept in a file of their own
//! ([`crate::bank_inbox::STATEMENT_INBOX_FILE`]), beside the books, on the
//! server the statement was sent to, by the bank inbox's own store. Every
//! ledger has one, with Plaid or without.
//!
//! The file is read for each call and written back by it, under one lock a
//! ledger's folder, so nothing of it is held between calls. A ledger that
//! stops closes them ([`Statements::close`]): the call in hand ends first
//! and none begins after, so a start-over, which moves the file away with
//! the books, moves one that no call will write back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use sha2::{Digest, Sha256};

use crate::bank_inbox::{
    BankInbox, InboxContents, InboxError, InboxTransaction, StatementRowRecord, StatementUpload,
};

/// One lock a ledger's folder, holding whether the ledger was stopped: see
/// [`Statements::open`] and [`Statements::close`].
static CHANGING: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<bool>>>>> =
    LazyLock::new(Mutex::default);

/// Why a ledger's statement rows couldn't be read or changed.
#[derive(Debug)]
pub(crate) enum StatementsError {
    /// The ledger is stopping, or stopped: its files may be moved away.
    Stopping,
    Store(InboxError),
}

impl From<InboxError> for StatementsError {
    fn from(error: InboxError) -> Self {
        StatementsError::Store(error)
    }
}

/// The statement rows of one ledger.
#[derive(Debug, Clone)]
pub(crate) struct Statements {
    folder: PathBuf,
}

/// A ledger's statement rows, read and held: no other call reads or changes
/// them until this is dropped.
pub(crate) struct OpenStatements {
    _changing: tokio::sync::OwnedMutexGuard<bool>,
    pub inbox: BankInbox,
}

impl Statements {
    /// Wait for the call that holds them, then refuse every later one: the
    /// ledger is stopping, and a start-over may move its files away. A call
    /// that read the file before the move would otherwise write it back.
    pub(crate) async fn close(&self) {
        *self.lock().lock().await = true;
    }

    /// Take them again: the ledger is started.
    pub(crate) async fn reopen(&self) {
        *self.lock().lock().await = false;
    }

    /// The statement rows of the ledger whose file is `ledger_file`.
    pub(crate) fn beside(ledger_file: &Path) -> Self {
        let folder = ledger_file.parent().unwrap_or_else(|| Path::new("."));
        Statements {
            folder: folder.to_owned(),
        }
    }

    fn lock(&self) -> Arc<tokio::sync::Mutex<bool>> {
        let mut locks = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(locks.entry(self.folder.clone()).or_default())
    }

    /// Read them, and hold them. Taken after a bank feed's inbox when a call
    /// needs both, and before any lock of the ledger's. Refused once the
    /// ledger is stopped ([`Self::close`]).
    pub(crate) async fn open(&self) -> Result<OpenStatements, StatementsError> {
        let changing = self.lock().lock_owned().await;
        if *changing {
            return Err(StatementsError::Stopping);
        }
        let inbox = BankInbox::open_statements(&self.folder)?;
        Ok(OpenStatements {
            _changing: changing,
            inbox,
        })
    }
}

/// A row of a statement, as a person's app read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatementRow {
    pub date: chrono::NaiveDate,
    /// As the bank account's line will carry it: money out is negative.
    pub amount: rust_decimal::Decimal,
    pub currency: String,
    pub description: Option<String>,
    pub payee: Option<String>,
    /// The bank's own id for it, when the statement has one (an OFX
    /// `FITID`).
    pub bank_identifier: Option<String>,
}

impl StatementRow {
    /// What a later upload knows this row by: the bank's id for it, or
    /// failing that what it says.
    fn known_by(&self) -> String {
        if let Some(bank_identifier) = &self.bank_identifier {
            return format!("id:{bank_identifier}");
        }
        let mut said = Sha256::new();
        let amount = self.amount.normalize().to_string();
        let description = self.description.as_deref().unwrap_or_default();
        let payee = self.payee.as_deref().unwrap_or_default();
        for part in [
            self.date.to_string().as_str(),
            amount.as_str(),
            self.currency.as_str(),
            description,
            payee,
        ] {
            said.update(part.as_bytes());
            said.update([0x1f]);
        }
        format!("is:{}", hex::encode(said.finalize()))
    }
}

/// Why a statement wasn't taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    /// No such upload of that account to go on with.
    NoSuchUpload,
}

/// Who uploads a statement, for which account, and under what name.
pub(crate) struct Uploading<'a> {
    pub ledger_account: &'a str,
    pub name: &'a str,
    pub by: Option<&'a str>,
    pub at: &'a str,
    /// The upload this call goes on with; none: a new one, under `fresh`.
    pub going_on: Option<&'a str>,
    pub fresh: &'a str,
    /// The call's number among the upload's, when its sender gives one: a
    /// number the upload has had is a call sent again, and takes nothing.
    pub part: Option<u32>,
}

/// Take `rows` into `contents` as (or into) an upload: its place among
/// [`InboxContents::uploads`].
///
/// A row the account's statements already have is not taken again: it is
/// that row, and now this upload's too. With the bank's id for it, any row
/// of that id is the one. Without, rows alike are as many payments: each row
/// of this upload is the next such row of the account that isn't this
/// upload's yet, and a new one once there is none. So of three rows alike
/// for an account that has one, two are new; the same statement again adds
/// nothing; and it makes no difference in how many calls a statement comes,
/// nor what other statement came between them. Each new row waits under the
/// id `identifiers` gives next.
pub(crate) fn take(
    contents: &mut InboxContents,
    uploading: &Uploading<'_>,
    rows: Vec<StatementRow>,
    mut identifiers: impl FnMut() -> String,
) -> Result<usize, Refused> {
    let place = match uploading.going_on {
        Some(identifier) => {
            let mut uploads = contents.uploads.iter();
            let found = uploads.position(|upload| {
                upload.identifier == identifier && upload.ledger_account == uploading.ledger_account
            });
            found.ok_or(Refused::NoSuchUpload)?
        }
        None => {
            contents.uploads.push(StatementUpload {
                identifier: uploading.fresh.to_owned(),
                ledger_account: uploading.ledger_account.to_owned(),
                name: uploading.name.to_owned(),
                by: uploading.by.map(str::to_owned),
                at: uploading.at.to_owned(),
                sent: 0,
                added: 0,
                skipped: 0,
                parts: Vec::new(),
            });
            contents.uploads.len() - 1
        }
    };
    // A call sent again, its answer lost on the way: taken already.
    if let Some(part) = uploading.part {
        if contents.uploads[place].parts.contains(&part) {
            return Ok(place);
        }
        contents.uploads[place].parts.push(part);
    }
    let upload = contents.uploads[place].identifier.clone();
    // The account's rows by what each is known by, in the order they came.
    let mut known: HashMap<String, Vec<usize>> = HashMap::new();
    for (record, row) in contents.statement_rows.iter().enumerate() {
        if row.ledger_account == uploading.ledger_account {
            known.entry(row.known_by.clone()).or_default().push(record);
        }
    }
    for row in rows {
        let known_by = row.known_by();
        let alike = known.entry(known_by.clone()).or_default();
        let records = &mut contents.statement_rows;
        // The bank's id names one transaction, in this upload too.
        let had = if row.bank_identifier.is_some() {
            alike.first().copied()
        } else {
            // Of the rows alike that aren't this upload's yet, one booked or
            // ignored before one that waits: the books, or a person, have
            // that payment, whichever of the rows alike it was.
            let waiting = &contents.waiting;
            let free = |record: &usize| !records[*record].uploads.contains(&upload);
            let settled = |record: &usize| !waiting.contains_key(&records[*record].identifier);
            let others = || alike.iter().copied().filter(free);
            others().find(settled).or_else(|| others().next())
        };
        contents.uploads[place].sent += 1;
        if let Some(record) = had {
            contents.uploads[place].skipped += 1;
            let row = &mut records[record];
            if !row.uploads.contains(&upload) {
                row.uploads.push(upload.clone());
            }
            if row.uploads.len() == 1 {
                // It was nobody's: this upload's now, where it is shown.
                let ignored = contents.ignored.get_mut(&row.identifier);
                let ignored = ignored.and_then(|ignored| ignored.transaction.as_mut());
                let shown = contents.waiting.get_mut(&row.identifier).or(ignored);
                if let Some(shown) = shown {
                    shown.upload = Some(upload.clone());
                }
            }
            continue;
        }
        contents.uploads[place].added += 1;
        let identifier = identifiers();
        alike.push(records.len());
        records.push(StatementRowRecord {
            identifier: identifier.clone(),
            ledger_account: uploading.ledger_account.to_owned(),
            known_by,
            uploads: vec![upload.clone()],
        });
        contents.waiting.insert(
            identifier.clone(),
            InboxTransaction {
                transaction_identifier: identifier,
                item_identifier: String::new(),
                account_identifier: String::new(),
                date: row.date,
                amount: row.amount,
                currency: row.currency,
                payee: row.payee,
                description: row.description,
                category: None,
                fetched_at: uploading.at.to_owned(),
                ledger_account: Some(uploading.ledger_account.to_owned()),
                upload: Some(upload.clone()),
            },
        );
    }
    Ok(place)
}

/// Take the upload `identifier` back out: how many rows left the inbox;
/// none: no such upload.
///
/// A row leaves only if no other upload has it and it still waits. One
/// another upload has stays, as that upload's; one booked or ignored since
/// stays as it is, and still counts against a later upload. The upload
/// itself is gone: it is listed no more, and can't be gone on with.
pub(crate) fn remove(contents: &mut InboxContents, identifier: &str) -> Option<usize> {
    let mut uploads = contents.uploads.iter();
    let place = uploads.position(|upload| upload.identifier == identifier)?;
    contents.uploads.remove(place);
    let mut left = 0;
    let waiting = &mut contents.waiting;
    let ignored = &mut contents.ignored;
    contents.statement_rows.retain_mut(|row| {
        let before = row.uploads.len();
        row.uploads.retain(|upload| upload != identifier);
        if row.uploads.len() == before {
            return true;
        }
        // It is the next upload's now, or nobody's.
        let now_of = row.uploads.first().cloned();
        if let Some(waits) = waiting.get_mut(&row.identifier) {
            if now_of.is_none() {
                waiting.remove(&row.identifier);
                left += 1;
                return false;
            }
            waits.upload = now_of;
        } else if let Some(kept) = ignored.get_mut(&row.identifier) {
            if let Some(transaction) = kept.transaction.as_mut() {
                transaction.upload = now_of;
            }
        }
        true
    });
    Some(left)
}

/// How many rows of the upload `upload` still wait in `contents`: its own,
/// and those it shares with another.
pub(crate) fn waiting_of(contents: &InboxContents, upload: &StatementUpload) -> usize {
    let rows = contents.statement_rows.iter();
    let its = rows.filter(|row| row.uploads.contains(&upload.identifier));
    its.filter(|row| contents.waiting.contains_key(&row.identifier))
        .count()
}

#[cfg(test)]
mod tests {
    use rust_decimal_macros::dec;

    use super::*;

    fn row(day: u32, amount: rust_decimal::Decimal, description: &str) -> StatementRow {
        StatementRow {
            date: chrono::NaiveDate::from_ymd_opt(2026, 3, day).expect("a date"),
            amount,
            currency: "USD".to_owned(),
            description: Some(description.to_owned()),
            payee: None,
            bank_identifier: None,
        }
    }

    /// Upload `rows`: how many rows the upload has brought and skipped in
    /// all.
    fn upload(
        contents: &mut InboxContents,
        account: &str,
        fresh: &str,
        going_on: Option<&str>,
        rows: Vec<StatementRow>,
    ) -> Result<(usize, usize), Refused> {
        let uploading = Uploading {
            ledger_account: account,
            name: "march.csv",
            by: Some("u_ana"),
            at: "2026-04-01T09:00:00Z",
            going_on,
            fresh,
            part: None,
        };
        let mut next = contents.statement_rows.len();
        let place = take(contents, &uploading, rows, || {
            next += 1;
            format!("{fresh}-{next}")
        })?;
        let upload = &contents.uploads[place];
        Ok((upload.added, upload.skipped))
    }

    /// A statement's rows wait for its account; a row the account's
    /// statements have is not taken again, copy for copy, and rows alike in
    /// one statement are as many payments. The bank's id for a row names one
    /// transaction whatever the row says. Another account's statements
    /// don't count. A statement comes in as many calls as it likes, whatever
    /// came between them. An upload taken back out takes only the rows no
    /// other upload has, and only those still waiting: one booked since
    /// still counts.
    ///
    /// Bug-catch: IM-R69 (a row the account has taken again), IM-R70 (two
    /// rows alike in one statement taken as one), IM-R71 (another account's
    /// statement counted), IM-R72 (a bank's id not known again), IM-R73 (an
    /// upload not noted on a row it shares), IM-R74
    /// (an upload taken out still counted), IM-R75 (a booked row forgotten
    /// with its upload), IM-R86 (a row another upload has leaves with the
    /// first), IM-R87 (a row left to another upload still says the first's).
    #[test]
    fn a_statements_rows_are_taken_once() {
        const BANK: &str = "Assets:Bank";
        let mut contents = InboxContents::default();
        let coffee = || row(3, dec!(-4.50), "COFFEE");
        let rent = || row(1, dec!(-900), "RENT");
        // Two coffees on one day are two payments.
        let first = upload(
            &mut contents,
            BANK,
            "a",
            None,
            vec![coffee(), coffee(), rent()],
        );
        assert_eq!(first, Ok((3, 0)));
        assert_eq!(contents.waiting.len(), 3);
        let waits = contents.waiting.values().next().expect("a row");
        assert_eq!(waits.ledger_account.as_deref(), Some(BANK));
        assert_eq!(waits.upload.as_deref(), Some("a"));

        // The next statement overlaps: of three coffees one is new; the
        // amount written otherwise is the same row.
        let again = vec![coffee(), row(3, dec!(-4.5), "COFFEE"), coffee(), rent()];
        assert_eq!(upload(&mut contents, BANK, "b", None, again), Ok((1, 3)));
        assert_eq!(contents.waiting.len(), 4);
        // Another account has had none of them.
        let other = upload(&mut contents, "Assets:Savings", "c", None, vec![rent()]);
        assert_eq!(other, Ok((1, 0)));

        // The bank's id: known again whatever the row says, and once in
        // one statement.
        let numbered = |description: &str| StatementRow {
            bank_identifier: Some("F1".to_owned()),
            ..row(9, dec!(-1), description)
        };
        let with_bank_identifiers = vec![numbered("A"), numbered("B")];
        let once = upload(&mut contents, BANK, "d", None, with_bank_identifiers);
        assert_eq!(once, Ok((1, 1)));
        let known = upload(&mut contents, BANK, "e", None, vec![numbered("C")]);
        assert_eq!(known, Ok((0, 1)));
        assert_eq!(remove(&mut contents, "e"), Some(0));
        assert_eq!(remove(&mut contents, "d"), Some(1));

        // A statement in two calls, another's between them: each has two
        // coffees, and two wait.
        let mut two = InboxContents::default();
        assert_eq!(
            upload(&mut two, BANK, "u", None, vec![coffee()]),
            Ok((1, 0))
        );
        let between = upload(&mut two, BANK, "v", None, vec![coffee(), coffee()]);
        assert_eq!(between, Ok((1, 1)));
        let rest = upload(&mut two, BANK, "u", Some("u"), vec![coffee()]);
        assert_eq!((rest, two.waiting.len()), (Ok((1, 1)), 2));
        // And a third coffee in a third call is a third.
        let third = upload(&mut two, BANK, "u", Some("u"), vec![coffee()]);
        assert_eq!((third, two.waiting.len()), (Ok((2, 1)), 3));
        let nowhere = upload(&mut two, BANK, "x", Some("zz"), vec![coffee()]);
        assert_eq!(nowhere, Err(Refused::NoSuchUpload));
        let elsewhere = upload(&mut two, "Assets:Savings", "x", Some("u"), vec![coffee()]);
        assert_eq!(elsewhere, Err(Refused::NoSuchUpload));

        // Taken back out. `a`'s rows are all `b`'s too: none leaves, and
        // each is `b`'s now. `b`'s third coffee is booked meanwhile (gone
        // from the inbox).
        let third_coffee = contents.statement_rows[3].identifier.clone();
        assert_eq!(contents.statement_rows[3].uploads, ["b"]);
        contents.waiting.remove(&third_coffee);
        let before = contents.waiting.len();
        assert_eq!(waiting_of(&contents, &contents.uploads[0]), 3);
        assert_eq!(remove(&mut contents, "a"), Some(0));
        assert_eq!(contents.waiting.len(), before);
        let first_coffee = &contents.statement_rows[0].identifier;
        assert_eq!(contents.waiting[first_coffee].upload.as_deref(), Some("b"));
        assert_eq!(remove(&mut contents, "zz"), None);
        // `b` out: its three rows that wait leave; the booked one is
        // remembered, and counts when the statement is sent again.
        assert_eq!(remove(&mut contents, "b"), Some(3));
        let sent_again = vec![coffee(), coffee(), coffee(), rent()];
        assert_eq!(
            upload(&mut contents, BANK, "f", None, sent_again),
            Ok((3, 1))
        );
    }

    /// Of two rows alike, a later statement's one row is the one booked,
    /// whichever that was, so nothing of it waits. A row whose uploads were
    /// all taken out is the next upload's that has it. A call sent again
    /// under its number takes nothing.
    ///
    /// Bug-catch: IM-R93 (a row that waits taken for the one booked), IM-R94
    /// (a call sent again taken again), IM-R95 (a row nobody's stays
    /// nobody's).
    #[test]
    fn a_row_booked_counts_before_one_that_waits() {
        const BANK: &str = "Assets:Bank";
        let coffee = || row(3, dec!(-4.50), "COFFEE");
        for booked in [0, 1] {
            let mut contents = InboxContents::default();
            upload(&mut contents, BANK, "a", None, vec![coffee(), coffee()]).expect("taken");
            let gone = contents.statement_rows[booked].identifier.clone();
            contents.waiting.remove(&gone);
            let later = upload(&mut contents, BANK, "c", None, vec![coffee()]);
            assert_eq!(later, Ok((0, 1)));
            assert_eq!(contents.statement_rows[booked].uploads, ["a", "c"]);
            // `a` out: the coffee that waited was its alone.
            assert_eq!(remove(&mut contents, "a"), Some(1), "booked: {booked}");
            assert!(contents.waiting.is_empty());
        }

        // Ignored, then its upload taken out: nobody's, until an upload
        // has it again.
        let mut contents = InboxContents::default();
        upload(&mut contents, BANK, "a", None, vec![coffee()]).expect("taken");
        let identifier = contents.statement_rows[0].identifier.clone();
        let waited = contents.waiting.remove(&identifier).expect("it waited");
        let ignored = crate::bank_inbox::IgnoredTransaction {
            item_identifier: String::new(),
            at: "2026-04-02T09:00:00Z".to_owned(),
            by: "u_ana".to_owned(),
            reason: None,
            transaction: Some(waited),
        };
        contents.ignored.insert(identifier.clone(), ignored);
        assert_eq!(remove(&mut contents, "a"), Some(0));
        let of = |contents: &InboxContents| {
            let kept = contents.ignored[&identifier].transaction.as_ref();
            kept.and_then(|transaction| transaction.upload.clone())
        };
        assert_eq!(of(&contents), None);
        assert_eq!(
            upload(&mut contents, BANK, "d", None, vec![coffee()]),
            Ok((0, 1))
        );
        assert_eq!(of(&contents).as_deref(), Some("d"));

        // A call sent again under its number.
        let mut contents = InboxContents::default();
        let part = |contents: &mut InboxContents, going_on: Option<&str>, part: u32| {
            let uploading = Uploading {
                ledger_account: BANK,
                name: "march.csv",
                by: None,
                at: "2026-04-01T09:00:00Z",
                going_on,
                fresh: "u",
                part: Some(part),
            };
            let mut next = contents.statement_rows.len();
            let place = take(contents, &uploading, vec![coffee()], || {
                next += 1;
                format!("u-{next}")
            });
            let upload = &contents.uploads[place.expect("taken")];
            (upload.sent, upload.added)
        };
        assert_eq!(part(&mut contents, None, 0), (1, 1));
        assert_eq!(part(&mut contents, Some("u"), 1), (2, 2));
        assert_eq!(part(&mut contents, Some("u"), 1), (2, 2));
        assert_eq!(part(&mut contents, Some("u"), 2), (3, 3));
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    /// A stopped ledger's statement rows are not read or changed, so a
    /// start-over moves a file no call will write back; the stop waits for
    /// the call that holds them. Started again, they are taken again.
    ///
    /// Bug-catch: IM-R89 (a stopped ledger's statement rows still written),
    /// IM-R90 (a stop that doesn't wait for the call in hand).
    #[tokio::test]
    async fn a_stopped_ledgers_statements_are_left_alone() {
        let folder = tempfile::tempdir().expect("a folder");
        let statements = Statements::beside(&folder.path().join("ledger.bean"));
        let held = statements.open().await.expect("open");
        let short = std::time::Duration::from_millis(50);
        let stopping = tokio::time::timeout(short, statements.close()).await;
        assert!(stopping.is_err(), "a stop didn't wait for the call in hand");
        drop(held);
        statements.close().await;
        let refused = statements.open().await;
        assert!(
            matches!(refused, Err(StatementsError::Stopping)),
            "a stopped ledger's statements were opened"
        );
        statements.reopen().await;
        assert!(statements.open().await.is_ok());
    }
}
