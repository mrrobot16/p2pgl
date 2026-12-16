# Plan: voiding, restoring, and batches with one undo (from intent.md, 2026-12-15)

## What is written

Four keys join 014's (`corrections::NODE_KEYS`), with the same rules: signed
with the record, and refused from a client or a typed line.

- **`voided: "true"`**, on a version whose every line is at zero.
- **`restores-txid`**, on a version: the earlier version it brings back.
- **`batch`**, on every record a batch writes: 32 random hex digits, the
  node's.
- **`undoes-batch`**, on every record of a batch that undoes another.

**A void** is an edit: the reversal of the current version, and a
replacement with the same date, flag, payee, narration, tags, links and
keys. Each line keeps its account and currency, with the amount zero and no
cost or price. Only a version with the key *and* every amount zero is
voided.

**A restore** has two forms:

- *Of a deleted entry:* what 014's unit 4a writes to post a bank transaction
  again, for any entry: a version made from the one deleted
  (`replaces-txid`), which follows the delete (`follows-txid`, its only
  parent). Its content is the deleted version's, whole.
- *Of a voided entry:* an edit, whose replacement has the content of the
  version the void replaced, costs and prices included.

Both carry `restores-txid`, and who restored it and when (`entered-by`,
`entered-at`). The fold needs no new rule: 0.10.0 already counts a version
that follows a delete, whatever the entry.

**A batch** is the records that carry its id, written in one commit. No
record of its own describes it: who, when and what it changed come from its
records.

## The API (a company's endpoint)

To go to the UI session for comment before each unit; the names may change.

```graphql
type Mutation {
  # Write keys. At most 100, each done or refused on its own, as
  # deleteTransactions. Each answer has the txid sent, ok, code, message,
  # currentTxid (the entry's version now) and alreadyExisted (a retry).
  voidTransactions(txids: [TxId!]!): [TransactionChangeResult!]!
  # A deleted entry, by the txid of any of its versions; or a voided one.
  restoreTransactions(txids: [TxId!]!): [TransactionChangeResult!]!
  # At most 100 changes, an entry once, all or none.
  changeTransactions(changes: [TransactionChange!]!): BatchOutcome!
  undoBatch(batchId: ID!): BatchOutcome!
}
input TransactionChange @oneOf {
  edit: EditInput          # { txid, input }, as editTransaction
  void: TxId
  delete: DeleteInput
  restore: TxId
}
type BatchOutcome {
  batch: TransactionBatch       # null: nothing was changed
  refused: [RefusedChange!]!    # each with its place, code and message
  alreadyExisted: Boolean!      # a retry: this batch was made before
}
type Query {
  transactionBatches(limit: Int! = 50, offset: Int! = 0): TransactionBatchPage!
  transactionBatch(id: ID!): TransactionBatch
}
type TransactionBatch {
  id: ID!
  by: String, byName: String, at: String!
  undoes: ID                    # the batch this one undoes
  changes: [BatchChange!]!      # entryId, kind, from, to, canUndo
  canUndo: Int!                 # how many are still as the batch left them
}
extend type Transaction { voided: Boolean! }   # RegisterRow too
extend enum ChangeKind { VOIDED RESTORED }
extend type EntryChange { batchId: ID, restores: TxId }
```

- **A batch of one is fine,** so any single change the UI wants an *Undo*
  for can go through `changeTransactions`.
- **New refusals:** `VOIDED` (an edit or a void of a voided entry), `NOT_VOIDABLE` (an entry from the bank feed),
  `NOT_DELETED` (a restore of an entry that is neither deleted nor voided),
  `NO_SUCH_BATCH`. And 014's: `NOT_CURRENT`, `BREAKS_BALANCE_ASSERTION`, …
- **Retries write nothing:** a void of an entry voided from that version, a
  restore of an entry restored from that delete, and a batch whose changes
  were all made so by one batch, answer what was written the first time.
- **Balance assertions:** a batch is checked on what it adds up to, not
  change by change, so moving an amount from one entry to another passes.
- **An undo** takes each entry the batch changed that is still as the batch
  left it, and puts it back: an edit or a void by an edit to the version
  before, a delete by a restore, a restore by a delete (or a void).
  One changed since is listed in `refused` (`NOT_CURRENT`) and left.
- **A voided entry** counts as a posting on its accounts for closing them,
  as any entry a register shows.

## Bank transactions

