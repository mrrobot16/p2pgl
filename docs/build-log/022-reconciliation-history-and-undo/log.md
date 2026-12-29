# Log: reconciliation history and undo

## 2026-12-28 — Unit 1: undo and one line set back

- **What changed:** an admin undoes a reconciliation, and every later
  one of its account in its currency with it, in one record; any write
  key sets one reconciled line back. `Reconciliation` says who finished
  it and when, what it was finished at, and whether it is undone (`plan.md`,
  *Unit 1, as built*). Files: `crates/ledger/src/reconciliation_record.rs`
  (the undo record; every reconciliation kept, an account's last one
  passing over the undone; what an undo takes); `cleared_record.rs` (the
  `unreconciled` key; every reconciliation of a line kept, with the last
  set-back and the undone ids); `read_model.rs` (the undo taken as it is
  indexed; a reconciliation as finished); `service/authoring.rs`
  (`record_undo_staged`; a set-back's order);
  `crates/gl-node/src/graphql/reconciliation.rs` (`undoReconciliation`,
  `Reconciliation`'s new fields), `cleared.rs` (a reconciled line set back
  or answered as it is), `mutation.rs`, `mod.rs`, `access_control.rs` (an
  admin's call); `reconciliation_undo_tests.rs` (new),
  `reconciliation_tests.rs`, `cleared_tests.rs`;
  `scripts/revert_specs/reconciliation.json` and `cleared_marks.json`;
  README (*Reconciling an account*), CHANGELOG, OPERATIONS (*To 0.12.0*),
  the schema, Insomnia. With it, the approved intent and plan, and 021's
  log and the index given 021's hash (2e7fd80).
- **Gate:** passed, 2,104 tests, on the code as fixed after the review
  (only this log changed while it ran).
- **Revert checks:** 23 of 23 bite (`reconciliation.json`: RC-R48 to
  RC-R61, RC-R63, RC-R65 to RC-R72), each by a failing test; RC-R62 and
  RC-R64 were the same reverts as RC-R59 and RC-R49 and were dropped.
  RC-R56's revert at first didn't compile (it moved the line's name on
  every path); fixed, it bites. Anchored again on lines this unit
  changed, and biting: RC-R1, R2, R6, R10 (now "marking a reconciled line
  sets it back"), R37, R39, R51, R57, R66, and 019's CM-R11, R17, R25.
  Every anchor occurs once (`--check-all`).
- **Review:** an independent read of the diff found undo, set-back and
  the admin's guard right for every record a server writes, and 020's
  records read as before. Taken from it:
  - Records typed into the `.bean` could be read differently on two
    servers. Of two records claiming one part, the first to arrive named
    the lines and the other was dropped, while the lines' marks counted
    both: every record of a reconciliation now names its lines (RC-R67).
    Of two reconciliations alike but for who finished them, or when, or
    the account, the first to arrive stood for the id and for the
    account's last: the choice now goes on to those (RC-R68).
  - A line typed with an amount past the cap could make the answer of
    `reconcileAccount` or `undoReconciliation` an error after the record
    was written: such a name is no amount now (RC-R69). Capped, eight
    million lines would be needed to overflow a total.
  - Three things had no check: an id shown that was undone meanwhile
    (RC-R70), an id an undo would never take (RC-R71, which had a test),
    the operator key read as no user (RC-R72).
  - Insomnia still said `setCleared` refuses a reconciled line.
  - An account with more than 1,000 reconciliations standing after one
    can't have that one undone in a call: the README says to undo a
    later one first.
  - Three lookups were scans: a line's reconciliations, the set-back
    names against the unmarked, and the ids against `expected` are sets
    now.
  No second read was made of these.
- **Known and left:**
  - The reads of history (`reconciliations`, `lastStatements`,
    `reconciliation(id)` with its lines and what changed since, and
    `reconciling`'s `lastReconciliation`) are unit 2.
  - An undo and a set-back between two servers, and from 0.11.0's binary,
    are unit 3; until then OPERATIONS' line on them says what unit 3
    rehearses.
  - Two reconciliations typed with one id but saying something else
    apart (who, or another balance) are two: history says the one that
    stands for the id, while the lines either names read as reconciled
    by that id. Every server says the same of them; only a record typed
    by hand gets there.
