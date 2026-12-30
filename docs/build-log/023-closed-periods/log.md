# Log: closed periods

## 2026-12-29 — Unit 1: the closing date and the rule

- **What changed:** an admin closes the books through a date, and every
  write of this server dated on or before it is refused, for every key,
  with `PERIOD_CLOSED` and the date (`plan.md`, *Unit 1, as built*).
  Files: `crates/ledger/src/closing_record.rs` (new: the record, the
  fold, the history); `read_model.rs` (the fold as records are indexed);
  `service/error.rs` (`PeriodClosed`); `service/authoring.rs`
  (`refuse_if_closed`, `record_closing_date_staged`, the checks on a new
  version, an open, an earlier open and a close), `correcting.rs` (the
  old version, a matched row), `opening.rs` (`openAccounts`);
  `crates/gl-node/src/graphql/closing.rs` (new: `setClosingDate`,
  `closingDate`, `closingDateHistory`), `mutation.rs`, `query.rs`,
  `mod.rs`, `access_control.rs` (an admin's call), `batches.rs`,
  `corrections.rs`, `bank_inbox.rs`, `bank_matching.rs`, `chart.rs`,
  `imports.rs` (the approval's check), `plaid.rs` (a sync's refusals),
  `anti_entropy_alpn.rs` and `crates/p2p/tests/convergence.rs` (the new
  error in their matches); tests: `closed_period_tests.rs` (new),
  `service/tests/closing_record.rs` (new), `plaid.rs`, `ledger_admin.rs`
  (start-over and restore); `scripts/revert_specs/closed_periods.json`
  (new), and three older checks anchored again (`corrections.json`
  CO-R152, `void_restore_batches.json` VR-R16, `web_ui_api.json`
  WU-R185); README (*Closing the books*), CHANGELOG, OPERATIONS (*To
  0.12.0*, *A closing date no admin can move*), the tracker's residuals
  (`OUTSTANDING_TASKS_09_27.md`), the schema, Insomnia. With it, the approved intent and plan,
  and 022's log and the index given unit 3's hash (6542cdd).
- **Gate:** passed, 2,120 tests, on the code as fixed after the review.
- **Revert checks:**
  - 25 of 25 bite (`closed_periods.json`: CP-R1 to CP-R25), each by a failing test.
  - CO-R152, VR-R16 and WU-R185 lost their anchors to this unit's lines. Anchored again, they bite. Every anchor occurs once (`--check-all`, 1,477 checks).
  - A first CP-R25 (the `closingDate` of an `openAccounts` input refusal) reported biting and didn't. Run again it failed nothing, and by hand too: that field can never be `PERIOD_CLOSED`. It was dropped, and the field reads null with a comment.
  - The false bite is the tool's (`xtask/src/revert_check.rs`). `rsync -a` puts the repo's old mtime back on a file the previous run's last check had reverted and restored, so cargo kept that crate's reverted build.
    - That check was CP-R24, in `ledger`'s `opening.rs`.
    - The first check of a run that rebuilds only another crate can then fail for the wrong reason.
    - Every other result here comes from a first check that edits the crate it tests (CP-R1), or from later in a run, where restores rewrite files with a fresh mtime.
- **Weight:** `closingDateHistory` was charged by the field (`no_heavy_field_takes_its_selection_for_free`); it is heavy now.
- **Review:** an independent read of the diff found every own write held and nothing a peer, boot, file or quarantine sends held. Taken from it:
  - **Important, accepted:** a move with `closing-order` at the clock's ceiling can't be followed, and the books stay closed through its date. Decided with the maintainer: documented, with the way out by hand, and in the tracker (*Unit 1, as built*).
  - The module doc and the plan said no record could shut days to come; one dated ahead can, until an admin's next move. Now said so.
  - CP-R25 couldn't bite (above).
  - `approveImport` refuses the whole import whichever entries a call names; the README says so, and the comment says why.
  - Two records of one key that differ in who or when are kept alike on every server (the new CP-R25).
  - A close's check comes after `ACCOUNT_NOT_OPEN`.
  - Two doc slips: README's "latest move to arrive", and a doubled "and" in `RefusedChange.code`.
  - The README says a sync's noted entry isn't sent again.
  - No second read was made of these.
- **Known and left:**
  - An append retried after the books were closed over it answers `PERIOD_CLOSED`, not `alreadyExisted`; nothing is written either way. The check sits before the retry's lookup, in the path every write shares.
  - `approveImport` counts as waiting an entry a peer entered since the finish, which the approval would pass over.
  - The "tomorrow is taken" test can fail if UTC midnight passes between its two calls.
  - The revert tool's stale build (above): touching each restored file, or `rsync` without `-t`, would fix it; not this unit's.
- **Commit:** 52710b7 (on 6542cdd)

## 2026-12-29 — Unit 2: changes made in a closed period

- **What changed:** every server lists what was added, changed or taken
  away dated on or before the closing date in force when it was written,
  by another server that was apart or on 0.11.0 (`plan.md`, *Unit 2, as
  built*). Opens and closes now carry `entered-at`, so they can be
  judged too; `BALANCE` was dropped. Files:
  `crates/ledger/src/closed_period.rs` (new: the rule and the list);
  `closing_record.rs` (`in_force_at`, `closed_span`); `read_model.rs`
  (`every_transaction`); `service/authoring.rs` (`entered_metadata`; an
  open's, an earlier open's and a close's `Entered`), `opening.rs`,
  `correcting.rs` (their times); `crates/gl-node/src/graphql/closing.rs`
  (`closedPeriodExceptions`, `closedPeriodExceptionCount`), `query.rs`,
  `mutation.rs` (the time of an open and a close), `ledger_commit.rs`
  (that time in the record; a `close`'s own keys kept beside the
  envelope's), `start_over.rs` (kept accounts without a time),
  `account.rs` (its test reads the time apart); tests:
  `closed_period_exception_tests.rs` (new), `access.rs` (`node_of`), the
  ledger tests that open and close (the new argument). Docs: README
  (*Closing the books*, *When it was entered*), CHANGELOG, OPERATIONS
  (*To 0.12.0*), the schema, Insomnia, the plan.
- **Review:** an independent read of the diff. Taken from it:
  - **Important:** `closedPeriodExceptionCount` did the list's work at
    a weight of one, so one request could alias it thousands of times
    under the read lock. It is heavy now, and the list weighs by its
    `limit`, as `deletedEntries` does (CP-R34, CP-R35).
  - **Important:** the first filter (from the first close to the latest
    date) let through nearly every entry of books closed month by month.
    Now a record is looked into only when it is dated within the closing
    date in force when it was written (CP-R37 pins it from the other
    side: a reversal judged without its `corrected-at`).
  - A deleted bank entry booked again after the closing date was listed
    `RESTORED`, dated as the version deleted, though nothing in the period
    changed; and only when the delete came after the first close. A
    restore and a booking again are now judged by the version they make
    (CP-R36).
  - `txid` was documented as the version made, but is the one taken away
    when the new one is out of the period; the docs say so now, and the
    test checks it.
  - The times of an earlier open, an `openAccounts` open and a close had
    no check; the test now does an earlier open and an `openAccounts`
    open (CP-R38 to CP-R40).
  - README: an account shows the time of the `open` written last.
- **Known and left** (the plan, *Unit 2, as built*): a match of a bank
  row in the period to an entry after it isn't listed; an `open` has one
  key fewer to spare; operator opens identical on two servers in format
  v1 are no longer one record. An import's accounts get their time from
  the same `writer.entered()` as its entries, with no check of their own.
- **Re-anchored:** U-R54, U-R60, WU-R55, WU-R184, WU-R188 and WU-R189
  lost their anchors to the `Entered` argument.
- **Weight:** `closedPeriodExceptions` joins the paged lists that
  `no_heavy_field_takes_its_selection_for_free` names, as `deletedEntries`.
- **Gate:** passed, 2,124 tests, on the code as fixed after the review.
- **Revert checks:**
  - 15 of 15 bite (`closed_periods.json`: CP-R26 to CP-R40), each by a failing test, run after the review's fixes.
  - The six re-anchored (U-R54, U-R60 in `users.json`; WU-R55, WU-R184, WU-R188, WU-R189 in `web_ui_api.json`) bite.
  - Every anchor occurs once (`--check-all`, 1,492 checks).
- **Review:** no second read was made of the fixes.
- **Commit:** 9955ac8 (on 52710b7)

## 2026-12-30 — Unit 3: between servers, the previous release, measured

- **What changed:** the closing date and the changes made in a closed
  period are shown between three servers on the shipped binary, with a
  server on 0.11.0 between two on this release, and in the upgrade
  rehearsal, and measured on large books (`plan.md`, *Unit 3, as
  built*). One product change: of a move and a change made in the same
  second, the records' clocks say which came first. Files:
  `crates/ledger/src/closing_record.rs` (`in_force_at` takes the change's
  clock and compares it with the move's own; `latest_in_force_at`; a
  move keeps its clock; two tests) and `closed_period.rs` (each record's
  clock; the pre-filter under `latest_in_force_at`);
  `service/tests/closing_record.rs` (two servers' clocks in one second);
  `crates/gl-node/tests/shipped_binary.rs`
  (`the_closing_date_is_the_companys_on_every_server`,
  `the_previous_release_keeps_the_closing_date_and_passes_it_on`,
  `rent_written`, `rent_entered`, `rent_refused`, `books_closed`,
  `changes_listed`, and the upgrade rehearsal); tests of unit 2 made to
  the rule (`closed_period_exception_tests.rs`, `corrections.rs`);
  `xtask/src/measure_imports.rs` (`--closed`, `measure_closing`,
  `apart_text`, `measure_exceptions`); `scripts/revert_specs/closed_periods.json`
  (CP-R41 to CP-R47; CP-R25, CP-R26, CP-R42 and CP-R43 anchored again); README (*Closing the
  books*: *Between servers*, the same second), CHANGELOG, OPERATIONS (*To
  0.12.0*, *Sizing*), RELEASE, CLAUDE.md, the plan. With it, unit 2's
  hash in this log, and the index.
- **With 0.11.0's binary:** the upgrade rehearsal, now with the books
  closed, and the new mixed-version test pass. The rehearsal first
  failed: Cheques 7, 8 and 9, written in the second before the close,
  were listed. That led to the change of rule above.
- **Measured** (`cargo xtask measure-imports --entries 0 --existing 50000
  --closed 5000`, release build, three runs, alike): a write 5.8 to
  5.9 ms with the books open and 5.9 ms closed (median of 200 each); a
  refusal 0.8 to 1.6 ms; `setClosingDate` 0.01 s; the count, a first and
  a last page of 100 0.02 s each; all 5,000 rows 0.08 s. Memory 471 to
  472 MiB at boot, 497 to 499 MiB restarted with the 5,000 typed. With
  `--closed 50000` (one run): the count and a page of 100 0.11 s, a page
  of 10,000 0.24 s, 948 MiB restarted on 100,000 entries.
- **Review:** an independent read found nothing that breaks the books.
  Taken from it:
  - **Moderate:** the tie-break compared the change's clock with the
    move's order, which a typed move with a large `closing-order` pushes
    past the clocks for every later move: a November entry written in a
    reopening's second, by a server that held it, would have been listed.
    The move's own clock is compared now, its order only when it has
    none (CP-R44).
  - The pre-filter tried a move of the same second both ways, which
    misses a clock between two moves made in one second; it now takes the
    latest date any clock could give (CP-R45).
  - The three-server test had no second between A's close and C's
    writes, and C, holding what A did, writes at the move's clock: it
    sleeps a second now.
  - The clocks of a first version and of an open had no check
    (CP-R46, CP-R47, by a ledger test of two servers in one second), nor
    the boundary of equal clocks (CP-R42 now does).
  - The plan's *Risks* say a record typed into two servers' files alike
    can be listed differently, as each stamps its own clock; *Alternatives
    rejected* says order decides within a second.
  - OPERATIONS and the tool's usage said the typed entries were as a
    server apart would have written them; the node takes them as its own,
    with clocks past the close, and they say so.
  - The module doc of `closed_period.rs`, and the model's accessors used
    for a record's clock.
  No second read was made of these.
- **Known and left:**
  - A write apart in a move's very second can read as before it or after.
  - Everything runs on one machine, on loopback, and "apart" is a server
    stopped (RELEASE).
  - The measurement's restart, with `--closed`, includes taking the typed
    entries, so its boot time isn't comparable with earlier units'.
  - The test with 0.11.0's binary runs only where the binary is given.
  - **Found, not fixed:** 018's `a_match_is_the_companys_on_every_server`
    failed once in the gate: A and C held the same current version and
    the same history, but C didn't count it among the entries from the
    bank (`journalPage(fromBank: true)` total 0 against 1). A derived
    index that depends on the order records came in, it seems; nothing of
    023 touches it. Run alone three times, and in the gates before and
    after, it passed. To look into with the 0.11.0 carry-overs.
- **Gate:** passed, 2,128 tests, on the code as fixed after the review.
  Of the runs before it: one failed on the port-pick flake (018 unit 5:
  `no free UDP port`, in `ledger join` of the new three-server test), one
  passed (2,126 tests, before the review's fixes), and one, after them,
  failed in 018's `a_match_is_the_companys_on_every_server` (below).
- **Revert checks:** 23 of 23 bite after the review's fixes (CP-R25 to
  CP-R47); every anchor occurs once (`--check-all`, 1,499 checks). The
  three shipped-binary tests pass with 0.11.0's binary after them too.
- **Commit:** 0025f06 (on 9955ac8)
