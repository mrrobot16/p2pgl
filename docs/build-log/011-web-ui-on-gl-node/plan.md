# Plan: gl-node's API for a web UI (draft from intent.md, 2026-11-17)

Status: **draft — revised 2026-11-24 for full parity with the existing UI**
(intent.md decisions 2–14; three questions left to the units named there).
All work here is gl-node's. The new UI (`openledger-v0-ui`, Vercel) is
written alongside, against the published schema. Where each record lives,
dimensions and the Beancount rules: `notes/data-placement.md`.

## Design

The UI's ~110 calls collapse into a few ledger operations; the schema is
shaped by the ledger, and `notes/ui-api-inventory.md` is the checklist that
every screen is covered.

- **Published schema.** `docs/api/schema.graphql`, the SDL of the ledger
  endpoint, and `docs/api/node-schema.graphql`, the node endpoint's (the UI
  creates companies there), committed; a test fails when either differs
  from what the node builds and says how to regenerate them (`cargo xtask
  schema`). The UI generates its client from them.
- **Who am I.** A `me` query: the caller's name and role, the ledger's name
  and label, so a UI can sign in and name the company. A label set when an
  operator adds a ledger.
- **Generic metadata (decision 13).** `metadata: [{key, value}]` in and out
  on `openAccount`, `TransactionInput`, `PostingInput`, `Account`,
  `Transaction` and `Posting`. gl-node checks the key's form, refuses
  `openledger-` (envelope) keys and counts metadata in the size cap; it does
  not interpret `ui-` keys. Links become readable and queryable.
- **Ledger records and dimensions.** The record style our records use
  (`custom`, refused today by CT-15, or `event`, as access records use),
  parsed, signed and replicated like any directive; dimension definitions
  and values; a `ui-schema` record naming the metadata conventions' version.
