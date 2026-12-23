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

## 2026-12-22 — Unit 3: transfers

- **What changed:** an entry between two bank accounts takes the row each
  account's bank shows, each on its own line, so does an entry booked from
  one of them; and what comes after a match knows several rows
  (`plan.md`, *Unit 3, as built*). A delete puts every row back and says
  where each went (`TransactionDeletion.bankOutcomes`); a restore takes
  each out; a booked entry is continued without the rows that were only
  matched to it; the possible-duplicate mark reads the books' one rule.
  Files: `crates/gl-node/src/graphql/bank_matching.rs` (the limit of unit
  1b taken off, one call naming an entry twice), `bank_returns.rs`
  (`deleted`, `find`, `restored`), `corrections.rs` (`bank_standing`,
  `delete_transactions`), `possible_duplicates.rs`;
  `crates/ledger/src/service/correcting.rs` (`post_again_staged`); README,
  CHANGELOG, the schema.
- **As built:**
  - A delete's rows are noted one by one where an entry has several of an
    inbox, by the version deleted: one put back doesn't settle another
    that waits for its account or for room, and the delete is settled once
    all are. An entry with one row is handled as before.
  - `bankOutcome` is the one of `bankOutcomes` that leaves most to do:
    `WAITING_FOR_BANK_SERVER`, then `IN_INBOX`, `EXCLUDED`,
    `REMOVED_BY_BANK`. For an entry with one row it is what it was.
  - The delete was written again over an entry's rows, and 16 older checks
    whose code that moved were anchored again.
- **Gate:** passed, 2,063 tests, on the second run. The first failed one
  test, `a_company_started_over_leaves_its_other_server_until_invited_or_restored`:
  its node found the port the test had picked for it taken (`Address
  already in use`), as once in 017. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed.
- **Revert checks:** 47 of 47 bite. `match_bank.json`: MB-R40 to MB-R51,
  this unit's twelve, and the 22 of units 1 and 2 on the node's side,
  which this unit's code runs under or moved (MB-R20 and MB-R22 anchored
  again; MB-R21 retired with the limit it held). Anchored again,
  and biting: CO-R53, R91, R103, R104, R113, R116, R129 and R130
  (`corrections.json`); IM-R108, R109, R114, R125 and R130
  (`imports.json`). The sixteen anchored in the ledger (MB-R1 to R10, R24
  to R29) weren't run again: this unit changes none of their code.
- **Review:** an independent read found an entry with one row handled as
  before in every changed function, and two rows put back, restored and
  excluded rightly on one server. It found, and these are mended:
  - *A row put back twice.* Each row of a deleted entry was noted under
    the delete's id. Another server's delete of the same version, arriving
    after one row was back and booked, changed which id that was, and the
    row went back again. The note names the version now (MB-R48).
  - No test had one row back while the other waited, which is what the
    notes are for: a test of its own now, with the passes one by one
    (MB-R49, MB-R50).
  - A call sent again after one of its two rows was matched answered
    `NOT_CURRENT` for the other (MB-R51).
  - Words: a transfer's lines "on a bank account"; the possible-duplicate
    rule's own account of itself; two tests' comments.
  No second read was made of these.

