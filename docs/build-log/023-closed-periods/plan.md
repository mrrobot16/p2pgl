# Plan: closed periods (from intent.md, 2026-12-29)

Status: approved (2026-12-29).

## The record
`YYYY-MM-DD event "openledger-books-closed" "through 2026-11-30"`, dated
the day it is written, with keys `closed-through` (the date, or empty:
the closing date taken off), `by`, `at`, `order` and a nonce. `order` is
stamped as a cleared mark's is (`next_stamp`, past every record held), so
the id covers it. Signed and sent to every server as any record; a server
on 0.11.0 keeps it and passes it on, as it does 019's and 020's.

## The rule
- **The closing date** is the one the record of the highest order names,
  ties by id; none, or the latest empty, means every period is open. It
  is folded in `ReadModel::index_directive`, so own writes, peers and
  boot all take it, in any order of arrival.
- **A date past the day after the record's own is not taken** (M-09): a
  record, sent or typed, that closes through a day later than the day
  after the one it is dated is passed over by every server, so no record
  can shut days not yet come. `setClosingDate` refuses such a date
  (`CLOSING_DATE_IN_THE_FUTURE`): "today" is the server's day in UTC, and
  tomorrow is let through, as `reconcileAccount`'s
  `STATEMENT_IN_THE_FUTURE` does, for a bookkeeper whose day is ahead of
  UTC; the record is dated the UTC day, so the fold takes what the call
  took. An admin's later record always comes after, and so wins.
- **What is held to it:** this server's own writes only, at the points
  where each is judged, so a batch's answer names each refused item:
  - the new version's date, in `resolve_own_transaction_on`
    (authoring.rs): append, an edit, a void, a restore, a match or
    unmatch, a bank row booked or posted again, an import's entries, the
    entries of `openAccounts`;
  - the old version's date, in `reversal()` (correcting.rs): a delete and
    the old side of every edit;
  - an account's `open` (`open_as_it_would_be`, `open_account_staged_by`,
    `open_account_earlier_staged_by`) and `close` (`close_account_staged_by`);
  - a bank row's own date when matched (`match_one`), since the entry
    keeps its date and the row's goes into `bank-date`.
  A peer's entry, the `.bean` at boot or adopted while running, and a
  record let out of quarantine are never held to it.
- **Not held:** cleared marks, reconciliations, their undos and
  set-backs; every other `event`; starting over and restoring an archive
  (below). No API writes a `balance` line; one typed or sent is data.
- **`PERIOD_CLOSED`**, with nothing written: as a call's error with
  `extensions.closingDate`, and in a batch's answer on each refused item,
  with a new `closingDate` field beside `assertionDate`: `TransactionChangeResult`,
  `TransactionDeletion`, `BankBooking`, `BankUnmatch`, `RefusedChange`,
  `RefusedAccount`, `RefusedLine`. `syncBank` takes it as an entry's
  refusal (`ENTRY_REFUSALS`): the feed's row waits and the sync goes on.

## Exceptions to the closing date
A change is an exception when it is dated on or before the closing date
that was in force when it was written: of the closing records whose `at`
is at or before the change's `at` (`entered-at` of the version, a delete's
or a void's own time), the one of highest order. Every server works it out
the same from the records. A change is a version added, edited, voided,
restored or deleted (014's history kinds), an account opened or closed,
or a `balance` line, each dated in the period. They come from a server
that was apart, or from an admin's reopening. A change without `at` (typed
by hand) is never one.

## The API
```graphql
# Query, any key. Light.
closingDate: Date                       # null: every period open
closingDateHistory: [ClosingDateChange!]!   # every move, the latest first
closedPeriodExceptionCount: Int!
# Heavy, any key:
closedPeriodExceptions(limit: Int! = 100, offset: Int! = 0): ClosedPeriodExceptionPage!

type ClosingDateChange { closingDate: Date, previous: Date, by: String,
  byName: String, at: String }          # closingDate null: taken off
type ClosedPeriodException { kind: ClosedPeriodChangeKind!, entryId: String,
  txid: TxId, date: Date!, payee: String, narration: String, account: String,
  enteredBy: String, enteredByName: String, at: String, closingDate: Date! }
enum ClosedPeriodChangeKind { ADDED EDITED VOIDED DELETED RESTORED
  ACCOUNT_OPENED ACCOUNT_CLOSED BALANCE }
# ClosedPeriodExceptionPage: rows and total, newest first.

# Mutation, admin: the date, or null to take it off. Answers the move.
setClosingDate(date: Date): ClosingDateChange!
```
`setClosingDate` with the date already in force writes nothing and answers
the last move. `allowedFields` lists it for admins only (`ADMIN_FIELDS`).

