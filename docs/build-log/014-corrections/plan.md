# Plan: editing and deleting entries (from intent.md, 2026-12-08)

## What is written

Every change adds ordinary Beancount transactions, signed and synced like any
other. The node's own keys on them are part of the signed content, and a
client or a typed line may not set them, as `entered-by` today.

- **The replacement** (an edit only): the corrected entry, with
  `replaces-txid`, the version it was made from, and `edit-order`, its
  server's Lamport time. The envelope's own isn't covered by the txid, so two
  servers could hold two.
- **The reversal:** every line of the old version negated, on the old
  version's date, with no tags or links. `reverses-txid` names the old
  version, `replaced-by-txid` the replacement (none for a delete), and
  `corrected-at` the time in UTC. A delete's has an `edit-order` too (step 3):
  of an entry's deletes, the highest is the one that deleted it.

The replacement is written first and the reversal after it, in one commit, and
the reversal descends from the replacement. So a peer never takes the reversal
without it, and **the reversal is what makes the change count**: a replacement
alone is not shown or added up until its reversal arrives.

A reversal that isn't exactly the old version negated, or names one the node
doesn't hold, changes nothing and counts as an ordinary entry.

## Which version is current

An entry is its first version and everything that replaced it. Its **entry
id** is the first version's txid. A version no change has reversed is *live*.
Normally one is, or none (deleted). Two servers that changed one version
before syncing leave two edits live: the highest by `edit-order`, then txid, is
current. An edit against a delete leaves only the edit live, so it wins.

The next change to such an entry lists the other live versions it saw
(`settles-txids`, at most 64, replacements only), and they stop being live.
Otherwise deleting the current one would bring the other back. Nothing
reverses the one that lost, so the node's own `.bean` stays off for that entry.

This depends only on the set of records held, so every server agrees whatever
order they arrive in. **The books are the current versions.** Reports,
balances, `verify`'s assertions, the lists and the clean download use only
those. So does the rule that an account can't close before its last posting
(changed in step 2, for the UI session): the old version and its reversal may
then follow the `close` in the node's own file, where `bean-check` reports
them. The download has neither.

## The API (a company's endpoint)

```graphql
type Mutation {
  # A write key. `input` is the whole entry as it should be, not a patch.
  editTransaction(txid: TxId!, input: TransactionInput!): AppendedTransaction!
  # A write key. At most 100, each deleted or refused on its own.
  deleteTransactions(items: [DeleteInput!]!): [TransactionDeletion!]!
}
input DeleteInput {
  txid: TxId!
  # A bank transaction: true leaves it out of the inbox, under Excluded.
  excludeFromInbox: Boolean! = false
}
type TransactionDeletion {
  txid: TxId!
  ok: Boolean!
  code: String
  message: String
  currentTxid: TxId        # with NOT_CURRENT
}

type Query {
  # By the txid of any of its versions, so an old link finds the entry.
  entryHistory(txid: TxId!): EntryHistory
  # The latest deleted first.
  deletedEntries(limit: Int! = 100, offset: Int! = 0): DeletedEntriesPage!
  # journal and journalPage gain: includeCorrected: Boolean! = false
}
type EntryHistory {
  entryId: TxId!
  currentTxid: TxId        # null: deleted
  versionCount: Int!
  versions: [Transaction!]!  # the latest 100, oldest first
  changes: [EntryChange!]!   # the latest 100, oldest first
}
type EntryChange {
  kind: ChangeKind!        # EDITED or DELETED
  from: TxId!
  to: TxId                 # null: a delete
  by: String
  byName: String
  at: String!              # UTC
  applied: Boolean!        # false: another server's change won
}
type DeletedEntriesPage { total: Int!, entries: [DeletedEntry!]! }
type DeletedEntry {
  transaction: Transaction!  # as it was when it was deleted
  change: EntryChange!       # the delete
}

extend type Transaction {
  entryId: TxId!           # the same for life
  current: Boolean!        # false: an old version, a deleted one, a reversal
}
```

