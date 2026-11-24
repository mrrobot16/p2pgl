# Intent: gl-node's API for a web UI

Status: draft (2026-11-17; decisions 1
and 5 made 2026-11-17, the rest 2026-11-24 — 3, 6, 8, 9 and 12 revised the
same day; three questions left to the units named in *Left open*).

## Problem

The only web UI we have (`accounting-app/newgl-ui`, Next.js) works against
`newgl-api` on Fly.io: a REST API over Supabase Postgres and Auth, which also
fronts `newgl-ai`. We want a web UI on gl-node, so the books it shows are a
signed, replicated `.bean` that the company owns. gl-node cannot serve one
today: the UI needs about 110 REST calls across about 20 areas, and gl-node's
GraphQL covers the ledger core only. The bigger gap is the model, not the
count: that UI edits and deletes entries in place, and gl-node's ledger is
append-only. Findings: `notes/ui-api-inventory.md`.

## Proposed outcome

- **gl-node's GraphQL API covers everything the existing UI does**, designed
  around the ledger, not copied from `newgl-api`: accounts and entries with
  metadata and dimensions, a paged register with running balances, the
  reports, corrections, reconciliation, the bank feed, and the records that
  are not ledger entries (contacts, products, estimates, invoices and bills,
  employees, mileage, receipts, drafts), served from a store beside the
  `.bean` (`notes/data-placement.md`).
- **gl-node publishes its schema** as a file in the repo, so a UI generates
  a typed client from it.
- **A new web UI**, in its own repo (`openledger-v0-ui`), deployed on
  Vercel, with **the existing UI's features and UI/UX**: written anew, not
  copied, so that a user of the old app would not notice the backend
  changed. It changes later as feedback comes in.
- **The `.bean` stays plain Beancount:** Beancount, Fava and bean-query read
  it, and their balances agree with gl-node's.
- A correction (edit, void, delete, un-reconcile) is a new record in the
  ledger, never a rewrite, and every view shows the books as corrected.
- A company is a ledger: choosing one chooses its URL and key.

## Who it is for

Small-business owners keeping their own books, and accountants serving
several companies (product direction), using the web UI against one node —
their own desk machine or a server — with other nodes of the mesh holding
copies. There are no real users of `newgl-ui` or `newgl-api` yet, so nothing
needs to stay compatible with them; both can be retired.

## Constraints

- The ledger's rules stay: signed, append-only, replicated, record formats
  v1 and v2, the wire format. A correction record is new ledger design and
  gets its own entry with tests across a restart and two nodes.
- Isolation between ledgers (003): a key from one ledger is refused by every
  other, and unknown ledger names cannot be probed.
- Nothing in gl-node may need a hosted service to run: any computer can be a
  node. The UI on Vercel is a client of the node, not part of it.
- The audit rules hold: query-cost limits (M-45), explicit CORS origins (no
  `*`), no secrets in responses, every write attributed to the person who
  entered it (002).
- No personal data in the ledger: it can never be removed from any node.
- Existing nodes and their clients keep working unchanged; new fields are
  additions.
- This repo stays Rust and shell; the new UI's code lives in its own repo.

## How we will know it worked

- Each gl-node unit's tests make the calls a screen would make, over
  loopback HTTP against the shipped binary.
- For a test ledger: the register's last running balance equals the
  `account` query's balance, and the reports add up to the cent with the
  register.
- An entry written through the API is in the `.bean`, signed, attributed,
  and on a second node; a correction leaves the original in the ledger, and
  both nodes show the corrected books before and after a restart.
- The committed schema file matches the running node's schema (a test).
- Both downloads of a test ledger with every kind of record pass
  `bean-check`, and Beancount's balances equal gl-node's to the cent.
- In the UI repo: each area's parity checklist is ticked, and its flows
  pass against a local node.

## Decisions

Made (maintainer, 2026-11-17):

1. **The API is gl-node GraphQL, built first;** the UI adapts to it. No
   REST layer copying `newgl-api`, no go-between.