## What the UI session asked back
- **An import:** `finishImport` already stages nothing when any entry is
  refused, so an import with entries dated on or before the closing date
  is refused there whole, each such line `PERIOD_CLOSED` with the date.
  If the date moves between finishing and approving, `approveImport`
  checks every waiting entry and open of the import before its first
  part, from the staged file's dates, and refuses the call whole
  (`PERIOD_CLOSED`, with `closingDate`, `entries` and `latestDate`).
- **Starting over and restoring** replace the books whole, by an admin or
  the operator, and aren't held to the closing date: new books start with
  every period open (the closing date stays in the archive with the old
  books), and a restored archive comes back with its own closing date and
  its history. The accounts start-over keeps are opened without the check.
  They answer as before.
- **A closing date after today:** refused by the call
  (`CLOSING_DATE_IN_THE_FUTURE`) past tomorrow in UTC; one in a record is
  passed over (above). The UI's picker offers up to the person's own
  today, which is never past UTC's tomorrow (asked 2026-12-29).

## Files that change
`crates/ledger/src/closing_record.rs` (new: the record, the fold, the
history, exceptions); `read_model.rs`; `service/authoring.rs`,
`correcting.rs`, `opening.rs`; `validate.rs` (`PeriodClosed`);
gl-node `graphql/closing.rs` (new), `mutation.rs`, `query.rs`,
`access_control.rs`, `corrections.rs`, `batches.rs`, `bank_inbox.rs`,
`bank_matching.rs`, `imports.rs`, `chart.rs`, `plaid.rs`;
`start_over.rs`. README, CHANGELOG, OPERATIONS, the schema, Insomnia.

## Order of work
1. **The closing date and the rule:** the record, the fold,
   `setClosingDate`, `closingDate`, `closingDateHistory`, every point
   above, `PERIOD_CLOSED` on every answer, the import's check, `syncBank`,
   start-over and restore.
2. **Exceptions:** `closedPeriodExceptions` and its count.
3. **Between servers, the previous release, measured:** three servers and
   one on 0.11.0 between; the upgrade rehearsal; the check's cost on every
   write, and the exceptions over 50,000 entries.

## Risks
- **A write path missed:** the check sits at four kinds of points, not
  one. Each covered mutation gets a test that it is refused, and a revert
  check per point.
- **Wall clocks:** exceptions use `at`, a server's clock. A server whose
  clock is behind can write an entry in a period another closed and have
  it read as before the close. Every server still lists the same.
- **Start-over's kept accounts** are opened through the checked path;
  without the exemption a restore could fail to start.
- **Weight:** seven result types gain a field; each is counted against 64.
- **Clocks within a second** (unit 3): every server reads a record's
  `openledger-lamport` the same when it came over the wire, signed. One
  record typed into two servers' `.bean`s alike is stamped by each, and
  if its time falls in a move's second the two can list it differently.
- **Every change's `at`:** a version carries `entered-at`; that a delete's
  and a void's records carry their own time is to be checked first in
  unit 2, and the rule for exceptions narrowed if one doesn't.

## Alternatives rejected
- **One check at the DAG insert:** batches stage last and turn a failure
  there into a whole-call error, so no item would be named.
- **Order, not `at`, for exceptions:** an entry written apart with a lower
  clock would read as before the close, and wasn't. Within one second it is
  what decides (unit 3): there the time can't, and an entry written apart
  in a move's second can read as before it.
- **A future date shutting the days ahead:** M-09; passed over instead.

## Proof
- Ledger tests: the fold in every order of arrival, an empty record, a
  date after its record's day passed over, the history with `previous`,
  exceptions from records arriving apart.
- GraphQL tests as the UI calls them: each covered mutation refused with
  `closingDate`, an admin's too; a write key's `setClosingDate` refused;
  marks and reconciliations taken in a closed period; the import refused
  at finish and at approval; a bank row waiting; reopening, changing,
  closing again, and the change listed.
- Revert checks per point of the rule and per mechanism.
- The upgrade rehearsal with 0.11.0's binary, and the mixed-version test.

## Unit 1, as built (2026-12-29)
- **The record and the fold:** as planned, in `closing_record.rs`. A
  move's order is `closing-order`, past the highest held and the clock;
  ties go to the greater nonce (`record`). Two records alike but for what
  they close through, under one order and nonce, keep the later date, so
  every server keeps the same. An order past the cap reads as 0.
