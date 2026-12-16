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
