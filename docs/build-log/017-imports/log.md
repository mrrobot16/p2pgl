# Log: importing transactions from files

Status: in progress.

One entry per commit-sized unit, newest last, written when the unit is ready
to commit. The commit hash is filled in once the maintainer has committed.

## 2026-12-16 — Unit 1: new entries in a batch

- **What changed:** `changeTransactions` takes `add`, a new entry. A batch
  lists what it entered as `ADDED`, and its undo deletes them. An entry the
  books already have is passed over, copy for copy, and said
  (`passedOver`): the same date, payee, narration and lines, whatever its
  notes, by what it ever was (`hash::own_digest`,
  `ReadModel::entries_alike`). It is the rule every import will use. Files: `crates/ledger/src/hash.rs`, `corrections.rs`,
  `read_model.rs`, `service/correcting.rs`;
  `crates/gl-node/src/graphql/batches.rs`, `corrections.rs`, `mutation.rs`;
  README, CHANGELOG, the schema.
- **Gate:** `scripts/gate.sh` — 2015 passed, 0 failed, 0 ignored, and the upgrade
  rehearsal from 0.10.0. After it one test's inputs changed (below); that
  test and its crate's clippy pass.
- **Revert checks:** `scripts/revert_specs/void_restore_batches.json` —
  VR-R93 to VR-R106, 14 in all, each bites; so do the 14 of 016's
  whose code moved, and WU-R298. One of those, VR-R69, caught nothing at
  first: the retry's count rule stopped the same case, so its test now
  sends every change of one batch and one of another.
- **Review:** two gaps against the maintainer's rule, both fixed. An
  imported entry categorised or edited since was entered again by the same
  file: an entry now counts by what it ever was, and by the transaction
  alone, not its notes. Two rows alike in one file became one entry: they
  are now counted, copy for copy, and the second says which it is (`copy`).
  Also from it: what is passed over is said (`passedOver`); a new entry
  beside a change of the same transaction is refused; and the retry rule
  names a batch only for entries that batch entered.
- **Departures from the plan:** a thirteenth node key, `copy`, and
  `BatchOutcome.passedOver` (`plan.md`, *Unit 1, as built*). The 2,000 of an
  approval comes with unit 2.
- **Also in this commit:** the intent and plan of 017, and the hash of 011's
  unit 27.
- **Commit:** a63181a (on bdd1012)

## 2026-12-16 — Unit 2: the review list, with Beancount files

- **What changed:** a `.bean` file is sent in parts (`beginImport`,
  `addToImport`, `finishImport`), read by the node and staged, all or none,
  with nothing written to the books. `stagedImports` and `stagedImport` list
  what waits; `approveImport` writes entries as one batch, with the accounts
  the file opens; `discardImport` drops them. Files:
  `crates/ledger/src/import.rs` (new), `service/importing.rs` (new),
  `service/correcting.rs`, `service/opening.rs`;
  `crates/gl-node/src/import_store.rs` (new), `graphql/imports.rs` (new),
  `mutation.rs`, `query.rs`; README, CHANGELOG, `docs/OPERATIONS.md`, the
  schema, curl and Insomnia.
- **Gate:** passed, 2,025 tests. The run before it failed one test that
  has nothing of the imports, `a_company_started_over_leaves_its_other_server_until_invited_or_restored`:
  its second server found its port taken (`Address already in use`); it
  passed in the run before that and in this one. The upgrade rehearsal from
  0.10.0 (`shipped_binary`, `an_upgrade`) passed.
- **Revert checks:** `scripts/revert_specs/imports.json` — 40 of 40 bite
  (IM-R1 to IM-R41, no R5). IM-R39 didn't at first: two finishes in one
  test never ran at once, so the test now holds the lock itself and sees
  the finish wait. The 17 batch checks whose code this unit moved
  (`void_restore_batches.json`: VR-R45, R47, R57, R93 to R106) bite too.