5. **A new UI codebase**, its own repo, on Vercel, keeping the existing
   UI's styling. This entry covers gl-node; the UI repo has its own plan.

Made (maintainer, 2026-11-24; the recommended answer unless it says so):

2. **Corrections** are their own entry, 012: a reversal plus a replacement
   entry, so plain Beancount adds them up to the corrected books. Rejected:
   create-only; marking an entry deleted without reversing it.
3. **Records that are not ledger entries** go in a store beside each
   ledger's `.bean`, on the node, served through the same endpoint and
   keys (entry 013). What every node must agree on stays in the ledger.
   Rejected: everything in the ledger (personal data could never be
   deleted). *Revised:* the store **syncs between the company's own nodes**,
   as editable data outside the signed ledger, so a second node shows the
   same customers and drafts; how is 013's to design.
4. **Logins:** gl-node's keys and roles. Pasting a key per company is what
   development uses; before real users, a sign-in on gl-node (email and
   password unlocking the person's key) gets its own entry. Rejected:
   Supabase tokens on the node.
6. **AI:** *revised:* a paid plugin, written in Rust in its own private
   repo, that only proposes: categorizing, CSV column mapping, and chat
   that drafts entries a person then posts. gl-node gives free suggestions
   from bank rules and the ledger's history, and calls the plugin over an
   open protocol; it never calls a model itself, and the plugin never holds
   a key to the books. `newgl-ai` is retired. `notes/ai-plugin-plan.md`.
7. **How the Vercel UI reaches a node:** the browser calls the node
   directly, over HTTPS, with the UI's origin in `cors.allowedOrigins`.
   Rejected: proxying through Vercel.
8. **Scope:** *revised* from the core to **every feature of the existing
   UI**, area by area, each screen once gl-node has its queries.
9. **The ledger file screen** keeps the existing UI's features. Download
   comes in two forms: the full signed journal, and a clean Beancount file
   of the books as corrected. Adding entries from a file appends signed
   entries (as T35, over HTTP). *Revised:* editing in place, upload,
   versions and restore are kept, as appended corrections — a version is a
   point in the journal — after 012.
10. **Companies** live in the browser: a node URL, a ledger name and a key,
    in `sessionStorage`. The UI may create one with the operator key
    (`addLedger`, then `grantAccess`), and keeps that key nowhere.
11. **Accounts keep the existing UI's 13 categories**, subtype, code and a
    display name as metadata on the `open` directive; the account's name is
    its id, so renaming changes the display name.
12. **The UI** is a Next.js static export (no server routes), bun, Tailwind,
    a typed client generated from `docs/api/schema.graphql`, plain `fetch`,
    sessionStorage for keys. *Revised:* written anew to match the existing
    UI's features and UI/UX, checked against a parity checklist per area;
    its look, font stack and name carried over unchanged. It starts now, on
    the queries gl-node already has.
13. **Metadata is generic:** gl-node stores and returns any `ui-` key on
    accounts, entries and postings, and checks only the key's form and the
    size cap; what a key means is the UI's. Open-ended fields (project,
    location, …) are **dimensions**: defined once in the ledger, valued on
    an entry or a line, filterable and groupable in the register and
    reports.
14. **The store is SQLite**, one file per company, opened by gl-node; 013
    starts with a measured trial against redb and switches if redb wins on
    what the screens do. Receipts and attachments are files beside it,
    named by hash. Rejected: JSON files, a database server.

Left open, each decided by the unit that first needs it:

- **`custom` or `event`** for our own ledger records (dimensions, rules,
  recurring templates, reconciliations, cleared marks) — the dimensions
  unit. gl-node refuses `custom` today (CT-15).
- **The metadata names and value formats** (`ui-`, `ui-dim-`, ISO dates,
  plain decimals, `ui-id` as a UUID), and a `ui-schema` record naming their
  version — units 3 and 4. Permanent once real books use them.
- **`bean-check` in a container at release, or by hand** — the downloads
  unit (the repo has no Python, 004).
