# Plan: importing transactions from files (from intent.md, 2026-12-16)


## Who reads which file

- **`.bean`:** the node. The text is sent; `ledger::parse` reads it.
  `option` lines, and every directive but a transaction or an `open`, are
  counted and left out. A line it can't read refuses the file, with the
  line's number.
- **QuickBooks' two exports and a bank's CSV or OFX:** the web app, as for
  the chart of accounts. It maps QuickBooks' account names to the books'
  (by `ui-name`), and a statement's columns to date, amount and
  description. A *Transaction List* row whose other side is *-Split-* can't
  be rebuilt: the app says which, and the person takes the *Journal* for
  those. The node sees entries and bank rows, not files.

## The review list

A file beside the books, `imports.json`, on the server the file was sent
to, written as the bank inbox is (whole, on a copy, then renamed). As
built it is a folder, `imports/`, with two files an import (*Unit 2, as
built*).

```graphql
type Mutation {
  # A write key. The node reads the text; all or none.
  importBeanFile(name: String!, text: String!): StagedImport!
  # A write key. Entries the app has read from a file; all or none.
  importEntries(name: String!, source: String!, entries: [TransactionInput!]!,
                accounts: [AccountToOpen!]): StagedImport!
  # Write the import's waiting entries, all or those named, as one batch.
  approveImport(id: ID!, entries: [Int!]): BatchOutcome!
  # Drop an import, or some of its entries, from the list. Nothing is written.
  discardImport(id: ID!, entries: [Int!]): StagedImport
}
type Query {
  stagedImports: [StagedImport!]!
  stagedImport(id: ID!, limit: Int! = 100, offset: Int! = 0): StagedImport
}
type StagedImport {
  id: ID!, name: String!, source: String!   # bean, quickbooks-journal, …
  by: String, byName: String, at: String!
  waiting: Int!, approved: Int!, skipped: Int!   # skipped: the books had it
  leftOut: [LeftOut!]!          # kind (balance, price, …) and how many
  accounts: [String!]!          # those it would open
  entries: [StagedEntry!]!      # a page: place, entry, state, batchId
  refused: [RefusedEntry!]!     # with any, nothing was staged
}
```

- **Staging checks everything** an approval would: each entry as
  `appendTransaction` would judge it, against the books with the file's
  `open`s made (011 unit 27's rule). With any refusal nothing is staged.
- **Skipped at staging:** an entry the books hold, whoever entered it and
  whenever. The same file staged twice stages nothing new.
- **Approving** writes the accounts the entries need and the entries, in one
  commit, as a batch (016): judged again against the books as they are
  then, all or none. Its undo deletes the entries; the accounts stay.
- **At most 2,000 entries an approval;** a larger import is approved in
  parts, each a batch. Staging takes a file of up to 50,000 entries.

## Batches with new entries (016, extended)

`changeTransactions` gains `add: TransactionInput`. A batch's history has a
new kind, `ADDED`; its undo is a delete. A batch may then hold 2,000 changes
when an import makes it; a client's stays at 100.

### Unit 1, as built (2026-12-16)

- **`add`** is planned like any change of the batch: worked out with
  nothing staged, checked with the rest, staged last.
- **"The books already have it"** is one rule for every import. An entry
  is the same transaction as another when its date, payee, narration and
  lines agree: accounts, amounts by value, costs and prices. Its flag, tags,
  links and keys don't count, nor who entered it; a line typed without its
  amount counts as what it comes to (`hash::own_digest`).
- **An entry counts by what it ever was.** The read model keeps every
  version by that digest. An entry edited, categorised or voided since it
  came in is still in the books, so the same file again adds nothing. One
  deleted since is not, and can be entered again.
- **Counted, copy for copy.** A batch with two payments alike, into books
  that have one, enters one: the books' are passed over one for one. Two
  alike that one batch enters would be one record, since a record is known
  by what it says; the second says which it is (`copy`, a thirteenth key
  only the node writes).
- **Beside another change:** a new entry that is the same transaction as an
  entry another change of the batch names is refused. Which the books
  should end with can't be told.
- **Passed over** is said: `BatchOutcome.passedOver` has the places. If a
  batch entered the entry the books have, that counts towards the batch
  being this call's retry: the one batch that made every change made
  before and whose changes these all are. Entries from elsewhere, or from
  other batches, don't count either way.
- **Several servers:** two that enter one file before they sync both enter
  it. The rule is each server's own books.
- **`ADDED`** is only in a batch's list (`from` and `to` both the entry's
  first version). An entry's history is unchanged: it starts at its first
  version, which `Transaction.enteredBy` and `enteredAt` describe.
