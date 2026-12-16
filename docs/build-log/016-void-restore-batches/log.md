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
- **Commit:**
