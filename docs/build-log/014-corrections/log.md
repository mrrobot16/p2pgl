# Log: editing and deleting entries

Status: in progress.

One entry per commit-sized unit, newest last, written when the unit is ready
to commit. The commit hash is filled in once the maintainer has committed.

## 2026-12-08 — Unit 1: current versions

- **What changed:** the books are each entry's current version. The journal,
  the registers, every report, `verify`'s assertions and the clean download
  leave out old versions and reversals. Nothing writes a correction yet.
  - `crates/ledger/src/corrections.rs` (new): the six keys, the exact
    reversal, and which version is current.
  - `read_model.rs`: each record marked counted or not; an amount can be taken
    back out of a balance, its spelling as if it had never been there.
  - The keys are refused from a client and on a typed line, live and at boot.
- **Two reviews.** The first found that the winner went by the envelope's
  Lamport time, which no txid covers, so two servers could disagree for good;
  and that each record redid its whole entry under the write lock. Now
  `edit-order` is in the signed content, and a record costs what it names.
  The second found no bug in the rewrite. It corrected the README: after a
  conflict the node's own `.bean` stays off for that entry.
- **Measured** (debug build): 1,000 edits on 120,000 entries in 0.17 s, against
  5 s to build the books; an entry edited 20,000 times taken in in 3.3 s.
- **Left as it is:** a hostile peer's full 64 MiB ledger that keeps swapping a
  1,000-line version in and out could add 5 to 10 s to a boot, by estimate.
- **Gate:** `scripts/gate.sh` — 1,914 passed, 0 failed, 0 ignored.
- **Revert checks:** `scripts/revert_specs/corrections.json` — 32 of 32 bite
  (CO-R1 to R32); WU-R60 and U-R62, beside them, still do.
- **Departures from the plan:** `edit-order`; at most 64 versions settled by
  one change, replacements only. `plan.md` has both, and what the UI session
  asked for on 2026-12-08.
- **Commit:** f2d9bfd (on 5029440), made before the gate; this log, the last
  tests and the comments follow in the next one.