- **The undo** of an added entry is a delete, and the undo of that a
  restore.
- **The limit stays 100** for a client's batch. The 2,000 of an approval
  comes with unit 2, which calls the ledger itself.

### Unit 2, as built (2026-12-16)

- **The node reads the file block by block** (`ledger::import::read_bean`):
  a transaction or an `open` is handed to the parser that reads the node's
  own file; every other directive, and `option` and its like, is counted
  and left out. An error's line is its line in the whole file.
- **Staging judges the file as one approval of all of it would,** with
  nothing staged (`LedgerService::import_staged`, the batch of unit 1 with
  an import's accounts open for its entries). So what is refused at staging
  is what an approval would refuse, but for what entries come to together.
- **Two files an import:** `imports/<id>.json` (what it is, and for each
  entry its line, its date, where its text is, the entry the books had for
  it, the entry an approval wrote for it, whether it was dropped) and
  `imports/<id>.entries` (the entries as the node writes them, each found
  by its offset). A page of a large import reads its own entries only.
- **An entry's state is not stored.** It is read from the books: approved
  while the entry written for it is in them, skipped while the one it was
  skipped for is, waiting otherwise.
- **An approval** opens the file's accounts the books lack and enters the
  entries in one commit, as one batch; the import is noted once the commit
  is durable. If the node stops between the two, the entries are in the
  books and the import says they wait: the next approval finds the books
  have them, and marks them skipped.
- **A line written without its amount** is kept with the amount it comes
  to.
- **Ids are the node's:** 32 hex digits, checked before they are part of a
  path.
- **After the review** (the log has the findings):
  - A record of a correction (any of `corrections::NODE_KEYS` on an entry)
    refuses the file. A node's own file has an entry's old versions and
    reversals as entries; the duplicate rule leaves reversals out, so they
    would have been entered as plain entries and counted twice.
  - One lock a ledger's imports (`ImportStore::changing`), held from before
    an import is read until it is written back, by `finishImport`,
    `approveImport` and `discardImport`. Order: that lock, then the write
    permit, then the ledger's lock.
  - The files are node-private as the bank inbox's is: a fresh `0600` file,
    synced, renamed, the folder synced; read through `open_checked`.
  - 10 imports being sent and 50 in the list, a ledger; the three
    mutations that write files weigh as the other writes do.
  - An approval is told to subscribers and peers before it is noted on the
    import, and a note that can't be kept is logged, not answered as a
    failure: the entries are in the books.
  - An account the file opens twice is opened once, on the earliest date
    (a node's file opens one again when `openAccountEarlier` was used).
  - An indented line under no entry is an error, as in the node's own
    file. What is judged at staging is the entry as read back from what is
    kept, which is what an approval enters.
- **`approveImport` answers the batch's id and a count,** not the batch:
  with the batch, the answer offered 75 fields, over the 63 a heavy field's
  weight covers (011 unit 7c). `transactionBatch` has the rest.
- **Left as it is, to decide:** a `plaid-` link in a file is kept, as
  `appendTransaction` keeps one, so the entry is a bank-feed entry: on a
  server where that bank isn't connected it can't be deleted or its batch
  undone (`BANK_NOT_CONNECTED`). Unit 4 settles what a bank entry from a
  file is. And the books' own later `open` refuses earlier entries; the
  person moves it back with `openAccountEarlier`.
- **Not done here:** `source` other than `bean` (unit 3). Measuring a file
  of 50,000 entries, the staging's hold on the books (it takes the write
  lock to judge), and the list's file (unit 6).

### Unit 2b: what the UI asked after reading unit 2 (2026-12-16)

- **Which accounts aren't open, over the whole file**
  (`ImportOutcome.notOpen`, `notOpenTotal`). A file refused for an entry
  dated before its account opened names, each once and by name, every
  account its entries are on before it is open as the import would have
  it: the account, the books' first opening (`openedOn`; null: the books
  don't have it), and the file's first date on it (`firstDate`). So the
  app can open them all earlier in one step and send the file again:
  `openAccountEarlier` for one the books have, `openAccount` on `firstDate`
  for one they lack (the file's own later `open` is then passed over, with
  its currencies and keys: to keep those, the `open` line is moved in the
  file instead). The
  first 500, as `openAccounts` takes; `notOpenTotal` counts them all. It
  is worked out from the file's entries and opens and the books' accounts,
  not from the refusals, of which only the first account of each entry is
  named.
- **A bank feed's link is left off** (the maintainer, 2026-12-16: drop the
  link). An entry in a file with a `plaid-` link would be a bank-feed entry
  in the new books, whose inbox never had its transaction: on a server
  whose banks don't map its account it couldn't be deleted, voided, or its
  batch undone. The import leaves the link off, so the entry is a plain one
  on every server and every version, and counts the links left off in
  `leftOut` under `plaid-link` (`bank-link` since unit 5b, which leaves a
  statement's link off too). On a server new to the company the link
  couldn't have matched the feed anyway: a bank connected again gives its
  transactions new ids. Rejected: keeping the link and marking the entry
  with a key of the node's (every bank rule would have to read it, and a
  server on 0.10.0 wouldn't), and refusing the file.
- **To ship together** (the UI session, 2026-12-17): until unit 5 marks a
  feed's row that looks like an entry in the books, nothing warns the
  person in the case below, and booking such a row counts it twice. If
  0.11.0 is ever cut short, this unit and that part of unit 5 go out in
  the same release.
- **Where the link would have matched** (the review): a company started
  over with `FETCH_AGAIN` keeps its bank connections, and its inbox fetches
  the bank's history again. If the old books' clean download is then
  imported, the inbox still offers those transactions, since the feed knows
  a booked one by its link (`held_imports`): booked from there, each would
  be in the books twice. The maintainer chose on a description that left
  this case out; it is put to them with this unit. Open: keep the link when
  a bank of this server maps the entry's bank account, or leave it to
  unit 5, which marks a feed's row that looks like an entry in the books
  (`possibleDuplicate`).

### Unit 3: entries the app read (2026-12-17)

QuickBooks' *Journal* and *Transaction List* exports are read by the web
app, which sends entries, not a file (*Who reads which file*). They go
through unit 2's list, by the same calls.

- **Two more sources** for `beginImport`: `quickbooks-journal` and
  `quickbooks-transactions`. `StagedImport.source` says which.
- **`addToImport(id, part, text, entries)`:** a `bean` import's part is
  `text`; a part of the other two is `entries`, each as `appendTransaction`
  takes one (`TransactionInput`), at most 5,000 a part. The wrong one for
  the import's source, both, or neither, is `INVALID_INPUT`.
- **An entry is checked as a client's on the way in:** its flag, and its
  keys by the rule every client write is held to (`ui-` keys only). Then
  it is written as the node writes an entry and read back: one that
  doesn't read back as itself (a name that is no account, say) refuses the
  part, `INVALID_INPUT`, saying which entry of the part. Nothing of the
  part is kept.
- **A part is kept as that text,** entries one after another. So the parts
  joined are a Beancount file of transactions alone, and `finishImport` is
  unit 2's from there: judged whole against the books, duplicates
  skipped, `notOpen`, a bank feed's link left off, 50,000 entries and
  32 MiB at most. The same entries in the same order are the same bytes
  however the parts were cut, so the retry rule holds as it is.
- **No lines:** an entry of these sources has its place and no line, in
  the list and in a refusal.
- **No accounts:** these exports name accounts without their types; the
  chart import (011 unit 27) comes first, and `notOpen` says what is
  missing or opened too late.
- **Proof:** the UI's calls: parts out of order, a part refused whole, the
  wrong kind of part, an entry the books have, the same entries cut
  otherwise, an account not open, an approval. Revert checks for each.

### Unit 4: Pending without Plaid (2026-12-17)

What the UI needs to show its banking screens on a server that only takes
files, and to tell a file's rows from a feed's (*What the UI session
said*). The breaking change is here.

- **No refusal without Plaid.** On a server where Plaid is off for the
  company, `bankInbox`, `ignoredBankTransactions` and `connectedBanks`
  answer empty, not `PLAID_NOT_ENABLED`; `classifyBankTransactions`,
  `ignoreBankTransactions` and `restoreBankTransactions` answer each item
  as they do one the inbox doesn't hold (`NOT_IN_INBOX`, `NOT_IGNORED`).
  `me.allowedFields` lists these six whatever Plaid is. What only a bank
  connection can do still refuses: the link token, connecting, mapping,
  syncing, `fetchBankTransactions`.
- **`me.bankFeed`:** whether this server holds the company's bank
  connections (Plaid on for it here).
- **Breaking:** `InboxEntry.itemId` and `accountId`,
  `InboxAccountCount.itemId` and `accountId`, and `IgnoredEntry.itemId`
  become nullable: a row from a file (unit 5) has no bank item. A feed's
  row has them as before.
- **By ledger account:** `bankInbox` and `ignoredBankTransactions` take
  `ledgerAccount`, the rows of the bank accounts mapped to it now;
  `InboxAccountCount` says its `ledgerAccount` (null: not mapped).
- **`fromBank: true`** on `journal` and `journalPage`: the entries from the
  bank, by the one rule the books have for it
  (`corrections::is_from_the_bank_feed`): today a bank feed's link, with
  unit 5 a statement's too. The Posted tab in one ordered page.
- **Moved to unit 5:** the inbox's own store on a server without Plaid, and
  the manual bank accounts. Until a statement is uploaded such a server's
  inbox has nothing a person can act on, and the store's file must change
  for a row with no bank item, which is decided with the rows themselves.
  A server that had Plaid once and has it off keeps its `bank-inbox.json`
  unread, as today.
- **Proof:** the UI's calls on a server without Plaid and on one with:
  empty answers, each mutation's refusal, `allowedFields`, `bankFeed`, a
  page by ledger account with its counts, `fromBank`. Revert checks for
  each.

## Bank statements

- **Pending without Plaid:** the bank inbox is opened by the ledger, not by
  the Plaid service, which becomes one of its two sources.
- **A manual bank account** is a ledger account a statement is uploaded for.
  Its rows are in `bankInbox` beside the feed's, with `source: FILE`, and
  are booked, ignored and restored by the same calls.

```graphql
type Mutation {
  # A write key. Rows the app has read from a statement, for one account.
  uploadBankStatement(ledgerAccount: String!, name: String!,
                      rows: [StatementRow!]!): StatementUpload!
}
input StatementRow { date: Date!, amount: Decimal!, currency: String!,
                     description: String, payee: String, bankId: String }
type StatementUpload { added: Int!, skipped: Int!, possibleDuplicates: Int! }
```

- **Skipped:** a row with a `bankId` seen for that account; a row the same
  as one of an earlier upload (account, date, amount, description).
- **Possible duplicate:** the same account, date and amount as a row waiting
  or an entry posted. It goes to Pending with `possibleDuplicate: true`.
- **Booking** writes the entry with a link of its own kind (`file-…`), so a
  delete puts it back in Pending as a bank feed's does.

### Unit 5, in three (2026-12-17)

The sketch above stands but for what follows. Each part is a commit.

- **The link is `bankfile-<row id>`** (the maintainer, 2026-12-17), not
  `file-`: a link a person types that starts `file-` would have made a
  bank entry of theirs.
- **A store of its own:** `statement-inbox.json` beside the books, on the
  server the statement was sent to, written as `bank-inbox.json` is and by
  the same code. Not in `bank-inbox.json`: a row with no bank item can't be
  read by 0.10.0, which would then not serve a company with Plaid after a
  rollback. 0.10.0 leaves the new file alone, and a statement's rows are
  there again after the next upgrade. Every ledger opens it, with or
  without Plaid; a start-over moves it away with the books.
- **5a, statement rows in Pending.**
  - `part`, a number the app gives each call of a statement (after the
    second review): a call sent again under a number the upload has had
    takes nothing. Of rows alike, a later statement's row is one booked or
    ignored before one that waits.
  - `uploadBankStatement(ledgerAccount, name, rows, uploadId)`: at most
    5,000 rows a call, each `{ date, amount, currency, description, payee,
    bankId }`, the amount in the inbox's sign (money out negative), for an
    open account. A longer statement goes on in further calls with the
    `uploadId` the first answered. The answer is the upload: its id, how
    many rows were sent, added and skipped.
  - **Skipped, the sure duplicates:** a row whose `bankId` an upload of
    that account already had; or, with no `bankId`, a row the same in
    date, amount, currency, description and payee as one of an earlier
    upload of the account, copy for copy: a statement with two alike adds
    two to an account that had none, and one to an account that had one.
    Rows alike within one upload are all taken.
  - **As built, a row is of every upload that has it** (after the review):
    the account's rows are remembered once each, with the uploads that had
    them. A row of an upload is the next such row of the account that
    isn't that upload's yet, or a new one. So it doesn't matter in how
    many calls a statement comes or what came between them, and an upload
    taken out takes only the rows that were its alone. The first build
    counted rows against "earlier uploads": taking one out lost the rows a
    later upload had skipped for it, and a statement gone on with after
    another had come took a row twice.
  - `bankInbox` and `ignoredBankTransactions` list them beside the feed's,
    by date: `source: FILE`, `uploadId`, `ledgerAccount`, no `itemId` or
    `accountId`. `waitingByAccount` has a count for each such ledger
    account, with no ids and always its `ledgerAccount` (what the UI keys
    a manual account's card by). `itemId` or `accountId` given leaves them
    out. Ignoring and restoring take their ids as a feed's.
  - `statementUploads(ledgerAccount)`: the uploads, the latest first, each
    with who sent it, when, and how many of its rows still wait. A manual
    bank account is a ledger account with an upload.
  - `removeStatementUpload(id)`: the rows that are its alone and still wait
    leave Pending, so the file can be sent again. A row another upload has
    stays; rows booked or ignored stay as they are, and still count.
- **5b, booking them.** `classifyBankTransactions` books a statement's row
  to its ledger account, with the link `bankfile-<row id>`. The books' one
  rule for an entry from the bank
  (`corrections::is_from_the_bank_feed`) takes either link: not voidable,
  the bank line and the date kept on an edit, `bankLine`, `fromBank`,
  `excludeFromInbox`, `bankOutcome`. A deleted one goes back to Pending on
  a server that has an upload for its account (as built: on the server
  that remembers the row, whether an upload still has it or not). An
  import leaves a `bankfile-` link off as it does a `plaid-` one.
  `source` is an argument of `bankInbox` and `ignoredBankTransactions`
  (asked by the UI).
- **5c, the possible duplicate.** `possibleDuplicate` on a row of either
  source, worked out when the inbox is read: the same ledger account, date
  and amount as an entry in the books or another row waiting, with which.
  This is the part to ship with unit 2 (*To ship together*).

### Unit 6: several servers, the upgrade, large files (2026-12-17)

No new API. What units 1 to 5 built, shown where their own tests didn't go,
and mended where it doesn't hold.

- **Three servers of one company** (`shipped_binary`, the built binary over
  loopback): a chart opened in one call on A is on B and C; a `.bean` file
  imported and approved on B is in every server's books, its batch listed
  alike, the review list on B alone; the same file sent to C stages with
  every entry skipped; C undoes B's batch, the entries leave every server's
  books and wait again on B. A statement uploaded on A and a row booked
  there: the entry is on every server, held to a bank entry's rules on each
  (no void on B); deleted on C, C says the row waits for its server, and A
  has it back in Pending. The same statement uploaded on B: its row is
  marked as looking like A's entry.
- **The upgrade rehearsal** gains an import approved and a statement's row
  booked on this release: 0.10.0 on those files keeps the books and leaves
  `imports/` and `statement-inbox.json` alone; this release, back on them,
  still has the list and the rows.
- **Measured** (`cargo xtask measure-imports`, the release binary): an
  import of 50,000 entries sent, finished and approved 2,000 at a time, and
  one batch undone, with the node's memory at its peak; how long a small
  read and a small write wait while `finishImport` and `approveImport` run;
  the same on books that already hold 50,000 entries; a statement inbox
  grown to 100,000 and to 300,000 remembered rows, an upload and
  `statementUploads` timed at each. The numbers go in the log, and what
  they say about the limits (the 2,000 an approval takes, the 50,000 an
  import holds) in the README where it differs from what is written.
- **Tests owed** by earlier units where they are cheap: the cut at 100
  refusals, the 50,000 limit through the API.
- **Not here:** `scripts/rehearse_join.sh` (two virtual machines, the
  installer, the network): the maintainer's to run before the release.

## Order of work
1. **New entries in a batch,** and their undo.
2. **The review list, with `.bean` files:** staging, the list, approving,
   discarding.
3. **Entries the app read** (`importEntries`), for QuickBooks' two exports:
   the same list.
4. **Pending without Plaid,** and manual bank accounts.
5. **Statement uploads,** with the duplicate rules.
6. **Several servers, the upgrade rehearsal, a large file measured.**

## Risks
- **Size.** A migration is tens of thousands of entries: the list's file,
  an approval under the write lock, and its undo. Measured in unit 6; the
  2,000 may move.
- **The review list is on one server.** A person on another server doesn't
  see it. Said in the README, as for Pending.
- **Unit 4 moves the bank inbox** out of the Plaid service: every bank test
  runs on it.
- **"The books already have it"** is judged on content. Two real payments
  alike in every field are one to it; the app shows what was skipped.

## Alternatives rejected
- **Straight into the books with one undo** (the maintainer chose the
  review list, 2026-12-16).
- **The review list in the books,** as records: unapproved entries would be
  signed and sent to every server, and never leave.
- **The node reading CSV and OFX:** bank CSVs differ by bank; mapping
  columns needs a person at a screen.

## Proof
Each unit's tests are the UI's calls, on one server and across a restart,
with revert checks for: a file half staged, an entry the books hold staged
again, an approval half written, an undo that leaves an import's entries, a
statement row counted twice, Pending needing Plaid.

## What the UI session said (2026-12-16)

The shape suits: staging, one approval as a batch, `passedOver`. Taken, each
in the unit named; where it differs, this replaces the API above.

- **An import is sent in parts (unit 2).** A request is at most 2 MiB, about
  5,600 entries, or 11,000 in a `.bean`'s text. So: `beginImport(name, source)`
  gives an id; `addToImport(id, part, text | entries)` adds a part, the
  parts kept in a file beside the books; `finishImport(id)` reads, checks
  and stages it. At most 50,000 entries, or 32 MiB of text. An import begun
  and not finished is dropped after a day.
  - A `.bean`'s parts are joined exactly as sent, so a cut may fall in the
    middle of a line; a refusal's line counts over the whole file, and an
    entry's place over the whole import.
  - A part sent again under its number replaces the one before, so a retry
    after a lost answer is safe.
  - No accounts beside the entries: the chart import comes first.
- **An outcome, not a list entry (unit 2):** `finishImport` answers
  `{ import, refused, refusedTotal, alreadyExisted }`. With any refusal
  `import` is null. A `.bean`'s refusals have their line; at most 100 are
  listed, with how many there are.
- **A retry (unit 2):** the same file finished again while its import still
  waits answers that import, `alreadyExisted: true`. The same file is the
  same bytes, or the same entries in order.
- **`StagedImport.entries(state, limit, offset)`** with the total for the
  state: `WAITING`, `APPROVED`, `SKIPPED`. A skipped entry has the txid of
  the one the books have (unit 2).
- **`approveImport` with no places** takes the first 2,000 still waiting, by
  date and then by their place in the file, and answers how many still wait
  (unit 2).
- **Its batches** are listed on the import, the latest first. **After an
  undo its entries wait again:** an entry's state is read from the books. It
  is approved while the entry it wrote is in the books, edited or not, and
  waits again once that is deleted, by an undo or by hand (unit 2).
- **Pending without Plaid (unit 4):** `InboxEntry.itemId` and `accountId`
  become nullable (a breaking change, the UI's to follow); `bankInbox`,
  `ignoredBankTransactions` and `waitingByAccount` take and give a ledger
  account; the manual bank accounts are listed, with each one's last upload
  and by whom; and on a server that only takes files none of these, nor
  `connectedBanks`, is refused `PLAID_NOT_ENABLED`: they answer empty, and a
  field says whether Plaid is on.
- **The Posted tab (unit 4):** `journal` and `journalPage` take
  `fromBank: true`, the entries with a bank feed's link or a file's, in one
  ordered page. An entry booked from a file follows the bank entry's rules:
  `bankLine`, the date kept, `excludeFromInbox`, `bankOutcome`.
- **Statement rows alike are counted (unit 5),** copy for copy, as `add`
  counts entries: in one file, and against earlier uploads of the account.
- **An upload has an id (unit 5),** and `removeStatementUpload(id)` takes its
  rows still waiting back out.
- **`possibleDuplicate` on the bank feed's rows too (unit 5),** worked out
  when the inbox is read, with what it looks like: an entry's txid or
  another row's id. A company that imports its history and then connects
  its bank is shown the same payments, not given them twice.
- **`StatementRow.amount`** has the inbox's sign, money out negative; a call
  takes at most 5,000 rows (unit 5).
- The app asks for the chart of accounts before a QuickBooks file: its
  exports name accounts without their types.
