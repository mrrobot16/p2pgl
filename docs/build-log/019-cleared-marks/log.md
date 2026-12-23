# Log: cleared marks

## 2026-12-23 — Unit 1: the record, the rule, `setCleared`, `Posting.cleared`

- **What changed:** a line of the books is marked cleared, and the mark
  taken off, by a record of its own, and every place that gives an entry's
  lines says which are cleared (`plan.md`, *Unit 1, as built*). Files:
  `crates/ledger/src/cleared_record.rs` (new: the record, a line's name,
  the fold, the rule); `read_model.rs` (the fold kept as records are
  indexed; `cleared_lines`); `service/authoring.rs`
  (`record_cleared_event_staged`); `crates/gl-node/src/graphql/cleared.rs`
  (new: `setCleared`) and `cleared_tests.rs` (new); `types.rs`, `query.rs`,
  `register.rs`, `bank_matching.rs` (`Posting.cleared`);
  `tests/shipped_binary.rs` (the rehearsal marks a line); README (*Cleared
  marks*), CHANGELOG, OPERATIONS (*To 0.12.0*), the schema, Insomnia.
- **The risk the plan named first** is settled for a server's own files:
  0.11.0 started on books holding a record of marks this version had
  signed, verified them, kept the record in the file, and this version read
  the mark again after it (the rehearsal, with 0.11.0's binary).
- **Gate:** passed, 2,077 tests, on the second run. The first failed its
  anchors step alone, with 2,076 tests passing: the register's `row` and
  `other_lines` took a new argument, and two checks of 011
  (`web_ui_api.json`: WU-R154, WU-R328) were anchored on the lines as they
  were. Both are anchored again, and bite.
- **Revert checks:** 25 of 25 bite (`cleared_marks.json`, CM-R1 to CM-R25),
  and the two of 011 above.
- **Review:** an independent read of the diff found nothing important in
  the code beside the two anchors. Taken from it:
  - A record typed into the `.bean` with an order past the clock held its
    line for good, and `setCleared` answered done while nothing changed.
    A new record now takes an order past the highest held for its lines
    (CM-R25), and an order past the clock's ceiling counts as none
    (CM-R23).
  - The fold took every name of a record, however many: only the first
    1,000 count now (CM-R24).
  - A call worked out an entry's names once for every line it named: once
    a call now.
  - A line named twice was answered with what it was before the call: with
    what it is once the call is done now.
  - The docs said what real servers do between them, which this unit
    doesn't show: OPERATIONS no longer says a server on 0.11.0 passes the
    records on, and the README says how the records add up, which the
    fold's test shows.
  - Who made a record and when weren't tested (CM-R22 now holds `by`).
  No second read was made of these.
- **Known and left:**
  - A record passed between real servers, by one on 0.11.0 too, and marks
    made on two servers apart: unit 3.
  - Of two lines of one entry on the same account for the same amount,
    the first and the second are told apart by their order alone: with the
    first removed by an edit, the second takes its mark (README).
  - A call of very many lines on accounts with very long names can pass
    the megabyte a record may be, and is refused whole. No test sends one.
  - A typed record with the highest order there is on a line makes
    `setCleared` refuse that line with a message naming the cause; the
    operator corrects the file.
  - The register reads an entry's names once for each of its rows on a
    page. Measured in unit 3, with a call naming many lines of one entry.
  - `at`, the description's words and a refusal's `message` are written
    and not asserted beyond their presence.
- **Departures from the plan:** the fold is in the read model, not an
  index of the DAG's; of two records of one order the one that takes the
  mark off says, where the plan had the higher id decide.
- **Commit:** f851eb4 (on bb90900)

## 2026-12-23 — Unit 2: the register

- **What changed:** an account's register says of each row which of its
  entry's lines it is, whether that line is a bank's and whether it is
  cleared, and lists only the rows of the statuses asked for (`plan.md`,
  *Unit 2, as built*). Files: `crates/gl-node/src/graphql/types.rs`
  (`RegisterRow.line`, `bankLine`, `cleared`); `register.rs` (the three
  fields, the `cleared` filter, an entry's cleared lines worked out once);
  `query.rs` (the argument on `register` and `registerPage`);
  `cleared_tests.rs`
  (`the_register_says_which_rows_are_cleared_and_lists_them`); README
  (*Register*, *Cleared marks*), CHANGELOG, the schema, Insomnia.
- **Its weight:** `register` offers 52 fields, `registerPage` 54.
- **Gate:** passed, 2,078 tests, on the first run, and again after the
  review's changes. The upgrade rehearsal wasn't run: the unit reads, and
  writes nothing.
- **Revert checks:** 7 of 7 bite: CM-R26 to CM-R31, new, and CM-R20,
  anchored again as the register changed; and of 011's, WU-R154 and
  WU-R328, anchored again too.
- **Review:** an independent read of the diff found nothing important.
  Taken from it:
  - An entry's cleared lines were worked out for each of its rows, on the
    page and, with the filter, over the whole account: for an entry of a
    thousand lines on the account, a million names a page. They are
    worked out once for an entry now (CM-R31).
  - The README said `[NOT_CLEARED]` is what the bank hasn't shown yet: it
    is also the voided rows, and on an income or an expense account every
    row. It says so now.
  - The test didn't show that the filter changes no balance, nor which
    row a page gives: it does now.
  No second read was made of these.
- **Known and left:**
  - The filter reads every entry of the account in the dates asked for,
    under the books' read lock. Measured in unit 3, with an entry of many
    lines on the account among the cases.
  - `bankLine` on a row is shown for a matched entry; an entry booked from
    the bank and a transfer's two rows go by the same rule and have no
    row of their own in this unit's test.
  - What unit 1 left.
- **Departures from the plan:** none.
- **Also in this commit:** in 018's log and the index, the commits of its
  units 4, 5 and 6 as they are since a commit message was changed
  (205653b, 3114d8e), and in this log unit 1's (f851eb4).
- **Commit:** 5f644f2 (on f851eb4)

## 2026-12-23 — Unit 3: between servers, the previous release, measured

- **What changed:** no code of the node's. Cleared marks are shown to be
  the company's between three real servers, kept and passed on by a
  server on 0.11.0, and measured on large books (`plan.md`, *Unit 3, as
  built*). Files: `crates/gl-node/tests/shipped_binary.rs`
  (`cleared_marks_are_the_companys_on_every_server`,
  `the_previous_release_keeps_cleared_marks_and_passes_them_on`, and the
  three servers' set-up taking a binary for each);
  `xtask/src/measure_imports.rs` (`--cleared-lines`); README, CHANGELOG,
  OPERATIONS (*To 0.12.0*, *Sizing*), RELEASE.md, `scripts/release.sh`
  (a comment), CLAUDE.md.
- **Measured** (`cargo xtask measure-imports --entries 0 --existing 50000
  --cleared-lines 20000`, the release build, 10 cores, one run): booted
  in 1.7 s with 467 MiB; a call of 1,000 lines 0.01 s, and of the 999
  lines one entry has on the account 0.01 s; a page of the register 0.03 s
  for 100 rows and 0.04 s for 1,000, plain or with each row's status; a
  page of 100 of the cleared rows with their total, 20,000 of 50,000,
  0.06 s, and of the others 0.06 s; the 999 rows of the one entry 0.04 s;
  memory at its highest 707 MiB. A run that marked 1,000 lines reached
  612 MiB.
- **Gate:** passed, 2,081 tests, on the first run, and again after the
  review's changes to the measuring tool. With 0.11.0's binary
  (`GL_NODE_PREVIOUS_BINARY`): the upgrade rehearsal passed, and the
  test of 0.11.0 between two servers on this version passed; the gate
  runs neither with it.
- **Revert checks:** 2 of 2 bite: CM-R32 (a peer's record of marks not
  taken into what a server reads), new, by the three servers' test, and
  CM-R13 beside it.
- **Review:** an independent read of the diff found nothing important:
  the later tick wins by the records' own orders, with a margin of five,
  whatever the clocks; the third server can have heard the second record
  from the 0.11.0 server alone. Taken from it:
  - The docs gave a time for a plain page of 1,000 rows that wasn't
    measured: it is measured now, and is what they said.
  - The docs said the rise in memory was the register's reads and not the
    marks, which two runs don't show: they give the two peaks now, and no
    cause.
  - The tool took the one entry's call as done without reading its
    answer; it reads it now, times only the calls of a full 1,000 lines,
    and the entry of many lines has a test of its own.
  No second read was made of these.
- **Known and left:**
  - What the memory rises with over a run isn't found: 240 MiB over boot
    with 20,000 lines marked, 143 MiB with 1,000. The tool had never read
    a register of 50,000 lines before, so there is nothing to set it
    against.
  - A mark that arrives before its entry has no test of its own between
    servers; the fold's test in `ledger` takes every order.
  - Two records of one order, a tick against an untick, are shown by the
    fold's test, not between servers, where the clocks can't be set.
  - The test with 0.11.0's binary runs only where the binary is given:
    by hand, and by `release.sh --previous`.
  - What units 1 and 2 left, but for what this unit measured.
- **Departures from the plan:** none.
- **Commit:** d832936 (on 5f644f2)