- **Void:** refused (`NOT_VOIDABLE`).
- **Restore** of a deleted one: its bank transaction leaves the bank inbox,
  waiting or excluded, on the bank's server. Like the way back in 4a, it is
  done lazily and once: before the inbox is read or changed, and right after
  a restore made there (`bank-inbox.json`'s `returned` notes the restore).
  One booked again from the inbox meanwhile is no longer deleted, so the
  restore is `NOT_DELETED`.
- One the bank withdrew, deleted and then restored, is in the books again
  with no mark: what the bank did was forgotten with the delete. Nor is a
  change the bank made while it waited in the inbox marked on the restored
  entry, until the bank sends it again.

### Unit 1, as built (2026-12-15)

- **`EntryChange.restores` is left out:** a restore of a deleted entry
  brings back the version in `from`. It comes with unit 2, where the two
  differ.
- **A retry** is the restore sent again with the txid of the version it
  restored. With another version's txid it is `NOT_DELETED`.
- **The fold is untouched.** 014's test of an entry posted again covers any
  entry, from the bank feed or not; the history reads `restores-txid` only
  to name the change.
- **`ledger`:** `restore_transactions_staged`, beside `post_again_staged`;
  both ask one helper where the entry stands (in the books, or deleted and
  by which delete).
- **The bank inbox** notes a restore it has handled in `returned`, beside
  the deletes. Restores and deletes are read from the books together, and
  the restores are handled first: so a delete made after a restore puts the
  transaction where that delete says, waiting or ignored, even when the
  bank's server hears of both at once (the review's finding).
- **A retry must name the version restored,** the one `deletedEntries`
  gives. The entry's id is not enough for an entry edited before it was
  deleted: that answers `NOT_DELETED`, with the version now beside it.

## Order of work
1. **Restore** (`ledger`, then the API): `restores-txid`, both forms as far
   as a delete goes, `restoreTransactions`, `RESTORED` in the history, the
   bank inbox. First, a test that 0.10.0's fold counts a restored entry.
2. **Void:** `voided`, `voidTransactions`, `Transaction.voided` and the
   register's, `VOIDED`, the restore of a voided entry, the two refusals.
   First, a test that an entry at zero passes validation and survives the
   file and a restart.
3. **Batches:** `batch`, `changeTransactions`, the two queries,
   `EntryChange.batchId`. Every record is worked out and checked before any
   is staged.
4. **Undo, and several servers:** `undoBatch`, `undoes-batch`, `canUndo`;
   three real servers; the upgrade rehearsal; `docs/OPERATIONS.md` *To
   0.11.0*.

Each unit: README, CHANGELOG (under 0.11.0, still open), schema, curl,
Insomnia, and the message for the UI session.

## Risks
- **Unit 3 is the riskiest.** Today a change checks everything before it
  stages its one or two records. A batch stages up to 200, and a failure
  half-way must leave nothing in memory. All of them are built and checked
  first; a test fails the staging at each place and compares the books
  after with the books before.
- **Other servers see a batch arrive record by record,** for a moment. Each
  change is whole (014), but the batch is not. Said in the README.
- **An older server in the mesh** (see the intent's constraints). The
  upgrade order is the only guard, as for 014.
- **The fold** is touched only by reading two more keys for the history. The
  random-order test of 014 gains voids and restores.
- **Anyone with a write key on another server could write a record with a
  batch's id.** Nothing trusts the id: an undo judges each entry by its own
  history.

## Alternatives rejected
- **Void as a delete with a mark:** the entry would leave the books, and
  every list and register would have to fetch it back from the history.
- **A record that describes the batch:** one more kind to validate, sync
  and refuse by hand, for what its records already say.
- **A batch that counts on other servers only once whole:** the fold would
  wait for a closing record, and one that never came would hide good
  changes.
- **The UI remembering what to undo:** lost on a reload, and no use to the
  next person.
- **Undo as all or nothing:** one entry touched since would leave the other
  ninety-nine to be put back by hand.

## Proof
Each unit's tests are the UI's calls, on one server and across a restart,
with revert checks for: a restored entry counted twice or not at all; a
restore of an entry that isn't deleted; a version with `voided` and an
amount shown as voided; a voided entry edited; a bank transaction voided; a
restored bank transaction still in the inbox; a batch with one refusal that
writes the rest; assertions checked change by change; an undo that
overwrites an entry changed since; a retried batch written twice. Unit 4
adds three servers and the upgrade from 0.10.0.

## What the UI session said (2026-12-15)

**The old register's *Batch*** edited or deleted the ticked rows, all or
nothing: one date (or only the year), a reference number (one, or counting
up), a payee, the other side's account, the memo (replaced, or added before
or after), and the cleared mark. Never amounts, and no void or restore. So
edits and deletes cover it, but for the cleared mark, which waits with
cleared marks. Its undo put the whole file back. The UI ticks a page, 100
rows, so the limit fits.

