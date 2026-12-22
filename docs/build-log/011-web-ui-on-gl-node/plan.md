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
  - **A person's screen settings** (the UI's item 25, 2026-12-08): one text of
    a few KB per person and company, which the UI writes and reads (Home's
    cards, their order, the period). A query for the caller's own and a
    mutation that replaces it, for any key, read keys included; nobody else's
    is reachable. In the store, never the `.bean`, synced between the
    company's servers, the latest save winning. The UI comments on the exact
    GraphQL before it is built; until then the browser keeps them.
  - 015 must settle for it: every mutation needs a write key today, so this
    one is an exception to that rule; the operator key is no person, so whose
    settings it has; and what "latest" means when two servers' clocks differ.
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
   2a. **The trial balance per currency** (the UI's api-gaps item 11,
   2026-11-27): each row's debit and credit, and both totals, by currency,
   as the balance sheet and income statement already are.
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
   several periods from one read (items 12 and 7), then the statement of
   cash flows (0.9.0), aging, by payee, then grouping by metadata.
8. **The ledger file:** both downloads (`bean-check` decided here), then
   adding entries from a file. In 0.11.0, beside it: a QuickBooks Online
   chart of accounts, imported (from its CSV export, then its API; see
   *Planned for 0.11.0* below).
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

## Unit 2a: what it adds to the schema

Written before the code, for the UI to read. `trialBalance` adds every
currency of an account into one `debit` or `credit` figure, so `10 USD`
and `5 EUR` read as `15` with no currency (the UI's api-gaps item 11). The
new fields give each currency on its own, as `balanceSheet` and
`incomeStatement` already do. They are added beside the old ones rather
than replacing them, so one UI works with nodes on 0.5.0 and on the next
release while they are upgraded one by one. The old four are marked
deprecated, and are removed later under *Breaking*.

A company's endpoint (`docs/api/schema.graphql`):

```graphql
# TrialBalanceRow gains:
"""
The account's balance in each currency where it is positive (a debit),
sorted by currency. A currency where the balance is zero is in neither
list.
"""
debits: [Amount!]!
"""
The account's balance in each currency where it is negative (a credit),
as a positive number, sorted by currency.
"""
credits: [Amount!]!

# TrialBalance gains:
"""
The sum of every row's `debits`, per currency, sorted by currency. Every
currency posted to is in both totals, even one that nets to zero on every
account: `0` where it has none.
"""
totalDebits: [Amount!]!
"""The sum of every row's `credits`, per currency, as `totalDebits`."""
totalCredits: [Amount!]!

# Deprecated, still served: TrialBalanceRow.debit and .credit, and
# TrialBalance.totalDebit and .totalCredit ("adds every currency into one
# figure: use debits, credits, totalDebits and totalCredits").
```

The rest of the unit:

- **`exact`** keeps its meaning, every figure on the row or in the report,
  so it now covers the new figures as well as the old. Each per-currency
  total is the exact sum, rounded once if at all.
- **What matches:** in a currency no entry converts into or out of (no
  cost `{}` or price `@`), `totalDebits` equals `totalCredits`, but for
  dust past the 28th decimal place: I1 adds an entry's amounts as
  `Decimal`s, which round a sum needing more than 28 digits (T76's
  residual), so an entry holding `1000` and `10^-28` can be admitted that
  far out of balance (found in review; checked by booting such a `.bean`).
- **An account that nets to zero** in every currency stays listed, with
  both lists empty, as it is listed today with `0` and `0`.

## Unit 2b: the node endpoint through the installer's proxy

The node already serves `/node/graphql` to the operator key only (401 for
any other, as a wrong key anywhere), counts its requests apart, and reads
the client's address behind Caddy (`trustedProxies`). What keeps a browser
from it is the installer's Caddyfile, which forwards `/graphql`,
`/ledgers/*` and `/health` and answers 404 to the rest. So the unit is the
installer's alone. Decided (maintainer, 2026-11-27): a command turns it on
and off; any address may reach it, with an optional list.

- **`openledger node-endpoint [on [--from ADDRESS]… | off]`.** Alone, it
  says which: `off`, `on` (any address), `on, from …`, or `custom` (the
  file edited by hand). `on` and `off` take the lock the other changes
  take, write the file, restart Caddy (seconds; the node keeps running),
  and put the old file back if Caddy does not come up. `on` again replaces
  the list; `on` with no `--from` opens it to any address.
- **Where it lives:** `/opt/openledger/caddy/node-endpoint.caddy`, which the
  Caddyfile imports, inside the site block, before its catch-all `404`.
  The command owns that file: the installer writes it, off, only when it
  is missing, so a re-run and an upgrade keep the setting with no new
  installer option to carry. A file edited by hand is kept beside it
  (`.edited`) when the command next writes it. Turned on, it holds a
  matcher for `path /node/graphql` (and `remote_ip …` with a list) and
  forwards it to the node; others get the same `404` as today.
- **The installer** takes `--node-endpoint`: at the end of the run it turns
  the endpoint on if it is off, and leaves an endpoint already on as it is
  (its list too). Without the option nothing changes, so turning it off is
  the command's alone.
- **An address** is an IPv4 or IPv6 address, or a range (`/0`–`/32`,
  `/0`–`/128`), checked strictly before it goes into the Caddyfile:
  nothing else reaches the file.
- **`openledger status`** says which, beside HTTPS.
- **A Caddyfile edited by hand** (the installer then left its own beside it
  as `Caddyfile.new`) may lack the import: the command refuses, saying so,
  rather than writing a file Caddy never reads.
- **OPERATIONS** gains *The node endpoint in a browser*: the operator key
  opens every company on the server, so a page or extension that reads it
  has them all. Use a browser profile kept for it, a person's own admin key
  for one company's work, `--from` where the address is fixed, `off` when
  it is not needed, and how to change the key (`GL_NODE_API_KEY` in
  `/opt/openledger/env`, then recreate the node).
- **Proof:** the gate runs the command's own functions (the file it writes
  for each setting, and the address rule) from `install.sh`, and checks
  the Caddyfile and the installer's first file. `scripts/rehearse_install.sh`
  gains the end-to-end checks, run on Lima VMs: `404` by default, `401`
  without the key and an answer with it once on, `404` from an address not
  listed, `404` again after `off`, and on kept through a second install.

## Unit 2c: rate limits per key

Today every GraphQL request counts against its address, 60 a minute per
company, so the people of one office share 60. Decided (maintainer,
2026-11-25 and 2026-11-28): a request with a valid key counts against that
key's own budget; one without stays counted by address; both limits are
node settings within fixed bounds; the operator key is counted like a
person's.

- **Two settings,** in the node config: `http.rateLimit.perKey` (default
  `120`) and `http.rateLimit.perAddress` (default `60`), GraphQL requests
  a minute; boot refuses either outside `10`–`6000`. One value for every
  company on the node.
- **Per key, per company:** a caller the company accepts (a person, by
  user id, so a replaced key keeps the budget; the operator key, as
  `operator`) is charged to that company's own table by identity, at
  `perKey`, whatever address it comes from. People behind one address no
  longer share a budget. The operator key has a budget on each company, as
  a person with keys on two companies has one on each.
- **Per address:** everyone else (no key, a wrong key, a company not
  served) shares the strangers' table per address, at `perAddress`, as
  today; a stranger's `429` still comes at the same count whatever company
  name it tries. A node with auth off (loopback only) has no keys to tell
  callers apart: its callers stay counted per address, at `perAddress`,
  in each company's table, as today.
- **The node endpoint** (`/node/graphql`) charges the operator key by
  identity at `perKey`, in a table of its own, and anyone else per address
  at `perAddress`, before the `401`. Today it charges every request by
  address before the key check.
- **Not changed:** `/health` (120 a minute per address) and Plaid's webhook
  routes; the 64 requests at once per company; the query cost limits.
  Those protect the node's capacity: the per-key limit brakes one caller.
- **The answer past a budget** stays `429` with `RATE_LIMITED`.
- **Proof:** tests as a UI's calls: two people behind one address each get
  `perKey`; one person from two addresses shares one; a wrong key from an
  address that a person also uses spends the strangers' budget, not the
  person's; the operator key has a budget per company and on the node
  endpoint; auth off stays per address; the settings' defaults, bounds and
  refusals.

## Unit 3: account metadata

Written before the code, for the UI to read. Decided (maintainer,
2026-11-28): an account carries a `ui-id` UUID beside its name (the UI keys
on it); a later change is a record, the latest winning; a client writes
`ui-` keys only. Decision 13 stands: gl-node stores and returns `ui-` keys
and checks their form and size, never what they mean, `ui-id` included.

A company's endpoint (`docs/api/schema.graphql`):

```graphql
"""A metadata entry: a key and its text."""
type Metadata {
	key: String!
	value: String!
}

"""A metadata entry to write: a `ui-` key and its text."""
input MetadataInput {
	key: String!
	value: String!
}

# Account gains:
"""
The account's metadata, sorted by key: every key of its `open`s but the
node's own (`openledger-…`), overlaid by its account records
(`updateAccount`), each key's latest value winning; a key whose latest
value is empty is left out.
"""
metadata: [Metadata!]!

# openAccount gains an argument:
openAccount(name: String!, date: Date!, currencies: [String!], metadata: [MetadataInput!]): Boolean!

# MutationRoot gains (write role, like openAccount):
"""
Change an account's metadata: only the keys given change, and an empty
value clears a key. Written as an account record, signed and replicated.
Refused with `INVALID_INPUT` for a key that is not `ui-` and Beancount's
key form, a key given twice, no key at all, or a value with a control
character; `NO_SUCH_ACCOUNT` for an account never opened. A closed
account may change.
"""
updateAccount(name: String!, metadata: [MetadataInput!]!): Boolean!
```

The rest of the unit:

- **The record:** `YYYY-MM-DD event "openledger-account" "Assets:Bank"`,
  dated the day it is written, with the `ui-` keys it changes, `by` (the
  user id, or `operator`) and a fresh `record` value, as the label
  record does. A line typed into the `.bean` is operator input.
- **The order:** an account's `open`s and its records form one sequence,
  in the order the label and access records use (lamport, then content
  id); for each key the latest value wins, so two people changing
  different keys at once both keep their change. An `open` with no
  lamport (typed by hand before it was adopted) comes first. From an
  account record only `ui-` keys count; its `by` and `record` are its own.
- **The keys the UI writes** (its conventions, not gl-node's): `ui-id` (a
  UUID, written by the UI at `openAccount` and never changed), `ui-name`,
  `ui-code`, `ui-category` (one of the 13), `ui-subtype`. Every value is
  text, written quoted in the `.bean`; dates as `YYYY-MM-DD`, numbers as
  plain decimals. A `ui-schema` record naming the conventions' version
  waits for unit 5, with the record style for the UI's own records.
- **Limits:** the existing ones, 100 keys on a directive and the body
  string rules; and, new here, a key written through the API is at most
  100 characters and a value at most 1,000, so a write key cannot put megabytes into a record every
  node keeps forever.
- **Proof:** tests as the UI's calls: open with metadata and read it back;
  change a key, clear a key, two records changing different keys;
  the order across a restart and in the other arrival order; each
  refusal; a hand-typed `open`'s keys and record. An account record
  replicates as every `event` does: the peer path treats only access
  records apart, so the existing convergence tests cover it.

## Unit 4: entry and posting metadata, entries by link

Written before the code, for the UI to read. Decided (maintainer,
2026-11-29): every entry the UI writes carries a `ui-id` UUID (the UI's, as
on accounts); `journal` gains `link:`. An entry never changes once written
(the books only grow): changing its metadata later is a correction (entry
014), so there is no `updateTransaction`.

A company's endpoint (`docs/api/schema.graphql`):

```graphql
# TransactionInput gains:
"""
The entry's own metadata: `ui-` keys, as on `openAccount` (at most 100
characters, each once; a value of at most 1,000 characters, not empty, no
control character). Part of the entry's content, so of its txid.
"""
metadata: [MetadataInput!]! = []

# PostingInput gains:
"""The line's own metadata, by the same rule."""
metadata: [MetadataInput!]! = []

# Transaction gains:
"""Every key of the entry but the node's own (`openledger-…`), sorted by key."""
metadata: [Metadata!]!

# Posting gains:
"""Every key of the line, sorted by key."""
metadata: [Metadata!]!

# journal gains an argument:
"""
`link`: only the entries carrying this link (written without its `^`),
with `account`, `from` and `to` if given too; paged after the filter.
"""
journal(account: String, from: Date, to: Date, link: String, limit: Int! = 100, offset: Int! = 0): [Transaction!]!
```

