# Plan: starting a company's books over (from intent.md, 2026-12-13)

Status: approved (2026-12-13).

## What a company's books are

A company in `data/ledgers/<name>/` is its folder. Starting over replaces
the **books**: the files that hold or depend on one history. The rest is
the **company**, and stays.

| | Books (archived, replaced) | Company (stays) |
|---|---|---|
| `ledger.bean` | the history | |
| `ledger.bean.journal` | folded in when the ledger stops, so none is left | |
| `bank-inbox.json` | the bank inbox | |
| `iroh.secret` | this server's identity in that mesh | |
| `ledger.json` | the p2p block and `auth.adminNodes` | every other setting |
| `secrets.json` | the bank mappings of the time, without tokens (below) | the tokens, cursors and connections |

Why each part goes with the books:

- **A mesh is bound into every signature** (`p2p.meshId`, `config.rs`
  `signature_domain()`): a `.bean` verifies only under its own `meshId`. So
  the books carry their p2p block (`meshId`, `swarmTopic`,
  `bootstrapEndpointIds`, `peerAddresses`, `joinFrom`, `peerDetails`), and
  `auth.adminNodes`, which names that mesh's servers.
- **One identity per mesh** (M-2, `ledger_runtime.rs`): one node id in two
  meshes would tie them together. New books get a new `iroh.secret`; the
  archive keeps the old one for a restore.
- **Tokens never go into an archive** (007): a revoked token must not stay
  on disk. The archive holds each connection's mappings only (account id,
  ledger account, `importFrom`), as an entry of the company's encrypted
  secret store, `archives/<id>/plaid/items/<item>/mappings`, deleted with
  the archive.

The listen port, the relay mode and the Plaid setting stay: the installer
opened that port, and the new mesh uses it.

## Archives

`data/ledgers/<name>/archives/<YYYYMMDDTHHMMSSZ>-<kind>/`, where `<kind>` is
the option, or `restore`:

- `ledger.bean`, `bank-inbox.json` (if any), `iroh.secret`, `ledger.json` as
  it was;
- `archive.json`: the kind, when, `by` (the operator), the node id and
  `meshId`, and counts (entries, accounts, people, bank connections).

Made by `rename`s within the folder and an fsync of each directory, as
`move_aside` does. Node-private (0600 files, 0700 folders), like the bank
inbox. Never served as a ledger; ignored by `taken_ports` and by the
conflict check, which look at served ledgers and `ledger.json` files at a
folder's top.

## Starting over

`startLedgerOver(name, keep, confirmName)` on the node endpoint, under
`NodeAdmin.busy`, like `removeLedger`:

1. **Check, change nothing:** `name` is in `data/ledgers/` (`folder_name`
   refuses `default`); `confirmName` equals `name` (`NAME_MISMATCH`); the
   option is possible (below).
2. **Read what is kept** from the running ledger: the people (the access
   fold: user, name, role, `key-sha256`, `expires`, current grants only), the
   label, the fiscal year start, the UI records of the kinds kept, and for
   options 2–4 the accounts open now (earliest `open` date, the union of
   their currencies, current metadata without `entered-by`, as
   `clean_file_serialize` folds them).