Agreed as drafted: all or nothing, 100, an undo that leaves what changed
since, no record for the batch, `voided`, `VOIDED` and `RESTORED`, no void
for an entry from the bank feed. Taken, each in the unit named:

- **`NOT_RESTORABLE` for `NOT_DELETED` (unit 2):** it also answers an entry
  that is neither deleted nor voided. Unit 1's name is not in a release.
- **The schema says both cases of a restore (unit 2):** any version's txid
  restores; a retry is recognised by the txid of the version restored.
- **A voided entry adds no row to a report (unit 2):** an account, payee or
  group whose only lines in the period are voided is absent from the trial
  balance, the statements and `groupedIncomeStatement`, as with no lines.
- **`transactions(txids)` (unit 3):** at most 100 entries in one read, for
  the whole entries a batch of edits sends, and to show a batch's changes.
- **A change that changes nothing is skipped (unit 3),** not refused, and
  not among the batch's changes. All skipped: `batch` null, `refused` empty.
- **Every refusal at once (unit 3),** each with its place, txid, code,
  message, `currentTxid`, `assertionAccount`, `assertionDate`, and with
  `ACCOUNT_NOT_OPEN` the account and when it opened. A balance assertion
  broken by what the batch adds up to has no place (null).
- **`TransactionBatch` (units 3 and 4):** `changeCount`, so a list fetches no
  changes; `undoable: Int!` for the batch, `canUndo` staying the change's;
  `undoneBy`; and a page with its total.
- **The undo of a void is a restore (unit 4),** so the history says
  `RESTORED` whoever asked. The undo of an edit stays an edit.
- **`undoBatch` again (unit 4):** the same undo retried answers
  `alreadyExisted`; with nothing left to undo, `batch` null and each entry in
  `refused`.
- **`EntryChange.undoesBatch` (unit 4),** beside `batchId`.
- **The undo of a restore of a bank transaction (unit 4)** is a delete that
  says what the delete before the restore said: excluded, it goes back among
  the ignored.

### Unit 2, as built (2026-12-16)

- **A void** is `voidTransactions`' edit: `replace`, which `editTransaction`
  now shares, writes the version at zero and the reversal. A line typed
  without its amount has it by the time it is held, so it is at zero in
  the currency it came to (tested; no code of its own).
- **Voided means the key and every amount at zero.** So an edit made on
  0.10.0, which copies the key beside new amounts, isn't a void here.
- **Left out of every sum, not of the lists.** The read model marks a voided
  version when it indexes it. The balances, the reports' sums and the
  balances at dates skip it; the journal, the registers and the rule for
  closing an account don't. An account with only voided lines answers
  `account(name)` null, as one with none.
- **The restore of a voided entry** is an edit back to the last version that
  wasn't voided, so a voided entry deleted and restored (voided still) gets
  its amounts back at the second restore. `restores-txid` names that
  version, and `EntryChange.restores` gives it.
- **Retries:** a void names the version it voided; a restore the version it
  was made from. One rule now covers both restores: the current version has
  `restores-txid` and was made from the txid sent.
- **`TransactionChangeResult.currentTxid`** comes with `NOT_CURRENT` too.
- **A withdrawal is kept through the delete** (asked by the UI, decided
  2026-12-15): `bank-inbox.json` keeps it in `bankChanges` until the bank
  sends the transaction again. `deletedEntries`' transaction says `REMOVED`,
  and only that: a change of date or amount goes back to the inbox with the
  delete. A restored entry is marked by the same record.
- **The clean download** has a voided entry at zero, without the key, as it
  drops every key of a correction.
- **Not done:** the random-order test has no generated voids. A fixed test
  takes a void's records in four orders, restored and deleted, through every
  reader (`a_voided_entry_is_listed_and_not_summed_in_any_order`).

### Unit 3, as built (2026-12-16)

