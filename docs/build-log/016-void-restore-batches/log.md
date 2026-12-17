# Log: voiding, restoring, and batches with one undo

Status: done (2026-12-16, last commit 5419f52); not yet released.

One entry per commit-sized unit, newest last, written when the unit is ready
to commit. The commit hash is filled in once the maintainer has committed.

## 2026-12-15 — Unit 1: restoring a deleted entry

- **What changed:** `restoreTransactions(txids)` brings deleted entries back,
  each as it was deleted and as the same entry, in a new version that names
  the version it brings back (`restores-txid`, a new key only the node
  writes) and the delete it follows. `entryHistory` says `RESTORED`. A
  restored bank transaction leaves the bank inbox, waiting or ignored. Files:
  `crates/ledger/src/corrections.rs`, `read_model.rs`,
  `service/correcting.rs`, `service/error.rs` (`NOT_DELETED`);
  `crates/gl-node/src/graphql/corrections.rs`, `mutation.rs`,
  `bank_returns.rs`; README, CHANGELOG, `docs/OPERATIONS.md`, the schema, curl
  and Insomnia.
- **Gate:** `scripts/gate.sh` — 1999 passed, 0 failed, 0 ignored. The upgrade rehearsal from
  0.10.0 passed too.
- **Revert checks:** `scripts/revert_specs/void_restore_batches.json` —
  16 of 16 bite. Four of 014's were re-anchored, since the restore repeats a
  line each named (CO-R46, CO-R47, CO-R91, CO-R152), and run again with
  CO-R111 to CO-R113, whose code moved into a shared helper; CO-R144 too,
  after the review. 8 of 8 bite.
- **Review:** one fault, fixed: the bank's server, hearing at once of a
  restore and a later delete, left the transaction where the first delete
  had put it. Restores and deletes are now read together (VR-R15).
- **Departures from the plan:** `EntryChange.restores` waits for unit 2, and
  each result has the txid sent with `currentTxid` beside it (`plan.md`,
  *Unit 1, as built*). The plan's test that 0.10.0's fold counts a restored
  entry is 014's own (`an_entry_posted_again_continues_after_its_delete`,
  which posts a plain entry again); a real 0.10.0 binary is tried in unit 4's
  upgrade rehearsal.
- **Also in this commit:** the wording of `enteredBy` the UI asked for after
  011's unit 26 (the schema, the README, 011's plan and log).
- **Commit:** 1043e63 (on d16d8de)

## 2026-12-16 — Unit 2: voiding an entry

- **What changed:** `voidTransactions(txids)` leaves an entry in the lists and
  registers at zero (`Transaction.voided`, `RegisterRow.voided`, `VOIDED` in
  the history), and no balance or report counts it or lists a row for it.
  `restoreTransactions` brings a voided entry back as it was before the void.
  A voided entry isn't edited (`VOIDED`), and one from the bank feed isn't
  voided (`NOT_VOIDABLE`). `NOT_DELETED` is now `NOT_RESTORABLE`. The bank's
  server keeps a withdrawal through the delete, so `deletedEntries` says
  `REMOVED` and a restored entry is marked again. Files:
  `crates/ledger/src/corrections.rs`, `read_model.rs`,
  `service/correcting.rs`, `service/error.rs`;
  `crates/gl-node/src/graphql/corrections.rs`, `mutation.rs`, `types.rs`,
  `query.rs`, `register.rs`, `bank_returns.rs`; README, CHANGELOG,
  `docs/OPERATIONS.md`, the schema, curl and Insomnia.
- **Gate:** `scripts/gate.sh` — 2004 passed, 0 failed, 0 ignored. The upgrade
  rehearsal from 0.10.0 passed on the tree before the last cleanup (dead
  code removed from the void).
- **Revert checks:** `scripts/revert_specs/void_restore_batches.json` —
  43 of 43 bite. Nine of 014's were re-anchored (CO-R12, R13, R24, R25, R37,
  R44, R115, R131, R137): 15 of 15 bite, with six more of 014's whose code moved.
- **Review:** one fault, fixed: the restore of an entry voided and then
  deleted, sent again late with an older txid, brought its amounts back.
  Now only the current version un-voids (VR-R39). Also from it: a voided
  row adds nothing to its register's balance, and four untested mechanisms
  got tests. A check that didn't bite showed the void's fill of a missing
  amount was dead code: removed. Left as it is: with a withdrawal kept, the
  bank's server with no account mapped looks at the deletes on every read
  of the inbox.
- **Departures from the plan:** none of substance; what the UI asked for on
  2026-12-15 is in (`plan.md`, *What the UI session said* and *Unit 2, as
  built*). The random-order test gained no generated voids: a fixed test
  covers the orders.
