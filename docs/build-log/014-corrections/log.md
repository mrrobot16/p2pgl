# Log: editing and deleting entries

Status: in progress.

One entry per commit-sized unit, newest last, written when the unit is ready
to commit. The commit hash is filled in once the maintainer has committed.

## 2026-12-08 — Unit 1: current versions

- **What changed:** the books are each entry's current version. The journal,
  the registers, every report, `verify`'s assertions and the clean download
  leave out old versions and reversals. Nothing writes a correction yet.
  - `crates/ledger/src/corrections.rs` (new): the six keys, the exact
    reversal, and which version is current.
  - `read_model.rs`: each record marked counted or not; an amount can be taken
    back out of a balance, its spelling as if it had never been there.
  - The keys are refused from a client and on a typed line, live and at boot.
- **Two reviews.** The first found that the winner went by the envelope's
  Lamport time, which no txid covers, so two servers could disagree for good;
  and that each record redid its whole entry under the write lock. Now
  `edit-order` is in the signed content, and a record costs what it names.
  The second found no bug in the rewrite. It corrected the README: after a
  conflict the node's own `.bean` stays off for that entry.
- **Measured** (debug build): 1,000 edits on 120,000 entries in 0.17 s, against
  5 s to build the books; an entry edited 20,000 times taken in in 3.3 s.
- **Left as it is:** a hostile peer's full 64 MiB ledger that keeps swapping a
  1,000-line version in and out could add 5 to 10 s to a boot, by estimate.
- **Gate:** `scripts/gate.sh` — 1,914 passed, 0 failed, 0 ignored.
- **Revert checks:** `scripts/revert_specs/corrections.json` — 32 of 32 bite
  (CO-R1 to R32); WU-R60 and U-R62, beside them, still do.
- **Departures from the plan:** `edit-order`; at most 64 versions settled by
  one change, replacements only. `plan.md` has both, and what the UI session
  asked for on 2026-12-08.
- **Commit:** f2d9bfd (on 5029440), made before the gate; this log, the last
  tests and the comments are in 48e9b03.

## 2026-12-08 — Unit 2: editing and deleting

- **What changed:** `editTransaction` and `deleteTransactions`, with a write
  key.
  - `crates/ledger/src/service/correcting.rs` (new): a change is checked in
    full before anything of it is staged. An edit's two records go in one
    commit, and the reversal's only parent is the corrected entry.
  - An edit keeps what the API can't send: typed keys, a cost's date, a total
    price. One that changes nothing, or a retry, writes nothing.
  - `BREAKS_BALANCE_ASSERTION`: the books are read once a call, and memory goes
    to the assertions alone.
  - `closeAccount`, and the rule for an inert `close`, count current entries
    only.
- **Two reviews.** The first found no way to write half an edit, and two ways
  to get wrong books in silence: an `@@` line moved to another account was read
  as a price for each unit, and `appendTransaction` with an edited entry's old
  content answered `alreadyExisted: true`. It also found a memory blow-up on
  hostile assertions, and line matching before the size limits. The second
  found a copied `@@` line read the same way. All are fixed.
- **Left as it is:**
  - A typed line of zero units with a total price (`0 X @@ 5 USD`) can't be
    negated, so its entry can't be edited or deleted.
  - Of two lots alike but for their cost date, the API can't say which one was
    taken out, so the one left may get the other's date.
- **Gate:** `scripts/gate.sh` — 1,932 passed, 0 failed, 0 ignored.
- **Revert checks:** `scripts/revert_specs/corrections.json` — 67 of 67 bite
  (CO-R33 to R67 are new); WU-R60 to R63, beside them, still do.
- **Departures from the plan:** `TOTAL_PRICE`; an entry from the bank feed is
  refused (`NOT_EDITABLE`) until unit 4; the closing rule counts current
  entries, as the UI session asked, so `bean-check` on the node's own file may
  report an old version dated after a `close`. `plan.md` has all three.
- **Beside it:** the UI's item 25, a person's screen settings, is in 011's plan
  under the store (015).
- **Commit:** adbb87a (on 48e9b03).

## 2026-12-08 — Unit 3: the history

- **What changed:** what became of an entry, for any key.
  - `entryHistory`, by any version's txid or a reversal's; `deletedEntries`;
    `includeCorrected` on `journal` and `journalPage`; `entryId` and `current`
    on `Transaction`.
  - An edited entry keeps its first version's place within a day, and its
    `register` row its id.
  - `corrections.rs`: each entry keeps its first version. Joining two puts the
    smaller under the larger, so finding an entry takes a few steps however
    often it was edited.
