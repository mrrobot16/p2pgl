# Log: importing transactions from files

Status: in progress.

One entry per commit-sized unit, newest last, written when the unit is ready
to commit. The commit hash is filled in once the maintainer has committed.

## 2026-12-16 — Unit 1: new entries in a batch

- **What changed:** `changeTransactions` takes `add`, a new entry. A batch
  lists what it entered as `ADDED`, and its undo deletes them. An entry the
  books already have is passed over, copy for copy, and said
  (`passedOver`): the same date, payee, narration and lines, whatever its
  notes, by what it ever was (`hash::own_digest`,
  `ReadModel::entries_alike`). It is the rule every import will use. Files: `crates/ledger/src/hash.rs`, `corrections.rs`,
  `read_model.rs`, `service/correcting.rs`;
  `crates/gl-node/src/graphql/batches.rs`, `corrections.rs`, `mutation.rs`;
  README, CHANGELOG, the schema.
- **Gate:** `scripts/gate.sh` — 2015 passed, 0 failed, 0 ignored, and the upgrade
  rehearsal from 0.10.0. After it one test's inputs changed (below); that
  test and its crate's clippy pass.
- **Revert checks:** `scripts/revert_specs/void_restore_batches.json` —
  VR-R93 to VR-R106, 14 in all, each bites; so do the 14 of 016's
  whose code moved, and WU-R298. One of those, VR-R69, caught nothing at
  first: the retry's count rule stopped the same case, so its test now
  sends every change of one batch and one of another.
- **Review:** two gaps against the maintainer's rule, both fixed. An
  imported entry categorised or edited since was entered again by the same
  file: an entry now counts by what it ever was, and by the transaction
  alone, not its notes. Two rows alike in one file became one entry: they
  are now counted, copy for copy, and the second says which it is (`copy`).
  Also from it: what is passed over is said (`passedOver`); a new entry
  beside a change of the same transaction is refused; and the retry rule
  names a batch only for entries that batch entered.
- **Departures from the plan:** a thirteenth node key, `copy`, and
  `BatchOutcome.passedOver` (`plan.md`, *Unit 1, as built*). The 2,000 of an
  approval comes with unit 2.
- **Also in this commit:** the intent and plan of 017, and the hash of 011's
  unit 27.
- **Commit:** a63181a (on bdd1012)