- **`register`'s row id** becomes `<ui-id or entryId>:<line>`: the same as
  today for an entry never edited, and kept through edits.
- **`transaction(txid)`** still answers exactly that version.
- **`includeCorrected`** lists every record: old versions and reversals too.
  `register` has no such argument, since its balance would not be the books'.
- **`transactionAppended`** sends every record as it arrives, reversals too:
  a sign to refetch, not a row to add.
- **What a client can't send is kept:** an entry's keys other than `ui-`, and
  those of a line whose account and amount stay the same.
- **A retried edit** (the same `txid` and content) answers
  `alreadyExisted: true` and writes nothing, while it is the entry's last
  change; after another it is `NOT_CURRENT`.
- **Entering a deleted entry again:** `appendTransaction` with the very same
  content, `ui-id` included, is refused (`ENTRY_DELETED`): it is a late retry.
  Posting a bank transaction again is a new version (below). With an old
  version's content it is `NOT_CURRENT`.

| Code | When |
|---|---|
| `NO_SUCH_TRANSACTION` | no such txid |
| `NOT_CURRENT` | edited or deleted since; `currentTxid` says the current version (null: deleted) |
| `NOT_EDITABLE` | the txid is a reversal; until step 4, an entry with a `plaid-` link |
| `BREAKS_BALANCE_ASSERTION` | an assertion that passes now would fail; the message names the account and date |
| `BANK_LINE_CHANGED` | a bank transaction's date, bank line or `plaid-` link would change |
| `BANK_NOT_CONNECTED` | a bank transaction can't go back to the inbox: pass `excludeFromInbox`, or connect the bank |
| `TOTAL_PRICE` | a line with a total price (`@@`) comes back with another amount or price |
| `ENTRY_DELETED` | `appendTransaction` with a deleted entry's very content |

and every refusal `appendTransaction` has. `editTransaction` puts the code in
`extensions.code` and `currentTxid` beside it.

## Bank transactions

- **An edit** keeps the `plaid-` link, so it stays posted.
- **A delete** puts it back in the inbox. The inbox is on one server, and the
  delete may be made on another, so the bank server works it out from the
  books: a `plaid-` link whose entry is deleted and not excluded goes back to
  waiting. Its details come from the entry's first version and the account's
  mapping, so entries posted before 0.10.0 work too.
- **Excluded** is written in the reversal, so every server knows, and
  a later fetch doesn't bring it back.
- **Plaid changed it after it was posted:** from 0.10.0 the bank server keeps
  what Plaid sends for a posted transaction, and puts back that version. One
  Plaid removed doesn't go back.
- **`BANK_NOT_CONNECTED`** can only be judged on the bank server. Deleted on
  another, with its bank gone, it returns once the account is mapped again.

### Unit 4a, as built (2026-12-09)

Step 4 is two units. **4a:** the bank line kept, back to the inbox, excluded,
and posting again. Posting again moved here from 4b: a deleted bank
transaction booked again has the deleted entry's very content, so it would be
refused `ENTRY_DELETED`. **4b:** Plaid's later changes to a posted
transaction, and `REMOVED_BY_BANK`.

- **The bank line** is the entry's first line. An edit keeps it first, with
  its account and amount, and keeps the date and the `plaid-` links;
  otherwise `BANK_LINE_CHANGED`. An edit may not put a `plaid-` link on
  another entry either. `Posting.bankLine` marks the first line of an entry
  with a `plaid-` link, from the books alone.
- **What goes back** is read from the version deleted. Its date, bank line
  and link are the first version's. Its payee and narration (the
  description) are as the bookkeeper last left them. Its bank account is the
  one mapped to the bank line's ledger account. Where several are mapped to
  one, the first by bank id, then account id.