- **Measured** (release build, 120,000 entries), before and after: building
  the books 0.63 and 0.64 s; a full register 0.13 s both; a journal page after
  a late entry or an edit about 10 and 20 ms, until the next start.
- **The review** found no way to get wrong books, and one bug: where two servers'
  edits of one version were both deleted, the history and the deleted list
  could name the wrong delete. Nothing signed said which came last, so a
  delete's reversal now has an `edit-order`. Also fixed: what names a reversal
  listed in its history, and a slow sort on hostile books.
- **Gate:** `scripts/gate.sh` — 1,937 passed, 0 failed, 0 ignored.
- **Revert checks:** `scripts/revert_specs/corrections.json` — 86 of 86 bite
  (CO-R68 to R86 are new); U-R57 and eight WU checks beside them still do.
- **Departures from the plan:** `edit-order` on a delete's reversal. An
  `EntryHistory` would have offered 73 fields, and 7c allows 63. So
  `Transaction.current` takes the place of `EntryVersion`, a history names its
  current version by txid, and a deleted entry is one row. A history lists
  at most 100 versions and 100 changes. `plan.md` has them.
- **Commit:** 2f4b4e7 (on adbb87a).

## 2026-12-09 — Unit 4a: entries from the bank feed

- **What changed:** entries from the bank feed can be edited and deleted.
  - An edit keeps the date, the `plaid-` link and the bank's line, first
    (`BANK_LINE_CHANGED`); `Posting.bankLine` marks that line.
  - A delete puts the bank transaction back in the bank inbox, or among the
    ignored with `excludeFromInbox`; `TransactionDeletion.bankOutcome` says
    which. A delete made on another server is put back before the bank
    server's inbox is next used (`graphql/bank_returns.rs`).
  - Booked again, it continues the entry: a version that follows the delete
    (`follows-txid`), and a `POSTED_AGAIN` change in its history. The fold
    and the property test's rules know it.
  - `syncBank` goes on past `NOT_CURRENT` and `ENTRY_DELETED`.
- **Split:** posting again moved here from 4b; 4b is Plaid's later changes
  and `REMOVED_BY_BANK`. `plan.md` *Unit 4a, as built* has the rules.
- **The review** found no wrong books and no security issue. Fixed: a
  reconcile built the history of every deleted bank entry at each use of the
  inbox; it now starts from the deletes not handled yet. Two servers' deletes
  of one version could put it back twice; they are handled together. The
  look for another entry with the same link went (booking refuses it), and
  `held_imports` no longer depends on the order of the records. Pinned what
  had no revert check: the inbox full, the bank account chosen, the follows
  rule's version, and a lost record of what was put back.
- **Gate:** `scripts/gate.sh` — 1,948 passed, 0 failed, 0 ignored (expected).
- **Revert checks:** `scripts/revert_specs/corrections.json` — CO-R87 to R121
  are new; CO-R53 now pins the outcome a server with no bank gives, since
  the refusal it pinned is gone. Anchors moved for CO-R1, R44, R74, R75, R79
  and BI-R19.
