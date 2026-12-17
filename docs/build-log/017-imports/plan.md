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
to, written as the bank inbox is (whole, on a copy, then renamed).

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
  5,600 entries or 11,000 lines of a `.bean`. So: `beginImport(name, source)`
  gives an id; `addToImport(id, part, text | entries)` adds a part, the
  parts kept in a file beside the books; `finishImport(id)` reads, checks
  and stages it. At most 50,000 entries, or 32 MiB of text. An import begun
  and not finished is dropped after a day.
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
