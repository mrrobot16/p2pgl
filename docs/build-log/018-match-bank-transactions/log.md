# Log: matching a bank row to an entry in the books

## 2026-12-18 — Unit 1: the rule and a match

- **What changed:** `matchBankTransactions` matches a row waiting in the
  bank inbox, a bank feed's or a statement's, to an entry the books have
  (`plan.md`, *Order of work*, 1). The entry's new version has the row's
  link, and the line the row is has what says so and what the bank said, in
  keys of the node's own. The books have one rule for which lines are a
  bank's, and what took the first line for it reads that rule. Files:
  `crates/ledger/src/corrections.rs` (`BANK_LINE_KEYS`, `bank_lines`,
  `bank_row`, the kinds `Matched` and `Unmatched`),
  `service/correcting.rs` (`match_bank_rows_staged`, `keeps_the_bank_line`,
  `keep_keys`), `access_record.rs`, `service/reconcile.rs`,
  `service/error.rs`; `crates/gl-node/src/graphql/bank_matching.rs` (new),
  `bank_returns.rs`, `corrections.rs`, `plaid.rs`, `query.rs`,
  `register.rs`, `types.rs`, `mutation.rs`; README, CHANGELOG,
  `docs/OPERATIONS.md` (*To 0.12.0*), the schema, Insomnia.
- **As built:**
  - The line keys are the node's (`is_node_key`): a client's entry with one
    is refused, a typed line's too, and an import leaves them off. An edit
    keeps them on a line whose account and amount stay, and is refused if a
    bank line's account, amount or keys would change, or a bank link.
  - An entry booked from the bank is judged as before: its first line, its
    date. A matched line may be anywhere, and an entry with only matched
    lines keeps a date of its own, which an edit may change.
  - A match is one edit, made on the server that has the row, with the
    inbox held as booking holds it. The row leaves the inbox once the edit
    is written. Sent again, a match answers the entry as it is.
  - A deleted matched entry's row goes back from what its line says: the
    bank's date, description and payee, on the line's account. What a bank
    sends again is compared with the bank's date for the row, not the
    entry's.
- **Departures from the plan:**
  - No `Posting.bankRow`. With its fields `finishImport` would offer 66
    fields and `entryHistory` 64, over the 63 a heavy field's weight covers
    (the gate's own test). A matched line's keys are in `Posting.metadata`,
    which the API already gives, with `bankLine` true. The UI session is
    told.
  - The possible-duplicate mark still takes the first line for the bank's:
    unit 3, with the transfers, as planned. So is `booked_on_page`'s read
    of a deleted entry, with unit 2's deletes.
- **Gate:** passed, 2,051 tests. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed.
- **Revert checks:** `scripts/revert_specs/match_bank.json`, MB-R1 to
  MB-R20, and six whose code this unit moved, re-anchored: CO-R98, CO-R99
  and CO-R102 (`corrections.json`), WU-R327 to WU-R329
  (`web_ui_api.json`). The unit was committed with the first twelve run,
  each biting; all 26 ran with unit 1b, and bite.
- **Review:** it ran after the commit. What it found is unit 1b.

- **Known and left, for the units named:**
  - Nothing takes a match off but a delete (unit 2).
  - A match that loses to another server's edit of the same version leaves
    its row out of the inbox (unit 2).
  - A row put back by a delete can be matched to another entry; the
    deleted entry restored then has its link too (unit 2).
  - A delete of an entry with two rows answers one `bankOutcome` (unit 3).
- **Before it:** the intent and plan, approved 2026-12-18, with the UI
  session's answers.
- **Commit:** 0366088 (on fe5eeea)

## 2026-12-21 — Unit 1b: what the review of unit 1 found

- **What changed:** unit 1 was committed while its review ran; what the
  review found is mended here. An entry takes one bank row for now: a
  match to an entry that has one, booked or matched, answers
  `ALREADY_HAS_A_BANK_ROW`. The refusals a match answers are named as the
  code gives them. Files: `crates/gl-node/src/graphql/bank_matching.rs`,
  `bank_inbox.rs`, `mutation.rs`, `types.rs` (their words), `me.rs` (the
  inbox's fields, in the tests); README, CHANGELOG, the schema, `plan.md`.
- **Review of unit 1:** an independent read found the rule right where it
  is used: an entry booked from the bank judged as before; no edit, batch,
  undo, void or restore dropping, moving or doubling a line's keys; a lost
  mark refused, not taken for a booked row; the locks taken in booking's
  order; no row lost or matched twice in a call; each revert failing its
  test. It found, and these are mended:
  - *An entry could take two rows, and nothing after it knew two.* The
    ledger's rule allows a row on each of a transfer's lines, and the API
    passed that on. But a delete puts back one row of each kind, a restore
    takes one out, and booking a row again refuses an entry with another
    link. So a second row of the same kind was lost by a delete, and one of
    another kind could not be booked again. The API refuses a second row
    until unit 3 builds those (MB-R21). The ledger's rule stays.
  - *The codes were not the code's:* `NOT_FOUND` for `NO_SUCH_TRANSACTION`,
    and `DELETED`, which a deleted entry answers as `NOT_CURRENT`. Said as
    they are, in the schema, the README and the plan; the test names the
    code where it only looked for one.
  - *Four keys became the node's with no word:* a line typed with
    `bank-date`, say, is refused now, and the node drops such a key where
    it writes an entry again. CHANGELOG, *Breaking*.
  - A call that matched only a bank feed's rows wrote no line to the log.
  - Words: `Posting.bankLine` on a booked entry's payee and narration; the
    plan's own leftovers (`Posting.bankRow`, the function names, the curl
    pages); a test's comment that claimed more than the test showed.
- **For unit 2,** from the same review:
  - A deleted matched entry's row, booked from Pending, continues that
    entry (`POSTED_AGAIN`), as a booked entry's does: the cheque entry
    comes back as an entry booked from the bank. To decide.
  - A row put back by a delete, matched to another entry, and the deleted
    entry then restored: two entries with one link. A restore must refuse,
    or leave the match off.
  - `booked_on_page` reads a deleted entry's first line and date, so one
    whose row can't go back yet shows a bank change that isn't one.
  - Where an entry has two rows: `bank_standing`, `restored` and `deleted`
    take the first of each kind (unit 3).
- **Gate:** passed, 2,051 tests. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed.
- **Revert checks:** `match_bank.json`, 21 of 21 bite: unit 1's twenty and
  MB-R21, this unit's. The six unit 1 moved bite too (CO-R98, CO-R99,
  CO-R102; WU-R327 to WU-R329). No second review was run on this unit.

