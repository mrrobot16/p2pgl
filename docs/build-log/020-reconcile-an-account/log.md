# Log: reconcile an account

## 2026-12-23 — Unit 1: the record, the rule and finishing

- **What changed:** an account is reconciled to a statement of the
  bank's, in a record of its own, and every place that gives an entry's
  lines says which are reconciled (`plan.md`, *Unit 1, as built*). Files:
  `crates/ledger/src/reconciliation_record.rs` (new: the record, its
  parts, an account's last statement); `cleared_record.rs` (the
  reconciled lines kept beside the marks; a line's status, three values);
  `read_model.rs` (the records taken as they are indexed;
  `statement_lines`, `last_statement`, `currencies_with_lines`);
  `corrections.rs` (`bank_date`); `service/authoring.rs`
  (`record_reconciliation_staged`);
  `crates/gl-node/src/graphql/reconciliation.rs` (new: `reconcileAccount`)
  and `reconciliation_tests.rs` (new); `cleared.rs` (the refusal of a
  reconciled line), `types.rs` (`RECONCILED`), `query.rs`, `register.rs`,
  `mutation.rs`, `mod.rs`; `tests/shipped_binary.rs` (the rehearsal
  reconciles the bank account); `scripts/revert_specs/reconciliation.json`
  (new) and `cleared_marks.json`; README (*Reconciling an account*),
  CHANGELOG, OPERATIONS (*To 0.12.0*), the schema, Insomnia. With it, the
  approved intent and plan, and 019's log and the index corrected for
  unit 3's hash (17f8160, after the maintainer's amend).