- **Review:** an independent read of the diff found two important things
  and several smaller ones. Fixed here, each with a test and a check:
  - *A node's own file was imported wrongly.* Its reversals lost their keys
    and were entered as plain entries, so a deleted entry was taken off
    twice. A record of a correction now refuses the file, with its line
    (IM-R26, IM-R34).
  - *Two calls at once wrote over each other's marks.* A doubled approval
    showed its entries as skipped and lost its batch; an import dropped
    during an approval came back without its entries. One lock a ledger's
    imports now (IM-R33, IM-R36, IM-R39, IM-R41).
  - A file that opened an account twice staged, and then could never be
    approved (IM-R21, IM-R24).
  - `beginImport`, `addToImport` and `discardImport` had no weight, and
    nothing limited how many imports a ledger held (IM-R29, IM-R30).
  - A failure to note an approval on its import was answered as a failure
    of the approval, with subscribers and peers not told (IM-R40).
  - The files were written with default modes and no sync, and read
    without the checked open (IM-R27, IM-R28).
  - An indented line after a blank line was passed over without a word
    (IM-R19). The limit on entries was applied after the whole file was
    read (IM-R20).
  - `finishImport` again after a lost answer found no import (IM-R35). An
    import being sent couldn't be dropped (IM-R31). What a crash left was
    never cleared (IM-R32, IM-R38). An entry that couldn't be read back was
    left off its page without a word: staging now judges the entry as read
    back, and a page that can't read one says so.
  - Docs that said more than the code did: *as `appendTransaction` would*,
    *each with its line*, *opened with the first approval*, the start-over
    note in OPERATIONS, *written as the bank inbox is*.
- **Known and left:**
  - A `plaid-` link in a file is kept, so the entry is a bank-feed entry:
    where that bank isn't connected it can't be deleted, nor its batch
    undone. To decide with unit 4.
  - The books' own later `open` refuses a file's earlier entries; the
    person moves it back with `openAccountEarlier`. Likely to be met when
    a chart is imported before its transactions: the chart's dates should
    be early enough.
  - Undoing an approval, approving again, then undoing the undo leaves the
    entry twice: a deleted entry doesn't count as had (unit 1's rule).
  - Staging holds the ledger's write lock while it judges, and the file in
    memory several times over (unit 6 measures).
  - No test of the 100-refusal cut, of a file that isn't UTF-8, or of the
    50,000 limit at the API (the reader's limit is tested with small
    numbers). Nothing tests a node stopped between a commit and its note.
- **Departures from the plan:** the API is the one the UI session asked
  for (`plan.md`, *What the UI session said*): parts, an outcome with its
  refusals, the same file answered again, entries by state. `approveImport`
  answers the batch's id and how many entries it wrote, not the batch: with
  the batch its answer offered 75 fields, over the 63 a heavy field's
  weight covers, which the gate's own test caught.
- **Before it:** 549ff9c, the UI's comments in the plan and unit 1's hash.
- **Commit:** 27b0939 (on 549ff9c)

## 2026-12-16 — Unit 2b: the accounts a refused file names, and bank links

