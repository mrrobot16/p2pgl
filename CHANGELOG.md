# Changelog

All notable changes to this project are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/) — below 1.0, a minor version may
break compatibility.

## [Unreleased]

### Added

- **Signing in with an email and a password** (013 unit 1). An admin
  sets up a person's login on a server with `setUpLogin(userId, email)`,
  which answers a setup code shown once and lasting 7 days. The person
  sets a password with it, `POST /set-password` `{code, password}`, and
  signs in with `POST /sign-in` `{email, password, keepSignedIn}`, which
  answers a session sent as `X-Api-Key` like a key. `POST /sign-out` ends
  it. Each call is also `/ledgers/<name>/…`. A session carries the role
  the access list gives its person at each request. Without
  `keepSignedIn` it ends an hour after its last request or 12 hours
  after it began; with it, it has no limit. It also ends at
  `setSessionLimit(hours)`, the company's cap on this server (read with
  `sessionLimit`), at sign-out, at a new setup code or password, when the
  login is removed (`removeLogin`), and when the person is revoked or
  their key expires. `logins` lists a server's logins without a hash.
  Logins are kept in `logins.json` in the company's folder on that server
  only (an Argon2id hash per password, hashes of codes and tokens),
  never in the books. A refusal of either keyless call answers the same
  401, `SIGN_IN_REFUSED` or `SETUP_CODE_REFUSED`, for a company not
  served too. Nothing limits wrong passwords beyond the per-address
  budget yet. Keys and the operator key work as before. README,
  *Signing in with an email and a password*.

## [0.12.0] — 2026-12-30

This release checks a company's books against its bank: a bank row matched
to an entry the books already have, lines cleared and accounts reconciled,
with their history and undo, and the books closed through a date.

- **Matching.** A waiting bank row, the feed's or a statement's, is matched
  to an entry the books have, and the matched line keeps what the bank
  said. Pending suggests the entries a row may be. A match can be taken off
  and its row waits again, and a transfer takes a row from each of its
  accounts.
- **Cleared marks and reconciling.** Lines are marked cleared, and an
  account is reconciled to a statement: its lines are then reconciled, and
  the register shows and filters by both. A reconciliation can be undone
  and a line of it set back; the history lists each reconciliation with a
  report of its lines and of what changed since.
- **Closed periods.** An admin closes the books through a date. Writes
  dated on or before it are refused, and a change made there anyway, by a
  server that was apart from the others or still on 0.11.0, is listed.
- **Also:** a statement's row is known by its date, amount and currency
  as well as its bank id, and marked when another upload of the account
  has one like it; the voided entries are listed; a start-over refused for
  its banks names them; an import never writes back what a person deleted,
  and approving again after an undo restores what the undo deleted.

**Status: pilot,** as 0.11.0. Three changes are under *Breaking*: a
statement's row of a known `bankId` that says something else is taken as a
new row, marked; four metadata keys are now the node's; and an entry's
`tags` and `links` are answered sorted at once. Everything else is
additive for clients.

**Upgrading:** from 0.11.0, `docs/OPERATIONS.md`, *To 0.12.0*. No config
key changes, and the installer is 0.11.0's but for its version. **Upgrade
every server of a company before anyone matches a bank row, marks or
reconciles lines, or closes the books:** a server on 0.11.0 keeps those
records and passes them on, but shows none of them, takes a matched entry
for one booked from the bank, and refuses nothing in a closed period.

**Known limits.**

- The 0.11.0 limits stand (below), but for the import's, mended here, and
  what was not there yet, which this release adds.
- **One bank row on two entries** can come of changes made on two servers
  that hadn't synced. The node writes nothing by itself: a person deletes
  the entry too many or takes the match off (README, *Between servers*).
- **Of two lines of one entry on the same account and amount,** a mark
  knows which by their order alone: with the first edited out, the second
  takes its mark.
- **A statement's row booked before the upgrade** is known by its bank id
  alone until the account's next upload; and a payment that repeats on one
  day, in two uploads that share no row, is marked though it is another
  payment.
- **A statement can be reconciled up to today by the server's clock, in
  UTC:** a bookkeeper west of it late in the day is a day behind.
- **A request's fields are each read on their own.** While records
  arrive, one answer can hold two moments (an entry's history after a
  change and the journal from just before it); the next read is whole.
- **Measured** on one machine (10 cores), on books of 50,000 entries: a
  page of 200 of Pending's rows with their suggestions in 0.02 s, and one
  call matching 200 rows in 0.9 s; 1,000 lines marked in 0.01 s; a
  statement of 20,000 lines reconciled in 0.08 s and its undo in 0.01 s;
  a write in 5.9 ms with the books open or closed. The node's memory at
  its highest was 0.5 to 0.8 GiB.

### Breaking

- **A statement's row with a `bankId` the account has is skipped only
  where its date, amount and currency are that row's too** (021).
  0.11.0 took any row of a known `bankId` for the row it had. A bank
  whose ids are the day and the row's place in it gives an earlier
  payment's id to another payment once a day is listed anew, and that
  payment was skipped and lost. Such a row is now taken as a new row,
  marked `possibleDuplicate` with the row it met. A client that relied on
  `bankId` alone to drop a corrected row gets a second row, marked.

- **Four metadata keys are the node's** (018 unit 1): `bank-row`,
  `bank-date`, `bank-description` and `bank-payee`. A client's entry or
  line with one is refused as any node key is, a line typed into the
  `.bean` with one is refused when the file is read, and an import leaves
  them off. Books that used one of these names for a key of their own
  should rename it before upgrading.
- **The `tags` and `links` of an entry written through the API are
  answered sorted at once** (018 unit 5), as the file has them. The server
  that wrote an entry answered them in the order sent until it restarted,
  and sorted from then on, as every other server of the company did from
  the start. An entry typed into the `.bean` with them out of order is
  still answered as typed by its own server until that server restarts.

### Added

- **Changes made in a closed period** (023 unit 2):
  `closedPeriodExceptions(limit, offset)` lists what another server of
  the company added, changed or took away dated on or before the closing
  date in force when it was written, while it was apart or still on
  0.11.0: the latest written first, with `kind` (`ADDED`, `EDITED`,
  `VOIDED`, `DELETED`, `RESTORED`, `ACCOUNT_OPENED`, `ACCOUNT_CLOSED`),
  the entry and version or the account, the date, payee and narration,
  who and when, and the closing date then. `closedPeriodExceptionCount`
  says how many. Any key; nothing is stored. An `open` and a `close`
  written through the API now carry `entered-at`, as entries do, so a
  change of the chart can be told by its time; an account's `metadata`
  shows it beside `entered-by`. It is one more key of the `open`: one with exactly the most
  keys that fit before is now refused as too large. README, *Closing the books*.
- **A bank refusal names the banks** (024): every `BANKS_CONNECTED`
  (`startLedgerOver`, `restoreLedgerArchive`, `removeLedger`) names the
  banks in `extensions.banks`, a list of each bank's name (its item id when
  it has none), as `removedBanks` does, or says `extensions.plaidOff: true`
  when no Plaid service runs for the company on this server (Plaid off for
  it, or the company not served), where they can't be read and sending
  `removeBanks: true` can't help. The code and the message are as before.
  `gl-node ledger start-over` gives its `--remove-banks` hint from the
  extension, not the message's words. `LedgerArchive.kind`'s description
  lists its five values: `clean-slate`, `keep-accounts`, `fetch-again`,
  `drop-bank-accounts` and `restore`. README, *Starting a company over*.
- **Closed periods between servers, and measured** (023 unit 3): three
  servers of a company agree on the closing date, its history and the
  changes made in a closed period, with one cut off from the close
  writing into the period and another moving the date back and forward
  again, on the shipped binary; a server on 0.11.0 between two on this
  release keeps the move and passes it on, and what it writes in the
  period is listed by the others; the upgrade rehearsal from 0.11.0
  closes the books. Of a move and a change made in the same second, the
  records' clocks now say which came first, so a server's own entries
  written just before it closes the books aren't listed (the rehearsal
  found them listed). `cargo xtask measure-imports --closed N` measures
  it: on books of 50,000 entries a write takes 5.9 ms with the books
  closed as open, and 5,000 changes are counted or paged in 0.02 s
  (OPERATIONS, *Sizing*).
- **Closing the books** (023 unit 1): `setClosingDate(date)` closes the
  books through a date, as QuickBooks Online's closing date does; null
  takes it off. Nothing dated on or before it can then be added, changed
  or taken away, by any key, the admin's and the operator's too: new
  entries, edits from or into it, voids, deletes, restores, batches and
  their undos, accounts opened, opened earlier or closed, and bank rows
  booked, matched or unmatched are refused with `PERIOD_CLOSED` and
  `extensions.closingDate`; an item of a call that answers item by item
  has its own `closingDate` (`RefusedChange`, `TransactionDeletion`,
  `TransactionChangeResult`, `BankBooking`, `BankUnmatch`,
  `RefusedAccount`, `RefusedLine`). An import with entries dated then is
  refused whole at `finishImport`, and at `approveImport` before its
  first part, with `extensions.entries` and `latestDate`; `syncBank`
  notes such an entry and goes on. A date after tomorrow, in UTC, is
  `CLOSING_DATE_IN_THE_FUTURE`. Marks, reconciliations and what another
  server sends aren't held to it. `closingDate` and
  `closingDateHistory` (with `previous`, `by`, `byName`, `at`) read it,
  with any key. An admin key sets it. Each move is a record,
  `event "openledger-books-closed"`. README, *Closing the books*.
- **A statement's row like another upload's row is marked** (021):
  `possibleDuplicate` now names, for a statement's row, a row of another
  upload of its account of the same date, amount and currency
  (`transactionId`, each naming the other), or the entry booked from such
  a row (`txid`); 0.11.0 compared a row only with rows of the other kind.
  The same days uploaded as a CSV and as an OFX file are then marked row
  for row. Rows of one upload alike stay as many payments. A line a bank
  row was matched to is now compared by the bank's own date for that row,
  not its entry's, for a bank feed's rows too. No field is added. The statements' file keeps what each row said (`date`, `amount`,
  `currency`) and the row it met (`met`); 0.11.0 reads the file and drops
  them. README, *Bank statements*.
- **Undoing a reconciliation, and one line set back** (022 unit 1):
  `undoReconciliation(id, expected)` undoes a reconciliation with every
  later one of its account in its currency, all in one record or none
  (`event "openledger-reconciliation-undone"`), as QuickBooks Online
  does. Their lines are no longer reconciled and keep their ticks, so
  they read `CLEARED`; the account's last statement is again the one
  before; there is no redo. `expected` names the reconciliations the
  person was shown: one more is `UNDO_TAKES_MORE`, with `undoes`. Other
  refusals: `NO_SUCH_RECONCILIATION`, `ALREADY_UNDONE`, `INVALID_INPUT`.
  An admin key. `setCleared` unmarking a `RECONCILED` line, which it
  refused before this release was made, sets it back: neither reconciled
  nor ticked, in one record of marks that names it in `unreconciled`
  too; the reconciliation stands. Marking one answers `ok`.
  `Reconciliation` gains `finishedAt`, `finishedBy`, `finishedByName`,
  `beginningBalance`, `payments` and `deposits` as finished, `complete`,
  `undone`, `undoneAt`, `undoneBy` and `undoneByName`. README,
  *Reconciling an account*.
- **Reconciliation history and reports** (022 unit 2):
  `reconciliations(account, currency)` lists an account's
  reconciliations, the latest first, undone ones too; `lastStatements`
  each account's last in each currency; `reconciliation(id)` one
  reconciliation's report: the reconciliation, each line it named as the
  books have it now, and what changed of them since (`SET_BACK`,
  `EDITED`, `DELETED`, `VOIDED`, `RECONCILED_AGAIN`, with what each moves
  the next beginning balance by, who and when), in pages of up to 1,000.
  `Reconciliation` gains `changedSince`, and `Reconciling` gains
  `lastReconciliation`. Any key. Nothing new is written. README,
  *Reconciling an account*.
- **Undos and set-backs between servers, and measured** (022 unit 3):
  three servers of a company agree on an undo made on one and a
  statement finished again on another, and on an undo made on one while
  another, apart, finishes a later statement and sets a line back, with
  each reconciliation's report alike, on the shipped binary; a server on
  0.11.0 between two on this release keeps the undo and the set-back and
  passes them on; the upgrade rehearsal from 0.11.0 has a reconciliation
  undone, finished again and a line of it set back. `cargo xtask
  measure-imports --cleared-lines N --reconcile --history` measures it:
  on books of 50,000 entries a page of the report of a statement of
  20,000 lines answers in 0.16 s at most, and an account's 120
  reconciliations with `changedSince` in 0.19 s (OPERATIONS, *Sizing*).
- **Reconciliations between servers, and measured** (020 unit 3): three
  servers of a company agree on a statement finished on one, on two
  statements of one account finished while they were apart, on a mark
  made by a server that hadn't heard of a reconciliation, and on a
  reconciliation of two records, on the shipped binary; and a server on
  0.11.0 between two on this release keeps the records and passes them
  on. `cargo xtask measure-imports --cleared-lines N --reconcile`
  measures it: on books of 50,000 entries a statement of 20,000 lines is
  finished in 0.08 s and `reconciling` answers in 0.05 s (OPERATIONS,
  *Sizing*).
- **`reconciling`** (020 unit 2): where an account stands against the
  bank's statements and what a statement comes to, before it is finished.
  `reconciling(account, currency, statementDate, endingBalance, leaveOut)`
  gives the last statement's date and ending balance, the beginning
  balance (what the reconciled lines come to now) and by how much it is
  off from the last statement, and for a statement's date the payments
  and the deposits it takes (count and total each), the cleared balance
  and the difference. It counts the lines `reconcileAccount` would take.
  Any key. README, *Reconciling an account*.
- **Reconciling an account** (020 unit 1): `reconcileAccount(account,
  currency, statementDate, endingBalance, leaveOut)` finishes a statement
  of the bank's. The account's cleared lines up to the statement's date,
  with the lines reconciled before, must come to the ending balance; they
  are then `RECONCILED`, a third value of `ClearedStatus`, on
  `Posting.cleared`, on `RegisterRow.cleared` and in the register's
  `cleared` filter. A line a bank row was matched to is taken only if the
  bank's own date for it is on or before the statement's too, and
  `leaveOut` names other lines the statement doesn't show. A
  reconciliation is a record of its own (`event "openledger-reconciled"`,
  no `balance` line), in parts of 1,000 lines for up to 20,000; no entry
  changes. Refusals: `DIFFERENCE_NOT_ZERO` (with `difference`),
  `STATEMENT_NOT_AFTER_LAST` (with `lastStatementDate`),
  `STATEMENT_IN_THE_FUTURE` (dated after tomorrow), `NO_SUCH_ACCOUNT`, `NOT_A_CLEARABLE_ACCOUNT`, `CURRENCY_NEEDED`,
  `CURRENCY_NOT_HELD`, `TOO_MANY_LINES`. `setCleared` marking a
  reconciled line answers `ok` with nothing written, and unmarking one
  sets it back (022 unit 1). An entry with a reconciled line can
  still be edited, voided or deleted; the line is then no longer
  reconciled. A server still on 0.11.0 keeps the records and shows no
  status. README, *Reconciling an account*.
- **Cleared marks between servers, and measured** (019 unit 3): three
  servers of a company agree on marks made while they were apart, on a
  mark made on one while another edited the entry, and on a mark taken
  off by a server that was away, on the shipped binary; and a server on
  0.11.0 between two on this release keeps the records and passes them
  on. `cargo xtask measure-imports --cleared-lines N` measures the marks
  and the register's filter (OPERATIONS, *Sizing a node with several
  ledgers*).
- **The register's cleared column and filter** (019 unit 2): a
  `RegisterRow` says which of its entry's lines it is (`line`, counted
  from 0: with `txid`, what `setCleared` takes), whether that line is a
  bank's (`bankLine`) and whether it is cleared (`cleared`); and
  `register` and `registerPage` take `cleared: [ClearedStatus!]`, the
  statuses to list, null or empty for every row, with `total` counting
  the rows asked for.
- **Cleared marks** (019 unit 1): `setCleared(lines)` marks lines of the
  books as shown by the bank, the card or the lender, and takes the mark
  off, up to 1,000 lines a call, each answered on its own; and
  `Posting.cleared` (`CLEARED`, `NOT_CLEARED`) says it wherever an entry's
  lines are given. A mark isn't an edit: the entry keeps its txid and its
  history, and the lines that change are one record of their own
  (`event "openledger-cleared"`). Only `Assets:` and `Liabilities:` lines
  are marked; a line a bank row is on is always cleared; a line whose
  amount or account an edit changes loses its mark. A server on 0.11.0
  keeps the records and shows no marks. README, *Cleared marks*.
- **Matching between servers, and measured** (018 unit 5): three servers
  of a company agree on a match, an edit of the matched entry, a match
  taken off, a match that lost to another server's edit (its row back in
  Pending) and a transfer's two rows, on the shipped binary. The upgrade
  and rollback are rehearsed from 0.11.0 on books with a match.
  `cargo xtask measure-imports --pending-rows N` measures Pending's
  suggestions (OPERATIONS, *Sizing a node with several ledgers*).
- **A match candidate's keys** (018 unit 6): `MatchCandidate.metadata`,
  the entry's own keys as `Transaction.metadata` gives them, on
  `suggestedMatches` and `bankMatchCandidates`: a client names a
  suggestion by its `ui-` keys, a cheque and its number.
- **Which entries a bank row may be** (018 unit 4): `InboxEntry
  .suggestedMatches`, up to three entries a waiting row could be matched
  to, dated within ten days of it, the nearest first, worked out only
  when selected; `bankInbox(suggested: true)`, the rows that have one,
  with their total; and `bankMatchCandidates(transactionId, from, to,
  search, first, offset)`, every entry the row could be matched to, of any
  date, with a write key. Each is a `MatchCandidate` (`txid date payee
  narration postings line`, and `metadata`, unit 6). README, *Matching a
  bank row to an entry*.
- **A transfer matched to both its accounts' rows** (018 unit 3): an entry
  between two bank accounts takes the row each bank shows, each on its own
  line, in one call or two; so does an entry booked from one of them. A
  delete says where each row went: `TransactionDeletion.bankOutcomes`,
  `[{ transactionId outcome }]`, beside `bankOutcome`, which is the one
  that leaves most to do. README, *Matching a bank row to an entry*.
- **The voided entries, listed** (011 unit 29): `journalPage(voided:
  true)`, with its total, and `journal(voided: true)`, beside the other
  filters. README, *Journal (Transaction Log)*.
- **Taking a match off** (018 unit 2): `unmatchBankTransactions(items:
  [{ txid, transactionId }])`, with a write key, on any server. The entry
  is as it was before the match, and the row waits in the bank inbox again
  as the bank sent it (`bankOutcome`). A row whose match lost to another
  server's edit goes back too. A row that was matched, booked from the
  inbox later, is a new entry; a deleted entry restored while another
  entry has its bank row comes back without it. README, *Matching a bank
  row to an entry*.
- **Matching a bank row to an entry the books have** (018 unit 1):
  `matchBankTransactions(items: [{ transactionId, txid }])`, with a write
  key, up to 200 a call. A row of the bank inbox, a bank feed's or a
  statement's, is matched to an entry with a line on its account of its
  amount, of any date: the entry's new version has the row's link, its
  matched line says which row it is and what the bank said (`bank-row`,
  `bank-date`, `bank-description`, `bank-payee` in `Posting.metadata`,
  with `bankLine` true), and the row leaves the inbox. The entry then
  follows a bank entry's rules; deleted, its row goes back as the bank
  sent it. `entryHistory` has the kinds `MATCHED` and
  `UNMATCHED`: a client
  generated from the schema must take the new values. README, *Matching a
  bank row to an entry*.

### Fixed

- **An import wrote back what a person deleted** (025 unit 1). An entry
  the books had deleted didn't count as had, so a file imported again, or
  an overlapping bank export, wrote it back. An import now passes over it,
  one for one, as one in the books: `SKIPPED`, its `txid` the version
  deleted. That holds for the same file sent again too, whose import keeps
  an entry it wrote and a person deleted skipped, and for an entry an
  import skipped and the books deleted since, which waited before. A
  person's own new entries are judged as before.
- **Undo, approve again, undo that undo left an entry twice** (025 unit 1).
  Approving again wrote copies beside the entries the undo deleted, which
  the second undo restored. Approving again now restores what the undo
  deleted; the second undo finds the entries changed since and lists them
  (`NOT_CURRENT`, no place), changing nothing.
- **Two payments alike in one file, approved one at a time** (025 unit
  1): the second was skipped for the first. An import's own entries no
  longer count as what the books had for its other entries.
- **Two payments alike in one file, into books with one** (025 unit 1):
  one was skipped for the books' entry, and approving the other passed it
  over for the same entry, so neither was written. Each of the books'
  entries now counts for one place of an import at most. `entered` counts
  the entries an approval restored too.