- **Departures from the plan:** the bank line is the first line and stays
  first. What goes back is read from the version deleted, not the first:
  the bank's part is the same, the payee and narration the bookkeeper's last.
  A fetch and a sync don't put deletes back first. After going back to 0.9.0
  and up again, a transaction Plaid removed since its delete comes back once
  (for unit 5's *To 0.10.0*).
- **Commit:** 00af8db (on 593239a).

## 2026-12-09 — Unit 4b: what the bank does after it is booked

- **What changed:** the bank's later word on a booked transaction is kept
  and shown, never applied to the books. Decided with QuickBooks Online's
  way in view (`plan.md` *Unit 4b, as built*).
  - The server with the banks notes, at each page of a fetch and of a sync,
    a booked transaction the bank sends with another date or amount, and one
    it withdraws (`bankChanges` in `bank-inbox.json`).
  - `Transaction.bankChange` shows it: `CHANGED` with the bank's date and
    amount, or `REMOVED`, and `heardAt`. Read from a copy the inbox
    publishes, without waiting for the inbox.
  - A delete of a changed one puts the bank's version back in the inbox. A
    delete of a withdrawn one answers `REMOVED_BY_BANK`, puts nothing back,
    and is never refused `BANK_NOT_CONNECTED`.
- **The review** found no wrong books and no security issue. Fixed:
  - A transaction booked while a fetch or sync ran wasn't followed. The
    inbox now remembers each booking's date and amount.
  - A deleted entry was compared with its earliest record; now with the
    version deleted.
  - A changed one went back under the bank it was heard from; now under the
    bank as mapped now.
  - A withdrawn one's delete waited while no bank account was mapped.
  - A resend with no currency didn't clear; a resend as noted rewrote when
    it was heard.
  - The withdrawal is read inside the delete's write.
  - The docs now say a withdrawal is lost after going back to 0.9.0.
- **Gate:** `scripts/gate.sh` — 1,955 passed, 0 failed, 0 ignored (expected).
- **Revert checks:** `scripts/revert_specs/corrections.json`:
  - CO-R122 to R145 are new, and bite.
  - CO-R104, R115 and BI-R18 (`bank_inbox.json`) were re-anchored, and bite.
  - Tests that compare with the books forget the booking, as a restart does.
- **Departures from the plan:** none in what the bank's word does. The
  fetch's *needs review* notes on booked transactions stay as they were.
- **Commit:** 2824a90 (on 00af8db).

## 2026-12-11 — Unit 4c: the UI's review of 0.10.0

- **What changed:** what the UI session asked for after reading 0.10.0 on
  main (`plan.md` *Unit 4c, as built*):
  - `editTransaction`'s schema text no longer says entries from the bank feed
    can't be edited.
  - `RegisterRow.bankChange`, as on `Transaction`.
  - `journal` and `journalPage(bankChanged: true)` list the entries the bank
    changed or withdrew, and `bankInbox { bankChanged }` counts them. The
    ledger's journal filter has `any_link` for it.
  - `Posting.totalPrice` marks a `@@` line; the README's `TOTAL_PRICE` row
    gives every case.
  - `BREAKS_BALANCE_ASSERTION` gives `assertionAccount` and `assertionDate`,
    in an edit's error and on `TransactionDeletion`.
- **The review** found nothing serious. Fixed: `bankChange` read an entry's
  first `plaid-` link only, while the list matched any of them; both now
  take any. Three wordings corrected.
- **Gate:** `scripts/gate.sh` — 1,958 passed, 0 failed, 0 ignored (expected).
- **Revert checks:** `scripts/revert_specs/corrections.json`:
  - CO-R146 to R153 are new, and bite.
  - CO-R137, and WU-R123 and WU-R141 in `web_ui_api.json`, were
    re-anchored, and bite.
- **Departures from the plan:** none; the plan had no unit 4c.
- **Commit:** bad810b (on 2824a90).

## 2026-12-12 — Unit 5: several servers, and the release

- **What changed** (`plan.md` *Unit 5, as built*):
  - Three real servers settle an edit made on each of two, and a delete on
    a third, alike, after a restart too (`servers_settle_corrections_alike`,
    every gate).
  - `scripts/measure_ledgers.sh --edits N` times N corrections and a restart.
    With `--entries`, it also times three reads. The tool works again: it
    now sets `allowedHosts`.
  - The upgrade rehearsal edits and deletes after the upgrade, and starts
    0.9.0 on those files.
  - 0.10.0: the version, the installer, the CHANGELOG heading and intro, and
    `docs/OPERATIONS.md` *To 0.10.0*, with a sizing row.
- **Measured,** one ledger of 120,000 entries, release build, 10 cores:

  | | 0.9.0 | 0.10.0 |
  |---|---|---|
  | boot | 7.36, 7.77 s | 7.57, 7.35 s |
  | memory booted | 1,108 MiB | 1,093–1,104 MiB |
  | journal page, register, report | 0.03, 0.20, 0.04 s | 0.02, 0.19, 0.04 s |
  | 1,000 corrections (500 edits, 500 deletes) | — | 33.4 s |
  | restart after them | — | 4.72 s, 1,108 MiB |

- **The upgrade rehearsal** passed against
  `target/release-dist/0.9.0/gl-node-0.9.0-darwin-arm64`.
- **The review** found nothing serious. Fixed:
  - CO-R154 broke removing a version, not only the choice of one. It now
    places each version by when that server first saw it, and A and B then
    keep different versions.
  - The test checks that one edit lost to the other.
  - OPERATIONS: the boot times as measured. The rollback deletes `peerDetails`
    left in a `ledger.json` or the config file, as README says. 0.9.0 drops
    the inbox's two fields when it next writes the file, and the effect shows
    back on 0.10.0.
  - The tool names the restart's log and prints what it measured before an
    error.
- **Gate:** `scripts/gate.sh` — 1,960 passed, 0 failed, 0 ignored (expected).
- **Revert checks:**
  - CO-R154 (`corrections.json`): the current version chosen by when a
    server first saw it. It bites: A keeps "Edited on B" and B "Edited on A".
  - X-R11 (`tooling.json`): `--edits` without as many typed entries. It
    bites.
- **Departures from the plan:** the measurement is a tool option, not a
  one-off. The rehearsal also starts 0.9.0 on the corrections' files.
- **Commit:** 72030a7 (on bad810b), tagged v0.10.0.
