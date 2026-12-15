# Log: starting a company's books over

Status: in progress.

One entry per commit-sized unit, newest last, written when the unit is ready
to commit. The commit hash is filled in once the maintainer has committed.

## 2026-12-13 — Unit 1: archives and a clean slate, without banks

- **What changed:** `startLedgerOver(name, keep: CLEAN_SLATE, confirmName)`
  and `ledgerArchives(name)` on the node endpoint.
  - `crates/gl-node/src/start_over.rs` (new): what is kept, the new books'
    settings, the archive and its marker, and writing the kept records again.
  - `ledger_admin.rs`: the mutation, the query, and the refusals.
    `restartLedger` finishes a start-over left part-way.
  - `main.rs`: boot finishes a start-over left part-way.
  - `ledger_runtime.rs`: the kept records are written before the company is
    served.
- **Found while testing:** a company that signs without replicating didn't
  start on its new books, because its node key had gone into the archive and
  only a replicating company makes one at start. The start-over now makes a
  new key, as `addLedger` does (SO-R8).
- **Review.** It found a revoke in flight that could be lost: the people
  were read before the company stopped. They are now read after.
  - Fixed: a settings copy a crash cut short could have become the
    archive's; the kept records were written after the P2P tasks were
    spawned; a linked `ledger.bean` would have been archived as a link.
  - Tests added for boot finishing a start-over, and for a rerun that
    writes nothing twice.
- **Not pinned by a test:** the people read after the stop. The revoke it
  catches is a race, and a test of it would be timing.
- **Gate:** `scripts/gate.sh` — 1,967 passed, 0 failed, 0 ignored (expected).
- **Revert checks:** `scripts/revert_specs/start_over.json` — 12 of 12 bite
  (SO-R1 to R12).
  `refuse_with_banks`, taken out of `remove` for the start-over, moved the
  anchors of PL-R10, PL-R24 and PL-R25, and L-R42's now matched the
  start-over too. All four are re-anchored and still bite.
- **Departures from the plan:** a stop part-way is always finished, never
  undone. The records are written before the company is served, and before
  any task starts. `archive.json` has no counts yet. A linked `ledger.bean`
  is refused. See `plan.md`, *Unit 1, as built*.
- **Commit:** 3f2f34d (on fcdc6e4).

## 2026-12-14 — Unit 2: restore, download and delete