## [0.11.0] — 2026-12-17

This release adds three things to a company's books: starting them over,
undoing what was done to them, and bringing entries in from files.

- **Starting over.** The books in use go into an archive and the company
  starts again on empty ones, with the same people and keys. It can keep its
  accounts, and its bank connections with their history fetched again. Any
  archive can be put back, downloaded or deleted later, from the node
  endpoint and from the command line.
- **Restore, void, batches and undo.** A deleted entry can be restored. An
  entry can be voided: it stays in the journal, at zero. Several changes can
  be made as one batch, all or none, and a batch can be undone.
- **Importing.** A Beancount file, or the entries an app read from a
  QuickBooks Online export, are sent in parts and wait in a review list.
  Nothing is in the books until a person approves them, and each approval
  is a batch that can be undone. A chart of accounts can be opened in one
  call.
- **Bank statements without a bank connection.** The rows of a statement
  are uploaded for a ledger account, on any server, and wait in the bank
  inbox beside the bank feed's. They are booked, ignored and put back the
  same way. A waiting row that looks like something the company already
  has (same account, date and amount) is marked, not skipped.
- **Also:** each entry says when it was entered, and a register row shows
  its other lines.

**Status: pilot,** as 0.10.0. Two changes are under *Breaking*, both in the
bank inbox: five ids are now nullable, and a server without the company's
bank connections answers an empty inbox where it refused. Everything else
is additive for clients.

**Upgrading:** from 0.10.0, `docs/OPERATIONS.md`, *To 0.11.0*. No config key
changes. Use `openledger upgrade --version 0.11.0`: the installer changes
(the `openledger company` commands), so `--binary` alone leaves the old
command in place. **Upgrade every server of a company before anyone
restores or voids an entry, changes several as a batch, undoes a batch, or
books a row from a statement:** 0.10.0 keeps the balances right, but shows a
restore and a void as other things, lists no batch, and takes a statement's
entry for a plain one.

**Known limits.**

- The 0.10.0 limits stand (below).
- **A start-over is for one server.** The company's other servers stay on the
  old books until the company is removed there and they are invited again.
- **Bank connections a start-over removes are gone for good,** at Plaid too.
  A restore brings back what their accounts were mapped to only for banks
  still connected.
- **Archives stay on the server's disk,** and in its backups, until deleted.
- **The review list and a statement's rows are on the server they were sent
  to.** The company's other servers have the entries once they are approved
  or booked, not the list or the rows. The same statement uploaded on two
  servers waits on both; once one books a row, the other's is marked.
- **An import does not remember what was deleted.** A file imported again
  brings back entries deleted since. Undoing an approval, approving again
  and then undoing that undo leaves the entry twice.
- **An entry sent again to a server just restored from a backup,** before its
  peers have caught it up, is a second entry. Until 0.10.0 the same content
  from the same person there was one.
- **Not yet:** matching a bank row to an entry already in the books,
  reconciling an account, and closed periods.
- **Measured** on one machine (10 cores): an import of 50,000 entries is
  read and staged in about a second, and approved 2,000 entries at a time
  in about 0.1 s each. Booking 200 statement rows in one call takes about
  0.9 s. The books' 64 MiB held about 160,000 entries booked from
  statements; 50,000 imported entries take 15 to 32 MiB of it and 0.5 to
  0.7 GiB of memory.

### Breaking

- **Three bank-inbox ids are nullable** (017 unit 4): `InboxEntry.itemId`
  and `accountId`, `InboxAccountCount.itemId` and `accountId`, and
  `IgnoredEntry.itemId`. A row from the bank feed has them as before; a row
  that comes from no bank connection, which a later unit adds, has none. A
  client generated from the schema must take null there.
- **A server without the company's bank connections no longer refuses its
  bank inbox** (017 unit 4): `connectedBanks`, `bankInbox` and
  `ignoredBankTransactions` answer with nothing where they answered
  `PLAID_NOT_ENABLED`, `classifyBankTransactions`,
  `ignoreBankTransactions` and `restoreBankTransactions` answer each
  transaction `NOT_IN_INBOX` or `NOT_IGNORED`, and `me.allowedFields` lists
  the six on every server, for a key whose role may run them. A client
  that told such a server by the
  refusal reads `me { bankFeed }`. Connecting, mapping, syncing and
  fetching are refused there as before.

### Added

- **A waiting row that looks like what the company has** (017 unit 5c):
  `InboxEntry.possibleDuplicate { txid transactionId }`, on a bank feed's
  row or a statement's: the same ledger account, date and amount as an
  entry in the books, or as a row of the other kind waiting. Marked, not
  skipped. An entry booked from a statement's row this server doesn't
  have, another server's say, counts (unit 6). README, *Bank statements*.
- **Booking a bank statement's rows** (017 unit 5b):
  `classifyBankTransactions` books a statement's row to its ledger
  account, with the link `bankfile-<id>`; the entry is the bank's as a
  feed's is (not voided, its bank line kept, among `fromBank`), and
  deleted its row goes back to the inbox. `bankInbox` and
  `ignoredBankTransactions` take `source` (`FEED`, `FILE`). An import
  leaves a `bankfile-` link off as it does a `plaid-` one, counted in
  `leftOut` as `bank-link`. README, *Bank statements*.
- **Bank statements in the bank inbox** (017 unit 5a):
  `uploadBankStatement(ledgerAccount, name, rows, uploadId, part)` puts the rows
  the app read from a statement in the inbox, on a server with Plaid or
  without; a row an earlier upload of the account had is skipped, by its
  `bankId` or copy for copy. `statementUploads` lists the uploads and
  `removeStatementUpload` takes one back out. `InboxEntry` gains `source`
  (`FEED`, `FILE`) and `uploadId`. README, *Bank statements*.
- **The bank inbox by ledger account, and the entries from the bank** (017
  unit 4): `bankInbox` and `ignoredBankTransactions` take `ledgerAccount`,
  each `waitingByAccount` count says its `ledgerAccount`, `journal` and
  `journalPage` take `fromBank: true`, and `me.bankFeed` says whether this
  server holds the company's bank connections. README, *Bank feed*.

- **A register row's other lines** (011 unit 28): `RegisterRow.otherLines`,
  the entry's lines on accounts other than the row's, in the entry's
  order, each as `Transaction.postings` shows a line, so a bank register
  can show the project on the expense's line without a second request.
  Worked out only for a request that asks for it; a page with more than
  100,000 of them in all is refused (`TOO_MANY_LINES`). README, *Register*.
- **Importing entries the app read** (017 unit 3): `beginImport` takes two
  more sources, `quickbooks-journal` and `quickbooks-transactions`, and
  `addToImport` takes their parts as `entries`, each as `appendTransaction`
  takes one, at most 5,000 a part. They go through the same review list:
  staged whole, an entry the books have skipped, approved as batches.
  README, *Entries the app read*.
- **Importing a Beancount file through a review list** (017 unit 2):
  `beginImport`, `addToImport` and `finishImport` send a `.bean` file in
  parts; the node reads it and stages its transactions and the accounts it
  opens, all or none, with nothing written to the books. `stagedImports` and
  `stagedImport` list what waits; `approveImport` writes entries as one
  batch, up to 2,000 a call, which `undoBatch` takes back out; and
  `discardImport` drops them. An entry the books already have is skipped.
  A node's own file, with its corrections' records, is refused: the clean
  download is the one to send. A file refused for entries dated before
  their accounts opened lists every such account (`notOpen`), to open
  earlier in one step. A bank feed's `plaid-` link is left off an imported
  entry, which is a plain one. The list is kept beside the books
  (`imports/`), on the server the file was sent to, in files only the
  node's user can read; a company has at most 10 imports being sent and 50
  in its list. README, *Importing a Beancount file*.
- **New entries in a batch** (017 unit 1): `changeTransactions` takes `add`,
  a new entry as `appendTransaction` takes one, beside its edits, voids,
  deletes and restores. One the books already have is passed over. The
  batch lists what it entered as `ADDED`, and `undoBatch` deletes them. It
  is what an import will write, so a bad one can be taken back out.
- **A chart of accounts opened in one call** (011 unit 27):
  `openAccounts(accounts)`, with a write key, opens up to 500 accounts, each
  with entries of its own (an opening balance), all or none. Every refusal
  is listed with its place; an account the books already have is skipped
  with its entries, so the same import twice changes nothing. It is the
  node's part of importing a QuickBooks Online chart of accounts from its
  CSV export, which the web app reads. README, *Open Many Accounts in One
  Call*.
- **Undoing a batch** (016 unit 4): `undoBatch(batchId)`, with a write key,
  at any time. Each entry still as the batch left it goes back to what it
  was; one changed since is left and listed. The undo is a batch too, so it
  can be undone. `TransactionBatch` gains `undoable`, `undoes` and `undoneBy`,
  `BatchChange.canUndo`, and `EntryChange.undoesBatch`. A new key in the
  file, `undoes-batch`, which only the node writes. README, *Several changes
  as one batch*.
- **Several changes as one batch** (016 unit 3): `changeTransactions(changes)`,
  with a write key, makes up to 100 edits, voids, deletes and restores, all or
  none. With any change refused nothing is written, and every refusal is
  listed with its place. The balance assertions are checked on what the batch
  comes to. A change that changes nothing is passed over, and the same batch
  sent again answers the first (`alreadyExisted`). `transactionBatches` and
  `transactionBatch(id)` list batches, and `EntryChange.batchId` names one in
  a history. `transactions(txids)` reads up to 100 entries in one call. A new
  key in the file, `batch`, which only the node writes. Upgrade every server
  of a company before the first batch. README, *Several changes as one
  batch*.
- **Voiding an entry** (016 unit 2): `voidTransactions(txids)`, with a write
  key, at most 100 a call, each voided or refused on its own. The entry stays
  in the lists and registers on its date, every line at zero
  (`Transaction.voided`, `RegisterRow.voided`), and no balance or report
  counts it or lists an account, payee or group for it. `entryHistory` shows
  a `VOIDED` change. A voided entry is restored or deleted, not edited
  (`VOIDED`); one from the bank feed isn't voided (`NOT_VOIDABLE`). A new key
  in the file, `voided`, which only the node writes. Upgrade every server of
  a company before the first void. README, *Voiding an entry*.
- **Restoring a deleted or voided entry** (016 units 1 and 2):
  `restoreTransactions(txids)`, with a write key, at most 100 a call, each
  restored or refused on its own. A deleted entry comes back as it was when
  it was deleted, a voided one as it was before the void, as the same entry
  in a new version, and `entryHistory` shows a `RESTORED` change with the
  version brought back (`EntryChange.restores`). One in the books and not
  voided is refused (`NOT_RESTORABLE`). One from the bank feed leaves the
  bank inbox again. The new version carries a new key, `restores-txid`, which
  only the node writes. Upgrade every server of a company before the first
  restore. README, *Restoring a deleted entry*.
- **A deleted entry says when the bank withdrew its transaction** (016 unit
  2): `deletedEntries { entries { transaction { bankChange { kind } } } }` is
  `REMOVED` on the server that holds the banks, so a person can be asked
  before restoring it. The bank's server now keeps a withdrawal after the
  entry is deleted, and a restored entry says `REMOVED` again.
- **When an entry was entered** (011 unit 26): `Transaction.enteredAt`, in UTC,
  on every entry made through the API or booked from the bank inbox, the same on
  every server. On an edited entry it is the edit's time. Null on one imported
  by `syncBank`, typed into the `.bean`, or written before 0.11.0. Sending an
  entry twice is still one entry, with its first time. The time is a new key in
  the file, `entered-at`, which a client can't send.
- **The command line for starting over and archives** (015, unit 5):
  `openledger company start-over`, `archives`, `restore`, `archive-file` and
  `delete-archive` on an installed server, and the same under `gl-node
  ledger`. `start-over`, `restore` and `delete-archive` ask for the company's
  name on a terminal, or take `--confirm NAME`. Bank connections are removed
  only with `--remove-banks`. A start-over, restore or delete the node
  refuses is in its log too, since the request may have timed out first.
  README, *Starting over and archives on the command line*;
  `docs/OPERATIONS.md`, *Starting a company over*.
- **Starting a company's books over** (build-log 015, unit 1). On the node
  endpoint, `startLedgerOver(name, keep: CLEAN_SLATE, confirmName)` gives a
  company empty books. Nothing is deleted:
  - The old books are archived in the company's folder, under
    `archives/<UTC time>-<kind>/`: the `.bean`, the bank inbox, the node key
    and `ledger.json`.
  - The company keeps its people, and every key keeps working. It also keeps
    its label, fiscal year start and other settings.
  - The new books are a mesh of their own, with a new node id. The company's
    other servers stay on the old books until the company is removed there
    and they are invited again.
  - `confirmName` must be the company's name (`NAME_MISMATCH`).
  - A start-over stopped part-way is finished by the next boot or
    `restartLedger`.

  `ledgerArchives(name)` lists a company's archives. README, *Starting a
  company over*.
- **Restoring, downloading and deleting archived books** (015, unit 2), on
  the node endpoint:
  - `restoreLedgerArchive(name, archive, confirmName)` puts an archive's
    books back, with their mesh and node id. The company's current books are
    archived first, so a restore can be undone. The people are the company's
    as they are now: anyone added since is written in, and anyone removed
    since is revoked. The company's other servers that stayed on the old
    books then send what they changed since, which counts too. Refused for
    an archive whose mesh or node key another company has, and for books that
    wouldn't start.
  - `ledgerArchiveFile(name, archive, form)` gives an archive's `.bean` as
    stored, or a clean Beancount file of it.
  - `deleteLedgerArchive(name, archive, confirmName)` deletes one for good.
  - `ledgerArchives` shows who made each archive, its entries, accounts
    and people, and its size on disk.

  README, *Restoring, downloading and deleting an archive*.
- **Starting over with the accounts kept** (015, unit 3):
  - `startLedgerOver(…, keep: KEEP_ACCOUNTS, …)` gives the company books
    with no entries and each account open now, as it is: its earliest open
    date, its currencies and its current metadata. Closed accounts stay in
    the archive. The answer's `accounts` says how many were kept. An account
    too big to write again as one `open` is refused by name
    (`INVALID_INPUT`), with nothing changed.
  - Every start-over keeps the app's dimensions (`ui-dimension` and
    `ui-dimension-value` records), and a restore writes the current ones
    into the restored books.

  README, *Starting a company over*.