- **Which server answers what:** the server with banks refuses a delete whose
  bank account no bank maps (`BANK_NOT_CONNECTED`), unless excluded. A server
  with none deletes it, and answers `WAITING_FOR_BANK_SERVER`. An excluded
  one answers `EXCLUDED` anywhere: the reversal says so
  (`excluded-from-inbox`).
- **When:** before the inbox is read (`bankInbox`,
  `ignoredBankTransactions`), booked from, ignored or restored, and right
  after a delete made on the bank server. Not before a fetch or a sync: they
  skip every link the books hold, deleted entries' too.
- **Once per delete:** the bank server keeps the reversals it has handled in
  `bank-inbox.json` (`returned`), every delete of the version at once, so two
  servers' deletes of one version put it back once. One Plaid removes after
  that doesn't come back. A delete whose entry is in the books again, or that
  lost to another change, is handled with nothing to put back. A delete whose
  account isn't mapped, or that finds the inbox full, waits. A reconcile looks
  at the deletes not handled yet; with none, it reads no history.
- **Another entry with the same link:** not looked for. Booking refuses it
  (`ALREADY_BOOKED`) and drops it from the inbox, as for any transaction the
  books hold. 0.9.0 reads the file and drops `returned` when it writes it. So after
  going back to 0.9.0 and up again, a transaction Plaid removed since a delete
  comes back once. Unit 5's *To 0.10.0* says so.
- **Posting again** writes a version with `replaces-txid` (the version
  deleted), `follows-txid` (the delete), `edit-order` and `corrected-at`.
  The delete is its only parent. It is live once that delete takes effect,
  and is a delete of what it was made from. `entryHistory` shows a
  `POSTED_AGAIN` change, and a delete that a version posted again follows is
  `applied`. A `Change` names the record that made it (`record`, which was
  `reversal`). What is posted is the inbox's transaction then, so a date or
  amount Plaid changed before it was booked again is the new version's: the
  bank line rule binds edits, not posting again.
- **`ENTRY_REFUSALS`** has `NOT_CURRENT` and `ENTRY_DELETED`. A sync still
  skips a deleted entry's link: its transaction goes back through the inbox.

### Unit 4b, as built (2026-12-09)

What the bank does to a transaction after it is booked. QuickBooks Online
keeps a booked transaction as it is when the bank changes it later, and a
person decides: undo the match and match it again, or delete it. The
maintainer chose that, for each case:

- **The bank changes the date or amount: delete, book again.** The bank
  server keeps the bank's latest version. Deleting the entry puts that version
  in the inbox, and booking it again continues the entry (`POSTED_AGAIN`).
  Nothing changes the books by itself.
- **The bank withdraws it: as QBO, but flagged.** The entry stays until a
  person deletes it. That delete answers `REMOVED_BY_BANK`, and nothing goes
  back to the inbox.
- **How the UI learns: a field on the entry.** `Transaction.bankChange`:
  `CHANGED` with the bank's `date` and `amount`, or `REMOVED`, and `heardAt`.
  It comes from the server with the banks; null elsewhere.

As built:

- **Noted** in `bank-inbox.json` (`bankChanges`, by Plaid id; written only
  when not empty) at every page of a fetch and of a sync, before Plaid's
  changes are taken for what waits. A transaction sent whose date or amount
  isn't the books' is kept as the bank has it; one removed, as withdrawn. One
  sent as the books have it clears what was noted. Not one the inbox holds,
  nor one the books don't hold. The books' date and amount are the counted
  record's (`held_imports` takes it before others); a deleted entry's are
  its version deleted, so a change heard after a delete elsewhere is noted
  against what goes back. One booked from the inbox while the fetch or sync
  ran is as booked: the inbox remembers each booking's date and amount. One
  heard again as noted keeps when it was first heard (`heardAt`), and a
  resend as the books have it clears it even with no currency.
- **Shown** from a copy the inbox publishes when it writes a change, so a
  journal page reads it without waiting for the inbox. Only on the entry's
  current version, found by its `plaid-` link: an edit keeps it.