- **What changed:** `restoreLedgerArchive`, `ledgerArchiveFile` and
  `deleteLedgerArchive` on the node endpoint; `ledgerArchives` shows `by`,
  the counts and the size.
  - `start_over.rs`: the marker's `restore`, putting an archive's books
    back, the archive's mesh in the settings, revokes for anyone not kept,
    counts (stored, or worked out once for unit 1's archives), the archive
    as a file, and delete.
  - `ledger_admin.rs`: the start-over's checks and its archiving shared with
    the restore (`books_to_replace`, `replace_books`); the restore's own
    refusals; delete, the file and the listing.
  - `ledger_runtime.rs`: the books' `auth.adminNodes` passed to the writing.
- **Decided before the unit:** a restore is refused with bank connections
  until unit 4; the download is both the file as stored and a clean one; the
  counts are stored.
- **Review.** No crash leaves a company with no books or two, and no path
  leaves its folder. Fixed:
  - A listing or download racing a restore could make a file in the archive
    being put back. Both now take `busy`.
  - An archive whose node key or `.bean` doesn't read could be put back,
    leaving the company unserved for good. It is now refused first.
  - Admin node ids are compared in their canonical form, as the settings
    read them.
  - The node-key `LEDGER_CONFLICT` (M-2) now has a test and SO-R22.
  - The README says the old mesh catches up after a restore.
- **Not pinned by a test:** the books' own `auth.adminNodes` passed to the
  writing. Only a grant written by a server outside `adminNodes` tells it
  from none, and no test helper can write one.
- **Gate:** `scripts/gate.sh` — 1,972 passed, 0 failed, 0 ignored (expected).
- **Revert checks:** `scripts/revert_specs/start_over.json` — 23 of 23 bite
  (SO-R1 to R23). SO-R6 and SO-R8 are re-anchored: the delete has a name
  check too, and the key is now made only when the folder has none.
- **Departures from the plan:** the download is a query, not a GET route;
  `NOT_AN_ADMIN_NODE` doesn't wait for the people to differ. See `plan.md`,
  *Unit 2, as built*.
- **Commit:** d84424f (on 3f2f34d).

## 2026-12-14 — Unit 3: accounts and the app's dimensions

- **What changed:** `startLedgerOver(…, keep: KEEP_ACCOUNTS, …)`, and the
  app's `ui-dimension` and `ui-dimension-value` records kept by every
  start-over and written into restored books.
  - `start_over.rs`: the marker's kept `accounts` and `records`, read from
    the books and written into the new ones.
  - `ledger_admin.rs`: `KEEP_ACCOUNTS`, the start-over and restore told
    apart by `Replacement`, and `accounts` in the answer.
  - `ledger`: `stamps_format` is public, for the check below.
- **Decided before the unit:** dimensions are kept with every option; a
  restore writes in the current ones the archive lacks.
- **Review.** The records match one for one, as read, so a rerun or a
  restore writes nothing twice. The order holds, and the accounts are read
  after the stop. Fixed:
  - A kept account could be too big for one `open`. Its metadata adds up
    across `updateAccount`s, and its currencies across `open`s. The `open`
    would be refused, leaving the company unserved at every restart. What
    is kept is now checked before anything moves, and refused by name
    (`INVALID_INPUT`, SO-R32).
  - The `entered-by` filter had no test: every write was the operator's.
    Ana now opens an account (SO-R31).
  - The README and plan said the node's keys were "written fresh"; they
    aren't written. The runtime's log line named only the people.
- **Not pinned by a test:** an account's currencies joined across its
  `open`s. No write here puts a second `open` with other currencies, so
  only a peer's could.
- **Gate:** `scripts/gate.sh` — 1,975 passed, 0 failed, 0 ignored (expected).
- **Revert checks:** `scripts/revert_specs/start_over.json` — 32 of 32 bite
  (SO-R1 to R32). SO-R26 is re-anchored: the check has a `metadata: fields`
  too.
- **Departures from the plan:** a refusal for an account or record too big
  to write again. See `plan.md`, *Unit 3, as built*.
- **Commit:** 91414f0 (on d84424f).

## 2026-12-14 — Unit 4: banks

- **What changed:** `startLedgerOver` with `FETCH_AGAIN`,
  `DROP_BANK_ACCOUNTS` and `removeBanks`; a restore with bank connections.
  - `ledger_admin.rs`: the company's banks read, removed (with
    `removeBanks`, after every check, before the books move) or kept; the
    accounts a bank is mapped to dropped; `removedBanks`; the archives'
    `banks`; the restore's mappings read from its archive.
  - `start_over.rs`: the marker's `banks`, the archive's `banks.json`, and
    the connections brought in line by `write_kept`.
  - `plaid.rs`: `after_start_over` (mappings put back or cleared, cursors
    forgotten). `plaid_webhook.rs` and `ledgers.rs`: every bank fetched at
    once for `FETCH_AGAIN`.
- **Decided before the unit:** removing banks takes `removeBanks: true`;
  `FETCH_AGAIN` fetches at once; the mappings are archived in `banks.json`.
- **Review.** No path leaves the Plaid service closed on a company that
  serves, and no lock waits on another. Fixed:
  - A refusal that came after some banks were removed (a bank connected
    meanwhile, a kept account grown too big meanwhile) didn't say they were
    gone. It now names them.
  - `FETCH_AGAIN` followed `plaid.webhookImport`, so a company booking
    webhooks straight into the books would have had a bank's whole history
    booked unread. It now always fetches into the inbox (SO-R43).
  - Plaid turned off between a crash and the restart would have dropped the
    banks' step for good with the marker. While the store holds banks, the
    books now wait unserved (SO-R44).
  - One bank description that doesn't open no longer keeps the company
    from being served; it is left as it is, with a warning.
  - Blank lines a script left after doc comments, which clippy refuses,
    and in the docs.
