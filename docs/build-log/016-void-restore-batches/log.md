# Log: voiding, restoring, and batches with one undo

Status: in progress.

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