The rest of the unit:

- **What a `ui-id` does:** an entry's content is its id, so two entries
  that look alike (one day, one amount, one payee) are one entry unless
  something tells them apart. With a `ui-id` each is its own; a retried
  request, carrying the same `ui-id`, is still the same entry, and
  `alreadyExisted` says so.
- **The keys the UI writes** (its conventions): `ui-id`, `ui-type`,
  `ui-ref`, `ui-customer` / `ui-vendor`, `ui-due` (`YYYY-MM-DD`),
  `ui-product` on a line; dimensions (`ui-dim-…`) wait for unit 5.
- **Limits:** the existing ones (100 keys on an entry, 100 on all its
  lines together, the size cap), and the account rule for each key and
  value. The size check before a write counts the metadata (the account
  unit's review: its `open` arm left it out). The 100 keys on a record are
  counted as it will be stored, the envelope this node stamps included
  (this unit's review: 96 to 100 client keys passed and every peer then
  refused the record), for `openAccount`, `updateAccount` and the label
  too; so an entry takes at most 95 or 96 client keys, an `open` 96 or 97.
- **Not changed:** bank imports write entries without metadata, as today.
- **Proof:** tests as the UI's calls: an entry and its lines with
  metadata read back through `journal` and `appendTransaction`'s answer;
  two look-alike entries with different `ui-id`s are two, a retry with
  the same one is `alreadyExisted`; `journal(link:)` alone and with an
  account and dates, paged; each refusal; the size check's estimate with
  metadata; an entry typed into the `.bean` with metadata.

## Unit 5: the UI's own records, and dimensions

Written before the code, for the UI to read. Decided (maintainer,
2026-11-29): the UI's records are `event` directives, as the label and
account records are, so every node already reads, signs and replicates
them and a mesh upgraded one server at a time keeps working (`custom`
stays refused, CT-15); the API is generic. gl-node checks a record's form
and size, never what it means (decision 13): which types there are and
how each folds is the UI's.

A company's endpoint (`docs/api/schema.graphql`):

```graphql
"""One of the UI's records: an `event` whose type starts with `ui-`."""
type LedgerRecord {
	"""Its content id."""
	id: String!
	date: Date!
	type: String!
	description: String!
	"""Every key but the node's own (`openledger-…`), sorted: `by` and `record` among them."""
	metadata: [Metadata!]!
}

# QueryRoot gains (any key):
"""
The records of `type`, in the order the access and label records fold in
(lamport, then content id), paged; weighed like `journal`.
"""
records(type: String!, limit: Int! = 100, offset: Int! = 0): [LedgerRecord!]!

# MutationRoot gains (write role, like appendTransaction):
"""
Write one of the UI's records, dated `date` or today (UTC). `type`: `ui-`
then lowercase letters, digits and `-`, at most 100 characters;
`description`: 1 to 1,000 characters, no control character; `metadata`:
`ui-` keys by the account rule (an empty value allowed: the UI decides
what it means). The node adds `by` (the user id, or `operator`) and a
fresh `record` value, so writing the same record twice is two records.
Refused with `INVALID_INPUT`. Returns the record.
"""
writeRecord(type: String!, description: String!, date: Date, metadata: [MetadataInput!]! = []): LedgerRecord!
```

The rest of the unit:

- **Dimensions, in this style** (the UI's conventions, from
  `notes/data-placement.md`): a definition is `event "ui-dimension"
  "project"` with `ui-label` and `ui-level` (`entry` or `line`); a value is
  `event "ui-dimension-value" "P-104"` with `ui-dimension: "project"` and
  `ui-label`; an entry or a line carries `ui-dim-project: "P-104"` (unit
  4's metadata). The UI's `ui-schema` record, `event "ui-schema" "1"`,
  names its conventions' version. Filtering and grouping by `ui-dim-`
  keys come with the register (unit 6) and reports (unit 7).
- **Order and folding:** `records` lists every record of the type in fold
  order; which one is current, or how several combine, the UI works out,
  the same on every node.
- **Limits:** the 100 keys on a record counted as stored (unit 4's fix),
  the body rules, and the API rule for each key and value.
- **Typed into the `.bean` by hand,** a `ui-` event is operator input and
  is listed the same way.
- **Proof:** tests as the UI's calls: a dimension, its values and the
  schema record written and listed in order, paged; the same record
  twice is two; each refusal (an `openledger-` or malformed type, an
  empty or over-long description, a key that is not `ui-`, a read key);
  records survive a restart and keep their order whatever the arrival
  order; one typed into the `.bean`.

## Unit 6: the register

Written before the code, for the UI to read. Decided (maintainer,
2026-11-29): rows newest first by default; a metadata filter only hides
rows, each keeping the account's real balance.

A company's endpoint (`docs/api/schema.graphql`):

```graphql
"""A metadata key and the value a row must carry."""
input MetadataMatch {
	key: String!
	value: String!
}

"""One line of the account, with the account's balance just after it."""
type RegisterRow {
	"""
	`<entry>:<line>`: the entry's `ui-id` (or its txid when it has none),
	then the line's place in the entry, from 0. The same on every node and
	after a restart; unique while no two entries share a `ui-id`.
	"""
	id: String!
	txid: TxId!
	date: Date!
	flag: String!
	payee: String
	narration: String
	"""This line's amount."""
	amount: Amount!
	"""
	The account's balance just after this row, per currency, sorted: every
	line of the account up to and including this one, from its first entry,
	whatever `from`, `where` or the order.
	"""
	balance: [Amount!]!
	"""`true` when every figure in `balance` is exact (T76)."""
	exact: Boolean!
	"""The entry's other accounts, sorted, each once (the split column)."""
	otherAccounts: [String!]!
	"""The entry's metadata, as on `Transaction`."""
	entryMetadata: [Metadata!]!
	"""This line's metadata, as on `Posting`."""
	lineMetadata: [Metadata!]!
}

# QueryRoot gains (any key):
"""
One account's lines in the order every node shares (date, then lamport,
then txid, then the line's place), newest first unless `oldestFirst`, from
`from` to `to` if given, keeping only the rows matching every `where`
(a line's own key decides; without it, the entry's), paged after the
filters. Weighed like `journal`.
"""
register(account: String!, from: Date, to: Date, where: [MetadataMatch!]! = [], oldestFirst: Boolean! = false, limit: Int! = 100, offset: Int! = 0): [RegisterRow!]!
```

The rest of the unit:

- **One order on every node:** a node indexes entries in that order at
  boot but appends the ones that arrive while it runs, so `register` sorts
  the account's entries itself; the balance is folded in that order, so a
  row's balance is the same on every node holding the same entries.
- **The balance** is the account's, per currency, exact until a figure
  needs rounding (T76), as `account(name:)` reports it; an account that
  holds no line yet lists nothing.
- **A line of the account twice in one entry** is two rows, with their own
  places.
- **`where`** matches metadata the client can read (not the node's own
  `openledger-` keys): a line's own value for a key wins over the entry's,
  so `ui-dim-project` set on a line overrides the entry's.
- **Proof:** tests as the UI's calls: the newest page first and the
  balance on each row; `oldestFirst`; `from` and `to` keeping the balance
  from the start; a dimension filter, entry-level and line-level, keeping
  the real balance; paging; the row id from `ui-id` and from txid; a
  late-arriving earlier entry sorted into place; two currencies; an
  account that does not exist.

## Unit 7a: the fiscal year start, and the Net Income split

Written before the code, for the UI to read (its api-gaps item 10).
Decided (maintainer, 2026-11-29): the fiscal year start is a node record
set by an admin, like the label; once one is set, `balanceSheet` shows two
lines in `equity`.

A company's endpoint (`docs/api/schema.graphql`):

```graphql
# Me gains:
"""The company's fiscal year start, `MM-DD`; none until an admin sets one."""
fiscalYearStart: String

# MutationRoot gains (admin or operator):
"""
Set the company's fiscal year start: `MM-DD`, a real day of every year
(`02-29` refused). A record in the books, so every server of the company
splits its balance sheet alike. Refused with `INVALID_INPUT`. Returns the
start as kept.
"""
setFiscalYearStart(start: String!): String!

# BalanceSheet: no new field. With a start set, `equity` holds
# `Equity:Retained-Earnings` (income less expenses dated before the fiscal
# year containing `at`) and `Equity:Net-Income` (from that year's first day
# to `at`), each only when not zero; with none set, `Equity:Net-Income`
# holds every year, as today.
```

The rest of the unit:

- **The record:** `YYYY-MM-DD event "openledger-fiscal-year" "07-01"`,
  with `by` and a fresh `record`, as the label is written; the latest by
  lamport then content id wins, a malformed one passed over. An admin
  sets it, checked again under the lock as `setLabel` does; the two share
  that write path. There is no way back to "no start": setting `01-01`
  splits by calendar year.
- **The fiscal year containing `at`** begins on the latest date with that
  month and day on or before `at`: with `07-01`, `at` 2026-03-31 is in the
  year that began 2025-07-01.
- **Exact:** the split is the exact sums of the two periods (T76), so
  Retained Earnings plus this year's Net Income is the old all-years line.
- **Not changed:** `incomeStatement`, `trialBalance`, and `balanceSheet` with
  no start set.
- **Proof:** tests as the UI's calls: no start, one line as today; an
  admin sets `07-01`, the two lines at a date in the year and on its first
  day; `me` shows it; a writer is refused, `02-29` and malformed starts are
  refused; the latest of two records wins whatever the arrival order; the
  two lines add up to the old line.

## 0.6.0: sandbox webhooks (the UI's api-gaps items 16 and 17)

Written before the code. Decided (maintainer, 2026-11-30): both go into
0.6.0, before its tag.

No new field. What changes (`docs/api/schema.graphql`, descriptions only):

```graphql
# MutationRoot, fireSandboxWebhook: "Needs plaid.webhookUrl" is added; without
# one it is refused, PLAID_NO_WEBHOOK_URL, nothing sent, and `me` leaves it
# out, as updateBankWebhooks already is.
fireSandboxWebhook(itemId: String!, webhookCode: String! = "SYNC_UPDATES_AVAILABLE"): Boolean!

# MutationRoot, connectSandboxBank: with plaid.webhookUrl set, the bank gets
# it at once, as a bank connected through Link does from its link token.
connectSandboxBank(institutionId: String! = "ins_109508"): ConnectedBank!
```

- **Item 16:** without a URL, Plaid refuses the fire (`SANDBOX_WEBHOOK_INVALID`),
  so `me` offered a button that could only fail. `fireSandboxWebhook` joins
  `WEBHOOK_FIELDS`; the service refuses it after its sandbox check (on
  production it is still `PLAID_SANDBOX_ONLY`), before any call.
- **Item 17:** `/sandbox/public_token/create` takes `options.webhook`; the
  node sent none, so a sandbox bank had no webhook until
  `updateBankWebhooks`. It sends the ledger's URL when there is one, nothing
  when there is none.
- **Proof:** `me` without a URL leaves both webhook fields out, and both are
  refused; with one, both listed; the fire without a URL sends nothing; the
  sandbox connect's request carries the URL with one and no `options`
  without.

## Ruled, a unit after 0.6.0: several periods from one read (item 12)

Ruled (maintainer, 2026-11-30), on the UI's question of 2026-11-28: the
node will serve several periods from one read, `incomeStatement(periods:)`
and `balanceSheet(dates:)`, every column from one snapshot, so a write
between requests cannot make the columns disagree. The UI subtracts
figures from one response with a decimal library, never JavaScript
numbers. Its schema is written here before its code, as for every unit.

## Planned for 0.9.0, after items 12 and 7: the statement of cash flows

Decided (maintainer, 2026-12-05): gl-node adds a statement of cash flows,
the unit after items 12 and 7, in 0.9.0. It is a new report, not a gap
in the old app's: the old app had the Profit and Loss, the Balance Sheet
and the Trial Balance only, so neither the UI's `docs/api-gaps.md` nor its
parity checklists list it. QuickBooks has one among its standard reports
(*Statement of Cash Flows*).

Known now, to start the design from:

- **The indirect method:** net income for the period, adjusted by the
  change in each balance sheet account other than cash, grouped into
  operating, investing and financing; then cash at the start and end of
  the period, and the check that the net change equals their difference.
- **One snapshot:** it reads the same snapshot as items 12 and 7's
  `incomeStatement(periods:)` and `balanceSheet(dates:)`, so its figures
  agree with theirs, and it can take several periods the same way.
- **The decision it needs first:** how each account is sorted into cash,
  operating, investing or financing. A `ui-` key on the account, a rule
  from the account's QuickBooks type and detail type (the UI already
  writes them as `ui-type` and `ui-detail-type` on the `open`), or both, with a default for an account that has neither.

Asked at the unit's design questions: the sorting above and its default;
which accounts count as cash; the query's shape and its periods; amounts
per currency, as the other reports give them; how an account opened,
closed or with no activity in the period shows; and the UI's own item
for it in `docs/api-gaps.md`, which the UI session adds.

## Unit 14: compressed answers (the UI's api-gaps item 14)

Written before the code. Decided (maintainer, 2026-11-30): this unit, then
item 13 (newest-first journal, and page types carrying a total from one
read), then the rest of the UI's list.

No schema change: the same answers, smaller on the wire. Today every answer
is plain JSON, from the node and through the installer's Caddy alike (its
Caddyfile has no `encode`); the UI's default Transactions range on the
10,000-entry test company is 1.27 MB.

- **What:** `tower-http`'s `CompressionLayer` on the GraphQL routes
  (`/graphql`, `/ledgers/{name}/graphql`, `/node/graphql`), gzip and
  brotli, for an answer of 1 KiB or more to a client whose
  `Accept-Encoding` asks for one; anything else as today. Not `/health` or
  Plaid's webhook route: their answers are a few bytes. The node does it,
  not Caddy, so a node reached directly (a laptop, the UI's tests on
  `target/release/gl-node`) gets it too; Caddy passes it through.
- **The level, set rather than left to the library:** one fast level for
  both (gzip 4, brotli 4), chosen by measuring on the 1.27 MB answer: size
  and time per answer, beside plain. The measurement goes in the log; if
  either level costs more than it saves, the unit says so before it
  ships.
- **Not affected:** what an answer says, its status and headers but
  `Content-Encoding`, `Vary: Accept-Encoding` and `Content-Length` (gone
  when compressed); the request line, which records no size; the body
  limit, which is the request's.
- **BREACH:** compression can leak a secret in an answer when an attacker
  can make the victim's browser send requests that reflect text of the
  attacker's and watch their sizes. Keys travel in the `X-Api-Key` header,
  never a cookie, so a third party's page cannot make a browser send a
  keyed request. The answers carrying a secret (a granted key, a Link
  token, an invitation or its reply) are small, so never compressed, asked
  for by a key holder, and reflect no third party's text.
- **Proof:** tests as a browser asks: `Accept-Encoding: gzip, br` gets a
  compressed answer that decompresses to the same JSON; none, or an answer
  under 1 KiB, gets plain JSON as today; `/health` is never compressed;
  `Vary` is set. A revert check takes the layer off.

## Unit 13: the journal newest first, and pages with their total (item 13)

Written before the code, for the UI to read (its api-gaps item 13).
Decided (maintainer, 2026-11-30): the total comes in page types answered
from one read of the books, so it always matches the page beside it; and
`journal` lists in the order every node shares, both ways.

A company's endpoint (`docs/api/schema.graphql`):

```graphql
# QueryRoot: journal gains newestFirst; its order is the shared one.
journal(account: String, from: Date, to: Date, link: String,
        newestFirst: Boolean! = false, limit: Int! = 100, offset: Int! = 0): [Transaction!]!

"""`journal`'s page and the number of entries its filters match, from one read."""
journalPage(account: String, from: Date, to: Date, link: String,
            newestFirst: Boolean! = false, limit: Int! = 100, offset: Int! = 0): JournalPage!

"""`register`'s page and the number of rows its filters match, from one read."""
registerPage(account: String!, from: Date, to: Date, where: [MetadataMatch!]! = [],
             oldestFirst: Boolean! = false, limit: Int! = 100, offset: Int! = 0): RegisterPage!

type JournalPage {
  entries: [Transaction!]!
  """Entries matching the filters, before `limit` and `offset`."""
  total: Int!
}

type RegisterPage {
  rows: [RegisterRow!]!
  """Rows matching the filters, before `limit` and `offset`."""
  total: Int!
}
```

- **The order:** date, then lamport, then txid (`display_order`, which boot
  and `register` use). Today `journal` lists boot's order then arrival's,
  so an entry received out of date order lists last until a restart, and
  two nodes can disagree. The read model remembers whether its entries
  are still in that order (a live entry dated before the last one breaks
  it); while they are, nothing is sorted, otherwise the matching entries
  are, per request.
- **The total** counts what the filters keep before `limit` and `offset`,
  in the same pass over the same read as the page. `journal` and
  `register` stay as they are (the order fix aside); the page types are
  new fields beside them.
- **Weight:** as `journal` (M-45), by the page asked for.
- **Proof:** tests as the UI's calls: an entry appended dated before the
  others lists in its place, oldest first and newest first, the one the
  other's reverse; `journalPage` and `registerPage` give the page and the
  total of the filters (account, dates, link, `where`) whatever the page;
  a page past the end is empty with the total still right.

## Unit 1b: ignored bank transactions, listed and restored (item 1)

Written before the code, for the UI to read (its api-gaps item 1: the
Excluded tab, and its *Undo*). Decided (maintainer, 2026-11-30): a
transaction ignored before this unit, whose details were not kept, is
listed and its restore refused; and Plaid's changes reach an ignored
transaction as they reach a waiting one.

A company's endpoint (`docs/api/schema.graphql`), on the node holding its
banks, as `bankInbox` (a write key; `PLAID_NOT_ENABLED` elsewhere):

```graphql
# QueryRoot gains:
"""
The transactions ignored in this ledger's bank inbox: of bank `itemId`, or of
every bank; the latest ignored first, `first` of them (at most 1000) from
`offset`. A write key.
"""
ignoredBankTransactions(itemId: String, first: Int! = 200, offset: Int! = 0): IgnoredBankPage!

type IgnoredBankPage {
  """How many are ignored (of this bank, when one was asked for)."""
  total: Int!
  transactions: [IgnoredEntry!]!
}

type IgnoredEntry {
  transactionId: String!
  itemId: String!
  """When (RFC 3339, UTC) and by whom (a user id, or `operator`)."""
  ignoredAt: String!
  ignoredBy: String!
  reason: String
  """
  The transaction as it waited, kept up to date with Plaid's changes; null
  for one ignored by an older node, which kept none (it cannot be
  restored).
  """
  transaction: InboxEntry
}

# MutationRoot gains:
"""
Put ignored transactions back in the bank inbox (011), up to 200 a call, to
be booked or ignored again. Each is restored or refused on its own:
`NOT_IGNORED`, `NO_DETAILS` (ignored by an older node: nothing to put back),
`BANK_NOT_CONNECTED` (its bank disconnected since), `BANK_INBOX_FULL`. A write key.
"""
restoreBankTransactions(transactionIds: [String!]!): [BankBooking!]!
```

- **Kept from now on:** `ignoreBankTransactions` keeps the transaction as
  it waited (`IgnoredTransaction.transaction`, read as none from an older
  file), so the list can show it and a restore can put it back.
- **Plaid's changes:** a fetch updates an ignored transaction's kept
  details as it updates a waiting one, and drops an ignored one Plaid
  removed (it will not be sent again). The fetch's `updated` and `dropped`
  still count waiting ones only.
- **Restore** moves it from ignored to waiting, as it was before the
  ignore but with Plaid's latest; `fetchedAt` stays its first. The inbox's
  cap (20,000 waiting) applies.
- **`me`:** both fields join the bank feed's lists (left out where Plaid
  is off) and the write fields.