3. **Banks** (options 1, 3, 4, this server's connections): `disconnect`
   each, Plaid `/item/remove` first, as `disconnectBank` does. One refused
   stops here, `BANK_REMOVE_FAILED`, naming those already removed; the
   books are not touched. Option 2 keeps them.
4. **Stop** the ledger (`take`, `stop`: the journal is folded in, Plaid
   closed).
5. **Archive** the books (above), with a staging marker (`start-over.json`)
   naming the step, so a crash is finished or undone at the next start.
6. **New books:** a `ledger.json` with a new mesh (`meshId`, `swarmTopic` as
   `new_mesh_settings` makes them, no peers, no `joinFrom`, no
   `adminNodes`), a new `iroh.secret`; no `.bean` (boot makes an empty one).
   Option 2: each connection's cursors forgotten, and an empty bank inbox.
7. **Start** it (`ledger_runtime::start`, `serve`), then **write again** as
   this server, through the service's own writers: each person's grant with
   their user id and `key-sha256` (`record_access_event_staged`, `by:
   operator`, a new nonce: their keys keep working, their user id, so `me`,
   rate limits and `entered-by` stay theirs); the label; the fiscal year
   start; the UI records kept; the accounts kept, one `open` each. One
   commit.
8. Remove the marker. Answer the archive's id, the new node id, and what was
   kept and removed.

| Option | Accounts | This server's bank connections | Bank inbox |
|---|---|---|---|
| `CLEAN_SLATE` | none | removed | empty |
| `FETCH_AGAIN` | open ones kept | kept; cursors forgotten | empty, fetched again |
| `KEEP_ACCOUNTS` | open ones kept | removed | empty |
| `DROP_BANK_ACCOUNTS` | open ones kept, except those a connection maps | removed | empty |

"Fetched again" reaches back as far as Plaid gives an item's history: the
link token asks for no `days_requested`, so Plaid's default.

## Restoring

`restoreLedgerArchive(name, archive, confirmName)`:

1. Check: the archive exists (`NO_SUCH_ARCHIVE`), `confirmName`; its
   `meshId` isn't served by another ledger (`LEDGER_CONFLICT`); this server's
   node id in the archive is among its `adminNodes`, when it has any and the
   people differ (`NOT_AN_ADMIN_NODE`).
2. Stop, and archive the current books (kind `restore`).
3. Put back the archive's `.bean`, bank inbox, `iroh.secret`, and its p2p
   block and `adminNodes` into the current `ledger.json`. The archive's
   folder is then gone from the list: those books are current.
4. Bank mappings: for each connection the company still has, with the same
   item id, the archive's mappings put back and its cursors forgotten, so the
   next fetch catches up (the books and the inbox skip what they hold).
   Connections removed since stay removed.
5. Start, and **add** what changed since, as this server: a grant for each
   current person whose grant differs, a revoke for each person in the
   archive but not current (a revoke voids a user id for good); the label
   and fiscal year start if they differ.

`deleteLedgerArchive(name, archive, confirmName)` deletes the folder and its
secret-store entries for good. `ledgerArchives(name)` lists them, newest
first. `GET /node/ledgers/<name>/archives/<id>/ledger.bean` serves an
archive's file as it is, operator key only.

## Files that change

- `crates/gl-node/src/ledger_admin.rs`: the four mutations and the query, on
  `NodeAdmin`, each with `CHANGE_COMPLEXITY`.
- `crates/gl-node/src/start_over.rs` (new): reading what is kept, the
  archive (layout, `archive.json`, the marker and its recovery), writing
  again.
- `crates/gl-node/src/plaid.rs`, `secret_store.rs`: disconnect all, forget
  cursors, archived mappings in and out.
- `crates/gl-node/src/bank_inbox.rs`: an empty inbox, the archived one put
  back while the service is closed and reopened (the in-memory
  `booked_lately` must go with it).
- `crates/gl-node/src/service/authoring.rs`: writing a grant with a given
  user id and `key-sha256` (the API's `change_access` always mints a key).
- `crates/gl-node/src/ledger_cli.rs`, `deploy/install/install.sh`:
  `openledger company start-over NAME --keep …`, `restore NAME ARCHIVE`,
  `archives NAME`, `delete-archive NAME ARCHIVE`, each asking for the
  company's name.
- `docs/api/node-schema.graphql`, curl docs, Insomnia, README *Several
  ledgers* (a new *Starting a company over*), `docs/OPERATIONS.md`,
  CHANGELOG.

## Order of work

1. **Archives and a clean slate, without banks:** `startLedgerOver(CLEAN_SLATE)`,
   refused `BANKS_CONNECTED` while this server holds a connection;
   `ledgerArchives`; the people, label and fiscal year start written again;
   the new mesh and identity; the marker and its recovery. The riskiest
   unit: it stops a company and moves its books.
2. **Restore and delete:** `restoreLedgerArchive` with the people's changes
   since, `deleteLedgerArchive`, the archive's download.
3. **Accounts and the app's records:** `KEEP_ACCOUNTS` (still without
   banks), and the UI record kinds the UI session names as the company's
   settings (asked before the unit).
4. **Banks:** `FETCH_AGAIN`, removing connections for `CLEAN_SLATE`,
   `KEEP_ACCOUNTS` and `DROP_BANK_ACCOUNTS`, archived mappings, a restore's
   inbox and mappings.
5. **The CLI and two servers:** the installer's commands; a shipped-binary
   test with two servers: after a start-over the old one neither sends the
   old books into the new ones nor receives them, an invitation brings it
   into the new mesh, and a restore puts the company back in the old one.
   OPERATIONS and the release.

## Risks

- **Moving the books (unit 1) is the riskiest step:** a crash between the
  archive and the new start must not leave a company without books or with
  two. The marker names the step; the next start finishes it or puts the
  books back. A test stops the process at each step.
- **People not written again** lock everyone out of the new books. The grants
  are read before anything moves, and written in the first commit; a test
  signs in with each kept key after the start and after a restart.
- **A revoked key coming back** with a restore: a revoke is added for each
  person not current, and a test uses the revoked key on the restored books.
- **Removing banks is the one step a restore can't undo:** it runs before
  the books move, so a refusal leaves the books as they were, and the app
  must say so before the operator confirms.
- **The other servers:** they keep the old mesh, which the new books' new
  `meshId` and identity keep apart. A server that held the company's banks
  stays on the old books with them; start over on the server that holds the
  banks.
- **An archive grows the folder:** archives are kept until deleted; the
  folder's size is in `ledgerArchives`.

## Alternatives rejected

- **Removing and adding the company** (`removeLedger`, `addLedger`): loses its
  people, label and banks, and the books leave the company.
- **Copying the kept records as they are:** their signatures name the old
  mesh, so they don't verify under the new one.
- **Starting over in the same mesh:** the other servers send every old
  record back (union merge).
- **Keeping tokens in archives:** 007 deletes a removed connection's token.
- **One `.bean` with a "start" record** that hides what came before: the file
  would still hold, sync and add up the old books.

## Proof

- Tests (gl-node, the node endpoint and the ledger's schema): each option
  gives the accounts, inbox and connections its row says, after a restart
  too; each kept key signs in, with its user id; a restore gives the same
  books, balances and `verify` as before the start-over, and the new books
  after it; a key revoked between the two is refused on the restored books;
  `NAME_MISMATCH`, `NO_SUCH_ARCHIVE`, `default` refused; a crash at each
  step recovers.
- Shipped binary (unit 5): two servers, the old mesh kept apart, a restore
  back into it.
- Revert checks: an archive without the journal folded in; the people not
  written again; a key minted instead of `key-sha256` kept; the old `meshId`
  kept; the old identity kept; no revoke on a restore; a token copied into
  an archive; the inbox's in-memory bookings kept after "fetch again"; the
  marker ignored at start.
- Docs with each unit: README, CHANGELOG (*Added*), node schema, curl,
  Insomnia; OPERATIONS in unit 5.

## Open, to ask before the unit

- Unit 3: the UI session's list of `ui-…` kinds that are company settings.

## Unit 1, as built (2026-12-13)

- **A stop part-way is always finished, never undone.** `start-over.json`
  holds everything the new books need: the archive's id and description, the
  new `ledger.json`, and the people, label and fiscal year start read before
  anything moved. It is in one of two phases:
  - **`archiving`:** the books move into `archives/.<id>.partial/`, which is
    renamed to `archives/<id>/` once whole. Then the new `ledger.json` and a
    new node key are written. `start_over::finish_files` runs this at boot
    and at `restartLedger`, before the settings are read; a rerun picks up
    where the last run stopped.
  - **`writing`:** `ledger_runtime::start` writes the kept records before the
    company is served, in one commit, then removes the marker. A person
    already written the same way is not written twice.

  A start-over with a marker left is refused with `START_OVER_UNDER_WAY`.
  Restarting the company finishes it.
- **The new node key** is made only when the books had one, as `addLedger`
  does. A company that signs without replicating can't start without one.
- **The records are written before the company is served,** not after
  `serve`, so no request sees new books without their people.
- **`archive.json`** holds the kind, the time, the node id and the `meshId`.
  The `by`, the counts and the folder's size are left to unit 2, with the
  download.
- **The answer:** `StartedOver { ledger archive people }`, where `people` is
  how many were written again.
- **What is kept is read after the company stops,** so a grant or revoke in
  flight, or one a peer sent in the last moments, is in it.
- **The old `ledger.json` is copied again on every run**, through a
  temporary file. A copy a crash cut short is never the archive's.
- **A company whose `ledger.bean` is a link** (T82) is refused with
  `INVALID_INPUT`: the archive would hold the link, and the file it names
  would stay in use.
- **`archive.json`'s `meshId` is the `meshId` setting,** null when it wasn't
  set. The archived `ledger.json` holds the `swarmTopic` such books are
  signed under, which is what a restore reads.

## Unit 2, decided before the unit (2026-12-14)

- **A restore while the company has bank connections is refused**
  (`BANKS_CONNECTED`) until unit 4, which puts back the archive's inbox and
  mappings.
- **The download is both files:** the archived `.bean` as stored (every
  record and its signature: what a restore uses), and the clean Beancount
  file the app offers for live books, made from the archive.
- **The counts are stored** in `archive.json` when an archive is made. An
  archive from unit 1, which has none, has them worked out once, the first
  time it is listed, and saved. The folder's size is measured on each
  listing.

## Unit 2, as built (2026-12-14)

- **A restore uses the start-over's marker,** with `restore` naming the
  archive to put back. While archiving, the company's own books are
  archived first, then the archive's `.bean`, bank inbox and node key are
  moved back and its folder removed. A crash is finished by the next start,
  as for a start-over. A new node key is made only when the archive had
  none.
- **The writing phase revokes anyone the books hold who isn't kept,** for
  both. After a start-over there is no one else, so it writes nothing; after
  a restore, it revokes those removed since. The people are read through the
  books' own `auth.adminNodes`.
- **The mesh that comes back** is the archive's `meshId`, `swarmTopic`,
  `bootstrapEndpointIds`, `joinFrom`, `peerAddresses`, `peerDetails`,
  `relayMode`, `relayUrl` and `auth.adminNodes`. A key the archive lacks is
  taken out. The port, signing and Plaid are the company's as they are now.
- **`NOT_AN_ADMIN_NODE`** is refused whenever the archive's `auth.adminNodes`
  leave this server out, not only when the people differ. Such a server
  can't keep the restored books' people right, now or later, and whether
  they differ would mean reading the archive before the refusal.
- **`LEDGER_CONFLICT`** also covers an archive whose node key another
  company on this node has (M-2), checked before anything stops.
- **The download is a node-endpoint query,** `ledgerArchiveFile(name,
  archive, form)`, not a GET route. The installer's HTTPS proxy forwards
  only `/node/graphql`, and a new path would need every operator to
  regenerate their proxy configuration.
- **A delete renames the archive out of the list** (`.<id>.deleting`), then
  removes it. The next delete removes what a crash left.
- **`bytes`** is a GraphQL `Float`: GraphQL's `Int` is 32 bits.
- **Books that couldn't start are never put back:** the archive's node key
  and `.bean` are read before anything stops (`INVALID_INPUT`). A restore
  whose books failed to start would leave the company unserved, and no
  restore could undo it.
- **Listing and downloading take `busy`,** as the changes do. Reading an
  archive while a restore moved it away would have made a file there.
- **The old mesh catches up after the restore.** The people are the
  company's as they are now only until the servers that stayed on the old
  books send what they changed since. Their revokes and grants count. The
  README says so.
- The relay staying (*Starting over*, above) is true of a start-over. A
  restore takes the archive's relay with its mesh.

## Unit 3, decided before the unit (2026-12-14)

The UI session's list (2026-12-14): of the UI's records, `ui-dimension` and
`ui-dimension-value` are company settings; reconciliations, cleared marks
and recurring occurrences are tied to old entries and stay in the archive.
The UI writes none of them yet. Its account metadata is `ui-id`, `ui-type`,
`ui-detail-type`, `ui-name`, `ui-description` and `ui-cash-flow`, and it
opens income and expense accounts on 1970-01-01, so a kept account keeps its
earliest `open` date.

- **Dimension records are kept with every option,** `CLEAN_SLATE` too, like
  the label: they say how entries are tagged, not what the books hold.
- **On a restore, the company's current dimension records are written into
  the restored books** when those lack them; the archive's own stay too.
- Recurring templates and people's screen settings are decided when they
  are designed.

## Unit 3, as built (2026-12-14)

- **`KEEP_ACCOUNTS` writes one `open` per account open now,** read after
  the company has stopped, with the people. Its date is the account's
  earliest `open`, and its currencies are those of all its `open`s, sorted
  (none: any). Its metadata is the account's current metadata (an
  `updateAccount` since the `open` included). The node's own keys
  (`entered-by`, the correction keys, `openledger-`) are left out. This
  server writes the `open`s as the operator, with no `entered-by`. A closed
  account isn't kept.
- **What is kept is checked before anything moves** (review). An account's
  metadata adds up across its records, and its currencies across its
  `open`s. So one `open` can be over the 100-key or 64-currency limit that
  none of them was, and so can an app record a v1 server wrote once this
  server stamps its format. Written, it would be refused, and the company
  would stay unserved until the marker was taken away. `check_kept` runs
  each write's size rules once the company has stopped. A refusal
  (`INVALID_INPUT`, naming the account or record) serves the company again
  on its own books. Splitting an `open` was rejected: no write puts a
  second `open` with other currencies on the same date, and the UI writes
  six keys an account.

- **The kept records keep their `by`,** their date, description and `ui-`
  fields. Only the `record` nonce is new, and this server signs them, as it
  does the people.
- **Records are carried by every start-over and every restore,** through
  the marker. The writing skips a kept record the books already hold with
  the same type, description, date and fields, one for one. On a restore
  that is the archive's own; after a crash, one already written. The
  archive's records that aren't current stay: the books are append-only.
- **An account already open is skipped** when the writing runs again after
  a crash.
- `StartedOver` answers `accounts`, the number kept (0 for `CLEAN_SLATE`).

## Unit 4, decided before the unit (2026-12-14)

- **Removing banks takes `removeBanks: true`** as well as `confirmName`.
  Without it, a company with bank connections is still refused
  `BANKS_CONNECTED`, and the refusal lists them, so a client that doesn't
  know about banks can never remove them by accident.
- **`FETCH_AGAIN` starts a sync of each connection at once,** in the
  background, as `syncBank` does; the start-over answers without waiting.
- **An archive's mappings are a `banks.json` in its folder** (0600, no
  tokens), not secret-store entries: it goes with the archive when deleted,
  and the bank count is listed without the store's key.

