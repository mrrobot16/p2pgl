# Intent: full-word names in the Rust code

Status: draft (2026-11-24; decisions from the maintainer the same day).

## Problem

The code is hard to read in places: 772 names are a single letter (`d` for a
directive, `e` for an error or an entry, `a`, `b`, `c` for nodes in tests),
and about 2,000 names are built from abbreviations (`svc`, `dir`, `txn`,
`ctx`, `err`, `msg`, `buf`, `id`, `max`, …). Counted on 2026-11-24 with
clippy's `min_ident_chars` and a scan of the names the code defines. The new
UI repo already forbids both; this repo should read the same way.

## Proposed outcome

- Every name this code defines — variables, parameters, closure and pattern
  bindings, loop variables, functions, fields, types, consts, modules, test
  names — is a full English word or phrase.
- Behaviour is unchanged: no operator, client, file or other node can tell.
- The gate keeps it that way: a new single-letter name or a listed
  abbreviation fails it.

## Who it is for

Whoever reads or changes this code: the maintainer, reviewers, auditors, and
Claude.

## Constraints

- **Nothing outside changes.** Config keys (`ledgersDir`), GraphQL fields,
  types and arguments (`txid`, `LedgerInfo`), CLI flags, environment
  variables, metadata keys, the `.bean` format, the wire format and what is
  hashed or signed keep their names: the Rust name changes and the outside
  name is pinned with `#[serde(rename)]`, `#[graphql(name)]` or the string
  it already is.
- No test changes what it checks; revert checks keep biting.
- Dated audit reports are records and are not edited; living documents
  (README, OPERATIONS, CHANGELOG entries to come, trackers, revert specs)
  follow the new names.

## How we will know it worked

- `scripts/gate.sh` passes after every unit, with the same number of tests.
- The committed GraphQL schemas (011 unit 1) keep every type, field and
  argument name through every unit; only descriptions may change.
- At the end: clippy's `min_ident_chars` is on in the workspace, the
  abbreviation check is in the gate, both find nothing, and a revert check
  shows each one catching a reintroduced name.

## Decisions

Made (maintainer, 2026-11-24):

1. **Single letters go**, except generic type parameters (`T`, `K`, `F`, …)
   and lifetimes (`'a`), which stay.
2. **Abbreviations go**, including the common ones: `id` → identifier,
   `config` → configuration, `max`/`min` → maximum/minimum, `len` → length,
   `app` → application, `auth` → authentication (or authorization, where
   that is meant), `info` → information, `init` → initialize, `sync` →
   synchronize. So `txid` becomes `transaction_identifier` in Rust; the
   GraphQL field stays `txid`.
3. **Outside names are pinned, not changed** (constraint above).
4. **011's schema file and its test come first**, so a renamed field cannot
   change the API unnoticed.

Kept as they are: acronyms and terms of art (`url`, `http`, `tls`, `ip`,
`dns`, `quic`, `alpn`, `cors`, `api`, `cli`, `json`, `cbor`, `dag`, `uuid`,
`sha256`, `hex`, `csv`, `usd`, `p2p`), product and crate names (`openledger`,
`gl_node`, `iroh`, `plaid`, `graphql`, `beancount`), the finding and task ids
that start test names (`t80_`, `m53_`), and names that come from outside the
code (std's `len()`, `fmt`, `cmp`, `eq`; iroh's `EndpointId`; trait methods
whose names the trait fixes).