- **Starting over and restoring with bank connections** (015, unit 4):
  - `keep: FETCH_AGAIN` keeps the accounts and this server's bank
    connections, and fetches each bank's transactions again at once, from
    the start, into an empty bank inbox.
  - `keep: DROP_BANK_ACCOUNTS` keeps every account but those a bank
    connection is mapped to.
  - `CLEAN_SLATE`, `KEEP_ACCOUNTS` and `DROP_BANK_ACCOUNTS` remove this
    server's bank connections at Plaid, for good, only with `removeBanks:
    true`. Without it they are refused `BANKS_CONNECTED`, naming the banks.
    The banks go after every other check and before the
    books move; one Plaid won't remove stops it (`BANK_REMOVE_FAILED`). The
    answer's `removedBanks` names them.
  - Each archive keeps its bank mappings (never a token) in `banks.json`;
    `ledgerArchives` shows `banks`.
  - A restore keeps the company's bank connections: each bank the archive
    had gets its mappings back, a mapping to an account the restored books
    lack is cleared, and each bank fetches again from the start at its next
    sync.

  README, *Starting a company over*.

## [0.10.0] — 2026-12-12

Entries can be edited and deleted, from the app and on every server of a
company, as in QuickBooks. Nothing in the books is changed or removed: a
delete adds an entry that reverses the old one, and an edit adds that and
the corrected entry. Lists and reports show each entry as it is now, and its
history shows every version, who changed it and when. An entry from the bank
feed can be edited, or deleted back to the bank inbox, and the books say when
the bank later changed or withdrew one. Also: Profit and Loss by project or
payee, and names for a company's other servers.

**Status: pilot,** as 0.9.0. One change is under *Breaking*: some unusual
GraphQL is now refused, which the web UI's queries never send. Everything
else is additive for clients.

**Upgrading:** from 0.9.0, `docs/OPERATIONS.md`, *To 0.10.0*. **Upgrade every
server of a company before anyone edits or deletes an entry:** 0.9.0 shows a
correction as entries of their own, and counts both of two servers' changes
to one entry. With the installer, `openledger upgrade --version 0.10.0`. The
installer is unchanged, so `--binary` alone works too.

**Known limits.**

- The 0.9.0 limits stand (below).
- **Where two servers change one entry before they sync,** the node's own
  `ledger.bean`, added up as plain Beancount, may be off for that entry. The
  API, the reports and the download (`/ledgers/<name>/ledger.bean`) are
  right.
- **Not yet:** voiding an entry (keeping the row, at zero), restoring a
  deleted entry, several changes as one with one undo, and closed periods.
  An entry can be changed whatever its date. A line with a total price
  (`@@`) can only be kept as it is.
- **Measured** on one ledger of 120,000 entries (10 cores): boot, memory and
  reads as 0.9.0's, and an edit or a delete in about 33 ms.

### Added

- **The download opens with its title and currencies** (011 unit 24, the
  UI's item 24): `option "title"`, the company's label or its name, and an
  `option "operating_currency"` for each currency of the income and expenses,
  the most used first; books with no income or expenses yet take their open
  accounts' currencies. Fava then shows its reports in them.
  README *Downloading the books as a Beancount file*.
- **`meshPeers`: every server a company syncs with, connected or not** (011
  unit 15, the UI's item 15). Each has its `id`, the `name` and `webAddress`
  this server's operator gave it, its network `addresses` (an admin's key or
  the operator's only), `connected` and `lastHeardFrom`. Any key may ask.
  `peers` is unchanged. README *The company's other servers*.
- **`setPeerDetails` on the node endpoint** names a company's peer on this
  server and says where its API is, with no restart. Kept in the company's
  `ledger.json` as the new **`p2p.peerDetails`**. **Rolling back:** 0.9.0
  refuses a file with that key, so clear every peer's details first (clearing
  the last one removes the key) and delete any `peerDetails` still there.
  README *Naming a company's servers*.
- **`groupedIncomeStatement`: Profit and Loss by project, expenses by vendor,
  income by customer** (011 unit 7b). `groupBy: {key: "ui-dim-project"}`, or
  any metadata key but the node's own, a line's own value winning over its
  entry's; or `{payee: true}`, payees as written. Each group's income,
  expenses and net, the lines with no value last, and the `total`, which is
  `incomeStatement`'s answer, all from one read of the books. Past 1,000
  values or 20,000 account balances it is refused (`TOO_MANY_GROUPS`), never
  cut short. Weighed like `incomeStatements`. README *Income Statement by project or payee*.
- **Entries can be edited and deleted** (014 unit 2): `editTransaction` and
  `deleteTransactions` (at most 100 a call), with a write key. An edit from an
  old version is refused with the current one (`NOT_CURRENT`), and so is a
  change that would break a `balance` assertion that is right now
  (`BREAKS_BALANCE_ASSERTION`). A total price (`@@`) can only be kept as it
  is (`TOTAL_PRICE`). `appendTransaction` with the very content of an entry
  changed or deleted since is refused (`NOT_CURRENT`, `ENTRY_DELETED`).
  `closeAccount` looks at current entries only, so a wrong date, once
  corrected, doesn't keep an account open. README *Edited and deleted
  entries*.
- **Entries from the bank feed can be edited and deleted** (014 unit 4a). An
  edit keeps the date, the `plaid-` link and the bank's line, first
  (`BANK_LINE_CHANGED`); `Posting.bankLine` marks that line. A delete puts
  the bank transaction back in the bank inbox, or among the ignored with
  `deleteTransactions`' new `excludeFromInbox`, and `bankOutcome` says which.
  On the server with the banks, one whose account no bank maps is refused
  (`BANK_NOT_CONNECTED`) unless excluded; from another server, the bank's
  server puts it back before its inbox is next used. Booked again, it is the
  same entry, and `entryHistory` shows a `POSTED_AGAIN` change. Only the node
  writes `follows-txid` and `excluded-from-inbox`. README *Entries from the
  bank feed*.
- **What the bank did to a booked transaction** (014 unit 4b). When Plaid
  later sends a booked transaction with another date or amount, or withdraws
  it, the books keep it as booked and the new `Transaction.bankChange` says so:
  `CHANGED` with the bank's date and amount now, or `REMOVED`, and `heardAt`.
  Only the server with the banks fills it in. Deleted, a changed one goes back
  to the bank inbox as the bank has it now, to be booked again; a removed one
  doesn't go back, and `bankOutcome` is the new `REMOVED_BY_BANK`, never
  refused `BANK_NOT_CONNECTED`. The bank inbox's file keeps what was heard
  (`bankChanges`). **Rolling back:** 0.9.0 drops it, and a withdrawal heard
  before isn't heard again (the bank sends it once): deleted later, its
  transaction goes back to the bank inbox. README *Entries from the bank
  feed*.
- **What the UI needs around corrections** (014 unit 4c, the UI's review).
  `Posting.totalPrice` marks a total price (`@@`), which an edit keeps only as
  it is (`TOTAL_PRICE`). `BREAKS_BALANCE_ASSERTION` gives the assertion's
  account and date as fields: `assertionAccount` and `assertionDate` in an
  edit's error, and on `TransactionDeletion`. `RegisterRow.bankChange` shows
  what the bank did, as on `Transaction`. `journal` and
  `journalPage(bankChanged: true)` list the entries the bank changed or
  withdrew, and `bankInbox { bankChanged }` counts them. README *Edited and
  deleted entries*, *Entries from the bank feed*.
- **What became of an entry** (014 unit 3), for any key. `entryHistory`, by any
  version's txid: its versions, and who changed it and when. `deletedEntries`:
  the latest deleted first. `journal` and `journalPage` take
  `includeCorrected`, for every record. `Transaction` has `entryId`, the same
  through every edit, and `current`. An edited entry keeps its place within a
  day, and its `register` row keeps its `id`: an entry without a `ui-id` goes
  by its `entryId` there. README *Edited and deleted entries*.
- **The books show an edited entry as it is now, and not a deleted one** (014
  unit 1). An edit or a delete adds a reversal, and for an edit the corrected
  entry, to the `.bean`; the journal, the registers, the reports, `verify` and
  the download use the current version only. Only the node writes
  `reverses-txid`, `replaced-by-txid`, `replaces-txid`, `edit-order`,
  `settles-txids` and `corrected-at`: an entry typed into the `.bean` with one
  is refused. README *Edited and deleted entries*.

### Breaking

- **Some unusual GraphQL is now refused,** on a company's endpoint and the
  node's (*Security*, below): `__typename` under an alias, a name over 128
  bytes, and query text over 256 KiB (send the data as variables). README
  *What a request may hold* lists every limit. The web UI's queries are all
  well within them.

### Security

- **A small request could stop a node** (011 unit 7c; every earlier version).
  Any key was enough, a read key included. A caller with no key could
  not, unless the node runs without auth.
  - **Crashes:** a few KB of nested brackets, or a long chain of unused
    fragments, ran the node out of stack and ended it, every company with it.
  - **A busy thread:** fragments that each repeat the next, 714 bytes for
    seconds and ten times longer for each further 93 bytes.
  - **Memory:** the same rows, `__typename`, a long alias, a large variable or
    an argument, repeated in one request. A field's selection was not counted
    in its weight.

  A request is now measured before it is read, and a report, list or mutation
  weighs more once over 63 fields are selected inside it. No field offers that
  many, so ordinary requests weigh what they did. The largest reports (120
  periods over many accounts) can still use a lot of memory.

## [0.9.0] — 2026-12-07

What a web UI asked for after 0.8.0. Income statements and balance sheets
for many periods from one read of the books, and a statement of cash flows.
A bank transaction split across several accounts, with every account not
open yet on its date named at once. The books downloaded as a clean
Beancount file that `bean-check` accepts.

**Status: pilot,** as 0.8.0. Every change is additive for clients: new
queries, a new route, and `ClassifyInput.account` now optional beside the
new `lines`. Nothing is under *Breaking*.

**Upgrading:** from 0.8.0, `docs/OPERATIONS.md`, *To 0.9.0*. With the
installer, `openledger upgrade --version 0.9.0`. No config key is added and
the installer is unchanged, so `--binary` alone works too.

**Known limits.**

- The 0.8.0 limits stand (below), with one change: the node's own ledger
  file still fails `bean-check` when an account was opened earlier, but
  the download (`/ledgers/<name>/ledger.bean`) is a file that passes it.
- **The download** may still fail `bean-check` on what the books themselves
  hold: a `balance` assertion that fails (`verify` reports it), a `pad` with
  no `balance` after it, a sale at cost matching no lot, or a `note`, `pad`
  or `balance` on an account never opened or dated before its `open`, as a
  file typed by hand or a peer could hold. README *Downloading the books as
  a Beancount file*. Behind the
  installer's proxy, the `default` company's file is at
  `/ledgers/default/ledger.bean`; `/ledger.bean` answers on the node
  itself only. A browser page on another origin can't read the file name
  the node sends, and names the file itself.
- **The statement of cash flows** is for books in one currency: with a
  currency conversion, or postings at a cost or a price, its sections need
  not add up to the change in cash. Bank mappings are each server's own,
  so two servers of a company can sort a mapped account that has no
  `ui-type` differently. A closing entry booked in the period into a real
  `Equity:Retained-Earnings` or `Equity:Net-Income`, as a company from
  QuickBooks keeps, takes the income out of `netIncome` and shows it as
  financing (`ui-cash-flow: operating` on that account sorts it back). Two
  bank accounts of different kinds mapped to one ledger account sort it by
  its root. README *Statement of Cash Flows*.

### Added

- **Several periods from one read of the books** (011 unit 12):
  `incomeStatements(periods: [PeriodInput!]!)` and `balanceSheets(dates:
  [Date!]!)`. Each answers a report per period or date, in the order
  asked, each the one `incomeStatement` or `balanceSheet` answers for it
  (the fiscal year split included), all from one state of the books, so
  a write can't make two columns disagree. At most 120 in one call,
  refused with `TOO_MANY_PERIODS` past that. A read key may ask. One pass
  of the postings serves every period. Each field weighs half the
  complexity budget: a request holds two such fields and nothing heavy
  beside them. The existing fields are unchanged.
- **The statement of cash flows** (011 unit 12b):
  `cashFlowStatements(periods: [PeriodInput!]!)`, by the indirect method.
  It gives net income, a row per account in operating, investing and
  financing with each section's total, each cash account's change, and the
  cash at the start and end. Each balance sheet account is sorted by its
  own `ui-cash-flow` key, else QuickBooks' rule for its `ui-type`, else the
  kind of the bank account mapped to it, else its root. Several periods
  from one read, at most 120, weighed as the other two; a period whose
  `from` is after its `to` is refused, `INVALID_PERIOD`. One currency: in
  books with a currency conversion or postings at a cost or price, the
  sections need not add up to the change in cash. Bank mappings are each
  server's own, not the books', so two servers of a company can sort a
  mapped account without a `ui-type` differently.
- **Splitting a bank transaction** (011 unit 4b, the UI's item 4):
  `ClassifyInput` takes `lines` (each an account, an amount in the bank's
  sign, and its own `metadata`) in place of `account`, which is now
  optional: exactly one of the two. The lines must add up exactly to the
  bank amount; at most 100; refused with `INVALID_INPUT` otherwise, writing
  nothing. Calls that give `account` read as before.
- **Every account not open yet, named at once** (011 unit 4b): when the
  ledger refuses a booking from the bank inbox `ACCOUNT_NOT_OPEN`, the
  node checks the bank side's account and every account the booking names
  against the transaction's date, and `BankBooking.notOpen` lists each not
  open yet (never opened, or opened after the date) with its first `open`
  (null when never opened), so a client can open them all earlier in one
  go. Before, the refusal named only the first, in its message. Every other
  refusal keeps its code (a malformed name, `INVALID_ACCOUNT_NAME`); a
  closed account is refused by the ledger as before, `ACCOUNT_CLOSED`.
- **The books as a Beancount file** (011 unit 8a): `GET
  /ledgers/<name>/ledger.bean` (and `/ledger.bean` for the `default`
  company), for any key the company accepts, answers a clean Beancount
  file as an attachment: no envelope metadata, one `open` per account (an
  account opened earlier no longer makes a file `bean-check` refuses), at
  most one `close`, the account metadata folded into the `open`s, and no
  access records or `document`s.

### Security

- Dependencies (`Cargo.lock` only): `serde_json` 1.0.151 to 1.0.157, for
  RUSTSEC-2026-0650 (parsing a JSON value from untrusted input can overflow
  the stack) and RUSTSEC-2026-0649 (a `RawValue` deserialized from a map
  skips JSON validation), both published 2026-12-06 and caught by the
  release's audit. The node parses JSON from outside with it: request
  bodies, peers' messages and Plaid's answers. In the same update, two of
  0.7.0's allowed warnings go: `rustix` 1.1.4 to 1.1.6 (RUSTSEC-2026-0486,
  unsound) and `pin-project-lite` 0.2.17 to 0.2.19 (yanked). `cargo audit`
  then finds no vulnerability; two allowed warnings remain, `chrono`
  unmaintained (RUSTSEC-2026-0543) and `paste` unmaintained
  (RUSTSEC-2024-0436, a compile-time macro through iroh).

## [0.8.0] — 2026-12-03

What a web UI asked for after 0.7.0. An account can be opened earlier, for
history older than it, such as a bank feed's. A request that runs past the
timeout gets an answer a browser can read: `504`, coded `REQUEST_TIMEOUT`.
`/health` tells its version without a key and, with one, when the node
started and its books were ready. A restarted company no longer stays
stopped for its port.

**Status: pilot,** as 0.7.0. Every change is additive for clients, with
two exceptions, both under *Breaking*: a timed-out request is answered
`504` where it was `408`, and `/health` without a key answers with the
status and the version, a loopback node's too, where a loopback node told
everything and a public node the status alone (a node with auth off still
tells everyone everything).

**Upgrading:** from 0.7.0, `docs/OPERATIONS.md`, *To 0.8.0*. With the
installer, `openledger upgrade --version 0.8.0`; `--binary` alone runs the
0.7.0 installer, whose check of `/health` stops the upgrade: add
`--installer` with 0.8.0's `install.sh`.

**Known limits.**

- The 0.7.0 limits stand (below).
- **An account opened earlier** has two `open` lines in the ledger file,
  and `bean-check` refuses the second, so the file no longer passes it as
  it is. gl-node and every release since 0.1.0 read it. A peer's second
  `open` could already put one there.

### Breaking

- **A timed-out request is answered `504`, which a browser can read** (011
  unit 20, the UI's item 20). The request timeout (`http.requestTimeoutSeconds`)
  wrapped the node's routes outside their CORS layer, so its `408` went out
  without `Access-Control-Allow-Origin` and with an empty body, and a
  browser blocked it as if the node were down. It is now inside CORS, and it
  answers **`504`** with the CORS headers of any other answer and a GraphQL
  error coded `REQUEST_TIMEOUT`, saying the work may still be running, so
  look before trying again and not at once (no `Retry-After`). Not `408`:
  browsers resend a request answered 408 on their own, a POST too, unseen
  by the page (Chromium on a reused HTTP/1.1 connection; Firefox on HTTP/2,
  behind the installer's Caddy too, and on an HTTP/1.1 request a second
  old), so a timed-out write was sent again. A client that matched `408`
  must match `504` or the code. Its request line now says `status=504` and
  names the key holder (target `http`), where it said `user=- status=-
  cut_short=true` as a stranger's line, hidden by `--no-strangers` and
  `request-log key-holders`; a key holder's request cut short by a hang-up
  now names them too. README *Configuration* (`http.requestTimeoutSeconds`)
  and *Request log*.
- **`/health` without a key: the status and the version, on every node**
  (011 unit 8c). The key decides what `/health` tells, wherever the node is:
  without a key, or with a wrong one, `{"status":"ok","version":"…"}` and
  nothing else; with a valid key, everything (`heads`, `peers`, `version`,
  `startAt`, `finishedAt`); a node with auth off (loopback only), everything
  to everyone. Before, a loopback node told every caller everything, and a
  public node told a caller without a key `{"status":"ok"}` alone. A monitor
  that read `heads` or `peers` from a loopback node without a key must now
  send `X-Api-Key`. A public node now tells strangers its version, which
  names the advisories that apply to it (L-09): to keep the bare
  `{"status":"ok"}`, set `"http": { "healthShowsVersion": false }` once it
  runs this release (an older one refuses the key). README *Health Check*.

### Added

- **`/health` says when the node started and its books were ready** (011
  unit 8): `startAt`, when the gl-node process started, and `finishedAt`,
  when that company's ledger finished starting, both RFC 3339 in UTC to the
  millisecond: `startAt` changes only when the node restarts, `finishedAt`
  also when the company does. Only with a valid `X-Api-Key` (or on a node
  with auth off): a start time says when the node was last restarted, and
  so patched (L-09). README *Health Check*.
- **`http.healthShowsVersion`** (011 units 8b and 8c), on by default: `false` hides
  the version from a caller without a key, who then gets L-09's bare
  `{"status":"ok"}`. The installer's checks of `/health` through Caddy (an
  installer run's last, `openledger node-endpoint`'s) accept exactly either
  answer, so a node can be upgraded with this release's installer whichever
  it gives (an upgrade with `--binary` alone runs the 0.7.0 installer, which
  wants the bare answer: add `--installer`). A new config key: a node older
  than 0.8.0 refuses a config that has it, so take it out before rolling
  back. README *Configuration* and *Health Check*.
- **`openAccountEarlier(name, date)`: an account opened earlier** (011 unit
  3c, asked by the UI). History older than an account, such as a bank
  feed's, was `ACCOUNT_NOT_OPEN`, and nothing could move an account's
  opening date. The mutation writes a second `open` of the account, dated
  earlier, with the currencies of its first; nothing written before is
  changed, and every release accepts the record from a peer. The account's
  `openedOn` becomes the new date, and its metadata's `entered-by` names
  who opened it earlier. Refused with `NO_SUCH_ACCOUNT`, `OPEN_NOT_EARLIER`
  (a date on or after its opening), and `CLOSED_BEFORE_OPENED` (a `close`
  dated before its opening). A write key, as `openAccount`. README *Open an
  Account Earlier*.

### Fixed

- **A restarted company no longer stays stopped for its port** (011 unit
  21, the UI's item 21): a company on a fixed `p2p.listenPort` that
  restarts (`restartLedger`, `acceptLedger`, `ledger accept`) bound the port
  the stopped endpoint could still be holding, failed with "Failed to bind
  sockets" (`START_FAILED`) and stayed stopped — 4 runs in 18 of the UI's
  tests on a busy machine, and once in 0.7.0's own release run. Its
  endpoint now waits up to 5 s for the port to be let go of, then binds; a
  port another program holds still fails, then. README *Several ledgers*.

## [0.7.0] — 2026-12-02

The first release with files since 0.5.0: it holds everything of 0.6.0
(its `v0.6.0` tag, on dee54ce, shipped no files) and what a web UI asked for
since. Pages say how many rows they hold; answers come compressed; the
journal lists newest first, in the order every node shares, and by a link's
start (the bank feed's entries); an account's register takes its
sub-accounts and gives each row's balance within the period (a P&L Detail);
the bank feed's inbox lists and restores what was ignored and answers by
bank account; and each bank account shows its own balance as Plaid last
gave it. One long request no longer holds up the node's other requests.

**Status: pilot,** as 0.6.0. Every change is additive for clients, with
three exceptions: `journal` lists in the shared order, so a node that
received an entry out of date order lists it in its place, not last; a
register row's `exact` also covers its new `periodBalance` (with `from`,
false when either figure is rounded); and the request timeout
(`http.requestTimeoutSeconds`, 30 s) now ends a long read on time with
`408`, where a read that held its thread to the end used to finish and
answer late — the work still runs to its end on its thread, so a client
should not retry such a read at once.

**Upgrading:** from 0.6.0 or from 0.5.0, `docs/OPERATIONS.md`, *To 0.7.0*.
With the installer, `openledger upgrade --version 0.7.0`.

**Known limits.**

- The 0.6.0 and 0.5.0 limits stand (below).
- **A bank account's balance** is as fresh as the last connect,
  `refreshBankAccounts`, or sync page listing the account; a sync page lists
  only the accounts with transactions on it, and Plaid may cache its
  figures.
- **A register with `subaccounts`** reads each account's lines on its own,
  so an entry with lines on several of them is read once for each.
- **A disconnected bank's ignored transactions** stay listed, and cannot be
  restored (`BANK_NOT_CONNECTED`): disconnecting drops only what waits.
- **At most 256 company requests run at once** on the node; past that a
  request waits its turn, and the wait counts against its request
  timeout. One the timeout ends frees its company's slot while its work
  runs to its next await.

### Added

- **Compressed answers** (011 unit 14, the UI's api-gaps item 14): a
  GraphQL answer of 1 KiB or more comes gzip- or brotli-compressed, at
  level 4, to a client that asks (`Accept-Encoding`), on `/graphql`,
  `/ledgers/<name>/graphql` and `/node/graphql`; smaller answers,
  `/health`, and clients asking for neither stay plain. A long journal is
  about 7 times smaller on the wire with gzip, 8 with brotli. README
  *Compressed answers*.
- **The journal newest first, and pages with their total** (011 unit 13,
  the UI's api-gaps item 13): `journal(newestFirst: true)`, and
  `journalPage(…)` and `registerPage(…)`, with the same arguments as
  `journal` and `register`, answering `{ entries total }` and `{ rows
  total }`: the page and how many the filters match before `limit` and
  `offset`, from one read of the books, so the count always matches the
  page. README *Journal* and *Register*.
- **Ignored bank transactions, listed and restored** (011, the UI's
  api-gaps item 1): `ignoredBankTransactions(itemId, first, offset)`, the
  latest ignored first with who, when, why and the transaction as it
  waited, and `restoreBankTransactions(transactionIds)`, which puts each
  back in the inbox. An ignore now keeps the transaction, kept up to date
  with Plaid's changes (one Plaid removes leaves the list); one ignored
  before this version kept none, is listed without it and refused
  `NO_DETAILS`; one of a bank since disconnected is refused
  `BANK_NOT_CONNECTED`. Both need a write key. A node rolled back to 0.6.0 reads
  the inbox and drops the kept details at its next write. README *Bank
  connections (Plaid)*.
- **The bank feed's entries of an account** (011 unit 5b, the UI's api-gaps
  item 5): `journal(linkPrefix:)` and `journalPage(linkPrefix:)` keep the
  entries with a link that starts with the prefix, written with or without
  its `^`. With `linkPrefix: "plaid-"`, `account` and `newestFirst: true`,
  that is what the feed booked to one account, newest first with its
  total. README *Journal* and *Bank connections (Plaid)*.
- **The bank inbox by account** (011 unit 2d, the UI's api-gaps item 2):
  `bankInbox(accountId:)` and `ignoredBankTransactions(accountId:)` narrow
  the page and its total to one bank account. The inbox's page gains
  `waitingByAccount { itemId accountId waiting }`, how many wait in each
  account (of `itemId`'s bank, or every bank), whatever `accountId`, from
  the same read. An ignore written before this version kept no account and
  is listed only without `accountId`. README *Bank connections (Plaid)*.
- **A register of an account and its sub-accounts** (011 unit 6b, the UI's
  step 16, P&L Detail): `register(subaccounts: true)` and
  `registerPage(subaccounts: true)` give the lines of the account and of
  every account under it, grouped by account in tree order, each row with
  its new `account` field and that account's own balance; the filters,
  paging and total run over them all. `RegisterRow.account` is on every
  row. README *Register*.
- **The bank's own balance** (011 unit 3b, the UI's api-gaps item 3):
  `BankAccount` on `connectedBanks` gains `currentBalance`,
  `availableBalance`, `balanceReadAt` and `balanceUpdatedAt`: the balance
  Plaid sends at connect, at `refreshBankAccounts` and on sync pages,
  until now dropped, with no new call to Plaid. `currentBalance` is in the
  ledger's sign (a card's or a loan's negative). README *Bank connections
  (Plaid)*.
- **A register's balance within the period** (011 unit 6c, the UI's P&L
  Detail): `RegisterRow.periodBalance`, the account's running sum from
  `from` (zero just before it), per currency, whatever `where` or the
  order; a currency with no line since `from` is not listed; without
  `from`, the same as `balance`, which keeps its meaning. `exact` now
  covers both: with `from`, a row's `exact` is false when either figure is
  rounded. README *Register*.

### Fixed

- **One long request no longer holds up the node** (011 unit 18, the UI's
  api-gaps item 18): a company's GraphQL request ran on an async worker,
  and a long read — a year's journal of 10,000 entries — held that worker,
  so another company's request waited until it ended (689 ms beside an
  800 ms journal, on a debug build on a 10-CPU machine). Each request to
  `/graphql` and `/ledgers/<name>/graphql` now runs on the runtime's
  blocking pool, at most 256 at once on the node (past that a request
  waits its turn); the small request answers in a few milliseconds. The
  request timeout now ends a long read on time (`408`), where one that
  held its worker used to answer late; its work runs on to its next
  await. README `http.maxRequestsPerLedger`.
- **`journal` lists in the order every node shares** (011 unit 13): date,
  then lamport, then txid, as `register` already did. It listed boot's
  order then arrival's, so an entry a node received dated before others
  listed last until a restart, and two nodes could list the same entries
  differently.

### Security

- Dependencies (`Cargo.lock` only): `curve25519-dalek` 5.0.0 to 5.1.0,
  compiled in through iroh, for RUSTSEC-2026-0620 (a scalar multiplication
  bug in its AVX-512 backend), published 2026-11-29 and caught by the
  release's audit. The 4.1.3 our signatures use (`ed25519-dalek` 2) has no
  fixed 4.x, and builds here never compile that backend (it needs a nightly
  compiler); the advisory is ignored for it in `.cargo/audit.toml`, with
  the evidence and when to retire it. `cargo audit` then finds no
  vulnerability; four allowed warnings remain: `chrono` unmaintained
  (RUSTSEC-2026-0543), `paste` unmaintained (RUSTSEC-2024-0436), `rustix`
  1.1.4 unsound (RUSTSEC-2026-0486) and `pin-project-lite` 0.2.17 yanked.

## [0.6.0] — 2026-11-29

The API a web UI builds on. The schema is published for clients to generate
code from; `me` says who a key is and what it may run; a company has a
display label and a fiscal year start. Accounts, entries and their lines
carry a UI's own metadata, and a UI keeps records of its own (dimensions,
later rules and templates) in the books, all signed and replicated, with the
node checking only their form and size. New reads: an account's register
with running balances, entries by link, the trial balance per currency, and
the balance sheet's Net Income split at the fiscal year. Rate limits count a
key on its own rather than its office's address, and the installer can serve
the node endpoint for a UI that adds companies.

**Status: pilot,** as 0.5.0. Every change is additive for clients: the
trial balance's one-figure fields are deprecated, not removed. What a 0.5.0
client asks answers as before, with two exceptions: `balanceSheet`'s equity
for a company that sets a fiscal year start or keeps a real
`Equity:Net-Income` account (its computed line now joins that account's
row), and when a `429` comes (a key has its own budget). Run it beside your
existing books before relying on it.

**Upgrading from 0.5.0:** `docs/OPERATIONS.md`, *Upgrading* and *To 0.6.0*.
With the installer, `openledger upgrade --version 0.6.0` (the installer adds
`openledger node-endpoint`, off).

*Tagged (`v0.6.0`, dee54ce) but published with no release files: upgrade to
0.7.0 instead, which holds all of it.*

**Known limits.**

- The 0.5.0 limits stand (below).
- **A record typed into the `.bean` by hand on a v2 node** is counted against
  the 100-key cap one key short (the format marker): one with exactly 96 body
  keys can be adopted and then refused by peers. API writes are counted in
  full.
- **The fiscal year start, like the label,** counts from any node of the
  mesh, not only `auth.adminNodes`.
- **The register and the balance sheet with a fiscal year start** read every
  line of the account, or every transaction three times, per call, whatever
  the page.

### Added

- **The GraphQL schema is published** (011 unit 1): `docs/api/schema.graphql`
  is what a ledger's endpoint serves, `docs/api/node-schema.graphql` what
  the node endpoint serves, for clients to generate typed code from. A test
  fails when the code and the files differ; `cargo xtask schema` rewrites
  them. README *The published schema*.
- **`me`, and a company's display label** (011 unit 2): any key may ask
  `me` for the company's name and label, its role (`OPERATOR` for the
  node's own key), the person's id, name and expiry, and `allowedFields`:
  every query and mutation it may run on this node, its role's less what
  this node's settings refuse (the bank feed where this node does not hold
  it, Plaid's sandbox helpers off the sandbox, `updateBankWebhooks` without
  a webhook URL, the people fields without an access list and their
  changes off `auth.adminNodes`). The label ("Acme Plumbing LLC" for `acme`) is a record in
  the books, `event "openledger-label"`, the same on every server of the
  company; an admin sets it with `setLabel`, or it is given at creation:
  `addLedger(…, label)`, `gl-node ledger add NAME --label "…"`, `openledger
  company add NAME --label "…"`. The node endpoint's `ledgers` lists it.
  README *Who am I, and the company's label*.
- **CORS preflights may be kept two hours** (`Access-Control-Max-Age:
  7200`), so a browser UI sends one preflight per path, not one per
  request.
- **The trial balance per currency** (011 unit 2a): each row's `debits`
  and `credits`, and `totalDebits` and `totalCredits`, give each currency
  on its own, as the balance sheet and income statement already do. Until
  now an account's currencies were added into one figure, so `10 USD` and
  `-5 EUR` read as `5`, with no currency. Those figures, `debit`, `credit`,
  `totalDebit` and `totalCredit`, are still served for clients written
  against 0.5.0 and are marked deprecated; a later release removes them
  under *Breaking*. README *Trial Balance*.
- **The node endpoint through the installer's HTTPS, when you turn it on**
  (011 unit 2b): `openledger node-endpoint on` forwards
  `https://DOMAIN/node/graphql` (the operator key only: list, add, remove
  and restart companies) for a UI that adds companies itself; `--from
  ADDRESS` (an address or a range, as many as you like) only from those;
  `off` stops it, and alone it says which. It restarts Caddy, not the node,
  and puts the old setting back if Caddy does not come up. Off on new and
  upgraded servers; an upgrade keeps whatever is set. The installer's
  `--node-endpoint` turns it on at the end of the run; `openledger status`
  shows it. OPERATIONS *The node endpoint in a browser* says what the
  operator key in a browser means, and how to give the node a new one.