## Unit 4, as built (2026-12-14)

- **Banks are removed before the stop,** while the company still serves:
  first every check, unit 3's size check included, read from the running
  books; then each bank at Plaid and here, as `disconnectBank` does; then
  the Plaid service is closed and the store read again. A bank connected
  meanwhile refuses the start-over there (`BANKS_CONNECTED`), with the books
  as they were.
- **What becomes of the remaining connections travels in the marker** and is
  done by `write_kept`, through the company's Plaid service, as the books are
  written and before anything is served. A restore's mappings go back, a
  mapping to an account the books don't have open is cleared, and the
  cursors are forgotten for `FETCH_AGAIN` and a restore. A crash is finished
  by the next start, and a second run changes nothing. The plan had the
  cursors forgotten when the new books were made; this way the settings and
  the store change in the same finished step.
- **A mapping to an account that isn't open is cleared after every
  start-over and restore,** not only for banks a restore's archive lacks: no
  import may name an account the books don't have.
- **A company with bank connections and Plaid off for it on this server is
  refused** (`BANKS_CONNECTED`) by every start-over and restore: its banks
  can be neither removed nor kept in line.
- **A restore doesn't fetch at once;** each bank fetches again at its next
  sync, as the plan says. Only `FETCH_AGAIN` fetches at once, through the
  webhook's queue, so a webhook arriving meanwhile adds no second sync.
