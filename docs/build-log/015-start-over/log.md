# Log: starting a company's books over

Status: in progress.

One entry per commit-sized unit, newest last, written when the unit is ready
to commit. The commit hash is filled in once the maintainer has committed.

## 2026-12-13 — Unit 1: archives and a clean slate, without banks

- **What changed:** `startLedgerOver(name, keep: CLEAN_SLATE, confirmName)`
  and `ledgerArchives(name)` on the node endpoint.
  - `crates/gl-node/src/start_over.rs` (new): what is kept, the new books'
    settings, the archive and its marker, and writing the kept records again.
  - `ledger_admin.rs`: the mutation, the query, and the refusals.
    `restartLedger` finishes a start-over left part-way.
  - `main.rs`: boot finishes a start-over left part-way.
  - `ledger_runtime.rs`: the kept records are written before the company is
    served.
- **Found while testing:** a company that signs without replicating didn't
  start on its new books, because its node key had gone into the archive and
  only a replicating company makes one at start. The start-over now makes a
  new key, as `addLedger` does (SO-R8).
- **Review.** It found a revoke in flight that could be lost: the people
  were read before the company stopped. They are now read after.
  - Fixed: a settings copy a crash cut short could have become the
    archive's; the kept records were written after the P2P tasks were
    spawned; a linked `ledger.bean` would have been archived as a link.
  - Tests added for boot finishing a start-over, and for a rerun that
    writes nothing twice.
- **Not pinned by a test:** the people read after the stop. The revoke it
  catches is a race, and a test of it would be timing.
- **Gate:** `scripts/gate.sh` — 1,967 passed, 0 failed, 0 ignored (expected).
- **Revert checks:** `scripts/revert_specs/start_over.json` — 12 of 12 bite
  (SO-R1 to R12).
  `refuse_with_banks`, taken out of `remove` for the start-over, moved the
  anchors of PL-R10, PL-R24 and PL-R25, and L-R42's now matched the
  start-over too. All four are re-anchored and still bite.
- **Departures from the plan:** a stop part-way is always finished, never
  undone. The records are written before the company is served, and before
  any task starts. `archive.json` has no counts yet. A linked `ledger.bean`
  is refused. See `plan.md`, *Unit 1, as built*.
- **Commit:** (pending).