- **Rate limits per key** (011 unit 2c): a caller with a key a company
  accepts (a person, or the operator key) is counted by who it is, 120
  GraphQL requests a minute on each company by default, whatever address it
  comes from. The people of one office no longer share 60 a minute. Requests
  without such a key stay counted per address, 60 a minute, and so does
  every caller on a node with auth off. The node endpoint counts the
  operator key the same way, and charges anyone else per address before its
  `401`. Both are settings, `http.rateLimit.perKey` and
  `http.rateLimit.perAddress`, each `10`–`6000`, refused at boot outside
  that. `/health` and the webhook routes are unchanged. README
  configuration table; OPERATIONS *The rate limit is per key and ledger*.
  An older binary refuses a config with `http.rateLimit`: take it out
  before a rollback.
- **Account metadata** (011 unit 3): `openAccount(…, metadata)` writes `ui-`
  keys on the `open` (a UI's display name, code, category, a UUID), and
  `updateAccount(name, metadata)` changes them as an account record,
  `event "openledger-account"`, signed and replicated: only the keys given
  change, an empty value clears one, and each key's latest value wins on
  every node. `accounts` returns `metadata`, every key of the `open`s but
  the node's own. gl-node checks only a key's form (`ui-`, Beancount's key
  rules, 100 characters) and a value's size (1,000 characters, no
  control character);
  what a key means is the client's. `updateAccount` takes the write role;
  an account never opened is `NO_SUCH_ACCOUNT`, a new code. README
  *Account metadata*.
- **Metadata on entries and lines, and entries by link** (011 unit 4):
  `appendTransaction`'s input and each posting take `metadata`, by the
  account rule (`ui-` keys of at most 100 characters, values of at most
  1,000), part of the entry's content and so of its txid; `Transaction` and
  `Posting` return it. A `ui-id` per entry tells two look-alike entries
  apart, and a retry with the same one is `alreadyExisted`. `journal`
  takes `link`, with or without its `^`: the entries carrying it, paged
  after the other filters. Bank imports write no metadata, as before.
  Every write the API makes, `openAccount`, `updateAccount` and `setLabel`
  included, counts its metadata keys as the record will be stored, with
  the envelope the node adds (up to five keys), so a record at the cap is
  refused with `RESOURCE_LIMIT_EXCEEDED` rather than written and then
  refused by every peer and quarantined at this node's next start.
  README *Append a Transaction* and *Journal*.
- **The UI's own records** (011 unit 5): `writeRecord(type, description,
  date, metadata)` writes a Beancount `event` whose type starts with `ui-`
  (dimension definitions and values, later bank rules and templates),
  signed and replicated, with the node's `by` and a fresh `record`;
  `records(type)` lists a type's records in fold order (lamport, then
  content id), the same on every node, paged like `journal`. gl-node checks
  the form only (`ui-` and lowercase letters, digits and `-` for the type;
  a description of 1 to 1,000 characters; `ui-` keys); what a type means is
  the UI's. `custom` stays refused (CT-15), so a mesh upgraded one server
  at a time keeps working. A record holds about 93 client keys (100 with
  the node's own). README *The UI's own records*.
- **The register** (011 unit 6): `register(account, from, to, where,
  oldestFirst, limit, offset)` lists one account's lines, newest first by
  default, each with the account's balance just after it per currency,
  from its first entry whatever the filters; the order is the one every
  node shares (date, lamport, txid, the line's place), sorted per call so
  a late arrival takes its place. `where` keeps the rows carrying every
  `{ key, value }`, a line's own key overriding the entry's; a row's `id`
  is `<ui-id or txid>:<line>`. README *Register*.
- **The fiscal year start, and Net Income split in two** (011 unit 7a):
  `setFiscalYearStart(start: "MM-DD")` (admin) writes `event
  "openledger-fiscal-year"`, the latest winning, and `me` returns
  `fiscalYearStart`. Once one is set, `balanceSheet` shows
  `Equity:Retained-Earnings` (every year before the fiscal year containing
  `at`) and `Equity:Net-Income` (that year up to `at`) in place of the one
  all-years `Equity:Net-Income`: what that line holds changes for a
  company that sets a start. With none set it stays as it was. A real
  account named `Equity:Retained-Earnings` or `Equity:Net-Income` now takes
  its computed line into its own row, start or none, rather than appearing
  twice. README *Balance Sheet*.

### Fixed

- **A power cut no longer leaves an installer's file empty.** The
  installer wrote its files (the Caddyfile, `compose.yml`, `settings`, the
  operator key's `env`, `secrets.env`, the node endpoint's file) in place
  and never synced them; `openledger request-log` and `node-endpoint`
  renamed theirs unsynced. A power cut seconds after one could bring the
  server back with an empty file: the install rehearsal's VM came back
  with an empty Caddyfile, and Caddy did not start, so nothing served.
  Each is now written beside the file, synced to the disk and renamed over
  it, so a power cut leaves the old file or the new one. A backup is on
  the disk before it is named, an upgrade's rollback record before the
  upgrade starts, and a restore's books and its mark before the node is
  started on them. Present since the installer (0.3.0); nothing to do on
  upgrade. A rollback to 0.5.0 runs 0.5.0's installer, which writes as
  before.
- **`fireSandboxWebhook` needs `plaid.webhookUrl`** (the UI's api-gaps item
  16): without one, the bank has no webhook and Plaid refused the fire
  (`SANDBOX_WEBHOOK_INVALID`), yet `me` listed it. Now `me` leaves it out,
  as it does `updateBankWebhooks`, and it is refused with
  `PLAID_NO_WEBHOOK_URL`, nothing sent.
- **A sandbox bank is given the webhook address** (item 17):
  `connectSandboxBank` sent Plaid no `plaid.webhookUrl`, so the bank had
  none until `updateBankWebhooks`; it now gets it as it is made, as a bank
  connected through Link does. A bank connected before the URL was set
  still needs `updateBankWebhooks` once.

## [0.5.0] — 2026-11-24

Node logs you can read. Every HTTP request writes one line — the company,
who asked, whether it was a query or a mutation and which fields it ran,
the status and the time, never the request's data — and the bank feed's
steps write their own (connected, fetched, booked, ignored, mapped). On a
server set up by the installer, `openledger logs` reads them like `heroku
logs --tail`, and `openledger request-log` chooses which requests are
logged. Two fixes to what reaches the log: a ledger name in a URL can no
longer forge a line (L-158), and the Docker images no longer undo the
filter that keeps a stranger's failed handshakes quiet (L-159).

**Status: pilot,** as 0.4.0. The bank feed has now run against Plaid's own
sandbox — a sandbox bank connected without Link, mapped, fetched into the
inbox and booked, a login needed again, disconnected — with no fault found.
Not yet run there: webhooks, Link and banks that log in on their own site,
and `syncBank` importing a bank's history (it ran, with nothing left to
import). The installer has not yet run on servers at a provider with real
domains. Run it beside your existing books before relying on it.

**Upgrading from 0.4.0:** `docs/OPERATIONS.md`, *Upgrading* and *To 0.5.0*.
With the installer, upgrade with `--version 0.5.0` (L-159's fix is in the
installer's image).

**Known limits.**

- The 0.4.0 limits stand (below).
- **Nothing bounds how many request lines** a caller with no key writes
  (010, the maintainer's decision): `openledger request-log key-holders`, or
  a rate limit at the proxy, if strangers' requests crowd out the rest.
- The request line names what ran, not its data: no query text, no
  argument, no value, by design.

### Added

- **A request log** (009 unit 1, 010): the node writes one line for every
  HTTP request, target `http`, like a Heroku router line — `ledger method
  path operation kind fields user status errors ms client`. `INFO` below
  400 (a passing `/health` included), `WARN` for 4xx, 5xx and a request
  cut short (a refused or failed request, not a fault of the node). A
  request no key let through to GraphQL has the target `http::stranger` (every `/health` too). On by default;
  `RUST_LOG=…,http=off` turns it off, `…,http::stranger=off` strangers'
  lines only. README *Request log*.
- **Plain text off a terminal:** the node's log has no colour codes when its
  output is not a terminal (`docker logs`, a file, a log shipper). This
  changes the log's bytes for anyone who parsed the escape codes.
- **`openledger logs [COMPANY] [--tail] [--since TIME] [--http] [--no-strangers] [-n N]`** on
  a server set up by the installer (009 unit 2): the node's log, like
  `heroku logs --tail`. A company's name shows only its lines (`acme` leaves
  out `acme-eu`), `--http` only the request lines, `--no-strangers` without
  the ones no key let through. Each argument is checked before it reaches
  `docker` or `grep`, and control characters are dropped before the
  terminal.
- **`openledger request-log [on|off|key-holders]`** (010): which requests
  the node logs — every one (the default), none, or only those a key let
  through — as the `RUST_LOG` line in `/opt/openledger/env`; it restarts
  the node (its earlier log lines go with the old container), and changes
  nothing if a `RUST_LOG` it did not write is there or in `secrets.env`.
  Alone, it says which, and whether the running node was started with it.
- **Bank-feed lines in the node's log** (found in the first run against
  Plaid's sandbox): booking and ignoring from the inbox each write a line
  with counts (`booked=… not_booked=…`, `ignored=… not_ignored=…`);
  mapping a bank account writes the bank, the account, the ledger account
  and the start date, and unmapping one the bank and the account. No
  amount, payee or reason is logged.
  README *Bank connections (Plaid)*.
- **Every request in `docs/api/openledger.insomnia.json` is named** and
  sends its `operationName`, so the request log shows `operation=SyncBank`
  rather than `-`.
- **`kind=` and `fields=` in the request line** (010's follow-up): what ran
  — whether a `query` or a `mutation`, and the root fields of the operation
  the node runs (`kind=mutation fields=syncBank`,
  `kind=query fields=bankInbox,connectedBanks`) — whatever the client named
  its request, or if it named none; what was asked shows too when it did not
  run (a field the node lacks, a role that does not allow it). Never an
  alias, an argument or a value; at most eight, then `+N`, within the
  line's 512 bytes; `-` when the node read no query or would run none.
  README *Request log*.

### Security

- Dependencies (`Cargo.lock` only): `url` 2.5.8 to 2.5.9, and
  `form_urlencoded` 1.2.2 to 1.2.3 with it, compiled in through iroh,
  hickory, reqwest and tower-http, for RUSTSEC-2026-0592 (a stack overflow
  in `Url::origin()` on nested `blob:` URLs; no code of ours calls it),
  published 2026-11-20 and caught by the release's audit. `cargo audit`
  then finds no vulnerability; three allowed warnings remain: `paste`
  unmaintained (RUSTSEC-2024-0436) and `rustix` 1.1.4 unsound
  (RUSTSEC-2026-0486), as in 0.4.0, and now `chrono` unmaintained
  (RUSTSEC-2026-0543): unlike those two, a direct dependency, with no
  fixed version; tracked as T106.
- The Docker images no longer set `RUST_LOG=info` (L-159): it replaced the
  node's own filter, `info,iroh::protocol=error`, so every node run from an
  image — the installer's included — logged one `WARN` from iroh per failed
  handshake on its public QUIC port, unthrottled (what L-72's filter is
  for). An installed server takes the fix when it upgrades to a release
  with it (`openledger upgrade --version …`; `--binary` alone runs the old
  installer, which still writes it: add `--installer`). The installer now
  names the node's image by its definition as well as the binary and the
  base, so it builds its own image even where an older installer built one
  for the same binary — before, it kept the image an older installer had
  built, `RUST_LOG=info` and all, and listed it as `(unchanged)`. If you
  run the image with your own `RUST_LOG`, keep `iroh::protocol=error` in
  it.
- The request log never carries the key, a header, the body, the query
  text, its variables or the URL's query string, and every value a caller
  chose is checked or escaped (CR and LF included, which tracing does not
  escape), so no value can start a line; every line is under 512 bytes.
  **Nothing bounds how many** (010, the maintainer's decision): every
  request writes its line, a stranger's too, so a caller with no key can
  write as fast as it sends requests and push older lines out of the log's
  rotation. M-41's budget no longer covers the request line; the request
  guard's own refusal lines keep theirs. README *Request log*.
- A folder in `ledgersDir` whose name is not a valid ledger name is logged
  escaped, so a newline in it cannot start a line.
- A request to `/ledgers/NAME/graphql` can no longer forge a line in the
  node's log through the ledger name (L-158, 009 unit 0). The rate limiter's
  warnings (an untrusted peer sending `X-Forwarded-For`, L-37; a full client
  table, M-21) are written inside a span naming the ledger, and that span
  took the name as the caller sent it, percent-decoded and unchecked:
  `/ledgers/x%0A…/graphql` put a newline in the line and started a forged
  one, up to about 64 KiB long. The span now shows a name only when it is a
  valid ledger name, and `-` otherwise (M-41's rule).

## [0.4.0] — 2026-11-15

Bank feeds through Plaid. A company's banks are connected on the one node
that holds them (`plaid.enabled`; the operator's Plaid credentials and a
store key in the environment): Plaid Link in the client app, the access
tokens kept encrypted on the node, accounts mapped to ledger accounts, and
new transactions fetched — by an admin or by Plaid's webhooks — into a
**bank-feed inbox**, where a bookkeeper books each to the account they
choose, or ignores it. `syncBank` still imports straight into the books for
those who want that. Logging in again, banks that log in on their own site
(OAuth), consent notices and bank health over GraphQL.

**Status: pilot,** as 0.3.0. The Plaid integration is tested against a mock
of Plaid's API; it has not yet run against Plaid's own sandbox. The installer
has not yet run on servers at a provider with real domains — that rehearsal
installs this release. Run it beside your existing books before relying on
it.

**Upgrading from 0.3.0:** `docs/OPERATIONS.md`, *Upgrading* and *To 0.4.0*.

**Known limits.**

- The 0.3.0 limits stand (below): no TLS in the node, Format v2 on every node
  of a mesh, histories in memory, backups kept on the server, `pad` not
  synthesized, Linux amd64 and arm64 binaries.
- One Plaid account and one Plaid environment per node; a company's banks on
  one node of its mesh. The bank-feed inbox is that node's file, not
  replicated: other nodes see a transaction once it is booked.
- Webhooks need the node reachable by Plaid over HTTPS; without them banks
  are fetched on demand. A full inbox (20,000 waiting) stops webhook fetches,
  shown in the node's log only.
- Multi-factor sign-in before Link is the client app's; nothing in the node.
  No Android package name for Link yet.
- A booking is one account per transaction; splitting one, or matching it to
  an entry already in the books, is not in this release.

### Security

- Dependencies (`Cargo.lock` only): `hickory-proto`, `hickory-net` and
  `hickory-resolver` 0.26.1 to 0.26.3, compiled in through iroh's DNS, for
  twenty advisories published since 0.3.0 (RUSTSEC-2026-0487 to 0491, 0506
  to 0509, 0513 to 0520, 0539 to 0541: DNSSEC validation, malformed records
  and resolver loops). `cargo audit` then finds no vulnerability; two
  allowed warnings remain, `paste` unmaintained (RUSTSEC-2024-0436, as
  before) and `rustix` 1.1.4 unsound in its xattr functions
  (RUSTSEC-2026-0486; no code of ours calls them, it comes through
  `async-io`).
- Plaid's webhook keys and the limits on asking Plaid for them are kept once
  for the node rather than once for each ledger (007 step 6e): every company
  shares the one Plaid account, so a stranger's made-up key ids spend at most
  sixty fetches a minute of it however many companies the node serves.
- Plaid's webhooks (007 step 6d) are answered at `/ledgers/<name>/plaid/webhook`
  without an API key, so each call must prove it is Plaid's: an ES256
  `Plaid-Verification` JWT, by a key Plaid publishes (its id checked, asked
  about again hourly, dropped once Plaid refuses it or sets it to expire,
  refused after a day unconfirmed), at most five minutes old, carrying the
  SHA-256 of the exact body; anything else is 401 and does nothing, as is a
  signed call about no bank the ledger holds. Bodies are capped at 64 KiB,
  the route sits behind the Host guard and a rate limit of its own, answers
  401 alike for a company not served or served without Plaid, and never
  waits on Plaid for a key: one not cached is fetched in the background
  while the call is answered 401 (Plaid redelivers), one at a time, at most
  ten a minute for one address (an IPv6 /64) and sixty in all, a refused key
  id not again for five minutes.
- Bank access tokens from Plaid are kept only on the node that holds a
  company's connections, in `secrets.json` in the ledger's folder: owner-only,
  each value AES-256-GCM-encrypted under `GL_NODE_SECRETS_KEY` from the
  environment and bound to its name. They are never in a record, the `.bean`,
  a GraphQL response or a log line, and never replicate; Plaid's error
  messages are never passed on, only its codes (build-log 007).
- Connecting and disconnecting banks needs an admin key; a bank is removed at
  Plaid before its token is deleted, and a ledger holding connections cannot
  be removed (`BANKS_CONNECTED`), so removing a company never strands a bank
  at Plaid. A connect or disconnect runs to the end even if its request is cut
  short.

### Added

- `plaid.redirectUri` (007 step 6f): every link token carries it, so banks
  that log in on their own site (OAuth: many large US banks) send the person
  back to the client app; `https://` only, no query string or fragment,
  `http://localhost` also in the sandbox (README *Banks that log in on their own site*).