- **A delete:** withdrawn, `REMOVED_BY_BANK`, and never `BANK_NOT_CONNECTED`
  (nothing goes back). The reconcile settles the delete, puts nothing back,
  and forgets the record. Changed, the reconcile puts back the bank's version
  (date, amount, currency, payee, description, category) under the bank as it
  is mapped now, then forgets the record. A withdrawn one's delete is settled
  even with no bank account mapped. One the inbox holds already is Plaid's to update, and
  its record is forgotten too.
- **Not done:** the fetch's *needs review* notes about booked transactions
  stay as they were. A record of a transaction whose entry is gone some other
  way stays until the bank sends it again; the file grows only with what the
  bank changes of what the books hold. 0.9.0 drops `bankChanges` when it
  writes the inbox. A change is noted again the next time the bank sends it,
  but a withdrawal is gone: the bank sends it once, so a delete after puts the
  transaction back in the inbox as booked. Unit 5's *To 0.10.0* says so.
- **Bank changes read for a delete** are read when the delete is written; a
  withdrawal heard a moment later is not seen by it.

### Unit 4c, as built (2026-12-11)

The UI session read 0.10.0 on main against its editing screens and asked for
four things before the tag, and the schema's text was found stale; the
maintainer took all of them:

- **The schema's text:** `editTransaction` said an entry from the bank feed
  can't be edited. It now says what the README says: kept bank line, else
  `BANK_LINE_CHANGED`; only a reversal is `NOT_EDITABLE`.
- **`RegisterRow.bankChange`,** as on `Transaction`, from the same published
  copy, so a register page stays one request.
- **The entries the bank changed:** `journal` and
  `journalPage(bankChanged: true)` keep the entries in the books carrying a
  link the bank changed or withdrew, whatever `includeCorrected`; and
  `bankInbox { bankChanged }` counts them, the same filter, only when asked
  for. The ledger's journal filter has `any_link` for it.
- **`Posting.totalPrice`,** so the form knows a `@@` line before Save. The
  README's `TOTAL_PRICE` row now gives every case: such a line changed or
  repeated, and a priced line changed or added while one is taken out.
- **`BREAKS_BALANCE_ASSERTION`'s account and date as fields:**
  `assertionAccount` and `assertionDate`, in an edit's error extensions and on
  `TransactionDeletion`. The message stays.

## Unit 5, as built (2026-12-12)

- **Three real servers** (`shipped_binary.rs`,
  `servers_settle_corrections_alike`, in every gate): one company on A, B
  and C. An entry is edited on A with B and C stopped, then on B with A
  stopped. Once all three are up, each shows the same books: one current
  version of three, the same balance, `verify` ok. A delete on C reaches
  every server, and B gives the same books after a restart. The join the
  replication test made is shared with it.
- **Measured** (`scripts/measure_ledgers.sh --edits N`, on `--entries`):
  three timed reads (a journal page, a register, a year's income
  statement) whenever entries are typed. `--edits` then makes N
  corrections, an edit and a delete in turn, and restarts. On one ledger of
  120,000 entries, 10 cores: boot 7.4–7.6 s (0.9.0: 7.4–7.8 s), about
  1.1 GiB booted on both, the reads 0.2 s or less on both, 1,000
  corrections in 33.4 s, and a restart in 4.7 s. The tool had stopped
  working: a config with `trustedProxies` now needs `allowedHosts`. It
  sets the operator key's limit to the most, 6,000 a minute.
- **The upgrade rehearsal** edits and deletes after the upgrade. Then 0.9.0,
  started on those files without the backup, keeps the balance and shows
  five entries for two.
- **The release:** 0.10.0 in `Cargo.toml` and the installer, the CHANGELOG's
  heading, and `docs/OPERATIONS.md` *To 0.10.0*.