- **Not pinned by a test:** the banks named in a refusal after some were
  removed (a race between two requests); `FETCH_AGAIN`'s sync tracked as
  one of the company's tasks, so a stop ends it (PL-R98 pins the webhook's,
  written the same way; a test would have to stop the company mid-sync).
- **Gate:** `scripts/gate.sh` — 1,981 passed, 0 failed, 0 ignored (expected).
- **Revert checks:** `scripts/revert_specs/start_over.json` — 44 of 44 bite
  (SO-R1 to R44). SO-R17, SO-R24 and SO-R32 are re-anchored on the shared
  `kept_of` and the restore's bank step. PL-R98 (`plaid.json`) is
  re-anchored past `FETCH_AGAIN`'s copy of its line, and still bites.
- **Departures from the plan:** the connections are brought in line as the
  books are written, not when the new books are made; a mapping to an
  account not open is cleared after any start-over; Plaid off with banks is
  refused; `FETCH_AGAIN` always fetches into the inbox. See `plan.md`,
  *Unit 4, as built*.
- **Commit:** 83883d4 (on 91414f0).

## 2026-12-15 — Unit 5: the command line, two servers, and the 0.11.0 release

- **What changed:**
  - `ledger_cli.rs`: `gl-node ledger start-over`, `archives`, `restore`,
    `archive-file` and `delete-archive`. The company's name is typed on a
    terminal or given with `--confirm`; `--remove-banks` removes the banks.
    `user_cli.rs`: how long a command waits, and how much it reads, is the
    command's own.
  - `install.sh`: the same commands as `openledger company …`.
  - `shipped_binary.rs`: two real servers kept apart by a start-over, synced
    again by a restore, and joined in the new books by an invitation. The
    upgrade rehearsal starts a company over.
  - `rehearse_join.sh`: a start-over and a restore on two VMs.
  - 0.11.0: the version, the installer, the CHANGELOG heading and intro, and
    `docs/OPERATIONS.md`, *Starting a company over* and *To 0.11.0*.
- **Found:** a server can't join the new books while it holds the old ones,
  which the README didn't say. It does now, with the steps.
- **Review.** Fixed:
  - The docs said the node finishes a start-over the server stopped half-way.
    It doesn't while banks are still being removed: nothing has moved yet.
  - After a request ran past the limit, the command sent the operator to
    `archives`, which waits for the same work and can run past it too. Both
    now say so, and a refused start-over or restore is in the node's log
    (SO-R56).
  - `--keep fetch-again --remove-banks` asked as if the banks went, though
    that option keeps them. The pair is refused (SO-R53).
  - Refusals named API calls the command line doesn't have (SO-R54).
  - OPERATIONS: a backup restored by hand needs the company's whole folder; a
    downloaded file can't be restored; which removed folder has the old books.
  - The upgrade rehearsal's company signs, has a mesh and a person.
- **The upgrade rehearsal** passed against
  `target/release-dist/0.10.0/gl-node-0.10.0-darwin-arm64`.
- **Not run:** `scripts/rehearse_join.sh`. It needs VM images and downloads,
  which the dev machine's firewall asks about. The question was tried on a
  terminal with `gl-node` itself, but not through `docker exec -it`.
- **Not pinned by a test:** how long a command waits for its answer.
- **Gate:** `scripts/gate.sh` — 1,989 passed, 0 failed, 0 ignored (expected).
- **Revert checks:** `scripts/revert_specs/start_over.json` — 56 of 56 bite
  (SO-R1 to R56).
- **Departures from the plan:** a download command was added. See `plan.md`,
  *Unit 5, as built*.
- **Commit:** 7c5004d (on 83883d4).