- `plaid.webhookImport` (008, unit 3): `"inbox"` (the default) has Plaid's
  "new transactions" webhook fetch into the bank-feed inbox; `"entries"` has
  it import straight into the books (README *Webhooks*).
- Booking from the bank-feed inbox (008, unit 2): `classifyBankTransactions`
  books up to 200 waiting transactions a call, each to the account the
  bookkeeper chooses — one `*` entry, entered by them, linked to the Plaid
  transaction — and `ignoreBankTransactions` dismisses them with a reason;
  a write key, each transaction done or refused on its own (README *Booking
  from the inbox*).
- The bank-feed inbox (008, unit 1): `fetchBankTransactions(itemId)` (admin)
  fetches a bank's new posted transactions into the company's inbox without
  writing to the books; `bankInbox` (a **write** key; a read key is refused)
  lists them with their amount, payee, description and Plaid's category as a
  hint. `syncBank` shares the bank's place at Plaid with it, leaves what the
  inbox holds (`inInbox`), and is otherwise unchanged. The inbox is
  `bank-inbox.json` in the company's folder on the bank node (README *The
  bank-feed inbox*).
- Bank connections through Plaid, on one node per company (`plaid.enabled`,
  `plaid.environment`, `plaid.clientName` in a ledger's config;
  `GL_NODE_PLAID_CLIENT_ID`, `GL_NODE_PLAID_SECRET`, `GL_NODE_SECRETS_KEY` in
  the environment): `createPlaidLinkToken`, `connectBank(publicToken)`,
  `disconnectBank(itemId)` and the query `connectedBanks` — README *Bank
  connections (Plaid)*.
  A node's Plaid ledgers share one `plaid.environment` (007 step 6e): the
  node holds one Plaid account's secret, which is one environment's, so
  `addLedger` and `restartLedger` refuse a ledger set to the other one
  (`LEDGER_CONFLICT`), naming the ledger it clashes with, served or not; at
  boot (the config file's ledger first, then the folders by name) a later one
  is not served. Moving a node to production: OPERATIONS.
- Importing bank transactions (007 step 6): `mapBankAccount(itemId,
  accountId, ledgerAccount, importFrom)` maps a bank account to an open ledger
  account from a date (default: the day it was opened), and `syncBank(itemId)`
  writes one entry per posted transaction — flagged `!`, linked
  `^plaid-<transaction id>`, against `plaid.suspenseAccount` (default
  `Expenses:Uncategorized`). Pending, unmapped, earlier and already imported
  transactions are skipped; changed or removed ones, and entries the ledger
  refuses for what they say, are listed in `needsReview` with their ids and
  the sync goes on; it stores its place page by page, and one that stops
  once a page is stored answers with `stoppedBy` and what it did.
  One sync of a bank at a time (`SYNC_IN_PROGRESS`). Connect refuses the same
  bank linked twice while it is connected (`BANK_ALREADY_CONNECTED`); after a
  reconnect, map with a later `importFrom` (README).
- Plaid webhooks (007 step 6d, 008 unit 3): with `plaid.webhookUrl`, new
  transactions are fetched on their own, as one of the ledger's tasks — into
  the bank-feed inbox, or with `plaid.webhookImport: "entries"` straight into
  the books (entries without `enteredBy`) — a broken login is kept as its `lastErrorCode` and an expiring
  consent as its `lastNotice` (cleared by a repaired login, or by passing the
  update-mode public token to `connectBank`), new accounts are read;
  `updateBankWebhooks` gives the address to banks already connected, and
  `fireSandboxWebhook(itemId)` sends one in the sandbox (README *Webhooks*).
- Endpoints for a proof of concept (007 step 6c): `connectedBanks` gives each
  bank's `lastSyncedAt` and `lastErrorCode`; `refreshBankAccounts(itemId)`
  picks up accounts a bank opened after it was connected, mappings kept;
  `unmapBankAccount(itemId, accountId)`; and, on Plaid's sandbox only,
  `connectSandboxBank(institutionId)` and `resetSandboxLogin(itemId)` for
  demos without Link (README *A demo in Plaid's sandbox*).
- Logging in again to a connected bank (007 step 6b): `createPlaidLinkToken(itemId)`
  gives a link token in Plaid's update mode for that bank, so an expired login
  (`ITEM_LOGIN_REQUIRED`) is fixed on the same connection, its history kept.
- The installer writes `/opt/openledger/secrets.env` (root only): a generated
  `GL_NODE_SECRETS_KEY` and commented lines for the Plaid credentials, read by
  the node as a second environment file and left out of every backup
  (OPERATIONS, *Bank connections (Plaid)*). An installed server gets one when
  it is upgraded with `openledger upgrade --version` (or `--installer`), which
  runs this release's installer; `--binary` alone reruns the old one.

## [0.3.0] — 2026-10-23

One command to a production server: `deploy/install/install.sh` sets up a
node on a fresh Ubuntu or Debian server behind HTTPS (Caddy, automatic
certificates), with a firewall, nightly backups, and the `openledger`
command for companies, people, more servers per company (by invitation),
restore, upgrade and rollback. Also `accounts`, the chart of accounts over
GraphQL.

**Status: pilot,** as 0.2.0: its tests run nodes on one machine, and the
installer is rehearsed on fresh VMs on one machine (Lima: one server, and two
joined); it has not yet run on servers at a provider with real domains —
that rehearsal installs this release. Run it beside your existing books
before relying on it.

**Upgrading from 0.2.0:** `docs/OPERATIONS.md`, *Upgrading* and *To 0.3.0*.

**Known limits.**

- No TLS in the node: on any non-loopback bind, or behind a proxy, the API
  sits behind an HTTPS terminator; the installer puts Caddy there.
- `p2p.relayMode` still defaults to `"n0"` for a config that does not set it;
  `ledger add --new-mesh` and `ledger join` never use n0. Servers joined by
  invitation reach each other at their direct addresses: each needs a public
  address, or the mesh its own relay set by hand (OPERATIONS *Running a
  relay*).
- A node built before Format v2 can neither read v2 records nor speak the v2
  wire; every node of a mesh runs the same release (OPERATIONS, *Upgrading*).
- Every ledger's history is held in memory: OPERATIONS *Sizing a node with
  several ledgers* gives the budget (about 45 MiB per 10,000 entries); at most
  100 ledgers a node.
- A backup is taken with the node stopped (seconds; the mesh's other nodes
  serve meanwhile) and kept on the server: copying it off, encrypted, is up
  to you. After a restore on a mesh, the rule — no write until the server has
  caught up — is printed, not enforced.
- `openledger upgrade --version` downloads a release's installer; that path
  is first usable, and rehearsed, with the next release.
- Pad synthesis is not wired in: a `pad` directive is kept and replicated but
  changes no balance.
- Linux binaries for amd64 and arm64; the one not native to the release
  machine is cross-compiled, and booted under emulation where the release's
  Docker host emulates it (`RELEASE-INFO.txt` says). The installer needs
  Ubuntu 22.04 or later or Debian 12 or later, with systemd, and downloads
  from the public repository's releases.

### Breaking

- **`tls.mode: "terminated"`, or a `trustedProxies` entry, makes a node public
  whatever its bind**
  (`docs/build-log/005-installer`, step 2). A loopback node behind a TLS proxy
  on the same host — declared by `tls.mode: "terminated"` or by naming the
  proxy in `trustedProxies` — is held to every rule a non-loopback node is: GraphiQL off,
  auth on, an `auth.apiKey` (or `GL_NODE_API_KEY`) rather than the generated
  key file, and a non-empty `allowedHosts`. Such a config that breaks one of
  them is now refused at boot, naming the rule; set the key in the
  environment and the proxy's host name in `allowedHosts`.

### Security

- **rustls-webpki 0.103.16, webpki-roots and webpki-root-certs 1.0.11,
  ctutils 0.4.5, tokio 1.53.3** (from 0.103.15, 1.0.9, 0.4.2 and 1.53.1):
  RUSTSEC-2026-0382 (certificate verification under the TLS library could
  accept distrusted intermediates), 0381 (`webpki-roots`, used by iroh's
  relay client, trusted distrusted emSign intermediates), 0385
  (non-constant-time comparisons in a crate under iroh), and 0386 (`tokio`'s
  `AsyncFd` constructors unsound; this workspace calls none of them itself).
  0383 is the same fault in `webpki-root-certs`, which is in `Cargo.lock` but
  not compiled for the shipped targets; it is updated anyway.
- **`/health` behind a proxy on the same host tells strangers `ok` and nothing
  else** (L-09, 005 step 2): a loopback node decided its `/health` detail by
  its bind, so a proxy on its own host served its version, heads and peer
  count to the internet. The detail is now for keys only on every public
  node (`NodeConfig::is_public`).

### Added

- **Backups, restore, upgrade and rollback on an installed server** (005
  step 6, OPERATIONS *Backups, restore, upgrade and rollback on an installed
  server*). The installer sets a nightly backup (`openledger-backup.timer`):
  the node stopped for seconds, its data archived with the server's settings
  and operator key into `/var/lib/openledger/backups` (root only, the 14
  newest kept), the node started again. `openledger backup` takes one now,
  `openledger backups` lists them, `openledger restore FILE` puts one back
  (the data it replaces moved aside, never deleted), `openledger upgrade
  --version X.Y.Z` (or `--binary FILE`) backs up, then runs the release's
  installer — checked against its `SHA256SUMS` — with the server's settings,
  and `openledger rollback` restores the upgrade's backup and reinstalls the
  previous binary — copied out of the node's container, its image reused —
  which starts on the restored books: the newer release never boots on them.
  An upgrade that fails can be run again and still rolls back to before the
  first attempt, and the installer run by hand finishes it; a rollback that
  fails goes on from where it stopped when run again, and a restore cut short
  by a crash leaves the node stopped at boot, the installer refusing to start
  it until the restore or rollback is run again. Upgrade and rollback are
  refused while `compose.yml` is edited. Two of these, and the installer,
  never run at once; `openledger-resume.service` starts at boot a node a
  backup or restore had stopped when the server went down.
  `openledger status` names the last backup and **exits non-zero once it is
  two days old**, or while an upgrade or rollback is unfinished — a probe
  that runs it starts failing then. The installer keeps a copy of itself in
  `/opt/openledger` once it has run to the end, so it runs from a file, not a
  pipe; images are tagged by binary, not by version.
  `scripts/rehearse_backup.sh` rehearses it on a fresh VM, all but
  `--version`'s download (which needs a release after 0.3.0).
- **More servers for a company, by invitation** (005 step 5, OPERATIONS
  *Joining a second server*): `gl-node ledger invite NAME --address HOST`
  prints a one-line invitation — the company's mesh, this node's id and
  address, every other server of the mesh and the mesh's relay, admin nodes
  and format; it carries the mesh's join credential, to be kept like a
  password. `gl-node ledger join LINE --address HOST --new-mesh FROM-TO` adds
  the company on another server with every one of them as its peers and
  `joinFrom` the inviter, prints the node ids it now trusts and a reply, which
  `gl-node ledger accept LINE` on every server already in the mesh adds to the
  company's peers (its `ledger.json` read through the checked reader, written
  aside and renamed; the old one put back if the restart refuses it before
  stopping; a linked `ledger.json` refused) and reports the node it admitted.
  `-` reads the line from stdin. The node endpoint has them as
  `inviteLedger`, `joinLedger` and `acceptLedger`; `openledger invite | join |
  accept` wrap them with the server's domain, taking the line from the
  terminal. `scripts/rehearse_join.sh` proves it on two VMs, and the shipped
  binary's tests with three nodes.
- **`accounts`, the chart of accounts over GraphQL** (`docs/build-log/006-list-accounts`,
  README *List Accounts*): every account with an `open`, sorted by name,
  whether or not it holds a posting, with `openedOn` (its earliest `open`),
  `closedOn` (while its last `open` or `close` by date is a `close`) and
  `currencies` (the union over its `open`s, which a transaction dated on or
  after the latest one may use; empty means any). A read key may call it. It
  carries the reports' complexity weight, so one request holds at most eight
  copies, and `verify` plus the four reports already fill a request.
- **`openledger`, the server's day-to-day command** (005 step 4, OPERATIONS
  *Installing on a server*), written by the installer to
  `/usr/local/sbin/openledger`: `company add | list | restart | remove`,
  `person add | list | rename | revoke`, `key`, `status` (the services, the
  node's version, `https://DOMAIN/health` as a client sees it, the
  companies). It runs the node's own commands in its container.
- **`gl-node ledger add NAME --new-mesh FROM-TO`** (`addLedger(newMeshPorts:)`,
  005 step 4): the node composes the company's `ledger.json` — signing and P2P
  on, a fresh `meshId` and `swarmTopic`, `relayMode: "disabled"` until it has
  peers (never n0), and the lowest UDP port in the range that no ledger has and
  nothing on the host holds. `gl-node ledger list` shows each ledger's port.
- **`deploy/install/install.sh`** (005 step 3, README and OPERATIONS
  *Installing on a server*): one command on a fresh Ubuntu or Debian server
  installs Docker (key checked by fingerprint), the release's `gl-node`
  (checked against `SHA256SUMS`, or `--binary`) in an image on the project's
  pinned base, its config (`gl-node init`) and operator key (root only), Caddy
  (pinned) for HTTPS with automatic certificates as the only public listener,
  a firewall (SSH, 80, 443, the companies' UDP ports), restarts and log
  rotation; a second run changes nothing. `scripts/rehearse_install.sh` runs
  it on fresh Lima VMs and checks the result from inside; `release.sh`
  refuses a release whose installer names another version or base.
- **`gl-node init --domain DOMAIN`** (005 step 2, README *Behind an HTTPS
  proxy on the same host*): writes the config of a node served through a TLS
  proxy on its own host — loopback bind, the proxy and the domain trusted,
  auth on with the key from the environment — never replacing an existing
  file, and checks it loads.

## [0.2.0] — 2026-10-19

Companies and accountants on one node: several company ledgers, each its own
mesh, people and keys, added and removed while the node runs; a key and a role
per person, and who entered each entry; nodes that find each other through the
mesh's own relay or their addresses, with nothing going to n0
(`p2p.relayMode: "custom"` or `"disabled"`; the default stays `"n0"`).

**Status: pilot,** as 0.1.0: its tests run nodes on one machine (and three in
Docker); it has not yet run across real networks. Run it beside your existing
books before relying on it.

**Upgrading from 0.1.0:** `docs/OPERATIONS.md`, *Upgrading* and *To 0.2.0*.

**Known limits.**

- No TLS in the node: on any non-loopback bind the API must sit behind an HTTPS
  terminator (`tls.mode: "terminated"`).
- `p2p.relayMode` still defaults to `"n0"`, so a config that does not set it
  keeps using n0's public relays and discovery (n0 sees each node's IP
  address, its peers and its traffic timing). The production template sets
  `"custom"`.
- A node built before Format v2 can neither read v2 records nor speak the v2
  wire; every node of a mesh runs the same release (OPERATIONS, *Upgrading*).
- Every ledger's history is held in memory: OPERATIONS *Sizing a node with
  several ledgers* gives the budget (about 45 MiB per 10,000 entries); at most
  100 ledgers a node.
- A backup is taken with the node stopped (seconds; the mesh's other nodes
  serve meanwhile).
- Pad synthesis is not wired in: a `pad` directive is kept and replicated but
  changes no balance.
- Linux binaries for amd64 and arm64; the one not native to the release
  machine is cross-compiled, and booted under emulation where the release's
  Docker host emulates it (`RELEASE-INFO.txt` says).

### Breaking

What can stop a 0.1.0 deployment from starting, or change what it does;
OPERATIONS *To 0.2.0* has the order to do it in.

- **`deploy/mesh-init.sh` needs `jq` instead of `python3`**
  (`docs/build-log/004-no-python`): the project's tools no longer use Python.
  The revert checks and the measurements are `scripts/revert_check.sh` and
  `scripts/measure_ledgers.sh` (Rust, `cargo xtask …`).
- **`ledgerPath` inside `ledgersDir` is refused at boot** (003): that folder
  holds the node's other ledgers, and the default `ledgersDir` is
  `./data/ledgers` — a `ledgerPath` such as `./data/ledgers/x.bean` must move.
- **`deploy/gl-node.production.json` uses `relayMode: "custom"`** and so
  refuses to boot until the mesh's own relay (`p2p.relayUrl`) or the peers'
  addresses (`p2p.peerAddresses`) are set; it no longer runs on n0's public
  servers by default. The node's own default stays `"n0"`, so existing configs
  are unchanged.
- **The compose stack mounts `deploy/mesh/node-N.json`** (written by
  `deploy/mesh-init.sh`) instead of the shared `gl-node.docker.json`. A stack
  with history keeps its signatures by running
  `MESH_ID=openledger/docker-dev deploy/mesh-init.sh`.

### Changed

- **The image's configs keep the other ledgers in `/data/ledgers`** (003 step
  5): `deploy/gl-node.production.json` and `gl-node.docker.json` set
  `ledgersDir`; the compose stack waits 60 s for a node to stop
  (`stop_grace_period`) and gives its health check a 30 s start period.
  `deploy/mesh-init.sh --ledger NAME` adds a company to the running stack in
  a mesh of its own. OPERATIONS has the upgrade and rollback notes.
- **A ledger's log lines no longer appear inside another ledger's P2P
  endpoint span** (003 step 5): iroh 1.0.3 keeps its `endpoint` span entered
  across an await while an endpoint binds, so on Linux the tasks a runtime
  thread ran meanwhile — another ledger's start, its requests — logged under
  that endpoint, and kept doing so. The node now binds each endpoint on a
  thread of its own.

### Security

- **rustls 0.23.46** (from 0.23.45), the TLS library under the P2P transport,
  relay and DNS clients: RUSTSEC-2026-0346 (`Debug` output of a client
  session exposed TLS secrets — medium), 0347, 0348 and 0349 (low).
- **Every GraphQL request passes a role check before anything runs**
  (`docs/build-log/002-users-and-roles`): queries need *read*, every mutation
  *write*, by operation type — so a mutation added later is closed to read-only
  keys without being guarded by hand — judged across every operation, alias
  and fragment in the request. A request that reaches the schema without an
  authenticated caller is refused. The node's key (`auth.apiKey`,
  `GL_NODE_API_KEY`, the generated key file) is the *operator* and may do
  everything, so nothing changes for existing setups; per-person keys and roles
  come next.

### Fixed

- The 0.1.0 known limit "nodes on different machines find each other only
  through n0" no longer holds: a mesh can use its own relay
  (`relayMode: "custom"`) or direct addresses (`p2p.peerAddresses`), with
  nothing going to n0 (`docs/build-log/001-peer-discovery`).

### Added

- **Several ledgers on one node** (`docs/build-log/003-multi-ledger-node`,
  README *Several ledgers*): beside the config file's ledger (`default`, at
  `/graphql` as before), every folder in **`ledgersDir`** (default
  `./data/ledgers`) is a ledger of its own — its `ledger.json` (the ledger's
  `signing`, `format`, `p2p`, `watchLedgerFile`, `auth.adminNodes`), its
  `.bean`, its node key and mesh, its people — served at
  `/ledgers/<name>/graphql`. Keys are per ledger; the operator key works on
  all. A ledger that does not load is logged and skipped while the rest
  serve. `gl-node user` and `gl-node --node-id` take `--ledger`.
  **`maxLedgers`** (default 100). Ledgers boot and stop in parallel; a busy
  ledger answers `503 LEDGER_BUSY` past **`http.maxRequestsPerLedger`**
  requests at once (default 64) without slowing the others; and a client's
  GraphQL rate limit (60 a minute) is per ledger, so one client working across
  many companies is not throttled by the total. OPERATIONS *Sizing a node with
  several ledgers* gives the memory budget. Nothing
  changes for a node with no ledger folders.