- **Also in this commit:** unit 1's hash, and the UI's answers in the plan.
- **Commit:** f883210 (on 1043e63), made while the last run was going: it has the
  tree before the cleanup, which passed the gate too. The cleanup (the dead
  code, its check, and this entry's results) is in the next commit.

## 2026-12-16 — Unit 3: several changes as one batch

- **What changed:** `changeTransactions(changes)` makes up to 100 edits,
  voids, deletes and restores, all or none: every refusal is listed with its
  place, the balance assertions are checked on what the batch comes to, and
  each record written says which batch it is of (`batch`, a new key only the
  node writes). `transactionBatches`, `transactionBatch(id)`,
  `EntryChange.batchId`, and `transactions(txids)` for up to 100 entries in
  one read. Files: `crates/ledger/src/corrections.rs`, `read_model.rs`,
  `service/correcting.rs`; `crates/gl-node/src/graphql/batches.rs` (new),
  `corrections.rs`, `mutation.rs`, `query.rs`; README, CHANGELOG,
  `docs/OPERATIONS.md`, the schema, curl and Insomnia.
- **Gate:** `scripts/gate.sh` — 2008 passed, 0 failed, 0 ignored, and the upgrade
  rehearsal from 0.10.0. After it only one test's inputs changed (below);
  that test and its crate's clippy pass.
- **Revert checks:** `scripts/revert_specs/void_restore_batches.json` —
  73 of 73 bite. One didn't at first (VR-R69): the test's retry of two
  batches' changes was caught by another check too, so it was made to have
  as many changes as the first batch. Earlier checks re-anchored, since single changes now share
  one write path: CO-R42, R44, R46, R47, R103, R104, R130 and WU-R81, and
  VR-R5, R6, R7, R26, R29: 18 of 18 bite, with the others of 014 whose code moved.
- **Review:** all or nothing confirmed by reading: nothing is staged or
  changed until every change is judged. No serious fault. Changed after it:
  a retry is recognised only when its changes are all one batch made, and
  entries sent as they are no longer hide it; `BatchChange.applied`; the
  banks asked only for a batch with a delete; a refusal with no place is
  judged only with no change refused, since the sum would be of the wrong
  changes. Left as they are: a page of 100 batches reads up to 10,000
  histories for one heavy request's weight, and a server on 0.10.0 can
  change the time and person shown for a batch.
- **Departures from the plan:** `undoable` and `canUndo` wait for unit 4,
  with the undo they describe (`plan.md`, *Unit 3, as built*).
- **Commit:** 72b3779 (on 63f258f)

## 2026-12-16 — Unit 4: undoing a batch, and several servers

- **What changed:** `undoBatch(batchId)` puts back each entry a batch
  changed that is still as the batch left it, as a batch that says which it
  undoes (`undoes-batch`, a new key only the node writes); an entry changed
  since is left and listed. `TransactionBatch.undoable`, `undoes` and
  `undoneBy`, `BatchChange.canUndo`, `EntryChange.undoesBatch`. Three real
  servers list a batch and its undo alike; the upgrade rehearsal has a
  restore, a void by a batch, its undo and that undo's. Files:
  `crates/ledger/src/corrections.rs`, `read_model.rs`,
  `service/correcting.rs`, `service/error.rs`;
  `crates/gl-node/src/graphql/batches.rs`, `corrections.rs`, `mutation.rs`;
  `crates/gl-node/tests/shipped_binary.rs`; README, CHANGELOG,
  `docs/OPERATIONS.md`, the schema, curl and Insomnia.
- **Gate:** `scripts/gate.sh` — 2011 passed, 0 failed, 0 ignored, and the upgrade
  rehearsal from 0.10.0, on the tree as committed.
- **Revert checks:** `scripts/revert_specs/void_restore_batches.json` —
  91 of 91 bite (every check of the entry was run on the tree before
  the review's fixes, and the 19 of this unit again after them). One spec
  no longer compiled once reverted (VR-R46), and was fixed.
- **Review:** no fault in the books. One misleading answer, fixed: after an
  undo was itself undone, the first batch still said it was undone, and
  asking to undo it answered `alreadyExisted`. An undo now counts only while
  it stands (VR-R92). Also: what several undos put back is not listed as
  changed since; the banks are asked only for an undo that deletes; an undo
  must say which batch it undoes. Left as it is: where two servers undo one
  batch before they sync, the books converge but each undo holds part of
  what was put back (README).
- **Departures from the plan:** no measurement with batches
  (`plan.md`, *Unit 4, as built*). The 0.11.0 release itself is not part of
  this unit: the maintainer holds it.
- **Commit:** 5419f52 (on 72b3779)