- **One way to write a change.** `edit`, `void`, `delete` and `restore` each
  work their change out (its records, and what it adds to the balances) and
  hand it to one `write`. On its own a change is checked and staged there;
  in a batch it is only kept. So a batch runs the very code a single change
  runs, and stages nothing until every change is worked out.
- **Then, together:** the balance assertions on what the batch adds up to,
  the room left, and the clock, in that order; a refusal here has no place.
  Only then are the records staged, in the order sent.
- **If staging fails part-way,** which no refusal can cause, everything
  staged and not yet committed is taken back (`discard_staged_writes`, as
  after a failed commit) and the call fails. A test fails the staging at the
  second change and compares the books, in memory and after a restart.
- **A change the API refuses before the books are asked** (a delete that
  couldn't go back to the bank inbox, an entry not well formed) keeps its
  place: the other changes are still judged, with nothing staged whatever
  the answer (`refusals_of_a_batch`), so every refusal is said at once.
- **Passed over:** an edit to what the entry is; a change made already from
  the txid sent; and a delete of an entry deleted already as the version
  sent, whoever deleted it (on its own that is `NOT_CURRENT`). With nothing
  left to write, the call is a retry when every change made already was
  made by one batch and they are all that batch made: that batch is
  answered again. Entries sent as they are don't count either way.
- **Refusals are said in two steps** (a departure from "every refusal at
  once"): each change's own first, and only with none of those the ones with
  no place. What a batch comes to can't be judged while a change of it is
  refused: the sum would be of the wrong changes.
- **A batch's changes** are read from the histories of the entries its
  records belong to, each change that names the batch, in the journal's
  order, which every server shares. Who made it is the first record's.
- **`TransactionBatch`** has `id`, `by`, `byName`, `at`, `changeCount` and
  `changes` (`entryId`, `kind`, `from`, `to`, `applied`). `undoable`, `canUndo`,
  `undoes` and `undoneBy` come with the undo, in unit 4.
- **A delete in a batch** follows the bank as one on its own:
  `BANK_NOT_CONNECTED` in its place, and the bank inbox told at once. It has
  no `bankOutcome`; `deleteTransactions` gives that.
- **`transactions(txids)`** answers null in the place of a txid not held.
- **Not tested:** the clock's ceiling for a whole batch (`stamp_in` for all
  its records: the ceiling can't be reached in a test), the caps of 100 on
  a batch's listed changes and on a page of batches, and the banks asked
  only for a batch with a delete.

### Unit 4, as built (2026-12-16)

- **An undo is a batch** made by the unit 3 code, from changes the node works
  out: for each change of the batch undone whose entry is still as it left
  it, what puts it back. An edit, and a restore of a voided entry, go back
  by an edit to the version before (`Revert`, a change only an undo makes);
  a void by a restore, so the history says `RESTORED`; a delete by a
  restore; a restore of a deleted entry by a delete that copies
  `excluded-from-inbox` from the delete it followed.
- **Still as the batch left it:** the version the change made is the entry's
  current one; for a delete, the entry is deleted by that very delete. A
  change that lost to another server's is never undone.
- **Changed since** is not a refusal: those entries are left, and the rest
  is undone. A refusal among the rest (a balance assertion, an account
  closed, a bank account not mapped) stops the whole undo, as in any batch.
- **`undoes-batch`** is on every record of the undo, the twelfth key only the
  node writes. The read model keeps, for each batch, the batches that undo
  it; `undoneBy` is the latest by its server's time.
- **Asked again:** with nothing left as the batch left it, the latest undo of
  it that stands is answered (`alreadyExisted`), and the entries no standing
  undo put back are still listed. An undo stands until it is undone in its
  turn. After that the first batch's changes are in force again, as that
  last batch made them: the first batch has `undoneBy` null, and undoing it
  answers no batch. The last batch is the one to undo (the review's
  finding: it was answered as undone still).
- **The bank:** the node is asked about each delete the undo would make
  (`BANK_NOT_CONNECTED`), and tells the bank inbox at once.
- **Several servers:** `servers_settle_corrections_alike` makes a batch on B
  and undoes it on C; A, B and C list the same batch, undone, with the same
  books, B after a restart too. The upgrade rehearsal restores, voids by a
  batch, undoes and redoes on 0.11.0, and 0.10.0 on those files keeps the
  balance.
- **Not done:** `scripts/measure_ledgers.sh` has no batches. A page of 100
  batches reads up to 10,000 histories.