- **Ledgers added, removed and restarted while the node runs** (003 step 4,
  README *Adding and removing ledgers while the node runs*, OPERATIONS *Adding
  a company*): `gl-node ledger add NAME [--settings FILE] | list | restart
  NAME | remove NAME`, a client of the new operator-only node endpoint
  **`/node/graphql`** (`ledgers`, `addLedger`, `removeLedger`,
  `restartLedger`). `add` writes the folder under a temporary name and renames
  it into place, makes the ledger's node key and prints its id; `remove` waits
  for the ledger's requests in flight, stops it — every task it started, its
  journal folded in — and moves its folder to `ledgersDir/.removed/`, deleting
  nothing; `restart` picks up an edited `ledger.json`, or serves a folder that
  was refused at boot once fixed. The `default` ledger changes only with the
  node.
- **People's keys, from the ledger** (`docs/build-log/002-users-and-roles`):
  besides the operator key, the node accepts each person's key from the
  ledger's access records — `event "openledger-access"` grants and
  revocations, replicated to every node like any record, with a role (read,
  write, admin) and an optional expiry. Every node folds the same records in
  the same order to the same list, so a key works on every node of the mesh,
  and a revocation takes effect on each node as soon as it arrives there. Only
  the key's SHA-256 is stored, compared in constant time; every access record
  carries a random `record` value, so no two are ever the same record. People's
  keys are honoured **only on a node that signs** (`signing.enabled`; every
  mesh does): without signatures nothing proves who wrote a record, so a node
  with signing off accepts its operator key alone, and says so at boot. An
  access record typed into the `.bean` without an envelope is refused, and one
  with a made-up envelope fails its signature check. **`auth.adminNodes`**
  (optional; needs signing) limits whose access records count. `/health` shows
  its detail to any valid key, a person's included.
- **Managing people: the admin API and `gl-node user`**
  (`docs/build-log/002-users-and-roles`, README *People and keys*): an admin
  key can `grantAccess` (a new person, or a new role, expiry and key for one
  already on the list), `revokeAccess`, `renameUser` and list everyone
  (`accessList`). `gl-node user add | list | rename | revoke` does the same
  from the node's machine, with the operator key. A person's key is 32 random
  bytes, returned once; access records carry the person's name and the admin
  who made the change (`by`). A revocation is final: a user id once revoked is
  never granted again, so a key rotation that raced it loses. A node with auth
  or signing off keeps no access list and refuses the admin API
  (`NO_ACCESS_LIST`).
- **Who entered each write** (README *People and keys*, OPERATIONS *People
  and keys*): a transaction, `open` or `close` made with a person's key
  carries their user id (`entered-by: "u_…"`), part of the record and its
  signature. The journal's `Transaction` (and the `appendTransaction`
  payload) gains `enteredBy` and `enteredByName` — the person's latest name,
  kept after their access ends. Writes made with the operator key carry
  nothing new, so existing setups write exactly the records they did. One
  person entering the same entry twice through one node is still one record;
  two people entering it are two. An entry typed into the `.bean` with
  `entered-by` is refused.
- **`p2p.peerAddresses`** — where each allowlisted peer listens,
  `{ "<EndpointId>": ["host:port", …] }`. Host names are resolved at boot and
  every five minutes (every 10 s while an address has never resolved). With `relayMode: "disabled"` a node now reaches the peers
  listed here, with no third party involved; before, it reached no peer at
  all. An address is accepted only for a peer in `bootstrapEndpointIds`. An
  older binary refuses a config with this key
  (`docs/build-log/001-peer-discovery`).
- **`relayMode: "custom"` and `p2p.relayUrl`** — the mesh's own relay (an
  `iroh-relay` server) instead of n0's: nodes behind routers reach each other
  through it, and nothing goes to n0 — no n0 relay, no n0 discovery. One relay
  per mesh, `https` only. `relayUrl` with another mode, and `"custom"` with
  neither a relay nor `peerAddresses`, are refused at boot.
- **`gl-node --node-id`** — prints the node's EndpointId (creating its key on
  first use, by the same rule as boot) and exits without serving. Peers list
  this id in `bootstrapEndpointIds` and `peerAddresses`, and a relay in its
  allowlist — before the node ever starts.
- **The mesh's own relay, packaged** — `deploy/iroh-relay/`: the official
  `iroh-relay` 1.0.3 as a pinned image, with an example config (Let's Encrypt,
  an allowlist of the mesh's EndpointIds, the HTTP check for a hosted relay
  commented). `docs/OPERATIONS.md` *Running a relay* walks through it.
- **The compose stack replicates** — `deploy/mesh-init.sh` gives the three
  nodes a fresh mesh, their peers' ids and addresses on the Docker network;
  before, they ran side by side without syncing.
- **`p2p.listenPort`** — the UDP port the P2P endpoint listens on, so other
  nodes can list it in their `peerAddresses`. The default, `0`, keeps today's
  behaviour: a random port at every boot. A port already in use stops boot.

## [0.1.0] — 2026-10-07

The first release: a peer-to-peer, append-only, double-entry ledger in the
Beancount format, with a GraphQL API over HTTP and replication over Iroh QUIC.

**Status: pilot.** Its tests run nodes on one machine, over loopback; it has
not yet run across real networks. Run it beside your existing books
before relying on it.

**Security.** Every finding of the security audits (`docs/audits/`, from
`CLAUDE_SECURITY_AUDIT_0820.md` to `SECURITY_AUDIT_0927.md`) is closed: fixed,
or — for the few limits this release keeps — accepted with its reason in
[docs/audits/RESIDUALS.md](docs/audits/RESIDUALS.md).

**Known limits.**

- No TLS in the node: on any non-loopback bind the API must sit behind an HTTPS
  terminator (`tls.mode: "terminated"`).
- A node built before Format v2 can neither read v2 records nor speak the v2
  wire; every node of a mesh runs this release or later.
- Nodes on different machines find each other only through n0's public
  discovery and relay service (`p2p.relayMode: "n0"`, the default). Ledger
  traffic stays end-to-end encrypted, but n0 sees each node's IP address, its
  peers and its traffic timing. With `"disabled"` there is no way yet to give a
  node its peers' addresses, so it reaches no peer at all — on another machine,
  the same host or a Docker bridge.
- Pad synthesis is not wired in: a `pad` directive is kept and replicated but
  changes no balance.

> **First release:** the *Breaking* entries below describe changes from
> pre-release builds. A fresh install can skip them; anyone who ran a
> pre-release build reads them first.

The entries below were written as the work landed, starting with the two
audits:
[SECURITY_AUDIT_0922.md](docs/audits/SECURITY_AUDIT_0922.md), tracked in
[docs/audits/OUTSTANDING_TASKS_09_22.md](docs/audits/OUTSTANDING_TASKS_09_22.md) (T46–T60),
and [SECURITY_AUDIT_0922-v2.md](docs/audits/SECURITY_AUDIT_0922-v2.md), tracked in
[docs/audits/OUTSTANDING_TASKS_09_22_v2.md](docs/audits/OUTSTANDING_TASKS_09_22_v2.md)
(T61–T71); the later audits are tracked in `docs/audits/OUTSTANDING_TASKS_09_23.md`
to `OUTSTANDING_TASKS_09_27.md`. Each entry names its finding ID and task. For
the detail and any known residuals, see that task's "Done" note in the tracker.

> **Upgrading:** read *Breaking* first. Config files are parsed with
> `deny_unknown_fields`, so an **older binary refuses a config that uses any key
> added here**. Upgrade the binary before you edit the config. To roll back,
> remove the new keys first.

### Breaking

**Configuration**

- **`format.wire2` and `format.idv2` default to `true` (Format v2, T45).** A node writes its new records in Format v2 (an id that covers the author — M-10 — signed over a length-prefixed message — L-06) and dials and gossips in the wire-v2 encoding. Every node on this build accepts both formats and keeps verifying its v1 history; a node on a build from before Format v2 reads neither, so upgrade every node, or set both to `false` everywhere until you have.
- **`p2p.meshId` is required when `signing.enabled` is true (L-23).** A signing node without it refuses to boot; before, its signature domain fell back to `p2p.swarmTopic` with a warning. On an existing mesh set `meshId` to your current `swarmTopic`, byte for byte, on every node — that keeps every signature verifying, and can be done one node at a time. A new mesh should use a random value (`uuidgen`).
- **`auth.enabled` defaults to `true` (H-01).** A config with no `auth` section now requires `X-Api-Key` on `/graphql`. On a loopback bind with no key configured, the first boot generates one into `auth.apiKeyPath` (default `./data/api.key`, mode 0600) and later boots reuse it; clients must send it. To keep the old behaviour, set `"auth": { "enabled": false }` — loopback only, and boot WARNs every time. A public bind still needs a key you set.
- `externalFileEdits` is removed, and a config that still carries it is refused at boot by name. It only ever gated the file watcher, so use `watchLedgerFile: true` for that. Hand edits are always adopted (M-19, T52).
- Older binaries reject every new key listed under *Added* (`deny_unknown_fields`). That includes `watchLedgerFile`, `http.maxConnectionsPerIp` and the eight `p2p.antiEntropy*` keys (R-13).
- `auth.apiKey`, from the file or `GL_NODE_API_KEY`, must be printable ASCII with no surrounding whitespace. Boot refuses any other key and does not echo it. A key like that could never match an `X-Api-Key` header, so every request got `401` (L-50, T55).
- `"null"` in `cors.allowedOrigins` is refused at boot, and the guard refuses `Origin: null` whatever the config says (L-52, T55).
- `p2p.swarmTopic` now follows the `meshId` rules: non-empty, no surrounding whitespace, only ASCII letters, digits and `- _ . : /`, and at most 128 bytes. A topic containing a space or `|` no longer boots (M-31, T57).
- `allowedHosts` entries with a port, IPv6 brackets or a trailing dot are refused at boot, and the error names the spelling to use. Such entries never matched a request, so every request got `403` (0922-v2 §5, T71).
- The config file must be a regular file (a symlink to one is followed) of at most 1 MiB. A FIFO, directory, device or dangling link at `GL_NODE_CONFIG` is refused at once instead of hanging boot and `--health-check` (L-73, T77).

**HTTP**

- The node serves HTTP/1.1 only. Cleartext HTTP/2 (h2c, the `PRI * HTTP/2.0` preface) and HTTP upgrades are gone (M-22, T55).
- A request head over 64 KiB gets `431`. Because of buffer growth, a head that arrives in one burst can reach about 112 KiB before the check (M-41, T66).
- `/health` now sits behind the Host guard: an unlisted `Host` gets `403`. It also has its own limit of 120 requests a minute, with `429` past it (H-01 residual, L-42, T55).
- One IPv4 address or IPv6 /64 may hold at most `http.maxConnectionsPerIp` connections (default 64). Over-cap connections are closed before anything is read. Clients behind an unlisted proxy share one allowance, and so do Docker host-published ports. List the proxy in `trustedProxies` (M-33, T55).
- A connection that sends no request head within `http.headerReadTimeoutSeconds` of accept is dropped (T55).
- Under `tls.mode: "terminated"`, a plain `http://` `Origin` is no longer same-origin, except for loopback names (L-51, T55).

**Ledger files**

- A `.bean` that does not parse blocks every write with `PARSE_ERROR` until it is repaired. The node records nothing about the broken file (H-14, T61).
- Directives in the `.bean` with no envelope are adopted at boot as operator input. This covers hand-typed records and `open`/`close` lines from very old builds. They get this node's author, lamport and parents and are signed before the startup compaction. Entries that fail validation are quarantined, never dropped (H-13, T61).
- A block that starts with U+FEFF in the middle of the file is refused (L-62, T61). The parser refuses trailing tokens it cannot read instead of silently dropping them (M-25, T52).
- If the `.bean` is missing but a `.journal` exists beside it, boot refuses (H-15, T62).
- A FIFO, socket, device, directory or dangling symlink at the `.bean` or journal path refuses boot. A symlinked `.bean` created by the node's own user is followed: the node reads, journals, locks and compacts at the target, and the link is kept. Before T82 the target's journal was never read and the first compaction replaced the link with a regular file. A link owned by another user refuses boot (M-36, T67; L-84, T82). Since T87 the link is followed only from a directory the node's user owns and group and others cannot write — the ownership check and the follow were two path walks, and an account able to write the directory could swap the link between them — and only one link deep (a link to a link refuses boot; a directory link in the path is followed); a journal left beside the link, which the node would never read, refuses boot naming the remedy (M-60, M-61, T87).
- The journal, `.lock` and key file must be regular files owned by the node's uid, with a single link. The lock and key must be `0600`, and the journal appender requires an existing journal to have no group or other permission bits (0600 or stricter). A journal readable but not writable by others still loads at boot with a warning and is compacted away; one writable by others refuses boot. A key file over 4 KiB is refused (M-36, L-58, L-59, T67; L-49, T60).
- Damage anywhere in the journal except its final record refuses boot, and the error names the byte offset. A record length above the journal budget also refuses boot (M-43, T68).
- Every amount that is summed into a balance (posting units, cost, price, and the resolved elided leg) must have magnitude at most 10^21 (`MAX_AMOUNT_MAGNITUDE`), at any precision. The limit is inclusive, and trailing zeros no longer count against it. It is enforced identically by the API, the GraphQL scalar, peers, the journal and the file. A directive past it that is already on disk is quarantined at boot. `balance` and `price` directive amounts are not capped. More than 28 fractional digits are still refused instead of rounded (H-17, T65; M-50, T76).
- A directive a T65–T75 build quarantined for the old 21-significant-digit cap (for example `1.00000000 BTC @ 100000.00000000 USD`, or a `10^21` posting) loads again. It keeps the same content id and envelope, its children's parents resolve, and `verify` no longer reports `MissingParent`. Upgraded peers accept it (M-50, T76).
- Boot verifies the signature of every directive in the `.bean` that carries an envelope: with this node's own key for its own records as soon as the signer is installed, and with the author's key for everyone's once signing is enabled. A record whose signature does not verify — or that carries an author and lamport but no signature — is quarantined, never dropped: it stays in the file, out of the DAG and out of every balance, and the banner names it. A history this node wrote before enabling signing is quarantined the same way at its first signing boot; delete the `openledger-*` lines from those blocks to re-adopt them as signed operator input (H-20, T73).
- A signing node's author id is its key's public half whenever `signing.enabled`, P2P on or off; before T80 it was set only when P2P booted, so a node that signed with P2P off wrote `openledger-author: "local"` under a real signature, its own hand edits were quarantined for one process lifetime, and turning P2P on quarantined its entire history at every boot. Records carrying `"local"` whose signature verifies under the node's own key are re-attributed at boot (and on a live reconcile), keeping their signature; the next compaction writes the real author. No operator action (M-53, L-82, T80).
- A directive with only one of `openledger-author` / `openledger-lamport` is operator input on both file paths, not history: the lamport is re-stamped, this node's author is stamped when absent, a hand-typed signature is discarded and a new one made. A line whose `openledger-author` names **another node** is refused: quarantined as written at boot (at finalisation, once the node's identity is known) and rejected by the live reconcile. It used to be adopted unsigned with a warning, and then became the parent of this node's next write, so every later write was refused by every peer (M-47, T73; M-54, T79).
- A hand-typed `openledger-parents` line must name records this node serves; one naming a parent that exists nowhere, or one held only in the quarantine (which is never served), is quarantined at boot and rejected by the live reconcile (L-75, T73; H-22, T79). Hand lines that spell their own parents are adopted after the rest of the edit, parent before child, so two such lines in one edit are adopted in one boot whatever their order in the file (L-108, T89).
- Fixing a node-written record and appending lines in the same stop → edit → start is safe. When the boot signature check quarantines a record, every line of operator input not yet signed has its parents chosen again from what survives, and a line that cannot stand without the quarantined record (its hand-typed parent, or the `open` of its account) is quarantined as written with it. A reload after a failed commit runs the signature check before it signs operator input (H-22, T79). The new lines' lamports are stamped only after the signature check has settled the clock, so an edited lamport line beside them no longer lifts them past what peers accept (M-57, T84).
- A hand-typed `open` of an account that is already open is refused on both file paths exactly as the API refuses it (L-77, T73). "Already open" is judged against what the node serves, after the boot signature check: a hand `open` of an account whose own `open` is held (edited) is adopted on both paths — the remedy the quarantine warning names. T85 had refused it while the node-written `open` was held (L-110); since T91 a second `open` the mesh re-supplies changes no verdict, and the refusal made the warning's own remedy fail (L-121, L-125, T92). A complete-envelope record pasted into the file whose parent this node does not serve is held in the quarantine by the live reconcile, as boot holds it, instead of being adopted with a dangling parent (M-56, T85).
- A record no fresh replica could hold is no longer served: at boot, and again after the signature check, every transaction whose parent this node does not serve (the parent was edited, deleted, restated, or is held as unparsable text), or that the accounts it serves do not admit on its date and in its currencies, is quarantined together with what descends from it, each named in the log with its reason, and kept in the file. It used to be served — as a head this node's next write named, so every later write was refused by every peer — with a WARN at most. On a mesh these records come back once a peer re-supplies the missing parent and holds them too (one only this node held stays held until a restart); otherwise restore it, or strip the `openledger-*` lines of an envelope-edited record so it is re-adopted under the same id. Restating a record (a larger unit, a corrected body) gives it a new id, so its descendants stay quarantined (H-23, T84).
- An unparsable block that follows a parsed block with no blank line between them is held together with that block as raw text, and a salvaged transaction that does not balance is quarantined; a split node-written transaction is never loaded truncated. The boot banner no longer says "nothing is lost" for a held block (H-20 door (b), T73).
- An `open` this node authors — through the local API or a hand edit — may list at most 64 currencies (`MAX_CURRENCIES_PER_OPEN`); longer lists are refused with `RESOURCE_LIMIT_EXCEEDED` (L-78, T75). History — a peer's record, or an enveloped record in the file — is held to 4,096 (`MAX_CURRENCIES_PER_OPEN_LEGACY`), so a longer `open` an older build wrote replicates instead of cutting every replica that lacks it off from the account (M-51, T81).
- A transaction this node authors may carry at most 100 posting metadata keys in total (`MAX_POSTING_METADATA_KEYS_PER_TRANSACTION`); history is held to 4,096 (`MAX_POSTING_METADATA_KEYS_PER_TRANSACTION_LEGACY`). The local API never writes posting metadata, so the lower cap affects only hand edits (M-48, T75; M-51, T81).
- History over a 4,096 ceiling, with an amount past 10^21 (a ledger written before T65 in base units), or with a body over the wire's 1 MiB cap (a file written before L-02), is quarantined at boot together with every record that depends on it: its descendants, and every transaction the accounts this node serves do not admit. Everything stays in the file and is named in the log; the node serves only what a fresh replica can hold. A copy of a held record is adopted — from a peer or a live reconcile — only when it names parents this node serves, so a chain restated on one node reaches every node that holds the old copies; before T90 the wire refused such a copy by its id, for good (H-24, T90). A past-10^21 block is now named by its content id, not reported as a Unicode account name (M-51, M-52, T81; L-101, T85). Transactions on an account whose `open` was refused are judged after the hand edits in the file are adopted, with the peers' own check, so a hand `open` of the account dated no later than them and listing their currencies frees them in the same boot; before T85 they were held by account name alone and freed one restart later, whatever the `open`'s date (M-56, T85).
- A hand-typed entry's metadata keys are counted as the record will be stored, signature included: at most 96 body keys on a transaction and 97 on other kinds, since a node-written transaction carries four envelope keys and anything else three. One more used to be adopted, signed, and refused by every peer, and every later write of this node named it as a parent (M-55, T81).
- **A `balance` needs its account's `open` (R-15).** A `balance` assertion in the history whose account no `open` dated on or before it opens is now held in the file and not served, where before it was served; a hand-typed one is refused (dropped by a live reconcile, quarantined at boot) where before it was adopted. Add the missing `open`, dated no later than the assertion, and restart.

**Replication**