- **Departures from the plan:** an entry takes one row until unit 3, where
  the plan had a second row possible from unit 1.
- **Also in this commit:** this log, with unit 1's entry and its commit.
- **Commit:** 5e72a15 (on 0366088), with unit 2: the two were made one
  commit (unit 1b was c07fb63 before that).

## 2026-12-21 — Unit 2: a row back

- **What changed:** `unmatchBankTransactions` takes a match off an entry,
  on any server, and the row waits in the bank inbox again as the bank
  sent it. A row whose match lost to another server's edit of the same
  version goes back too. A row that was matched, booked from the inbox
  later, is a new entry; a deleted entry restored while another entry has
  its bank row comes back without it (`plan.md`, *Unit 2, as built* and
  *Decided for unit 2*). Files: `crates/ledger/src/service/correcting.rs`
  (`unmatch_bank_rows_staged`, `leave_bank_row`, `restore_one`),
  `read_model.rs` (`matched_versions`, `has_link`), `service/error.rs`;
  `crates/gl-node/src/graphql/bank_matching.rs`, `bank_returns.rs`
  (`left_by_matches`), `bank_inbox.rs` (`classify_one`, `booked_on_page`),
  `plaid.rs` (`held_by_link`), `mutation.rs`; README, CHANGELOG,
  `docs/OPERATIONS.md`, the schema, Insomnia.
- **Decided (maintainer, 2026-12-21):** the two rules above; and
  `journalPage(voided: true)`, asked by the UI session, is in 0.12.0 as a
  unit of its own after this one.
- **As built:**
  - An unmatch is an edit that takes the link and the line's keys off.
    Nothing else says it. The server with the row finds it in the books.
  - One rule for every row that is off its entry: the versions a row was
    matched to are listed; one that isn't current, whose entry's current
    version lacks the row, puts the row back, unless another entry has
    it. An entry deleted with the row on it is the delete's to put back,
    as before. Each is noted once nothing is left to do for it.
  - A refused unmatch answers as a delete does: `BANK_NOT_CONNECTED` where
    the row could go nowhere, the entry's version now with `NOT_CURRENT`.
- **The UI session asked,** and tests answer: a matched entry deleted with
  `excludeFromInbox` has its row among the ignored; what the bank does to
  a matched row shows on the entry and its register row; a row the bank
  withdrew doesn't go back.
- **Gate:** passed, 2,058 tests. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed. One test was added after it
  (below): it, its check, fmt and gl-node's clippy were run then.
- **Revert checks:** `match_bank.json`, 39 of 39 bite: the 21 of units 1
  and 1b, and MB-R22 to MB-R39, this unit's. MB-R34 didn't at first: after
  the review's change to what is noted, the test it ran no longer reached
  the rule it undoes (a row another entry has isn't put back). It has a
  test of its own now, and bites. Moved by this unit and re-anchored, and
  biting: CO-R93 and CO-R127 (`corrections.json`), BI-R19
  (`bank_inbox.json`).
- **Review:** an independent read walked a dozen orders of match, edit,
  unmatch, delete, restore and booking on the server with the row, and
  found no row lost and none put back twice. It found, and these are
  mended:
  - Versions of entries deleted with their row were looked at again at
    every read of the inbox, each costing its entry's history. One is
    noted once its delete is handled.
  - A refused unmatch didn't say the entry's version now, as a delete
    does.
  - No test for three things the unit built: an unmatch refused where the
    row could go nowhere, and its other answers (MB-R36 to MB-R38); a
    deleted matched entry compared by the bank's date (MB-R39); a row
    booked again continuing the entry booked from it, where a matched
    version of another entry has its link too (MB-R35).
  - Words: when an unmatch sent again is known for one; what `IN_INBOX`
    promises for a bank feed's row; the plan's "handled once".
  It also found the first of the things known and left, below.

- **Known and left:**
  - *A match that lost can come back.* Server A matches; B, not knowing,
    edits the version the match was made from, later, and then deletes its
    own edit. If A reads its inbox between B's edit and B's delete, the row
    goes back and may be booked as a new entry; B's delete then leaves A's
    match current again, and two entries have the row. Booking the row
    while it still waits answers `ALREADY_BOOKED` and mends it; once it is
    booked nothing does. It needs three changes in that order across two
    servers that haven't synced. For unit 5, with the several servers.
  - A restore made on a server that hasn't yet heard of the row's new
    entry keeps the row, and two entries have it.
  - A row that waits for its account to be mapped, or for room, is looked
    for in the journal at every read of the inbox.
  - An entry takes one bank row (unit 1b): a second, and all that knows
    two, is unit 3.
- **Departures from the plan:** none.
- **Also in this commit:** unit 1b, made one commit with this unit.
- **Commit:** 5e72a15 (on 0366088)