- **0.11.0:** it started on books holding a reconciliation this version
  had signed, verified them, kept the record in the file, and this
  version read the line as reconciled again after it (the rehearsal, with
  0.11.0's binary).
- **Gate:** passed, 2,091 tests, on the code as fixed after the review. A run
  before the review passed with 2,091 too.
- **Revert checks:** 39 of 39 bite (`reconciliation.json`, RC-R1 to
  RC-R39), each by a failing test. Eight of 019's were anchored on lines
  this unit changed (`cleared_marks.json`: CM-R6, R8, R11, R12, R23, R25,
  R26, R29); they are anchored again, and 8 of 8 bite. Every anchor
  occurs once (1,380 checks in 26 files).
- **Review:** an independent read of the diff found no way for two
  servers to disagree, no lock left held and no panic. Taken from it:
  - Nothing bounded a statement's date. One typed years ahead would have
    been the account's last statement and kept every one before it from
    being finished, with no way back in this entry. The call now refuses
    a statement dated after tomorrow (`STATEMENT_IN_THE_FUTURE`, RC-R35).
  - A currency was taken as sent for an account with no line: `US D`
    would have been written, never read back, and written again at each
    call. The call and the books now check it as any currency is (RC-R36,
    RC-R38).
  - Two parts of the statement's rule had no test: a line of the same
    entry on another account, and a bank's line whose entry is dated
    after the statement. Both have one now (RC-R31, RC-R32).
  - The README said a record typed into the `.bean` reconciles only what
    the call could. It says now which limits a typed record is held to
    and which it isn't.
  - A closed account with no line was answered as unknown: it is
    reconciled like any other now. A currency an account was reconciled
    in before is taken though no line in it is left.
  - A statement's lines were added with plain decimals, in the order
    read. They are added up exactly now, as a balance is.
  - Two records typed alike but for how the balance is written (`100.0`,
    `100.00`) were settled by which arrived first: the one with more
    decimals is the last now (RC-R39).
  No second read was made of these.
- **Known and left:**
  - A record typed into a `.bean`, or sent by a peer, dated far ahead is
    still the account's last statement, and keeps the call from finishing
    any statement before it. Nothing in this entry takes a reconciliation
    back: the next entry's undo must take its statement back with its
    lines (`plan.md`, *Risks*; README).
  - A typed record reconciles lines whether or not they were ticked,
    whatever their dates and whatever they come to (README).
  - Records passed between real servers, by one on 0.11.0 too, and two
    reconciliations of one account made apart: unit 3. A server that
    holds some parts of a reconciliation has those lines reconciled until
    the rest arrive.
  - Nothing tests that the call asks for the room its parts need with the
    books' real measure: the test gives the books' function a measure of
    its own. No test fills a ledger to its size cap.
  - A part of 1,000 lines on an account with a very long name can pass
    the megabyte a record may be, and the call is then refused whole
    (019's, for a mark).
  - `at`, a refusal's `message` (but that the call's own refusal isn't
    the books') and the log line are written and not asserted beyond
    their presence.
  - The date a statement may not pass is the server's, in UTC: a
    bookkeeper west of it late in the day is a day behind, which tomorrow
    covers; one more than a day ahead of the server's clock is refused.
- **Departures from the plan:** `STATEMENT_IN_THE_FUTURE` and the
  currency check are new, from the review. `NO_SUCH_ACCOUNT` is an
  account never opened or closed that has no line, and `CURRENCY_NEEDED`
  is also an account with no line yet when no currency is named.
- **Commit:** ee2dfcb (on 17f8160)

## 2026-12-23 — Unit 2: `reconciling`

- **What changed:** the node says where an account stands against the
  bank's statements and what a statement comes to, before it is finished
  (`plan.md`, *Unit 2, as built*). Files:
  `crates/gl-node/src/graphql/reconciliation.rs` (`reconciling`,
  `Reconciling`, `StatementLines`), `query.rs` (the root field),
  `reconciliation_tests.rs` (one test more);
  `crates/ledger/src/read_model.rs` (`reconciled_less`),
  `reconciliation_record.rs` (a balance past any amount says no
  statement); `scripts/revert_specs/reconciliation.json`; README
  (*Reconciling an account*), CHANGELOG, the schema, Insomnia. Nothing is
  written by the query, and no record's meaning changes.
- **Gate:** passed, 2,092 tests, on the code as fixed after the review.
- **Revert checks:** 7 of 7 bite (RC-R40 to RC-R46), each by a failing
  test. Every anchor occurs once (1,387 checks in 26 files).
- **Upgrade rehearsal:** not run again: the unit adds a read, and unit
  1's ran with a reconciliation in the books.
- **Review:** an independent read found nothing important: for the same
  arguments the sums and what `reconcileAccount` takes come from the
  same calls. Taken from it:
  - The docs gave two causes of a beginning that is off. Two servers
    finishing statements of one account while apart, and a typed record
    that doesn't add up, are two more, and all four are named now.
  - The README said the next statement adds up only once the beginning
    is no longer off. It adds up whenever the difference is zero, and
    the test now finishes a statement while the beginning is off.
  - "Finishes when the difference is zero" left out the call's refusals
    for the statement's date and its size: said now, where it is said.
  - The plan asked for the sums to be held against a finish with a line
    left out: the test does that now, with the ending balance the query
    gave.
  - A record with an ending balance past what an amount may be made the
    query fail whole for its account: such a record says no statement
    now (RC-R46).
  - No assertion read the currency answered when none is named, the
    currency of each figure, a liability, an account in two currencies,
    or the query's own `CURRENCY_NEEDED` and `INVALID_INPUT`: the test
    has a card in two currencies now.
  No second read was made of these.
- **Known and left:**
  - The query walks the account's entries and builds the names of the
    lines taken, which it doesn't use. Its cost on large books is unit
    3's to measure.
  - It says nothing of the statement's date: a client compares it with
    `lastStatementDate` and the day, and the call refuses.
  - Every account's last statement in one call waits for the next entry,
    with history.
- **Departures from the plan:** none.
- **Commit:** 492c600 (on ee2dfcb)

## 2026-12-23 — Unit 3: between servers, the previous release, measured

- **What changed:** no product code. Reconciliations are shown between
  three servers on the shipped binary and with a server on 0.11.0 between
  two on this release, and measured on large books (`plan.md`, *Unit 3,
  as built*). Files: `crates/gl-node/tests/shipped_binary.rs`
  (`reconciliations_are_the_companys_on_every_server`,
  `the_previous_release_keeps_reconciliations_and_passes_them_on`,
  `reconcile_account`, `with_status`); `xtask/src/measure_imports.rs`
  (`--reconcile`, `measure_reconciled`) and `main.rs`;
  `scripts/revert_specs/reconciliation.json` (RC-R47); README (*Between
  servers*), CHANGELOG, OPERATIONS (*To 0.12.0*, *Sizing*), RELEASE,
  CLAUDE.md.
- **Gate:** passed, 2,094 tests, on the code as fixed after the review.
- **Revert checks:** 1 of 1 bites (RC-R47: a peer's reconciliation not
  taken into what a server reads; the statement finished on A never shows
  on B). Every anchor occurs once (1,388 checks in 26 files).
- **With 0.11.0's binary:** the upgrade rehearsal, the mixed-version test
  of marks and the new one of reconciliations all pass: the server on
  0.11.0 keeps the records, and the third server, with only that one to
  hear from, shows the lines as reconciled.
- **Measured** (`cargo xtask measure-imports --entries 0 --existing 50000
  --cleared-lines 20000 --reconcile`, release build): `reconciling` 0.05 s
  for where the account stands and 0.05 s with a statement's sums, 999
  lines left out; `reconcileAccount` of 20,000 lines 0.08 s, 20 records
  in the file once the node stopped; the register's reconciled rows
  0.07 s, the others 0.07 s; memory 471 MiB at boot, 725 MiB at its
  highest while ticking, 771 MiB while reconciling, 504 MiB started
  again; the file 15.1 MiB. Four runs: three within a few MiB of these,
  one with peaks of 535 and 544 MiB and the same times.
- **Review:** an independent read found nothing that blocks. Taken from
  it:
  - The README said two reconciliations made apart leave the account's
    lines at neither statement's balance. That is so only when the two
    don't take the same lines: it says "may" now, here and for
    `beginningBalanceOff`.
  - The README read as if a line's amount had been changed while the
    reconciliation was made. The test changes it afterwards, and the
    README says so.
  - The three-server test could have passed before B's untick reached A
    and C. It now waits for the record in their files, and holds the
    lines against it again.
  - The tool worked out how many records a reconciliation has. It counts
    them in the books' file now, after the node has stopped: the file
    has none of them while the node runs, which a first count showed.
  - `--reconcile` with more than 20,000 lines is refused before anything
    is marked; the usage says what the phase reports.
  No second read was made of these.
- **Known and left:**
  - Everything runs on one machine, on loopback, and "apart" is a server
    stopped. Separate machines, relays, latency and a real partition are
    the deployment's rehearsal (RELEASE).
  - A line's amount changed on one server while another reconciles it,
    and a line two reconciliations both name, are shown by the `ledger`
    fold's test alone, for every order of arrival.
  - The test with 0.11.0's binary runs only where the binary is given:
    by hand, and by `release.sh --previous`.
  - What the node's memory peak is due to, and why one run in four was
    some 230 MiB lower, the runs don't say (019's log has the same).
  - What units 1 and 2 left, but for what this unit measured.
- **Departures from the plan:** none.
- **Commit:** 689585a (on 492c600)
