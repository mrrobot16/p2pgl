# OpenLedger v2

A **peer-to-peer, append-only, double-entry accounting engine** built in Rust. It stores all journal entries in a content-addressed DAG, syncs between nodes via [Iroh](https://iroh.computer/), and exposes a GraphQL API for querying and writing.

All data lives in a single **`.bean` file** (plain-text, beancount-compatible). Every mutation is validated against double-entry invariants before being committed.

---

## Quick Start

### Prerequisites

- **Rust 1.91+** (the workspace's `rust-version`) — [install via rustup](https://rustup.rs/)
- **curl** (for testing the API) or a browser (for GraphiQL)

### 1. Clone & Build

```bash
git clone <repo-url> openledger-v2
cd openledger-v2
cargo build --release
```

### 2. Create a Config File

The repository ships a minimal `gl-node.config.json` in the project root
with GraphiQL off. Edit it, or replace it with:

```json
{
  "ledgerPath": "my-ledger.bean"
}
```

That's the minimum config. The server will create `my-ledger.bean` if it doesn't exist.

### 3. Start the Server

```bash
cargo run --release
```

The server starts on **http://127.0.0.1:4000** by default.

You'll see:

```
INFO  loading configuration path=gl-node.config.json
INFO  generated a new API key; clients send the file's contents as the X-Api-Key header (H-01) path=./data/api.key
INFO  gl-node starting address=127.0.0.1:4000 version=0.12.0 ledger=my-ledger.bean auth_enabled=true p2p_enabled=false graphiql=false
```

Every `/graphql` request needs that key in an `X-Api-Key` header — see [Using Auth](#using-auth). The first boot writes it to `./data/api.key` (readable by your account only); later boots read it back.

### 4. Open GraphiQL

The playground is **off** by default. Turn it on with `"graphiql": true` and visit **http://127.0.0.1:4000/graphql**. It is only available on a loopback node with no proxy in front — on a public node (a non-loopback `bindAddress`, or a proxy in front: `tls.mode: "terminated"` or `trustedProxies` set) `graphiql` enabled is refused at boot, not silently downgraded. Its queries need the API key like any other client: open the **Headers** panel and paste `{"X-Api-Key": "<the contents of data/api.key>"}`. The node never puts the key into the page itself.

### Upgrading

The step-by-step procedure — backups, upgrade, rollback, what to watch — is in [`docs/OPERATIONS.md`](docs/OPERATIONS.md); start a production node from [`deploy/gl-node.production.json`](deploy/gl-node.production.json). Read [`CHANGELOG.md`](CHANGELOG.md) before upgrading, starting with *Breaking*. Config files are parsed strictly, so an **older binary refuses a config that uses a key added in a newer one**: upgrade the binary before editing the config, and remove new keys before rolling back. A newer node holds what it **writes** to tighter limits than what it **takes as history**, so that history an older build wrote keeps replicating: an `open` may list up to 64 currencies and a transaction's postings up to 100 metadata keys when this node authors them, but a peer's record or an existing file is held only to 4,096 of each. One case still cannot replicate: an amount past 10^21 in a history written before T65 (a ledger kept in base units, such as wei). Boot keeps that record in the file, names it, and quarantines it together with every record that depends on it, so the node serves only what a fresh replica can hold; `verify` lists what is quarantined. Restating such an amount in a larger unit gives the record a new id, so its descendants (whose parents name the old id) stay quarantined: restate the chain on **one** node only (the record without its own `openledger-*` lines, and each descendant without its `openledger-*` lines, so it is re-adopted under its own id with parents that node serves; every other node adopts the restated records and must not restate, or the deposit is counted twice — see *What no peer could hold is not served*), or join nodes by bootstrap (§Mesh identity). If the account's `open` accepts only the smaller unit (an `open … WEI`, say), the restated amount is refused there too: add the larger unit to that `open` in the same edit (delete its `openledger-*` lines so it is re-adopted as your own). The CHANGELOG lists each case. **Upgrade every node of a mesh, not some:** a node on a build from T75 to T80 refuses a history record over 64 currencies or 100 posting metadata keys that this build accepts, and then every record this node writes afterwards names a parent that node lacks — it buffers them all until it is upgraded, and nothing on this node says so. The same holds for the lifecycle rules: a node older than T91 judges a currency by the latest `open` alone, one older than T98 refuses a peer's `close` when it holds a later posting and refuses a peer's posting dated after a `close` — each refuses records this build accepts, and a node older than T90 refuses a restated record for good until it restarts on the new build. A hand-typed entry's metadata keys are counted as the record will be stored with a signature (96 on a transaction, 97 on anything else), also on a node with signing off, so enabling signing later never pushes a record over the cap.

---

## Installing on a server

From 0.3.0, on a fresh Ubuntu (22.04 or later) or Debian (12 or later)
server, with the domain's DNS already pointing at it:

```bash
release=https://github.com/accounting-app/p2pgl/releases/download/vX.Y.Z
curl -fsSLO "$release/install.sh" -O "$release/SHA256SUMS"
sha256sum -c --ignore-missing SHA256SUMS
sudo bash install.sh --domain ledger.example.com --email you@example.com
```

It installs Docker (from Docker's repository, its key checked by
fingerprint), the release's `gl-node` (matched against the release's
`SHA256SUMS`), and Caddy as the only public listener, with automatic HTTPS
certificates and its admin API off, in front of a node that binds
`127.0.0.1` (`gl-node init`) and runs as the `openledger` system user. The
checksums catch a corrupted or substituted download; they come from the same
release, so they do not stand in for trusting the release itself — compare
`SHA256SUMS` with the hashes the maintainer publishes elsewhere if you need
that. It
also turns on a firewall admitting only SSH, 80, 443 and the companies' UDP
ports (4433–4532), and sets restarts and log rotation. It prints the operator
key once and keeps it in `/opt/openledger/env`, readable by root only, and
generates the key the bank connections are encrypted under into
`/opt/openledger/secrets.env` (root only, left out of backups: keep a copy
off the server; [Bank connections](#bank-connections-plaid)). Clients
then use `https://ledger.example.com/ledgers/<company>/graphql`.
Running it again changes nothing that is set up, and it never overwrites
books, keys, the config or a file you edited (its version goes beside it as
`FILE.new`). `--binary FILE` installs a binary you already have instead of
downloading one; `--no-firewall` leaves the firewall to you.
The node endpoint, `/node/graphql`, is not forwarded until you turn it on:
`openledger node-endpoint on` (or `--node-endpoint`), for a UI that adds
companies with the operator key; OPERATIONS, *The node endpoint in a
browser*, says what that means first.
Then, as root on the server, `openledger company add acme` adds a company
in a mesh of its own, `openledger person add acme --name "Ana Ruiz" --role
write` gives someone a key, `openledger status` checks it all through
HTTPS, and `openledger logs --tail` shows the requests as they are served. It
backs the books up every night into
`/var/lib/openledger/backups` (copy them off the server, encrypted: they hold
the node's keys); `openledger restore FILE` puts one back, `openledger upgrade
--version X.Y.Z` backs up and moves to another release, and `openledger
rollback` goes back to before it. `docs/OPERATIONS.md`, *Installing on a
server* and *Backups, restore, upgrade and rollback on an installed server*,
has the rest.

---

## API Reference — curl Examples

All examples assume the server is running at `http://127.0.0.1:4000`. Pipe through `| jq .` for pretty output. Every `/graphql` example sends the API key from `$GL_NODE_API_KEY`; on a local node with the default config, load it from the key file first:

```bash
export GL_NODE_API_KEY="$(cat data/api.key)"
```

### The published schema

The GraphQL schema a node serves is in the repository, for clients to
generate typed code from (a web UI, a script):

| File | Endpoint |
|---|---|
| `docs/api/schema.graphql` | A ledger's: `/graphql`, `/ledgers/<name>/graphql` |
| `docs/api/node-schema.graphql` | The node's: `/node/graphql` (the operator key) |

A test fails when the code and these files differ. After changing anything a
client sees — a type, a field, an argument, a description — run `cargo xtask
schema` and commit the rewritten files.

### Compressed answers

A GraphQL answer of 1 KiB or more comes gzip- or brotli-compressed to a
client whose `Accept-Encoding` asks for one, as every browser does, on all
three routes (`/graphql`, `/ledgers/<name>/graphql`, `/node/graphql`); a
smaller answer, `/health`, and a client asking for neither get plain JSON.
A long journal is about 7 times smaller on the wire with gzip, 8 with
brotli. `curl
--compressed` asks for it and decodes it.

### Health Check

```bash
curl -s http://127.0.0.1:4000/health | jq .
```

Without a key, any node — loopback or public — answers with its status and
version, and nothing else (011 unit 8c):
```json
{
  "status": "ok",
  "version": "0.12.0"
}
```

With a valid `X-Api-Key` (the operator's, or a person's key that company
accepts), it answers with everything:
```bash
curl -s -H "X-Api-Key: $GL_NODE_API_KEY" http://127.0.0.1:4000/health | jq .
```
```json
{
  "status": "ok",
  "heads": 0,
  "peers": 0,
  "version": "0.12.0",
  "startAt": "2026-12-02T18:01:07.412Z",
  "finishedAt": "2026-12-02T18:01:09.880Z"
}
```
A node with auth off (loopback only) has no keys to tell callers apart by,
and answers everyone with everything.

`startAt` is when the gl-node process started; `finishedAt`, when this
company's ledger finished starting (its books loaded, its API built) — at
boot, the gap is roughly how long the node took to bring this company up
(the `default` company starts first, the others after it) (011 unit 8). Both
are RFC 3339 in UTC to the millisecond. `startAt` changes only when the node
restarts; `finishedAt` also when the company does: one added later, or
restarted (`ledger accept`), has its own. `/ledgers/<name>/health` answers for
that company, to a key it accepts.

**What a caller without a key learns (L-09).** Head and peer counts report
mesh size and write activity, and the start times say when the node was last
restarted (and so patched): they need a key, on every node. The version names
the build to look up advisories for; it is shown by default since 011 unit
8c, the operator's to hide with `"http": { "healthShowsVersion": false }`,
which brings back the bare answer:
```json
{
  "status": "ok"
}
```
The installer's checks through Caddy accept either answer. The status code
is `200` in every case, which is all a container health check or
load-balancer probe reads.

**A short answer is a healthy node, not a broken one.** The detail fields are
*absent* rather than null or zero, so a missing `peers` cannot be misread as
"this node has lost its mesh": send the `X-Api-Key` header for the detail.
Until unit 8c a loopback node answered everyone with everything and a public
node (a non-loopback `bindAddress`, or a proxy in front) strangers with the
bare answer; the key decides now, wherever the node is.

`/health` sits behind the same Host guard as `/graphql`: a request whose `Host`
header is not in `allowedHosts` gets `403` (loopback names are always allowed,
so the local probe above and the Docker `HEALTHCHECK` are unaffected). This is
what stops a DNS-rebinding page from reading it. It also has its own rate
limit — 120 requests per minute per client, separate from the GraphQL budget so
a busy API client cannot fail your health probe — and answers `429` past it.
Point monitors at a listed host name, not a raw IP that is not in `allowedHosts`.

---

### Mutations (Writing Data)

#### Open an Account

Before you can post transactions, you need to open accounts. This enforces the account lifecycle invariant (I3).

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { openAccount(name: \"Assets:Cash\", date: \"2024-01-01\", currencies: [\"USD\"]) }"
  }'
```

**Customize it:**

| Part | What to change | Example |
|------|---------------|---------|
| `name` | The account name. Must use `Type:Sub:Path` format. Types: `Assets`, `Liabilities`, `Equity`, `Income`, `Expenses` | `"Assets:Bank:Checking"`, `"Expenses:Food:Groceries"` |
| `date` | When the account is opened. Format: `YYYY-MM-DD` | `"2025-01-01"` |
| `currencies` | Optional list of allowed currencies. Omit to allow any. | `["USD", "EUR"]`, or remove entirely |

An account can end up with more than one `open` on a mesh — another node opened it too, or it was closed and opened again. A transaction on such an account may use any currency listed by **any** `open` dated on or before it, and any currency at all once one of those `open`s lists none, so an `open` that arrives later never makes a transaction every node already accepted unacceptable. A `close` stops **this node's own** writes: the API refuses a transaction dated after the account's latest `close` (with no `open` after it), and refuses to close an account that has a transaction after the close date. What a peer sends and what the `.bean` holds is data: a peer's or a hand-typed `close` is always accepted, and a transaction from a peer or the file is accepted whenever an `open` of its account is dated on or before it (a same-day `open` counts), whatever `close` sits in between. A `balance` assertion from a peer or the file is held to the same rule: an `open` of its account dated on or before it (a peer's waits for that `open`, a hand-typed one without it is refused, and one in the history — or pasted with its full envelope — whose account no `open` dated on or before it opens is kept in the file but not served). Every node therefore holds the same records whatever order they arrive in. A `close` with such a transaction dated after it (before the next `open`) no longer stops anything in that stretch, this node's own writes included; a `close` with nothing after it still does. To stop writes to an account again after a peer posted past its `close`, close it again at a later date.

**More examples:**

```bash
# Open a checking account that accepts USD only
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { openAccount(name: \"Assets:Bank:Checking\", date: \"2025-01-01\", currencies: [\"USD\"]) }"
  }'

# Open an expense account (no currency restriction)
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { openAccount(name: \"Expenses:Food\", date: \"2025-01-01\") }"
  }'

# Open multiple accounts at once using GraphQL aliases
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { a1: openAccount(name: \"Assets:Cash\", date: \"2024-01-01\", currencies: [\"USD\"]) a2: openAccount(name: \"Equity:Opening\", date: \"2024-01-01\") a3: openAccount(name: \"Expenses:Food\", date: \"2024-01-01\") a4: openAccount(name: \"Income:Salary\", date: \"2024-01-01\") }"
  }'
```

---

#### Append a Transaction (Journal Entry)

Every transaction **must balance** — the sum of all posting amounts must equal zero (I1). You can omit the amount on exactly one posting and the system will auto-calculate it (I2).

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { appendTransaction(input: { date: \"2024-02-01\", narration: \"Salary deposit\", postings: [{ account: \"Assets:Cash\", amount: { number: \"5000\", currency: \"USD\" } }, { account: \"Income:Salary\", amount: { number: \"-5000\", currency: \"USD\" } }] }) { txid date narration postings { account amount { number currency } } } }"
  }'
```

**Customize it:**

| Part | What to change | Example |
|------|---------------|---------|
| `date` | Transaction date (`YYYY-MM-DD`) | `"2025-07-25"` |
| `flag` | `"*"` (complete/default) or `"!"` (incomplete/pending) | `flag: \"!\"` |
| `payee` | Optional counterparty name | `payee: \"Amazon\"` |
| `narration` | Description of what happened | `"Monthly rent"` |
| `tags` | Optional tags for categorization | `tags: [\"recurring\", \"q3\"]` |
| `links` | Optional reference links; answered sorted, as `tags` are, whatever order they were sent in | `links: [\"invoice-2024-001\"]` |
| `postings` | At least 2 lines. Each needs `account` + `amount` (one may omit amount) | See examples below |
| `amount.number` | Decimal string — positive = debit, negative = credit | `"100.50"`, `"-100.50"` |
| `amount.currency` | 3-letter currency code | `"USD"`, `"EUR"`, `"BTC"` |

**Return fields you can request:** `txid`, `date`, `flag`, `payee`, `narration`, `tags`, `links`, `author`, `signature`, `parents`, `postings { account amount { number currency } }`

**More examples:**

```bash
# Buy groceries (with payee, tags, and auto-calculated equity posting)
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { appendTransaction(input: { date: \"2024-03-15\", payee: \"Whole Foods\", narration: \"Weekly groceries\", tags: [\"food\", \"weekly\"], postings: [{ account: \"Expenses:Food\", amount: { number: \"89.50\", currency: \"USD\" } }, { account: \"Assets:Cash\", amount: { number: \"-89.50\", currency: \"USD\" } }] }) { txid narration } }"
  }'

# Pending transaction (flag = "!")
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { appendTransaction(input: { date: \"2024-03-20\", flag: \"!\", narration: \"Pending refund\", postings: [{ account: \"Assets:Cash\", amount: { number: \"50\", currency: \"USD\" } }, { account: \"Expenses:Food\", amount: { number: \"-50\", currency: \"USD\" } }] }) { txid flag narration } }"
  }'

# Multi-posting transaction (3+ legs)
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { appendTransaction(input: { date: \"2024-04-01\", narration: \"Split deposit across accounts\", postings: [{ account: \"Assets:Cash\", amount: { number: \"300\", currency: \"USD\" } }, { account: \"Assets:Bank:Checking\", amount: { number: \"700\", currency: \"USD\" } }, { account: \"Income:Salary\", amount: { number: \"-1000\", currency: \"USD\" } }] }) { txid narration } }"
  }'

# With an elided posting (system auto-calculates the missing amount)
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { appendTransaction(input: { date: \"2024-04-15\", narration: \"Rent payment\", postings: [{ account: \"Expenses:Rent\", amount: { number: \"1500\", currency: \"USD\" } }, { account: \"Assets:Cash\" }] }) { txid postings { account amount { number currency } } } }"
  }'
```

> **Sign convention:** Assets and Expenses are **debit-normal** (positive = increase). Income, Equity, and Liabilities are **credit-normal** (negative = increase). The sum of all postings must always equal zero.

**Metadata on an entry and its lines** (011 unit 4). An entry and each
posting take `metadata: [{ key value }]`, by the rule account metadata
follows (*Account metadata*, below): `ui-` keys of at most 100 characters,
each once, values of at most 1,000 characters, not empty, no control
character. They are part of the entry's content, so of its txid, and read
back on `Transaction.metadata` and `Posting.metadata` (every key but the
node's own; `entered-by` and `entered-at` are shown). An entry never changes once written,
so its metadata does not either; `editTransaction` adds a corrected one
(*Edited and deleted entries*).

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { appendTransaction(input: { date: \"2026-02-01\", payee: \"Home Depot\", narration: \"Tile\", metadata: [{ key: \"ui-id\", value: \"9b1d4e2a-6c3f-4d8e-a1b7-0f5e2c9d3a61\" }, { key: \"ui-type\", value: \"EXPENSE\" }], postings: [{ account: \"Expenses:Materials\", amount: { number: \"812.40\", currency: \"USD\" }, metadata: [{ key: \"ui-product\", value: \"P-104\" }] }, { account: \"Assets:Bank:Checking\" }] }) { txid alreadyExisted } }"
  }'
```

Because the metadata is in the txid, a `ui-id` per entry tells two
look-alike entries apart (one day, one amount, one payee: two entries, not
one), while a retried request with the same `ui-id` is the same entry and
answers `alreadyExisted: true`.

---

#### Close an Account

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { closeAccount(name: \"Assets:Cash\", date: \"2024-12-31\") }"
  }'
```

**Customize it:** Change `name` to any open account and `date` to the closing date. The account must have no transactions after the close date.

---

#### Open Many Accounts in One Call

A chart of accounts brought from another system, such as QuickBooks Online's
export, is opened in one call, all or none, since 0.11.0. The web app reads
the file and sends the accounts; the node has no CSV parser.

```graphql
mutation { openAccounts(accounts: [
    { name: "Assets:Bank:Checking", date: "2026-01-01",
      metadata: [{ key: "ui-type", value: "bank" }],
      entries: [{ date: "2026-01-01", narration: "Opening balance", postings: [
        { account: "Assets:Bank:Checking", amount: { number: "1500.00", currency: "USD" } },
        { account: "Equity:Opening-Balances" } ] }] },
    { name: "Equity:Opening-Balances", date: "2026-01-01" } ]) {
  opened entries skipped { place name closed }
  refused { place name entry code message } } }
```

- **At most 500 accounts,** each as `openAccount` takes one, with at most 500
  `entries` in all. An account's entries are written only if this call
  opens it: its opening balance, say.
- **All or none.** Every account and entry is checked first, the entries
  against the books as they would be with every account of the call open,
  so an opening balance may use an account opened by the same call. With
  any refusal nothing is written, and `refused` lists each with its
  account's `place` and, for an entry, its place among that account's
  `entries`. What doesn't fit in the ledger is refused with `place` null.
- **An account the books already have is skipped,** open or closed
  (`skipped`, with `closed`), and its entries are not written. So the same
  file sent twice opens nothing and writes no balance a second time.
- **A name twice in one call** is refused (`INVALID_INPUT`). Names that
  differ only in case are two accounts, as everywhere in Beancount: the
  sender's name clean-up decides.
- **`entries`** in the answer are the entries written. One the books held
  already is not written again, and not listed.
- **There is no undo:** an account can't be un-opened, and its name stays
  taken. Check what will be opened before sending; a company that imported
  the wrong chart into empty books can start over (*Starting over*).

#### Open an Account Earlier

An account takes entries only from its opening date, so history older than
the account — a bank feed's, say — is refused (`ACCOUNT_NOT_OPEN`).
`openAccountEarlier` lets the account take entries from an earlier date:

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { openAccountEarlier(name: \"Income:Consulting\", date: \"2024-01-01\") }"
  }'
```

Nothing written before is changed. The node writes a second `open` of the
account, dated `date`, with the currencies the first one allows, and every
node of the mesh, any release, accepts it like any other `open`. The
account's `openedOn` becomes `date`. Its metadata keeps its own keys, while
`entered-by` names whoever opened it earlier, as when someone reopens a
closed account. The ledger file then holds two `open` lines for the account.

Refused, with nothing written:

- `NO_SUCH_ACCOUNT`: the account was never opened.
- `OPEN_NOT_EARLIER`: `date` is on or after its opening date.
- `INVALID_ACCOUNT_NAME`: `name` is not an account name.
- `CLOSED_BEFORE_OPENED`: a `close` of it is dated before it was opened
  (a peer's, or a `closeAccount` dated before the opening), so an earlier
  `open` would leave it closed inside its history.

It needs a write key, as `openAccount` does.

---

#### Amounts and precision

Any amount that is added into a balance (posting units, `{cost}`, `@`/`@@` price, and the auto-calculated
elided amount) must have magnitude at most **10^21** (`1000000000000000000000`). The limit includes 10^21
itself and allows up to 28 fractional digits; trailing zeros do not count against the 10^21 limit, but
they do count as digits: a stored amount holds at most 28 significant digits in all (29 below about
7.9 × 10^28), so 10^21 admits at most 7 decimal places, and a longer spelling is refused with a message
that says so. The API, peers
and the `.bean` file all apply the same rule. `balance` and `price` directive amounts are not limited.
A history record past the limit (written before T65) is held in the file and quarantined at boot with
everything that descends from it — see Upgrading above.

Every balance is kept as its exact sum. A reported figure is that exact sum whenever it fits a
`Decimal`'s 96-bit mantissa at the scale its amounts are written in. If it does not fit, which only
happens when amounts of very different scales are mixed (such as `1000` and
`0.0000000000000000000000000001`), the figure is rounded once, half to even, to the finest scale that
fits, and the report says so with `exact: false`. `balance` assertions and `verify` always compare
against the exact sum. With the 10^21 limit, no total in a ledger of any size the node accepts can be
too large to report. An inexact figure is within half a unit in its last
printed place of the exact sum.

### Queries (Reading Data)

#### Trial Balance

Shows every account's balance as a debit or a credit as of a given date,
each currency on its own.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ trialBalance(at: \"2024-12-31\") { rows { account debits { number currency } credits { number currency } } totalDebits { number currency } totalCredits { number currency } exact } }"
  }'
```

**Customize it:** Change `at` to any date (`YYYY-MM-DD`). Only transactions on or before that date are included.

**Reading it:**

- A positive balance in a currency is a debit, a negative one a credit
  shown positive; a currency whose balance is zero is in neither list.
- Each total is per currency, and every currency posted to is in both
  totals, even one that nets to zero on every account (`0` where it has
  none). Every entry balances in each currency, so the two totals match
  in a currency no entry converts into or out of (a cost `{}` or a price
  `@`). With a conversion they differ, and that is not an error. They can
  also differ by dust past the 28th decimal place: the balance rule adds
  an entry's amounts as `Decimal`s, which round a sum that needs more than
  28 digits, so an entry holding `1000` and `0.0000000000000000000000000001`
  can be admitted that far out of balance.
- `debit`, `credit`, `totalDebit` and `totalCredit` are deprecated: they add
  every currency of an account into one figure (`10 USD` and `-5 EUR` read
  as `5`). They are still served for clients written against 0.5.0.

---

#### Balance Sheet

Shows assets, liabilities, and equity as of a given date.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ balanceSheet(at: \"2024-12-31\") { assets { account balances { number currency } } liabilities { account balances { number currency } } equity { account balances { number currency } } } }"
  }'
```

**Net income in equity.** Income less expenses is not booked to an equity
account until someone closes the year, so `equity` carries it as a line the
node adds. A real account of the same name (a company that came from
QuickBooks keeps an `Equity:Retained-Earnings`) takes the line into its own
row, so each name is one row and the sheet still balances:

- **With no fiscal year start set,** one `Equity:Net-Income` for every year
  up to `at`.
- **Once an admin sets one** (011 unit 7a), `Equity:Retained-Earnings`
  holds every year before the fiscal year containing `at`, and
  `Equity:Net-Income` that year from its first day to `at`, each only when
  not zero. Each is the exact sum of its own period, so the two add up to
  the one line. With `07-01`, `at` 2026-03-31 is in the year that began
  2025-07-01.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{ "query": "mutation { setFiscalYearStart(start: \"07-01\") }" }'
```

`setFiscalYearStart` takes `MM-DD`, a day every year has (`02-29` is
refused with `INVALID_INPUT`), and is admin only. It is a record in the
books, `event "openledger-fiscal-year" "07-01"`, the latest winning, so every
server of the company splits alike; `me { fiscalYearStart }` reads it. There
is no way back to none: `01-01` splits by calendar year. Every balance sheet
uses the start current now, whatever its date, so changing it changes how
past dates split too.

---

#### Income Statement

Shows income, expenses, and net for a date range.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ incomeStatement(from: \"2024-01-01\", to: \"2024-12-31\") { income { account balances { number currency } } expenses { account balances { number currency } } net { number currency } } }"
  }'
```

**Customize it:** Change `from` and `to` to any date range.

---

#### Income Statement by project or payee

`groupedIncomeStatement` splits an income statement by a metadata key (Profit
and Loss by project) or by payee (expenses by vendor, income by customer):

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ groupedIncomeStatement(from: \"2024-01-01\", to: \"2024-12-31\", groupBy: {payee: true}) { groups { value income { account balances { number currency } } expenses { account balances { number currency } } net { number currency } } total { net { number currency } } } }"
  }'
```

- **`groupBy`** takes one of the two: `{payee: true}`, or `{key:
  "ui-dim-project"}` with any metadata key but the node's own
  (`openledger-…`).
- **Which group a line is in:** by key, a line's own value decides, and
  without one its entry's, as in the register. So one bill can be split
  between two projects. By payee, the entry's payee, exactly as written:
  "Amazon" and "AMAZON" are two groups.
- **`value: null`** is the group of the lines with none, and comes last. The
  others are in character order. An empty value or payee counts as none, so
  an empty value on a line leaves it out of its entry's group.
- **`total`** is what `incomeStatement` answers for the period, from the same
  read of the books. The groups' exact sums add up to it; a rounded figure
  (`exact: false`) may not.
- **Signs** are `incomeStatement`'s: income is negative, expenses positive,
  and `net` is positive for a profit.
- **Refused whole, never cut short:** `TOO_MANY_GROUPS`, past 1,000 values or
  20,000 account balances (one for each currency) over all groups. Ask for a
  shorter period.
  `INVALID_PERIOD`: `from` is after `to`. `INVALID_INPUT`: both of `key` and
  `payee`, neither, or a key the report can't use.
- **Weight:** as `incomeStatements` (*Several periods at once*).

---

#### Several periods at once

A column per month or quarter, or a period beside the one before it: ask
for every column in one field, and every column comes from the same state
of the books. A write cannot land between two columns, as it can between
two aliased `incomeStatement` fields, which each read the books on their
own.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ incomeStatements(periods: [{from: \"2024-01-01\", to: \"2024-01-31\"}, {from: \"2024-02-01\", to: \"2024-02-29\"}, {from: \"2024-01-01\", to: \"2024-02-29\"}]) { from to net { number currency } } balanceSheets(dates: [\"2024-01-31\", \"2024-02-29\"]) { at equity { account balances { number currency } } } }"
  }'
```

- **Each column is what the single field answers** for its period or date
  (`incomeStatement`, or `balanceSheet` with its fiscal year split), in
  the order asked. A total is one more period.
- **At most 120 periods or dates** in one call; more is refused with
  `TOO_MANY_PERIODS`.
- **Each field reads the books once.** The two fields in one request are
  two reads, as any two fields are.
- **Two such fields per request.** Each field weighs half the request's
  complexity budget, since 120 periods can be several reports' work: a
  request may hold two of `incomeStatements`, `balanceSheets`,
  `cashFlowStatements` and `groupedIncomeStatement`, and nothing heavy beside
  them.
- **What a field selects counts too** (*What a request may hold*).

---

#### Statement of Cash Flows

Where cash came from and went in each period, by the indirect method: net
income, then the change in every other balance sheet account, in three
sections, then the change in cash.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ cashFlowStatements(periods: [{from: \"2024-01-01\", to: \"2024-12-31\"}]) { netIncome { number currency } operating { account balances { number currency } } operatingTotal { number currency } investing { account balances { number currency } } investingTotal { number currency } financing { account balances { number currency } } financingTotal { number currency } cash { account balances { number currency } } netChange { number currency } cashAtStart { number currency } cashAtEnd { number currency } } }"
  }'
```

- **The sections.** `operating` lists each operating account with
  postings in the period, and the cash its change brought in: minus its
  change, since an asset that grew took cash and a liability that grew
  gave it. `operatingTotal` adds net income. `investing` and `financing`
  are the same, and `cash` lists each cash account's change, with
  `netChange` their total. `cashAtStart` is the cash on the day before
  `from`, and `cashAtEnd` on `to`. In books of one currency the three
  totals add up to `netChange`.
- **Which section an account is in.** The first of these that knows it:
  - its `ui-cash-flow` key: `cash`, `operating`, `investing` or
    `financing` (set it with `updateAccount`);
  - QuickBooks' rule for its `ui-type`: `bank` is cash;
    `accounts-receivable`, `other-current-asset`, `credit-card`,
    `accounts-payable` and `other-current-liability` operating;
    `fixed-asset` and `other-asset` investing; `long-term-liability` and
    `equity` financing;
  - the bank account mapped to it on this node: `depository` is cash,
    `credit` operating, `loan` financing, `investment` investing;
  - its root: Equity is financing, Assets and Liabilities operating.

  A value none of them knows is passed over to the next.
- **Several periods,** as `incomeStatements`: at most 120, from one read
  of the books.
- **Limits.**
  - **One currency.** In books with a currency conversion, or postings at
    a cost or a price (`{…}`, `@`, such as securities bought), a
    currency's sections need not add up to its change in cash.
  - **Periods run forward.** A period whose `from` is after its `to` is
    refused with `INVALID_PERIOD`.
  - **Bank mappings are this node's.** They aren't in the books, so a
    server of the company without the bank connection sorts a mapped
    account by its root, unless the account has a `ui-type`.
  - **Closing entries.** A closing entry booked in the period into a real
    `Equity:Retained-Earnings` or `Equity:Net-Income` (a company that came
    from QuickBooks keeps them) takes the income out of `netIncome` and
    shows it as financing; `ui-cash-flow: operating` on that account
    sorts it back.
  - **Two bank accounts of different kinds mapped to one ledger account**
    (a checking and a card): that account goes by its root.

---

#### Journal (Transaction Log)

List transactions with optional filters.

```bash
# All transactions (default limit: 100)
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ journal { txid date narration postings { account amount { number currency } } } }"
  }'

# Filter by account
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ journal(account: \"Assets:Cash\") { txid date narration postings { account amount { number currency } } } }"
  }'

# Filter by date range with pagination
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ journal(from: \"2024-01-01\", to: \"2024-06-30\", limit: 10, offset: 0) { txid date narration } }"
  }'
```

**Customize it:**

| Parameter | What it does | Example |
|-----------|-------------|---------|
| `account` | Filter to transactions touching this account | `account: \"Expenses:Food\"` |
| `from` | Start date (inclusive) | `from: \"2024-01-01\"` |
| `to` | End date (inclusive) | `to: \"2024-12-31\"` |
| `link` | Only the entries carrying this link, with or without its `^` (an invoice and its payments share one); with the other filters if given, paged after them | `link: \"inv-1042\"` |
| `linkPrefix` | Only the entries with a link that starts with this, with or without its `^`; `plaid-` gives the bank feed's (each entry it books carries `^plaid-<transaction id>`). An empty prefix keeps every entry with a link | `linkPrefix: \"plaid-\"` |
| `newestFirst` | Newest first (default: oldest first). Either way the order every node shares: date, then lamport, then txid, so an entry that reaches a node late takes its place. An edited entry keeps its first version's place within a day | `newestFirst: true` |
| `includeCorrected` | Every record: old versions, deleted entries and the reversals too, each with `current: false` (*Edited and deleted entries*) | `includeCorrected: true` |
| `voided` | Only the voided entries (since 0.12.0): those in the journal at zero (`voidTransactions`). With `includeCorrected`, an entry's old voided versions too, and a voided entry deleted since. `journalPage`'s `total` counts them | `voided: true` |
| `fromBank` | Only the entries from the bank: those with a bank's link, a feed's (`plaid-…`) or a statement's (`bankfile-…`), whichever account they are on (since 0.11.0) | `fromBank: true` |
| `limit` | Max results (default: 100) | `limit: 50` |
| `offset` | Skip N results (for pagination) | `offset: 20` |

`journalPage(…)` takes the same arguments and answers `{ entries total }`:
the page, and how many entries the filters match before `limit` and
`offset`, from one read of the books, so the count always matches the page
(*1 - 100 of N*). `registerPage(…)` does the same for `register`, as
`{ rows total }`.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ journalPage(newestFirst: true, limit: 100) { total entries { txid date narration } } }"
  }'
```

---

#### Register

One account's lines, each with the account's balance just after it (011
unit 6): what a bank or card register shows.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ register(account: \"Assets:Bank:Checking\", where: [{ key: \"ui-dim-project\", value: \"P-104\" }], limit: 50) { id date payee narration amount { number currency } balance { number currency } otherAccounts } }"
  }'
```

- **Order:** the one every node shares (date, then lamport, then txid,
  then the line's place in its entry), **newest first**; `oldestFirst:
  true` turns it around. A node sorts the account's entries for each call,
  so an earlier entry that reaches it late takes its place.
- **`balance`** is the account's, per currency, just after the row: every
  line of the account up to it, from the first entry, whatever `from`,
  `to`, `where` or the order. `exact` says whether every figure is (T76).
- **`periodBalance`** (011 unit 6c, a P&L Detail's *Balance*) is the
  account's running sum from `from`: zero just before it, so the first row
  of the period carries its own amount, then on like `balance`, per
  currency, whatever `where` or the order. A currency with no line since
  `from` is not listed, so it may list fewer currencies than `balance`:
  pair the two by currency, not by place. Without `from` it equals
  `balance`. `exact` covers it too.
- **`where`**: rows carrying every `{ key, value }` given. A line's own
  value for a key decides; a line without the key takes the entry's, so a
  `ui-dim-project` on a line overrides the entry's. The node's own
  `openledger-` keys never match. Filters hide rows; they never change a
  balance.
- **`id`**: `<ui-id or entryId>:<line>`, the same on every node, after a
  restart and through an edit that keeps the `ui-id`. It is unique while no
  two entries share a `ui-id`: the UI writes one per entry. A line of the
  account twice in one entry is two rows.
- **`otherLines`** (011 unit 28, since 0.11.0): the entry's lines on
  accounts other than the row's, in the entry's order, each as
  `Transaction.postings` shows a line (`account`, `amount`, `cost`,
  `price`, `totalPrice`, `metadata`, `bankLine`, `cleared`). A project is
  on the expense's line, not the bank's, so a bank register reads it here:
  `otherLines { account amount { number currency } metadata { key value } }`.
  A second line on the row's own account is left out, as `otherAccounts`
  leaves it out; a voided entry's are at zero. The node works them out
  only for a request that asks, and a page of 100 rows with them weighs
  what it did. An entry with many lines on the account has a row for each,
  every one with all its other lines, so a page whose rows' other lines
  come to more than 100,000 in all is refused whole (`TOO_MANY_LINES`):
  ask for fewer rows. A page of 100 rows always fits.
- **`line`, `bankLine` and `cleared`** (019 unit 2, since 0.12.0): which
  of the entry's lines the row is, counted from 0 as `postings` lists
  them; whether it is a bank's line; and whether it is cleared, as
  `Posting.cleared`. The row's `txid` and `line` are what `setCleared`
  takes (*Cleared marks*); a row with `bankLine` is always cleared, and
  its mark can't be taken off. A voided row isn't cleared.
- **`cleared: [ClearedStatus!]`** (019 unit 2): only the rows whose status
  is one of those given: `[CLEARED]` the ticked ones, `[NOT_CLEARED]` the
  others. Null, or an empty list, gives every row. Like `where` it hides
  rows and changes no balance, and `registerPage`'s `total` counts the
  rows asked for.
- `from`, `to`, `limit` and `offset` as for `journal`, paged after the
  filters, and weighed like it.
- **`registerPage`**: the page and the number of rows the filters match,
  `{ rows total }`, from one read (see `journalPage`).
- **`subaccounts: true`** (011 unit 6b, a P&L Detail report): also the
  lines of every account under `account` — `Expenses:Office` takes
  `Expenses:Office:Paper` and its own sub-accounts, not
  `Expenses:OfficeRent` — whether or not `account` has lines itself (a
  root such as `Income` never does). Give the name without a trailing
  `:`. The rows come grouped by account, in tree order (by name, part by
  part, so `Expenses:Office:Paper:Recycled` comes before
  `Expenses:Office:Paper-Bulk`, and each account's sub-accounts follow
  it), each account's in the order above; each row says its `account`, and
  its `balance` and `otherAccounts` are that account's. An entry with lines
  on two of the accounts has a row in each. The filters, the paging and
  `total` run over all the rows, so `registerPage(account: "Income",
  subaccounts: true, from: …, to: …, oldestFirst: true)` and the same for
  `Expenses` give a period's report in two calls, while each has at most
  10,000 rows (`limit`'s most); past that, page with `offset`.

---

#### Look Up a Single Transaction

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ transaction(txid: \"YOUR_TXID_HERE\") { txid date payee narration tags links author postings { account amount { number currency } } } }"
  }'
```

Replace `YOUR_TXID_HERE` with the `txid` returned from `appendTransaction`.

---

#### Look Up an Account Balance

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ account(name: \"Assets:Cash\") { account balances { number currency } } }"
  }'

# Balance as of a specific date
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ account(name: \"Assets:Cash\", at: \"2024-06-30\") { account balances { number currency } } }"
  }'
```

#### List Accounts

Every account of the ledger, sorted by name — the ones no transaction has
touched included, unlike the rows of `trialBalance`.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ accounts { name openedOn closedOn currencies metadata { key value } } }"
  }'
```

| Field | Meaning |
|---|---|
| `name` | The account, e.g. `Assets:Cash`. |
| `openedOn` | The date of its earliest `open`. |
| `closedOn` | The date of its `close` while its last `open` or `close` by date is a `close`; `null` while open. A posting dated after that `close` (a peer's, or one in the file) makes it inert for this node's writes, and it still shows here. |
| `currencies` | What a transaction dated on or after the account's latest `open` may use: the union over every `open` of it. Empty means any currency. An earlier transaction is judged by the `open`s dated on or before it, and one dated before a future-dated `close` or `open` by the state on its own date. |
| `metadata` | The account's metadata, `[{ key value }]` sorted by key: every key of its `open`s but the node's own (`openledger-…`), overlaid by its account records (`updateAccount`, below), each key's latest value winning. |

An account whose only `open` is quarantined is not listed, and neither is a
`close` with no `open`. The query weighs as much as the other reports, so one
request holds at most eight copies of it, and `verify` plus the four reports
already fill a request.

---

#### Account metadata

An account carries `ui-` metadata for a UI: its display name, code, category,
a UUID (011 unit 3). gl-node stores and returns these keys and checks only
their form and size; what a key means is the UI's. They go on the `open`,
and a later change is an account record, signed and replicated like any
entry, carrying only the keys it changes:

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { openAccount(name: \"Assets:Bank:Checking\", date: \"2026-01-01\", metadata: [{ key: \"ui-name\", value: \"Checking\" }, { key: \"ui-category\", value: \"BANK\" }]) }"
  }'

curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { updateAccount(name: \"Assets:Bank:Checking\", metadata: [{ key: \"ui-name\", value: \"Main\" }, { key: \"ui-category\", value: \"\" }]) }"
  }'
```

In the `.bean`:

```beancount
2026-01-01 open Assets:Bank:Checking
  ui-category: "BANK"
  ui-name: "Checking"

2026-11-28 event "openledger-account" "Assets:Bank:Checking"
  by: "u_3f2a9c0d1e4b5a67"
  record: "…"
  ui-category: ""
  ui-name: "Main"
```

- **Each key's latest value wins.** An account's `open`s and its records
  are read in one order, the one access records use (lamport, then
  content id), so two people changing different keys at once both keep
  their change, and every node shows the same values. An empty value
  clears a key. `accounts` shows the result; the account's name stays its
  id in the books.
- **What a client may write:** `ui-` keys of Beancount's key form, each
  once and at most 100 characters, a value of at most 1,000 characters
  with no control character;
  not empty at `openAccount`. Anything else is `INVALID_INPUT`, and an
  account never opened is `NO_SUCH_ACCOUNT` (a closed one may change).
  A record holds at most 100 keys counted with the node's own (up to five),
  so about 95 client keys; past that, `RESOURCE_LIMIT_EXCEEDED`.
  `updateAccount` takes the write role, as `openAccount` does.
- **Typed into the `.bean` by hand,** an `open`'s keys (any tool's, not only
  `ui-`) and an account record are operator input and show the same way.

---

#### The UI's own records

A UI keeps records of its own in the books (011 unit 5): dimension
definitions and values now, bank rules or recurring templates later. Each
is a Beancount `event` whose type starts with `ui-`, signed and replicated
like any entry, changing no balance. gl-node checks a record's form and
size; what a type means, and how its records combine, is the UI's.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "mutation { writeRecord(type: \"ui-dimension-value\", description: \"P-104\", metadata: [{ key: \"ui-dimension\", value: \"project\" }, { key: \"ui-label\", value: \"Kitchen remodel\" }]) { id date type description } }"
  }'

curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ records(type: \"ui-dimension-value\") { id date description metadata { key value } } }"
  }'
```

In the `.bean`:

```beancount
2026-11-29 event "ui-dimension-value" "P-104"
  by: "u_3f2a9c0d1e4b5a67"
  record: "…"
  ui-dimension: "project"
  ui-label: "Kitchen remodel"
```

- **`writeRecord(type, description, date, metadata)`**, write role: `type`
  is `ui-` then lowercase letters, digits and `-`, at most 100 characters
  (never one of the node's own, `openledger-…`); `description` 1 to 1,000
  characters, no control character; `metadata` `ui-` keys by the account
  rule, an empty value allowed. Dated `date` or today (UTC). The node adds
  `by` (the user id, or `operator`) and a fresh `record` value, so the same
  record written twice is two. Anything else is `INVALID_INPUT`. A record
  holds at most 100 keys counted with the node's own (its envelope, `by`
  and `record`), so about 93 client keys; past that,
  `RESOURCE_LIMIT_EXCEEDED`.
- **`records(type, limit, offset)`**, any key: every record of the type in
  the order the access and label records fold in (lamport, then content
  id), the same on every node, paged and weighed like `journal`. A peer's
  record that arrives late can sort before ones already read, shifting the
  offsets, as it can in `journal`: to see every record, read from offset 0
  again, or in one page (`limit` up to 10,000).
- **Typed into the `.bean` by hand,** a `ui-` event is operator input and
  is listed the same way. Fava shows these records on its Events page.

---

#### Verify DAG Integrity

Checks that all content hashes and parent links are valid.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ verify { ok nodesChecked errors truncated } }"
  }'
```

`errors` lists at most the first 1,000 problems, one per offending node;
`truncated` is how many more were found and not listed (`0` means `errors` is
complete). Three more fields describe what the node holds back: `quarantined`
lists the ids of records kept in the file but not served (at most 1,000),
`quarantinedTotal` counts all of them, and `unparsableBlocks` counts blocks of
the file held as text because they do not parse — request them as
`{ verify { ok quarantined quarantinedTotal unparsableBlocks } }`.

---

#### Node Health (GraphQL)

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ health { status heads peers version } }"
  }'
```

#### The company's other servers (`meshPeers`)

`meshPeers` lists every server this one syncs the company with
(`p2p.bootstrapEndpointIds`, this server left out), connected or not. With
P2P off it is empty.

```bash
curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "{ meshPeers { id name webAddress addresses connected lastHeardFrom } }"
  }'
```

| Field | What it is |
|---|---|
| `id` | The server's node id for this company |
| `name`, `webAddress` | What this server's operator set for it with `setPeerDetails` ([Naming a company's servers](#naming-a-companys-servers-setpeerdetails)); `null` until set |
| `addresses` | Where this server reaches it (`p2p.peerAddresses`). Only for an admin's key or the operator's: every other key gets `[]` |
| `connected` | Connected now, or heard from within three sync intervals (`p2p.antiEntropyIntervalMilliseconds`; 15 s by default). A server that stops turns `false` within about that time; one that loses power or its network can take a little longer |
| `lastHeardFrom` | When it last answered a sync, or sent a message on a connection of its own (RFC 3339, UTC). Kept in memory: `null` until it is heard from after this company starts here |

`peers { id }` is unchanged: the gossip neighbours connected now. In a large
mesh that can be fewer than the servers in sync.

---

#### What a request may hold

A request that asks for too much is refused whole, before anything is read or
written. The message says which limit it passed; there is no `code`.

- **Weight: 4,096 for a request** to a company (1,000 on the node endpoint,
  where a change weighs 600). A report, `accounts`, the bank inbox or a
  mutation weighs 512, so eight fit; `verify` and the fields of several
  periods weigh 2,048. A long `journal` page weighs more. Past 63 fields
  selected inside one of them, it weighs more too. None offers that many: it takes aliases, or fragments that
  repeat the same fields.
- **Fields:** 4,096, each fragment counted wherever it is used.
- **`__typename` and fragments:** 64 inside each top-level field, and 4,096 in
  all, counted the same way. `__typename` can't be given an alias.
- **Nesting:** 16 fields deep; with fragments, 32; brackets of any kind, 64.
- **Names and aliases:** 128 bytes each.
- **Query text:** 256 KiB, not counting variables. Send large data as
  variables. A large one used many times is refused.
- **Also:** 32 operations, 256 declared variables, 32 arguments for a field,
  and no fragment left unused.

## Configuration

The config file is loaded from `gl-node.config.json` (or set `GL_NODE_CONFIG` env var).

The config file must be a regular file of at most 1 MiB. A symlink to one is followed (a mounted ConfigMap works), but a FIFO, directory, device or dangling link is refused at startup, and by `--health-check`, rather than waited on. Its owner and mode are not checked; if it carries `auth.apiKey`, keep it `0600` or use `GL_NODE_API_KEY`.

### Minimal Config

```json
{
  "ledgerPath": "my-ledger.bean"
}
```

### Behind an HTTPS proxy on the same host (`gl-node init`)

```bash
gl-node init --domain ledger.example.com [--data-dir /data] [--output FILE]
```

writes the config of a node that serves `https://ledger.example.com` through
a TLS proxy (Caddy, nginx) on its own host: it binds `127.0.0.1:4000`, trusts
the proxy (`trustedProxies: ["127.0.0.1"]`) and the domain (`allowedHosts`),
and declares the proxy (`tls.mode: "terminated"`), which makes it a **public
node** whatever its bind: auth on, with the key from `GL_NODE_API_KEY` (never
in the file), no GraphiQL, and `/health`'s detail for keys only. Its own
ledger needs no mesh (signing and P2P off); companies are ledger folders in
`<data-dir>/ledgers` (*Several ledgers*). An existing file is never replaced,
and the config is checked to load before `init` reports success. The data
directory defaults to the image's `/data`. Run `init` where the node will run,
as the node's user — in the image, whose working directory is `/data` — since
the config's paths must lie under the node's working directory and are checked
from `init`'s.

### Full Config (All Options)

This block is a **public-bind** example, so it carries everything a
non-loopback `bindAddress` requires: `auth.enabled`, `tls.mode: "terminated"`,
a populated `allowedHosts`, and `graphiql: false`. Each of those is refused at
boot if it is missing — the node will not start half-hardened.

```json
{
  "ledgerPath": "./data/company.bean",
  "bindAddress": "0.0.0.0",
  "port": 4000,
  "watchLedgerFile": false,
  "graphiql": false,
  "cors": { "allowedOrigins": [] },
  "allowedHosts": ["ledger.example.com"],
  "trustedProxies": ["10.0.0.1"],
  "tls": { "mode": "terminated" },
  "auth": {
    "enabled": true,
    "apiKey": "change-me"
  },
  "signing": {
    "enabled": false
  },
  "http": {
    "headerReadTimeoutSeconds": 30,
    "requestTimeoutSeconds": 30,
    "maxConnections": 1024,
    "maxConnectionsPerIp": 64
  },
  "p2p": {
    "enabled": false,
    "secretKeyPath": "./data/iroh.secret",
    "bootstrapEndpointIds": [],
    "gossipIntervalMilliseconds": 5000,
    "antiEntropyIntervalMilliseconds": 5000,
    "swarmTopic": "openledger/transactions",
    "relayMode": "n0"
  }
}
```

`p2p.meshId` is the one option deliberately left out of the block, because the
right value depends on whether the mesh already exists: on an **existing** mesh,
set it to your current `swarmTopic` verbatim — any other value invalidates every
signature already in the mesh. Read [Mesh identity](#mesh-identity-p2pmeshid)
before you set one. It is **required** whenever `signing.enabled` is true: a
signing node without it refuses to boot, and the refusal names that remedy.

> `"apiKey": "change-me"` above is a **placeholder that this node refuses to
> boot with**, on purpose — see [API keys](#api-keys) before you copy the block.

| Field | Default | Description |
|-------|---------|-------------|
| `ledgerPath` | **(required)** | Path to the `.bean` file |
| `ledgersDir` | `./data/ledgers` | Folder of this node's other ledgers, one folder each (see [Several ledgers](#several-ledgers)); missing = none. Under the working directory, and `ledgerPath` may not be inside it |
| `maxLedgers` | `100` | The most ledgers the node serves, its own included. `1`–`100` |
| `bindAddress` | `"127.0.0.1"` | HTTP listen address |
| `port` | `4000` | HTTP listen port |
| `watchLedgerFile` | `false` | Poll the `.bean` every 250 ms and fold a hand edit in promptly. It does **not** control whether a hand edit is accepted — nothing does — see [Editing the `.bean` file](#editing-the-bean-file-by-hand) |
| `graphiql` | `false` | GraphiQL playground; refused outright on a public node (a non-loopback bind, or a proxy in front: `tls.mode: "terminated"` or `trustedProxies` set). The page loads GraphiQL 4.1.2 and React 18.3.1 production builds from `unpkg.com`, each pinned by a Subresource Integrity hash — see below |
| `cors.allowedOrigins` | `[]` | Browser origin allowlist; `"*"` is rejected. A listed origin's preflight answer may be kept for two hours (`Access-Control-Max-Age: 7200`); the list is read at boot, and an origin taken off it is refused from the next start, a cached preflight or not |
| `allowedHosts` | `[]` | Extra `Host` header values accepted, beyond loopback and the bind address. **Required (non-empty) on a public node** — see below |
| `trustedProxies` | `[]` | Reverse-proxy IPs whose `X-Forwarded-For` the rate limiter believes — see below |
| `tls.mode` | `"disabled"` | `"disabled"` (loopback only) or `"terminated"` (TLS at a host/proxy). A non-loopback bind must be `"terminated"`; in-process TLS is not implemented. `"terminated"` makes the node **public** whatever its bind — a proxy on the same host hands a loopback bind the internet — as does any `trustedProxies` entry, so every public-node rule here applies to it |
| `auth.enabled` | `true` | Require `X-Api-Key` header on GraphQL. May be turned off only on a loopback node with no proxy (`tls.mode: "disabled"`), and boot then WARNs that anything on the machine can write the ledger |
| `auth.apiKey` | `""` | The API key value. Required on a public node; on a loopback node with no proxy, empty means the key file below. Minimum 16 bytes; published placeholders are refused — see [API keys](#api-keys) |
| `auth.adminNodes` | unset | EndpointIds of the nodes whose access records (people's keys, roles, revocations) count; unset, every node the mesh admits. Needs `signing.enabled` (people's keys are honoured only on a signing node); an empty list is refused |
| `auth.apiKeyPath` | `"./data/api.key"` | Where a loopback node with no `apiKey` keeps the key it generates on its first boot (0600, owned by the node's user) — see [Using Auth](#using-auth) |
| `plaid.enabled` | `false` | Hold this ledger's bank connections on this node — on **one** node per company; see [Bank connections](#bank-connections-plaid). Needs `GL_NODE_PLAID_CLIENT_ID`, `GL_NODE_PLAID_SECRET` and `GL_NODE_SECRETS_KEY` in the environment, or the ledger is not served |
| `plaid.environment` | `"sandbox"` | `"sandbox"` (Plaid's test banks) or `"production"`; never an address |
| `plaid.clientName` | `"NewGL"` | The name Plaid Link shows, 1 to 30 characters |
| `plaid.suspenseAccount` | `"Expenses:Uncategorized"` | The account on the other side of every imported bank transaction; must be open before a sync — see [Importing transactions](#importing-transactions) |
| `plaid.webhookUrl` | unset | Where Plaid sends this ledger's webhooks: the public `https://` address of `/ledgers/<name>/plaid/webhook` on this node — see [Webhooks](#webhooks). Unset, banks are synced on demand only |
| `plaid.webhookImport` | `"inbox"` | What a webhook's "new transactions" does: `"inbox"` fetches them into the bank-feed inbox for a bookkeeper to book (`fetchBankTransactions`); `"entries"` imports them straight into the books, flagged `!` (`syncBank`) — see [Webhooks](#webhooks) |
| `plaid.redirectUri` | unset | Where Plaid Link comes back to after a bank's own login page (OAuth): a page of the client app, also listed in the Plaid Dashboard under *Allowed redirect URIs*; `https://` only, no query string (in the sandbox also `http://localhost`) — see *Banks that log in on their own site* under [Bank connections](#bank-connections-plaid) |
| `http.headerReadTimeoutSeconds` | `30` | Time a client gets to send a complete request head; also bounds idle keep-alive. `1`–`300` |
| `http.requestTimeoutSeconds` | `30` | Whole-request ceiling, body read and GraphQL execution included. On expiry, `504` with the CORS headers of any other answer and a GraphQL error coded `REQUEST_TIMEOUT`, on every route: the work may still be running and a write may still land, so a client should look before trying again, and not at once. Not `408` (0.7.0 and older): browsers resend a request answered 408 on their own, a write too, and the page never sees it. `1`–`300` |
| `http.maxConnections` | `1024` | Concurrently served connections; excess stays in the kernel backlog. `8`–`65536` |
| `http.maxConnectionsPerIp` | `64` | Concurrent connections one client may hold (keyed per IPv4 address or IPv6 /64, like the rate limiter), so one address cannot take every slot. **It bounds one address or one /64, not one network:** a routed IPv6 /48 is 65,536 /64 keys, far past the global cap, so per-prefix limits wider than a /64 belong in your proxy or firewall. Addresses listed in `trustedProxies` are exempt — list your reverse proxy there, or every client behind it shares this cap. Clamped to `maxConnections`. `8`–`65536` |
| `http.maxRequestsPerLedger` | `64` | GraphQL requests one ledger serves at once; past it the ledger answers `503 LEDGER_BUSY` with `Retry-After`, and the node's other ledgers are unaffected. Counted after the key check, so only callers the ledger accepts take a slot. Each request runs on a thread of the runtime's blocking pool, at most 256 at once on the node (half the pool, which commits and the `.bean` poller also use); past that a request waits its turn, holding no thread. So a long report on one ledger does not hold up the requests of another. `1`–`65536` |
| `http.rateLimit.perKey` | `120` | GraphQL requests a minute one caller with a key a ledger accepts may make on that ledger: a person (by user id, so a replaced key keeps the budget) or the operator key, whatever address it comes from, so people behind one office address each have their own. Each ledger counts its own; the node endpoint, `/node/graphql`, counts the operator key on its own too. Past it: `429` with `RATE_LIMITED`. `10`–`6000` |
| `http.rateLimit.perAddress` | `60` | GraphQL requests a minute from one client address (an IPv4 address or an IPv6 /64, behind `trustedProxies` the forwarded one) without a key a ledger accepts: no key, a wrong key, a name not served, all of them on one count whatever ledger name they use. On a node with auth off (no keys to tell callers apart by) every caller is counted this way, on each ledger. `/health` keeps its own 120 a minute. `10`–`6000` |
| `http.healthShowsVersion` | `true` | Whether `/health` tells a caller without a key the node's `version`, beside `"status":"ok"` (011 unit 8b; on by default since 8c), on any node; `heads`, `peers`, `startAt` and `finishedAt` need a key (except on a node with auth off, which tells everyone everything). `false` brings back L-09's bare `{"status":"ok"}`: a version names the advisories that apply to the build. A node older than 0.8.0 refuses a config that has it |
| `signing.enabled` | `false` | Sign transactions with Ed25519. Forced on when `p2p.enabled`. When on, the node's author id is its key's public half, P2P on or off |
| `signing.allowWritesWhenEverySignatureFails` | `false` | Accept API writes even when every signature in the history failed at boot (a wrong `meshId` or key); by default they are refused with `EVERY_SIGNATURE_FAILED` (§Mesh identity) |
| `p2p.enabled` | `false` | Enable Iroh mesh replication |
| `p2p.secretKeyPath` | `./data/iroh.secret` | The node's Ed25519 key — its QUIC identity **and** its signing key. Created `0600` if absent. An existing file is refused unless it is a regular file (not a symlink), owned by the uid the node runs as, and not readable by group or other |
| `p2p.bootstrapEndpointIds` | `[]` | Allowlisted peer EndpointIds; empty drops inbound `Supply` |
| `format.wire2` | `true` | Dial anti-entropy and gossip in the wire-v2 encoding (§Format v2). Both encodings are always served; `false` only to talk to a node on a build from before Format v2 |
| `format.idv2` | `true` | Write records in Format v2 — an id that covers the author, signed in signature v4 (§Format v2). Both formats are always accepted; `false` only to write for a node on a build from before Format v2 |
| `p2p.joinFrom` | unset | One of `bootstrapEndpointIds` that a node which has written nothing joins from: its history is adopted past the adoption ratchet until the node holds all of it (§Mesh identity, *Joining a mesh*) |
| `p2p.gossipIntervalMilliseconds` | `5000` | Accepted but currently unused (reserved for gossip pacing) |
| `p2p.antiEntropyIntervalMilliseconds` | `5000` | ALPN head-exchange cadence; minimum `100` |
| `p2p.antiEntropySessionSeconds` | `300` | Wall-clock cap on one anti-entropy session, inbound and outbound; the server closes an expired connection with code 5 `session-deadline`. `30`–`3600` |
| `p2p.antiEntropyMaxAdvertPages` | `512` | Pages one peer's `HaveHeads` advert may span. `256`–`1024` |
| `p2p.antiEntropyMaxAdvertIdBytes` | `67108864` | Distinct advertised id bytes one exchange may hold (64 MiB). Lower it to trade catch-up headroom for memory. `16777216`–`67108864` |
| `p2p.antiEntropyMaxSessionFrames` | `100000` | Frames one anti-entropy connection may cost, on either side. `10000`–`1000000` |
| `p2p.antiEntropyAcceptBurst` | `8` | New inbound anti-entropy connections one peer may open back to back; beyond it, one per refill interval (refusals close with code 6 `accept-rate-limit`). `2`–`256` |
| `p2p.antiEntropyAcceptRefillMilliseconds` | `2000` | One accept token back per this interval. `100`–`30000` |
| `p2p.antiEntropyMaxConcurrentExchanges` | `8` | Outbound anti-entropy exchanges this node runs at once, across all peers; past it, peers wait their turn in order. Each exchange against a hostile peer can hold ~130–150 MiB at worst. `1`–`64` |
| `p2p.antiEntropySupplyBackoffSeconds` | `60` | When a peer's batch would not fit under the 64 MiB ledger cap, that peer's `Supply` is not applied again for this long (one warning per deferral). `5`–`3600` |
| `p2p.listenPort` | `0` | UDP port the P2P endpoint listens on. `0` picks a new random port at every boot; set a fixed port on any node whose address other nodes list in `peerAddresses`, and open it (UDP) in the firewall |
| `p2p.peerAddresses` | `{}` | Where allowlisted peers listen: `{ "<EndpointId>": ["host:port", …] }`, 1–16 addresses each, every key one of `bootstrapEndpointIds`; names re-resolved every 5 minutes (every 10 s until each has first resolved) — see [Relay mode](#relay-mode-p2prelaymode) |
| `p2p.peerDetails` | `{}` | What this server calls its peers: `{ "<EndpointId>": { "name": "Miami office", "webAddress": "https://ledger2.example.com" } }`, set with `setPeerDetails` and shown by `meshPeers`. A malformed value is refused; an entry for a server not in `bootstrapEndpointIds` is passed over with a warning. Releases before 0.10.0 refuse the key — see [Naming a company's servers](#naming-a-companys-servers-setpeerdetails) |
| `p2p.relayMode` | `"n0"` | `"n0"` (public Iroh relays and discovery), `"disabled"` (direct addresses only) or `"custom"` (the mesh's own relay, `relayUrl`, plus direct addresses; nothing goes to n0). Anything else is refused at boot — see [Relay mode](#relay-mode-p2prelaymode) |
| `p2p.relayUrl` | unset | The mesh's own relay for `relayMode: "custom"`: `https://host[:port]` of an `iroh-relay` server, the same on every node; no user info, query or path. Refused with any other mode |
| `p2p.swarmTopic` | `openledger/transactions` | Gossip topic (and, before `meshId` existed, the signature domain); required unique on a public bind. Same form as `meshId`: non-empty, no surrounding whitespace, ASCII letters, digits and `- _ . : /`, up to 128 bytes |
| `p2p.meshId` | *(unset)* | Mesh identity bound into every signature. **Required when `signing.enabled`** — a signing node without it refuses to boot. **Existing mesh: your current `swarmTopic`, verbatim** — any other value invalidates every signature already in the mesh. New mesh: a random UUID — see below |

**`allowedHosts`.** The request guard checks the `Host` header on every
GraphQL request, which is what stops a DNS-rebinding page in a browser from
driving your node. Loopback names (`localhost`, `127.0.0.1`, `::1`) and a
non-wildcard `bindAddress` are always accepted; everything else has to be
listed. A wildcard bind such as `0.0.0.0` names no host a client could send,
so on a public node (a non-loopback bind, or one behind a proxy, which sends its domain) an **empty `allowedHosts` is refused at boot** rather
than left to reject every request with a `403` at runtime. Entries are bare
hostnames or IP literals — no scheme, no port, no path, no IPv6 brackets and no
trailing dot. The guard strips the port and brackets from every `Host` header
before the lookup, so an entry spelled `ledger.example.com:443` or `[::1]` could
never match; each of those is refused at boot with the spelling to use instead.

Two things the guard deliberately does not hide:

- **`OPTIONS` is answered for any `Host`.** The CORS layer short-circuits every
  `OPTIONS` request before the Host guard, and the response carries the route's
  `Allow` header (`GET,HEAD,POST` on `/graphql` with GraphiQL on, `GET,HEAD`
  with it off or on `/health`). A rebinding page can read that much — "a
  gl-node is here, GraphiQL on or off" — and nothing else: no data, no
  mutation, no version.
- **Loopback names are interchangeable in `Origin`.** Same-origin is judged as
  "the `Origin` host is an allowed host and its port equals the request's", so
  a page at `http://localhost:4000` is accepted by a request sent to
  `127.0.0.1:4000`, and vice versa. That matters only if a *different* service
  on another loopback address shares the node's port; CORS preflight still
  blocks cross-origin JSON `POST`s.

**`trustedProxies`.** Behind a TLS terminator every request arrives from the
same socket address, so without this list the whole internet shares a single
rate-limit bucket and one client can starve everybody. List the **exact IP
addresses of the proxies themselves**; when the TCP peer is one of them, the
client is identified by the rightmost `X-Forwarded-For` entry that is not
itself a trusted proxy (the standard anti-spoof parse — entries further left
were supplied by the client and are ignored).

Three limits are deliberate, not omissions:

- **Exact IP literals only.** No CIDR ranges, no hostnames, no ports. A range
  is a promise about addresses you do not control today; an entry that fails to
  parse is refused at boot rather than silently dropped from the trust set.
- **`X-Forwarded-For` only.** RFC 7239 `Forwarded:` is not read.
- **Empty means trust nothing**, and every client is keyed by its TCP peer
  address. That is the fail-closed default; a node with `tls.mode:
  "terminated"` and an empty list logs a warning at boot saying so.

Listing an address an untrusted client can reach lets that client choose its
own rate-limit identity, so list the terminator and nothing else.

**`http`.** These are the node's own connection-level backstops (header-read
timeout, whole-request timeout, connection ceiling). Omit the section entirely
and you get the values in the table, which is what the node has always applied.
The bounds in the table are enforced at boot in both directions: `0` does not
mean "no limit", it means the server answers nothing, and a value large enough
to be "effectively unlimited" simply re-opens the attack the limit exists to
close.

A public bind sits behind a TLS-terminating reverse proxy, and **that proxy
must enforce equivalent header, body, request and connection limits of its
own.** Nothing here relieves it of that: by the time a request reaches this
node, the proxy has already accepted the connection and is holding it. Treat
these values as the floor under a misconfigured or bypassed proxy, not as the
deployment's limits.

**GraphiQL's assets come from a CDN.** With `graphiql: true` the page at
`GET /graphql` loads GraphiQL **4.1.2** and React/React-DOM **18.3.1**
production builds from `unpkg.com`. Each tag carries a SHA-384 `integrity`
hash, so a CDN that serves anything else is refused by the browser and the page
stays blank rather than running it. No other origin is contacted. The tab is
still a same-origin session on the node, which is why GraphiQL is off by
default and refused on any public node.

### Log volume on a public bind

A node bound to a public address accepts QUIC handshakes from anyone. Refusals are logged at bounded rates:

- one line per 10 s for every peer not on the allowlist, taken together;
- one per 10 s per allowlisted peer and reason;
- one per 10 s per HTTP client for requests the Host/Origin/Content-Type guard refuses.

Each window's suppressed count is logged when the window closes. iroh's own per-handshake warnings (unknown ALPN, a handshake aborted by the peer) are silenced by the default filter, `info,iroh::protocol=error`, which the Docker images and the installer leave in force (they set no `RUST_LOG`). **If you set `RUST_LOG`, it replaces that default: keep `iroh::protocol=error` in it**, or any dialer can write ~300–700 bytes of log per handshake. Put the same log-volume controls (rotation, rate limits in your log shipper) on the QUIC port as on the HTTP edge.

The request log (below) is not bounded: one line per HTTP request.

### Request log

The node writes one line per HTTP request: target `http` for a request a key
let through to GraphQL (and a busy ledger's 503 to a key holder),
`http::stranger` for every other — every `/health` included, a keyed one too,
since `/health` checks the key itself:

```
INFO http: ledger=acme method=POST path=/ledgers/acme/graphql operation=AddTransaction kind=mutation fields=appendTransaction user=u_7f3a09c1d2e4b5a6 status=200 errors=0 ms=12 client=203.0.113.9
WARN http::stranger: ledger=acme method=POST path=/ledgers/acme/graphql operation=- kind=- fields=- user=- status=401 errors=0 ms=0 client=198.51.100.4
INFO http::stranger: ledger=default method=GET path=/health operation=- kind=- fields=- user=- status=200 errors=0 ms=0 client=127.0.0.1
```

- `ledger` is the company (`default` for `/graphql` and `/health`, `-` for
  none); `/ledgers/acm%65/graphql`, which serves `acme`, says `acme`.
- `operation` is the `operationName` the client sent: `-` when it sent none,
  `?` when it is not a GraphQL name of at most 64 characters. Naming the
  operation in the query (`mutation SyncBank(…)`) is not enough: send the
  name as `operationName` too, as every request in
  `docs/api/openledger.insomnia.json` does. It is the client's label for its
  request, not what ran; `kind` and `fields` are that.
- `kind` is whether the request was a `query` (it reads), a `mutation` (it
  can change something) or a `subscription`: the kind of the operation the
  node picks to run, as `fields` below says, whatever the client named it.
  `-` when the node picks no operation; a kind shows when the operation it
  picked then ran nothing, as `fields` does (a refused role, a field it
  does not have).
- `fields` is what the request ran, or asked to: the root fields of the
  operation the node picks to run — the one `operationName` names, or the
  query's only one, named or not — whatever the client called its request
  or whether it named it: `fields=syncBank`, `fields=bankInbox,connectedBanks`.
  The field, never its alias or its arguments, each once, in the query's
  order; fields in fragments at the root count. What was asked shows even
  when it did not run: a field the node does not have (`errors=1`), a request
  the key's role does not allow, a field skipped with `@skip(if: true)`. At
  most eight, then `+N` for the rest — fewer when the line has no room left
  under 512 bytes. `-` when the node read no query or would run none: a
  stranger's request, `/health`, the Plaid webhook, a busy ledger's 503, a
  query that does not parse or is past the parser's limits, an
  `operationName` the query does not have, or several operations and no
  `operationName`; and when the operation it picked has no field it could
  name (only a spread of a fragment the query lacks).
- `user` is the person's user id, `operator`, or `-` when no key let the
  request through — one it let through keeps its user even when the handler
  never answered (the request timeout's 504, a client that hung up). On a
  loopback node with `auth.enabled:
  false` every caller is the operator.
- `errors` counts the GraphQL errors in the answer, never their messages.
- `client` is the caller's address as the rate limiter works it out: behind a
  proxy listed in `trustedProxies` (the installer's Caddy) the address it
  forwarded, otherwise the TCP peer, whatever `X-Forwarded-For` says.
- `path` is the path only, never the query string, escaped, and cut to 128
  bytes and marked `…` when longer; a non-standard `method` is `?`.
  `cut_short=true` (with `status=-`) marks a request whose answer was never
  sent: a client that hung up. A write may still have landed — a mutation
  runs to its end once it starts — so look in the books before telling a
  client their posting failed. The same holds for a `status=504` line, the
  request timeout's answer (0.7.0 and older: a `cut_short=true` line). Both
  name the `user` a key let through, so they are key holders' lines, but
  not the `operation` or `fields`: the handler never answered.

**Level:** `INFO` for an answer below 400, a passing `/health` included;
`WARN` for 4xx, 5xx and a request cut short — a refused or failed request,
not a fault of the node. **Never logged:** the key, any header, the body, the
query text, its variables, the URL's query string.

**Every request, unbounded.** Every request gets its line, a stranger's too:
wrong keys, 429s, guard refusals, preflights, 413s, 404s, `/health` and
requests cut short (build-log 010). Nothing caps them: a caller with no key
writes one line, under 512 bytes, per request it sends, as fast as it sends
them, and a flood can push everything else out of the log's rotation (on an
installed server, Docker's 10 MB × 5) within minutes. That is the
maintainer's decision (`docs/audits/OUTSTANDING_TASKS_11_16.md`); on a
public server, put a request rate limit in front of the node or in your log
shipper if that matters to you. No line can be forged: every value a caller
chooses is checked or escaped.

The request line is on by default; `RUST_LOG=info,iroh::protocol=error,http=off`
turns it off, and `…,http::stranger=off` turns off strangers' lines only (a
filter's target is a prefix: `http` covers both). The node's log is plain text, without colour codes, whenever its
output is not a terminal (`docker logs`, a file, a log shipper).

On a server set up by the installer, `openledger logs` reads it: `--tail` to
keep streaming, a company's name for its lines only, `--http` for the request
lines only, `--no-strangers` without strangers' (`docs/OPERATIONS.md`), and
`openledger request-log on|off|key-holders` sets which ones the node writes:
every one (the default), none, or only a key holder's; it restarts the node.
`scripts/run_local_node.sh --no-strangers` (or `--no-request-log`) runs a
local node without strangers' (or without any).

### API keys

`auth.apiKey` is the only credential in front of the writable GraphQL
mutations, so generate one — do not invent one by hand:

```bash
openssl rand -hex 32
```

Two boot rules back that up, and both apply whenever `auth.enabled` is true —
to a key typed into the key file by hand too —
including on a loopback bind (`bindAddress` is one edit away from `0.0.0.0`,
and a key that was never secret does not become one):

- **Minimum 16 bytes.** Shorter keys are refused, naming the field and the
  length found.
- **A denylist of published placeholders.** Every sample value that appears in
  this repository — this README's `"change-me"` included — plus the usual
  stand-ins (`changeme`, `password`, `secret`, `test`, …) is refused outright.
  Matching is exact and case-insensitive on the trimmed value, so a real
  32-byte key that happens to contain the word "secret" still boots. A test
  parses every `"apiKey"` published in this file and asserts it is on that
  list, so the samples here are guaranteed non-bootable by construction.

The key can also come from the **`GL_NODE_API_KEY` environment variable**,
which is the better place for it: the config file tends to be committed, baked
into an image, or mounted read-only, and a secret in any of those is a secret
that leaks. When both are set, **the environment wins** and the node logs a
warning naming the winner — so rotate by changing the environment variable and
restarting. (Do not rely on the file value being the one in use.) Setting
`GL_NODE_API_KEY` does **not** turn authentication on: with `auth.enabled:
false` the key is ignored, and the node logs a warning at boot saying so
(without printing the key). On Unix, a
config file that carries a non-empty `apiKey` and is readable by group or other
also draws a warning at boot; `chmod 600` it, or move the key to the
environment.

### Relay mode (`p2p.relayMode`)

With the default, `"n0"`, the node's endpoint uses the public relay and
discovery infrastructure run by n0 (the Iroh maintainers): it publishes a
record under its EndpointId to n0's discovery service saying how to reach it,
so peers can find it by id alone, and it falls back to n0's public relay
servers when a direct connection cannot be made. Peer traffic stays end-to-end encrypted, so a relay
cannot read directives, but it is **not private**: the operator of that
infrastructure can see that your node exists and is online, its IP address,
which EndpointIds it talks to, and when and how much. That is why a node on
`"n0"` logs a warning at every boot.

`"disabled"` builds the endpoint with no relay and no discovery, so nothing
about the node is published anywhere. Peers then connect on direct addresses
only, and a node learns them from **`p2p.peerAddresses`**: each allowlisted
peer's EndpointId mapped to where it listens —

```json
"peerAddresses": {
  "<peer EndpointId>": ["ledger.acme.com:4433", "203.0.113.7:4433"]
}
```

Each key must be one of `bootstrapEndpointIds` (an address says where an
admitted peer is; it never admits one), with 1 to 16 addresses written
`host:port` or `[v6]:port` (an incomplete IP such as `203.0.113:4433` is
refused — the system resolver would read it as another host). Host names are
resolved at boot and every five minutes after, so a server whose IP changes is
followed — every 10 seconds instead while an address has never resolved, so a
node started before its peers finds them within seconds; a name that does not
resolve is logged and retried, and that address's last known IPs are kept
meanwhile. With `"disabled"`, a bootstrap peer
that has no `peerAddresses` entry cannot be reached, and boot names it. The
port in an address is the peer's **`p2p.listenPort`** (UDP): by default a node
listens on a new random port at every boot, so set a fixed one on every node
others reach by address, and open it in the firewall. The peer must accept connections at that
address: a server with a public address and an open port, or a machine on the
same network. `peerAddresses` also works beside `"n0"`: its addresses are tried
along with whatever n0's discovery finds.

`"custom"` uses **the mesh's own relay** instead of n0's: an `iroh-relay`
server you (or your provider) run, named by **`p2p.relayUrl`** —

```json
"relayMode": "custom",
"relayUrl": "https://relay.example.com"
```

Every node registers at that relay, and every bootstrap peer is looked up
there as well as at its `peerAddresses`, so nodes behind office routers reach
each other with no address of their own to give. Traffic through the relay
stays end-to-end encrypted; the relay's operator — you — sees which nodes talk
to each other, n0 sees nothing (no n0 relay, no n0 discovery). Use **one relay
per mesh**, the same `relayUrl` on every node: a node registers at exactly one
relay, and that is where its peers look for it. The URL must be `https` with
nothing but a host and port, and the relay's certificate must come from a
public certificate authority (for example Let's Encrypt, which `iroh-relay`
can obtain itself): nodes verify it against the standard public roots, and a
self-signed or private-CA certificate leaves them unable to connect.
`"custom"` with neither `relayUrl` nor `peerAddresses` is refused, since it
would reach no peer. Configure the relay to admit only the mesh's own nodes —
an allowlist of their EndpointIds in the relay's own config.

### Mesh identity (`p2p.meshId`)

> **On an existing mesh: set `p2p.meshId` to your current `swarmTopic`
> verbatim — any other value invalidates every signature already in the mesh.**
> Copy it byte for byte, on every node. `meshId` is **required** on any node
> with `signing.enabled`: one without it refuses to boot with an error that
> says exactly this (it never prints the topic).

The swarm topic is a *reachability* string: anyone holding it
plus one member EndpointId can join the gossip overlay. Using it as the
signature domain too meant two meshes that happened to pick the same custom
topic accepted each other's signed directives. Setting `meshId` separates the
two; any identifier of ASCII letters, digits and `- _ . : /` up to 128 bytes is
accepted.

Because a mesh that signed before `meshId` existed signed under its topic — and
keeps that domain by copying the topic into `meshId` — **`swarmTopic` is held to
exactly the same form rules** — non-empty, no
leading or trailing whitespace, ASCII letters, digits and `- _ . : /`, at most
128 bytes — and a value that breaks them is refused at boot rather than
trimmed. The refusal names the field, the value's length and the byte offset of
the stray whitespace, never the value itself (it is the join credential). A
topic differing by one space between two nodes is not a cosmetic difference: it
is a different gossip overlay *and* a different signature domain, and it would
otherwise surface much later as `InvalidSignature`.

Before this release a signing node could leave it unset, and its domain was
then `swarmTopic`. A signature is checked by reconstructing the signed message
with the verifier's own domain, so **changing the resolved domain invalidates
every signature already persisted and every signature peers hold** — which is
why the only safe `meshId` for an existing mesh is the string it already signs
with. A node with signing off may still leave `meshId` out; it signs nothing.

A node started with the wrong domain (or the wrong key) says so: at boot every
signature in its history fails, it logs *"EVERY signature this node checked
failed"*, and it **refuses API writes** (`EVERY_SIGNATURE_FAILED`) until it is
restarted with the right `meshId` and key — the history is quarantined, not
lost, and loads again then. A line typed into the `.bean` meanwhile is held in
the file as written, not signed, and adopted at that boot. A write made
meanwhile would be signed under the wrong domain, and at the next boot it would
verify and hide the warning. To write anyway, set
`signing.allowWritesWhenEverySignatureFails: true`.

**New mesh.** Generate a random UUID (`uuidgen`) and a unique `swarmTopic`, set
both on every node before the first directive is written, and there is nothing
else to think about.

**Existing mesh — the required step when you upgrade.** Set `meshId` to the
current `swarmTopic`, byte for byte, on each node. The resolved domain does not
change, so no signature is invalidated and no maintenance window is needed:
nodes can be switched one at a time, before or as each one is upgraded. What it buys is that the two are now separate
settings — from then on you can rotate `swarmTopic` (the join credential)
without touching the signature domain. The shipped
`deploy/gl-node.docker.json` does exactly this (`"meshId":
"openledger/docker-dev"`, its own topic).

**Existing mesh — moving to a *different* domain** (for example, two meshes
that share a topic string and must stop accepting each other's directives) is
a coordinated, all-at-once change, and every directive signed before it stops
verifying. Do it only if you need it:

1. **Pick one new value** and use that same string on every node. It is
   compared byte for byte, so leading or trailing whitespace is refused at boot
   rather than silently trimmed — a value that differs by one character between
   two nodes is a mesh-wide verification failure that presents as "the other
   node's key is wrong".
2. **Take a maintenance window and switch every node together.** During the
   window the mesh is partitioned by domain: a node on the new `meshId` cannot
   verify anything signed by a node still on the old domain, and vice versa.
   Anti-entropy will keep retrying, so a short split heals once every node is
   over, but a node left behind stays permanently unable to accept its peers'
   directives.
3. **Expect already-persisted signatures not to re-verify.** Directives written
   before the switch were signed under the old domain. They stay in the ledger
   and their content ids are unchanged — the content hash does not include the
   signature envelope — but a signature check against the new domain will not
   pass for them. Verify the mesh has converged *before* the switch, so nothing
   is still in flight that needs its signature checked afterwards.

**Confirm the boot log** either way. Each node logs the domain's `source`
with its length and a four-character prefix — never the value itself, because a
`meshId` copied from the topic *is* the gossip join credential. All nodes must
report `source="p2p.meshId"` and the same length and prefix.

Rolling back is the same procedure in reverse, with the same window.

#### Joining a mesh / removing a peer

Replication has one bound it applies to *this node's own clock*: a directive
whose `openledger-lamport` would move the node's clock by 2^32 or more in one
step is refused (`LAMPORT_ADVANCE`, the adoption ratchet) until the node has
caught up through the directives in between. On a dense history a fresh node
therefore joins by anti-entropy alone, in any delivery order: each round adopts
what is within reach, the clock rises, the next round adopts the rest. That
stops holding the moment the history carries **one gap of the size the ratchet
permits** — a single legal directive at `clock + 2^32 − 1`, adopted by every
node at the time, or a jump of any size in a history written before the ratchet
existed (a hand-typed `openledger-lamport`, say). Every node that adopted the
jump carries on normally, and its own writes are accepted everywhere. But a
node that joins **later**, or is **rebuilt from an empty disk**, climbs to the
clock just below the jump and finds the first honest directive after it a full
step away. The only bridge is the jumping directive itself — and if its author
has since been **removed from the allowlist** (the remedy the `LAMPORT_CEILING`
text prescribes), that bridge is refused at intake, permanently. The same holds
without any lamport rule when the removed author's directive is a
*transaction*: everything authored on top of it names it as a parent, and a
node that refuses the parent buffers all of it as orphans forever
(`MISSING_PARENT`).

The node **tells you** when it is in this state: at boot, and when an adoption
opens one, it logs *"the ledger history carries a lamport gap no honest mesh
makes"* (or *"an adopted directive opened a lamport gap"*). It is judged on the
history the node serves — two consecutive lamport values at least 2^28 apart,
which honest traffic never produces (each event moves the highest clock by one)
— so honest meshes, however many nodes join them, never see it, and a record
the same boot quarantines (an edited lamport line, say) does not trigger it.
The line names the author at the top of the gap: the node that jumped the
clock, or — on a node that no longer holds the jumping directive (its author
removed, or the directive deleted) — the first honest record stamped above it;
the node cannot tell which, and says so. A gap under 2^32 is only *diagnosed*:
anti-entropy still crosses it, and nothing needs doing. A gap of 2^32 or more
is the one later joiners cannot cross, and the line then gives the bootstrap
join below. A `LAMPORT_ADVANCE` refusal that
repeats tick after tick on a fresh node is the same state seen from the other
side.

**Removing a peer from the allowlist** is therefore a two-part decision. Its
directives already in the history stay there (the mesh keeps what it accepted,
and peers keep re-supplying anything you delete), and from then on **every
later joiner must be joined by bootstrap, not by anti-entropy alone**:

1. **Pick a current peer** — any node that already holds the whole history —
   and stop it cleanly. A node folds its `<ledgerPath>.journal` into the `.bean`
   at shutdown (and at startup and every full rewrite), so a stopped node's
   `.bean` is complete and canonical. Do not copy a live node's file (its latest
   writes may still be in the journal), and do not copy the journal itself: it
   is that node's own crash-recovery sidecar, and the compacted `.bean` already
   holds everything it did.
2. **Copy that peer's compacted `.bean`** to the joiner's `ledgerPath`. Copy
   only the `.bean`; the joiner creates its own `.lock`, `.journal` and key.
3. **Boot the joiner under its own key and its own author id** — its own
   `p2p.secretKeyPath`, the same `meshId`, its own EndpointId on everyone's allowlist
   as for any new node. Nothing in the copied file belongs to the joiner: boot
   loads every enveloped record as *history* (author, lamport, parents and
   signature verified as they were written, whoever wrote them) and the
   joiner's clock **resumes above the highest lamport in the file**, so the gap
   is behind it. The removed author's records load too, exactly as they sit in
   every other node, because a file is history, not intake — the allowlist
   governs what a peer may *send*, not what a node already holds.
4. **Start the peer again and let anti-entropy finish the join.** Everything
   authored since the copy is within one ratchet step of the joiner's clock and
   arrives normally; the joiner's own writes are accepted by every node. The
   boot warning above fires on the joiner at every boot, naming the jump's
   author; that is expected — the gap is in the history it now serves — and it
   is your confirmation that the copy carried the gap.

This is the join the test `h19_fresh_node_bootstrapped_from_a_peers_file_converges`
performs (`crates/p2p/tests/convergence.rs`): the copy boots with the peer's
whole history, the removed author's directive included, every node authors on
top, and the mesh converges — equal DAGs, heads and balances — with the joiner's
own directive accepted everywhere.

**Joining over the wire instead (`p2p.joinFrom`).** When the history's problem
is a gap alone — a removed author's jump that was an `open`, or a history
written before the ratchet — the joiner can skip the copy: set `p2p.joinFrom`
on it to a current peer's EndpointId (one of its `bootstrapEndpointIds`) and
start it with an empty ledger. While the joiner holds no record of its own it
adopts what that peer serves past the ratchet — the trust you would give that
peer by copying its `.bean` — and every other check still applies (the
ceiling, the allowlist, signatures, content). Once the peer has nothing left
the joiner lacks, the window closes (*"joined: this node holds everything its
join peer serves"*) and the ratchet applies to it like any peer. Records from
any other peer are ratcheted throughout. A removed author's *transaction* is
still refused by the allowlist, so a history built on one needs the copy above.
Once joined you can remove the setting; a node that has written ignores it and
says so at startup. The tests `h19_fresh_node_converges_after_a_maximal_legal_jump_and_allowlist_removal`
and `h19_pre_t63_history_with_one_large_jump_is_joinable` perform this join.
There is no exemption for "first contact" with an unnamed peer: that would be
exactly the unbounded jump the ratchet exists to remove, on the nodes least
able to notice.

Two related rules that do **not** change: a transaction's parents are chosen
so that no author's heads can crowd out another's (at most `max(1, 256 /
authors)` per author, then smallest id — so a peer that grinds content ids cannot keep an
honest head unmerged), and a peer's transaction is never refused for the number
of heads its author holds on this node (that bound made DAG membership depend on
which subset a peer chose to serve first; frontier size is a cost every replica
pays alike, divergence is not).

### Format v2 (`format.wire2`, `format.idv2`)

Format v2 is the one coordinated change to what nodes put on the wire and in
the ledger (the design is `docs/FORMAT_V2_DESIGN.md`). Both switches are **on by
default**, so a new mesh is in Format v2 from its first record. Every node on
this build **accepts** both formats; the switches decide only what a node
**emits**. A node on a build from before Format v2 reads neither: upgrade every
node to this build, or set both switches to `false` on every node until the
older ones are upgraded, then remove them (one node at a time is fine — a mesh
holding both formats converges).

**`format.wire2` — the wire encoding.** Frames are sent externally tagged
(`{"supply": {...}}`), so a node decodes a frame straight into its message
instead of buffering it whole first; the size and count checks of the old
encoding still run in front of it. A switched node dials the
`openledger/anti-entropy/2` protocol and gossips on `<swarmTopic>/2`; every node
serves both protocols, so anti-entropy works across a mixed mesh, while
announcements reach only the nodes on the same topic until everyone has
switched (anti-entropy still delivers everything). It changes nothing stored
and can be switched back. On a mesh moving from `false` to the default, switch it
first.

**`format.idv2` — record identity and signatures.** A record written through
the API carries `openledger-format: "2"`. Its id then covers its author as well
as its body, so another peer that publishes the same body first owns only its
own copy — not yours (before, the first copy of a body held the id, whoever
signed it). And it is signed over a length-prefixed message, which no field
value can shift across a field boundary. Two consequences to know:

- **The same body from two different authors is two records**, both counted.
  The same author writing the same body twice is still one record.
- **Existing records keep their v1 ids and signatures forever** — nothing is
  rewritten — and a node that switches still verifies its own v1 history. A
  ledger written before this default keeps its v1 records; the node's new
  writes are v2.

A line typed into the `.bean` keeps v1 identity on a switched node, so every
repair this README prescribes ("delete its `openledger-*` lines so it is
re-adopted under the same id") still gives the record back its id; a typed line
that spells `openledger-format: "2"` itself (with its `openledger-author`) stays
v2. On a mesh moving from `false` to the default, switch it mesh-wide in one
window, like `meshId`, so the mesh does not write the same transaction under
both formats.

### Using Auth

Auth is **on by default**, on every bind. Every `/graphql` request carries a
key in an `X-Api-Key` header. A node accepts two kinds:

- **The operator key**: the node's own (`auth.apiKey`, `GL_NODE_API_KEY` or
  the generated key file, below). It may do everything on this node, and it
  is never replicated: each node has its own. Use it to run the node and to
  issue the first people's keys.
- **People's keys**: one per person, with a role, issued by an admin and
  honoured by every node of the mesh (below, *People and keys*).

Each request is checked against the caller's role **before anything runs**:

| Role | May |
|---|---|
| `read` | Every query but the bank inbox: reports, balances, the journal, `verify` |
| `write` | Also every mutation: transactions, opening and closing accounts; and the bank inbox (`bankInbox`, 008) |
| `admin` | Also manage people: `grantAccess`, `revokeAccess`, `renameUser`, `accessList`; and banks (*Bank connections (Plaid)*) |

The rule goes by operation type, so a mutation added later needs `write`
without anyone guarding it; the few queries that need more are listed in
one place (`WRITE_QUERY_FIELDS`, `ADMIN_FIELDS`). A request mixing several
operations, aliases or fragments is held to the strictest thing in it. A
missing or unknown key gets **HTTP 401**; a known key whose role is too low
gets HTTP 200 with a GraphQL error coded **`FORBIDDEN`**, and nothing runs.

**A local node needs no setup.** With a loopback `bindAddress` and no
`auth.apiKey` (and no `GL_NODE_API_KEY`), the first boot generates a random
32-byte key and writes it, hex-encoded, to `auth.apiKeyPath` (default
`./data/api.key`): a regular file, mode 0600, owned by the account the node runs
as. Later boots read the same key back; the node never logs it. The file is
held to the node's secret-key rules — a symlink at the path, a file another
account owns or can read, or one with more than one link is refused at boot
rather than used — and an empty file (a crash mid-write) is replaced by a new
key. To rotate the key, stop the node, delete the file and start it. Read it
into your client's environment:

```bash
export GL_NODE_API_KEY="$(cat data/api.key)"
```

Before this release a loopback node served its mutations to anything that could
reach the port, with no key: another program or another account on the machine,
or a web page that got past the browser checks (H-01). To keep that, set
`"auth": { "enabled": false }` — allowed only on a loopback node with no proxy in front, and the node
WARNs about it at every boot. Such a node has no people: everything on the
machine is its operator, so it accepts no people's keys and refuses the admin
API (`NO_ACCESS_LIST`) — otherwise any local program could issue keys the
whole mesh honours.

**A public node needs a key you set**, so its clients are given it on purpose:
`auth.apiKey` or, better, the environment. Keep the key in the environment
rather than pasting it into a shell history or a script:

```bash
export GL_NODE_API_KEY="$(openssl rand -hex 32)"   # and restart the node

curl -s -X POST http://127.0.0.1:4000/graphql \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -d '{"query": "{ health { status } }"}'
```

The `/health` endpoint never *requires* authentication. Without a valid `X-Api-Key` it answers with its status and version (or the status alone, with `http.healthShowsVersion: false`); the detail — heads, peers and the start times — goes only to a request carrying a valid key, on every node (011 unit 8c), or to every caller on a node with auth off. It is not unconditional, though: like `/graphql`, it answers `403` to a request whose `Host` is not in `allowedHosts`, and `429` past its own rate limit — see [Health Check](#health-check).

### People and keys

Besides the operator key, each person can have a key of their own, with a role:
**read** (reports, balances, the journal), **write** (also enter transactions
and manage accounts) or **admin** (also manage people). Grants live in the
ledger as access records and replicate like any record, so a key works on every
node of the mesh. People's keys need a signing node (`signing.enabled`; every
mesh signs). `auth.adminNodes` limits which nodes may change who has access.

Manage people from the node's machine, as the node's user (in Docker,
`docker exec <container> gl-node user …`). The commands read the node's config
from `GL_NODE_CONFIG` and use its operator key:

```bash
gl-node user add --name "Ana Ruiz" --role write --expires 2026-12-31
gl-node user list
gl-node user rename u_7f3a9c21d4e8b605 --name "Ana Ruiz-Soto"
gl-node user add --user u_7f3a9c21d4e8b605 --role read   # new role and key; the old key stops working
gl-node user revoke u_7f3a9c21d4e8b605
```

`user add` prints the person's id and key **once**. The node keeps only the
key's SHA-256, so a lost key is replaced with a new `user add --user`. If
`user add` fails without an answer (a timeout), run `user list` before trying
again: the person may already be there, and a second `add --name` makes a
second person. The
person sends the key as `X-Api-Key`. `--expires` is the last day the key works.
A revocation reaches each node as fast as replication does; a node cut off
from the mesh accepts the key until it hears of it.

**Who entered it.** A person's writes (transactions, opening and closing an
account) carry their user id in the record, `entered-by: "u_…"`, signed with
it. The journal shows it as `enteredBy`, with `enteredByName`: their latest
name, kept after their access is revoked. Writes made with the operator key
carry none, exactly as before people had keys, so `enteredBy` is empty for
the operator, for lines typed into the `.bean`, and for history from before.
An entry typed into the `.bean` with an `entered-by` line is refused: the node
would sign someone's name to an entry they did not make. `entered-by` is part
of a record's identity: one person entering the same entry twice through the
same node makes one record (`alreadyExisted`), and two people entering it make
two. With Format v2 (the default) the node is in the id too, so the same entry
retried through *another* node is a second record — retry through the node
that timed out. Another node of the mesh can write any `entered-by` it likes,
as it can write any record: it names who entered a record, it does not prove
it.

**When it was entered** (0.11.0). Every entry made through the API, or booked
from the bank inbox, carries its time in UTC, by the clock of the server it was
entered on:
`entered-at: "2026-12-15T20:41:40Z"`, signed with it, the same on every server.
`Transaction.enteredAt` shows it.

- **On an edited entry it is the edit's time,** as `enteredBy` is who made the
  edit. The first version's are in `entryHistory`. On a reversal it is when the
  change was made.
- **With a time and no `enteredBy`, the operator entered it:** with their key,
  or as a line typed or repaired in the `.bean`.
- **It is null** for what `syncBank` or a webhook imports, for a line typed into
  the `.bean`, and for an entry written before 0.11.0.
- **A retry is still one entry.** The same content by the same person through
  the same node, however much later, answers `alreadyExisted: true` with the
  first txid and the first time. But the node has to have the first: on a server
  just restored from a backup, one sent again before its peers have caught it up
  is a second entry.
- **A client can't send it.** In the `.bean` it is a line like any other: leave
  it when a repair has you remove an entry's `openledger-*` lines, since it is
  part of the txid, and take it out when you copy an entry to make a new one.
- **An `open` and a `close` carry it too** (023, since 0.12.0), as they
  carry `entered-by`: so a change of the chart made after the books were
  closed can be told (*Closing the books*). An account's `metadata` shows it
  beside `entered-by`, the time of the `open` written last; a start-over's kept
  accounts are opened without it. Those opened before 0.12.0 have none.

The same operations are in the API, for an admin key: `grantAccess(name, role,
expires, userId)` (returns `userId` and `key`), `revokeAccess(userId)`,
`renameUser(userId, name)` and the query `accessList`. A refused change comes
back with a code: `INVALID_INPUT` (someone not on the list, a blank name, a
past expiry), `NO_ACCESS_LIST` (signing or auth is off) or `NOT_AN_ADMIN_NODE` (this
node is outside `auth.adminNodes`). Names, roles, expiry dates and key hashes
are part of the books: anyone given the `.bean` sees them, never a key.

### Signing in with an email and a password

Since 0.13.0 (`docs/build-log/013-sign-in`), a person on the access list can
sign in with an email and a password instead of pasting a key. Sign-in gives
a **session**, which is sent as `X-Api-Key` like a key and carries the
person's role as the access list has it at each request. Keys keep working
alongside, for scripts and integrations, and so does the operator key.

**Logins are each server's own.** A company's logins are kept in
`logins.json` in its folder, readable only by the node's user. The file holds
each person's email, the Argon2id hash of their password, the SHA-256 of their
setup code, and their sessions by the SHA-256 of their tokens: never a
password, code or token in the clear. Nothing of it is in the books, a
`.bean` download or the mesh, so a person signs in on the server where their
login was set up. A company's other servers need one set up there too. A
login belongs to one company: someone in three companies on one server has
three logins.

**Setting up a login.** An admin (or the operator key) asks for a setup code:

```graphql
mutation { setUpLogin(userId: "u_7f3a9c21d4e8b605", email: "ana@example.com") {
  userId email setupCode setupCodeLapses } }
```

The code, 32 hex digits, is shown this once and lasts 7 days unused. The
admin passes it on; the node sends no email. The person sets a password with
it, 12 to 256 characters with no control character:

```bash
curl -s -X POST -H 'Content-Type: application/json' \
  -d '{"code": "…", "password": "…"}' https://ledger.example.com/set-password
# {"userId":"u_7f3a9c21d4e8b605"}
```

A code is used once. A new `setUpLogin` for the same person is how a forgotten
password is replaced: it ends their password and every session at once, and
`email` can then be left out to keep theirs. An email is trimmed, lowercased,
and one person's in the company. `removeLogin(userId)` removes a login and its
sessions; `revokeAccess` removes the person's login on the server it runs on,
and their sessions are refused on every server once the revoke reaches it.
`logins` lists the logins of this server: the email, `passwordSet`,
`setupCodeLapses` and how many `sessions` are live, never a hash. A refused
call comes back with `INVALID_INPUT` (someone not on the access list, an email
that is someone else's or isn't one), or `NO_ACCESS_LIST` where the server
keeps none. These fields are admin only.

**Signing in and out.**

```bash
curl -s -X POST -H 'Content-Type: application/json' \
  -d '{"email": "ana@example.com", "password": "…", "keepSignedIn": false}' \
  https://ledger.example.com/sign-in
# signed in at 09:00 UTC, unticked: it ends an hour on at the latest
# {"session":"session_…","userId":"u_7f3a9c21d4e8b605","keepSignedIn":false,"endsBy":"2027-01-04T10:00:00Z"}
curl -s -X POST -H "X-Api-Key: $SESSION" -H 'Content-Type: application/json' \
  https://ledger.example.com/sign-out
# {"signedOut":true}
```

A company other than `default` is `/ledgers/<name>/sign-in`, and the same for
`set-password` and `sign-out`. A session ends:

- **without "keep me signed in"**, an hour after its last request or 12
  hours after it began, whichever comes first;
- **with it**, never by itself;
- **in either case**, at the company's cap, at sign-out, when the person's
  password or setup code is made anew, when their login is removed, and
  when they are revoked or their key's expiry day passes.

`endsBy` is when it ends at the latest as of now (none: no limit). A person
has at most 20 sessions; a 21st ends the oldest. Sessions are kept in the
file, so a restart or an upgrade signs no one out. A session's last use is
written at most every 5 minutes, so after a restart one without "keep me
signed in" may end up to 5 minutes early.

**The cap.** `setSessionLimit(hours)` caps every session of the company on
this server at 1 to 87,600 hours from when it began, those begun before
included; `setSessionLimit` with no hours takes the cap off, and
`sessionLimit` reads it. Admin only.

**Refusals tell nothing.** A wrong password, an email no one has, a login with
no password yet, a person off the access list, a body that can't be read, and
a company the server doesn't serve all answer the same 401 `SIGN_IN_REFUSED`,
each once a password has been checked, so the time tells none apart either.
A setup code used, replaced, lapsed or never made, and a company not served,
answer the same 401 `SETUP_CODE_REFUSED`. A password outside the rule answers
400 `INVALID_INPUT`, but only with a good code, which then still works.
`/sign-out` answers `{"signedOut": true}` whatever was sent, a session or
not. A logins file the server can't read answers as no logins would, the
cause in the log; one it can't write answers 500 `INTERNAL`. Each call is a POST with
`Content-Type: application/json`, as `/graphql` is (the request guard, H-01),
so a web page can't send one without the browser's CORS check.

**Not yet limited: guessing.** Signing in is charged to the per-address
budget every request without a key shares (`http.rateLimit.perAddress`), and
a server hashes at most 4 passwords at once. Nothing else limits wrong
passwords for one email yet: that is to be decided before real users (013's
intent). A server older than 0.13.0 has no `/sign-in` and answers it as any
path it doesn't have, 401 `UNAUTHORIZED` (not `SIGN_IN_REFUSED`), so a client
can tell it and fall back to asking for a key.

### Who am I, and the company's label

Any key may ask **`me`**: what a client such as a web UI signs in with.

```bash
curl -s -X POST http://127.0.0.1:4000/ledgers/acme/graphql \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $GL_NODE_API_KEY" \
  -d '{"query": "{ me { ledger label role userId name expires allowedFields } }"}'
```

- `ledger` is the company's name, the one in the URL; `label` its display
  label, none until one is set.
- `role` is `READ`, `WRITE` or `ADMIN` for a person's key, and **`OPERATOR`**
  for the node's own key (and for anything on a loopback node with auth
  off); `userId`, `name` and `expires` are the person's, none for the
  operator key. `expires` is the last day the key works, in UTC: the node
  compares it with today's UTC date, so a key stops at the next 00:00 UTC.
- `allowedFields` lists, sorted, every query and mutation of this endpoint
  the key may run **on this node**: the ones its role allows, by the rule the
  role check enforces, less the ones this node's settings refuse — the people
  fields without an access list (`NO_ACCESS_LIST`) and their changes on a
  node outside `auth.adminNodes` (`NOT_AN_ADMIN_NODE`), the fields that
  make or use a bank connection on every node but the one holding the
  company's (`PLAID_NOT_ENABLED`; since 0.11.0 not `connectedBanks` nor
  the bank inbox's own fields, which such a node answers with nothing),
  Plaid's sandbox helpers off the sandbox
  (`PLAID_SANDBOX_ONLY`), and `updateBankWebhooks` and `fireSandboxWebhook`
  without a `plaid.webhookUrl` (`PLAID_NO_WEBHOOK_URL`). A UI can hide whatever is not listed; a field
  listed can still fail on its arguments or on Plaid itself. No name is both
  a query and a mutation, so a bare name says which it is.

- `bankFeed` (since 0.11.0) says whether this node holds the company's
  bank connections: Plaid is on for the company here. Where it is false,
  `connectedBanks`, `bankInbox` and `ignoredBankTransactions` answer with
  nothing, booking, ignoring and restoring answer each transaction as one
  the inbox doesn't hold (`NOT_IN_INBOX`, `NOT_IGNORED`), and connecting,
  mapping, syncing and fetching are refused (`PLAID_NOT_ENABLED`). So a
  banking screen can be shown on a server that only takes files.

The role check covers a whole request before anything runs, so a request
that pairs `me` with a field the key may not run is refused whole: send `me`
alone at sign-in, and with other fields only those it listed.

**The label** — "Acme Plumbing LLC" for `acme` — is a record in the books,
`YYYY-MM-DD event "openledger-label" "Acme Plumbing LLC"`, signed and
replicated like every record, so every server of the company shows the same
one: the latest in the order the access list folds in (lamport, then content
id). An admin or the operator key sets it with **`setLabel(label)`**, which
returns it; spaces at either end are dropped, and a label must then be 1 to
100 characters with no control or invisible character (a person's name's
rule), or it is refused with `INVALID_INPUT`. It can also be given when the
company is created: `addLedger(…, label)`, `gl-node ledger add NAME --label
"…"` (*Adding and removing ledgers while the node runs*), and on a server set
up by the installer `openledger company add NAME --label "…"`. Each change is
a new record, so the books keep every label the company had.

### Bank connections (Plaid)

A company can connect its bank accounts through [Plaid](https://plaid.com).
**One node per company** holds the connections: set `plaid.enabled` in that
ledger's config (its `ledger.json`, or the config file for `default`) on that
node only. Every other node refuses to connect, map, sync or fetch with
`PLAID_NOT_ENABLED`, so no bank is held twice; it lists no banks and its
bank inbox is empty (`me { bankFeed }` is false there). Empty there says
nothing of the company's inbox, which is on the node that holds the
connections: a transaction answered `NOT_IN_INBOX` by another node may be
waiting on that one. A client reads `bankFeed` before it shows a bank
screen as the company's. An invitation never carries the setting.

The node needs three values in its environment, never in a config file:

| Variable | What |
|---|---|
| `GL_NODE_PLAID_CLIENT_ID` | The Plaid account's client id |
| `GL_NODE_PLAID_SECRET` | Its secret for `plaid.environment` (sandbox and production secrets differ) |
| `GL_NODE_SECRETS_KEY` | 64 hex characters (`openssl rand -hex 32`): the key the access tokens are encrypted under |

A ledger with `plaid.enabled` on a node without all three is not served. A
malformed key, or only one of the two Plaid values, stops the node at boot; an
empty variable counts as unset.

**One Plaid account per node.** The two Plaid values are one Plaid account's,
and the node's ledgers share it. Its Plaid ledgers must all use the same
`plaid.environment`: `addLedger` and `restartLedger` refuse one set to the
other (`LEDGER_CONFLICT`), naming the ledger it clashes with — one whose
folder is there but not served counts too — and at boot, where the config
file's ledger comes first and then the folders by name, a later one is not
served. Plaid's webhook keys and the limits on asking for them are the
node's, not each ledger's (*Webhooks*), and kept apart for each environment.
Put an account's credentials only on nodes its holder runs: the hosted
service's on its own servers, your own account on yours (OPERATIONS, *Bank
connections (Plaid)*, which also says how to move a node to production).

**The flow.** Plaid Link runs in the client app (Plaid's web or mobile SDK),
not in the node:

1. `createPlaidLinkToken { linkToken expiration }` — the app opens Link with it.
2. Link returns a *public token*; the app sends it:
   `connectBank(publicToken: "…") { itemId institutionName accounts { accountId name mask type subtype } }`.
   The node exchanges it with Plaid for the bank's **access token** and keeps
   that; the answer describes the bank, never the token. A connect runs to the
   end even if the request is cut short, so a request cut short never drops a
   token Plaid has issued (the bank then shows in `connectedBanks`). A token
   that cannot be stored is removed at Plaid again; should that fail too, the
   node's log says so, naming the item to remove in the Plaid Dashboard.
3. `connectedBanks { itemId institutionName connectedOn accounts { name mask } }`
   lists them (a read key is enough); `connectedOn` is null for a bank whose
   description could not be stored.
4. `disconnectBank(itemId: "…")` removes the bank **at Plaid first**, then
   deletes its token here; `false` when there is no such bank. If Plaid
   refuses, nothing is deleted and the call can be repeated; only a bank Plaid
   does not find (`ITEM_NOT_FOUND`) counts as already removed. A token from
   another Plaid environment than `plaid.environment` is refused untouched
   (`PLAID_ENVIRONMENT`): set the environment it was connected in.

**Banks that log in on their own site (OAuth).** Many large US banks send
the person to the bank's own login page instead of logging in inside Link,
then back to the client app. Set `plaid.redirectUri` to the page of the
client app Link comes back to — `https://…`, without a query string, fragment
or `@` (in the sandbox, `http://localhost…` too, for an app run locally) —
and list the same address in the Plaid Dashboard under *Allowed redirect
URIs*; an address not listed there makes every link token fail. Every link
token then carries it, including the token for logging in again. Coming back
from the bank is a fresh page load, so the client app keeps the link token
before it opens Link (`sessionStorage`, say), and the page it comes back to
opens Link again with that token and `receivedRedirectUri:
window.location.href` (Plaid's web SDK). In the sandbox, *First Platypus Bank*
does not use OAuth, so local tests work without it; *Platypus OAuth Bank*
does, to test this path. In production some OAuth banks also want the
company's details registered in the Plaid Dashboard first (Plaid's OAuth
guide says which).

**Logging in again.** When a bank's login expires or it asks for a new
multi-factor step, Plaid answers a sync with `plaidCode: "ITEM_LOGIN_REQUIRED"`.
Open Link with `createPlaidLinkToken(itemId: "…") { linkToken expiration }`:
the person logs in again on the **same** connection (Plaid's update mode), and
its ids and history carry on. Pass the public token Link's `onSuccess` hands
back to `connectBank` as for a new bank: it is answered as stored, its token,
mappings and sync cursor kept, and its `lastNotice` cleared — Plaid sends no
webhook for a connection renewed this way. Then sync as before. Disconnecting
and connecting again instead makes a new connection, whose history would be
imported a second time (*Importing transactions*). A bank this ledger does not
hold is refused (`NO_SUCH_BANK`); its token must be of `plaid.environment`.

**How each bank is doing.** `connectedBanks { lastSyncedAt lastErrorCode
lastNotice lastNoticeAt }` gives when a sync of the bank last finished, the
Plaid code of the last sync Plaid refused — `ITEM_LOGIN_REQUIRED` means log in
again — cleared by the next sync that finishes, and Plaid's last consent
notice from a webhook (`PENDING_EXPIRATION` and the like, *Webhooks*), which a
sync leaves and a repaired login clears.

**Accounts.** `refreshBankAccounts(itemId)` reads the bank's accounts from
Plaid again: one opened since the bank was connected appears, unmapped, and
the accounts already known keep their mappings (one Plaid no longer lists is
kept). `unmapBankAccount(itemId, accountId)` stops an account's import; it is
refused while the bank syncs (`SYNC_IN_PROGRESS`).

**The bank's own balance** (011 unit 3b, the UI's *Bank: $x* beside
*Posted: $y*). `connectedBanks { accounts { currentBalance { number
currency } availableBalance { number currency } balanceReadAt
balanceUpdatedAt } }` gives each account's balance as Plaid last gave it:
in Plaid's answer at `connectBank` and `refreshBankAccounts`, and on each
sync or fetch page that lists the account (Plaid lists only the accounts
with transactions on that page, and says its figures may be cached), so an
account with nothing new keeps the figure it was last given;
`refreshBankAccounts` reads every account's again. The node makes no other
call to Plaid for it;
`balanceReadAt` says when the node read it, `balanceUpdatedAt` when the
bank updated it (when Plaid says; few banks do). `currentBalance` is in the
ledger's sign: a card's or a loan's (what is owed) negative, as its
liability account shows it (one paid off reads `0`), so it compares with
the posted balance as it is. `availableBalance` is what can be spent or drawn, as Plaid gives it (a
card's unused credit, positive), and often null. A balance Plaid sends that
does not read is skipped, and the last one kept.

**The bank-feed inbox** (build-log 008). Instead of writing entries,
`fetchBankTransactions(itemId)` (admin) puts a bank's new posted transactions
in the company's **inbox**, writing nothing to the books, and answers with
what it did: `added`, `updated` and `dropped` (Plaid changed or removed a
transaction still waiting), `alreadyBooked`, `alreadyInInbox`, the skipped
counts, `needsReview` and `stoppedBy`, as `syncBank` does. Only mapped
accounts' transactions from their `importFrom` on are fetched; pending ones
wait until the bank posts them. `bankInbox(itemId, first, offset) { total
transactions { transactionId institutionName accountName accountMask
ledgerAccount date amount { number currency } payee description category } }`
lists what waits, oldest first: the amount as the bank account's posting will
carry it (money out negative), Plaid's merchant as `payee`, the bank's text as
`description`, Plaid's `category` as a hint. It needs a **write** key — the
bookkeeper's — and a read key is refused. For one bank account (011 unit
2d, the UI's account cards), `bankInbox(accountId: "…")` narrows the page
and `total` to it (with `itemId` too, both hold), and `waitingByAccount {
itemId accountId waiting }` says how many wait in each account — of
`itemId`'s bank when given, of every bank otherwise, whatever `accountId` —
so one call answers the cards and the table; an account with none waiting
is not listed. By ledger account (017 unit 4, since 0.11.0):
`bankInbox(ledgerAccount: "Assets:Bank:Checking")` and
`ignoredBankTransactions(ledgerAccount:)` give the rows of the bank
accounts mapped to it now, and each `waitingByAccount` count says its
`ledgerAccount` (null: not mapped), whatever was asked for. A row's
`itemId` and `accountId`, a count's, and an ignored row's `itemId` are
nullable since 0.11.0: a feed's row always has them; a statement's row
(*Bank statements*, below) has none.
`fetchBankTransactions` and
`syncBank` share the bank's place at Plaid and run one at a time
(`SYNC_IN_PROGRESS`): each transaction goes to whichever runs first, never
both, and `syncBank` leaves what the inbox holds to the bookkeeper (its
`inInbox`). With `plaid.webhookUrl` set, Plaid's "new transactions" webhook
runs the fetch on its own (*Webhooks*; `plaid.webhookImport: "entries"` makes
it import into the books instead). The inbox is kept in `bank-inbox.json` in
the company's folder on the bank node only, owner-only, and backed up with it;
it never replicates.
A full inbox (20,000 waiting) stops a fetch before the page that would pass
it, whose place at Plaid is not stored: refused with `BANK_INBOX_FULL`, or —
once an earlier page was stored — answered with what it did and `stoppedBy`
saying the inbox is full. `syncBank` also takes Plaid's changes to what waits
(a corrected amount, a removal), and `disconnectBank` drops the bank's
waiting transactions.

**Booking from the inbox.** A bookkeeper (a write key) decides how each
transaction is booked:

```graphql
mutation {
  classifyBankTransactions(items: [
    { transactionId: "t1", account: "Expenses:Office", narration: "Printer paper" }
    { transactionId: "t2", account: "Income:Sales" }
  ]) { transactionId ok txid code message }
}
```

Each becomes one entry, as if entered by that person: the bank account's
ledger account (its mapping now) with the amount, `account` balancing it,
flag `*`, link `^plaid-<transaction id>`, Plaid's payee and the bank's
description unless `payee` or `narration` is given (an empty one leaves it
out). The transaction then leaves the inbox. `ignoreBankTransactions(items:
[{ transactionId, reason }])` dismisses one instead — a transfer already
entered by hand, a duplicate: it leaves the inbox, nothing is written, it is
not fetched again, and the inbox keeps who ignored it, when and why. Up to
200 a call; each is done or refused on its own, with a `code`:
`NOT_IN_INBOX`, `ALREADY_BOOKED` (the books hold it: classifying it again,
or an entry carrying its link — it then leaves the inbox),
`BANK_TRANSACTION_IGNORED`, `ALREADY_IGNORED`, `ACCOUNT_NOT_MAPPED` (its bank
account is no longer mapped), `INVALID_INPUT` (the bank's own account; a
reason over 500 characters or with a control character), `LEDGER_BUSY` (the
ledger is stopping), or the ledger's refusal of the entry
(`ACCOUNT_NOT_OPEN`, …), which leaves it waiting. A list of more than 200 is
refused whole (`INVALID_INPUT`). A call holds the inbox while it runs, so
bookkeepers' calls, fetches and syncs take turns; a call cut short (the
request timeout) may have booked some of its list, which the next call finds
in the books.

**Splitting a transaction** (011, the UI's *Split*). In place of `account`,
give `lines`: each line's account, its amount in the bank's sign (money out
negative, as the inbox shows it), and its own `metadata` (the `ui-` keys an
entry line takes, such as a memo):

```graphql
mutation {
  classifyBankTransactions(items: [
    { transactionId: "t1", lines: [
      { account: "Expenses:Supplies", amount: "-80" }
      { account: "Expenses:Meals", amount: "-40", metadata: [{ key: "ui-memo", value: "team lunch" }] }
    ] }
  ]) { transactionId ok txid code message notOpen { account openedOn } }
}
```

The entry is the bank's posting, then one posting a line in the order given,
each with the line's amount negated and its metadata. The lines must add up
exactly to the bank amount; one may have the other sign (a refund inside a
purchase), and one account may be on two lines. Refused with
`INVALID_INPUT`, writing nothing: both `account` and `lines`, or neither;
no lines or more than 100; a line of zero; a line on the bank's own account;
a line's key the entry-line rule refuses; lines that don't add up (the
message gives both sums and the difference).

**Accounts not open yet.** When the ledger refuses a booking because an
account isn't open yet on the transaction's date (never opened, or first
opened after it), the refusal is `ACCOUNT_NOT_OPEN`, and the node checks the
bank side's account and every account the booking names (`account`, or each
line's): `notOpen` lists each one not open, the bank side's first, with its first `open`
(`openedOn`, null for an account never opened), so a client can open them
all earlier (`openAccountEarlier`) in one go. The ledger's other checks come
first and keep their codes: a malformed account name is
`INVALID_ACCOUNT_NAME`, a control character in the payee `INVALID_INPUT`. An
account closed by then is left to the ledger, as before: `ACCOUNT_CLOSED`,
unless the ledger already holds a posting after that `close` (decision 54),
and then it books.

What was ignored can be listed and put back (011, the UI's Excluded tab):

```graphql
{ ignoredBankTransactions(itemId: "…", first: 50) { total transactions { transactionId ignoredAt ignoredBy reason transaction { date amount { number currency } payee description } } } }
mutation { restoreBankTransactions(transactionIds: ["…"]) { transactionId ok code message } }
```

The list is the latest ignored first, of one bank or of all, with who
ignored each, when and why, and the transaction as it waited — kept up to
date with Plaid: a charge Plaid changes while ignored is changed here too,
and one Plaid removes leaves the list. `restoreBankTransactions` puts each
back in the inbox, to be booked or ignored again, or refuses it:
`NOT_IGNORED`, `BANK_INBOX_FULL`, `BANK_NOT_CONNECTED` for one of a bank since
disconnected (its accounts and mappings are gone, so it could never be
booked), or `NO_DETAILS` for one ignored by a node before this version,
which kept nothing to put back (its `transaction` is null; it stays
ignored). Both need a write key, as the inbox does. The list takes
`accountId` too, as `bankInbox` does; an ignore an older node wrote kept no
account, so it is listed by its bank or with every bank, never under an
account. The log line reads `bank transactions restored restored=…
not_restored=…`.

What the feed booked to one account (011 unit 5b, the UI's Posted tab) is
its entries carrying a `^plaid-` link, newest first with their count; any
key:

```graphql
{ journalPage(account: "Assets:Bank:Checking", linkPrefix: "plaid-", newestFirst: true, limit: 100) { total entries { txid date flag payee narration links postings { account amount { number currency } } } } }
```

#### Bank statements

A bank that isn't connected, or a server with no Plaid at all, is kept up
from its statements (017 unit 5a, since 0.11.0). The web app reads the
file (a bank's CSV or OFX) and sends its rows for a ledger account; they
wait in the same inbox, beside a bank feed's, and nothing is written to
the books until a person books them. A write key:

```graphql
mutation($rows: [StatementRow!]!) {
  uploadBankStatement(ledgerAccount: "Assets:Bank:Checking", name: "march.csv", rows: $rows) {
    id sent added skipped waiting } }
{ statementUploads(ledgerAccount: "Assets:Bank:Checking") {
    id name byName at sent added skipped waiting } }
mutation { removeStatementUpload(id: "…") }
```

- **A row** is `{ date, amount, currency, description, payee, bankId }`,
  the amount as the bank account's line will carry it (money out
  negative). At most 5,000 a call; a longer statement goes on in further
  calls with `uploadId`, the `id` the first answered. Give each call its
  `part`, a number of your own: a call sent again under a number the
  upload has had takes nothing, so a retry after a lost answer is safe
  (without one, a call sent twice is twice as many rows). The account must be
  open now (`ACCOUNT_NOT_OPEN`). A row that can't be taken (a currency
  that is none, a text over 500 characters) refuses the call,
  `INVALID_INPUT`, saying which row.
- **A row the account's statements already have is skipped,** whatever
  became of it since (waiting, booked, ignored), and counted in `skipped`:
  one with a `bankId` (an OFX `FITID`) that an upload of the account had
  under the same date, amount and currency (since 0.12.0, 021);
  or, with no `bankId`, one with the same date, amount, currency,
  description and payee as a row of an earlier upload, copy for copy. Two
  rows alike in one statement are two payments: both are taken into an
  account that had none, one into an account that had one. So statements
  that overlap can be sent as they come, in as many calls as they take.
- **A `bankId` names a row only where the date and the amount agree**
  (021, since 0.12.0). Some banks' ids are the day and the row's place in
  that day, so a later download that lists a day with one payment more
  gives an earlier payment's id to another payment. A row whose `bankId`
  the account has under another date, amount or currency is therefore
  taken as a new row, and waits with `possibleDuplicate` naming the row
  it met; 0.11.0 skipped it, and the payment was lost without a word. The
  same download sent again still adds nothing: each id finds the row that
  says the same. A row uploaded before 0.12.0 has what it said kept by
  the account's first upload after the upgrade, if it still waits or is
  ignored then. One booked before that upload is still known by its id
  alone: a later row of its id is taken for it, unless another row of the
  id says the same. The same holds after going back to 0.11.0 without
  the backup, which drops what the rows said, for the rows booked by
  then.
- **The same days as two kinds of file** (a CSV and an OFX) are two sets
  of rows: the bank words each payment differently in each, and only one
  has ids. Each row is then marked as a possible duplicate of its like in
  the other upload (`possibleDuplicate`, below).
- **In the inbox** a statement's row has `source: FILE`, its `uploadId` and
  its `ledgerAccount`, and no `itemId`, `accountId` or bank's name;
  `bankInbox(ledgerAccount:)` gives an account's rows, and
  `waitingByAccount` has a count for each such account, with no ids and
  always its `ledgerAccount`. `itemId` or `accountId` given leaves
  statements' rows out. `ignoreBankTransactions` and
  `restoreBankTransactions` take their `transactionId` as a feed's.
- **`statementUploads`** lists the uploads, the latest first, each with who
  sent it and how many of its rows still wait: those it brought, and those
  it shares with another upload. A ledger account with an upload is a
  manual bank account.
- **`removeStatementUpload`** takes an upload back out: the rows that are
  its alone and still wait leave the inbox (the answer is how many), and
  the statement can be sent again. A row another upload has too stays, as
  that upload's. A row booked or ignored since stays as it is, and still
  counts against a later upload. The upload is listed no more, and can't
  be gone on with.
- **Booking** (017 unit 5b): `classifyBankTransactions` takes a statement's
  row as a bank feed's, to one account or split. The entry has the row's
  ledger account as its first line, the bank's, with the row's amount, and
  the link `bankfile-<transactionId>`. The row then leaves the inbox, and
  isn't booked twice (`ALREADY_BOOKED`).
- **The entry is the bank's,** as a bank feed's is, by that link: it is
  among `journalPage(fromBank: true)`, its first line is the `bankLine`,
  an edit keeps its date, link and bank line (`BANK_LINE_CHANGED`), and it
  isn't voided (`NOT_VOIDABLE`). It needs no bank connected.
- **Deleted, its row goes back to the inbox,** to be booked again, which
  continues the entry; with `excludeFromInbox` it goes among the ignored.
  `bankOutcome` says which: `IN_INBOX` or `EXCLUDED` on the server that
  has the row, `WAITING_FOR_BANK_SERVER` on another, where nothing is put
  back. The entry restored, its row leaves the inbox again. A row that
  goes back after its upload was taken out has no `uploadId`.
- **`source`** on `bankInbox` and `ignoredBankTransactions` gives one
  kind's rows alone, `FILE` or `FEED`: with `ledgerAccount`, the page and
  `total` of an account's statements. `waitingByAccount` counts both
  kinds whatever `source` says.
- **`possibleDuplicate`** (017 unit 5c) marks a waiting row, a bank feed's
  or a statement's, that looks like something the company already has:
  the same ledger account, date and amount. `txid` is an entry in the
  books (entered by hand, brought by an import, or booked from the other
  kind of row), `transactionId` another row waiting, of the other kind.
  Since 0.12.0 (021) a statement's row is also marked with a statement's
  row of another upload of its account, alike in date, amount and
  currency, each naming the other (`transactionId`), and with the entry
  booked from, or matched to, such a row (`txid`); rows with an upload in
  common are never marked as alike. A row names the first row alike, so
  of three uploads alike the third may name the first while the first
  names the second. A line a row was matched to is compared by the
  bank's own date for the row, not its entry's, whatever the entry's
  date. And a row taken as new because its `bankId` met a row that says
  another date or amount names that row while it waits, or the entry
  booked from it (not a voided one), where nothing at all is alike: the
  two would be two payments. It is the first row the account
  had under that id, which may be of its own upload; ignored or taken
  back out, it is named no more. A row of zero is never marked. Nothing a day apart is marked: a recurring charge would be
  marked against its neighbour. A payment that repeats on one day in two
  uploads that share no row is marked though it is another payment.
  Null: nothing. Nothing is done to the row: a person looks, and books or
  ignores it. Not marked: a bank feed's row alike the bank's line of an
  entry booked from the feed, or alike another of the feed's rows; and a
  statement's row alike one of an upload it is of too, waiting or booked;
  which are as many payments on that account (the bank feed gives each transaction
  once, and a statement's sure duplicates were skipped when it was
  uploaded). A transfer is marked: booked from one account's row to the
  other account, it is the payment that account's own row is. So is a row
  alike an entry booked from a statement's row this server's statements
  don't have (017 unit 6). Each server knows only the statements uploaded
  to it, so the same statement uploaded on two servers waits on both, and
  once a row is booked on one, the other's row names that entry; and a
  server that lost its statements' file is shown what it booked before.
  Worked out
  when `bankInbox` is read, in one pass over the books for the page asked
  for, with the entries a row was matched to gone through beside (and
  one more pass when a row of the page met a row since booked), and only
  when asked. So a company that imports
  its history and then connects its bank, or starts over keeping its
  banks, is shown the payments it has, not given them twice.
- **On the server it was sent to:** the rows are kept beside the books
  (`statement-inbox.json`), as the bank inbox is, and the company's other
  servers don't have them.

Across every account, and on a server without the company's bank
connections too, `journalPage(fromBank: true, newestFirst: true)` gives
the entries from the bank in one ordered page (017 unit 4, since 0.11.0);
`journal` takes it as well.

This lists both what `classifyBankTransactions` booked (flag `*`) and what
`syncBank` imported to the suspense account (flag `!`), and any entry typed
with a `^plaid-` link (one naming a Plaid transaction id the feed takes
for booked).

Each call that runs to its end writes one line to the node's log, with
counts only: `bank transactions booked from the inbox booked=…
not_booked=…`, or `bank transactions ignored ignored=… not_ignored=…` —
never an amount, a payee or a reason; the request line beside it says who.
`not_booked` counts every one not written by this call, `ALREADY_BOOKED`
included, though that one leaves the inbox; a call cut short writes no
line, the request line only. Mapping and
unmapping a bank account write `bank account mapped item_id=… account_id=…
ledger_account=… import_from=…` and `bank account unmapped item_id=…
account_id=…`.

All the Plaid mutations — `createPlaidLinkToken`, `connectBank`,
`disconnectBank`, `mapBankAccount`, `unmapBankAccount`, `refreshBankAccounts`,
`syncBank`, `fetchBankTransactions`, `updateBankWebhooks` and the sandbox
helpers below — need an **admin** key. Refusals carry a code: `PLAID_NOT_ENABLED`,
`BANK_ALREADY_CONNECTED` (Link connected a bank this ledger holds already, the
same institution and accounts: the new connection is removed at Plaid),
`NO_SUCH_BANK`, `ACCOUNT_NOT_OPEN`, `SYNC_IN_PROGRESS` (one sync of a bank at
a time), `PLAID_ERROR` (Plaid refused;
Plaid's own code is in `extensions.plaidCode`, its message is never passed
on), `PLAID_UNREACHABLE`, `PLAID_UNEXPECTED` (an answer this node will not
store), `PLAID_ENVIRONMENT`, `SECRET_STORE` and `BANK_INBOX` (the details are in
the node's log), `BANK_INBOX_FULL` or `LEDGER_BUSY` (the ledger is stopping,
restarting or being removed). A stop or restart waits for a bank operation
under way — a connect or disconnect up to about 90 s when Plaid is slow; a
sync is bounded by
`http.requestTimeoutSeconds`, which ends one too long for it; the next sync
goes on from its last page.
Multi-factor sign-in before Link is the client app's job.

**Where the tokens are.** In `secrets.json` in the ledger's folder, owner-only
(the node key's checks: no symlink, one link, mode 0600), each value
AES-256-GCM-encrypted under `GL_NODE_SECRETS_KEY`. They are never in a record,
the `.bean`, a response or a log line, and never replicate. Plaid's raw answers
are not kept; only what `connectedBanks` shows is stored, encrypted beside the
token. A wrong key is refused when the ledger starts, naming the variable. A
ledger holding connections cannot be removed (`BANKS_CONNECTED`) until they are
disconnected, so removing it strands no bank at Plaid: the removal first waits
for any connect or disconnect under way. That holds with `plaid.enabled` since
turned off, too: turn it back on to disconnect.

**A lost key or another Plaid account.** Tokens sealed under a lost
`GL_NODE_SECRETS_KEY` cannot be opened, and a ledger whose store does not open
is not served; tokens of another Plaid account (`GL_NODE_PLAID_CLIENT_ID`
changed) answer `INVALID_ACCESS_TOKEN`, which `disconnectBank` does not take
for removed. Either way: remove the banks in the Plaid Dashboard (they stay
live, and billed, until then), stop the ledger, move `secrets.json` out of its
folder, start it again, and connect the banks anew through Link.

#### Matching a bank row to an entry

A payment is often in the books before the bank shows it: a cheque written
days ago, a card payment entered from its receipt, a history brought by an
import. Booking its row would enter it twice, and ignoring it leaves the
books with no word that the bank has it. Since 0.12.0 (build-log 018) the
row is **matched** to the entry:

```graphql
mutation {
  matchBankTransactions(items: [{ transactionId: "…", txid: "…" }]) {
    transactionId ok txid code message
  }
}
```

- **What may be matched:** a row waiting in `bankInbox`, a bank feed's or
  a statement's, to an entry with a line on the row's ledger account, of
  the row's amount and currency, that is no bank row's yet
  (`NO_MATCHING_LINE` otherwise). The entry's date may be any: a cheque is
  entered days before it clears. The amounts must be equal: where the bank
  took a fee, edit the entry first. One row, one entry.
- **What it writes:** an edit of the entry (`entryHistory` says `MATCHED`).
  The new version, `txid`, has the row's link (`plaid-<id>` or
  `bankfile-<id>`), and the matched line has keys only the node writes:
  `bank-row`, the link; `bank-date`, the bank's own date; `bank-description`
  and `bank-payee`, where the bank gave them. The entry's date, amounts and
  words are as they were, and no balance moves. `Posting.bankLine` is true
  on the line, and `Posting.metadata` shows the keys.
- **The row leaves the inbox,** and the entry is among those from the bank
  (`fromBank`). Booking the row then answers `ALREADY_BOOKED`. A match sent
  again answers the entry as it is.
- **The entry follows a bank entry's rules** (*Entries from the bank feed*):
  the matched line keeps its account and amount (`BANK_LINE_CHANGED`), and
  the entry isn't voided (`NOT_VOIDABLE`). Its date is its own, the bank's
  being in `bank-date`, and may be edited, as may its other lines, payee
  and narration.
- **A transfer takes a row from each account.** An entry between two bank
  accounts is matched to the row each account's bank shows, a bank feed's
  or a statement's, each on its own line: so too an entry booked from one
  account's row, to the other's. A line holds one row. One call may name
  the entry twice, by the same txid: the second row is matched to the
  entry as the first left it.
- **Deleted, each row goes back to the inbox as the bank sent it,** from
  what the line's keys say, on the server that has the inbox.
  `bankOutcomes` says where each went, `[{ transactionId outcome }]`, and
  `bankOutcome` the one of them that leaves most to do
  (`WAITING_FOR_BANK_SERVER`, then `IN_INBOX`, `EXCLUDED`,
  `REMOVED_BY_BANK`); `excludeFromInbox` is for every row of the entry.
  Restored, each leaves again.
- **Each is matched or refused on its own,** up to 200 a call:
  `NOT_IN_INBOX`, `BANK_TRANSACTION_IGNORED`, `ALREADY_BOOKED`,
  `ACCOUNT_NOT_MAPPED`, `NO_MATCHING_LINE`, or
  what the entry answers: `NO_SUCH_TRANSACTION`, `NOT_CURRENT` (it was
  changed since, or deleted), `VOIDED`, `NOT_EDITABLE` (the txid of a
  reversal). A write key, on the server that has the row.
- **Only the node writes the keys:** a client's entry with one is refused,
  as is one typed on a line in the `.bean`, and an import leaves them off
  with the link. Books that used one of the four names for a key of their
  own before 0.12.0 keep it through an edit, and lose it where the node
  writes the entry again (a void, a restore, an undo, a match).
- **Every server of the company on 0.12.0 first:** 0.11.0 takes a matched
  entry for one booked from the bank, and its first line for the bank's.
- **A match is taken off** with `unmatchBankTransactions(items: [{ txid,
  transactionId }])`, on any server of the company, up to 200 a call: the
  entry's new version (`currentTxid`) has neither the link nor the line's
  keys and is otherwise the entry (`entryHistory` says `UNMATCHED`), and
  the row waits in the inbox again as the bank sent it. `bankOutcome` says
  where: `IN_INBOX` on the server that has the row, where it goes back at
  once, or as soon as the inbox has room;
  `WAITING_FOR_BANK_SERVER` from another, whose row goes back before that
  server's inbox is next used; `REMOVED_BY_BANK` when the bank withdrew
  the row since. Only a match comes off (`NOT_MATCHED`): an entry booked
  from a row is deleted to send the row back. A bank feed's row whose
  account no bank of the server maps now answers `BANK_NOT_CONNECTED`.
- **A row is never lost to a match.** Where two servers changed one entry
  before they synced and the match lost to the other's edit, the entry in
  the books has no row, and the server with the inbox puts the row back.
- **Booked from the inbox after that, the row is a new entry.** A row that
  was matched to an entry, and is back in the inbox because the entry was
  deleted or the match taken off, doesn't continue that entry when it is
  booked, as a row booked again continues the entry booked from it: the
  entry a person typed and the bank's row stay two. An entry continued so
  has the row it was booked from, and no row that was matched to it: that
  one waits by itself, to be matched again.
- **A deleted entry restored while another entry has its row** comes back
  without it: with no bank link, as an entry of its own. The books then
  show both, and the one too many is deleted.

**Which entry a row may be** (018 unit 4). The inbox says, for each row
waiting, the entries it could be matched to, and a search finds the others:

```graphql
{
  bankInbox(suggested: true) {
    total
    transactions {
      transactionId date amount { number currency }
      suggestedMatches { txid date payee narration line metadata { key value } postings { account amount { number currency } } }
    }
  }
  bankMatchCandidates(transactionId: "…", from: "2026-01-01", to: "2026-03-31", search: "landlord", first: 50) {
    total
    candidates { txid date payee narration line metadata { key value } }
  }
}
```

- **`suggestedMatches`** on a row of `bankInbox`: up to three entries
  `matchBankTransactions` would take with the row, dated within ten days of
  it, the nearest first and, of two as near, the earlier. Each has a line
  on the row's ledger account, of its amount and currency, that no bank
  row is on yet, and isn't voided. A row at zero, and a bank feed's row
  whose account isn't mapped, is suggested nothing. Worked out when the
  inbox is read, only for a request that selects it, from one read of the
  books: for the page's rows, or with `suggested`, for every row asked
  for.
- **A suggestion is a `MatchCandidate`:** the entry's `txid` (its current
  version, to send with the row), `date`, `payee`, `narration`, its
  `postings`, `line`, which of them the row would be, counted from 0, and
  `metadata`, the entry's own keys as `Transaction.metadata` gives them
  (018 unit 6): a client that keeps an entry's kind and number in `ui-`
  keys names a suggestion by them, a cheque and its number. The entry's
  other fields are `transaction(txid:)`'s.
- **`bankInbox(suggested: true)`** gives only the rows with a suggestion,
  and `total` counts them, whatever the page; `waitingByAccount` counts
  every row all the same.
- **`bankMatchCandidates(transactionId:)`** lists every entry the row
  could be matched to, of any date, the nearest to the row's date first,
  with `total`: dated `from` to `to` (each included) when given, and with
  `search`, those whose payee or narration holds it, whatever the case;
  `first` of them (50 unless said, at most 1000) from `offset`. Refused:
  `NOT_IN_INBOX` (no such row waits on this server), `ACCOUNT_NOT_MAPPED`.
  A write key.
- **`possibleDuplicate` beside a match.** An entry typed by hand on the
  row's date is both: what the row looks like, and what it may be matched
  to. An entry whose line has a row already is only the first, and since
  021 that line is held against other rows by the bank's own date for
  its row (`bank-date`), not by the entry's: a cheque typed on the 9th
  and matched to a row of the 11th is the payment of the 11th, for a
  bank feed's rows and a statement's alike, however far apart the two
  dates are.

**Between servers** (018 unit 5). A match is the company's: every server
has the matched entry among those from the bank and holds it to their
rules, and any of them may edit it or take the match off. The rows are
the inbox's, on the server that has them.

- **An edit of a matched entry sends its bank link back** (`links`), as an
  edit of an entry booked from the bank does, and needn't send the line's
  keys: the node keeps them (`BANK_LINE_CHANGED` otherwise).
- **A match and another server's change of the same entry,** each made
  before the two synced, settle as any two changes do: the later stands
  on every server. A match that lost is in `entryHistory` as `MATCHED`,
  not applied, and its row is back in Pending.
- **One row on two entries** can come of changes on two servers that
  hadn't synced, in two ways. A match loses to another server's edit, its
  row goes back and is booked as a new entry, and the other server then
  deletes its own edit, having never heard of the match: the match stands
  again. Or a deleted entry is restored on a server that hasn't heard its
  row was booked or matched since. Both entries are then among those from
  the bank, with the same link. The node leaves the books as they are:
  delete the entry too many, or take the match off: the other keeps the
  row, and the unmatch answers no `bankOutcome`, since nothing goes back.
  After a delete the row shows in Pending again until it is next
  booked or matched, which answers `ALREADY_BOOKED` and takes it out.
- **A transfer whose two rows are both a bank feed's** shows in
  `bankChange` what the bank did since to one of them: of those it
  changed, the one whose link sorts first. Deleted, each row goes back as
  the bank has it now.

#### Cleared marks

A bookkeeper holding the bank's statement ticks the lines the bank shows
(019, since 0.12.0). A line of an entry, on an asset or a liability
account, is marked cleared, and the mark can be taken off:

```graphql
mutation {
  setCleared(lines: [
    { txid: "…", line: 1, cleared: true }
    { txid: "…", line: 1, cleared: false }
  ]) { txid line ok cleared code message }
}
{ transaction(txid: "…") { postings { account cleared bankLine } } }
```

- **`setCleared`** takes up to 1,000 lines a call, each the entry's current
  `txid` and the line counted from 0, as `postings` lists them. Each is
  answered on its own, a line the call names twice with what it is once
  the call is done. A write key, on any server of the company. The lines
  go in one record, which is held to the megabyte any record may be: a
  call of very many lines on accounts with very long names is refused
  whole, and is sent again in parts.
- **A mark is not an edit.** The entry keeps its `txid`, its version and
  its history. The lines that change are written as one record of their
  own, an `event "openledger-cleared"`, signed and sent to every server as
  an entry is; it moves no money, and plain Beancount reads the file as
  before. A call that changes nothing writes nothing, and the opposite
  call takes a mark back: it isn't part of `changeTransactions` or of a
  batch's undo.
- **`Posting.cleared`** is `CLEARED` or `NOT_CLEARED`, wherever an entry's
  lines are given, or `RECONCILED` once its account is reconciled to a
  statement that shows it (*Reconciling an account*). Only a line of an
  entry's current version is cleared: none of an older version's, a
  deleted entry's or a voided one's.
- **An account's register** says it of each row (`RegisterRow.cleared`,
  with the row's `line` and `bankLine`), and lists only the rows of the
  statuses asked for: `register(account: "Assets:Bank", cleared:
  [NOT_CLEARED])` is what the bank hasn't shown yet, and the account's
  voided rows, which are never cleared (`voided` says which). On an
  income or an expense account every row is `NOT_CLEARED` (*Register*,
  above).
- **A bank's line is always cleared.** A line with a bank row on it
  (`bankLine`), of an entry booked from Pending or matched to a row, is
  cleared with nothing written, and its mark can't be taken off
  (`BANK_LINE`): taking the match off, or deleting the entry, ends it.
- **A line is known by what it is:** its entry, its account, its amount,
  and which of the entry's lines alike it is. An edit of the entry's date,
  words or other lines keeps the mark. An edit that changes the line's
  amount or account takes it off, since what the bank showed was the old
  line; edited back, the line is cleared again. A voided entry restored,
  and a deleted one restored, have their marks again. Of two lines of one
  entry on the same account for the same amount, the first and the second
  are told apart by their order only.
- **Refused, each line by itself** (`ok: false`, `code`):
  `NO_SUCH_TRANSACTION`; `NOT_CURRENT` (an older version, a deleted entry
  or a reversal: read the entry again); `NO_SUCH_LINE`; `VOIDED`;
  `NOT_A_CLEARABLE_ACCOUNT` (the line isn't on an `Assets:` or a
  `Liabilities:` account); `BANK_LINE`; `GIVEN_TWICE` (the call names the
  line more than once). A line already as asked, marking a bank's line,
  and marking a `RECONCILED` one, answer `ok` with nothing written.
  Unmarking a `RECONCILED` line sets it back (*Reconciling an account*).
- **Between servers,** the records add up to the same marks whatever
  order they arrive in: marks made on different lines while servers were
  apart all stand; of a mark and an unmark of one line, the later wins;
  made at the same moment by the servers' clocks, the unmark does. A
  mark made on one server while another edits the entry stands on the
  edited entry, as long as the line's account and amount are the same:
  it is the line's, not a version's. A server still on 0.11.0 keeps the
  records and passes them on, and shows no marks (OPERATIONS, *To
  0.12.0*).
- **A record typed into the `.bean`** by the operator is taken when the
  node starts, as a company label typed there is. It marks only what
  `setCleared` could: a line it names on an income or an expense account
  stays unmarked, and only its first 1,000 names count. Typed without a
  `mark-order` it stands before every record `setCleared` wrote, so it
  can't take off a mark made through the API; and a later `setCleared`
  says, even after a typed record whose order the clock hasn't reached.
- **Starting over** leaves the marks in the archive with their entries,
  and a `.bean` import brings none: an `event` in an imported file is left
  out.

#### Reconciling an account

A bookkeeper who has ticked an account's lines against the bank's
statement finishes the statement (020, since 0.12.0). The account's
cleared lines up to the statement's date, with the lines reconciled
before, must come to the statement's ending balance; they are then
reconciled:

```graphql
mutation {
  reconcileAccount(
    account: "Assets:Bank:Checking"
    statementDate: "2026-12-31"
    endingBalance: "4210.55"
    leaveOut: [{ txid: "…", line: 1 }]
  ) { id account statementDate endingBalance { number currency } lines
        finishedAt finishedBy finishedByName beginningBalance { number }
        payments { count total { number } } deposits { count total { number } }
        complete undone undoneAt undoneBy undoneByName }
}
{ registerPage(account: "Assets:Bank:Checking", cleared: [RECONCILED]) { total } }
mutation { undoReconciliation(id: "…", expected: ["…", "…"]) { id undone undoneByName } }
{ reconciliations(account: "Assets:Bank:Checking") { id statementDate endingBalance { number }
    finishedByName changedSince { number } undone } }
{ lastStatements { account statementDate endingBalance { number currency } } }
{ reconciliation(id: "…") { id
    lines(limit: 1000, offset: 0) { total rows { entryId txid line date payee narration
      amount { number } cleared } }
    changes { total rows { kind entryId txid amount { number } enteredByName at } } } }
```

```graphql
{
  reconciling(account: "Assets:Bank:Checking", statementDate: "2026-12-31",
              endingBalance: "4210.55", leaveOut: []) {
    lastStatementDate lastEndingBalance { number currency }
    beginningBalance { number } beginningBalanceOff { number }
    payments { count total { number } } deposits { count total { number } }
    clearedBalance { number } difference { number }
  }
}
```

- **`reconciling`** says where an account stands and what a statement
  comes to, before it is finished (020 unit 2). Always: the date and the
  ending balance of the account's last reconciliation (null when there is
  none), and `beginningBalance`, what its reconciled lines come to now.
  With `statementDate`: the lines a statement of that date takes,
  `payments` (those that lower the account's balance in Beancount's sign:
  money out of a bank, a card's charges) and `deposits` (the others), each
  with its count and its total in that sign, and `clearedBalance`, the
  beginning and those lines together. With `endingBalance` too:
  `difference`, the ending balance less the cleared balance.
  `reconcileAccount` with the same `statementDate` and `leaveOut` takes
  the lines counted here, and finishes when `difference` is zero, unless
  it refuses the statement for its date (not after the last one, or in
  the future) or for its size: `payments.count` and `deposits.count`
  together say how many lines it would take, of the 20,000 it can. So a
  screen that ticks a line (`setCleared`) and asks again shows the
  statement's sums as the node has them. Any key.
- **`beginningBalanceOff`** is the beginning less the last statement's
  ending balance. It is zero unless a reconciled line was changed, voided
  or deleted since; or two servers finished statements of the account
  while apart that don't take the same lines; or a reconciliation's
  records are still on their way to this
  server; or a reconciliation typed into the `.bean` names lines that
  don't come to its balance. It is a warning, not a bar: a statement adds
  up whenever `difference` is zero, as it does once a line deleted by
  mistake is entered again and ticked.
- **Which lines a statement takes:** the lines on the account itself (not
  its sub-accounts), in the statement's currency, that are `CLEARED` and
  not reconciled yet, of entries dated on or before `statementDate`. A
  line a bank row was matched to goes by the bank's own date for it too
  (the line's `bank-date`): a cheque dated 30 December that the bank paid
  on 2 January is not on December's statement, with nothing said. An
  entry dated after the statement that the bank paid before it isn't
  taken: move the entry's date, which keeps its tick. `leaveOut` names up
  to 1,000 other lines the statement doesn't show, each the entry's
  current `txid` and the line counted from 0; a line named there that the
  statement wouldn't take anyway is no error.
- **The ending balance** is in Beancount's sign, as the account's balance
  is: a card that owes 40.00 has `endingBalance: "-40.00"`. What it is
  held against is what the account's reconciled lines come to now and the
  lines taken, so the first statement begins at zero and takes the
  opening balance's line with the rest, and each later one begins where
  the last ended.
- **`currency`** says which currency the statement is in. It can be left
  out for an account whose lines are all in one. An account that holds
  two currencies is reconciled once for each.
- **A reconciliation is not an edit.** No entry changes, and none gets a
  new `txid` or a line in its history. It is a record of its own, an
  `event "openledger-reconciled"` dated the statement's date, signed and
  sent to every server as an entry is, that names the account, the
  ending balance and the lines; it moves no money, and plain Beancount
  reads the file as before. No `balance` line is written: the books'
  balance on the statement's date is the statement's plus what hasn't
  cleared. A record names up to 1,000 lines; a reconciliation of more is
  written as parts, one record for each 1,000 lines, all in one commit. A
  statement takes up to 20,000 lines.
- **`RECONCILED`** is the lines' status from then on, wherever
  `Posting.cleared` and `RegisterRow.cleared` are given, and a value of
  the register's `cleared` filter: `[RECONCILED]` lists them,
  `[NOT_CLEARED, CLEARED]` what is still to reconcile. `setCleared`
  marking a reconciled line answers `ok` with nothing written.
- **What a reconciliation says** (022), in `reconcileAccount`'s answer and
  `undoReconciliation`'s: who finished it and when (`finishedBy` is null
  for the operator key); `beginningBalance`, `payments` and `deposits` as
  they were when it was finished, worked out from the lines its records
  name, each of which holds its amount; `complete`, false while some parts
  of a large one are still on their way to this server (the counts are
  then of the parts held); and whether it is undone, by whom and when.
- **One line set back** (022): unmarking a `RECONCILED` line with
  `setCleared` takes both the reconciled status and its tick off, as
  clicking the `R` blank in QuickBooks Online's register does. The line
  answers `NOT_CLEARED`, or `CLEARED` when a bank row is on it, which is
  cleared for as long as it is. Its reconciliation stands, so the next
  statement begins less the line's amount (`beginningBalanceOff`). Ticked
  again, the line goes on the next statement. It is one record of marks
  with a third key, `unreconciled`, beside `uncleared`, its order past the
  reconciliation's. A write key.
- **Undoing a reconciliation** (022): `undoReconciliation(id, expected)`
  undoes it and every later reconciliation of its account in its currency
  that isn't undone, all in one record or none, as QuickBooks Online does.
  Their lines are no longer reconciled and keep their ticks, so they read
  `CLEARED` and the statement can be finished again at once; the
  account's last statement is again the one before. There is no redo.
  `expected` names what the person was shown, the chosen one and every
  later one: an undo that would take one more, finished meanwhile perhaps
  on another server, is refused (`UNDO_TAKES_MORE`, with `undoes` listing
  every id it would take); one already undone by someone else is passed
  over. It answers the reconciliations it undid, the chosen one first.
  The record is `event "openledger-reconciliation-undone"`, dated the day,
  naming the account, the currency and the ids (`undone`). Refused, with
  nothing written: `NO_SUCH_RECONCILIATION`, `ALREADY_UNDONE`,
  `UNDO_TAKES_MORE`, `INVALID_INPUT` (`expected` names one it wouldn't
  take, or more than 1,000; to undo one with 1,000 or more standing after
  it, undo a later one first). An admin key: a write key is refused before
  anything runs, and `me { allowedFields }` lists it for admins only. An
  undo names reconciliations by id, so one finished on a server that
  hadn't heard of the undo stands when the servers meet, and the
  account's beginning balance is then off (`beginningBalanceOff`).
- **An entry with a reconciled line can still be changed.** gl-node takes
  the edit, the void or the delete; a client that wants to warn first
  reads the row's status. A line is known by what it is, as a mark's is:
  with its amount or its account changed it is no longer reconciled, and
  edited back it is again; so is a voided or a deleted entry restored.
  While such a line isn't reconciled, the account's reconciled lines come
  to less or more than its last statement said, and the next statement
  doesn't add up until the entry is as it was or the difference is
  entered.
- **Refused, with nothing written** (the error's `code`):
  `DIFFERENCE_NOT_ZERO`, with `difference` beside it, the ending balance
  less what the lines come to; `STATEMENT_NOT_AFTER_LAST`, with
  `lastStatementDate`: a statement is dated after the account's last one;
  `STATEMENT_IN_THE_FUTURE` (dated after tomorrow, by the server's clock
  in UTC: a date typed years ahead would be the account's last statement,
  and keep every one before it from being finished); `NO_SUCH_ACCOUNT`
  (never opened, and no line on it; a closed account is reconciled like
  any other); `NOT_A_CLEARABLE_ACCOUNT` (only an `Assets:` or a
  `Liabilities:` account is reconciled); `CURRENCY_NEEDED` (the account
  has lines in more than one currency, or no line yet, and the call names
  none); `CURRENCY_NOT_HELD` (the account has lines, none in that
  currency, and was never reconciled in it); `TOO_MANY_LINES` (more than
  20,000: reconcile to an earlier statement first); `INVALID_INPUT` (more
  than 1,000 lines in `leaveOut`, or a currency that isn't written as
  one). `reconciling` refuses the same for the account, the currency and
  `leaveOut`, and says nothing of the statement's date. A statement no
  line is on, a quiet month whose ending balance is the beginning's, is
  finished like any other.
  To close a small difference, enter it as an ordinary entry, tick its
  line and finish. A write key, on any server of the company.
- **Between servers,** the records add up to the same reconciled lines
  whatever order they arrive in. A mark or an unmark never takes
  `RECONCILED` off, so one made on a server that hadn't heard of the
  reconciliation changes nothing that shows; only a set-back does, which
  `setCleared` writes for a line it sees reconciled. Of two reconciliations of
  one account made while servers were apart, both stand, and a line both
  name is reconciled once. When the two don't take the same lines, the
  account's reconciled lines may then come to neither statement's ending
  balance, and every server says by how much (`beginningBalanceOff`). A
  reconciliation made on one server while another rewords one of its
  entries stands on the reworded entry; with the line's amount changed
  afterwards, the line is no longer reconciled on any server. The parts of a large reconciliation travel as records
  do, one by one: a server that holds some of them has those lines
  reconciled until the rest arrive. Undos and set-backs are the company's
  too (022): an undo made on one server, and a statement finished again
  on another, show on every server, with each one's report and history
  alike. Of an undo made on one server while another, apart, finishes a
  later statement of the account and sets a line back, the later
  statement stands when they meet, the set-back line is neither
  reconciled nor ticked, and every server says the same of the
  beginning balance and lists the same history. A server still on
  0.11.0 keeps the records, undos and set-backs too, passes them on to
  the company's other servers, and shows no status (OPERATIONS, *To
  0.12.0*).
- **A record typed into the `.bean`** by the operator is taken when the
  node starts, as a mark typed there is. It is held to two of the call's
  limits: a line it names on an income or an expense account stays as it
  is, and only its first 1,000 names count. It is not held to the others:
  the lines it names are reconciled whether or not they were ticked,
  whatever their dates and whatever they come to, and its date is the
  account's last statement if no other is later. A record typed with a
  date far ahead keeps `reconcileAccount` from finishing any statement of
  that account and currency before it (`STATEMENT_NOT_AFTER_LAST`), and
  taking the line out of one server's file doesn't take the record back
  from the others; an admin undoes it (`undoReconciliation`).
- **Starting over** leaves the reconciliations in the archive with their
  entries, and a `.bean` import brings none.
- **History** (022): `reconciliations(account, currency)` lists an
  account's reconciliations, in one currency or, with none named, in
  each, the latest first, undone ones too (`undone`). `lastStatements`
  gives each account's last in each currency in one call, undone ones
  passed over, as `reconciling { lastReconciliation }` does for one.
  `changedSince` on a reconciliation is what its lines' changes since
  move the next beginning balance by; an undone one says what was done to
  its lines all the same, but its lines no longer count, so leave it out
  of any sum. Any key reads them; an account never reconciled lists none.
- **A reconciliation's report** (022): `reconciliation(id)` answers the
  reconciliation (`id`, `reconciliation`), each line it named as the books
  have it now (`lines`), and what changed of them since (`changes`), in
  pages of up to 1,000 with a `total`; null for an id this server doesn't
  hold. A line says its entry (`entryId`, the current `txid` and its place
  `line`, null when it isn't there now), the entry's date, payee,
  narration and keys, its amount when reconciled and what it is now
  (`cleared`); one whose entry isn't on this server yet says its amount
  alone (`held: false`). Each line has at most one change, the first of:
  `SET_BACK` (unmarked after the reconciliation: the first set-back after
  it says who and when); `DELETED`, `VOIDED` or `EDITED` (its entry's
  current version no longer has the line, and the latest change that took
  it away deleted the entry, voided it, or changed the line's account or
  amount: a line edited away by one person whose entry another deleted
  later reads `EDITED`, by the first); `RECONCILED_AGAIN` (another
  reconciliation holds it, finished on a server apart or after an undo:
  who and when are that one's). A change says what it moves the next
  beginning balance by (the line's amount less, nothing for
  `RECONCILED_AGAIN`), who made it (`enteredBy`, null for the operator
  key) and when (`at`, null for a record typed without it). A deleted
  entry's line shows the last version that had it. Lines and changes come
  by the entry's date, then the entry, those not on this server last.
  Nothing of it is stored: it is read from the records when asked.

#### Closing the books

An admin closes the books through a date (023, since 0.12.0), as
QuickBooks Online's closing date does: nothing dated on or before it can
then be added, changed or taken away, by any key, the admin's and the
operator's too, until an admin moves the date back or takes it off.

```graphql
mutation { setClosingDate(date: "2026-11-30") { closingDate previous by byName at } }
mutation { setClosingDate(date: null) { closingDate previous } }
{ closingDate closingDateHistory { closingDate previous by byName at } }
{ closedPeriodExceptionCount
  closedPeriodExceptions(limit: 100, offset: 0) { total rows { kind entryId txid date payee
    narration account enteredBy enteredByName at closingDate } } }
```

- **`setClosingDate(date)`** moves the closing date and answers the move:
  what the books are closed through now (`closingDate`, null: every period
  open), what they were before (`previous`), who (`by`, null for the
  operator key; `byName`) and when (`at`, by the server's clock in UTC).
  Null takes the date off. The date in force already writes nothing and
  answers the last move. A date after tomorrow, by the server's clock in
  UTC, is `CLOSING_DATE_IN_THE_FUTURE` (tomorrow is taken, for a person a
  day ahead of UTC). An admin key; `me { allowedFields }` lists it for
  admins only. Each move is one record in the `.bean`,
  `event "openledger-books-closed"`, dated the day it was made; the move
  of the highest order is the one in force on every server, whatever the
  order the moves arrive in. A record typed or sent with the highest
  order there is can't be followed (OPERATIONS, *A closing date no admin
  can move*).
- **`closingDate`** answers the date in force, and **`closingDateHistory`**
  every move, the latest first, each with the date before it. Any key.
- **What is refused,** with `PERIOD_CLOSED` and the date in force in
  `extensions.closingDate`, nothing written: a new entry dated on or
  before it; an edit of an entry dated then, or one that moves an entry
  into it; a void, delete or restore of one; an account opened, opened
  earlier or closed then; a bank row of then booked, matched or unmatched.
  Calls that answer item by item (`voidTransactions`,
  `deleteTransactions`, `restoreTransactions`, `changeTransactions`,
  `undoBatch`, `openAccounts`, `classifyBankTransactions`,
  `matchBankTransactions`, `unmatchBankTransactions`, `finishImport`'s
  lines) give the item `code: PERIOD_CLOSED` and its own `closingDate`;
  the others go on. A bank row of then waits in the inbox. `syncBank`
  notes a bank's entry of then in `needsReview` and goes on; the bank
  doesn't send it again, so book it by hand once the period is open.
- **An import** with entries dated then is refused whole at
  `finishImport`, each such line `PERIOD_CLOSED`. One finished before the
  books were closed is refused whole at `approveImport`, before its first
  part, with `extensions.entries` (how many of what waits are dated then)
  and `extensions.latestDate`, whichever `entries` the call names: none of
  an import is approved when the rest can't follow.
- **Not held to it:** cleared marks, reconciliations, their undos and set
  backs, as they change no entry. Nor what another server of the company
  sends, or the ledger file holds at a restart: every server keeps the
  same books, and only what a person asks of this server is refused. A
  start-over's new books start open; a restored archive's books keep their
  closing date.
- **Changes made in a closed period** (023 unit 2): what another server
  of the company added, changed or took away while it was apart, or
  still on 0.11.0, and so didn't refuse. `closedPeriodExceptions` lists
  each change dated on or before the closing date in force when it was
  written, the latest written first, in pages of up to 10,000 (100 by
  default) with a `total`; `closedPeriodExceptionCount` says how many.
  A change is judged by its own time (`entered-at` of the version it
  made, a delete's or a void's time) against the moves made by then, so a
  reopening changes nothing listed. Times say whole seconds: of a move
  and a change in the same second, the records' clocks (`openledger-lamport`)
  say which came first, so a server's own entry written just before it
  closes the books isn't listed; a change with no clock counts as after
  the move. Kinds: `ADDED`, `EDITED` (an edit, a
  match or an unmatch), `VOIDED`, `DELETED`, `RESTORED` (a restore, or a
  deleted bank entry booked again), `ACCOUNT_OPENED` (an open or an
  earlier open) and `ACCOUNT_CLOSED`. A row says the entry (`entryId`,
  and `txid`, the version dated `date`: the one made when it is in the
  period, else the one taken away, as by a delete or an edit moving the
  entry out), its payee and narration; or the account; who made it and
  when, and the closing date then. An edit that lost to another server's
  edit of the same version changed nothing, and isn't listed. A change
  typed into a `.bean` without a time, and an `open` or a `close` written
  before 0.12.0, never is one. A restore, or a bank entry booked again, is judged
  by the version it makes alone: what it puts back was already out of the
  books. Any key; nothing is stored, it is read from the records when
  asked, so both fields are heavy.
- **Between servers** (023 unit 3): every server of the company works out
  the same closing date and the same history from the moves it holds,
  whatever order they come in, and lists the same changes made in a
  closed period. A server that was apart when the books were closed
  takes what it wrote and the move alike when they meet; from then it
  refuses its own writes too. A server still on 0.11.0 keeps the moves
  in its file and passes them on, but doesn't read them: it refuses
  nothing, and what it writes in the period is listed by the others
  (OPERATIONS, *To 0.12.0*).

#### Importing transactions

An admin maps each bank account to an account the ledger has opened, then
syncs when the books should catch up — nothing runs in the background:

```graphql
mutation { mapBankAccount(itemId: "…", accountId: "…", ledgerAccount: "Assets:Bank:Checking", importFrom: "2026-11-01") { accounts { accountId name ledgerAccount importFrom } } }
mutation { syncBank(itemId: "…") { imported alreadyImported skippedPending skippedUnmapped skippedBeforeStart needsReview { transactionId reason } stoppedBy } }
```

Each **posted** transaction of a mapped account becomes one entry, flagged `!`
for review: the bank's posted date, Plaid's merchant as payee and its
description as narration, the link `^plaid-<transaction id>`, the mapped
account with the amount (a payment negative, a deposit positive) and
`plaid.suspenseAccount` balancing it, for the accountant to reclassify. The
entries are ordinary records — signed, replicated, `enteredBy` the person whose key
synced (none for the operator key) — and the token never is.

- **Pending** transactions are skipped, and imported once the bank posts them.
- **Before `importFrom`** (by default the day the ledger account was opened),
  or before `plaid.suspenseAccount` was opened (it is one side of every
  entry): skipped. Plaid sends months of history; set `importFrom` earlier to
  take it, with both accounts open by then. A bank account cannot be mapped
  to the suspense account, nor while its bank is syncing (`SYNC_IN_PROGRESS`).
- **Unmapped** accounts are skipped; mapping one later, or changing its
  `importFrom`, makes the next sync fetch the bank's whole history again, so
  its earlier transactions arrive. An account the bank adds after it was
  connected is not known to the node: disconnect and connect the bank again.
- **Connected again** (a disconnect and a new Link — for an expired login,
  log in again instead, *Logging in again*; after a lost key there is no
  other way): the new connection's transactions have new ids, so the links
  do not catch the old ones. Map its accounts with `importFrom` the day after
  the last imported entry, or the history is imported a second time.
- **Already imported** (the books hold its `^plaid-…` link): skipped, so a
  sync can be run again any time, and one cut short writes nothing twice.
- **For review** (`needsReview`, each with Plaid's transaction id and why):
  an imported one Plaid changed or removed since (or sent again with another
  date or amount), one the ledger refused for
  what it says (a closed account, a currency the account does not take), one without a currency, a zero amount, one this
  node cannot read. The sync goes on past them and they are not retried:
  enter what is needed by hand. Nothing is ever reversed by the node. Each is
  also logged on the node as it is found.
- A sync goes page by page (100 transactions), storing where it stands after
  each page is written. One cut short — the request timeout, Plaid, the node
  itself (its disk, its journal, the ledger's size cap) — goes on from its
  last page next time; what was written is skipped by its link. Once a page
  is stored, a sync that stops answers with what it did and `stoppedBy`
  instead of an error, so the notes of the pages it stored are not lost. A payee or
  description longer than the ledger takes (1,000 and 10,000 bytes) is cut.

Keep `plaid.enabled` on one node of the mesh: two importing nodes that sync
before each other's entries reach them each write the same transaction.

#### A demo in Plaid's sandbox

For a proof of concept with demo users, a ledger with `"plaid": { "enabled":
true, "environment": "sandbox" }` and sandbox credentials needs no client app
and no Link. With an admin key:

```graphql
mutation { openAccount(name: "Assets:Bank:Checking", date: "2026-01-01") }
mutation { openAccount(name: "Expenses:Uncategorized", date: "2026-01-01") }
mutation { connectSandboxBank { itemId institutionName accounts { accountId name mask } } }
mutation { mapBankAccount(itemId: "…", accountId: "…", ledgerAccount: "Assets:Bank:Checking") { itemId } }
mutation { syncBank(itemId: "…") { imported needsReview { transactionId reason } stoppedBy } }
mutation { resetSandboxLogin(itemId: "…") }
```

`connectSandboxBank(institutionId)` connects one of Plaid's test banks
(default `ins_109508`, First Platypus Bank) through Plaid's
`/sandbox/public_token/create` and the usual connect, so the token is kept as
for a real bank; with `plaid.webhookUrl` set, the bank is given it as it is
made, as a bank connected through Link is. A new sandbox bank may take a minute before its transactions
are ready: a sync before then imports nothing; sync again. `resetSandboxLogin(itemId)` makes the bank
need a new login, so the next sync shows `ITEM_LOGIN_REQUIRED` and
`createPlaidLinkToken(itemId)` can be shown. Both are refused with
`PLAID_SANDBOX_ONLY`, nothing sent, unless `plaid.environment` is `sandbox`.
With `plaid.webhookUrl` set, `fireSandboxWebhook(itemId)` has the sandbox send
the bank a `SYNC_UPDATES_AVAILABLE` webhook, which fetches it on its own
([Webhooks](#webhooks)); without one it is refused, `PLAID_NO_WEBHOOK_URL`,
nothing sent (the bank would have no webhook for Plaid to fire). A bank
connected before the URL was set, or before 0.6.0, has none either: run
`updateBankWebhooks` once, or Plaid refuses the fire
(`SANDBOX_WEBHOOK_INVALID`).

To run one on your own machine, put the three secrets in `.env` at the
repository's root (one `NAME=value` a line: `GL_NODE_PLAID_CLIENT_ID`,
`GL_NODE_PLAID_SECRET`, `GL_NODE_SECRETS_KEY`; `.gitignore` keeps it out of
git; `chmod 600 .env`), that config in `config/gl-node.local.json`, and run
`scripts/run_local_node.sh`. It refuses an env file others can read or git
tracks, passes the secrets to the node only, and runs the newest release in
`releases/`, a binary you name, or with `--source` the working tree, built
then and there (`cargo build -p gl-node`). `--watch` does that again on every
change to `crates/`, `Cargo.toml`, `Cargo.lock` or the config and restarts
the node when the build changed it; a change that does not build leaves the
running node as it was. `docs/api/openledger.insomnia.json` has
the requests, in order.

#### Webhooks

With `plaid.webhookUrl` set, Plaid tells the node about a bank instead of
waiting to be asked. Set it to this node's public address of the ledger's
route — `https://ledger.example.com/ledgers/acme/plaid/webhook` (the
installer's Caddy already forwards `/ledgers/*`; the config file's own ledger
is `/plaid/webhook`, which it does not) — on the one node that holds the
company's banks, and restart the ledger. New link tokens and new sandbox banks carry it; run
`mutation { updateBankWebhooks }` (admin) once to give it to banks connected
before (`PLAID_NO_WEBHOOK_URL` while it is unset). A node behind a home router
cannot be reached by Plaid, so webhooks are for servers.

The route takes no API key — Plaid has none. Each call must carry Plaid's
`Plaid-Verification` JWT: ES256 only, signed by a key Plaid publishes (fetched
by its key id, refused once Plaid sets it to expire), issued within five
minutes, carrying the SHA-256 of the exact body. Anything else is answered
401 and does nothing — as is a call Plaid signed about a bank the ledger does
not hold (one Plaid sent another customer, replayed), any call to a company
the node does not serve, or serves without Plaid, so the route tells no
stranger which companies are here; a body over 64 KiB is 413, for any name.

A call never waits on Plaid for a key: one not cached is fetched in the
background while the call is answered 401, and Plaid's redelivery (about
30 s later) is taken. So the first webhook after a restart, or after Plaid
rotates its key, arrives one redelivery late. Asking Plaid for keys is
bounded, for the whole node however many companies it serves (they share one
Plaid account): one fetch at a time, at most ten a minute for one caller (an
IPv6 /64 is one caller, as for the rate limit) and sixty a minute in all, a
key id Plaid would not give not asked again for five minutes (a timeout or a
5xx from Plaid is asked again later). A caller with several addresses can still
spend the sixty, and a webhook with a key not cached then waits for a later
redelivery. A cached key is asked about again after an hour — in the
background, at most once a minute, outside those budgets — and used
meanwhile; one Plaid refuses or has since set to expire is dropped, and one
Plaid has not confirmed for a day (its key endpoint failing all that time) is
refused until it does. A verified call is answered at once, and then:

| Plaid sends | The node |
|---|---|
| `TRANSACTIONS` `SYNC_UPDATES_AVAILABLE` | fetches the bank's new transactions into the bank-feed inbox, as `fetchBankTransactions` does — or, with `plaid.webhookImport: "entries"`, imports them as `syncBank` does, entries carrying no `enteredBy` as no person made them. One such sync of a bank is queued at a time, and a webhook that comes while it is queued or running has it go once more; a sync already running is waited for (tried three more times, 30 s apart). It is one of the ledger's tasks, so a stop or restart ends it first |
| `ITEM` `LOGIN_REPAIRED` | clears the bank's `lastNotice` at once, then syncs it as above |
| `ITEM` `ERROR` | keeps Plaid's error code as the bank's `lastErrorCode` (`ITEM_LOGIN_REQUIRED`: log in again) |
| `ITEM` `PENDING_EXPIRATION`, `PENDING_DISCONNECT`, `USER_PERMISSION_REVOKED`, `USER_ACCOUNT_REVOKED` | keeps that code as the bank's `lastNotice` (and `lastNoticeAt`), for the app to act on — a sync leaves it; logging in again clears it |
| `ITEM` `NEW_ACCOUNTS_AVAILABLE` | reads the bank's accounts again (`refreshBankAccounts`) |
| `TRANSACTIONS` `DEFAULT_UPDATE`, `INITIAL_UPDATE`, `HISTORICAL_UPDATE` | nothing: Plaid sends them beside `SYNC_UPDATES_AVAILABLE` and asks `/transactions/sync` clients to ignore them |
| anything else about a bank this ledger holds | logs it (a webhook about no bank it holds is refused, above) |

What a webhook-started fetch put in the inbox, imported or noted is in the
node's log, as is anything it could not do; `connectedBanks` shows its
`lastSyncedAt`. A full inbox (20,000 waiting) stops webhook fetches quietly —
only the log says so, and `lastSyncedAt` stops moving — so watch
`bankInbox { total }` where nobody books for a while.

### Several ledgers

One node can serve several companies' ledgers, each kept apart: its own
`.bean`, its own mesh and node key, its own people and keys. The config file's
ledger is the one named **`default`**, served at `/graphql` as before. Every
other ledger is a folder in `ledgersDir`, named for the ledger (1 to 40 of
`a-z`, `0-9` and `-`), holding a `ledger.json` beside its files:

```
data/ledgers/acme/ledger.json      the ledger's settings
data/ledgers/acme/ledger.bean      its books (created on first boot)
data/ledgers/acme/iroh.secret      its node key (created on first boot with P2P on)
```

`ledger.json` takes the ledger's own sections of the config file —
`watchLedgerFile`, `signing`, `format`, `p2p` and `auth.adminNodes` — with the
same defaults and the same checks; the ledger's file and key are always in its
folder, so `ledgerPath` and `p2p.secretKeyPath` are not set there:

```json
{
  "signing": { "enabled": true },
  "p2p": {
    "enabled": true,
    "meshId": "<a fresh uuidgen for Acme's mesh>",
    "swarmTopic": "openledger/<another uuid>",
    "relayMode": "custom",
    "relayUrl": "https://relay.example.com",
    "bootstrapEndpointIds": ["<the other nodes of Acme's mesh>"]
  }
}
```

A client names the ledger in the path: **`/ledgers/acme/graphql`** (POST; the
GraphiQL page is the `default` ledger's) and `/ledgers/acme/health`. A key is
checked against that ledger's people only, so a key issued in one ledger gets
`401` from every other; the operator key works on every ledger. A name the node
does not serve answers like a wrong key (`401`, the same body), so a name's
status says nothing about it; with the operator key it is `404`
(`NO_SUCH_LEDGER`), or `503` (`LEDGER_NOT_SERVED`) for a ledger refused at
boot. (The answer for a ledger that is served can take longer — its key check
does more work — so names are not hidden from timing; the rate limit bounds
how fast anyone can try.) A named ledger's `/health`
needs a key that ledger accepts; `/health` stays the `default` ledger's and open.

The command-line tools take `--ledger`:

```bash
gl-node --node-id --ledger acme            # acme's node id, for the other nodes' allowlists
gl-node user --ledger acme add --name "Ana Ruiz" --role write
```

At boot the node starts the `default` ledger and then each folder. A folder
whose `ledger.json` does not load, that repeats another ledger's `meshId`,
`swarmTopic` or fixed `listenPort`, or whose node key is another ledger's (a
copied folder: one node id in two meshes would tie them together), is logged
and not served; the others are. A folder named `default` is ignored, and files
in `ledgersDir` are not ledgers.
The node stops only if it can serve no ledger at all. Each ledger's log lines
carry its name (`ledger{ledger=acme}`). A request for a name no ledger could
have (not a valid ledger name) shows `ledger{ledger=-}` instead, so a caller
cannot put its own text, a newline say, into a log line through the name.

#### Adding and removing ledgers while the node runs

`gl-node ledger` changes a running node's ledgers, with no restart and nothing
interrupted on the others. Like `gl-node user`, it reads `GL_NODE_CONFIG` for
the port and the operator key, so run it as the node's user on its machine:

```bash
gl-node ledger add acme --settings acme.json   # acme.json is the ledger.json above
gl-node ledger add notes                       # no settings: a ledger of its own, no mesh
gl-node ledger add beta --new-mesh 4433-4532   # a mesh of its own on a free UDP port in that range
gl-node ledger add gamma --label "Gamma LLC"   # with its display label (*Who am I, and the company's label*)
gl-node ledger invite beta --address a.example.com           # a one-line invitation for a second server …
gl-node ledger join LINE --address b.example.com --new-mesh 4433-4532   # … which joins with it there,
gl-node ledger accept REPLY                                   # … and its reply, accepted here
gl-node ledger list                            # every ledger: served, or not and why, and its label
gl-node ledger restart acme                    # picks up an edited ledger.json
gl-node ledger remove acme                     # stops it; moves its folder aside
gl-node ledger start-over acme --keep keep-accounts   # its books archived, and started again (below)
gl-node ledger archives acme                   # its archived books
gl-node ledger restore acme ARCHIVE            # puts an archive's books back
gl-node ledger archive-file acme ARCHIVE --clean > old.bean   # an archive's books as a file
gl-node ledger delete-archive acme ARCHIVE     # deletes an archive, for good
```

- **`add`** writes the folder and its `ledger.json` (0700 and 0600) under a
  temporary name and renames it into place, so a node restarted at any moment
  sees all of it or none of it. A ledger that signs or replicates gets its node
  key with it; the node id printed goes in the other nodes'
  `p2p.bootstrapEndpointIds`. The checks are boot's: settings that do not load,
  or that share a mesh, topic or port with a served ledger, or a node past
  `maxLedgers`, are refused and nothing is written. A ledger that cannot start
  is refused too, its folder moved to `.removed/<name>-<time>-failed`.
- **`remove`** stops the ledger: no new request reaches it, the ones it is
  serving finish (at most `http.requestTimeoutSeconds`), its journal is folded
  into its `.bean`, its P2P endpoint closes, and any write still under way
  ends (a record a peer pushed in those last moments stays in the journal,
  folded in when the ledger next starts). Then its folder moves, whole, to
  **`ledgersDir/.removed/<name>-<UTC time>/`**. Nothing is deleted: to serve
  it again, move the folder back and `restart` it.
- **`restart`** stops a ledger and starts it again from its folder — after an
  edit to `ledger.json`, or to retry one that was refused at boot once its
  folder is fixed (or to serve a folder copied in by hand). Settings that do
  not load or conflict are refused before anything stops: the ledger keeps
  serving as it was. A company on a fixed `p2p.listenPort` that restarts
  (here, or through `acceptLedger` and `ledger accept`) waits up to 5 s for
  its port, which the endpoint it replaces may take a moment to let go of,
  before `START_FAILED` (011 unit 21).

The `default` ledger is the config file's: it changes with the config file
and a restart of the node. Behind the CLI is the node endpoint,
**`/node/graphql`** (POST), for the operator key only — any other key, a
company admin's included, gets `401`: `{ ledgers { name label served reason
nodeId listenPort } }`, `addLedger(name, settings)` or `addLedger(name,
newMeshPorts: "4433-4532")` (a mesh of its own on a free UDP port of the
range), either with `label` (the company's first label record, refused with
`INVALID_INPUT` before anything is made),
`removeLedger(name) { movedTo }`,
`restartLedger(name)`, `startLedgerOver`, `ledgerArchives`, `restoreLedgerArchive`,
`ledgerArchiveFile` and `deleteLedgerArchive` (below), refusing with `INVALID_INPUT`, `LEDGER_EXISTS`,
`NO_SUCH_LEDGER`, `LEDGER_CONFLICT`, `START_FAILED`, `MOVE_FAILED`,
`BANKS_CONNECTED` (a ledger holding bank connections: disconnect them first,
[Bank connections](#bank-connections-plaid)) or `BANKS_UNKNOWN`. Every
`BANKS_CONNECTED` names the banks in `extensions.banks`, a list of each
bank's name (or its item id when it has none), or says
`extensions.plaidOff: true` when no Plaid service runs for the company on
this server (Plaid off for it, or the company not served), where they
can't be read and the same call can't get past it (024). One
change runs at a time, to the end even if the request is cut short.
Behind the installer's HTTPS proxy it is off until the operator turns it
on (`openledger node-endpoint on`, optionally `--from` addresses only;
OPERATIONS, *The node endpoint in a browser*).

#### Starting a company over (`startLedgerOver`)

The operator can start a company's books over: the company gets books with
no entries and keeps its people, label and fiscal year. Nothing is deleted.
The old books are archived in the company's folder, to restore later. On the
node endpoint:

```graphql
mutation {
  startLedgerOver(name: "acme", keep: KEEP_ACCOUNTS, confirmName: "acme", removeBanks: true) {
    ledger { name served nodeId }
    archive { id kind at nodeId meshId banks }
    people
    accounts
    removedBanks
  }
}
```

- **`keep`** says what the new books start with:
  - `CLEAN_SLATE`: no accounts and no entries.
  - `KEEP_ACCOUNTS`: no entries, and **each account open now, as it is**:
    opened on its earliest `open` date (the app's `1970-01-01` too), with
    all its currencies, and with its metadata as it stands now, the app's
    `ui-` keys included. The node's own keys, such as who entered it
    (`entered-by`), aren't copied: this server writes the `open`s, as the
    operator. A closed account stays in the archive. `accounts` is how many
    were written.
  - `FETCH_AGAIN`: what `KEEP_ACCOUNTS` keeps, and **this server's bank
    connections too**, each with its mappings. Each bank's transactions are
    fetched again at once, from the start, into an empty bank inbox (the
    old one is archived), whatever `plaid.webhookImport` says. This reaches
    back only as far as Plaid gives the bank's history, and an account's
    `importFrom` still applies.
  - `DROP_BANK_ACCOUNTS`: what `KEEP_ACCOUNTS` keeps, except every account
    a bank connection is mapped to.
- **Every option but `FETCH_AGAIN` removes this server's bank
  connections,** at Plaid and here, as `disconnectBank` does. That is for
  good: no restore brings a connection back. So it needs **`removeBanks:
  true`**. Without it, a company with bank connections is refused
  `BANKS_CONNECTED`, naming them in its message and in `extensions.banks`,
  with nothing changed. With Plaid off for the company on this server the
  refusal says `extensions.plaidOff: true` instead, whatever `removeBanks`
  says. The banks are removed
  after every other check and before the books move. If Plaid refuses one,
  the start-over stops there with `BANK_REMOVE_FAILED`, naming any removed
  already, and the books are as they were. `removedBanks` names those
  removed. A refusal that still comes after some were removed (a bank
  connected meanwhile, or a kept account grown too big meanwhile) names
  them too: they are gone for good. Another server's bank connections are
  its own: start over on the server that holds them.

- **`confirmName` must be the company's name** (`NAME_MISMATCH`), so a
  typo or a wrong company does nothing.
- **What the company keeps:** each person with their user id, role and
  expiry, so **each key keeps working**. Also the label, the fiscal year
  start, and every setting in `ledger.json` except the mesh. `people` is how
  many were written into the new books. This server writes them again, as
  the operator (`by: operator`), because a record's signature names its mesh.
  They are read once the company has stopped, so a change made a moment
  before is in. A revoke made on another server and not yet received here
  isn't: revoke that person again on the new books.
- **The app's dimensions are kept** with every option: its
  `ui-dimension` and `ui-dimension-value` records, in their order, with
  their date, description and `ui-` fields, and the `by` they were written
  with. Other app records, such as reconciliations, stay in the archive.
- **What goes into the archive:** the `.bean` (its journal folded in first),
  the bank inbox, the node key and `ledger.json` as it was, and a
  `banks.json` with each bank connection's accounts and what they were
  mapped to (never a token). They go to
  **`ledgersDir/<name>/archives/<UTC time>-<kind>/`**, with an
  `archive.json` that says what it is. The archive's folders are 0700, so
  only the node's user can read what is in them.
- **The new books are a mesh of their own:** a new `meshId` and
  `swarmTopic`, a new node key, and no peers, `joinFrom` or
  `auth.adminNodes`. The company's other servers stay on the old books, apart
  from the new ones. To bring one into the new books, remove the company there
  first (`removeLedger`, which deletes nothing): `joinLedger` refuses a company
  the server already has a folder for (`LEDGER_EXISTS`). Then invite it again
  (`inviteLedger`).
- **`ledgerArchives(name)`** lists a company's archives, newest first
  (below).
- **A stop part-way is finished by the next start.** From the moment the
  books move, a `start-over.json` in the folder names the step reached. The
  node's next boot, or `restartLedger`, finishes the start-over before it
  serves the company. A stop before that, while banks are being removed,
  leaves the company on its books, without the banks removed so far: start
  over again.
- **Refused, with nothing changed:**
  - `INVALID_INPUT`: the `default` company, a name that isn't one, or a
    company whose `ledger.bean` is a link (archive the file it names by
    hand).
  - `NO_SUCH_LEDGER`: a company that isn't served.
  - `START_OVER_UNDER_WAY`: a start-over that hasn't finished (restart the
    company to finish it).
  - `BANKS_CONNECTED`: a company with bank connections, without
    `removeBanks: true` (above), or with Plaid off for it on this server,
    where they can be neither removed nor kept.
  - `BANKS_UNKNOWN`: the company's secret store can't be read, so whether it
    has bank connections is unknown.
  - `INVALID_INPUT` or `LEDGER_CONFLICT`: the company's `ledger.json`
    doesn't load, or the new books' settings would conflict with another
    company's.
  - `INVALID_INPUT`: a kept account or app record too big to write again
    as one entry, named in the message. An account's metadata is its
    `open`'s and every `updateAccount`'s together, and one `open` holds up
    to 100 keys and 64 currencies. The company stops for a moment and is
    served again on its own books.

- **`START_FAILED`, `MOVE_FAILED`:** the company stopped and isn't served
  again; the node's log says why.

#### Restoring, downloading and deleting an archive

Each archive can be put back, downloaded or deleted, on the node endpoint. An
archive's `kind` is how its books were archived: by a start-over, its option
(`clean-slate`, `keep-accounts`, `fetch-again` or `drop-bank-accounts`), or
`restore` for the books a restore replaced:

```graphql
query { ledgerArchives(name: "acme") { id kind at by entries accounts people banks bytes } }

mutation {
  restoreLedgerArchive(name: "acme", archive: "20261213T100000Z-clean-slate", confirmName: "acme") {
    ledger { name served nodeId }
    restored { id }
    archive { id kind }
    people
  }
}
```

- **`ledgerArchives`** shows, for each archive, who made it (`by`), what
  its books held (`entries`, an edited entry once; `accounts` open;
  `people` with access; `banks`, this server's bank connections then) and
  the `bytes` it takes.
- **`restoreLedgerArchive(name, archive, confirmName)`** puts an archive's
  books back:
  - The company's current books are archived first, as kind `restore`, so
    a restore can be undone by restoring that archive.
  - The archive's `.bean`, bank inbox and node key are current again. Its
    mesh comes back with them: `meshId`, `swarmTopic`, peers, relay and
    `auth.adminNodes`. Every other setting stays as it is now. The
    company's other servers never left those books, so they reconnect
    without being invited again.
  - **The people are the company's as they are now.** Anyone added or
    changed since the start-over is written into the restored books, with
    their user id and key. **Anyone in the archive who isn't a current
    person is revoked**, so a person removed since can't get back in. The
    label and fiscal year start are the current ones, and so are the app's
    dimensions: a dimension or value added since the start-over is written
    into the restored books; one they already hold is not written twice.
  - **The bank connections are the company's as they are now:** one
    removed since stays removed. Each one the archive had gets its mappings
    back. A mapping to an account the restored books don't have open is
    cleared, so nothing is imported to it. Each bank then fetches again
    from the start at its next sync. The restored inbox and books skip what
    they hold. A restore cut short whose banks are still to be brought in
    line waits, unserved, for Plaid to be on for the company again.
  - **Then the old mesh catches up.** The company's other servers that
    stayed on the old books send what they wrote since the start-over, and
    it counts: a person they revoked stays revoked for good, and a person
    they added can sign in. To keep the people as they are here, don't
    change people on those servers while the company is started over.
  - Refused, with nothing changed, as `startLedgerOver` is (`NAME_MISMATCH`,
    `INVALID_INPUT`, `NO_SUCH_LEDGER`, `START_OVER_UNDER_WAY`, and
    `BANKS_CONNECTED`, with `extensions.plaidOff: true`, or `BANKS_UNKNOWN`
    with Plaid off or the store unreadable), and:
    - `NO_SUCH_ARCHIVE`: no archive by that id.
    - `LEDGER_CONFLICT`: another company on this node now has the
      archive's mesh or node key.
    - `NOT_AN_ADMIN_NODE`: the archive's `auth.adminNodes` leave this
      server out, so no server would count the people it writes. Restore
      it on one of its admin nodes.
    - `INVALID_INPUT`: the archive's node key or `.bean` doesn't read, so
      its books couldn't start.
  - A restore stopped part-way is finished by the next boot or
    `restartLedger`, as a start-over is.
- **`ledgerArchiveFile(name, archive, form)`** gives an archive's books as
  a file: `AS_STORED`, the `.bean` exactly as archived (every record, with
  its signature), or `CLEAN`, a clean Beancount file like the company's
  own `/ledger.bean`, titled with the archive's label. (A journal left in
  an archive by a crash is in `CLEAN`, not in `AS_STORED`.) Listing and
  downloading wait while a start-over, restore or delete runs.
- **`deleteLedgerArchive(name, archive, confirmName)`** deletes an archive
  for good, and answers it as it was listed. `confirmName` must be the
  company's name. It is refused while a start-over or restore is
  unfinished.

#### Starting over and archives on the command line

`gl-node ledger` does all of this on the node's machine, and so does
`openledger company` on a server set up by the installer:

```bash
openledger company start-over acme --keep keep-accounts
openledger company archives acme
openledger company restore acme 20261213T100000Z-keep-accounts
openledger company archive-file acme 20261213T100000Z-keep-accounts --clean > old-books.bean
openledger company delete-archive acme 20261213T100000Z-keep-accounts
```

- **`--keep`** is `clean-slate`, `keep-accounts`, `fetch-again` or
  `drop-bank-accounts`: the API's `keep`, above.
- **`--remove-banks`** is `removeBanks: true`. Without it, an option that
  would remove the company's bank connections is refused, naming them. With
  `--keep fetch-again`, which keeps them, it is refused.
- **`start-over`, `restore` and `delete-archive` ask for the company's name**
  on a terminal. A script gives it with `--confirm acme`. With neither, the
  command does nothing and exits with code 2.
- **`archive-file`** writes the file to standard output: the `.bean` as
  stored, or a clean Beancount file with `--clean`.
- **A start-over can outlast `http.requestTimeoutSeconds`,** when it removes
  several banks, say. The command then says so, and the node goes on with it.
  `archives` answers once the node is done: a new archive means it went
  through. Without one, the node's log says why it didn't.

#### Naming a company's servers (`setPeerDetails`)

On the node endpoint, the operator says what this server calls a company's
peer and where that server's API is:

```graphql
mutation {
  setPeerDetails(name: "acme", nodeId: "<the peer's id>",
    peerName: "Miami office", webAddress: "https://ledger2.example.com") {
    nodeId name webAddress
  }
}
```

- **It shows in `meshPeers` at once,** with no restart. It is kept in the
  company's `ledger.json` as `p2p.peerDetails`.
- **Each server has its own names.** They are not sent to the others, so set
  them on each. A peer can't name itself: a compromised one could give an
  address that collects people's keys.
- **The two values replace what was there:** one left out is cleared.
- **`peerName`** is 1 to 100 characters, with no control or invisible
  characters. **`webAddress`** is `https://host` or `https://host:port` and
  nothing after it (`http` only for localhost).
- **Refused, with nothing written:** `NO_SUCH_LEDGER`; `NO_SUCH_PEER` (not
  one of the company's peers, or this server itself); `INVALID_INPUT` (a bad value, a `ledger.json`
  that does not load or is a link, or the `default` company, whose
  `p2p.peerDetails` you edit in the config file). `WRITE_FAILED`: the file
  could not be written.
- **Going back to 0.9.0 or older:** those releases refuse a `ledger.json` with
  `peerDetails`, and the company is not served. Clear every peer's details
  first: clearing the last one takes the key out. Then check each company's
  `ledger.json` (and the config file) and delete any `peerDetails` left, which
  a peer taken off the list by hand leaves behind.

### Edited and deleted entries

`editTransaction` changes an entry and `deleteTransactions` deletes some
(014). Any write or admin key may change any entry; a read key can't.

```graphql
mutation { editTransaction(txid: "…", input: { … }) { txid alreadyExisted } }
mutation { deleteTransactions(items: [{ txid: "…", excludeFromInbox: false }]) {
  txid ok code message currentTxid bankOutcome } }
```

- **`txid` is the entry's current version,** and an edit answers the new one.
  If someone changed the entry since you loaded it, you get `NOT_CURRENT`,
  with `currentTxid` beside the code: the version to load, or null if the
  entry was deleted.
- **`input` is the whole entry as it should be,** not a patch: a tag or a
  `ui-` key you leave out is gone.
- **What the API can't send is kept:** keys that aren't `ui-` (typed into the
  `.bean`, say), and a line's where its account and amount stay the same. A
  line sent back with the amount, cost and price the API showed keeps its cost
  date and its total price (`@@`), on another account too. The API shows
  neither.
- **`alreadyExisted: true` means nothing was written:** the edit changes
  nothing, or it was made already and is still the entry's last change, so a
  retry is safe.
- **`deleteTransactions` takes at most 100,** each deleted or refused on its
  own, in the order given.

| Code | When |
|---|---|
| `NO_SUCH_TRANSACTION` | no transaction has that txid |
| `NOT_CURRENT` | the entry was changed or deleted since |
| `NOT_EDITABLE` | the txid is a reversal |
| `BANK_LINE_CHANGED` | an edit of an entry from the bank feed changes its date, its `plaid-` link, or the bank's line, which stays first with its account and amount; or an edit puts a `plaid-` link on another entry |
| `BANK_NOT_CONNECTED` | a delete of an entry from the bank feed, on the server with the company's banks, where no bank maps the bank's account now: it couldn't go back to the inbox. Map the account again, or delete it with `excludeFromInbox` |
| `BREAKS_BALANCE_ASSERTION` | a `balance` in the `.bean` that is right now would no longer be. Its account and date are `assertionAccount` and `assertionDate`: beside `code` in an edit's error, and on each refused delete. One already wrong doesn't stop a change |
| `TOTAL_PRICE` | a line with a total price (`@@`, `Posting.totalPrice`) comes back priced with another amount or price, or twice; a line with a price is changed or added while a `@@` line is taken out; or a changed or new line repeats a `@@` line's price and cost. The API shows 110 USD for 100 EUR as it shows 110 USD for each, so the node can't tell which is meant. Keep a `@@` line exactly as it is, or delete the entry and enter it again |
| `ENTRY_DELETED` | `appendTransaction` with the very content of an entry deleted since, its `ui-id` included: a late retry |

`appendTransaction` with the content of an entry's old version answers
`NOT_CURRENT`, not `alreadyExisted: true`: that content isn't in the books.
Give each entry a `ui-id` of its own, and two that look alike are two entries.

An edit is also refused for whatever `appendTransaction` would refuse, such as
a date after an account closed. An entry from before the close can still be
corrected or deleted. A refused change writes nothing.

The books show each entry as it is now. A change removes nothing from the
`.bean`; it adds ordinary transactions, in one commit:

- **the reversal,** every line of the old version negated, on its date. Its
  `reverses-txid` names that version, `replaced-by-txid` the corrected entry
  (none for a delete), and `corrected-at` says when. A delete's has an
  `edit-order` too;
- for an edit, **the corrected entry,** whose `replaces-txid` names the
  version it was made from, and `edit-order` is its server's Lamport time.

The journal, the registers, the reports, `verify`'s `balance` assertions and
the download use the current version only. `transaction(txid)` still answers
an old one.

Any key can read what became of an entry:

```graphql
{ entryHistory(txid: "…") { entryId currentTxid versionCount
    versions { txid date narration postings { account amount { number currency } } }
    changes { kind from to byName at applied } }
  deletedEntries(limit: 50) { total entries {
    transaction { txid date payee narration } change { byName at } } } }
```

- **`entryId`,** on every `Transaction`, is the txid of the entry's first
  version, the same through every edit. `current` says whether that version is
  in the books.
- **`entryHistory` takes the txid of any version, or of a reversal,** so an
  old link finds the entry. `currentTxid` is null for a deleted one. It lists
  the latest 100 versions and the latest 100 changes, oldest first;
  `versionCount` counts every version.
- **`applied: false`** is a change that lost: two servers changed one version
  before they synced. An edit wins over a delete, and of two edits the later.
- **`at`** is by the clock of the server the change was made on, in UTC. The
  changes are listed by `edit-order`, whatever the clocks say.
- **`deletedEntries`** gives each entry as it was when it was deleted, and the
  delete, the latest first by `at`. `restoreTransactions` brings one back
  (*Restoring a deleted entry*, below).
- **`journal(includeCorrected: true)`** lists every record, an entry's old
  versions and reversals beside it where they share its date. `register` has
  no such argument: its balance would not be the books'.
- **`transactionAppended`** sends every record as it arrives, reversals too:
  take it as a sign to load again, not as a row to add.

#### Restoring a deleted entry

A write key brings deleted entries back, and voided ones (*Voiding an entry*,
below), since 0.11.0:

```graphql
mutation { restoreTransactions(txids: ["…"]) {
    txid ok code message currentTxid alreadyExisted } }
```

- **At most 100,** each restored or refused on its own, in the order given.
  `txids` name each entry by the txid of any of its versions.
- **A deleted entry comes back as it was when it was deleted,** with its own
  keys, costs and prices: the same entry (`entryId`), in a new version that
  `currentTxid` names. `enteredBy` and `enteredAt` are who restored it and
  when, and `entryHistory` lists a `RESTORED` change after the delete, whose
  `restores` is the version brought back.
- **A voided entry comes back as it was before the void.** It is named by
  its current version; an older txid answers `NOT_CURRENT`, with
  `currentTxid`. One voided and then deleted comes back voided, and a second
  restore, of that version, brings its amounts back.
- **In the books nothing is removed.** The new version names the version it
  brings back (`restores-txid`) and the delete it follows, so plain Beancount
  adds the entry up once.
- **It is checked as if it were entered now.** An account closed since
  refuses it (`ACCOUNT_CLOSED`), and so does a balance assertion it would
  break (`BREAKS_BALANCE_ASSERTION`).
- **`NOT_RESTORABLE`:** the entry is in the books and not voided.
  `currentTxid` says as which version.
- **A retry writes nothing** when it names the version the restore was made
  from: the one `deletedEntries` gives, or the voided one. While that restore
  is the entry's last change, the answer has `alreadyExisted: true`. With
  another version's txid, or the `entryId` of an entry edited before it was
  deleted, a retry is `NOT_RESTORABLE`, or `NOT_CURRENT` while the entry is
  voided. Either way nothing is written.
- **An entry from the bank feed** leaves the bank inbox again, from the
  waiting ones or from the ignored, on the server that holds the banks. If
  the bank changed the transaction while it waited, that change is not
  marked on the restored entry until the bank sends it again.
- **One the bank withdrew** says so in `deletedEntries`
  (`transaction { bankChange { kind } }` is `REMOVED`), on the server that
  holds the banks: ask before restoring money the bank says never moved.
  Restored all the same, the entry says `REMOVED` again.
- **Upgrade every server of the company first.** 0.10.0 counts a restored
  entry, but shows the change as `POSTED_AGAIN`, and a bank server on 0.10.0
  leaves the transaction in its inbox, where booking it answers
  `ALREADY_BOOKED`.

#### Voiding an entry

A write key voids entries, since 0.11.0: a cancelled cheque keeps its row and
its number, at zero.

```graphql
mutation { voidTransactions(txids: ["…"]) {
    txid ok code message currentTxid alreadyExisted } }
```

- **At most 100,** each voided or refused on its own, in the order given.
  `txids` are current versions.
- **The entry stays,** on its date, with its payee, narration, flag, tags,
  links and keys. Every line keeps its account and currency, with the amount
  at zero and no cost or price. `Transaction.voided` and
  `RegisterRow.voided` say so, and `entryHistory` lists a `VOIDED` change;
  the version before has the amounts.
- **Nothing counts it.** A voided entry is in `journal` and on its accounts'
  registers (its row repeats the balance before it), and in no balance or
  report: an account, a payee or a group
  whose only lines in the period are voided is absent, as with no lines.
  Its accounts still can't be closed before its date.
- **In the books it is an edit:** the old version reversed, and the one at
  zero added, with the key `voided`, which only the node writes. A version
  with the key and an amount isn't voided. The clean download has the entry
  at zero, without the key.
- **A voided entry is restored or deleted, not edited:** `editTransaction`
  and a second void answer `VOIDED`. `restoreTransactions` brings its amounts
  back, and it can then be edited.
- **`NOT_VOIDABLE`:** an entry from the bank feed. The bank says the money
  moved: delete it, and its transaction goes back to the bank inbox.
- **A retry writes nothing:** sent again with the version it voided, the
  answer has `alreadyExisted: true`.
- **Upgrade every server of the company first.** 0.10.0 shows a void as an
  edit, lists the entry's accounts in its reports at zero, and lets the
  entry be edited.

#### Several changes as one batch

A write key makes up to 100 changes as one, all or none, since 0.11.0:

```graphql
mutation { changeTransactions(changes: [
    { edit: { txid: "…", input: { … } } }, { void: "…" },
    { delete: { txid: "…", excludeFromInbox: false } }, { restore: "…" } ]) {
  alreadyExisted passedOver
  batch { id byName at changeCount undoable undoneBy
          changes { entryId kind from to applied canUndo } }
  refused { place txid code message currentTxid
            assertionAccount assertionDate notOpen { account openedOn } } } }
```

- **Each change is one of five:** `edit`, `void`, `delete` or `restore`, as
  `editTransaction`, `voidTransactions`, `deleteTransactions` and
  `restoreTransactions` take them, or `add`, a new entry as
  `appendTransaction` takes one. An entry is named once.
- **A new entry the books already have is passed over,** and its place is
  in `passedOver`. It is the same transaction when its date, payee,
  narration and lines agree (accounts, amounts by value, costs and prices),
  whatever its flag, tags, links and keys, and whoever entered it.
  - An entry edited, categorised or voided since it was entered still
    counts, by what it was. A deleted one doesn't: it can be entered again.
  - They are counted: a batch with two payments alike, into books that have
    one, enters one.
  - A new entry that is the same transaction as one another change of the
    batch names is refused (`INVALID_INPUT`).
  - Two servers that enter the same file before they sync both enter it.
- **The batch lists what it entered as `ADDED`** (`from` and `to` both the
  entry's first version), and its undo deletes them.
- **All or none.** If any change would be refused, nothing is written, and
  `refused` lists every one: its `place` in `changes` (from 0), its `txid`,
  and what its own call would answer, with `currentTxid`, and with
  `ACCOUNT_NOT_OPEN` on an edit the accounts to open (`notOpen`).
- **The balance assertions are checked on what the batch comes to,** so two
  edits that move an amount from one entry to another pass where either
  alone would not. A batch that breaks one, or doesn't fit in the ledger, is
  refused with `place` null, once no single change is refused.
- **A change that changes nothing is passed over,** not refused, and is not
  among the batch's changes: an edit to what the entry already is, or a
  change made already. With every change passed over, `batch` is null and
  `refused` is empty.
- **A retry writes nothing.** The same changes sent again answer the batch
  that made them, with `alreadyExisted: true`: every change made already was
  made from the txid sent by that one batch, and they are all it made. A
  delete of an entry already deleted as the version sent is passed over too,
  whoever deleted it; on its own it answers `NOT_CURRENT`.
- **The batch** is the records that carry its id, a key `batch` only the
  node writes. `transactionBatches(limit, offset)` lists batches, the latest
  first, with their `total`; `transactionBatch(id)` gives one; and
  `EntryChange.batchId` names the batch in an entry's history. `changes` are
  in the journal's order, the latest 100; one with `applied: false` lost to
  another server's change.
- **On other servers a batch arrives record by record,** so for a moment
  they show some of its changes and a smaller `changeCount`. Each change is
  whole, as any edit or delete.
- **`transactions(txids)`** reads up to 100 entries by txid in one call, each
  that very version, null for one not held: an edit sends the whole entry,
  and a register row doesn't carry its lines.
- **Upgrade every server of the company first.** On 0.10.0 the changes
  count, but no batch is listed, and an edit made there copies the `batch`
  key to the next version.

A write key undoes a batch, at any time:

```graphql
mutation { undoBatch(batchId: "…") { alreadyExisted
  batch { id undoes changeCount changes { entryId kind } }
  refused { txid code message currentTxid } } }
```

- **Each entry still as the batch left it goes back:** an edit by an edit
  back, a void and a delete by a restore, a restore of a deleted entry by a
  delete, a restore of a voided entry by its void. The delete says what the
  delete before the restore said, so an excluded bank transaction is among
  the ignored again.
- **An entry changed since is left as it is,** and listed in `refused`:
  `NOT_CURRENT`, with `txid` the entry's id and `currentTxid` its version
  now (null: deleted). `place` is always null here. Nobody's later work on
  this server is overwritten; a change made on another server at the same
  moment is settled as any two changes of one entry are.
- **The undo is a batch** (`batch`, whose `undoes` names the first), so it
  can be undone in its turn: the first batch's changes are then made again.
- **What is left to undo is made all or none.** If one of its changes is
  refused (`BREAKS_BALANCE_ASSERTION`, `ACCOUNT_CLOSED`,
  `BANK_NOT_CONNECTED`, …), nothing is undone, `batch` is null, and
  `refused` says why, with the entry's id.
- **Asked again, it writes nothing:** with nothing left to undo, the undo
  made before is answered, with `alreadyExisted: true`. A batch that was
  never undone and has nothing left as it left it answers `batch` null.
- **After an undo is undone,** the first batch's changes are in force again,
  made by that last batch. The first batch then has `undoneBy` null and
  `undoable` 0, and undoing it answers `batch` null: undo the last batch
  instead, the one whose `undoes` is the undo.
- **A batch says where it stands:** `undoable` is how many of its changes an
  undo would put back now, `canUndo` says it of each, and `undoneBy` names
  the latest batch that undid it and was not itself undone. Where two
  servers undid one batch before they synced, each undo holds part of what
  was put back. `EntryChange.undoesBatch` marks a change
  an undo made.
- **`NO_SUCH_BATCH`:** no record held says it is of that batch.

`closeAccount` looks at current versions only, so an entry dated 2062 by
mistake and then corrected doesn't keep its account open until then. The old
version and its reversal stay in the node's own file, dated after the `close`,
so `bean-check` on that file reports those two. The download has neither.

The reversal is what makes a change count: until it arrives, the old version
stands. One that isn't exactly the old version negated is an ordinary entry.
If two servers change one entry before they sync, every server settles on the
same version: an edit wins over a delete, and of two edits the one with the
higher `edit-order`. The next change to the entry names the version that lost
(`settles-txids`), so it doesn't come back. Nothing reverses the version that
lost, so Beancount reading the node's own file stays off for that entry; the
API and the download are right.

Only the node writes these keys, and the two of *Entries from the bank feed*
(`follows-txid`, `excluded-from-inbox`). An entry typed into the `.bean` with
one is refused, as one with `entered-by` is. So if a repair has you remove an
entry's `openledger-*` lines, remove these keys too, from the reversal and the
corrected entry both: as ordinary entries they add up to the same balances,
unless two servers had changed that entry at once.

`transactionAppended` sends every record as it arrives, reversals and old
versions included: take it as a sign to ask for the books again, not as a row
to add.

#### Entries from the bank feed

An entry booked from the bank inbox or by `syncBank` (one with a `plaid-`
link) is edited and deleted as any other, with three rules:

- **An edit keeps what the bank says:** the date, the `plaid-` link, and the
  bank's line, first, with its account and amount. The other lines, the payee
  and the narration may change: recategorize an entry `syncBank` booked to the
  suspense account, or split it. `Posting.bankLine` marks the bank's line.
  Anything else is refused (`BANK_LINE_CHANGED`).
- **A delete puts the bank transaction back in the bank inbox,** to be booked
  again, as the books had it: the date, the bank's line, the payee, the
  narration as the description; as the bank has it now when the bank changed
  it since (below). With `excludeFromInbox: true` it goes among the ignored
  instead (`ignoredBankTransactions`, once its account is mapped), where
  `restoreBankTransactions` can bring it back. `bankOutcome` says which:
  `IN_INBOX`, `EXCLUDED`, `WAITING_FOR_BANK_SERVER` from a server that holds
  no bank, or `REMOVED_BY_BANK` (below); null for any other entry.
- **Booked again, it is the same entry:** its `entryId` stays, and
  `entryHistory` lists the delete and then a `POSTED_AGAIN` change. The
  version booked names the version deleted (`replaces-txid`) and the delete
  it follows (`follows-txid`); a delete that excludes says so in its reversal
  (`excluded-from-inbox: "true"`).

An entry a bank row was **matched** to (018, *Matching a bank row to an
entry*) follows the same rules by its matched line, wherever that line is:
an edit keeps the line's account, amount and keys, and the entry's bank
links; its date is the entry's own, and may change. A delete puts the row
back as the bank sent it: the bank's date, description and payee, which
the line's keys hold.

Only the server with the company's banks has the inbox. A delete made on
another reaches it as any change does, and the bank transaction goes back
before that server's inbox is next read, booked from, ignored or restored.
Its bank account is found by the ledger account the bank's line is on, so one
whose mapping is gone waits until the account is mapped again. Where two bank
accounts are mapped to one ledger account, it goes to the first, by bank id
and then account id. Each delete puts its transaction back once, and two
servers' deletes of one version count as one: one Plaid removes from the inbox
after that doesn't come back. Booked again, it is as the inbox has it then,
Plaid's changes included.

**What the bank does after it is booked.** The bank may later send a booked
transaction with another date or amount, or withdraw it. The books never
change by themselves: the entry stays as it was booked, and
`Transaction.bankChange` says what the bank did. `kind` is `CHANGED`, with
the bank's `date` and `amount` now, or `REMOVED`; `heardAt` is when the
server with the banks heard it, at a `fetchBankTransactions` or a `syncBank`.
Only that server knows: elsewhere, and on an entry the bank did neither to,
it is null. It shows on the entry's current version, through edits, and on
its register rows (`RegisterRow.bankChange`), and goes once the bank sends
the transaction as the books have it again. `journal` and
`journalPage(bankChanged: true)` list those entries, and
`bankInbox { bankChanged }` counts them, for a note such as "3 posted
transactions changed at your bank". To follow the bank, delete the entry:

- **Changed:** its transaction goes back to the inbox as the bank has it now,
  and booked from there, the books take the bank's date and amount. It is
  still the same entry, with a `POSTED_AGAIN` change.
- **Removed:** `bankOutcome` is `REMOVED_BY_BANK`, and nothing goes back to
  the inbox, nor among the ignored. The delete isn't refused when no bank
  maps the account (`BANK_NOT_CONNECTED`): there is nothing to put back.

A delete from another server follows what the bank said once it reaches the
server with the banks, as long as that server heard it first. What it heard
is kept in the bank inbox's file (`bankChanges`); since 0.11.0 a withdrawal
stays there after the delete, for the deleted list and a restore, until the
bank sends the transaction again. 0.9.0 drops it when it
writes that file. Back on 0.10.0, a change is heard again the next time the
bank sends the transaction, but a withdrawal is not: the bank sends it once.
Delete such an entry and its transaction goes back to the inbox as booked;
ignore it there.

The bank's line is the entry's first line, as `syncBank` and the bank inbox
write it. An entry typed into the `.bean` with a `plaid-` link should have it
first too.

### Importing a Beancount file

A company moving in brings its books: the old app's file, or any Beancount
file. Since 0.11.0 a write key sends it, and nothing reaches the books until
a person has looked. The file waits in a **review list**, kept beside the
books on the server it was sent to (`imports/` in the company's folder). It
is not in the books, and the company's other servers don't have it.

```graphql
mutation { beginImport(name: "old.bean", source: "bean") }       # the import's id
mutation { addToImport(id: "…", part: 0, text: "…") }            # as many as it takes
mutation { finishImport(id: "…") { alreadyExisted refusedTotal
    refused { place line code message }
    notOpenTotal notOpen { account openedOn firstDate }
    import { id waiting approved skipped accounts leftOut { kind count } } } }
```

- **In parts.** A request is at most 2 MiB, so a file is sent in parts,
  joined in the order of their numbers exactly as sent: a cut may fall
  anywhere. A part sent again under its number replaces the one before. At
  most 1,000 parts, 32 MiB and 50,000 entries. An import begun and not
  finished is dropped after a day, or at once with `discardImport`.
- **So many at a time:** a company has at most 10 imports being sent and 50
  in its list. Past that, `beginImport` or `finishImport` answers
  `INVALID_INPUT`: approve or drop one.
- **What is taken:** the file's transactions, and the accounts it opens.
  Its balance assertions, prices, notes, closes, options and the rest are
  left out, and counted in `leftOut`: so a tag or key that a `pushtag` or
  `pushmeta` line would add is not added. An entry's own keys are kept,
  whatever they are called (only a client's are held to `ui-`); who entered
  it in the file is not: whoever approves it enters it. An account the file
  opens twice is opened once, on the earlier date.
- **All or none.** Every entry is judged as `appendTransaction` would judge
  it (its accounts on its date, its amounts, its size), with the file's own
  accounts open. If a line can't be read (`PARSE_ERROR`), or an entry
  couldn't be entered (an account nobody opens: `ACCOUNT_NOT_OPEN`),
  nothing is staged, the import is dropped, and `refused` lists the first
  100: an entry's or a line's with its line in the whole file. Mend the
  file and begin again.
- **A blank line ends an entry,** as does a comment at the margin, as in the
  node's own file: an indented line after one belongs to no entry, and is a
  `PARSE_ERROR`, not a posting left out without a word.
- **An account must be open by its entries' dates.** If the books opened it
  later than the file's first entry on it, those entries are
  `ACCOUNT_NOT_OPEN`. `notOpen` then lists every such account over the
  whole file, each once and by name (the first 500; `notOpenTotal` counts
  them all): its `account`, the books' first opening (`openedOn`; null:
  the books don't have it, and the file doesn't open it in time), and the
  file's first date on it (`firstDate`). Open each by that date
  (`openAccountEarlier` for one the books have, `openAccount` on
  `firstDate` for one they lack), then send the file again. An account
  opened that way keeps nothing of the file's own later `open` of it, its
  currencies included: to keep them, move that line in the file instead.
- **A bank's link is left off.** An entry in the file with a bank feed's
  link (`plaid-…`) or a bank statement's (`bankfile-…`) is imported without
  it, and `leftOut` counts the links left off the file's entries under
  `bank-link`. The entry is a plain one, edited,
  voided, deleted and undone as any other, on a server whose banks don't
  map its account too. Its other links stay. One case to know: a company
  started over with its banks kept (`FETCH_AGAIN`) has its bank's history
  in the bank inbox again, and an import of the old books' download
  doesn't take those transactions off it, since the feed knows a booked
  transaction by its link. Each such row is marked (`possibleDuplicate`,
  *Bank statements*) with the imported entry it looks like: ignore it
  there, not book it a second time.
- **A node's own file is refused** (`INVALID_INPUT`, with the line): it has
  every old version and reversal as entries of their own, which entered as
  plain entries would be counted twice. Send the clean download
  (*Downloading the books as a Beancount file*).
- **An entry the books already have is skipped:** the same date, payee,
  narration and lines, as `changeTransactions`' `add` judges it, copy for
  copy. The same file sent again while its import has entries waiting
  answers that import, with `alreadyExisted: true`; so does `finishImport`
  again for an import already staged, when its answer was lost.

The list is read with any key, and its entries approved or dropped with a
write key:

```graphql
{ stagedImports { id name byName at waiting approved skipped batches }
  stagedImport(id: "…") { entries(state: WAITING, limit: 100, offset: 0) {
      total entries { place line state txid
        entry { date payee narration postings { account amount { number currency } } } } } } }
mutation { approveImport(id: "…", entries: [0, 4]) {
    batchId entered refused { place code message }
    import { waiting approved skipped batches } } }
mutation { discardImport(id: "…", entries: [7]) { waiting } }
```

- **Where an entry stands is read from the books:** `APPROVED` while the
  entry it wrote is in them, edited or not; `WAITING` when it wrote none,
  or an undo of one of the import's approvals deleted the one it wrote;
  `SKIPPED` otherwise: for the entry the books have or had (below). So
  after an undo of its approval it waits again, and approving it again
  restores the entry the undo deleted, never a copy: undoing that undo
  then leaves the entry as it is, listed as changed since (`NOT_CURRENT`,
  with no place). Only the undo of the approval itself counts: an entry
  brought back after it (by undoing the undo, or by hand) and deleted
  again by an undo of that is `SKIPPED`, and restored by hand.
- **An import never writes back what a person deleted** (025): an entry
  the books have deleted counts as had, one for one, as one in them does.
  It is `SKIPPED`, its `txid` the version deleted, whether the import is
  new or the same file sent again, and whether the person deleted it before
  the import or after: an entry this import wrote and a person deleted, or
  one it was skipped for and deleted since, stays skipped. To have it back,
  restore it (*Restoring a deleted entry*). A person's own new entries are
  judged as before: one alike to a deleted entry is written. Each of the
  books' entries counts for one place of an import at most, and the
  entries an import wrote are its own: a file with two payments alike
  writes both into books with neither, and the other into books with one,
  approved together or one at a time.
- **`approveImport`** writes the entries at `entries` (their places, at most
  2,000) as one batch, all or none, with the accounts the file opens that
  the books lack. With no `entries` it takes the first 2,000 still waiting,
  by date and then by place: the same call again takes the next, until
  `waiting` is 0. The entries are entered by who approves. A refusal stops
  the whole approval: an entry's with its place in the import, and what
  they come to together (`BREAKS_BALANCE_ASSERTION`) with none. Each
  approval is checked against the books' balance assertions as the books
  then stand, so part of a file can break one that the whole file keeps.
- **One call at a time** changes a company's imports: an approval sent
  twice writes its entries once, and the second answers with no batch.
- **Each approval is a batch** (*Several changes as one batch*): the answer
  has its id (`batchId`; null when nothing was written) and how many
  entries it wrote or restored (`entered`), `transactionBatch` lists it,
  and the import lists its batches, the latest first. `undoBatch` deletes
  its entries; the accounts it opened stay.
- **`discardImport`** drops waiting entries from the list, or with no
  `entries` the whole import, one still being sent too. Nothing is written,
  and what was approved stays in the books.

#### Entries the app read: QuickBooks Online's exports

QuickBooks' *Journal* and *Transaction List* exports are read by the web
app, which knows their columns and maps their account names to the books'.
It sends entries, not a file, through the same calls and the same list
(017 unit 3):

```graphql
mutation { beginImport(name: "journal.csv", source: "quickbooks-journal") }
mutation($entries: [TransactionInput!]) {
  addToImport(id: "…", part: 0, entries: $entries) }
mutation { finishImport(id: "…") { refusedTotal refused { place code message }
    notOpenTotal notOpen { account openedOn firstDate }
    import { id source waiting approved skipped } } }
```

- **`source`** is `quickbooks-journal` or `quickbooks-transactions`. A part
  of such an import is `entries`, each as `appendTransaction` takes one, at
  most 5,000 a part; a `bean` import's part is `text`. The wrong one, both
  or neither is `INVALID_INPUT`.
- **A part is checked on the way in:** each entry's flag and keys as any
  client write (`ui-` keys only), and that it can be written as an entry
  at all: one with a name that is no account or no currency can't. One bad
  entry refuses the whole part, `INVALID_INPUT` (`INVALID_FLAG` for a
  flag), with the entry's `place` in the part beside the code, and nothing
  of the part is kept.
- **The entries follow one another** in the order of the parts' numbers.
  The same entries in the same order are the same import however the
  parts were cut, so the retry rule above holds.
- **From `finishImport` on it is the list above:** judged whole against the
  books, an entry they have skipped, a bank feed's link left off, 50,000
  entries at most, approved in batches and undone as one. An entry has its
  `place` and no `line`, in the list and in a refusal. Its tags and links
  are kept sorted, as the node writes them, and a payee with no narration
  has an empty one.
- **No accounts come with the entries.** Import the chart first (*Open Many
  Accounts in One Call*); `notOpen` lists what is missing or opened too
  late.

### Downloading the books as a Beancount file

`GET /ledgers/<name>/ledger.bean` answers a company's books as a clean
Beancount file, for an accountant or for Beancount's own tools (`bean-check`,
Fava). Any key the company accepts may download it, a read key included,
since it can already read every entry. It comes as an attachment named
`<name>.bean`:

```bash
curl -fsS -H "X-Api-Key: $GL_NODE_API_KEY" -OJ \
  https://ledger.example.com/ledgers/acme/ledger.bean
```

The `default` company's is also at `/ledger.bean` on the node itself. Behind
the installer's HTTPS proxy, which forwards `/ledgers/*`, use
`/ledgers/default/ledger.bean`.

It opens with two options for Beancount's tools, Fava's reports among them:

```beancount
option "title" "Acme Plumbing LLC"
option "operating_currency" "USD"
```

- **`title`** is the company's label, or its name without one. Set a label
  where servers know the company by different names, or each writes its own.
- **`operating_currency`** is a line per currency of the income and expense
  postings, the most used first. A posting at cost (a holding) doesn't count.
  Books with no income or expenses yet take the currencies their open
  accounts allow; with none, there is no such line.

The node itself doesn't read `option` lines, so a download can't be put back
as a node's `.bean` as it is.

It isn't the node's own file. It's made from the books as the node serves
them (nothing quarantined), in the same order, and:

- **with each entry as it is now:** no old versions, no reversals, no deleted
  entries (*Edited and deleted entries*, above);
- **without the node's envelope metadata** (the `openledger-*` keys:
  signatures, authors, Lamport times) or the keys of an edit or a delete;
- **with one `open` per account,** at its earliest date, allowing every
  currency any of its `open`s allowed, and carrying the account's current
  metadata (`updateAccount`'s), so an account opened earlier
  (`openAccountEarlier`) or with its metadata changed reads as one `open`;
- **with at most one `close` per account,** kept only when the account is
  closed now and nothing uses it after (a posting, a `note`, a `pad`, a
  `balance`): Beancount has no reopening, and a `close` with postings
  after it is one the ledger passes over;
- **with one `commodity` per currency,** the earliest;
- **without the access records** (who may use the API: not books), the
  account-metadata records (folded into the `open`s), or `document`
  directives (the files they name aren't in the download).

The label, the fiscal year start and the UI's records stay, as plain
Beancount `event`s. What `bean-check` may still refuse, because the books
hold it:

- a `balance` assertion that fails in the books (`verify` reports it):
  that's the check doing its job;
- a `pad` with no `balance` after it;
- a sale at cost that matches no lot Beancount holds (the node books costs
  without lots);
- a `note`, `pad` or `balance` on an account never opened, or dated before
  its `open` (only a file typed by hand, or a peer's, can hold one).

A cross-origin page can't read the file's name from `Content-Disposition`;
it names the file itself.
Downloading reads the books once, under the same rate limit and request
slots as `/graphql`. The full signed journal isn't downloadable; it's what
`openledger backup` keeps.

### Editing the `.bean` file by hand

**Editing a `.bean` file while the node that owns it is running is not
supported. Stop the node, edit the file, start it again.**

**Never edit an existing record. Append a reversing entry instead.** History is
append-only across the whole mesh: every peer holds the record the node wrote,
under its content id, with its signature. A line you change is a *different*
record (the content id covers the economic body) still carrying the *old*
signature, and no peer will ever accept it. Since T73, boot verifies the
signature of every record that carries an envelope — with this node's own key
for its own records, and with the author's key for everyone's once signing is
enabled — and a record that does not verify is **quarantined**: kept in the
file exactly as it is, kept out of the ledger, not served, not in any balance,
named in the boot banner as *"quarantined: signature does not verify — was this
record edited? (H-20)"*. To repair it, restore the original line from a peer's
copy of the ledger (or from the node's `.journal`/backup); then append a new
transaction that reverses the mistake. If no peer holds the original (a node
that ran with P2P off, or wrote the record while offline) and only an
`openledger-*` line was edited, delete that block's `openledger-*` lines instead:
the content id is unchanged, so the record is re-adopted as this node's own and
everything that names it resolves again. A record you **delete** from the file
is not gone either: peers re-supply it on the next anti-entropy round, because
the mesh keeps what it accepted. Adoption is one-way: the file is how records
get *into* this node, never how they leave it.

**What no peer could hold is not served.** A peer adopts a transaction only when
every parent it names is already in its ledger and the accounts it posts to are
open, on its date, for its currencies. A record this node holds that fails either
test — its parent was edited, deleted, restated or held as unparsable text; the
`open` it relies on was removed, or is dated after it; a posting whose amount was
deleted (a peer takes history only with every amount written) — would be refused
by every replica that lacks it, and so would everything this node writes afterwards. Boot
quarantines such records together with what descends from them, names each one
and why in the log (*"quarantining a ledger record no fresh replica could hold"*,
H-23), and keeps them in the file. On a mesh they come back when a peer holds
them: it re-supplies the missing parent and then them; a held record no peer
holds (written while offline, say) stays held until the node restarts or the
record is restored another way. On a node no peer
can help, restore the missing record from a backup, strip the `openledger-*`
lines as above, or add the missing `open` dated no later than the first
transaction on the account and listing its currencies, and restart — boot judges
the history after it has adopted what you typed, so an `open` that admits the
transactions frees them in that same boot. Restating a record in a different form
(a larger unit, a corrected body) gives it a new id, so what named the old id
stays held; restate the chain **on one node only** — type the record again
without its own `openledger-*` lines (an edited body under its old envelope is
held for its signature), and delete the `openledger-*` lines of each record that
descends from it, so each is re-adopted under its own id with parents that node
serves — or join nodes by bootstrap (§Mesh identity). Every other node adopts the
restated records from that one and must **not** restate: each node's log names
the same held records, but a second restatement is a second record that every
replica serves and counts. Once a node holds the restatement, its next boot says
the old block can be deleted (*"delete this block"*).

Three edits an editor makes by accident are caught the same way: a stray
dedent, a byte-order mark glued to a posting, or a stray word inside a
node-written transaction used to load the parsable head as a *shorter*
transaction (one posting, its counter-posting dropped). Such a block is now held
whole, as unparsable text, and written back byte-for-byte until you repair it.

That stop → edit → start path is the supported one, and this is what it does.
At boot, a directive that lacks `openledger-author` **or** `openledger-lamport`
was not written by a node, so it is treated as **operator input** rather than
history: it goes through the same checks a live hand edit goes through
(lifecycle, balance, body size, envelope keys), is stamped with this node's
author id, Lamport value and parents, is **signed with this node's key once the
key is loaded** — which happens before the startup compaction and before any
peer is served — and the startup compaction writes it to the file in canonical
form. From then on it replicates like any other local write. A hand-typed entry
the checks refuse is **quarantined**: kept in the file exactly as you wrote it,
kept out of the ledger, named in the boot banner with its reason, until you
repair it and restart (boot never drops what it read). The same rule adopts,
once, the envelope-less `open`/`close` lines a very old build wrote before it
stamped non-transaction directives.

The half-envelope cases follow from "lacks either": an entry with only an
`openledger-lamport` line is operator input — the lamport is not a clock value
this node issued, so it is re-stamped, this node's author is stamped, and any
`openledger-signature` on it is discarded (a signature under a fresh lamport
verifies nowhere). An entry with only an `openledger-author` line is re-stamped
the same way; if that author is **this node**, it is signed and replicates, and
if it names **another node** it is refused — quarantined at boot, dropped by a
live reconcile — because this node cannot sign for it, every signing peer
refuses it unsigned, and adopted it would become the parent of this node's next
write, so everything written after it would be refused too. Drop the author line
to adopt it as your own, or restore that node's complete signed record from a
peer's copy. A hand-typed `openledger-parents` line must name records this node
**serves**; one that names a parent that exists nowhere, or one held in the
quarantine (a quarantined record is never served), is refused, because a signed
record with a parent nobody can resolve orphans everything written after it. A
hand-typed `open` of an account that is already open is refused exactly as the
API refuses it. "Already open" is judged against what this node serves: when
its own `open` of the account is held (you edited it, say, so its signature no
longer verifies), a hand-typed `open` is adopted — at boot as well as under a
running node — and is the remedy the quarantine warning names. If a peer later
re-supplies the original `open`, the account carries both, which changes
nothing: a transaction may use any currency listed by any `open` dated on or
before it.

Fixing a node-written record **and** appending new lines in the same edit is
safe. Boot stamps your new lines' parents before it has checked the signatures
of the history under them, so the edited record (quarantined a moment later) can
be what they were first stamped against; the quarantine re-chooses the parents
of every line not yet signed from what survives, and refuses — as written — a
new line that can no longer stand without the quarantined record (one whose
hand-typed parent it was, or a transaction on an account only it opened). The
new lines' `openledger-lamport` is stamped only after every signature has been
checked, so an edited lamport line can no longer lift them above a value the
mesh accepts. And a
node that **enables signing over a history it wrote unsigned** finds that
history quarantined at the first signing boot; delete the `openledger-*` lines
from those blocks to re-adopt them as this node's own, signed, operator input.
If the mesh ran with signing off, other nodes hold copies of those records too,
and each would re-adopt them under its own key if it applied the same remedy —
the records would then carry a different author on each node. Apply the remedy
on **one** node (the one that wrote them), and on every other node delete those
blocks instead; the peers re-supply the re-signed copies.

An edit that changes a node-written record **and** removes one of its
`openledger-*` lines is not refused as an edit: without its full envelope the
record is operator input, so it is adopted as a **new** record beside the
original (which peers still hold and re-supply). To correct a record, append a
reversing entry; never edit the record itself.

A node that signs is always its key. Its author id — the `openledger-author` it
writes — is the node key's public half, the same value its P2P endpoint id would
be, whether or not P2P is enabled. So a single signing node can join a mesh
later by turning P2P on, and its history verifies as it is. Builds before T80
set the author only when P2P booted, so a node that signed with P2P off wrote
`openledger-author: "local"` over a real signature; this build re-attributes
every such record whose signature verifies under the node's own key (the
signature does not cover the author, so it stays valid), logs it once, and the
next compaction writes the real author. Nothing to do by hand. A `"local"` record
whose signature does **not** verify as this node's is quarantined like any
edited record.

The node treats its ledger file as something it writes, and a persist is a
full-file atomic rewrite. Two mechanisms make a concurrent hand edit *less*
likely to be lost, and neither of them makes it safe:

- **A `<ledgerPath>.lock` sidecar.** The node takes an exclusive lock on it at
  startup, so a second `gl-node` pointed at the same file fails closed with a
  message naming it. This excludes other **node processes**, not editors — your
  text editor knows nothing about it.
- **Adopt-before-persist.** The node records a hash of the exact text it last
  wrote or read. Before any write it re-reads the file, and on a mismatch it
  reconciles the hand edit *in* before performing the write that would otherwise
  have erased it unseen.

Adopt-before-persist is a **mitigation, not a lock**, and it says so at the call
site: an edit that lands between the hash check and the atomic rename is still
lost, and so is one made by an editor that replaces the file's inode rather than
writing through it. There is no window in which concurrent editing is correct —
only a window that is now smaller.

**There is no setting that turns adoption off, and there never was.** This
README used to say adoption required `"externalFileEdits": "enabled"`; that
setting gated the 250 ms file watcher and nothing else, so an operator who set
the documented opt-out — which was also the default — got no control at all.
The key is gone (a config that still carries it is refused at boot, by name,
with the replacement spelled out), and what it really gated is now
`watchLedgerFile`.

Adoption itself is not configurable, on purpose. Adopt-before-persist runs
*inside* the write that is about to replace the whole file, so "off" could not
mean "ignore the edit" — only "destroy it silently", which is the bug the
mechanism exists to fix. Refusing the write instead would wedge every write on
a node whose file was edited at all. Both readings also strand the quarantine:
a record the node refused at boot, or a block it could not parse, is held
verbatim and leaves only by being repaired **in the file** and re-read by this
same path.

So `watchLedgerFile: false` (the default) does not mean hand edits are ignored.
It means they are adopted at the node's next full rewrite rather than within
250 ms, and that the node does not read the ledger file four times a second to
find out.

When an edit is adopted it is treated exactly as a local API write by the same
operator, because that is the authority it carries — same machine, same file,
same trust boundary:

- Entries are canonicalized and re-ordered the way boot orders them, so where
  you pasted something in the file does not change the result.
- An entry with no signature is signed as this node's own before the first
  persist, so it replicates like any other local write. Two exceptions: an entry
  that carries a **full** envelope (author, lamport and signature) is adopted
  untouched if its signature verifies and refused if it does not (it came from
  a peer, or it was edited), and an entry *without* a full envelope whose
  author names a different node is refused (signing it here would produce a
  signature that verifies nowhere, and unsigned it would orphan every later
  write). A signature on a half envelope is discarded and a new one made, as
  described under the stop → edit → start path above.
- Entries that fail validation are dropped, each logged with its content id and
  the reason, before the canonical rewrite removes them from the file — and that
  rewrite runs even when *every* entry in the edit was refused, so a refused
  line does not linger on disk to be loaded raw at the next boot. (At boot the
  same refusal quarantines instead of dropping; see above.) An entry with a
  full envelope is history, not a typed line, and is kept when boot would keep
  it: one over a limit peers hold history to or over the 1 MiB body cap, one the
  accounts do not admit, and one whose parent this node does not serve are held
  in the quarantine and written back, as at boot. One refusal is the running
  node's alone: a full envelope whose lamport would move this node's clock by
  more than 2^32 in one step (the adoption ratchet, `LAMPORT_ADVANCE`) is refused
  and dropped by the rewrite, while boot loads the same bytes as history — to
  keep such a record, stop the node, put it back in the file and start it (the
  refusal's log line says so). A line this node adopts
  from the file is not offered to peers until the rewrite that spells it
  canonically has succeeded, so a failed rewrite followed by a restart (which
  stamps the line again) never leaves the mesh holding two envelopes for it.
- A file that no longer **parses** blocks writes until a human fixes it, rather
  than being canonicalized on top of a half-saved edit. The refusal records
  nothing about the broken file — not its hash, not its size — so every later
  write re-reads it and refuses again until it is repaired; a broken file is
  never mistaken for "what the node last read" and then overwritten. A line the
  parser cannot read *in full* counts as not parsing: trailing tokens it does
  not understand are refused, naming the text it could not read, rather than
  being dropped so that the shorter line left over is adopted and written back
  in place of what you typed. Comments and trailing whitespace are still fine
  everywhere they were before.
- Removing or renaming the `.bean` under a running node does not lose anything:
  the next write recreates it from memory with every directive in it, and a
  failed write never replaces what is in memory with a file that lacks a record
  the node already wrote. That includes a backup copied over the live file, and
  lines you added by hand once the node has stamped them — at startup, or as
  soon as a running node adopts them — whether or not signing is enabled. A
  line the node has stamped is its record: deleting it from the file does not
  retract it (append a reversing entry). A backup taken before the node
  rewrote your hand-added lines keeps the envelope the node gave them, not a
  fresh one, and when that envelope names a record the backup does not hold,
  the node keeps memory and rewrites both rather than install a ledger whose
  records name a parent it lacks.
- The 64 MiB limit applies to the file as the node writes it. Hand-typed
  directives gain an envelope of several hundred bytes each, so a file just
  under the limit can grow past it; boot then warns, and **every write fails**
  until the file is made smaller — refused before staging, with no reload, so
  the node stays responsive (the compaction the node attempts at startup and at
  shutdown is refused the same way, without a reload). Stop the node, shrink the file, restart. Near the
  limit, a mutation whose record would
  not fit is refused before anything changes (`RESOURCE_LIMIT_EXCEEDED`,
  "refused before staging"), and a peer's batch that would not fit is deferred
  and that peer paused for `p2p.antiEntropySupplyBackoffSeconds`. What
  shrinking can mean on a mesh is limited: records you delete from the file
  come back from peers (they keep what they accepted), so only comments and
  hand lines the node has not yet adopted really go away. The lasting remedy
  is to start a new ledger — carry the closing balances forward as opening
  entries in a fresh `.bean` under a new `meshId` for every node, and keep the
  old file read-only as the archive of the years it covers.

### The commit journal (`<ledgerPath>.journal`)

Between full rewrites the node appends each write to a sidecar,
`<ledgerPath>.journal`, and folds it back into the `.bean` at startup, at
shutdown and on the next full rewrite. You normally never see it; these are the
cases where you might:

- **It must be the node's own file.** The journal, the `.lock` and the key file
  must be regular files (not a FIFO, directory or symlink), owned by the uid the
  node runs as, with a single hard link; the lock and key must be `0600`, and a
  journal writable by group or other is refused (one merely readable by others
  loads with a warning and is compacted away). The node appends only to a
  journal with no group or other permission bits (0600 or stricter). A FIFO,
  directory or dangling symlink at the `.bean` or the journal refuses boot.
- **A `.bean` that is a symbolic link** you created as the node's user is
  followed: the node reads, journals, locks and rewrites at the link's target,
  so the journal, `.lock` and temporary files sit beside the target and the
  link is kept (a ledger on another volume works). A link owned by any other
  user refuses boot — otherwise whoever can write the ledger's directory could
  point it at any file the node's user owns and have it overwritten. For the
  same reason the link must sit in a directory owned by the node's user that
  group and others cannot write (not `/tmp`, not a shared directory, and on
  macOS not one whose access control list lets another account add or remove
  entries — `ls -le` shows it, `chmod -a` removes that entry; macOS's own
  `deny delete` on the home folders is fine), and it is followed **one link
  deep**: a link to another link refuses boot. A data directory created under a
  group-writable umask (002, mode 0775) is refused with its mode named;
  `chmod g-w,o-w <directory>` fixes it. The checks and the follow are made
  through one open handle on the link's directory, and the path the node then
  uses must be the file the link names in the directory it names, so swapping
  a directory above the link cannot redirect the node while it starts. After
  that the node works at the target by path: whoever can write a directory
  above the TARGET controls the ledger, as for any `.bean`. A directory in the
  path may itself be a link. If the ledger was converted to a link
  after an unclean stop, its journal is still beside the link, where the node
  no longer looks: boot refuses and names it. Move it beside the target (as
  `<target>.journal`), or put the ledger back, start the node once so it folds
  the journal in, stop it cleanly, and then make the link. The link is resolved
  once, when the node starts: turning the path into a link while it runs is
  not followed (a recovery after a failed write refuses it, and rolls that
  write back) — stop the node first. If you did not, the node's next write
  rewrites the file at the path, replacing your link with a regular file, and
  the file the link pointed to stops receiving writes: stop the node, move
  the path's file where the link pointed, and make the link again.
- **A `.bean` missing beside a journal refuses boot** rather than starting an
  empty ledger with the journal's writes on top.
- **A torn final record** — a crash mid-append — is dropped with a warning. On
  some filesystems the crashed record reads back at full length but with zeros
  (XFS) or old disk contents (ext4 `data=writeback`); a final record that fails
  its checksum is treated the same way, unless another record follows inside it
  — an intact one, or a torn one behind a record whose own bytes still verify
  (a damaged length field on a record that was acknowledged), which refuses
  boot instead. A final record damaged on disk after its write succeeded looks
  torn too: it is dropped loudly, and on a single node that has no peer to
  re-supply it, the sidecar below is where it is. The same applies to a journal whose recovery reload after a failed write
  could not read the files. The journal is kept as
  `<ledgerPath>.journal.torn-<unix-seconds>` instead of being deleted. No boot
  reads it; inspect it, then remove it.
- **Reserved names.** `<ledgerPath>.tmp` and `<ledgerPath>.tmp.<pid>.<16 hex
  digits>` are the node's temporary files; a stale one is deleted at startup. Do
  not name your own files that way. Anything else, `ledger.bean.tmp.backup`
  included, is left alone.
- **Damage anywhere else refuses boot**, naming the byte offset. It cannot be a
  crash, so the node will not guess which records to keep.
- **The per-record checksum is unkeyed.** It catches bit rot and accidents, not
  tampering: anyone who can write the journal can rewrite a record and its
  checksum together. The ownership and mode rules above are what protect it.
- **"Error but durable."** If a full rewrite installs the new `.bean` and then
  cannot delete the old journal (a sticky directory, a journal owned by someone
  else, an immutable attribute), the write is **reported as failed but is on
  disk**, and the node's reload shows it. Before retrying a failed mutation,
  look for it (`journal`, or `transaction(txid:)` if you have the id) — a blind
  retry can book it twice.
- **A failed write may already have been seen by a peer.** Between staging a
  write and the reload that follows a failed commit, a peer can fetch it. A
  retry of the same entry has the same content id (the body is the same) but a
  new lamport, parents and signature, and every node keeps whichever envelope
  it got first. Balances and membership still agree everywhere; only that
  record's parents, and so the head sets, differ between the nodes that took
  one copy and those that took the other. It is the same property as two
  nodes entering the same body independently.

---

## Docker

### Build

```bash
docker build -t openledger .
```

The base images are pinned by digest as well as tag, and the release build runs
`--locked`, so the same source commit produces the same image with the same
dependency versions. Refresh a pin deliberately, in its own commit; the exact
`docker manifest inspect` commands are in the `Dockerfile`.

### Run

The container binds `0.0.0.0` inside its own network namespace — that is how a
container is reachable at all — so the config below carries everything a
non-loopback bind requires, and the **published** port is pinned to the host's
loopback interface:

```bash
# Create a config file for Docker. A public bind needs auth, terminated TLS
# and a Host allowlist; the node refuses to start without them.
cat > docker-config.json <<'JSON'
{
  "ledgerPath": "/data/ledger.bean",
  "bindAddress": "0.0.0.0",
  "graphiql": false,
  "allowedHosts": ["localhost"],
  "tls": { "mode": "terminated" },
  "auth": { "enabled": true, "apiKey": "" }
}
JSON

# The image runs as uid 1000 (`glnode`). Create the data directory yourself
# and hand it to that uid first: if `docker run` has to create it, it is
# created root-owned and the node cannot write its ledger. (Docker Desktop on
# macOS/Windows maps ownership for you; the `chown` is for a Linux host.)
mkdir -p data
sudo chown 1000:1000 data

# Run with persistent data. The key comes from the environment, not the file.
docker run -d \
  -p 127.0.0.1:4000:4000 \
  -e GL_NODE_API_KEY="$(openssl rand -hex 32)" \
  -v $(pwd)/data:/data \
  -v $(pwd)/docker-config.json:/data/gl-node.config.json:ro \
  openledger
```

`-p 127.0.0.1:4000:4000` rather than `-p 4000:4000`: the plain form publishes on
every host interface, and since `tls.mode` is `"terminated"` while nothing here
terminates TLS, that would serve the writable GraphQL API — API key and all — as
plaintext to anything that can route to the host. Put a real TLS terminator in
front and point it at the loopback port; only the terminator gets a public
listener, and its address then belongs in `trustedProxies`.

GraphiQL is off: it is refused outright on a public node. Query the node
with `curl` and the `X-Api-Key` header as shown under [Using Auth](#using-auth),
or run a second loopback-bound node for interactive exploration.

**One node per ledger file.** A node takes an exclusive lock on a
`<ledgerPath>.lock` sidecar at startup, so pointing two containers at the same
data volume makes the second one exit with an error naming the file. That is
the exclusivity check working: two nodes sharing one `.bean` each rewrite the
whole file and silently discard the other's directives. Give every node its own
volume.

### Multi-node stack

`deploy/docker-compose.yml` brings up three nodes on one bridge network that
**replicate with each other**, over direct addresses on that network, with
nothing going to n0. Prepare the mesh once, then start it:

```bash
deploy/mesh-init.sh
docker compose -f deploy/docker-compose.yml up -d    # or docker-compose
```

`mesh-init.sh` creates `deploy/.env` with a fresh API key per node (if it does
not exist), picks a new `meshId` and topic, asks each node for its EndpointId
(`gl-node --node-id`, which creates the node's key in its volume and starts
nothing), and writes `deploy/mesh/node-{0,1,2}.json`: `relayMode: "custom"`
without a relay, `listenPort` 4433, and each peer's id and address
(`node-1:4433`, …). Both `deploy/.env` and `deploy/mesh/` are gitignored —
they belong to this installation.

**A stack that already holds history** keeps its records verifying only under
the `meshId` they were signed with, so the script refuses to pick a fresh one
when any node's volume holds a ledger. Stacks from before `mesh-init.sh` signed
under `openledger/docker-dev`: run `MESH_ID=openledger/docker-dev
deploy/mesh-init.sh`, keeping the volumes. Only for a new mesh with no history
to keep: `down -v`, delete `deploy/mesh/`, run it again.

**More companies on the stack.** With it up, `deploy/mesh-init.sh --ledger
acme` adds ledger `acme` to all three nodes, in a mesh of its own: a fresh
`meshId` and topic, signing and P2P on, a UDP port of its own (the next above
the ports the nodes' ledgers use, the same on every node; `LEDGER_PORT=` to
choose), and each other node's id and address. Each node makes the ledger's
key as it adds it (`gl-node ledger add`); once every id is known, each node's
`ledger.json` gets its peers and the ledger restarts with them. If a node
refuses, the ledger is taken off the nodes it had reached (moved to
`.removed/` in that node's `ledgersDir`). Clients use
`http://127.0.0.1:4000/ledgers/acme/graphql`
(and `:4001`, `:4002`); people are added with `docker compose -f
deploy/docker-compose.yml exec node-0 gl-node user --ledger acme add …`.

One shared API key would mean compromising any single node grants write access
to all of them, and rotating it is an all-or-nothing outage; the placeholders in
`deploy/.env.example` are too short to boot, so a stack started with them fails
instead of coming up with a guessable credential. Ports are published on
`127.0.0.1` only, for the reason above; the file's header comment covers the TLS
terminator and `trustedProxies` decisions for a real deployment, and
`docs/OPERATIONS.md` how nodes on different machines find each other (*Running
a relay*).

---

## Running Tests

```bash
# Everything a change must pass before it is committed: fmt, clippy, the revert
# specs' anchors, the git guard's cases, all tests
scripts/gate.sh

# Prove a test catches the bug its fix closes (see CLAUDE.md, "Revert checks")
scripts/revert_check.sh scripts/revert_specs/h01_l23.json

# The gl-node binary itself, end to end on loopback (part of the gate); with
# GL_NODE_PREVIOUS_BINARY set, also an upgrade and rollback from that binary
cargo test -p gl-node --test shipped_binary
GL_NODE_PREVIOUS_BINARY=/path/to/old/gl-node cargo test --release -p gl-node --test shipped_binary

# Build and check a release of the committed tree (docs/RELEASE.md)
scripts/release.sh

# Run the full workspace suite
cargo test --workspace

# Run a specific crate's tests
cargo test -p ledger
cargo test -p p2p
cargo test -p security
cargo test -p gl-node

# Run a specific test by name
cargo test -p ledger -- ct9_

# Check formatting + linting
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

---

## Project Structure

```
openledger-v2/
├── Cargo.toml                # Workspace root
├── Dockerfile                # Multi-stage Docker build
├── gl-node.config.json       # Minimal local config (edit or replace)
├── deploy/                   # Docker Compose stack; gl-node.production.json, the production template
├── scripts/                  # gate.sh, revert checks, smoke test, upgrade rehearsal, release.sh
├── docs/                     # OPERATIONS.md, RELEASE.md, Format v2 design
│   └── audits/               # Security audit reports (latest: SECURITY_AUDIT_0927.md) and their task trackers
├── crates/
│   ├── gl-node/              # HTTP server (Axum + GraphQL)
│   │   ├── src/main.rs       # Entrypoint, boot, graceful shutdown
│   │   ├── src/config.rs     # Config loader + validation
│   │   ├── src/graphql/      # GraphQL schema (queries, mutations, subscriptions)
│   │   ├── src/auth.rs       # API key middleware
│   │   └── src/health.rs     # GET /health handler
│   ├── ledger/               # Core accounting engine
│   │   ├── src/parse.rs      # Beancount parser
│   │   ├── src/serialize.rs  # Canonical serializer (I7 round-trip)
│   │   ├── src/dag.rs        # Content-addressed DAG (G-Set CRDT)
│   │   ├── src/validate.rs   # I1–I3, I9 validation + account state
│   │   ├── src/service/      # LedgerService, one module per concern:
│   │   │   ├── mod.rs        #   the struct and its re-exports
│   │   │   ├── boot.rs       #   boot and operator input
│   │   │   ├── verify.rs     #   signature pass, served-set rule
│   │   │   ├── quarantine.rs #   held records, closure, copy chooser
│   │   │   ├── authoring.rs  #   this node's writes, envelope stamping
│   │   │   ├── commit.rs     #   two-phase commit, compaction
│   │   │   ├── recovery.rs   #   failed-commit recovery, reload
│   │   │   ├── reconcile.rs  #   live hand-edit reconcile
│   │   │   ├── remote.rs     #   directives from peers
│   │   │   ├── access.rs     #   accessors, served views
│   │   │   ├── lamport.rs, envelope.rs, resource_limits.rs,
│   │   │   │   blocks.rs, file_io.rs, error.rs  # shared rules and I/O
│   │   │   └── tests/        #   unit tests, one file per concern
│   │   ├── src/hash.rs       # SHA-256 content hashing (I5)
│   │   ├── src/verify.rs     # DAG integrity verification
│   │   ├── src/read_model.rs # Reports (trial balance, balance sheet, etc.)
│   │   ├── src/checkpoint.rs # DAG checkpointing
│   │   └── src/file_watcher.rs # External edit detection
│   ├── p2p/                  # Peer-to-peer sync (Iroh)
│   │   ├── src/gossip.rs     # Gossip announcements
│   │   ├── src/anti_entropy.rs # Head exchange protocol
│   │   └── src/union_merge.rs  # CRDT merge logic
│   └── security/             # Signing + verification
│       └── src/signing.rs    # Ed25519 signing provider
└── testfixtures/             # Beancount fixture files for tests
```

---

## Double-Entry Accounting Quick Reference

Every transaction must have postings that sum to zero. The sign convention:

| Account Type | Normal Balance | Increase | Decrease | In Beancount |
|-------------|---------------|----------|----------|--------------|
| **Assets** | Debit | `+100` | `-100` | Positive = increase |
| **Expenses** | Debit | `+50` | `-50` | Positive = increase |
| **Income** | Credit | `-1000` | `+1000` | Negative = increase |
| **Equity** | Credit | `-500` | `+500` | Negative = increase |
| **Liabilities** | Credit | `-200` | `+200` | Negative = increase |

**Example:** You earn $5000 salary and deposit it:
```
Assets:Cash         +5000 USD    ← asset increases (debit)
Income:Salary       -5000 USD    ← income increases (credit)
                    ─────────
                    Sum = 0  ✓
```

---

## License

See repository for license terms.
