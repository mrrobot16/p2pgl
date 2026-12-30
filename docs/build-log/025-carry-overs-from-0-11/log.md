# Log: what 0.11.0 left open

## 2026-12-30 — Unit 1: an import's two rules and its two tests

- **What changed:**
  - An import never writes back what a person deleted: a deleted entry
    alike counts as had, one for one (`SKIPPED`, its `txid` the version
    deleted), for a new import and for the same file sent again. A
    person's own adds are judged as before.
  - Approving again after an undo restores what the undo deleted, never
    a copy; undoing that undo then lists the entries as changed since
    and changes nothing.
  - An import's own entries never count as had for its others, so two
    payments alike of one file, approved one at a time, are both written
    (found while building; the second was skipped before). Nor does an
    entry the books had for one of its places count again for another, so
    two alike into books with one write the other (found in review; this
    predated 025, which widened it to deleted entries).
  - `entered` counts the entries an approval restored too.
  - The two tests 0.11.0 left: an approval whose note was lost, and a
    statement's row put back at the inbox's limits.
  - Files: `crates/ledger/src/service/correcting.rs` (`import_staged`
    takes `ImportedEntry` and `claimed`; `Import`; `judge_new`),
    `read_model.rs` (`entries_alike`'s description), the ledger test's
    import helper; `crates/gl-node/src/graphql/imports.rs` (`states`,
    `to_restore`, `still_waiting`, `new_entry`, `approve_import`, the
    `StagedState` and `entered` descriptions), `bank_returns.rs`
    (`put_back_rows`, its test), the new `import_again_tests.rs` (seven
    tests), `docs/api/schema.graphql` (descriptions only), README
    (*Importing a Beancount file*'s approval rules), CHANGELOG (*Fixed*).
- **Bookkeeping:** 024's hash (e008111, on 0025f06) in its log and the
  index.
- **Gate:** passed (2026-12-30): fmt, clippy, anchors, names, guard;
  2,137 tests passed, 0 failed.
- **Revert checks:** new IM-R134 to IM-R141 and IM-R143 to IM-R146 (IM-R142
  dropped as VR-R101's twin), with IM-R8, IM-R102 to IM-R104, IM-R112,
  CO-R95, CO-R117, CO-R118, VR-R93, VR-R101 and VR-R102 re-anchored: each
  bites, by a failing test. After the review's fixes, the 12 they touch
  were run again (IM-R8, 136, 137, 140, 141, 143 to 146; VR-R93, 101,
  102): 12 of 12 bite. `--check-all`: 1,518 checks in 28 files, every
  anchor once.
- **Departures from the plan:** `plan.md`, unit 1's *As built*: no flag on
  `Add` (the import's own way in says it); an entry the import wrote and
  a person deleted is skipped, one an undo deleted waits (the maintainer,
  asked while building); the import's own entries don't count as had;
  the approval keeps only the chosen entries still waiting under the
  write lock (`still_waiting`); the statements' put-back moved into
  `put_back_rows`; only the undo of the approval itself makes an entry
  wait again (the chain of undos isn't followed; the README says so).
- **Review:** the reviewer subagent, on the diff (no build). Applied:
  - (High) an entry the books had for one place counted again for
    another across approvals: the set passed over became `claimed`, the
    entries every place stands for (written or had), with
    `a_file_with_two_alike_into_books_with_one_writes_the_other`
    (IM-R144).
  - The restore beside an add alike, the plan's riskiest case, had no
    test: `an_import_with_one_written_and_one_new_alike_restores_one_and_adds_one`
    now approves both in one batch after an undo (IM-R140 bites it).
  - The write lock's re-check had no test: moved into `still_waiting`,
    with `an_entry_restored_before_the_approval_writes_is_left_out`
    (IM-R145); restores counted in `entered`, IM-R146.
  - The deleted-version lookup in `judge_new` changed nothing (`states`
    reads it): dropped.
  - The README's first rule contradicted the second: rewritten, with
    the undo chain's limit said. `entered` says "or restored"; the
    schema regenerated. The parameter `txid` in a test helper renamed
    (the gate's name check).
  - Not applied: a single entry whose books hold one alike deleted and
    one live is shown `SKIPPED` by the deleted one (journal order), a
    nit; IM-R141 overlaps VR-R93 (both turn passing over off), kept for
    its own test.