## What the UI session asked for (2026-12-08)
- **Costs and prices (step 2):** the API can't tell `@` from `@@`, and has no
  cost date. A line sent back with the account, amount, cost and price the API
  gave keeps its original cost and price whole, on another account too. An
  `@@` line changed otherwise is refused (`TOTAL_PRICE`).
- **An edit that changes nothing (step 2)** writes nothing and answers the
  same txid, `alreadyExisted: true`.
- **Closing an account (step 2):** only current entries should count, or one
  typed 2062 by mistake and corrected blocks the close for good. Done: the
  lifecycle rules allow it.
- **Place within a day (step 3):** an edited entry keeps its first version's
  place in the journal and registers.
- **`entryHistory` with a reversal's txid (step 3)** answers its entry.
- **Posted again on one server, edited on another (step 4):** both would be
  current with one `plaid-` link, counted twice. So posting a deleted bank
  transaction again continues the same entry: a version that names the delete
  it follows. One version is current, the later by `edit-order`, as of two
  edits. Tested across servers.
- **For step 4:** once the bank sync looks at current entries only, an append
  can answer it `NOT_CURRENT` or `ENTRY_DELETED`. `ENTRY_REFUSALS` in
  `graphql/plaid.rs` has neither, so either would stop the whole sync.
- **`TransactionDeletion.bankOutcome` (step 4):** `IN_INBOX`, `EXCLUDED`,
  `REMOVED_BY_BANK` or `WAITING_FOR_BANK_SERVER`; null for other entries.
- **`Posting.bankLine` (step 4),** by the rule `BANK_LINE_CHANGED` uses. It
  must work from the books alone: only the bank's server has the mapping.
- **Excluded with the delete (step 4):** it shows under Excluded, and
  `restoreBankTransactions` brings it back.

## Order of work
1. **The fold** (`ledger`): which records are corrections, which version is
   current, and the read model, `verify` and the clean download on current
   versions. Removing an old version must not rescan the books.
2. **The writes:** `editTransaction`, `deleteTransactions`, the refusals; both
   records in one commit.
3. **The history:** `entryId`, `entryHistory`, `deletedEntries`,
   `includeCorrected`.
4. **The bank feed:** 4a the bank line kept, back to the inbox, excluded,
   posting again; 4b Plaid's later changes (`bankChange`,
   `REMOVED_BY_BANK`); 4c the UI's review of 0.10.0.
5. **Several servers, and the release:** three real nodes, a conflict and a
   restart; measured on 120,000 entries; `docs/OPERATIONS.md` *To 0.10.0*
   (every server of a company upgraded before the first edit; going back to
   0.9.0 shows the reversals as entries, and drops the bank inbox's `returned`
   and `bankChanges`).

## Risks
- **Step 1 is the riskiest:** every report reads the read model, and a version
  counted twice or not at all is a wrong balance. A test compares it, after
  random changes in random order, with one built fresh, and with the plain sum
  of every record where there is no conflict.
- **An older server in the mesh** shows reversals as entries and counts a
  conflict twice. The upgrade order is the only guard.
- **A balance assertion** typed into the `.bean` can block an edit. Only the
  operator can change it, by hand.

## Alternatives rejected
- **One entry that moves the difference:** can't fix a date or a payee.
- **Marking an entry deleted with no reversal** (2026-11-24): plain Beancount
  would still add it up.
- **Reversal and replacement in one transaction:** one date, so an edit of the
  date would change the wrong month.
- **Each server repairing a conflict in the file:** each would write its own
  repair, and those would need settling too.
- **Edits as patches:** two people's half-changes could mix into an entry
  neither of them saw.

## Proof
Each step's tests are the UI's calls, with revert checks for: a reversal that
isn't exact, a replacement counted alone, the winner chosen by arrival order, a
settled version coming back, an edit from an old version, a broken assertion
let through, a deleted bank transaction still `ALREADY_BOOKED`, an excluded one
fetched back. README, CHANGELOG, schema, curl and Insomnia with each step.
