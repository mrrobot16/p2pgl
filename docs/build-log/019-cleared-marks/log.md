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
- **Commit:**
