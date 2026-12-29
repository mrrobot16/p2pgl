# Log: statement rows across uploads

## 2026-12-23 — One unit: the bank's id, and the mark across uploads

- **What changed:** a statement's row with a bank's id the account has is
  skipped only where it says the same date, amount and currency, and a
  statement's row like another upload's row is marked a possible
  duplicate (`plan.md`, *As built*). Files:
  `crates/gl-node/src/bank_inbox.rs` (the record's `date`, `amount`,
  `currency`, `met`); `statement_inbox.rs` (the rule for a bank's id);
  `graphql/possible_duplicates.rs` (the mark, and its first tests of its
  own); `graphql/bank_inbox.rs`, `statements.rs`, `mutation.rs` (what a
  waiting row carries; the descriptions); `statement_tests.rs`,
  `bank_matching_tests.rs`, `tests/shipped_binary.rs`;
  `scripts/revert_specs/statement_rows.json` (new), `imports.json`,
  `match_bank.json`; README, CHANGELOG (*Breaking*, *Added*), OPERATIONS
  (*To 0.12.0*, *Sizing*), the schema. With it, 020 marked done in the
  index, with unit 3's hash.
- **Gate:** passed, 2,098 tests, on the code as fixed after both reads.
- **Revert checks:** 18 of 18 bite (`statement_rows.json`, SR-R1 to
  SR-R18), each by a failing test. Nine older checks were anchored on
  lines this unit changed, and bite again, 9 of 9 (`imports.json`:
  IM-R117, R119, R121, R122, R125, R127, R128, R130; `match_bank.json`:
  MB-R47). Every anchor occurs once (1,406 checks in 27 files).
- **With 0.11.0's binary:** the rehearsal passes. 0.11.0 takes a row with
  a bank's id; on this release the day listed anew gives that id to
  another payment, and both rows are taken and marked, read from
  0.11.0's file; 0.11.0 reads the statements' file this release wrote;
  and a statement sent again afterwards adds nothing. One run stopped at
  the port a company's mesh is given being taken (the flake known since
  018 unit 5) and passed when run again.
- **Measured** (`cargo xtask measure-imports --entries 0 --statement-rows
  25000`, release build, against 0.11.0's binary): an upload of 5,000
  rows 0.21 s (0.20 s), a booking call 0.91 s (0.88 s), a page of Pending
  with its possible duplicates 0.05 s (0.03 s), the statements' file
  6.1 MiB (4.7 MiB): about 60 bytes more a row.
- **Review:** two independent reads. The first found the unit not ready:
  - Two of a bank feed's rows alike were marked for each other: the new
    case didn't ask that both rows be a statement's. Fixed (SR-R12).
  - 018's transfer test failed, and I had not run it: only the
    statements' and the inbox's tests were run before the read. The
    whole of gl-node's tests ran after every change from then on.
  - A line a row was matched to was compared by its entry's date, so the
    same payment in another upload's row of the bank's day went
    unmarked, and a row of the entry's day was marked. A matched line is
    compared by the bank's date now (SR-R13).
  - A row of 0.11.0's file that still waited was asked what it said at
    each upload and nothing was kept, so once booked it agreed with any
    row of its id. What it says is kept by the account's next upload now
    (SR-R3, SR-R17).
  - Three of the checks anchored again no longer proved anything. Each
    is held by a test that fails with it now; IM-R125 by a bank feed's
    rows.
  - The entry booked from a row met was looked for in the books once a
    row: once a page now.
  The second confirmed those and found:
  - A row can be matched to an entry of any date, and the first fix read
    ten days either side. The entries with a matched line are gone
    through whatever their dates now (SR-R14).
  - After 0.11.0 has run on the file again, a row booked by then has
    nothing kept beside one that waits, and was taken before the one
    that says the same. The one that says the same is looked for first
    (SR-R16).
  - The row met could be named beside something alike, a row and an
    entry of two payments. It is named only where nothing is alike
    (SR-R18).
  No third read was made.
- **Known and left:**
  - A row uploaded before 0.12.0 and booked before the account's first
    upload after the upgrade is known by its id alone: a later row of
    that id that says something else is skipped, as on 0.11.0, unless
    another row of the id says the same. The same after going back to
    0.11.0 without the backup, for rows booked by then.
  - A payment that repeats on one day, in two uploads that share no row,
    is marked though it is another payment.
  - A row names the first row alike: of three uploads alike, the third
    may name the first while the first names the second.
  - The row met is the first the account had under the id. Ignored, or
    its upload taken back out, it is named no more, though other rows of
    the id may wait. A row of zero is never marked.
  - A bank feed's row is now held against an entry matched to a row by
    that row's date too. Matching is new in this release, so nothing
    released changes.
  - The mesh port flake above: cause known (a port picked, then taken
    before it is bound), not fixed here.
  - Not asked now by the UI session: a cheque's number on a row, and a
    statement's ending balance from its file.
- **Departures from the plan:** a matched line compared by the bank's
  date; what a row of 0.11.0's said kept at the next upload; the row met
  named only where nothing is alike. Each is in *As built*.
- **Commit:** 2e7fd80 (on 689585a)
