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
- **Commit:** e10f1ad (on e008111)

## 2026-12-30 — Unit 2: the match test's divergence

- **What changed:**
  - The cause, named: the test's read, not the servers. A query's fields
    are read at the same time (async-graphql 7.2.1 resolves a query's
    fields together; only a mutation's run one after another), each
    taking the books' read lock on its own. In the failed run C's
    `entryHistory` had the match made again, and its
    `journalPage(fromBank: true)` was read just before the match's two
    records came in, when the current version had no bank link: total 0,
    the balance -900 either way.
  - Why the torn read went that way: the fields start in the query's
    order, and neither resolver waits on anything before the books' lock,
    so a torn answer has its earlier field older (`journalPage` here; 024's
    failure tore the same way). The test stopped at the first answer whose
    `entryHistory` had the match: the read most likely to be torn. A
    peer's records come in under one write lock, and a reader waits behind
    a writer queued.
  - `settled` in `shipped_binary.rs`: `once`, then the same answer read
    again, so nothing came in between its fields. `alike_on` (41 calls)
    uses it, and so do the comparisons written out by hand that 024 and
    017 left: `servers_settle_corrections_alike`'s four (its variable
    `settled` renamed `with_both_edits`) and the import test's own
    `alike`.
  - A ledger test, `a_match_lost_and_made_again_counts_alike_in_every_order`:
    the match test's records on two servers, read in 1,000 orders of
    arrival, count the same records and the same current version, the
    match made again; and after each record, as a query would read it
    then, the history's current version is the entry's and is counted.
  - Files: `crates/gl-node/tests/shipped_binary.rs` (`settled`,
    `alike_on`, the five comparisons), `crates/ledger/src/service/tests/corrections.rs`
    (the test, `synchronize`, `read_in`), `scripts/revert_specs/corrections.json`
    (CO-R155, CO-R156).
- **Bookkeeping:** unit 1's hash (e10f1ad, on e008111) in this log and
  the index.
- **Tried:** 5,000 random orders of the same 15 records first, with no
  difference; three other reverts in `arrived` (the two `stop_counting`
  calls, a settled version pushed) don't bite the test, since the rest of
  `arrived` does what each does in this case.
- **Not done:** a request reading the books once for all its fields, so
  a client never gets an answer from two moments. It would hold the
  books' read lock for the whole request; left for the maintainer to
  decide. Other `once` reads of several fields on a server still taking
  records (Pending's, say) are less exposed, `alike_on` having settled
  the server just before; noted for unit 3's look at the failures.
- **Gate:** passed (2026-12-30), after the review's fixes: fmt, clippy,
  anchors, names, guard; 2,138 tests passed, 0 failed. The run before
  them failed on the name `sync` alone (its tests all passed); one
  between failed to build, the variable renamed left in three messages.
- **Revert checks:** CO-R155 and CO-R156, new: 2 of 2 bite, by the new
  test, after the review's fixes too. `--check-all`: 1,520 checks in 28
  files, every anchor once. The match test passed three runs alone.
- **Departures from the plan:** no test fails before the fix and passes
  after: the race can't be made to happen on demand. Nothing in the
  README or CHANGELOG: no behaviour changed.
- **Review:** the reviewer subagent, on the diff (no build). Applied:
  - (High) `sync` refused by the name check: `synchronize`, its comment
    saying records held already are taken as known.
  - Five comparisons across servers written out by hand, not through
    `alike_on`, could still read torn: they use `settled` now.
  - The ledger test checked only the end: it checks after each record
    too that the history's current version is counted (it is, in every
    order), which rules out the other explanation: a server, between
    records, showing a current version not counted.
  - `settled`'s time starts once `holds` is true, not before `once`.
  - The log: why the torn read went that way, the server-side change not
    made, 41 calls (not 42); the test's last unused delivery dropped.