- **`removedBanks`** names the banks removed: the institution's name, or the
  item id when there is none.
- **`FETCH_AGAIN` always fetches into the inbox** (review), whatever
  `plaid.webhookImport` says: a bank's whole history is for a person to
  book, not to become entries unread.
- **A refusal after some banks were removed names them** (review): a bank
  connected meanwhile, or a kept account grown past the limits between the
  check and the stop, still stops the start-over, and the banks are gone for
  good.
- **Plaid turned off between a crash and the restart** (review): while the
  store holds banks, the books are not served and the marker stays, so the
  connections are brought in line once Plaid is on. A bank description that
  doesn't open is left as it is, with a warning, and its cursors are still
  forgotten.

## Unit 5, decided before the unit (2026-12-15)

- **The company's name is asked for on a terminal, or given with `--confirm
  NAME`.** With neither, the command is refused and nothing is sent.
- **Removing banks takes `--remove-banks`.** Without it the node refuses and
  names them, as the API does without `removeBanks: true`; the command
  doesn't ask a second question.
- **An archive can be downloaded from the terminal** too: `archive-file NAME
  ARCHIVE [--clean]`, to standard output.
- **One commit, with the 0.11.0 release in it.**

## Unit 5, as built (2026-12-15)

- **The question is asked by `gl-node` itself,** not by the installer's
  command, which hands it the terminal (`docker exec -it`) when there is one.
  So there is one question, and a test of it. What is typed goes to the node,
  which judges it (`NAME_MISMATCH`).
- **A join is refused while the server holds the company's old books**
  (`LEDGER_EXISTS`), so another server is brought into the new books by
  removing the company there first. The README said only to invite it again;
  the README, CHANGELOG and OPERATIONS now say both steps.
- **The commands wait past the node's own limit on a request** (300 s at
  most), so the operator sees the node's answer, not a cut connection. An
  archive's file has no size limit; other answers keep 4 MiB.
- **The upgrade rehearsal** starts a company over on 0.11.0 and then runs
  0.10.0 on the same files: it serves the new books and leaves the archive.
  Its check of 014's corrections expected 0.9.0's five entries; 0.10.0 shows
  one.
- **`scripts/rehearse_join.sh`** also starts the company over and restores it
  with `openledger company`, on its two VMs.
