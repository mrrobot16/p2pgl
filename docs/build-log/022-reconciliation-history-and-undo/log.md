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
- **Commit:** 957a464 (on 2e7fd80)

## 2026-12-29 — Unit 2: history and reports

- **What changed:** an account's reconciliations, every account's last
  statement, and one reconciliation's report with its lines as the books
  have them now and what changed of them since, all read from the
  records when asked (`plan.md`, *Unit 2, as built*). Files:
  `crates/ledger/src/reconciliation_report.rs` (new: the report's lines
  and changes); `cleared_record.rs` (a set-back's who and when kept with
  its order; `set_back_after`); `reconciliation_record.rs` (an account's
  reconciliations, the last as a whole, each account's last);
  `read_model.rs` (`reconciliation_report`, `exact_total`); `lib.rs`;
  `crates/gl-node/src/graphql/reconciliation_history.rs` (new:
  `reconciliations`, `lastStatements`, `reconciliation(id)`),
  `reconciliation.rs` (`changedSince`, `Reconciling.lastReconciliation`),
  `query.rs`, `mod.rs`; `reconciliation_history_tests.rs` (new),
  `reconciliation_undo_tests.rs` (two helpers shared);
  `scripts/revert_specs/reconciliation.json`; README (*Reconciling an
  account*), CHANGELOG, the schema, Insomnia. With it, unit 1's hash in
  this log and the index (957a464).
- **Gate:** passed, 2,107 tests, on the code as fixed after both reads. A
  run before it failed on one abbreviated name in a test (`without_id`),
  renamed; its tests had passed.
- **Revert checks:** 22 of 22 bite (`reconciliation.json`: RC-R73 to
  RC-R94), each by a failing test. RC-R86 and RC-R74's ledger run first
  named the ledger test by an old name and so ran nothing ("does not
  bite"); RC-R75 and RC-R76 were first anchored on the fallback the
  review's fix made of their code. Both fixed, all bite. Anchored again
  and biting: RC-R59, RC-R63 (unit 1's set-back rule, on the set of
  set-backs). Every anchor occurs once (`--check-all`). Not pinned:
  `changedSince` read once a request; a revert gives the same answers,
  only slower.
- **Review:** an independent read of the diff found nothing that splits
  servers or misstates the books. Taken from it:
  - `changedSince` weighed nothing and read the whole report each time it
    resolved: aliased, a read key could ask about 240 reports a request,
    each under its own read. It is worked out with the rest of the answer
    now, under the same read, when the request selects it.
  - A line edited away by Wes, its entry then deleted by Ana, read
    `DELETED` by Wes. The kind is now the change's that took the line
    away: `EDITED` by Wes.
  - A report named a line's last set-back, not the one that took it from
    that reconciliation: the fold keeps every set-back now.
  - A correction typed without its time answered `at: ""`: null now
    (RC-R93).
  - `exact_total` had split `ExactSum` from its doc.
  - Four mechanisms had no check: how amounts are written (RC-R90), an
    id listed once (RC-R88), lines of entries not held last (RC-R91,
    with a test), who a line reconciled again is by (RC-R92: November
    is now finished again by someone else).
  - An undone reconciliation's `changedSince` read as part of a sum:
    the README and the field say to leave it out.
  - A second read of the fixes found the first try at "one id, one
    reconciliation" took a last statement from every account but one
    where records were typed without an id; it counts each account apart
    now (RC-R94). Otherwise the fixes held.
- **Known and left:**
  - A reconciliation id typed into two accounts: `reconciliation(id)`
    answers one of them, as unit 1's `undoReconciliation` does; each
    account's history lists its own. Only a record typed by hand gets
    there.
  - The report's selection offers 63 fields, the most a heavy field may:
    a field added to `Reconciliation`, a report line or a change needs
    one taken off, or the report split.
  - Measured in unit 3: a report of 20,000 lines, a history of 120
    reconciliations with `changedSince`, `lastStatements` over 100
    accounts, and memory with them.