- **What changed:** two things the UI asked for after reading unit 2
  (`plan.md`, *Unit 2b*). `finishImport` answers `notOpen` and
  `notOpenTotal`: every account the file's entries are on before it is
  open, over the whole file, with the books' opening and the file's first
  date on it. And a bank feed's `plaid-` link is left off an imported
  entry (the maintainer's choice, 2026-12-16), counted in `leftOut` as
  `plaid-link`. Files: `crates/ledger/src/service/importing.rs`
  (`keep_what_an_import_brings`), `crates/gl-node/src/graphql/imports.rs`,
  `import_tests.rs`, `mutation.rs`; README, CHANGELOG, the schema, curl
  and Insomnia.
- **Gate:** passed, 2,026 tests. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed.
- **Revert checks:** `scripts/revert_specs/imports.json` — 46 of 46 bite;
  the six new ones are IM-R42 to IM-R47.
- **Review:** an independent read found no defect in the code, and four
  things to mend, all mended:
  - The plan said a bank's link couldn't have matched the feed anyway. Not
    so for a company started over with `FETCH_AGAIN`, whose inbox fetches
    the bank's history again and knows a booked transaction by its link:
    after an import of the old books' download it still offers them. The
    plan and the README say so now. The maintainer chose on a description
    that left the case out, and has been told; what to do about it is
    open (`plan.md`, *Where the link would have matched*).
  - `notOpen` is worked out whatever the refusal, and its doc said only
    with `ACCOUNT_NOT_OPEN`.
  - An account opened by the listed step keeps nothing of the file's own
    later `open`, its currencies included: now said.
  - Nothing tested an account the books opened later than the file's own
    `open` of it: the test has one now (IM-R47).
- **Known and left:** an account the books closed before they opened it (a
  peer's records out of order) is listed, and `openAccountEarlier` then
  refuses it. A file's `open` that is itself refused leaves its account
  off the list; the `open`'s own refusal is in `refused`.
- **Departures from the plan:** none.
- **Also in this commit:** unit 2's hash.
- **Commit:** 5d46614 (on 27b0939)

## 2026-12-17 — Unit 3: entries the app read

- **What changed:** `beginImport` takes `quickbooks-journal` and
  `quickbooks-transactions`, and `addToImport` their parts as `entries`
  (`plan.md`, *Unit 3*). A part is kept as the node writes entries, so
  from `finishImport` on it is unit 2's list. Files:
  `crates/ledger/src/service/importing.rs` (`entry_as_text`),
  `crates/gl-node/src/graphql/imports.rs` (`kept_of`, `add_to_import`),
  `import_store.rs` (`begun`), `mutation.rs`, `import_tests.rs`; README,
  CHANGELOG, the schema, curl and Insomnia.
- **Gate:** passed, 2,030 tests. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed.
- **Revert checks:** `scripts/revert_specs/imports.json` — 54 of 54 bite;
  the eight new ones are IM-R48 to IM-R55.
- **Review:** an independent read looked for a way to put more than the
  entry sent into the kept text (a second entry, an `open`, a key of the
  node's) and found none: every string is written quoted on one line and
  must read back as itself. It found, and these are mended:
  - An entry with a payee and no narration was refused: the node writes
    that with an empty narration and reads it back so. A QuickBooks row
    with a name and no memo is such an entry (IM-R55).
  - IM-R51 couldn't fail: the test's refused entries all failed to be read
    at all. The test now has two that are read, as another entry.
  - A bad flag answers `INVALID_FLAG`, not `INVALID_INPUT`: said.
  - A line that couldn't be read would have had a line number for an
    import of entries, where it means nothing: left off.
- **Known and left:** the same entries sent as `quickbooks-journal` and as
  `quickbooks-transactions` are two imports; the second's entries are
  skipped once the first's are approved.
- **Departures from the plan:** an entry's tags and links are kept sorted,
  as the node writes them: found when an entry with two links didn't read
  back as sent. A payee with no narration is kept with an empty one, for
  the same reason (the review).
- **Also in this commit:** the hash of 011's unit 28.
- **Commit:** 75cd34b (on 9d958ec)

## 2026-12-17 — Unit 4: Pending without Plaid

- **What changed:** a server without the company's bank connections
  answers its bank inbox and its list of banks with nothing, where it
  refused them; `me.bankFeed` says which kind of server it is. The inbox
  is asked by ledger account, and `journal` and `journalPage` take
  `fromBank` (`plan.md`, *Unit 4*). **Breaking:** `InboxEntry.itemId` and
  `accountId`, `InboxAccountCount.itemId` and `accountId`, and
  `IgnoredEntry.itemId` are nullable. Files:
  `crates/gl-node/src/graphql/bank_inbox.rs`, `plaid.rs`
  (`connected_banks`), `me.rs`, `query.rs`;
  `crates/ledger/src/read_model.rs` (`JournalFilter::from_the_bank`);
  README, CHANGELOG, the schema, curl and Insomnia.
- **Gate:** passed, 2,032 tests. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed.
- **Revert checks:** `scripts/revert_specs/imports.json`, IM-R56 to IM-R68:
  13 of 13 bite. `web_ui_api.json`, six whose code this unit moved
  (WU-R123, R141, R142, R143, R145, R146): 6 of 6 bite. `plaid.json`:
  PL-R21 retired (below).
- **Review:** an independent read found no defect: the role check still
  runs before the new answers, so a read key is refused the inbox on any
  server; with Plaid on, each field answers as before; the counts are
  narrowed by `itemId` alone; each revert compiles and fails its test.
  Wording mended after it: `fromBank` is every entry with a bank feed's
  link, a typed one too; `allowedFields` lists the six for a key whose
  role may run them; and the README says that an empty inbox on a server
  without the connections says nothing of the company's inbox, which is
  on the server that holds them.
- **Known and left:** a server that had Plaid once and has it off answers
  an empty inbox though its `bank-inbox.json` may hold rows; unit 5 opens
  the store there. A client that doesn't read `me.bankFeed` can take
  `NOT_IN_INBOX` from such a server for "gone".
- **Departures from the plan:** the inbox's own store on a server without
  Plaid, and the manual bank accounts, are unit 5's: until a statement is
  uploaded such a server's inbox holds nothing a person can act on, and
  the store's file has to change for a row with no bank item, which is
  decided with the rows.
- **A rule turned round:** since 007 a node without Plaid refused
  `connectedBanks` (`PL-R21`: "a node without the service answering as if
  it held none"). The UI asked for the list of banks and the inbox to
  answer there, so its banking screens can be shown on a server that only
  takes files, and `me.bankFeed` now tells the two kinds of server apart.
  `PL-R21` is retired; `IM-R66` holds the new rule. What makes or changes
  a bank connection is refused there as before.
- **Also in this commit:** the hash of unit 3.
- **Commit:** 71b7fac (on 75cd34b)

## 2026-12-17 — Unit 5a: statement rows in Pending

- **What changed:** `uploadBankStatement` puts the rows a person's app read
  from a statement in the bank inbox for a ledger account, on any server;
  a row an earlier upload of the account had is skipped, by the bank's id
  for it or copy for copy. `bankInbox` and `ignoredBankTransactions` list
  them beside a bank feed's (`source`, `uploadId`), ignoring and restoring
  take them, `statementUploads` lists the uploads and
  `removeStatementUpload` takes one back out (`plan.md`, *Unit 5, in
  three*). Files: `crates/gl-node/src/statement_inbox.rs` (new: the rule),
  `bank_inbox.rs` (the store, for a second file), `graphql/statements.rs`
  (new), `graphql/bank_inbox.rs`, `mutation.rs`, `query.rs`,
  `access_control.rs`, `start_over.rs`; README, CHANGELOG,
  `docs/OPERATIONS.md`, the schema, curl and Insomnia.
- **Decision (maintainer, 2026-12-17):** a statement's entry carries
  `bankfile-…` (booking is unit 5b).
- **As built:**
  - The rows are in `statement-inbox.json`, not `bank-inbox.json`: 0.10.0
    reads the bank inbox at boot and couldn't read a row with no bank
    item.
  - The file is read for each call and written back by it, under one lock
    a ledger's folder; nothing of it is held between calls. A ledger that
    stops closes the store: the call in hand ends, and none begins until
    it is started again.
  - The account's rows are remembered once each, by what a later upload
    knows them by and with every upload that had them, whatever became of
    the row since; so a row booked or ignored still counts, and an upload
    taken out takes only what was its alone and still waited.
- **Gate:** passed, 2,037 tests. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed.
- **Revert checks:** 35 of 35 bite. `imports.json`: IM-R69 to IM-R96, the
  28 of this unit, and IM-R56 and IM-R57, moved by it. Moved too, and
  biting: BI-R8 and BI-R26 (`bank_inbox.json`), WU-R134
  (`web_ui_api.json`), SO-R4 and SO-R51 (`start_over.json`).
- **Review:** two independent reads. The first found the duplicate rule
  wrong in two ways, and these are mended:
  - Taking an upload out lost the rows a later upload had skipped for it,
    without a word. A row is now of every upload that has it, and an
    upload taken out takes only the rows that are its alone (IM-R86).
  - A statement gone on with after another had come took a row twice: the
    rule counted "earlier uploads". It no longer knows of order (IM-R73).
  - A call in hand could write the old rows back after a start-over moved
    the file. A ledger that stops closes the store (IM-R89, IM-R90).
  - An upload taken out could be gone on with (IM-R92).
  - No test had a statement's rows among a bank feed's: one has now
    (IM-R91); nor the limits on a row's text (IM-R88).
  The second read, of the rule as reworked, found those mended and no
  defect that stops the unit, and three things, mended too:
  - Of two rows alike, which one a later statement's row was depended on
    which had been booked. One booked or ignored comes first (IM-R93).
  - A call sent again after a lost answer took its rows twice. A call has
    a number, `part`, and one sent again under it takes nothing (IM-R94,
    IM-R96).
  - A row whose uploads were all taken out stayed nobody's when a later
    upload had it (IM-R95).
- **Asked by the UI, for unit 5b:** `source` as an argument of `bankInbox`
  and `ignoredBankTransactions`, so an account's statement rows page on
  their own.
- **Not done here:** booking a statement's row
  (`classifyBankTransactions` answers one `NOT_IN_INBOX` until unit 5b),
  and a deleted entry's row going back to Pending. No measurement of a
  large statement file; nothing on several servers.
- **Known and left:**
  - Nothing forgets a row once booked or ignored: the file grows with
    every row ever uploaded, and past its 64 MiB (some 300,000 rows) an
    upload is refused, cleanly, for good. `statementUploads` counts each
    upload's waiting rows by reading them all. To measure in unit 6.
  - A row with a bank id is known by that alone: the same statement as
    OFX and as CSV is two sets of rows. Unit 5c marks them.
  - A call with no `part` sent twice is twice as many rows, where its rows
    have no bank id: nothing tells a retry from more payments alike.
- **Also in this commit:** the hash of unit 4.
- **Commit:** 3a22c57 (on 71b7fac)

## 2026-12-17 — Unit 5b: booking a statement's rows

- **What changed:** `classifyBankTransactions` books a statement's row to
  the ledger account it was uploaded for, with the link
  `bankfile-<row id>`. The books' one rule for an entry from the bank
  takes either link (`corrections::is_bank_link`), so such an entry isn't
  voided and keeps its date, link and bank line. Deleted, its row goes
  back among the statements' rows of the server that has it; restored, it
  leaves. `bankInbox` and `ignoredBankTransactions` take `source` (asked
  by the UI). An import leaves either bank's link off, counted as
  `bank-link` (it was `plaid-link`). Files:
  `crates/ledger/src/corrections.rs`, `service/correcting.rs`,
  `service/importing.rs`; `crates/gl-node/src/graphql/bank_inbox.rs`
  (`classify_one` for either inbox), `bank_returns.rs`
  (`put_back_statements`), `corrections.rs` (`bank_standing`), `plaid.rs`
  (`held_by_link`), `query.rs`, `imports.rs`; README, CHANGELOG, the
  schema.
- **As built:**
  - One booking function for both inboxes: the feed's rows find their
    ledger account by the bank account's mapping, a statement's row says
    its own; the link's beginning says which kind.
  - A statement's entry needs no bank: the refusal `BANK_NOT_CONNECTED` is
    for a bank feed's entry alone.
  - Putting back is by the row's id, which the link holds: a row this
    server remembers goes back, with its upload if one still has it; one
    it never had is another server's, and its delete answers
    `WAITING_FOR_BANK_SERVER`.
  - Put back before every read or change of the statements' rows, as the
    feed's are.
- **Gate:** passed, 2,041 tests. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed. One test was sharpened after
  it (below): it, the 12 checks that run it, fmt and gl-node's clippy were
  run again.
- **Revert checks:** `imports.json`, IM-R97 to IM-R115, the 19 of this
  unit, and IM-R45, IM-R60, IM-R76 and IM-R78, moved by it: 23 of 23 bite.
  IM-R113 didn't at first: the test deleted its entry with
  `deleteTransactions`, which puts the row back itself; it deletes in a
  batch now, which leaves that to the next call. Moved too, and biting:
  BI-R17 (`bank_inbox.json`), CO-R95, CO-R117 and CO-R118
  (`corrections.json`), VR-R13 (`void_restore_batches.json`).
- **Review:** an independent read found the rule right at each of its uses
  (nothing that expects a Plaid id takes a statement's link, the two
  put-backs keep apart, no deadlock, nothing booked twice), and these,
  mended:
  - A call that booked a bank feed's rows answered an error when the
    statements' rows couldn't then be opened. It answers the feed's
    bookings now (IM-R115).
  - Rows were put back before the inbox's own calls only: an upload taken
    out just after a delete missed the row about to come back. Every call
    on the statements' rows puts back first (IM-R113).
  - At the inbox's limits the whole put-back was refused. A row with no
    room now waits for the next call, and the others go on.
  - A delete with `excludeFromInbox` answered `EXCLUDED` on a server that
    never had the row (IM-R114).
  - No check undid the taking out of a restored entry's row (IM-R112).
- **Known and left:**
  - A company's server still on 0.10.0 takes a statement's entry for a
    plain one: it can void it, or edit its bank line, and its delete with
    `excludeFromInbox` isn't marked. The books stay in step. OPERATIONS
    says to upgrade every server first.
  - Nothing tests a put-back at the inbox's limits.
  - Unit 4's log said this unit would open the old bank inbox of a server
    that had Plaid and has it off. It doesn't: the statements' rows have a
    file of their own, and that server's `bank-inbox.json` stays unread,
    its rows not to be booked without the bank.
- **Also in this commit:** the hash of unit 5a.
- **Commit:** b7199e4 (on 3a22c57)

## 2026-12-17 — Unit 5c: the possible duplicate

- **What changed:** `InboxEntry.possibleDuplicate` marks a waiting row
  that looks like an entry in the books, or like a row of the other kind
  waiting: the same ledger account, date and amount (`plan.md`, *Unit 5,
  in three*). Worked out when `bankInbox` is read, for the page asked for,
  and only for a request that selects it. Files:
  `crates/gl-node/src/graphql/possible_duplicates.rs` (new: the rule),
  `bank_inbox.rs`; README, CHANGELOG, the schema.
- **As built:**
  - A row isn't marked for the bank's line (the first) of an entry booked
    from a row of its own kind, nor for another row of its own kind: the
    bank feed gives each transaction once, and a statement's rows alike
    are as many payments (unit 5a). So two real payments alike on an
    account aren't marked for each other. The other side of such an entry
    does mark: a transfer booked from one account's row is the payment
    the other account's row is.
  - The books are read once for the page, over the days its rows span. A
    deleted entry doesn't count; a voided one is at zero and matches
    nothing, nor does a row at zero.
  - Every row waiting counts for the other-kind rule, whatever the request
    filters by.
  - No count of them on an upload's answer, which the plan's sketch had:
    the mark is on the rows, where a person meets it.
- **Gate:** passed, 2,044 tests. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed. While the unit was written, the
  tests that connect a bank to the mock of Plaid failed in bursts, every
  one of a run at its `connectBank` (`PLAID_UNREACHABLE`, a connection to
  loopback not made in time), old tests with the new; run again they
  passed, as they did in the gate. Not looked into.
- **Revert checks:** `imports.json`, IM-R116 to IM-R129, the 11 of this
  unit (no R118, R120 or R123), and IM-R56, IM-R76, IM-R78 and IM-R106,
  moved by it: 15 of 15 bite. CO-R97 (`corrections.json`), moved too,
  bites.
- **Review:** an independent read found the rule's keys, dates and filters
  right and the start-over case covered (a company started over with its
  banks kept, its old books then imported: each fetched row is marked
  with the imported entry), and these, mended:
  - A transfer between two bank accounts wasn't marked: an entry with a
    link of the row's own kind was passed over whole, the other account's
    line with it. Only the entry's bank line is passed over now (IM-R125).
  - The books were read once for each account on a page, twice over each
    time, at the weight of one read. Once for the page now.
  - A bank's page failed when the statements' rows couldn't be opened only
    to compare with (IM-R129).
  - Parts of the rule no test would have missed: an entry of the other
    kind marking a row, a row at zero, one bank transaction alike another
    (IM-R126 to IM-R128).
- **Known and left:**
  - "Only when asked" is not tested: nothing shows a caller whether the
    books were read. `@skip` on the field doesn't spare the read.
  - Two real payments alike, one booked by hand and one waiting, are
    marked: the mark is for a person to judge.
  - No test of another currency on its own check, nor of a bank account
    mapped to nothing but through the page as a whole.
- **Also in this commit:** the hash of unit 5b, and the schema's words on
  `WAITING_FOR_BANK_SERVER`, which said a row goes back only if its upload
  is still there (the UI session).
- **Commit:** 189f729 (on b7199e4)

## 2026-12-17 — Unit 6: several servers, the upgrade, large files

- **What changed:** no new API. What units 1 to 5 built is shown on three
  servers of one company, through an upgrade from 0.10.0 and back, and at
  its limits, measured (`plan.md`, *Unit 6*); one rule is mended, which the
  three servers showed. Files: `crates/gl-node/tests/shipped_binary.rs`
  (the three servers, the upgrade), `xtask/src/measure_imports.rs` (new:
  `cargo xtask measure-imports`), `xtask/src/measure.rs` and `main.rs`
  (helpers shared, the tool named),
  `crates/gl-node/src/graphql/possible_duplicates.rs` and `bank_inbox.rs`
  (the rule), `import_tests.rs`, `statement_tests.rs`, `plaid.rs` (the
  tests' mock of Plaid); README, CHANGELOG, `docs/OPERATIONS.md`, the
  schema, `CLAUDE.md`.
- **Mended: a statement's row booked on another server.** Each server
  knows only the statements uploaded to it, so the same statement
  uploaded on two servers waits on both. Unit 5c passed over the bank's
  line of any entry booked from a statement, taking it for a row of this
  server's own; so when one server booked the row, the other's row looked
  like nothing. An entry's bank line is now passed over only where its
  link names a row this server's statements had. Found by the three
  servers' test, which waits for the mark (IM-R130).
- **Three servers** (`imports_and_statements_are_one_companys_on_every_server`,
  the built binary over loopback): a chart opened in one call on A is on B
  and C; a file imported and approved on B is in every server's books, its
  batch listed alike, the review list on B alone; the same file sent to C
  stages with both entries skipped; C undoes B's batch, the entries leave
  every server's books and wait again on B. A statement uploaded on A and
  a row booked there: the entry is on every server with its bank line, B
  may not void it, and B has none of the rows; C deletes it and answers
  `WAITING_FOR_BANK_SERVER`, and A has the row back in Pending. The
  statement uploaded on B too, and the row booked again on A: B's row
  names A's entry, its other row nothing, and A's own row nothing.
- **The upgrade rehearsal** from 0.10.0 gains an import approved and a
  statement's row booked on this release. 0.10.0 on those files shows
  both entries and keeps the balance; this release, started again, has
  the review list, the upload and the waiting row as it left them. On the
  ledger's backup restored, which doesn't hold them, the import's entry
  waits again and the row that waited still does. Passed.
- **Measured** (`cargo xtask measure-imports`, the release build, 10 cores,
  P2P and signing off, one run each). An import of 50,000 entries, sent in
  parts of 1 MiB, with a small read and a small write made over and over
  beside each step:

  | | 4 MiB file, empty books | 4 MiB file, books of 50,000 | 29 MiB file, empty books |
  |---|---|---|---|
  | sending the parts | 0.20 s (5) | 0.20 s (5) | 1.05 s (30) |
  | `finishImport` | 0.56 s | 0.56 s | 0.97 s |
  | longest read, write beside it | 0.29, 0.32 s | 0.30, 0.32 s | 0.51, 0.52 s |
  | memory at its peak meanwhile | 228 MiB (16 booted) | 560 MiB (469 booted) | 365 MiB (16 booted) |
  | `approveImport`, 25 calls of 2,000: median, longest, all | 0.09, 0.20, 2.46 s | 0.09, 0.36, 2.78 s | 0.12, 0.31, 3.32 s |
  | longest read, write beside them | 0.10, 0.13 s | 0.22, 0.16 s | 0.16, 0.21 s |
  | memory once approved | 589 MiB | 1,032 MiB | 707 MiB |
  | `undoBatch` of 2,000 | 0.08 s | 0.09 s | 0.08 s |
  | `imports/`, the books' file | 16, 15 MiB | 16, 35 MiB | 41, 32 MiB |
  | restarted: boot, memory | 1.9 s, 610 MiB | 3.3 s, 1,264 MiB | 2.5 s, 1,033 MiB |

  So the limits stand as written: 50,000 entries an import and 2,000 an
  approval hold the company's other requests half a second at the most.
  What an import costs is memory, as every entry does (OPERATIONS,
  *Sizing*), and room in the books' 64 MiB.
  The statements, uploaded 5,000 rows at a time and each upload booked 200
  rows a call before the next, on empty books:

  | rows uploaded | upload of 5,000 | booking 200 | a page of Pending, marked | the uploads listed | the statements' file |
  |---|---|---|---|---|---|
  | 25,000 | 0.11 s | 0.88 s | 0.02 s | 0.01 s | 4.7 MiB |
  | 50,000 | 0.13 s | 0.90 s | 0.03 s | 0.02 s | 9.5 MiB |
  | 100,000 | 0.16 s | 0.97 s | 0.04 s | 0.03 s | 19.0 MiB |
  | 150,000 | 0.21 s | 1.03 s | 0.06 s | 0.04 s | 28.5 MiB |

  At 160,156 rows booked the next booking was refused,
  `RESOURCE_LIMIT_EXCEEDED`: the books were at their 64 MiB (the file and
  its journal together), the statements' file at 33 MiB of its own 64.
  The rows not booked stayed waiting; the node stopped cleanly and
  started again in 3.9 s. Its memory was 1.8 GiB at its peak and 1.6 GiB
  restarted, about 11 KiB an entry. So the statements' file, which forgets
  no row (unit 5a's worry), costs little as it grows and is not what
  fills first. A booking call's 0.9 s is 200 entries each written to disk
  on its own, as the bank feed's are.

  The memory figures are the node's whole resident memory at its highest
  during a step, what earlier steps left included, not what the step
  alone needs. A first run to 320,000 rows ended at the same refusal with
  the tool reporting it as a failure; its node's log gave the same times.
  The tool now ends there and reports.

- **The tests' mock of Plaid** (unit 5c's note, looked into): the failures
  came back here, ten of a run's 37 tests, the same ten twice, each at the
  node's 10 s to connect to the mock on loopback; one such test alone took
  11 s and failed, then 9.4 s and passed. Minutes later the same binary
  connected at once, with and without any change, and the failures could
  not be brought back. So: for minutes at a time, something on this
  machine holds a test run's first connections to loopback for about ten
  seconds (an outbound firewall runs on it; what holds them was not
  found). The mock now waits for a first connection of its own before a
  test uses it, with no deadline. Whether that would have spared those
  runs is not shown: the hold was gone before it could be tried against it.
- **Tests owed, now written:** an import of 50,001 entries refused whole
  through the API (IM-R131), and the cut at 100 refusals with their count,
  for entries that can't be entered and for lines that can't be read
  (IM-R132, IM-R133).
- **Gate:** passed, 2,048 tests. The upgrade rehearsal from 0.10.0
  (`shipped_binary`, `an_upgrade`) passed.
- **Revert checks:** `imports.json`, IM-R130 to IM-R133, the four of this
  unit, and the 15 whose code it moved (IM-R56, R76, R78, R106, R116,
  R117, R119, R121, R122, R124 to R129): 19 of 19 bite. CO-R97
  (`corrections.json`), moved too, bites.
- **Review:** an independent read found no defect: the rule right for a
  row booked here and then deleted or restored, an upload taken out, a
  start-over, a lost statements' file, a bank feed's row, and the
  statements unopened; no race in the three servers' test; each of the
  four new reverts failing its test. Mended after it:
  - The three servers' check that A's own row looks like nothing proved
    nothing: A's only row left was unlike any entry. A's statement now has
    two rows alike, one booked, and the other is checked.
  - The docs gave the rule's cause for the rule. It is: an entry booked
    from a statement's row this server's statements don't have. Another
    server's, or one this server lost.
  - The remembered rows' ids were copied for every read that asked for the
    mark; now only where a statement's row can be on the page.
  - In the tool: a page of Pending never timed was reported as 0 s at a
    stop, and an undo refused went unseen.

- **Known and left:**
  - A bank feed's entry from another connection of the same bank account
    (two servers each connected to it) is still passed over for a bank
    feed's row: the feed keeps no list of the transactions it ever gave.
  - A row whose own entry is in the books while it still waits (the
    statements' file restored from an older backup than the books) is not
    marked. OPERATIONS says to restore the two together.
  - The statements' file never forgets a row (unit 5a). Measured, it is
    not what fills first: the books are.
  - Not measured: an import or a statement on a company with several
    servers under load, signing on, or a slow disk. One run each, on one
    machine.
  - `scripts/rehearse_join.sh` (two virtual machines, the installer) was
    not run: it leaves loopback, and is the maintainer's to run before the
    release.
  - Still untested: a node stopped between an approval's commit and its
    note on the import; a put-back at the inbox's limits.
- **Departures from the plan:** the statements were to be measured at
  100,000 and 300,000 remembered rows. The books' 64 MiB ended the run at
  some 160,000 booked rows, so that is where the figures stop.
- **Also in this commit:** the hash of unit 5c.
- **Commit:** 76edb17 (on 189f729), released as v0.11.0
