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
- **Who am I.** A `me` query: the caller's role (`OPERATOR` for the node's
  key), name, user id and key expiry, every root field the key may run on
  this company, and the company's name and label, so a UI can sign in, show
  only what the key can do and name the company. The label is a ledger
  record (`event "openledger-label"`), set at creation or later by an admin,
  replicated like the access records (maintainer, 2026-11-25). Exact schema
  below, *Unit 2*.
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
  builder and dashboard are made from these. The UI adds up section and
  parent-account totals from one answer when it says `exact: true` (decided
  2026-11-27). A fiscal year start is a ledger record set by an admin, like
  the label; with it, `balanceSheet` splits `Equity:Net-Income` into
  Retained Earnings and this year's Net Income in one answer.
- **The ledger file.** Full download (the signed journal) and clean download
  (the books as corrected, without envelope metadata, with `documents/`);
  adding entries from a file, each appended, signed and attributed as
  `appendTransaction`, a failing file adding nothing.
- **Companies.** The UI creates one with the operator key (`addLedger`,
  then `grantAccess`) on `/node/graphql`, which the CORS layer already
  covers. The installer's proxy forwards only `/graphql`, `/ledgers/*` and
  `/health`, so on an installed server that needs step 2b: forwarding
  `/node/graphql` when the operator turns it on (maintainer, 2026-11-25).
  Until then, and on servers that leave it off, companies are made with
  `openledger company add`.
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
2. **`me`** and the ledger label, and CORS answers a preflight with
   `Access-Control-Max-Age`.
   2b. **The node endpoint through the installer's proxy, opt-in**: off on
   new and upgraded servers until the operator turns it on; OPERATIONS
   says what typing the operator key into a browser means.
   2c. **Rate limits per key** (maintainer, 2026-11-25): a request with a
   valid key counts against that key's budget, not its IP address's, so
   people behind one office address don't share 60 a minute; requests
   without a valid key stay counted per IP. The limits become settings
   within fixed bounds.
3. **Account metadata** — fixes the metadata names and formats.
4. **Entry and posting metadata**, links readable, the size cap.
5. **Ledger records and dimensions** — fixes `custom` or `event`.
6. **`register`**, with metadata filters.
7. **Reports:** the fiscal year start and the Net Income split, P&L detail,
   aging, by payee, then grouping by metadata.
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

## Unit 2: what it adds to the schema

Written before the code, for the UI to read (maintainer, 2026-11-25: the UI
builds only on what the node has shipped, so it reads this now and builds
it once unit 2 is committed). Decided 2026-11-25: the label is a ledger
record; `me` gives the role, with `OPERATOR` for the node's key, and the
field names the key may run.

A company's endpoint (`docs/api/schema.graphql`):

```graphql
"""What a key is on this company."""
enum CallerRole {
	READ
	WRITE
	ADMIN
	"""The node's own key: everything, on every company of this node."""
	OPERATOR
}

"""Who is calling, and what they may do here."""
type Me {
	"""The company's name: the one in the URL."""
	ledger: String!
	"""The company's display label; none until one is set (show `ledger`)."""
	label: String
	role: CallerRole!
	"""The person's user id; none for the operator key."""
	userId: String
	"""The person's name; none for the operator key."""
	name: String
	"""The last day the key works; none when it does not expire."""
	expires: Date
	"""
	Every root query and mutation of this endpoint the key may run here,
	by field name, sorted: left out are those its role forbids and those
	this node's settings refuse (the bank feed's fields where Plaid is off
	for this company on this node, the sandbox tools unless Plaid is in
	sandbox, `updateBankWebhooks` without a `plaid.webhookUrl`, the people
	fields without an access list and their changes off `auth.adminNodes`).
	A field listed can still fail on its arguments or on Plaid itself.
	"""
	allowedFields: [String!]!
}

# QueryRoot gains (any key):
me: Me!

# MutationRoot gains (admin or operator):
"""
Set the company's display label: spaces at either end dropped, then
1–100 characters with no control or invisible character (the rule for a
person's name). Refused with `INVALID_INPUT`. Returns the label as kept.
"""
setLabel(label: String!): String!
```

The node endpoint (`docs/api/node-schema.graphql`):

```graphql
# LedgerInfo gains:
"""The company's display label; none until one is set, or when not served."""
label: String

# addLedger gains an argument: the first label record, written once the
# company starts (same rule as setLabel; refused before anything is made).
addLedger(name: String!, settings: String, newMeshPorts: String, label: String): LedgerInfo!
```

The rest of the unit:

- **The record:** `YYYY-MM-DD event "openledger-label" "Acme Plumbing LLC"`,
  dated the day it is set, signed and replicated as any entry. The latest
  wins in the order the access records use (lamport, then content id), so
  every node of the mesh shows the same label. Any node of the mesh may
  write one (unlike access records, `auth.adminNodes` does not apply). A
  line typed into the `.bean` is operator input, as for any record. Unit
  5's choice between `custom` and `event` for the UI's records is still
  open; the label follows the access records.
  Each carries `by` (the user id, or `operator`) and a fresh `record`
  value, as an access record does, so going back to an earlier label is a
  new record rather than a duplicate of the old one.
- **`me` for the operator key:** role `OPERATOR`, no user id, name or
  expiry, every field. A loopback node with auth off answers the same, less
  the admin API it refuses there (`NO_ACCESS_LIST`).
- **`allowedFields`** comes from the rule `AccessControl` enforces
  (`ADMIN_FIELDS`, `WRITE_QUERY_FIELDS`, the operation type), so the two
  cannot disagree; a test checks every root field of the schema against it.
  It also leaves out what this node's settings refuse (UI review,
  maintainer 2026-11-25): Plaid is set per company per server, so only the
  server holding the bank feed lists its fields (`PLAID_NOT_ENABLED`
  elsewhere), and only a sandbox one lists `connectSandboxBank`,
  `fireSandboxWebhook` and `resetSandboxLogin` (`PLAID_SANDBOX_ONLY`), and
  only one with a `plaid.webhookUrl` lists `updateBankWebhooks`
  (`PLAID_NO_WEBHOOK_URL`; review). A
  test sends every field left out and expects its refusal. Names are bare:
  no name is both a query and a mutation (the role lists already rely on
  that), and a test keeps it so. Subscriptions are not listed (none is
  served over HTTP).
- **`expires`** is the last day in UTC: the node compares it with today's
  UTC date, so a key stops at the next 00:00 UTC.
- **CLI:** `gl-node ledger add NAME --label "…"` and `openledger company
  add NAME --label "…"`.
- **CORS:** the preflight answer carries `Access-Control-Max-Age: 7200`
  (two hours, the most Chromium keeps). A browser that cached it still
  sends the real request, and the request guard still refuses an origin
  that left the list.
- **`setLabel`** joins `ADMIN_FIELDS`.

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
  asks for it only to create a company and keeps it nowhere, and an
  installed server takes it from a browser only once its operator turns
  the node endpoint on (step 2b).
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