- **Proof:** tests as the UI calls them: ignore two, list them latest
  first with their details, who and why; restore one, it waits again and
  is listed no more; restore it twice, `NOT_IGNORED`; an old-format
  ignored entry is listed with no transaction and refused `NO_DETAILS`;
  Plaid modifying an ignored one updates it, removing it drops it; a read
  key is refused both.

## Unit 5b: the bank feed's entries of an account (item 5)

Written before the code, for the UI to read (its api-gaps item 5: the
Posted tab). Decided (maintainer, 2026-12-01): a link prefix on `journal`,
not a flag of the bank feed's own nor a metadata key. Every entry the feed
writes (`syncBank`, `classifyBankTransactions`) carries one link,
`^plaid-<transaction id>`, and the node already takes any `plaid-` link
for a booked transaction when it looks for duplicates; so the prefix finds
every entry already in the books, with nothing written again.

A company's endpoint (`docs/api/schema.graphql`):

```graphql
# QueryRoot: journal and journalPage gain linkPrefix.
journal(account: String, from: Date, to: Date, link: String, linkPrefix: String,
        newestFirst: Boolean! = false, limit: Int! = 100, offset: Int! = 0): [Transaction!]!
journalPage(account: String, from: Date, to: Date, link: String, linkPrefix: String,
            newestFirst: Boolean! = false, limit: Int! = 100, offset: Int! = 0): JournalPage!
```

- **`linkPrefix`:** only the entries with a link that starts with it,
  written with or without its `^`, as `link`. With the other filters it
  narrows further (all of them must hold), before the paging and the
  total. The Posted tab: `journalPage(account: <the mapped account>,
  linkPrefix: "plaid-", newestFirst: true)`.
- **An empty prefix** keeps every entry with a link at all; no prefix
  keeps every entry, as before.
- **Weight and order:** unchanged (unit 13): the page asked for, the
  shared order.
- **Proof:** tests as the UI calls it: the feed's entries of one account,
  newest first with their total, and not an entry typed by hand nor one
  linked by an invoice (`^inv-…`), nor the feed's entry of another
  account; `^plaid-` as `plaid-`; with `link`, both hold.

## Unit 2d: the inbox by bank account (item 2)

Written before the code, for the UI to read (its api-gaps item 2: the
account cards with their waiting counts, and the table of one account's
transactions). Decided (maintainer, 2026-12-01): an `accountId` argument,
and the count per account on the inbox's page, from the same read; and
the ignored list takes `accountId` too, so the Excluded tab follows the
chosen account. Named 2d, as the log has units 2 to 2c.

A company's endpoint (`docs/api/schema.graphql`), on the node holding its
banks; a write key, as before:

```graphql
# QueryRoot: bankInbox and ignoredBankTransactions gain accountId.
bankInbox(itemId: String, accountId: String,
          first: Int! = 200, offset: Int! = 0): BankInboxPage!
ignoredBankTransactions(itemId: String, accountId: String,
                        first: Int! = 200, offset: Int! = 0): IgnoredBankPage!

type BankInboxPage {
  """How many transactions wait (of this bank and account, when asked for)."""
  total: Int!
  transactions: [InboxEntry!]!
  """
  How many wait in each bank account (of bank `itemId`, when asked for;
  every account, whatever `accountId`): an account with none waiting is
  not listed. By `itemId`, then `accountId`.
  """
  waitingByAccount: [InboxAccountCount!]!
}

type InboxAccountCount {
  itemId: String!
  accountId: String!
  waiting: Int!
}
```