- **`setClosingDate`** checks the date against the server's UTC day, then
  writes the record dated that day, with `by` (the caller, none for the
  operator key) and `at`; the ledger refuses again a date past the day
  after the record's, as the fold passes it over. The date in force
  answers the last move and writes nothing. `closingDate` is light;
  `closingDateHistory`, a list of moves, is heavy, as `reconciliations`
  is (the weight test found it charged by the field); both any key.
  `setClosingDate` is heavy and on `ADMIN_FIELDS`.
- **The points held:** `refuse_if_closed` in `resolve_own_transaction_on`
  (the new version: append, edit, void, restore, a batch and its undo, a
  bank row booked, an import's entries, `openAccounts`' entries),
  `reversal()` (the old version: delete, the old side of an edit, an
  unmatch), `open_account_staged_by`, `open_as_it_would_be`
  (`openAccounts`), `open_account_earlier_staged_by`,
  `close_account_staged_by`, and `match_one` (the row's date). The open's
  check comes after `ACCOUNT_ALREADY_OPEN`, so an account the books have
  answers as before.
- **`PERIOD_CLOSED`** carries `extensions.closingDate` wherever a
  `ServiceError` becomes an error (`service_error_to_graphql`); the seven
  item types gain `closingDate`, read from the refusal or from that
  extension. An undo's refusal names its change by `txid`, as before,
  with `place` null.
- **The import:** `finishImport` already refuses a whole import when any
  entry is refused; its lines now say `PERIOD_CLOSED` and the date.
  `approveImport` checks, once it holds the write lock, the entries and
  accounts still waiting against the date in force, and refuses the whole
  call before its first part with `entries` and `latestDate`.
- **Departure, `syncBank`:** the plan said the feed's row waits. A sync
  writes entries straight from the feed, with no inbox row to keep, so
  `PERIOD_CLOSED` is among its entry refusals: the entry is noted in
  `needsReview` and the sync goes on, as for an entry of a currency the
  account doesn't take. Not listed, the code would stop every later sync
  of the bank at that entry. `fetchBankTransactions` puts rows in the
  inbox, where one of a closed period waits.
- **Departure, start-over and restore:** no exemption was written. A
  start-over's new books keep only the UI's records (and the people),
  never a move of the closing date, so they start open and the kept
  accounts pass the check; a restore keeps no accounts and puts the
  archive's books back whole, with their closing date. Tests now close
  the books before a keep-accounts start-over and before a restore, and
  read the date after each. An exemption no test could reach would have
  been a mechanism without a check.
- **Peers and boot:** not held, as planned: the ledger test sends a
  server with its books closed another's entry of the closed period, and
  it is taken, and kept after a restart.
- **The day rule, said exactly:** the plan's "no record, sent or typed,
  can shut days not yet come" holds only for what a server writes, dated
  its own UTC day. A record dated ahead, closing through that date, is
  taken as any other; an admin's next move comes after it and stands.
- **Accepted, the order at the cap:** a move with `closing-order` at the
  clock's ceiling, signed by a company server or typed into a `.bean`,
  can't be followed: every later move is refused and the books stay
  closed through its date. No rule of the fold can outrank a forged
  maximum; 019's marks have the same limit for one mark. Decided with
  the maintainer (2026-12-29): documented, with the way out by hand
  (OPERATIONS, *A closing date no admin can move*), and in the tracker's
  residuals.
- **Ties in the fold:** two records of one order and one nonce that
  differ keep the later date, then the greater `by` and `at`, so every
  server's history says the same who and when (from the review).
- **Order of refusals:** a close's check comes after `ACCOUNT_NOT_OPEN`,
  as an open's after `ACCOUNT_ALREADY_OPEN`.
- **Files:** `service/error.rs` holds `PeriodClosed`, not `validate.rs`;
  `start_over.rs` is unchanged, and `ledger_admin.rs`'s tests close the
  books before a start-over and a restore.

## Unit 2, as built (2026-12-29)
- **The rule:** as planned, in `crates/ledger/src/closed_period.rs`. The
  closing date in force at a time is that of the move of highest order
  whose `at` is a time at or before it (`ClosingDates::in_force_at`); a
  move without a time is in force at no time. Times compare as written
  (`%Y-%m-%dT%H:%M:%SZ`). Departure (unit 3): unit 2 had a move made in
  the same second as a change count as made before it, and the upgrade
  rehearsal found a server's own entries, written in the second before it
  closed the books, listed. Now a move of the same second counts as
  before a change whose record's clock (`openledger-lamport`) is past the
  move record's own (its order when it has none), as when the change's
  server held the move, or that has no clock; else after it. The
  pre-filter looks into a record under the latest date any clock could
  give that second (`latest_in_force_at`).
- **What is judged:** the first version (`ADDED`, by its `entered-at`),
  then each change of 014's history that was applied, by its time. A
  change that lost to another server's change of the same version did
  nothing, and isn't listed. A change is listed when the version it made
  is in the period, or else the one it took away: an edit moving an
  entry out of the period is one, dated the old version's date. A
  restore and a booking again are judged by the version they make alone
  (from the review): what they put back was already out of the books,
  and a deleted bank entry booked again after the closing date changed
  nothing in the period. Kinds:
  an edit, a match and an unmatch are `EDITED`; a restore and a deleted
  bank entry booked again are `RESTORED`.
- **Departure, opens and closes:** an `open` and a `close` had no time,
  so none could ever be judged. Decided with the maintainer (2026-12-29):
  from 0.12.0 a server writes `entered-at` on its own opens and closes
  (`openAccount`, `openAccountEarlier`, `closeAccount`, `openAccounts`, an
  import's accounts), as on entries; it is a body key, part of the
  record. A start-over's kept accounts are opened without one, as the
  books are put in place. An account's `metadata` now shows it beside
  `entered-by`. Opens and closes are read from the DAG, every one,
  `ACCOUNT_OPENED` (an earlier open too) and `ACCOUNT_CLOSED`.
- **Departure, `BALANCE`:** dropped from the enum. A `balance` line is
  never written by the API, only typed, so it never has a time and could
  never be listed. The UI is told.
- **The API:** `closedPeriodExceptionCount` and
  `closedPeriodExceptions(limit, offset)`, any key. Departure: the plan
  had the count light; it reads the same records as the list, so it is
  heavy (from the review), and the list weighs by its `limit` as
  `deletedEntries` does;
  `limit` and `offset` clamped as the journal's (up to 10,000). Rows the
  latest written first, then by record. `txid` is the version dated `date`:
  the one made when it is in the period, else the one taken away.
- **Cost:** nothing stored. Every record held is looked at once; only
  the entries with a record dated within the closing date in force when
  it was written have their history read (the version a change made, a
  reversal, dated as the version it takes away, a first version). With
  the books closed month by month, an entry written in its month before
  that month was closed is passed over. With the books never closed,
  nothing is read. (The first filter, the span from the first close to
  the latest date, let through nearly every entry; from the review.)
- **Proof:** `closed_period_exception_tests.rs`, three servers (one
  closes the books while another is apart; a third's conflicting edit;
  a reopening); the ledger test of `in_force_at`; the ledger test of a
  bank entry booked again after the closing date; the weight test.
- **Known and left:**
  - A match is refused by unit 1 when the bank row is dated in the
    period, but a server apart that matches such a row to an entry dated
    after it is not listed: the row's date is the inbox's, not a
    version's, and the rule judges versions.
  - `entered-at` is one more body key on an `open`: one with exactly
    the most client keys that fit before is now refused as too large.
  - Two servers' identical opens of one account, written by the operator
    in format v1, were one record; with their times they are two. Opens
    are a set, so the books are the same.

## Unit 3, as built (2026-12-30)
- **Between servers:** `the_closing_date_is_the_companys_on_every_server`
  on the shipped binary: A closes the books with C stopped; C, alone,
  writes into the period and edits an October entry; together, every
  server has the date, refuses its own November entry, and lists the two
  changes alike; B reopens, C writes a November entry, A closes again:
  three moves alike, and the entry written while November was open isn't
  listed. B has the same after a restart.
- **With 0.11.0:** `the_previous_release_keeps_the_closing_date_and_passes_it_on`
  puts 0.11.0 between two servers on this release: it keeps the move in
  its file, passes it on, and writes an entry in the period closed, which
  A and then C (with only B to hear from) list; once upgraded it has the
  same. The upgrade rehearsal closes the books through March 2024,
  refuses an entry of March, and after 0.11.0 has run on its files finds
  the date and the history kept, and 0.11.0's entry of March listed.
- **Departure, the same second:** the rehearsal found a server's own
  entries, written in the second before it closed the books, listed as
  changes made after it (unit 2's rule). The clocks of the records now
  tell the two apart (*Unit 2, as built*, *The rule*); a write apart in a
  move's second, from a server that didn't hold the move, reads as
  before or after it by those clocks. The GraphQL test of unit 2 now
  leaves a second after each move as well as before.
- **Measured:** `cargo xtask measure-imports --closed N` (OPERATIONS,
  *Sizing*): writes with the books open and closed, the close and a
  refusal; then N entries typed into the file as written apart after the
  close, and on the restart the count and the list's pages.