- **Register.** `register(account, from, to, where, limit, offset)`: rows
  with running balances computed on the node, a stable row id (the entry's
  `ui-id` or `txid`, plus the posting's index), filtered by any metadata key.
- **Reports.** Trial balance, balance sheet and income statement exist.
  Added: P&L detail, aging (from `ui-due` and links), by payee; every report
  can group by a metadata key (P&L by project). The existing UI's report
  builder and dashboard are made from these.
- **The ledger file.** Full download (the signed journal) and clean download
  (the books as corrected, without envelope metadata, with `documents/`);
  adding entries from a file, each appended, signed and attributed as
  `appendTransaction`, a failing file adding nothing.
- **Companies.** Nothing new on the node: the UI creates one with the
  operator key (`addLedger`, then `grantAccess`) on `/node/graphql`, which
  the CORS layer already covers.
- **Corrections (entry 014).** A reversal plus a replacement entry, so plain
  Beancount sums agree; the replaced entry keeps its `ui-id`, so the UI's
  row is the same row. Void, reverse, delete, edits of metadata or
  dimensions, a batch as one atomic change (one undo), and cleared marks.
  The register shows the corrected entry once; the journal keeps all.
  Then reconciliation: a `balance` assertion plus the record of what was
  cleared; undo is a later record; discrepancies are derived.
- **The store (entry 015).** SQLite per company beside the `.bean`, files
  by hash beside it, same keys and roles and endpoint, synced between the
  company's own nodes outside the signed ledger. Starts with a measured
  trial (SQLite against redb, 10,000 contacts and 50,000 receipts and
  drafts, 100 companies on a node, `scripts/measure_ledgers.sh`).
- **Sign-in (entry 013, before real users).** Email and password on
  gl-node unlock the person's existing key; no hosted service.
- **Bank feed.** The 008 inbox serves the bank screen; bank rules are ledger
  records the node applies when it classifies. Inbox items and CSV import
  rows carry a suggestion from the rules and the ledger's history (free);
  the paid AI plugin adds its own later, over an open protocol
  (`notes/ai-plugin-plan.md`).
- **Reaching the node from Vercel (decision 7).** The browser calls
  `https://<node>/ledgers/<name>/graphql` directly; the node lists the UI's
  production origin and a fixed preview origin in `cors.allowedOrigins`.

## Order of work

Each step is a commit-sized unit: tests written as a screen's calls, revert
checks, README and CHANGELOG (*Added*), the schema file updated. Steps 1–8
are this entry's; the rest are entries of their own or units after them.

1. **Schema file** and the test that keeps it current.
2. **`me`** and the ledger label.
3. **Account metadata** — fixes the metadata names and formats.
4. **Entry and posting metadata**, links readable, the size cap.
5. **Ledger records and dimensions** — fixes `custom` or `event`.
6. **`register`**, with metadata filters.
7. **Reports:** P&L detail, aging, by payee, then grouping by metadata.
8. **The ledger file:** both downloads (`bean-check` decided here), then
   adding entries from a file.
9. **Entry 014, corrections**, then reconciliation; then the ledger file
   screen's editing, versions and restore as corrections.
10. **Entry 015, the store**, then one unit per area: drafts, customers and
    vendors, products, estimates, invoices and payments, bills and
    payments, mileage, receipts and attachments, employees, contractors
    and 1099s, bank rules, recurring templates, organization settings.
11. **Entry 013, sign-in**: email and password, invite-only, before the first
    real users.

**The UI starts now, in `openledger-v0-ui`, written by Claude** (decision
12), on the queries gl-node already has: the shell and themes, companies,
the three existing reports, a read-only chart of accounts, the bank feed.
Each gl-node step is then followed by the screens it unlocks. Its first page
tests the path from Vercel: one call per area against a real node, over
HTTPS, with CORS and a key. The UI repo keeps its own plan and a parity
checklist per area.

## Risks

- **Corrections are the riskiest step:** they touch the read model,
  replication, boot and signatures; tests must cover a restart, two nodes,
  and a correction arriving before the entry it replaces (the orphan buffer).
- **What is written into the ledger is permanent** once real books use it:
  metadata names, record style, correction shape, link names. Each is fixed
  by the unit that first writes it, with a `ui-schema` version record.
- **Metadata is part of the signed record and its hash** in both formats.
  Old entries without it must read as before; the size cap must count it.
- **Personal data in the ledger can never be removed** from any node: keys
  are generic, so the UI must keep personal values in the store.
- **Store sync** is new replication outside the DAG: conflicting edits on
  two nodes, deletions that must reach every node (015 designs it).
- **Unbounded lists:** every list query is paged and weighed for M-45; a
  screen that wants everything gets refused on a real ledger.
- **Browsers and nodes on desk machines:** an HTTPS page on Vercel cannot
  call a plain-HTTP node except on localhost, and browsers increasingly
  gate a public site's calls to private addresses. Server nodes with the
  installer's HTTPS (005) are fine; desk machines need checking.
- **The operator key in a browser** opens every ledger on the node: the UI
  asks for it only to create a company and keeps it nowhere.
- **Parity is large:** about 20 areas. Each area is its own unit with its
  own checklist, so the work stays reviewable.

## Alternatives rejected

- **Copy `newgl-api`'s 110 REST paths**, as REST or as GraphQL fields one for
  one: QuickBooks-shaped, and its edits and deletes cannot be honoured by an
  append-only ledger.
- **Rework `newgl-ui` in place, or copy its code:** its screens assume
  Supabase, tenants, UUIDs, edits in place and reports in the browser. Its
  features and look are kept; the code is new.
- **Edit the `.bean` in place for corrections:** rewrites signed history
  that other nodes hold.
- **Corrections that only mark an entry deleted or re-tagged:** Beancount
  would still count it, and its balances and reports would differ.
- **A fixed field per UI need** (project, location, …): each would need a
  gl-node release; generic metadata and dimensions do not.
- **A store as JSON files, or a database server:** whole-file rewrites and
  loads; a server breaks the self-contained node.
- **Supabase tokens on the node:** every node would need Supabase.
- **Proxy through Vercel:** keys pass through a third party, and the node
  must face the internet.

## Proof

- **Screen tests stand in for the UI:** `crates/gl-node/tests/web_ui_screens.rs`,
  one test per screen, sending the query that screen sends to the shipped
  binary over loopback HTTP and checking the answer holds what it shows.
- Per step: GraphQL tests for the new fields, the refusal of reserved keys
  and oversize records, a two-node test that metadata and records
  replicate and verify; revert checks for each new rule.
- Per step: the calls added to `docs/api/curl/` and the Insomnia collection.
- Once, early: a cross-origin call from an allowed origin to
  `/ledgers/<name>/graphql` and to `/node/graphql` — preflight, then the
  call with a key — passes, and one from an unlisted origin is refused.
- The schema test fails if a field changes without the file.
- Register and reports agree with `account` balances to the cent.
- From step 8: both downloads of a test ledger with every kind of record
  pass `bean-check`, with Beancount's balances equal to gl-node's.
- Docs: README (*An API for web UIs*), CHANGELOG, OPERATIONS (CORS origins
  for a Vercel UI; the store and its backup, from 015).