- **`accountId`:** Plaid's id of the bank account (`connectedBanks {
  accounts { accountId } }`, `InboxEntry.accountId`); with `itemId` too,
  both hold. It narrows the page and `total`, not `waitingByAccount`, so
  one call answers the cards and the table.
- **An ignore an older node wrote** kept its bank (`itemId`) but no
  account; under `accountId` it is not listed (it cannot be restored
  either: `NO_DETAILS`), and is listed by its bank or with every bank, as
  before.
- **Weight:** unchanged, `HEAVY_RESOLVER_COMPLEXITY` each.
- **Proof:** tests as the UI calls them: two accounts of one bank, one of
  another, transactions waiting in each; one account's page and total,
  the counts of every account beside it (and of one bank's with `itemId`);
  an account with nothing waiting left out of the counts; the ignored
  list of one account, an old ignore left out under `accountId` and listed
  without it.

## Unit 18: one heavy request no longer holds up the others (item 18)

Written before the code, for the UI to read (its api-gaps item 18).
Decided (maintainer, 2026-12-01): next after unit 2d; every request to a
company's endpoint runs on the runtime's blocking pool.

- **The cause, measured** (the shipped binary, debug, 10 CPUs; a company of
  10,000 entries and a second company beside it): a year's journal took
  800 ms, and `{ __typename }` to the other company, sent 0.1 s after it,
  took 689 ms — answered as the journal ended, its own work `ms=0`. A
  long read is CPU work with no await to yield at; on an async worker it
  holds that worker, and the tasks waiting on it wait too — a new
  connection's task, spawned by the accept loop onto that worker's
  next-task slot, which no other worker can take. More CPUs do not help.
- **The change:** `graphql_handler` (`/graphql`, `/ledgers/<name>/graphql`)
  runs the request's execution and the building of its JSON answer on a
  thread of the blocking pool (`spawn_blocking`, the runtime's handle
  driving the future there), and awaits it. The worker is free at once.
  Measured with the change: the small request 3 ms beside the same 800 ms
  journal.
- **Unchanged:** the request timeout (30 s) and a client hanging up still
  stop a request at its next await, as before (the blocking thread is told
  when the request's future is dropped); a commit's own write already runs
  detached and finishes. `/node/graphql` (quick admin work, already on its
  own task) and Plaid's webhooks (network waits) stay as they are. On a
  current-thread runtime (most tests) the request runs inline, as before.
- **Limits:** the blocking pool holds at most 512 threads; requests are
  already capped per company (its request slots, `LEDGER_BUSY`) and per
  node (1,024 connections). Compressing a large answer (unit 14) still runs
  on a worker, briefly.
- **Proof:** a test of the shipped binary, as the UI saw it: the heavy
  journal on one company, a small request to another sent while it runs,
  answered before the journal is; and the revert check (the request run
  inline) fails it.

## Unit 6b: a register of an account and its sub-accounts (the UI's step 16)

Written before the code, for the UI to read (its step 16, P&L Detail:
every income and expense account's lines in one request, where one
`register` per account, each weighed as `journal`, fits some 7 accounts).
Decided (maintainer, 2026-12-01): `register` and `registerPage` take
`subaccounts`, after unit 18. Named 6b, as unit 6 is the register.

A company's endpoint (`docs/api/schema.graphql`):

```graphql
# QueryRoot: register and registerPage gain subaccounts.
register(account: String!, subaccounts: Boolean! = false, from: Date, to: Date,
         where: [MetadataMatch!]! = [], oldestFirst: Boolean! = false,
         limit: Int! = 100, offset: Int! = 0): [RegisterRow!]!
registerPage(…the same…): RegisterPage!

type RegisterRow {
  """The account this row is a line of: `account`, or one under it."""
  account: String!
  # …the rest as before
}
```

- **`subaccounts: true`:** the lines of `account` and of every account
  under it (`Income` takes `Income:Sales` and `Income:Sales:Online`, not
  `IncomeTax`), whether or not `account` itself has any (a root such as
  `Income` never does). The rows are grouped by account, in name order;
  within an account, the shared order, newest first unless `oldestFirst`.
  The filters (`from`, `to`, `where`), the paging and `total` run over all
  of them, so the UI pages through the whole report.
- **Each row's balance** is its own account's, just after the row, from
  that account's first entry (as `register`'s always was); `otherAccounts`
  leaves out the row's own account. An entry with lines on two accounts
  under `account` has a row in each.
- **`RegisterRow.account`** is new, on every row: `account` itself when
  `subaccounts` is false.
- **Weight:** unchanged, as `journal`, by the page asked for. Two aliased
  calls (`Income`, `Expenses`) cover the report.
- **Proof:** tests as the UI calls it: a parent with two sub-accounts and
  a grandchild, an account whose name merely starts the same, lines in
  each; the rows grouped by account in name order, each account's
  balances its own, the total across them, a page crossing from one
  account to the next; `from`/`to` and `where` across them; without
  `subaccounts`, as before.

## Unit 3b: the bank's own balance (item 3)

Written before the code, for the UI to read (its api-gaps item 3: each
account card's *Bank: $x* beside *Posted: $y*). Decided (maintainer,
2026-12-01): keep the balances Plaid already sends, with no new call to
Plaid, and give them in the ledger's sign. Named 3b, as unit 3 is account
metadata.

A company's endpoint (`docs/api/schema.graphql`), on `connectedBanks`
(any key, as the bank list is):

```graphql
type BankAccount {
  # …as before
  """
  The bank's balance as Plaid last gave it, in the ledger's sign: a card's
  or loan's (owed) negative, as its liability account shows it. Null until
  Plaid has given one.
  """
  currentBalance: Amount
  """What the bank says can be spent or drawn now, same sign; often null."""
  availableBalance: Amount
  """When this node read the balance from Plaid (RFC 3339, UTC)."""
  balanceReadAt: String
  """When the bank last updated it, when Plaid says (few banks do)."""
  balanceUpdatedAt: String
}
```

- **Where from:** Plaid's `/accounts/get` answer (at `connectBank`,
  `connectSandboxBank` and `refreshBankAccounts`), which carries each
  account's `balances`, until now dropped; and each `/transactions/sync`
  page (`syncBank`, `fetchBankTransactions`, a webhook's), which lists the
  accounts its transactions are of with theirs, when Plaid sends them. A
  page's balances are stored with its cursor. No new Plaid call: the
  figure is as fresh as the last connect, refresh or sync, and the card
  says when (`balanceReadAt`).
- **The sign:** stored as Plaid gives it; turned when shown for an account
  of type `credit` or `loan`. Bank and savings accounts as given.
- **Read with care:** an amount that is not a decimal, or a balance
  without a currency, is skipped (the last good one kept), never a failed
  connect or sync.
- **Proof:** tests as the UI calls it: a bank connected with balances on
  a checking and a credit account, `connectedBanks` showing them (the
  card's turned) and when they were read; a sync page listing the
  checking account with a new balance updates it, an account it does not
  list keeps its own; a refresh updates them; a balance Plaid sends
  unreadable leaves the last one.

## Unit 6c: a register's balance within the period (the UI's step 16)

Written before the code, for the UI to read (its item 19: a P&L Detail's
*Balance* starts at zero on the report's first day, where `balance`
counts from the account's first entry). Decided (maintainer, 2026-12-01):
a new field, `balance` keeping its meaning; then 0.7.0 is cut (2026-12-02:
in place of a 0.6.0 with files).

```graphql
type RegisterRow {
  # …as before
  """
  The account's running sum of its lines from `from` up to and including
  this row, per currency, sorted: zero just before `from`. Without `from`,
  the same as `balance`. Whatever `where` or the order.
  """
  periodBalance: [Amount!]!
}
```

- **Folded as `balance` is:** exactly, per currency, in the shared order
  (T76's per-scale sum), so a figure is spelled as the reports spell it;
  `exact` now covers both (`true` when every figure in `balance` and
  `periodBalance` is). With `subaccounts`, each account's own.
- **Proof:** tests as the report calls it: lines before, on and after
  `from`, in two currencies, oldest and newest first: `periodBalance`
  starts at the first line on or after `from` and runs on; `balance`
  unchanged; with `where`, the sum still counts the lines `where` hides;
  without `from`, the two are equal; with `subaccounts`, each account's.

## 0.7.0: the release preparation

Decided (maintainer, 2026-12-02): no 0.6.0 with release files (its tag
stays on dee54ce); 0.7.0, from main once unit 6c is in, is the first
release with files since 0.5.0. Steps 2 to 4 of `docs/RELEASE.md`:

- **Version** 0.7.0 in `[workspace.package]` and `Cargo.lock`, and the
  installer's `RELEASE_VERSION`; the README's version samples.
- **CHANGELOG:** *Unreleased* becomes `[0.7.0] — 2026-12-02`, with a
  summary, its status, how to upgrade, and its known limits, as 0.6.0's;
  a new empty *Unreleased* above it.
- **`docs/OPERATIONS.md`:** *To 0.7.0* — from 0.6.0 and, since 0.6.0
  shipped no files, from 0.5.0 (0.6.0's notes apply too): no config key,
  no installer change; the bank inbox and the banks' descriptions gain
  fields a 0.6.0 node reads and drops at its next write; rolling back.
- **Proof:** `release.sh`'s own checks (version, installer, image), run by
  the maintainer; the gate here.

## Unit 8: `/health` says when the node started and its books were ready

Asked by the maintainer (2026-12-02), after 0.7.0. Decided: `startAt`, when
the gl-node process started, and `finishedAt`, when this company's ledger
finished starting (its books loaded, its API built) — both fixed for the
node's life, the gap being how long the company took to start; shown where
`version` is.

```json
{ "status": "ok", "heads": 12, "peers": 2, "version": "0.7.0",
  "startAt": "2026-12-02T18:01:07.412Z", "finishedAt": "2026-12-02T18:01:09.880Z" }