- A lamport value of `2^53−1` is refused everywhere, and the largest value the node stamps is `CEILING−2`. `LAMPORT_CEILING` errors name the author and the mesh-wide remedy (H-12, T63; H-07, T46).
- A directive that would advance this node's clock by `2^32` or more in one step is refused with the new error `LAMPORT_ADVANCE`. The refusal is retried, not cached (H-12, T63). Since T72 the id is not re-fetched from the same peer until this node's clock has reached the point where the verdict can change (L-69). The message no longer promises acceptance "once the intervening directives have arrived": that never happens when the gap was made by a directive this node refuses (H-19).
- **The per-author unmerged-head bound is removed** and the error code `UNMERGED_HEAD_LIMIT` is gone: a peer's transaction is never refused for the number of heads its author holds on this node. That bound was judged against this replica's heads, so two replicas served disjoint 256-subsets of one 257-transaction flood held permanently different DAGs (H-21, T72; decision (2) of 2026-09-23). A local append still names at most 256 parents (`MAX_PARENTS`), which alone closes H-16's brick (T64).
- Removing an author from the allowlist while its directives are in the history means every **later** joiner, and every node rebuilt from an empty disk, must be joined by bootstrap — copy a current peer's compacted `.bean` and boot it under the joiner's own key — because anti-entropy alone cannot cross the lamport gap such a directive leaves, and anything authored on top of a removed author's transaction is refused for a missing parent. The ratchet itself is unchanged. README §Mesh identity, "Joining a mesh / removing a peer" (H-19, T72; decision (1) of 2026-09-23, revised).
- The server closes an inbound anti-entropy connection after `p2p.antiEntropySessionSeconds` (default 300 s) with close code 5, `session-deadline` (M-40, T70).
- Each peer has an inbound accept rate: a burst of 8, then one connection per 2 s. Refused connections close with code 6, `accept-rate-limit` (M-40, T70).
- A Supply entry with a malformed id is refused before it is parsed (H-18, T66).

**Rust API (`gl-node` modules; it is a binary crate, so this affects forks and in-tree code only)**

- `ConnectionLimiter::should_log_refusal` takes a `RefusalSource` (`Peer(EndpointId, Refusal)` or `NotAllowlisted`), and `Refusal` derives `Hash`. `drain_orphans` no longer takes a `TransactionBroadcast`: it takes a `&mut DrainBudget` and returns `DrainOutcome` (was `DrainRefusals`), whose `announce` the caller publishes after its commit. `ledger::journal::FileTrust` has a new variant, `OperatorConfig` (T77).
- `ConnectionLimiter::try_acquire` returns `Result<ConnectionGuard, Refusal>` instead of an `Option`, and `pub enum Refusal { Global, PerPeer, AcceptRate }` is new; `Refusal::close_code()` gives the QUIC close code (M-16, M-40, T70).
- `AntiEntropyHandler` has a new public field, `supply_backoff: SupplyBackoff` (T69), and `AntiEntropyTimeouts` has `supply_backoff: Duration` (T71). Struct literals without `..Default::default()` must add them.

### Changed