- **Known and left:**
  - `Transaction.bankChange` and a register row's show what the bank did
    to one of an entry's rows: for a transfer with a bank feed's row on
    each account, the first of them changed. For unit 5.
  - Three cases answer otherwise than before, each an entry no call makes:
    one with a typed `plaid-` link and a `bankfile-` one, none marked (its
    delete is refused where no bank maps its first line's account); one
    with two typed `plaid-` links (both go back, where one did); one from
    the bank with no lines (deleted, with no outcome).
  - What units 2's log left: a match that lost coming back, and a restore
    on a server that hasn't heard the row moved.
- **Departures from the plan:** `bankOutcomes` is on `deleteTransactions`
  alone. The plan, and what the UI session was told, had it wherever
  `bankOutcome` is, naming a batch's deletes: those answer no
  `bankOutcome`, so there is nothing to list beside.
- **Also in this commit:** in 011's log and the index, the commit of its
  unit 29.
- **Commit:** f38493f (on 3f34904)

## 2026-12-22 — Unit 4: suggestions

- **What changed:** Pending says which entries a waiting row may be, and
  a search finds the others (`plan.md`, *Unit 4, as built*).
  `InboxEntry.suggestedMatches`: up to three entries the row could be
  matched to, dated within ten days of it, the nearest first.
  `bankInbox(suggested: true)`: the rows that have one, with their total.
  `bankMatchCandidates(transactionId, from, to, search, first, offset)`:
  every entry the row could be matched to, of any date, with a write key.
  Files: `crates/ledger/src/corrections.rs` (`matching_line`, the rule the
  match had inline, which `correcting.rs` now calls);
  `crates/gl-node/src/graphql/match_candidates.rs` (new: `suggested`,
  `candidates`), `bank_inbox.rs` (the field, the filter),
  `bank_matching.rs` (`MatchCandidate`, `bank_match_candidates`),
  `query.rs`, `access_control.rs`; README, CHANGELOG, the schema, Insomnia.
- **As built:**
  - One rule says a row can be matched to an entry, and the match and the
    suggestions both read it: what is suggested is what a match takes.
  - The books are read once for a page's suggestions, the entries dated
    within the days its rows span and ten either side; with `suggested`,
    once for every row asked for. What the filter keeps and what is shown
    come from the same read.
  - Of two entries as many days from the row, the earlier comes first. An
    entry with two lines alike is offered once, on the first free one.
- **Gate:** passed, 2,064 tests, on the second run. The first failed one
  test, `a_small_answer_and_health_stay_plain`, and by this unit: it asked
  for the operator's `allowedFields` as an answer under 1 KiB, which the
  new field took past 1 KiB, where an answer is compressed. The node did
  as it should; the test now asks for sixteen small answers, a size that
  doesn't grow with the API. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed.

- **Revert checks:** 48 of 48 bite. `match_bank.json`: MB-R52 to MB-R67, this
  unit's sixteen, and MB-R1 to MB-R17, the rule and the match, whose code
  this unit moved or runs under (MB-R1 and MB-R2 anchored again in
  `matching_line`, MB-R2 run by this unit's test too; MB-R17 anchored
  again). Anchored again where a line they name moved, and biting: IM-R84
  (`imports.json`), WU-R134 (`web_ui_api.json`), BI-R8
  (`bank_inbox.json`), CO-R97 (`corrections.json`). Run again because the
  inbox's read changed under them, and biting: the possible-duplicate
  checks IM-R116, R117, R121, R122 and R124 to R128, R130. WU-R114, which
  the mended test holds, bites.

- **Review:** an independent read found the rule moved into the ledger
  exactly as the match had it, the totals right for every filter, no key
  below a write key reaching any of it, and nothing that breaks. It
  found, and these are mended:
  - *An entry shown as it was.* With `suggested` and `suggestedMatches`
    both asked for, the books were read twice, and an entry changed in
    between was shown by a version no longer current. One read now.
    Mending it, the read was at first still held when the books were read
    again for `possibleDuplicate`, which a waiting writer would have
    stopped; the compiler's lint refused the line, and the read is let go
    by name.
  - Tests there weren't: the tenth day and the eleventh, a later row's
    days (MB-R63, MB-R64), an entry with two lines alike (MB-R65), a
    candidate's and a suggestion's lines (MB-R66, MB-R67), a row of an
    account not mapped, an ignored row.
  - Words: the README and the plan said the suggestions are worked out
    for the page, which isn't so with `suggested`.
  No second read was made of these.
- **Known and left:**
  - A row still waiting whose link an entry already has (its leaving the
    inbox failed to be written) is suggested entries, and a match then
    answers `ALREADY_BOOKED` and takes it out.
  - The cost of a page on large books is measured in unit 5.
  - What units 2 and 3 left.
- **Departures from the plan:** a suggestion is a `MatchCandidate`, not a
  `Transaction`, which the plan and the UI session had: with a
  `Transaction` `bankInbox` would offer 71 fields, over the 63 a heavy
  field's weight covers (`everything_a_field_offers_fits_its_weight`).
  The type has what the UI session said Pending shows, and `line`.
- **Commit:** 9251cb2 (on f38493f)

## 2026-12-22 — Unit 5: several servers, the upgrade from 0.11.0, measured

- **What changed:** matching is shown to be the company's between three
  real servers, rehearsed across the upgrade from 0.11.0, and measured on
  large books (`plan.md`, *Unit 5, as built*). Files:
  `crates/gl-node/tests/shipped_binary.rs` (the three servers; the
  rehearsal with a match); `crates/ledger/src/service/authoring.rs` (a
  record's tags and links sorted when written);
  `crates/gl-node/src/graphql/bank_matching.rs` (an unmatch's answer where
  another entry has the row); `xtask/src/measure_imports.rs`
  (`--pending-rows`); README, CHANGELOG, OPERATIONS (*To 0.12.0*,
  *Sizing*), the schema.
- **Found by the three servers:** a transfer's two bank links were in the
  order matched on the server that matched and sorted on the others, one
  record answered two ways until that server restarted. Any entry sent
  with its tags or links out of order was so. A record the API writes is
  now sorted as the file has it. The txid, the signature and every
  comparison of two entries were already of the sorted form.
- **Measured** (`cargo xtask measure-imports --entries 0 --existing 50000
  --pending-rows 5000`, the release build, 10 cores, one run): booted in
  2.3 s with 467 MiB; a page of 200 rows 0.01 s plain and 0.02 s with its
  600 suggestions; 1,000 rows 0.08 s; `suggested: true`, all 5,000 rows
  having one, 0.04 s; a row's 100 candidates 0.01 s, searched too; one
  call of 200 rows 0.88 s, 106 matched and 94 refused as their entry had
  gone to a row alike; memory at its highest 497 MiB.
- **Gate:** passed, 2,068 tests, on the first run. The upgrade rehearsal
  (`shipped_binary`, `an_upgrade`) passed from 0.11.0's binary, which is
  the previous release from now on.

- **Revert checks:** 9 of 9 bite. `match_bank.json`: MB-R68 (the sort), MB-R69
  (a line written without its amount) and MB-R70 (the unmatch's answer),
  this unit's; MB-R30 by its two tests and by the three servers' test;
  MB-R34 to MB-R38, whose code the unmatch's answer runs beside (MB-R38
  anchored again).

- **Review:** an independent read found the sort safe: the txid and the
  signature don't see the order, every comparison of entries is of sorted
  or unordered links, nothing reads a link by its place but `bankChange`,
  and every record the node writes passes the one place. It found no
  racy assertion in the three servers' test. It found, and these are
  mended:
  - *An unmatch said its row went back when another entry had it.* On the
    bank's server it answered `IN_INBOX`, and `WAITING_FOR_BANK_SERVER`
    for a statement's row, though nothing goes back. It answers no
    `bankOutcome` now (MB-R70). The code was unit 2's; this unit's README
    sends a person down that path.
  - The docs said 200 rows were matched in 0.9 s: 106 were. They said tags
    and links are sorted for every entry: for those the API writes. They
    said `bankChange` shows the first row that changed: the one whose link
    sorts first. They said the balances are the same on 0.11.0, where the
    rehearsal compared one account: it compares the bank account's too.
  - MB-R69's name said more than it shows, and the three servers' test
    named the wrong step for MB-R30.
  No second read was made of these.
- **Known and left:**
  - *One row on two entries,* by changes on two servers that hadn't
    synced (README, *Between servers*): the node writes nothing by itself,
    and a person deletes the entry too many or takes the match off. An
    open question for the maintainer: whether the bank's server should
    take such a match off by itself.
  - An entry typed into the `.bean` with its tags or links out of order
    is answered as typed by its own server until it restarts, and sorted
    by the others: the sort is where the API writes, not where the file
    is read.
  - `bankChange` on a transfer with two of a bank feed's rows shows one
    row's change. A list would take `entryHistory` past the 63 fields.
  - The rehearsal no longer sends again an entry written without a time,
    which only 0.10.0 wrote; the unit tests of 011 unit 26 hold that.
  - The three servers' test shows the links' order only when the two row
    ids happen to sort the other way, about one run in two; the unit test
    `a_records_tags_and_links_are_held_as_the_file_has_them` holds it.
- **Departures from the plan:** none in what was planned. Beyond it: the
  sort, and the unmatch's answer.
- **Commit:** 7dd3453 (on 9251cb2), one commit with unit 6

## 2026-12-22 — Unit 6: a candidate's own keys

- **What changed:** `MatchCandidate.metadata`, the entry's own keys as
  `Transaction.metadata` gives them, on `suggestedMatches` and
  `bankMatchCandidates` (`plan.md`, *Unit 6, as built*). Asked by the UI
  session, which names a suggestion by the entry's `ui-type` and `ui-ref`
  keys. Files: `crates/gl-node/src/graphql/bank_matching.rs` (the field,
  filled by `shown_metadata`, as `Transaction.metadata` is);
  `bank_matching_tests.rs` (`a_candidate_carries_its_entrys_keys`);
  README, CHANGELOG, the schema, the Insomnia request.
- **Its weight:** `bankInbox` offers 53 fields (50 before),
  `bankMatchCandidates` 26 (23).
- **Gate:** passed, 2,069 tests, on the first run; run again after the
  review's two changes, and passed, 2,069. The upgrade rehearsal wasn't
  run: the unit reads, and writes nothing.
- **Revert checks:** 3 of 3 bite: MB-R71 (a candidate's own keys never
  given), new, and MB-R66 and MB-R67 beside it.
- **Review:** an independent read of the diff found the code right: the
  keys are `Transaction.metadata`'s, by the same function; a key that
  reads the inbox could already read them; the weights are as said; the
  keys are copied for every candidate whether asked for or not, which at
  3,000 candidates is under a millisecond, so no look-ahead. Two changes
  came of it: the CHANGELOG's unit 4 entry listed a candidate's fields
  without `metadata`, and the test said the lines' keys stay on the lines
  without asserting it (it asserts it now). No second read was made of
  these.
- **Known and left:** nothing of this unit's. What unit 5 left stands.
- **Departures from the plan:** the unit isn't in the plan's order of
  work; it was asked after unit 5.
- **Commit:** 7dd3453 (on 9251cb2), one commit with unit 5