```

- **`startAt`:** taken once, as `main` begins; the same on every company's
  `/health` of the node.
- **`finishedAt`:** taken as the company's start ends (`start_ledger`, its
  health state built); a company added later, or restarted (a `ledger
  accept`), has its own.
- **Both** RFC 3339 in UTC, to the millisecond.
- **L-09:** on a loopback node, or with a valid `X-Api-Key`; absent from the
  bare `{"status":"ok"}` a stranger gets from a public node (a start time says
  when the node was last restarted, and so patched).
- **Proof:** tests on the health handler: both there on a loopback node and
  with a key on a public one, absent without; `startAt` no later than
  `finishedAt`; the same on two calls (not the time of the call).

## Unit 8b: a public node may show its version without a key

Asked by the maintainer (2026-12-02): `/health`'s version, without a key,
on his public nodes. Decided: a config switch, off by default, so L-09
holds unless an operator turns it on; the version only — `startAt`,
`finishedAt`, `heads` and `peers` stay behind a key.

- **`http.healthShowsVersion`** (boolean, default `false`): when `true`, a
  public node's keyless `/health` is `{ "status": "ok", "version": "…" }`.
  With a key, or on a loopback node, nothing changes (everything is shown).
- **A new config key:** a node older than the release that adds it refuses
  a config that has it (`deny_unknown_fields`); `docs/OPERATIONS.md` says to
  take it out before rolling back.
- **Proof:** tests on the handler: a public node with the switch off still
  answers `{"status":"ok"}` alone; on, `{status, version}` and nothing else;
  with a key, everything; the config reads the key, false by default.

## Unit 8c: `/health` tells its version without a key, by default

Asked by the maintainer (2026-12-02), after unit 8b (e75afcb): without a key,
`/health` answers `{"status":"ok","version":"…"}` by default, on **every**
node, loopback included (`scripts/run_local_node.sh --source` too). So:

- **The key decides, not the bind:** a valid key (or auth off, loopback
  only) gets everything; no key, or a wrong one, gets the status and the
  version; `heads`, `peers` and the start times need a key on every node.
  `HealthState.public_bind` and `NodeSettings.public_bind`, which decided it
  before, go.
- **`http.healthShowsVersion` is on by default;** `false` gives L-09's bare
  `{"status":"ok"}`.
- **A breaking change:** a loopback node told every caller everything; a
  monitor reading `heads` or `peers` there without a key now gets neither.
  CHANGELOG *Breaking*.
- **What reads the old answer follows:** the shipped-binary test of an
  `init` node, and `scripts/rehearse_install.sh` (a stranger's answer: the
  status and the version, nothing else); the installer already takes either.
- **Proof:** tests: no key or a wrong one, `{status, version}` exactly; the
  switch off, the bare answer; a valid key, everything, switch on or off;
  auth off, everything; the config on by default.

## Unit 21: a restarted company waits for its port (the UI's item 21)

Found by the UI (2026-12-02): `restartLedger` on a company with its own P2P
port (`addLedger(newMeshPorts:)`) sometimes failed, "Failed to bind
sockets", `START_FAILED`, the company left stopped — 4 runs in 18 of the
UI's tests on a busy machine; `acceptLedger` likely the same. 0.7.0's own
release run failed once the same way (`servers_join_a_company_and_all_of_them_replicate`,
restarting `acme` after `ledger accept`). Decided (maintainer,
2026-12-02): this first, then item 20, then 12 and 7.

- **The cause:** a stop closes the company's router and aborts its tasks
  without waiting for them to end; until the endpoint's last holder is
  dropped, its UDP socket stays bound, and the restart binds the same fixed
  port at once. iroh's `Endpoint::close` does not close the socket: it goes
  with the last `Arc` of it, held by every connection's sender (the
  handler's connection cache included) and by iroh's own actor, which close
  aborts without awaiting. Awaiting our own tasks alone would not free it,
  hence the wait for the port.
- **The change:** before binding a fixed `p2p.listenPort`, the endpoint
  waits until the port is free (an IPv4 bind tried every 100 ms) for up to
  5 s, then binds as now; a port still held then fails as before, named in
  the log. A port of the system's choice (0) binds at once. It covers every
  start — a restart, an accept, an add, a node's boot.
- **Proof:** a test on the production builder (port mapper off): a port
  held, let go of 300 ms later, is bound; one held past a short wait fails.

## Unit 20: a timed-out request's 408 a browser can read (the UI's item 20)

Found by the UI (2026-12-02, on a 0.7.0 release build with
`http.requestTimeoutSeconds: 1` and a stalled body): an ordinary answer
to an allowed `Origin` carries `Access-Control-Allow-Origin`, the
timeout's `408` does not, and its body is empty. The browser blocks it, so
the app sees what it sees when the node is down and can only offer an
immediate retry, the one 0.7.0 asks clients not to make.

- **The cause:** `serve_hardened` wraps the whole router in tower-http's
  `TimeoutLayer`, outside the router's `CorsLayer` and its request line;
  the 408 it makes is empty and passes through neither.
- **Decisions (maintainer, 2026-12-02):** the timeout moves inside CORS and
  the request line (outermost first: request line, CORS, timeout, body
  limit, then each route's own layers); every route's 408 carries the
  GraphQL refusal body, `{"errors":[{"message":…,"extensions":{"code":
  "REQUEST_TIMEOUT"}}]}`, the shape of `LEDGER_BUSY` and the other
  refusals; no `Retry-After`: the message says the work may still be
  running and a write may still land, so look before trying again and do
  not retry at once.
- **The change:** a middleware of the node's own,
  `http_server::whole_request_timeout`, in `application_routes`, answers
  the 408 with that body when the request runs past
  `http.requestTimeoutSeconds`; `serve_hardened` no longer applies a
  timeout of its own (the setting stays in `HttpServerSettings`, passed to
  the application by `main`). As before, what times out is dropped: the
  same requests end at the same moment.
- **The request line:** a timed-out request is answered now, so its line
  says `status=408` (`WARN`) where it said `status=- cut_short=true`; a
  client that hangs up is still `cut_short`. The 408 is made outside the
  handler, so its line names no `user` or `operation`, as the cut-short
  line did not.
- **Decided at review (maintainer, 2026-12-02):** the status is **504**,
  not 408. Browsers resend a request answered 408 themselves, unseen by
  the page and whatever its method (Chromium on a reused HTTP/1.1
  connection; Firefox on HTTP/2, so behind Caddy too, and on an HTTP/1.1
  request a second old), so the body would rarely be read and a timed-out
  write would be sent again; they never resend a 504. And the line keeps
  its user: the request line puts an empty caller slot on every request,
  which auth (and `operator_only`) fills, so a timed-out or cut-short
  request a key let through is a key holder's line, not hidden by the
  key-holders filters.
- **Proof:** on the real router with a short timeout, a request from an
  allowed `Origin` held by the ledger's lock is answered 408 with
  `Access-Control-Allow-Origin`, the JSON body and the code, and its line
  says `status=408`; the stalled-body test on `serve_hardened` runs on a
  router with the timeout.

## Unit 3c: an account opened earlier (the UI's question, 2026-12-02)

Asked by the UI (2026-12-02): a bank transaction of 2026-09-07 can't be
booked to `Income:Coding-Services`, opened 2026-12-02 (`ACCOUNT_NOT_OPEN`),
and nothing moves an account's open date. `updateAccount` changes metadata
only, and `openAccount` on a name in use is `ACCOUNT_ALREADY_OPEN`. The
bank feed brings history older than the accounts people make for it. The
UI will open new income and expense accounts on 1970-01-01, which doesn't
help the accounts already made.

- **Decisions (maintainer, 2026-12-02):** a new mutation,
  `openAccountEarlier(name: String!, date: Date!): Boolean!`. `openAccount`
  keeps refusing a name in use. Any account with an `open` qualifies,
  closed or not, unless one of its `close`s is dated before its first
  `open`. This unit runs before 12/7.
- **The mechanism:** nothing is rewritten, because records are signed and
  only added. The mutation writes a second `open` of the account dated
  `date`, signed, with `entered-by`, and gossiped as `openAccount`'s is.
  The ledger already holds such an `open`: since M-09 an account's `open`s
  and `close`s are a set, and a peer's second `open` joins it, at its
  own position (T91 and L-121, in every release since 0.1.0). So no node
  of the mesh, older or newer, needs a change to accept it. Only this
  node's API refused to write one.
- **Nothing held changes meaning:**
  - **Its currencies are the first `open`'s:** the union a transaction
    dated on the first `open`'s date may use. From that date on, the
    union over every `open` is the same as before.
  - **Before the first `open`, the account served nothing:** no entry,
    balance assertion or pad. Only a `close` can sit there (a peer's, or
    a `closeAccount` dated before the opening, which this node accepts),
    which is why that case is refused: the new `open` would leave a
    closed stretch inside the history.
  - **`openedOn` gives the new date:** it already reports the earliest
    `open`.
  - **The account's own keys are unchanged:** the new `open` carries none
    of its own.
  - **Records waiting on the account are admitted:** a peer's
    transaction in the orphan buffer that waited for an `open` is
    admitted at the next drain, as with any `open`. So is a record the
    file holds but doesn't serve, for want of an `open` (a full-envelope
    transaction or `balance` held by H-23 / L-126), at the next boot;
    every replica that receives the `open` does the same.
- **Refusals:**
  - `NO_SUCH_ACCOUNT`: the account was never opened.
  - `OPEN_NOT_EARLIER`: the date is on or after the first `open`.
  - `INVALID_ACCOUNT_NAME`: not an account name, as `openAccount`
    refuses it.
  - `CLOSED_BEFORE_OPENED`: a `close` is dated before the first `open`.
  - `DATE_OUT_OF_RANGE`: the date is outside the file's range.
  - The size checks every write has.
- **For step 8:** the ledger file holds two `open` lines for the account,
  and `bean-check` refuses a second `open` of a name. The downloads must
  write each account's earliest `open` only. A peer's second `open` can
  already put one there.
- **Decided while building (2026-12-02):** `accounts { metadata }` shows
  every key of an account's `open`s, `entered-by` among them, with the
  latest `open` winning (unit 3). So after `openAccountEarlier`,
  `entered-by` names the person who opened the account earlier, as it does
  when another person reopens a closed account. It is kept that way, not
  special-cased: the new `open` is that person's write.
- **Proof:**
  - **On the service:** a transaction dated between the two `open`s is
    refused before and admitted after. The currencies are the first
    `open`'s. Each refusal changes nothing, and the clock doesn't move.
  - **After a restart from the file:** the account still opens on the
    new date.
  - **On a peer:** the peer that receives the `open` admits the same
    transaction.
  - **Through GraphQL:** the mutation and `accounts { openedOn }`; a read
    key is refused.

## 0.8.0: the release preparation

Decided (maintainer, 2026-12-03): release 0.8.0 from main before items 12
and 7, so the UI gets `openAccountEarlier` and the `504` in a release. It
holds units 8, 8b, 8c, 21, 20 and 3c. Steps 2 to 4 of `docs/RELEASE.md`:

- **Version** 0.8.0 in `[workspace.package]` and `Cargo.lock`, and the
  installer's `RELEASE_VERSION`; the README's version samples.
- **CHANGELOG:** *Unreleased* becomes `[0.8.0] — 2026-12-03`, with a
  summary, its status (pilot; the two *Breaking* items are the exceptions
  to additive), how to upgrade, and its known limits (a ledger file with
  an account opened earlier no longer passes `bean-check`); a new empty
  *Unreleased* above it.
- **`docs/OPERATIONS.md`:** *To 0.8.0*, from 0.7.0. It covers:
  - the new config key, `http.healthShowsVersion`;
  - the installer's checks of `/health`;
  - what monitors and clients must change: `/health` without a key, and
    the `504`;
  - records and files: no new kind, no format changes;
  - rolling back, with the key taken out first.
- **Proof:** the gate here; `release.sh`'s own checks (version, installer,
  image) and the upgrade rehearsal from 0.7.0, run by the maintainer.

## Unit 12: several periods from one read (the UI's items 12 and 7)

The first unit of 0.9.0, as ruled on 2026-11-30 (*Ruled, a unit after
0.6.0*, above). *Display columns by* shows a column per week, month,
quarter or year, and *Compare to* puts another period beside each. Today
each column is its own aliased field: each takes its own `ledger.read()`,
so a write between two of them can make the columns disagree, and the
complexity budget (eight heavy fields) admits about seven.

- **Decisions (maintainer, 2026-12-05):**
  - **Two new fields; the existing ones are unchanged.** The ruled
    `incomeStatement(periods:)` would have to return a list from a field
    that returns one report, which breaks the type. So:
    `incomeStatements(periods: [PeriodInput!]!): [IncomeStatement!]!`,
    with `input PeriodInput { from: Date!, to: Date! }`, and
    `balanceSheets(dates: [Date!]!): [BalanceSheet!]!`. Each element is
    today's type.
  - **At most 120 periods or dates.** That covers a week per column over a
    year or a month over five years, each with *Compare to* and a total.
    Over 120 is refused, `TOO_MANY_PERIODS`, before the books are read.
  - **No `trialBalances`:** the Trial Balance shows one date. It can be
    added the same way if asked.
  - **A figure out of range refuses the whole field**, as the single call
    does (T76; unreachable inside the amount cap). The node's log names
    the period. A report with a column missing could be misread as zero.
- **What each element is:** exactly the single call's answer for that
  period or date, read from the one snapshot: `incomeStatements`' element
  *i* equals `incomeStatement(from: periods[i].from, to:
  periods[i].to)`, and `balanceSheets`' element *i* equals
  `balanceSheet(at: dates[i])`, its fiscal year split included (unit 7a:
  each date its own year start). Elements come in the order asked;
  duplicates and overlapping periods are answered as asked; an empty list
  answers an empty list; a period whose `from` is after its `to` answers
  what the single call does (no rows, `net` empty).
- **One read, one pass:** the field takes the read lock once and walks
  the postings once. The dates asked cut the calendar into intervals;
  each posting is added to its interval's sums (a binary search over the
  cuts), and each period's (or each date's) sums are the merge of its
  intervals'. `ExactSum` is exact and order-free (T76): a partial is an
  `i128` sum of mantissas per scale, with its count, so merging two adds
  their sums and counts, and the out-of-range verdict, a verdict on the
  count, is the same as adding one by one. So every element is equal,
  digit for digit, to the single call's. One pass of the postings
  whatever the number of periods.
- **The merges are bounded (from the review, 2026-12-05):** merged
  interval by interval, 120 nested periods over 241 intervals merged
  about 14,400 intervals' sums. So the intervals are the leaves of a
  segment tree, each node the merge of its two children, and a period is
  the merge of at most two nodes a level: 16 at most for 120 periods.
  Measured in release, 120,000 transactions over 500 accounts: one
  `incomeStatement` 20 ms; 120 nested periods 821 ms interval by
  interval, 203 ms with the tree; 120 balance sheets with a fiscal year
  start 842 ms, then 169 ms.
- **Complexity:** so a field of 120 periods is up to about ten reports'
  work, not one, and the two fields don't weigh
  `HEAVY_RESOLVER_COMPLEXITY` (one scan). The budget is rationed, as M-23
  does for `verify`: each weighs half of it, so a request holds one
  `incomeStatements` and one `balanceSheets` and nothing heavy beside them,
  about 0.4 s at that shape.
- **The answer's size** grows with periods × accounts: 120 columns of a
  500-account chart is 60,000 rows. Bounded by the 120, and the HTTP
  answer is compressed (unit 14).
- **Two fields in one request are two reads**, as any two fields are
  today. A screen that needs both kinds in one snapshot is not asked for;
  the cash flow statement (next) reads its own.
- **Proof:**
  - **On the read model:** for ledgers of several accounts, currencies
    and scales, every element of both equals the single call, including
    overlapping, duplicated, unordered and inverted periods, a date
    before the first entry, and a fiscal year start falling inside a
    period. `ExactSum`'s merge equals adding one by one, its out-of-range
    verdict included.
    A period merges at most two nodes a level, covering its intervals
    exactly.
  - **Through GraphQL:** both fields' answers equal aliased single calls;
    121 is refused with `TOO_MANY_PERIODS` and 120 answers; a read key may
    ask; the published schema carries them. One of each fits a request;
    a third such field is refused on complexity.
  - **One read:** by construction, not by a test. Each field takes the
    read lock once and makes one call into the read model, which answers
    every column; no write can take the lock in between. A test racing a
    write against it could not fail reliably without the mechanism.

## Unit 12b: the statement of cash flows

The second unit of 0.9.0 (*Planned for 0.9.0, after items 12 and 7*,
above). A new report: the old app had none, and QuickBooks has one.

- **Decisions (maintainer, 2026-12-06):**
  - **Each account's group comes from QuickBooks' rule** applied to the
    `ui-type` the UI already writes on an account's `open`, and a new
    `ui-cash-flow` key overrides it per account (`cash`, `operating`,
    `investing` or `financing`, set with `updateAccount`). No new mutation.
    The node starts reading these two of the UI's `ui-` keys, which it has
    treated as opaque until now.
  - **An account with neither** takes its group from its bank mapping (a
    ledger account mapped to a Plaid account: `depository` is cash,
    `credit` operating, `loan` financing, `investment` investing), then
    from its root: Assets and Liabilities operating, Equity financing.
  - **Several periods only:** `cashFlowStatements(periods:
    [PeriodInput!]!): [CashFlowStatement!]!`, as unit 12's fields: one
    period is a list of one; at most 120 (`TOO_MANY_PERIODS`); one read;
    the same one-pass engine.
  - **A row per account**, as the Profit and Loss lists its accounts:
    every section (Operating, Investing, Financing, and Cash) lists each of
    its accounts with postings in the period, with the section's total.
  - **One currency (the MVP has no company with several):** amounts are
    per currency, as every report gives them, and no conversions line. In
    books with a currency conversion, a currency's sections need not add
    up to its change in cash; a known limit, written down.
  - **Decided from the review (2026-12-06):** a period whose `from` is
    after its `to` is refused, `INVALID_PERIOD`: its cash at the end would
    be a later day's. A ledger account that two bank accounts of different
    kinds are mapped to goes by its root.
- **QuickBooks' rule** (`ui-type` → group): `bank` is cash;
  `accounts-receivable`, `other-current-asset`, `credit-card`,
  `accounts-payable` and `other-current-liability` operating; `fixed-asset`
  and `other-asset` investing; `long-term-liability` and `equity`
  financing. In order, the first that applies: `ui-cash-flow`, `ui-type`,
  the bank mapping, the root. A value none of these knows (a typo, an
  income type on an asset) is passed over to the next. Only Assets,
  Liabilities and Equity accounts are sorted; Income and Expenses are net
  income.
- **What it answers, for each period (indirect method):**
  - `netIncome`: income less expenses in the period, as `incomeStatement`'s
    `net`.
  - `operating`, `investing`, `financing`: a row per account of the group
    with postings in the period, its change taken away (the books hold an
    asset's increase positive, and an increase uses cash: so each row is
    minus the sum of the account's postings in the period); and each
    group's total, `operating`'s with net income in it.
  - `cash`: a row per cash account, its change in the period; `netChange`,
    their total; `cashAtStart`, the cash accounts' balance the day before
    `from`; `cashAtEnd`, at `to`.
  - `exact`, as every report has it.
  - In books of one currency the three totals add up to `netChange`
    exactly: every entry balances, so a period's postings sum to zero.
- **The engine:** unit 12's `IntervalSums`, cut at each period's `from`
  and the day after its `to`. Each period is two merges of the tree: the
  period's postings, and everything before `from` (the cash at the start).
  The ledger crate takes the grouping as a function from an account to its
  group and doesn't read `ui-` keys; gl-node builds that function from
  the accounts' metadata (read under the same read lock) and the bank
  mappings (read first, from the Plaid service; none when the company has
  no Plaid, or its store can't be read, which is logged).
- **Weight:** `REPORT_PERIODS_COMPLEXITY`, as unit 12's fields; a request
  holds two of the three such fields.
- **Known limits, written in the README:** the bank mapping is this
  node's, not the books', so a server of the company without the Plaid
  connection sorts a mapped account by its root unless it has a `ui-type`.
  A closing entry booked in the period into a real
  `Equity:Retained-Earnings` (a company that came from QuickBooks) shows as
  financing; `ui-cash-flow: operating` on that account sorts it back.
- **Proof:**
  - **On the read model:** a small company's books, worked by hand: sales
    on credit, a receivable paid, a card bill, equipment bought, a loan
    taken and paid, an owner's investment. Each row, total, `netChange`,
    `cashAtStart` and `cashAtEnd` are as worked out. The three totals add
    up to `netChange`, and the cash at the start and end equals the
    balance sheet's cash accounts the day before and on the date, for
    every period of a list (overlapping, out of order, before the first
    entry).
  - **The grouping:** each rule in its order, and each value passed over.
  - **Through GraphQL:** a read key; `ui-type` and `ui-cash-flow` written
    with `updateAccount` and followed; a mapped bank account sorted by its
    kind; 121 periods refused.

## Unit 4b: splitting a bank transaction (the UI's item 4)

The third unit of 0.9.0. The old app's *Split* books one bank line against
several accounts, each with its own amount and memo. Today
`classifyBankTransactions` books a waiting transaction against one
account: the entry has the bank side's posting (the inbox amount, money
out negative) and the category's, left for the ledger to fill.

- **Decisions (maintainer, 2026-12-06):**
  - **`lines` on `ClassifyInput`.** `ClassifyInput` gains
    `lines: [SplitLineInput!]`, and `account` becomes optional: exactly one
    of the two. The same mutation, batch and per-transaction results.
  - **Lines in the bank's sign, adding up exactly.** The lines add up to
    the bank amount as the inbox gives it: a −120 card charge splits into
    −80 and −40. The node negates each into its posting. A line may have
    the other sign (a refund inside a purchase).
  - **A line's memo in its `metadata`**, under 0.6.0's rule for a line's
    keys (`ui-` keys); the UI keeps its memo in a key of its own. The node
    adds no field and no key.
  - **Every account not open, named.** Before writing, the node checks the
    bank side's account and every line's (or the one `account`) against
    the transaction's date. The refusal, `ACCOUNT_NOT_OPEN`, lists each
    one not open yet, so the UI's *Open earlier?* dialog can offer them
    all at once.
- **The schema:**

  ```graphql
  input SplitLineInput {
    account: String!
    amount: Decimal!            # the bank's sign
    metadata: [MetadataInput!]! = []
  }
  input ClassifyInput {
    transactionId: String!
    account: String             # was String!; exactly one of account, lines
    lines: [SplitLineInput!]
    payee: String
    narration: String
  }
  type BankBooking {
    ...                         # as before
    notOpen: [AccountOpening!]! # empty unless code is ACCOUNT_NOT_OPEN
  }
  type AccountOpening {
    account: String!
    openedOn: Date              # its first open; null when never opened
  }
  ```

  `account` going from required to optional is additive: every call that
  gives it still reads the same.
- **The entry:** the bank side's posting, then one posting per line in the
  order given, each with the line's amount negated, in the bank's
  currency, with the line's metadata. The link, payee and narration as
  today. With `account`, the entry is as today.
- **Refusals, each for its transaction only, none writing anything:**
  - `INVALID_INPUT`: both `account` and `lines`, or neither; no lines; more
    than 100 lines; a line of zero; a line on the bank side's own account;
    lines that don't add up to the bank amount (the message gives both
    sums and the difference); a line's metadata the line rule refuses.
  - `ACCOUNT_NOT_OPEN`: one or more accounts not open yet on the date
    (never opened, or first opened after it), all in `notOpen`, the bank
    side's first.
  - **Decided from the review (2026-12-06):** an account closed by then is
    not named; the ledger decides it, as before (`ACCOUNT_CLOSED`). Its
    own-write rule passes over a `close` whose interval already holds a
    posting (decision 54), which a check of `is_open_at` would not, and
    would so refuse an entry the ledger takes. Opening a closed account
    earlier wouldn't help anyway.
  - The rest as today (`NOT_IN_INBOX`, `ALREADY_BOOKED`,
    `ACCOUNT_NOT_MAPPED`, the ledger's own refusals).
- **Defaults chosen here, not asked:** at most 100 lines (the ledger's cap
  is 1,000 postings an entry); one account may be on two lines, as
  Beancount allows; a zero line is refused, since it books nothing.
- **Proof:**
  - **A split books one entry:** postings, signs, the order, each line's
    metadata, the inbox emptied; with a refund line.
  - **Each refusal** writes nothing and leaves the transaction waiting.
  - **Not open:** a split whose bank side and two lines aren't open lists
    all three, with their `openedOn`; after `openAccountEarlier` on each,
    it books. The one-account path lists both sides too. A closed
    account is `ACCOUNT_CLOSED`, with nothing named.
  - **A read key** is refused, as for booking today: the existing booking
    test covers it, the split adding no new path.

## Unit 8a: the ledger file, downloaded clean (step 8)

The fourth unit of 0.9.0. Step 8 planned two downloads, a full one and a
clean one. Since 0.8.0 an account opened earlier has two `open` lines in
the file, which Beancount's `bean-check` refuses (unit 3c's note for this
step).

- **Decisions (maintainer, 2026-12-06):**
  - **The clean download only, for now.** The full signed journal is what
    `openledger backup` keeps; a full download can come later if asked.
  - **`GET /ledgers/<name>/ledger.bean`** (and `GET /ledger.bean` for the
    `default` company), with the key in `X-Api-Key`, answered as a file:
    `text/plain; charset=utf-8`, `Content-Disposition: attachment;
    filename="<name>.bean"`. Any key the company accepts may download it,
    a read key included: it can already read every entry through
    `journal`. Behind the company's key check, its request slots and the
    GraphQL rate limit, as `/graphql` is; the installer's proxy forwards
    `/ledgers/*` already.
  - **Access records left out, account metadata folded in.** The access
    records (who may use the API, and their keys' fingerprints) aren't
    books. Each account's current metadata (from `updateAccount`'s
    records) is folded into its one `open`, and those records left out.
    The label, the fiscal year start and the UI's records stay, as plain
    Beancount `event`s.
  - **Proof of `bean-check`:** a Rust test of the rules it enforces on
    such a file, and the maintainer runs `bean-check` on a real company's
    download once before tagging 0.9.0, recorded in the log.
- **The clean file**, from the served directives (the DAG; quarantined
  records are not in it), in the canonical order the node's own file
  uses, without envelope metadata (`openledger-*` keys):
  - **One `open` per account:** the earliest's date, with the union of
    every `open`'s currencies (none, meaning any, if one of them allows
    any), so no posting a later `open` admitted is refused; and the
    account's current metadata.
  - **At most one `close` per account:** its last lifecycle event, when
    that is a `close` and no posting of the account is dated after it.
    Beancount has no reopening: a `close` followed by another `open` is
    left out, as is one the ledger holds postings after (an inert one,
    decision 54).
  - **Left out:** access records, account-metadata records, and
    `document` directives (they name files under `documents/`, which the
    download doesn't carry, and `bean-check` would look for them).
  - **Kept as they are:** transactions, `balance`, `pad`, `note`, `price`,
    `commodity`, and every other `event`.
- **Known limit:** a `balance` assertion that fails in the books (`verify`
  reports it) fails `bean-check` too; that is the check doing its job.
- **Proof:**
  - **The clean file of a ledger with every kind of record**, read back by
    the node's parser, has one `open` per account at the earliest date
    with every currency used, at most one `close`, after its `open`, and
    with no posting after it; no posting before its account's `open`; no
    envelope key; no access record or account-metadata record; the
    metadata folded in.
  - **An account opened earlier, closed and reopened:** one `open`, at the
    earliest date, no `close`.
  - **Through HTTP:** a read key downloads it, with the headers; no key or
    a wrong one is refused (401) with nothing of the file; another company's name
    answers its own file; the `default` company's at `/ledger.bean`.

## 0.9.0: the release preparation

0.9.0 holds units 12, 12b, 4b and 8a. A check in `scripts/run_local_node.sh`
for a `GL_NODE_SECRETS_KEY` that changes at each load of `.env`, offered as
a last unit, is dropped (maintainer, 2026-12-07): the node already refuses
a company whose secrets do not open with the key, naming the file and the
cause, before anything is used or written, and the installer writes the key
once as a plain value, so only that script could load a changing one. Steps
2 to 4 of `docs/RELEASE.md`:

- **Version** 0.9.0 in `[workspace.package]` and `Cargo.lock`, and the
  installer's `RELEASE_VERSION`; the README's version samples.
- **CHANGELOG:** *Unreleased* becomes `[0.9.0] — 2026-12-07`, with a
  summary, its status (pilot; additive for clients, nothing under
  *Breaking*), how to upgrade, and its known limits (the node's own ledger
  file still fails `bean-check` with an account opened earlier: the
  download is the file that passes); a new empty *Unreleased* above it.
- **`docs/OPERATIONS.md`:** *To 0.9.0*, from 0.8.0: no config key, no
  installer change, no new record kind or file format; the download behind
  the proxy; rolling back.
- **Proof:** the gate here; `bean-check` on a real company's download (unit
  8a's *For the release*); `release.sh`'s own checks and the upgrade
  rehearsal from 0.8.0, run by the maintainer.
- **Fixed from the review:** unit 4b's check of the accounts open runs only
  once the ledger has refused `ACCOUNT_NOT_OPEN`, so the ledger's other
  refusals keep their 0.8.0 codes (`INVALID_ACCOUNT_NAME` for a malformed
  name). Test `the_ledgers_own_refusals_keep_their_codes`, revert check
  WU-R238.
- **Fixed from the release's audit:** `serde_json` 1.0.151 to 1.0.157
  (RUSTSEC-2026-0650 and -0649), with `rustix` 1.1.6 and
  `pin-project-lite` 0.2.19, in `Cargo.lock` only. **A follow-up after
  0.10.0:** `chrono` is unmaintained (RUSTSEC-2026-0543, a warning); every
  crate uses it directly, so moving off it is a unit of its own.

## Unit 15: peer details (the UI's item 15)

The first unit of 0.10.0. `Peer { id }` names the peers connected now, by id
only: Node status can't say which server a peer is, and a server that goes
down leaves the list instead of showing as down.

- **Decisions (maintainer, 2026-12-07):**
  - **A peer's name and web address are set on each server, for its own
    peers.** Not announced by the peer: that changes the sync protocol, and
    a compromised server could announce an address that collects keys.
  - **Set by an operator call, with no restart,** kept in the company's
    `ledger.json`.
  - **Network addresses are for admins and the operator.** Every other key
    gets an empty list, and sees everything else.
- **On a company's endpoint** (a query, so any key):

  ```graphql
  meshPeers: [MeshPeer!]!
  type MeshPeer {
    id: String!
    name: String
    webAddress: String
    addresses: [String!]!   # as in p2p.peerAddresses; empty below admin
    connected: Boolean!
    lastHeardFrom: String   # RFC 3339, UTC; null: not since the company started
  }
  ```

  Every server in `p2p.bootstrapEndpointIds`, in that order, this one left
  out. Empty with P2P off. `peers` is unchanged.
- **`lastHeardFrom`:** the last sync round that peer answered, or the last
  message on a connection it opened. In memory only.
- **`connected`:** a gossip neighbour now, or heard from within three sync
  intervals (15 s by default). Not the neighbour list alone: gossip keeps a
  handful of neighbours, so in a larger mesh a healthy peer may not be one.
- **On the node endpoint** (the operator key):

  ```graphql
  setPeerDetails(name: String!, nodeId: String!, peerName: String,
    webAddress: String): PeerDetails!
  type PeerDetails { nodeId: String!, name: String, webAddress: String }
  ```

  `name` is the company, as in the other calls there. The two values replace
  what was there, so one left out is cleared. With both cleared the entry
  goes, and the last entry takes the `peerDetails` key with it, which lets
  0.9.0 read the file again.
- **The setting:** `p2p.peerDetails`, `{ "<EndpointId>": { "name": …,
  "webAddress": … } }`. Written as `acceptLedger` writes: aside, then renamed
  over, never through a link. The config file's own company (`default`) is
  edited by hand, as for the other calls.
  - A name follows the rule of a person's name.
  - A web address is `https://host[:port]`, or `http` on loopback, with
    nothing after it: a UI may make a link of it.
  - A value that breaks its rule is refused at load. An entry for a peer no
    longer listed is passed over with a warning: a forgotten name must not
    keep a company from being served.
- **Not in this unit:** a `gl-node ledger` command; names in invitations
  (0.9.0 refuses an invitation with a field it doesn't know).
- **Proof:** the rules and the file edit as unit tests; the roles through the
  schema; a set, cleared and refused call on the node endpoint; three real
  nodes, one of them stopped, which stays listed and turns not connected.

## Unit 7b: the income statement grouped by a tag or by payee (step 7)

The second unit of 0.10.0: Profit and Loss by project, expenses by vendor,
income by customer. It takes step 7's *by payee* and *grouping by metadata*
together: the UI writes no `ui-dim-` key yet, and payees are in the books
today.

- **Decisions (maintainer, 2026-12-07):**
  - **The income statement only.** Bank lines rarely carry a project, so a
    grouped balance sheet would not balance.
  - **Up to 1,000 groups, then refused,** never cut short.
  - **Payees as written:** "Amazon" and "AMAZON" are two groups. Merging
    them needs the store's vendors (entry 015).
- **On a company's endpoint** (a query, so any key):

  ```graphql
  groupedIncomeStatement(from: Date!, to: Date!, groupBy: ReportGrouping!):
    GroupedIncomeStatement!
  input ReportGrouping { key: String, payee: Boolean! = false }
  type GroupedIncomeStatement {
    from: Date!
    to: Date!
    groups: [IncomeStatementGroup!]!
    total: IncomeStatement!
  }
  type IncomeStatementGroup {
    value: String      # null: the lines with none
    income: [AccountBalance!]!
    expenses: [AccountBalance!]!
    net: [Amount!]!
    exact: Boolean!
  }
  ```

- **Which group a line is in:** by key, the register's rule (a line's own
  value wins over its entry's); by payee, its entry's. An empty value is
  none, and on a line it leaves the line out of its entry's group.
- **Order:** by value, in character order, the lines with none last. A group
  exists only with an income or expense line in the period.
- **`total`** is `incomeStatement`'s answer for the period, from the same
  read of the books; the groups' exact sums add up to it.
- **Refused:** `INVALID_INPUT` (both of `key` and `payee`, neither, or one of
  the node's `openledger-` keys); `INVALID_PERIOD` (`from` after `to`);
  `TOO_MANY_GROUPS` (more than 1,000 values, or more than 20,000 account
  balances over all groups, one for each currency, which bounds the answer's
  size).
- **Weight:** as `incomeStatements`, two such fields a request; more when
  over 63 fields are selected inside it, so that aliases can't repeat the
  rows for free.
- **Not in this unit:** several periods of a grouped report; grouping by an
  account's own metadata; a filter by tag.
- **Proof:** unit tests of the fold and its limits; the API as a UI calls it,
  with a read key; each refusal.

## Unit 7c: every heavy field charged for what it selects

Unit 7b's review found it, in released versions too. A field with a constant
weight takes its selection for free: one request could ask `trialBalance` for
the same rows under thousands of aliases, until the node ran out of memory.
Any key that reads the company was enough, a read key included.

- **One rule** (`selection_weight`), for every such field of a company's
  endpoint: the reports, `accounts`, `account(at:)`, the bank inbox and its
  excluded list, `verify`, and the mutations. A field's weight covers 63
  selected fields; past that, each weighs a 64th of it (8, or 32 where the
  field takes half a request). `groupedIncomeStatement` uses it too, with
  the same figures as before.
- **Nothing changes for an ordinary request:** no field offers more than 63
  fields. A test keeps that true for a field added later.
- **Requests that cost before they are weighed, found while building and in
  review.** async-graphql judges the weight last, and leaves `__typename`,
  fragments and an alias's length out of it. A new check
  (`request_shape.rs`) measures a request first, each fragment once, on a
  company's endpoint and the node's. The limits:

  | Refused | Without it |
  |---|---|
  | brackets nested over 64 deep | 2 KB of `[` ends the process (a debug build): the parser runs out of stack |
  | a fragment no operation uses | a long chain of them ends the process too |
  | over 4,096 fields, once every fragment is written out | 714 bytes of fragments hold a thread for 9 s (a debug build), ten times longer for each further 93 bytes |
  | over 64 `__typename`s and fragments inside one field of the root, or 4,096 in all | the same; and each is worked out in every row |
  | `__typename` under an alias; a name or alias over 128 bytes | the answer repeats an alias in every row, and errors repeat a name |
  | over 32 operations, 32 arguments of a field, 256 declared variables, or 65,536 uses of variables (for each operation) | their errors multiply |
  | arguments of over 256 KiB, once every fragment is written out, past one use of each variable | each use is a copy |
  | over 256 KiB of query text, variables aside | what is left grows with it |

- **Left as it is:** the largest reports. A request may still select 126
  fields over the rows of 120 periods; at 500 accounts that is by estimate 1
  to 2 GB. Less needs the answer sent as it is made.
- **`journal`, `register` and `records`** already charge their selection
  (M-45).
- **Proof:** every heavy query and mutation refused with 600 fields selected;
  the weights as async-graphql counts them; each limit above, and
  what clients send still answered.

## Unit 24: the download's title and currencies (the UI's item 24)

Fava, opening the clean download, reports that the file has no operating
currency, and shows its reports in no currency. The download now opens with:

```beancount
option "title" "Acme Plumbing LLC"
option "operating_currency" "USD"
```

- **`title`:** the company's label, or the ledger's name without one. Quotes
  and backslashes are escaped; the node refuses control characters in both.
- **`operating_currency`:** a line per currency of the postings on `Income`
  and `Expenses` accounts, the most used first, ties by name. A posting at
  cost is a holding, not an operating currency, and doesn't count. Without
  any, the currencies the open accounts allow, by how many allow each.
  Without those either, no line: Fava then asks, as it does now.
- **The node's own parser** doesn't read `option`, so a download can't be
  typed back in as it is. Adding entries from a file (0.11.0) will skip these
  lines.
- **Proof:** the options for books of several currencies, with a holding at
  cost, with no income or expenses, and with nothing; the title from the label
  and from the name, through the endpoint.
- **Left as it is:** books with no income or expenses yet may list a holding
  (an account allowing only `ACME`) among the currencies, ties by name.

## What 0.10.0 holds (maintainer, 2026-12-08)

Peer details (unit 15), the grouped income statement (7b), unit 7c, and the
first part of corrections (entry 014): edit, delete, history, and a posted
bank transaction's *Undo*; then the download's title and currencies (unit
24, decided 2026-12-08). The UI asked for corrections ahead of more
reports. Adding entries from a file and the QuickBooks imports move to
0.11.0, after a way to take a bad import back out.

Decided with it: where two servers change one entry before they sync, the
API and the clean download count one change, and the node's own `.bean` may
be off for that entry. It is the one exception to 2026-11-24's rule that
plain Beancount adds up to the corrected books.

## Planned for 0.11.0: a QuickBooks Online chart of accounts, imported

Decided (maintainer, 2026-12-05): a company moving from QuickBooks Online
brings its chart of accounts. It goes in 0.11.0 (0.10.0 until 2026-12-08), beside step 8's adding
entries from a file, not in 0.9.0. Two units, in this order:

1. **From QuickBooks Online's CSV export** (*Settings › Chart of accounts ›
   Run report*, exported): each row's account, type, detail type,
   description and balance; a sub-account is written `Parent:Child`.
2. **Then from the QuickBooks Online API** (Intuit's Accounting API, the
   `Account` entity: name, full name, `AccountType`, `AccountSubType`,
   parent, currency, active, current balance). It needs an Intuit
   developer app and an OAuth connection, as Plaid does.

QuickBooks Desktop (its IIF export) is not planned.

Known now, to start the design from:

- **Type to root:** QuickBooks' 15 account types map to Beancount's
  roots as the UI's *New account* panel already maps them
  (`openledger-v0-ui/docs/parity/chart-of-accounts.md`): Bank to `Assets`,
  Credit Card to `Liabilities`, Cost of Goods Sold to `Expenses`, and so
  on.
- **Names:** `Parent:Child` becomes `<Root>:Parent:Child`, cleaned as the
  panel cleans a name (accents dropped, each run of other characters a
  hyphen, the first letter a capital).
- **Detail type, description, account number:** `ui-` metadata on the
  `open`.
- **Opening dates:** income and expense accounts open on 1970-01-01, as
  the panel opens them; balance sheet accounts on the date the balances
  are taken.
- **Today's way, and why not:** the UI could call `openAccount` once per
  row, with no node change. But that is one signed write per account, and
  a failure halfway leaves half a chart. Wanted instead: one mutation that
  checks every row first and writes all of them or none.

Asked at the unit's design questions: the mutation's shape (rows parsed
by the UI, or the file sent to the node); two names equal once cleaned;
inactive accounts (left out, or opened and closed); balances as
opening-balance entries against equity, and on which date; accounts the
books already have; a currency per account; QuickBooks account numbers.

## Unit 26: when an entry was entered (the UI's item 26)

Built 2026-12-15, as below. The UI agreed the same day, and asked only that the
schema say what `enteredBy` null with a time means: the operator.

The transaction's window lists each edit and delete with its time
(`EntryChange.at`), but its first line, *Entered by Ana*, has none.

```graphql
# Transaction gains:
"""
When this version was entered, in UTC, by the clock of the server it was
entered on, as `EntryChange.at`: `2026-12-15T20:41:40Z`. It goes with
`enteredBy`: on an edited entry, both are the edit's; the first version's
are in `entryHistory`. On a reversal, when the change was made. Null:
imported by `syncBank`, typed into the `.bean`, or written before 0.11.0.
"""
enteredAt: String
```

Nothing else in the schema changes: no new argument, and no error code.

- **Where it is kept:** `entered-at`, in the entry's body beside
  `entered-by`, so it is signed with the entry and is the same on every
  server. It is also listed in `metadata`, and kept in the clean download, as
  `entered-by` is.
- **Who writes it:** the node, on every entry that `appendTransaction` and
  `classifyBankTransactions` (a split too) make, on an edit's replacement, and
  on a bank transaction posted again. A client that sends the key is refused.
- **Not on what `syncBank` or a webhook imports.** A bank server restored from
  a backup may import a transaction again before its peers send back the first.
  Alike, the two are one record, as before; with two times they would both
  count. The UI didn't ask for a time on these.
- **A line typed into the `.bean` may carry it.** The repair of a damaged record
  is to remove its `openledger-*` lines, which keeps its txid only if the time
  stays. (First built as a refusal, as for `entered-by`; changed after review.)
- **A retry is still one entry.** The UI asked that the time not be part of
  the txid, so that sending an entry twice doesn't write it twice. It has to
  be part of it (below), so the node looks for the entry first: the same
  content by the same person on the same server, whatever its time, answers
  `alreadyExisted: true` with the txid and the time of the first. This holds
  for an entry written before 0.11.0 too. One changed or deleted since is
  refused as today (`NOT_CURRENT`, `ENTRY_DELETED`). One the node holds back in
  its quarantine gets the time it has there, so it is that record again.
- **An edit that changes nothing** still writes nothing: the time isn't
  compared.
- **Reading it:** shown only if it is a UTC time in the form above. A book
  may hold an `entered-at` someone typed; anything else there gives null, and
  stays in `metadata` until the entry is edited.
- **What the time costs a retry.** The node has to hold the first entry to find
  it. Where it doesn't, the same content is now a second entry, and used to
  merge with the first: on a server restored from a backup until its peers catch
  it up (OPERATIONS already says to make no write then); on 0.10.0 started on
  0.11.0's files; and where two servers with `format.idv2: false` each take the
  same content. All three are rare, and the extra entry can be deleted.
- **Servers on 0.10.0** take these entries and sync them on, showing the key
  as ordinary metadata. One that edits such an entry copies the old time to
  the new version. So, as for corrections, every server of a company is
  upgraded before it is relied on.
- **Rejected:**
  - *An `openledger-` key outside the txid*, as the UI's wording suggests. A
    server refuses a record with one it doesn't know, so 0.10.0 would stop
    syncing with 0.11.0. The signature wouldn't cover it either, so whoever
    passes the entry on could change it.
  - *A third record format*, with the time signed but outside the txid: the
    same break between versions, for one field.
  - *A record of its own for each entry's time*: twice the records.
- **Cost:** about 40 bytes an entry in the file, and in memory one more id
  for each entry that has a time, to find a retry without reading the books.
- **Proof:**
  - Each write path gives a time; two servers show the same one, before and
    after a restart.
  - The same entry sent twice, a second apart, is one entry with the first
    time; so after a restart, and for one written without a time.
  - Two people entering the same thing are still two entries.
  - A retry of an entry since edited or deleted gets today's refusals.
  - The key sent by a client is refused; one that isn't a time reads as null.
  - A repaired entry keeps its txid and its time, and one held back and sent
    again is one entry.
  - The upgrade rehearsal: an entry from 0.10.0 has null and, sent again, is
    still one; 0.10.0 reads a file that 0.11.0 wrote.
  - **Measured** on 10,000 entries (release build, one machine): 37 bytes an
    entry in the file, 2 to 4 MB more memory in all, and no slower start.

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

## Unit 27: a chart of accounts opened in one call

The first of *Planned for 0.11.0: a QuickBooks Online chart of accounts,
imported* (above): from QuickBooks Online's CSV export.

- **Decisions (maintainer, 2026-12-16):**
  - **The web app reads the file.** It has QuickBooks' 15 account types,
    their detail types and the name clean-up already, for its *New account*
    panel. It shows what the file would open, and sends the accounts. The
    node has no CSV parser and no copy of those rules.
  - **Balances are optional, off by default.** A company that later imports
    its transactions would count the money twice.
  - **An account the books already have is skipped,** and the rest are
    opened. The same file imported twice changes nothing the second time.
- **The node's part is one call,** all or none:

```graphql
type Mutation {
  # A write key. At most 500 accounts, with at most 500 entries in all.
  openAccounts(accounts: [AccountToOpen!]!): AccountsOpened!
}
input AccountToOpen {
  # As openAccount's arguments.
  name: String!
  date: Date!
  currencies: [String!]
  metadata: [MetadataEntryInput!]
  # Written only if this call opens the account: its opening balance, say.
  entries: [TransactionInput!]
}
type AccountsOpened {
  opened: [String!]!            # names, in the order sent
  skipped: [SkippedAccount!]!   # place, name, closed
  refused: [RefusedAccount!]!   # place, name, entry, code, message
  entries: [TxId!]!             # the entries written, in the order sent
}
```

- **All or none:** every account and every entry is checked first, the
  entries against the books as they would be with every account of the call
  open, so an opening balance may use `Equity:Opening-Balances` opened by
  the same call. With any refusal nothing is written, and each is listed
  with its account's place, and the entry's place among that account's.
  What doesn't fit in the ledger is refused with no place.
- **Skipped:** a name the books have, open or closed (a name is never used
  twice). Its entries are not written either, so a second import adds no
  second opening balance. `closed` says the account is closed now.
- **A name twice in one call** is refused (`INVALID_INPUT`): the UI shows
  two rows that clean to one name before it sends.
- **What the UI writes** is its own business, as for *New account*: the
  root from the QuickBooks type, the cleaned name, `ui-name`, `ui-type`,
  `ui-detail-type`, `ui-description`, an account number in a `ui-` key, the
  currency, income and expense accounts opened on 1970-01-01, and each
  opening balance as an entry against `Equity:Opening-Balances`.
- **Inactive accounts** are not in QuickBooks' export unless asked for; the
  UI leaves them out.
- **No undo:** an account can't be un-opened, and its name stays taken. The
  UI's preview and the all-or-none rule are the guard; a company that
  imported the wrong chart into empty books starts over (015).
- **Not in this unit:** the QuickBooks API (needs an Intuit developer app).
- **A refused account** is judged for its entries too, and the entries that
  use it as if it would open once put right: one refusal for it, not one
  for every entry that names it.
- **`entries` in the answer** are those written: an entry the books held
  already is not written again, nor listed.
- **Proof:** the UI's call on one node and across a restart; revert checks
  for half a chart left by a refusal, an entry checked before its account
  is open, a skipped account's entries judged, a name taken twice.

## Unit 28: a register row's other lines (the UI's item 28)

A register row has its own line's keys (`lineMetadata`), and of the
entry's other lines their accounts alone (`otherAccounts`). A project is
on the expense line, not the bank's, so the register of a bank account
can't show it without a second request for every page.

- **`RegisterRow.otherLines: [Posting!]!`** (the maintainer, 2026-12-17: in
  0.11.0): the entry's lines on accounts other than the row's, in the
  entry's order, each as `Transaction.postings` shows a line: its
  `account`, `amount`, `cost`, `price`, `totalPrice`, `metadata` and
  `bankLine`. A second line on the row's own account is left out, as
  `otherAccounts` leaves it out. A voided entry's are at zero.
  `otherAccounts` stays as it is.
- **Worked out only when asked for:** `register` and `registerPage` look at
  what the request selects, and a row's other lines are copied only if
  `otherLines` is among it. A page that doesn't ask pays nothing.
- **Weight:** a row offers 16 fields more, 48 in all, and a page 50: under
  the 63 a heavy field's weight covers. A page of 100 rows with
  `otherLines { account amount { number currency } metadata { key value } }`
  still weighs the least a page can.
- **A limit on a page's other lines** (after the review): an entry with
  500 lines on the bank and 500 on an expense has 500 rows in the bank's
  register, each with 500 other lines, so a page of 10,000 rows could
  answer some 250 times what the books hold, at a weight that counts
  rows. A page whose rows' other lines come to more than 100,000 in all
  is refused whole, `TOO_MANY_LINES`, counted before any is copied. A page
  of 100 rows always fits, an entry having at most 1,000 lines.
- **Proof:** through the API, on both fields, with an alias: an entry of
  four lines, two of them on the row's account; a bank feed's entry seen
  from its other account; a voided entry. A row built unasked has none.
  Revert checks for each.

## Unit 29: the voided entries, listed (the UI's request, 2026-12-21)

The Transactions list's *Show* filter has a *Voided* choice. An entry
says whether it is voided (`Transaction.voided`, 016), but nothing lists
the voided ones: the UI would load every entry to find them.

- **`journalPage(voided: true)` and `journal(voided: true)`** (the
  maintainer, 2026-12-21: in 0.12.0): only the voided entries, in the
  journal's order, with the filter's total on `journalPage`, beside the
  other filters, as `fromBank` is. With `includeCorrected`, an entry's
  old voided versions too, and a voided entry deleted since.
- **Weight:** as any journal page; no field is added.
- **Proof:** through the API: two of three entries voided, the list and
  its total, with an account's filter, on both fields; one restored
  leaves the list, and is there again with `includeCorrected`.