- A node whose boot finds that every signature in its history fails — the wrong `p2p.meshId` or node key — refuses API writes with `EVERY_SIGNATURE_FAILED` until it is restarted correctly, and holds lines typed into the `.bean` in the file, unsigned, until then. Before, the warning only advised against writing, and one write made anyway was signed under the wrong domain and hid the warning at the next boot (L-114). `signing.allowWritesWhenEverySignatureFails: true` restores the old behaviour.
- `verify.errors` has one entry per offending node, capped at the first 1,000. The new `truncated` field counts the rest (L-63, T69).
- `journal` query complexity now scales with `limit` and the selection: `max(512, (limit/100) × (1 + child))`. Large aliased requests may be refused (M-45, T69). `verify` weighs 2048, and a request may contain at most 2 (M-23, T54).
- A local write whose journal record cannot fit under the 64 MiB cap is refused before staging with `RESOURCE_LIMIT_EXCEEDED` ("refused before staging, nothing changed"). It no longer stages, reloads and holds every other writer behind the reload (L-71, T77).
- The Supply size check uses the exact journal record, not a per-entry wire estimate that over-counted ~150–190 B, so the last ~40 KB below the cap are usable. Orphans a batch frees are staged only while they fit; the rest wait, and the peer is backed off with one warning. Any cap-refused prepare or commit also backs the peer off (L-70, T77).
- GraphQL subscribers hear about a transaction supplied by a peer only after it is durable (L-70, T77).
- A `Supply` frame whose parsed directives weigh more than 16 MiB is applied in several chunks, one journal record each, so phase 1 never holds more than 16 MiB of them. A pushed `Supply` also charges that weight to the inbound byte budget. The densest frame inside every cap peaked at 12.8× the frame and now peaks at 2.7× (T75 residual, T77).
- The default log filter is `info,iroh::protocol=error`; an explicit `RUST_LOG` replaces it (L-72, T77).
- Refused anti-entropy connections are logged once per 10 s per `(peer, reason)`, and not-allowlisted dialers once per 10 s as one class, closed with `Ok` so iroh logs nothing more. Guard refusals are logged once per 10 s per client address. What a window swallowed is reported when it closes, not only by the next refusal (M-40, M-41, L-72, T77).
- The "failed to persist ALPN supply batch" warning says whether the batch was rolled back or stays staged (T77).
- A peer batch that would not fit under the 64 MiB ledger cap is deferred without staging. That peer's Supply is then paused for `p2p.antiEntropySupplyBackoffSeconds` (default 60 s), with one warning (M-39, T69).
- At most `p2p.antiEntropyMaxConcurrentExchanges` outbound exchanges run at once (default 8). Other peers queue in order (R-5, T69).
- An outbound session is capped at 300 s, 512 advert pages and 64 MiB of advertised ids. A 64-hex id form is required (H-10, M-26, M-27, M-28, T49).
- Each peer may have 32 MiB of inbound frame bodies in flight, and all peers together 256 MiB. Excess is refused, not queued (L-39, T58).
- The byte-budget note now gives measured multiples: honest maximal `Supply` frames are about 6× their size in memory while being applied, and the densest frames inside every cap about 13×, so size hosts for about 2–3.5 GiB under the 256 MiB default (L-65, T75).
- Content-determined peer refusals are cached per `(peer, id)` for 10 minutes (L-34, T58).
- The file watcher re-reads the `.bean` only when its stat changes, or every 10 s. It runs off the async runtime (M-42, T69).
- A failed prepare reloads the ledger off the write lock (M-39, L-43, T69, T59).
- Boot quarantines what it refuses instead of dropping it. The boot banner lists all four quarantine reasons (H-08, T47; R-12, T55).
- A reconcile that rejects any entry forces the canonical rewrite, so refused lines do not stay on disk (M-37, T61).
- Canonical order breaks ties by content id. A file with same-date ties may be reordered once, at its first rewrite (M-24, T53).
- A mixed-scale balance may print with different trailing zeros than before (H-17, T65).
- `journal` and `transaction` agree on a boot-adopted hand record's envelope immediately after boot; the finalised copy is re-indexed instead of waiting for a restart (L-74, T73).
- The boot cycle quarantine keeps the enveloped spelling of a record when the file also holds an envelope-less copy of it, so the compaction writes the signed copy back and the next boot does not re-author it (L-76, T73).
- GraphQL `VerifyResult` gains `quarantined: [String!]!` (the ids this node holds in its quarantine, sorted) and `unparsableBlocks: Int!` (T81). Since T88 `quarantined` lists at most the first 1,000, like `errors`, and the new `quarantinedTotal: Int!` counts them all (L-103, T88).
- `ledger::service::ResourceRule`, `enforce_resource_limits_for`, `enforce_resource_limits_as_stored`, `ledger::parse::ParseLimits::{WIRE, IDENTIFY}` and its new `amount_cap` field (struct literals need it), `LedgerDag::children_awaiting`, and the constants `MAX_CURRENCIES_PER_OPEN_LEGACY` and `MAX_POSTING_METADATA_KEYS_PER_TRANSACTION_LEGACY` are new. The wire's `validate_supply_entry` now parses under `ParseLimits::WIRE` (T81).
- `LedgerService` gains `set_verifier(DirectiveVerifier)` and `verify_own_history()`; `gl-node` installs the verifier right after the signer when signing is enabled and runs the pass before the startup compaction (T73).
- `gl-node` sets the ledger author from the node key right after loading it, whenever signing is enabled, and installs the signer only with signing enabled; with P2P on it checks the endpoint id equals that author and aborts otherwise. The boot banner for records quarantined at signature verification counts every pass (`LedgerService::signature_quarantined_total`, new); it used to count only the last one, which is 0 once the signer and verifier installs had quarantined. When every signature checked fails, a WARN says to check `p2p.meshId` and the node key. `ledger::service::PLACEHOLDER_AUTHOR` is new (T80). Since T89 the "every signature failed" WARN is judged once, over every pass (the signer's pass alone used to fire it when this node's own records were edited), says not to author until the domain or key is fixed, and the clock is not released while every checked signature has failed (L-98, L-99, T89). Records authored `"local"` outside the ledger (quarantined or held as text) count as this node's in every clock and diagnostic lookup (L-96, T89).
- `set_author_id` warns when this node's own records outside the ledger (quarantined, or held as unparsable text) carry the clock to within one adoption step of the Lamport ceiling, naming the node's own file as the source; the ceiling refusal can name such a record's author (L-91, T80).
- A local append's parents are chosen for author diversity: at most `max(1, 256 / distinct head authors)` heads per author, smallest id first, then the remaining slots by smallest id. Still a pure function of the head set, so every replica holding the same heads names the same parents. Smallest-id-only let a peer that grinds content ids keep every honest head unmerged forever (L-68, T72).
- Boot, and any adoption that opens one, logs a WARN when the history holds a lamport gap of at least 2^28 between two consecutive values (`LAMPORT_GAP_WARN`) — a jump no honest mesh makes — naming the author of the directive at the top of the gap and the bootstrap join (H-19, T72). Until T83 it was judged on the clock against the directive count (`4 × count + 1024`), which fired on an honest mesh after about a dozen fresh joins, and on the first honest adoption after a signing boot quarantined this node's own history (L-94, L-83, T83). Since T89 the check runs on the history the node serves (after the signature check and the quarantines), the line names the author at the top of the gap as the jumper *or* the first honest record above a removed one, and only a gap of 2^32 or more prescribes the bootstrap join — a smaller one is crossed by anti-entropy (L-100, L-111, L-113, T89).
- A record quarantined at boot because its signature does not verify no longer leaves the clock where its (edited) lamport put it: the clock resumes above what remains (L-87, T83). Since T84 an edited record's own lamport still counts unless it lies 2^28 or more above what remains, so a narration fix never lets the next write re-issue the lamport the original was signed at (L-97, T84).
- A node-written record carrying a directive-level `openledger-*` key that is not one of the four envelope keys loads without that key, with a warning, and the next compaction writes it without it; the key is outside the content hash and the signature and no peer ever received it. It used to be served locally and written back by every compaction (L-89, T83). Since T89 posting-level `openledger-*` keys are dropped too, and the live reconcile strips a pasted node-written record the same way instead of refusing it and deleting it from the file (L-109, L-112, T89).
- An amount spelling with too many digits for a stored amount — more than 28 fractional digits, or more than the 96-bit mantissa holds, trailing zeros included (10^21 admits at most 7 decimal places) — is refused with a message that says so, by the GraphQL scalar and the `.bean` parser, instead of "Invalid decimal string" / "Invalid number" (L-92, T83).
- A peer that has used its whole inbound byte budget no longer turns each `Supply` frame into one commit per directive: phase 1 flushes on its 16 MiB weight budget only, and what the byte budget cannot cover is held uncharged within it (L-90, T83). Since T88 at most 1 MiB of parsed weight per connection is held uncharged, so such a frame is committed per ~1 MiB of weight (64 commits for the 256-directive test frame, against 4 with the budget free and 256 before T83), and a peer's uncharged memory is bounded by `max(1 MiB, one directive)` per connection — about 2 MiB, so ~60 MiB per peer and ~480 MiB across the connection cap — instead of up to 512 MiB (M-62, T88; the figure corrected by T95, L-132). A frame the wire admits parses at up to ~211 MB (`decode_memory` pins 224 MiB).
- A fresh node catching up a chain longer than the per-peer orphan buffer (1,000 entries) asks for ancestors before descendants: the orphan buffer keeps the parent links of what it had to drop, and the next round's Want is ordered by them, so the chain arrives parent before child. A 1,300-transaction chain catches up in 2 rounds over loopback, a 3,000-chain in 3 (it took 30 rounds, and more). A peer that ignores the Want's order is not helped (L-95, T83). Since T88 each peer's refused orphans may hold at most a quarter of the parent-link table, and expired links are swept with the orphans, so one peer can no longer fill it and slow every other peer's chain join back to the old crawl (L-107, T88). A buffered directive that can only wait on one this peer served and this node refused for good is no longer asked for again every round, for the refusal's 10-minute lifetime (L-106, T88).
- A dangling symbolic link at the `.bean` or config path is refused as "a dangling symbolic link"; the message used to say symbolic links are refused, which they are not. The `--health-check` probe reads at most 64 KiB of the reply (0924 §5, T83).
- `LAMPORT_CEILING` errors and the boot ceiling warnings name the highest-lamport author **other than this node** when one exists; after the victim had authored on top of the poison they named the victim (T72).
- The "rejected remote directive from ALPN" warning is logged at most once per 10 s per peer, with `suppressed=N` on the next line (L-69, T72).
- A torn journal tail is kept as `<ledger>.journal.torn-<unix-seconds>`, never deleted. A zero-filled final record is torn, not corrupt (M-43, M-44, T68).
- A failed commit's recovery reload no longer installs a rebuild that lacks any record this node had already written. Only records staged since the last commit may be missing: a line adopted from the file is stamped at adoption and is this node's record from then on (the signed ones since T82, L-93; every stamped one since T86, so a signing-off node's hand line is kept too, and its deletion from the file is no longer a retraction — L-104; T93 removed the "not yet stamped" exemption, which no line could meet, L-124). A rebuild in which a record this node committed names a parent the rebuild lacks is refused as well; memory is kept and the next commit writes both (M-59, T86). Since T93 a line adopted from the file never takes a write staged in the same commit as its parent, so a failed commit's staged write is rolled back as its error says rather than kept and written later (M-65). A backup copied over the live `.bean` followed by a failed write keeps every acknowledged record, and the next write puts the union on disk; a record the backup spells raw keeps the envelope this node already committed instead of being re-stamped (L-81, T82). The install log reports `discarded_staged` and `discarded_file_adopted` separately (M-46, T74).
- After a recovery reload that fails, the next commit is always a full rewrite, and the journal is kept as `<ledger>.journal.torn-<unix-seconds>` instead of being deleted. A refused reload that saw a torn journal renames it the same way (M-49, T74).
- `LedgerService::uncommitted_count()` counts only directives this node staged. Directives adopted from the `.bean` (boot's operator input, a live reconcile) are not counted, so it is 0 right after any boot. `LedgerDag::ids()` is new (ledger crate API; M-46, T74).
- Temporary files are named `<name>.tmp.<pid>.<nonce>`, and stale ones are swept at start (L-57, T67).
- Log echoes of attacker-supplied values are bounded. Guard refusals are logged at most once per 10 s, with `suppressed=N` (M-41, T66). The swarm topic is logged redacted (M-32, T57).
- A padded `swarmTopic` or `meshId` boot error shows the length, prefix and whitespace offset, never the value (L-56, T71).
- A signing node with `p2p.meshId` unset logs a WARN whose remedy is to set it to the current `swarmTopic` verbatim. `meshId` becomes required in a later release (R-9, T71).
- `GL_NODE_API_KEY` set while `auth.enabled: false` logs a boot warning without the key (0922-v2 §5, T71).
- The GraphiQL page loads only pinned assets, each with a Subresource Integrity hash (`integrity="sha384-…"`, `crossorigin="anonymous"`): graphiql 4.1.2 (js and css) and React/React-DOM 18.3.1 production builds from `unpkg.com`, replacing the floating `react@18` development builds. The `https://graphql.org/favicon.ico` link, a third origin the page contacted on every load, is removed. A CDN that serves other bytes is refused by the browser (L-66, T71, T78).
- A journal whose final record is complete but fails its checksum is treated as a torn tail when no intact record starts inside it. This is the ext4 `data=writeback` crash shape: stale block contents, no NUL. The node boots with the torn-record warning and the journal is kept as `<ledger>.journal.torn-<unix-seconds>`. A checksum failure before the last record, or a damaged length that swallows later records — intact ones, or a torn one behind a record whose own bytes still verify, including one torn inside the first bytes of its header — still refuses boot (0923 §5, T78; L-85, T82; L-105, T86).
- The startup sweep removes only the reserved temporary names `<name>.tmp` and `<name>.tmp.<pid>.<16 hex digits>`. Other `<name>.tmp.*` files, such as `ledger.bean.tmp.backup`, are left alone (0923 §5, T78).
- A node that boots under a placeholder author and learns its id afterwards (every `gl-node` with P2P on) now resumes its lamport clock above its own quarantined records when the id is set. Operator input adopted at that boot gets the same lamport a restart or recovery reload would give it. Records written by this node and held as unparsable text now count toward the boot clock too (L-67, T78).
- Boot logs a WARN naming both sizes and the remedy when the ledger's canonical form (what every compaction writes) is larger than the 64 MiB file cap although the file on disk is not; every write to such a ledger fails until it is made smaller. Since T82 the node refuses those writes before staging them — mutations with `RESOURCE_LIMIT_EXCEEDED`, peer batches deferred with the backoff — instead of staging, failing at the write and reloading each time (L-64, T78; L-80, T82). Since T86 that holds after the startup compaction too: its refusal no longer triggers a reload, and every reload measures the rebuilt ledger again — before, the reload that followed the refused startup compaction lost the over-cap fact whenever the file held hand-typed lines, and every write after it staged, failed and reloaded for tens of seconds with the write lock held (M-58, T86).
- A dangling symlink at the journal path beside a missing `.bean` refuses boot without first creating an empty `.bean` (0923 §5, T78).
- ALPN: a `Supply` answering a `Want` is filtered to the ids that were asked for. Unsolicited entries are dropped before any parse, with a WARN. Refusals of entries a peer pushed on its own are never recorded against its refusal quota (L-60, T66).
- `deploy/gl-node.docker.json` sets `"meshId": "openledger/docker-dev"`, its own `swarmTopic`, so the stack's signed history stays valid (R-9, T71).
- Balances are exact sums, in any arrival order. A figure that does not fit a `Decimal` at its usual scale is rounded once, half to even, instead of at each scale. This is reachable only through amounts at widely different scales, such as `1000` plus `0.0000000000000000000000000001`. Such figures print up to one unit in the last place differently from before (L-79, T76).
- `balance` assertions and `verify` compare against the exact sum. A claim that matches only the rounded figure now fails (L-79, T76).
- The balance sheet's `Equity:Net-Income` prints `0.00` instead of `-0.00` for a currency whose net is exactly zero (T76).
- Internal: `ledger::service` is split from one 25,000-line file into a module per concern (boot, the history checks, the quarantine, authoring, commit, recovery, reconcile, peer ingest, access, and the shared rules and file I/O). Every public path is unchanged and no behaviour changes. Its unit tests are split the same way, into `service/tests/`.

### Added

- `auth.apiKeyPath` (default `./data/api.key`): where a loopback node with no `auth.apiKey` keeps the key it generates on its first boot (H-01).
- Format v2 (T45; `docs/FORMAT_V2_DESIGN.md`), on by default (see *Breaking*) and accepted always. `format.wire2`: the anti-entropy and gossip frames in an externally tagged encoding, on the `openledger/anti-entropy/2` protocol (served beside v1) and the `<swarmTopic>/2` topic. `format.idv2`: API writes carry `openledger-format: "2"`, their id covers their author (another peer can no longer take a record's id by publishing its body first — M-10) and they are signed over a length-prefixed message (L-06). Lines typed into the `.bean` keep v1 identity, so the file's repairs keep their ids.
- `p2p.joinFrom`: a node that has written nothing can join a mesh whose history carries a lamport gap by naming a current peer — its history is adopted past the adoption ratchet until the node holds all of it, then the ratchet applies to it like any peer. Before, such a node could only join by copying a peer's `.bean` (H-19). A removed author's transaction still needs the copy.
- `watchLedgerFile` (default `false`): poll the `.bean` every 250 ms and fold hand edits in promptly (M-19, T52).
- `http.maxConnectionsPerIp` (default 64, range `8`–`65536`, clamped to `maxConnections`; M-33, T55).
- `p2p.antiEntropySessionSeconds` (300, `30`–`3600`), `p2p.antiEntropyMaxAdvertPages` (512, `256`–`1024`), `p2p.antiEntropyMaxAdvertIdBytes` (64 MiB, 16–64 MiB) and `p2p.antiEntropyMaxSessionFrames` (100000, `10000`–`1000000`) (R-7, T70).
- `p2p.antiEntropyAcceptBurst` (8, `2`–`256`) and `p2p.antiEntropyAcceptRefillMilliseconds` (2000, `100`–`30000`) (M-40, R-7, T70).
- `p2p.antiEntropyMaxConcurrentExchanges` (8, `1`–`64`) and `p2p.antiEntropySupplyBackoffSeconds` (60, `5`–`3600`) (R-5, M-39, T71).
- GraphQL `exact: Boolean!` on `AccountBalance`, `TrialBalanceRow`, `TrialBalance`, `BalanceSheet` and `IncomeStatement`, and `actualExact: Boolean!` on `BalanceAssertionFailure`: `false` when the figure was rounded (L-79, T76).
- GraphQL `VerifyResult.truncated` (L-63, T69), and the error code `LAMPORT_ADVANCE` (T63). (`UNMERGED_HEAD_LIMIT`, added by T64, was removed again by T72 before any release.)
- `ledger::service::select_parents` and `BOOTSTRAP_JOIN_REMEDY` (T72); `largest_lamport_gap`, `LAMPORT_GAP_WARN` and `LedgerService::lamport_gap` (T83), which replace T72's `clock_is_far_above_history` and `CLOCK_HISTORY_WARN_*` constants before any release. `ledger::validate::explain_unrepresentable_amount`, `p2p::anti_entropy::order_want_ancestors_first`, `OrphanBuffer::known_missing_parents` and `p2p::orphan_buffer::MAX_PARENT_HINT_IDS` (T83).
- `.cargo/audit.toml`, which ignores exactly one advisory (`RUSTSEC-2026-0235`, `rkyv`, not compiled) and records the evidence (M-34, T56).
- This changelog (R-13, T71).

### Removed

- The `externalFileEdits` config key (M-19, T52).
- h2c and HTTP upgrade handling on the GraphQL port (M-22, T55).
- `graphql::query::domain_txn_to_graphql`. Callers pass the txid instead of re-hashing each row (M-45, T69).
- The hand-written `unsafe extern "C"` `geteuid` declaration. `libc` is now a direct dependency of `ledger` (R-17, T67).
- `ledger::service::MAX_UNMERGED_HEADS_PER_AUTHOR`, `ServiceError::UnmergedHeadLimit`, `LedgerDag::heads_authored_by` and the `UNMERGED_HEAD_LIMIT` error code (H-21, T72).

### Security

- **R-15:** a `balance` assertion is accepted only on an account an `open` has opened by its date — from a peer (it waits for the account, as a transaction does), from the file (a typed one is refused), and in what a node serves (a history assertion on an unopened account is held in the file, not served). Before, a peer could add any number of assertions on accounts the ledger never had (`docs/audits/RESIDUALS.md`).
- **Residual close-out:** boot now warns when one author's lamport steps add up past 2^32 though no single gap does — a joiner cannot cross them once that author is removed (B14); a block typed beside a record the node already serves is logged when it is dropped (C8); the quarantine banner defers to each record's own warning (C25); the parent-hint expiry queue is compacted at twice the live hint maximum, not four times (D6). Every other residual the audits recorded has a final disposition in `docs/audits/RESIDUALS.md`.
- **L-23:** a signing node must name its mesh, so a swarm topic two meshes happen to share no longer makes them accept each other's signed records (once each has its own `meshId`).
- **H-01:** the API is authenticated by default on a loopback bind too, with a generated key in a node-private file read under the node's secret-key rules (no symlink, owned by the node's user, mode 0600, one link). Before, any program or account on the machine — or a page past the browser checks — could write the ledger.
- **H-07 / H-12:** one lamport-ceiling rule on every path, plus a `2^32` adoption ratchet. One peer directive can no longer make a node author records nobody accepts, or brick it on restart (T46, T63).
- **H-08:** a lossy boot no longer reaches a rewrite. Refused records are quarantined, and compaction keeps them (T47).
- **H-09 / H-18:** Supply decoding and validation are bounded. A 1 MiB hostile entry costs 136 B of error text instead of 195 MB and a 55 MB log line (T48, T66).
- **H-10 / M-40 / M-06:** anti-entropy sessions have deadlines on both sides and a per-peer accept rate. A few peers can no longer pin every slot (T49, T70).
- **H-11:** a cancelled mutation no longer wedges every write path (T50).
- **H-13 / H-14 / M-37 / M-38:** the stop → edit → start workflow produces signed records. A failed reconcile no longer overwrites the operator's edit (T61).
- **H-15 / M-35:** removing the `.bean` under a running node, or crashing mid-compaction, can no longer install an emptier ledger or brick boot (T62).
- **M-46 / M-49:** a live file replacement plus one failed commit can no longer drop acknowledged records, and a failed recovery reload can no longer leave the next commit appending behind a torn journal tail, which bricked the next boot (T74).
- **L-70 / L-71 / L-72 / L-73:** near-cap writes and peer batches no longer pay a ledger reload per attempt, a public QUIC bind no longer turns every refused handshake into unthrottled log lines, and the config file no longer hangs boot or loads without bound (T77).
- **M-48 / L-78:** peer `Supply` entries are held to the §3.12 caps while they are parsed and again right after, before a batch can queue them. A 1 MiB body of 41,941 postings used to peak at 42× its size and be refused only at stage; a 15 MiB frame of them held 546 MB. Both now peak under 0.1× and nothing is queued (T75).
- **H-16:** an allowlisted peer can no longer inflate the head set until this node's own appends are refused everywhere (T64).
- **H-19 / H-21 / L-68 / L-69:** replication rules are stated on the content, not on the replica. The per-replica head bound that let one peer's split delivery leave two honest replicas with permanently different committed DAGs is gone; parent choice can no longer be gamed to starve honest heads; the one bound that remains relative to this node's clock (the ratchet) is diagnosed at boot and on adoption instead of partitioning later joiners silently, with the bootstrap join documented and pinned by the convergence harness; and manufactured ratchet refusals cost one fetch per clock step, not one per tick (T72).
- **H-17:** balances are exact and independent of arrival order, so replicas, `verify` and reboots agree (T65).
- **M-50 / L-79:** balances are exact integer sums that no ingress can overflow, a history written before T65 loads whole again and a fresh replica can sync it, and `balance` assertions compare against the exact sum (T76).
- **L-83 / L-87 / L-89 / L-90 / L-94 / L-95:** the H-19 warning is judged on the history, not on the clock, so it no longer fires on an honest mesh; an edited lamport no longer carries this node's clock; a stray envelope key is dropped instead of loaded; an exhausted byte budget no longer multiplies commits; and a long chain joins in a few rounds (T83).
- **L-80 / L-81 / L-84 / L-85 / L-93:** an over-cap ledger no longer pays a reload per write attempt; a restored backup plus a failed commit no longer re-stamps an acknowledged record or drops a signed hand line; a symlinked `.bean` no longer hides its target's journal; and a damaged length over a torn later append no longer drops an acknowledged record (T82).
- **M-51 / M-52 / M-55:** history an older build wrote over a T75 cap replicates; a record no peer can accept (past 10^21, or past a 4,096 ceiling) is quarantined with everything that depends on it instead of being served; and a hand-typed entry can no longer pass the metadata cap here and fail it at every peer (T81).
- **M-53 / L-82 / L-91:** a node that signs with P2P off writes its real author id, so its hand edits verify and turning P2P on no longer quarantines its history; an older node's `"local"`-signed history is re-attributed in place (T80).
- **L-96 / L-98 / L-99 / L-100 / L-108 / L-109 / L-111 / L-112 / L-113:** the pre-T80 placeholder author is this node in every clock and diagnostic lookup, so its records outside the ledger can no longer have their lamports re-issued or be blamed on a peer (once the key loads, a pre-signing record at the Lamport ceiling is named as this node's own, with the repair-the-file remedy); the total-signature-failure warning is judged over every pass and no longer walks the clock; the lamport-gap warning is judged on the served history, names the author at the top of the gap without accusing it, and prescribes the bootstrap join only for a gap anti-entropy cannot cross; hand lines that name each other are adopted in one boot whatever their order; and a stray `openledger-*` key is stripped from a node's record at both levels, on the live path as at boot, instead of the block being deleted (T89).
- **M-62 / L-106 / L-107 / L-102 / L-103:** an allowlisted peer at its inbound byte budget can no longer make this node hold up to 16 MiB of parsed directives uncharged per connection; nor make it re-fetch and re-verify the subtree under a record it refused, every round; nor take the whole parent-link table from other peers' chain joins; the memory test's budget states the densest frame the wire admits; and `verify`'s quarantine list is bounded (T88).
- **M-60 / M-61:** the symlinked-ledger guard can no longer be raced or bypassed by a second link — the link must sit in a directory only the node's user can write and is followed one hop — and converting a ledger to a link after an unclean stop can no longer hide its journal's acknowledged records (T87).
- **M-58 / M-59 / L-104 / L-105:** the L-80 refusal holds on gl-node's real boot path (no reload after the refused startup compaction, the fact re-measured after every reload); a failed commit's recovery can no longer install a record naming a parent that exists nowhere; a signing-off node's stamped hand lines are kept like a signing node's; and a damaged journal length over an append torn inside its header fails closed (T86).
- **M-70:** checking a transaction's currency no longer walks its account's whole `open`/`close` history. Since T91 the check computed, for every posting, the union of every `open` dated before it, so the cost grew with (postings × lifecycle events) — at boot, in the served-set rule and on every peer transaction. An allowlisted peer's run of `close`/`open` pairs on a busy account slowed every replica: 10,000 pairs took a 150,000-transaction boot from 3.7 s to 120 s. Each account now records, per currency, the earliest `open` that lists it, and the check is two lookups (3.96 s at 10,000 pairs); which transactions are accepted is unchanged (T97).
- **L-123 / L-127 / L-135 / L-136:** the lamport-gap warning now also measures the gap without the named author's records — two consecutive sub-2^32 jumps by one author, each crossable, are together uncrossable once that author is removed, and the warning now prescribes the bootstrap join for them — and calls a gap of exactly 2^32 crossable, as it is. CI's toolchain action is pinned to a `master` commit, which is not regenerated. The boot fuzzer's every sweep checks that a fresh peer adopts exactly what the node serves; the log-capturing tests no longer lose a line to a callsite another test registered first. The texts of the held-record promise, the backup warning after a failed rewrite, the `verify` fields and the restate remedy on a currency-constrained account say what the code does (T96).
- **M-66 / M-67 / L-130 / L-132 / L-133 / L-134:** what a peer is asked for no longer depends on other peers' copies or on stale bookkeeping. An id is left out of a peer's Want as doomed only by a copy that peer itself delivered — an author's second envelope of its own record could keep an honest peer's copy, and everything written on top of it, out of a replica — and never on a parent this node already holds. The filter is one pass instead of a fixpoint (a child-first advert of ~9,000 ids cost 10–15 s per exchange under the orphan-buffer lock). A record this peer already served and this node holds buffered is not asked for again unless its missing parent is in the same exchange. Expired parent hints are popped in insertion order instead of by a full sweep. The anti-entropy advert's id list is built once while a line waits for its rewrite. The documented uncharged-memory bound is corrected (T95).
- **M-68 / L-118 / L-119 / L-120:** a symlinked `.bean` is checked and followed through one open handle on the link's directory: an account able to write a directory above it can no longer swap that directory between the check and the follow and point the node at another file (the target is opened relative to the handle and must be the same file as the resolved path). A link whose target differs from the file's name only in letter case or Unicode normalisation now resolves instead of being refused as a chain; on macOS a link directory carrying an access control list is refused; stale temporary files an older build left beside the link are now removed on gl-node, not only by library callers (T94).
- **M-65 / L-115 / L-116 / L-117 / L-122 / L-124:** a failed commit's recovery reload rolls back what failed. A hand edit adopted during a write no longer takes that write as its parent, so the write whose call failed is rolled back instead of being kept, counted and served; at the size cap every mutation is refused before staging (until T100, only while the over-cap fact was already set). The reload never lowers the clock below a lamport this node issued to a write it discards, so the next write in the same process cannot re-issue its `(author, lamport)` pair (after a restart it can, and since T100 no peer was offered the discarded write). A line adopted from the `.bean` is not served until its canonical rewrite succeeds, so a restart after a failed rewrite cannot give it a second envelope on the mesh. The reload works at the path the node started with and refuses one that has become a symbolic link since. A damaged record length over an append torn inside its first header bytes fails closed in both of the journal's length checks (T93).
- **M-74 / L-147 / L-148 / L-149 / L-154:** near the size cap, a write is judged against the rewrite it will take: while a line adopted from the file awaits its canonical spelling, the rewrite carries this node's envelopes for it, and a write whose record fitted the file's size but not the rewrite passed the pre-write check, failed as an "internal storage error" and cost a full reload — each mutation and each peer batch, over and over. Such a write is now refused before staging, as a resource limit, and a rewrite over the cap is refused before it is written (M-74). When a recovery after a failed commit keeps memory instead of reinstalling it — the ledger path became a link, the files lost records, a kept line names a missing parent, or the reload itself failed — the write whose call failed is rolled back; before it was counted, served, and written by the next commit (L-147). A write is not offered to peers until its commit succeeds, and neither is a record that descends from a line awaiting its rewrite (L-148, L-154). Choosing the parents of a large hand edit beside a large staged batch costs their sum, not their product (L-149) (T100).
- **M-71 / L-137 / L-138 / L-139:** the symlinked-`.bean` check now binds the path the node uses, not only the file: it must be the file the link names in the directory the link names. An account able to write a directory above the link's could swap that directory while the node started and have it handed a hard link of the ledger inside a directory the account controls, which the node then read, journalled and compacted (M-71). On macOS, a link directory's access control list refuses the link only when an entry lets another account add or remove entries in it; any ACL at all was refused, the home folders' own `deny delete` included, and the printed `chmod -N` remedy removed that protection (L-137). A FIFO put where the link's directory was can no longer hang boot (L-138). The startup sweep of temporaries beside a link never removes the link's own target, which an operator may have named like one; it did, and the node started an empty ledger (L-139). A link whose target is missing is refused when the node starts, before the lock (T101).
- **M-76 / L-150 / L-151 / L-152:** a record waiting for its parent is held once per peer that sent it, and each peer is asked for records in the order its own copies give. An allowlisted peer could sign its own envelopes of another peer's records naming other parents: its copy took the one slot, the honest copy was dropped as a duplicate, and the honest peer's Want was put in the wrong order, so a replica catching up from it gained one record per exchange (M-76). A parent hint recorded at the moment the hint queue was compacted never expired (L-150). A record buffered from its only peer is asked for again once its parent arrives through the `.bean` (L-151); it waited up to an hour. The Want filters walk the peer's own buffered and hinted records instead of every id it advertises, and hold the ledger's lock only to look up those records' parents (L-152) (T102).
- **M-73 / L-140 / L-141:** the restate remedy says to restate on **one** node: every node's log names the same held records, and before this each told its operator to restate them, so two operators who both did restated one deposit twice — two records every replica served and counted. The warnings, the startup banner and the README now say to restate on one node, without the restated record's own `openledger-*` lines, and that every other node adopts the restatement and must not restate; once a node holds nothing that descends from an over-cap block, its boot says to delete that block if the restatement is served. The banner also says that when every signature failed, the fix is `p2p.meshId` or the key, not the records (M-73). A pasted record whose lamport is more than 2^32 above this node's clock is still refused by the running node and dropped from the file, while boot loads the same bytes: the refusal now says so and how to keep the record (stop, put it back, start), and the README documents it (L-140). A record of this node's own that the running node holds in the file now moves the clock past its lamport, as boot does, so the node never stamps the same (author, lamport) pair again (L-141) (T103).
- A history record in the `.bean` whose posting has no amount is held at boot, with what descends from it, instead of served: every peer refuses a transaction that does not write every amount, so the node served a record no fresh replica could hold whenever it could not check the record's signature. The boot warning names the record and says to write the amount back or restore it.
- **M-64 / M-69 / L-114 / L-121 / L-125 / L-128 / L-129 / L-131:** every remedy the node prints works, and the served-set rule leaves nothing served over a held parent. The rule runs until nothing more is held — a hand-edited half envelope whose parent it held, and a hand line refused at the lamport ceiling, no longer leave a signed record served over them. gl-node's boot banner no longer tells the operator to delete an edited block and append a reversing entry (which held its descendants and counted the entry twice). The "every signature failed — check `meshId`, do not author" warning is no longer hidden by a hand line in the same boot. The quarantine warning's "add the missing open" is adopted at boot and under a running node, and so is the "delete its openledger-* lines" remedy. A hand child of a hand parent with an elided posting is adopted in the same boot, and hand-parented lines are ordered in linear time (20,000 in reverse order booted in 58 s, now under 1 s). A block retyped by hand beside a held record of the same body is adopted as the node's own instead of being dropped from the file (T92).
- **M-63 / M-09:** a later `open` no longer narrows an account's lifecycle verdicts. A transaction's currency may be listed by any `open` of its account dated no later than it (before T91, only the latest such `open`), so a peer's second `open` of an account with another currency list can no longer make every node stop serving history it had accepted — and everything written on top of it — at its next restart. An ingested `close` is refused only when it would close the account on the date of a transaction this node holds; before T91 a transaction after a later re-open counted against it too, so a replica that received the re-open and the transaction first (anti-entropy asks for the newest records first) refused an honest `close` for good and from then on disagreed with every other replica about the account (T91). The `close` rule was still order-dependent and is replaced by T98 below.
- **H-25 / M-09 / M-75 / L-153:** a `close` a peer sends or the `.bean` holds is data: it is always accepted, and it never refuses a transaction from a peer or the file — such a transaction is accepted whenever an `open` of its account is dated on or before it. Until now a `close` was refused when this node held a posting in the stretch it closed, and a posting after a `close` was refused, so which of the two a replica kept depended on which arrived first: one allowlisted peer's `close` and posting, or two operators on either side of a partition, left replicas apart for good, and since T91 a `close` that arrived before its own re-open was refused and cached as refused for good (H-25). A `close` held only on this node could also be accepted over a record this node alone held, which the printed "restore the original line" remedy could then never bring back (M-75), and a hand `close` typed before a hand re-open was held at one boot and served at the next (L-153). A `close` still stops this node's own API writes after it — unless a transaction dated after it (before the next `open`) is already held, which it no longer stops — and `closeAccount` still refuses to close over a later transaction. Upgrade every node: an older one refuses records this build accepts (T98).
- **M-72 / L-142 / L-143 / L-144 / L-145 / L-146:** when the file spells a record twice, boot keeps both copies until it has judged them, and serves the one every peer can adopt. Before, it chose once, before the closure, the signature check and the served-set rule had spoken, so after a crash a held chain re-entered through the API in date order, one adopted from a peer that restated it, or an API re-entry of a record whose file copy was edited, were held again — the records the node had acknowledged, and everything written on top of them — and the startup compaction deleted the copy that would have been served (M-72); the choice is now one linear pass (its descendant walk made a crafted file boot in quadratic time, L-142). A block retyped by hand beside a held record is adopted whichever check holds the record — before, only when the record descended from a refused one; beside a record the signature check or the rule held, the typed block was dropped silently, and "add the missing open" typed with the held `open`'s own id did nothing at boot (L-143). A record held only because its parent was held comes back in the same boot once a retyped copy of that parent is adopted (L-144). A typed copy refused when it is finalised stays in the file beside the node's own copy, as the warning says, and the record stays held back on the wire until then (L-145). The served-set rule runs as a loop that reaches its end in one round on any file — it recursed once per round, so a crafted chain of hand-parented lines cost a full rebuild per link and a failed commit's recovery could abort the process with a stack overflow (L-146) (T99).
- **H-24 / L-126:** what this node holds back is judged on each copy's parents, not by content id, on the wire and on the live file path: a copy of a held record naming parents this node serves is adopted, so the "restate the chain" remedy applied on one node no longer leaves every other node refusing the restated records for good; when the file and the journal hold two copies of one record (an API re-entry of a held record, then a crash), boot serves the copy whose parents it holds; and the live reconcile keeps in the file, in the quarantine, a pasted node-written record it refuses for a reason boot would hold it for, where it used to delete it (T90).
- **M-56 / L-101 / L-110:** the file path, the wire and every boot now agree on what this node holds back: a record every peer refuses — including one over the 1 MiB body cap — and what descends from it are refused by the wire as well as quarantined at boot; transactions on an account whose `open` was refused are judged with the peers' own check after the hand edits are adopted; and a hand re-`open` cannot give an account two `open`s mesh-wide (T85).
- **H-23 / M-57 / L-97:** a record no peer could adopt — its parent edited, deleted, restated or unparsable, or its account not open for it — is quarantined with its descendants instead of served, so no hand line or API write is signed over it; a hand line appended beside an edited lamport is stamped after the clock is settled; an edited record's lamport is never re-issued (T84).
- **H-22 / M-54:** fixing a signed record and appending a line in one edit, a hand parent that is only in the quarantine, or a pasted half envelope naming another node can no longer produce a signed record no peer can resolve, which orphaned everything the node wrote afterwards (T79).
- **H-20 / M-47 / L-74 / L-75 / L-76 / L-77:** boot verifies what it loads. An edited or split node-written record, a half envelope, a dangling hand-typed parent or a re-open can no longer be served under a signature no peer accepts and become the parent of everything the node authors afterwards (T73).
- **M-36 / M-43 / M-44:** ledger-side opens enforce file-type discipline, and journal policy fails closed (T67, T68).
- **Known residuals** remain listed in the trackers. They include the IPv6 /48 reach of the per-IP cap (L-61).
