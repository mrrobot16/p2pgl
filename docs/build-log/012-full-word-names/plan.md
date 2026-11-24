# Plan: full-word names in the Rust code (from intent.md, 2026-11-24)

## How each rename is made

- **By hand, one function at a time,** reading what the name holds: `d` in
  `Directive::Event(d)` becomes `event`, not `directive`; `e` becomes `error`
  or `entry`; `a`, `b`, `c` in mesh tests become `node_a`, `node_b`,
  `node_c`. No blind search-and-replace across files.
- **Outside names pinned.** A field or variant that serde, async-graphql or
  a file format names gets the old name as an attribute before its Rust name
  changes: `#[serde(rename = "ledgersDir")]`, `#[graphql(name = "txid")]`.
  `rename_all` already derives most outside names; a renamed field under it
  gets an explicit `rename` with the old spelling. Hashed, signed, wire and
  `.bean` names are string literals or pinned variants and do not move.
- **Doc comments** that name a renamed item follow it. Doc comments on GraphQL
  items are the schema's descriptions: where one names a renamed Rust item,
  the schema files change in that description only (`cargo xtask schema`),
  never in a type, field or argument name.
- **Revert specs** (`scripts/revert_specs/*.json`): every `old`/`new` anchor
  and every test-name filter in `runs` follows the code in the same unit.
  The gate checks anchors (`--check-all`), not filters: a renamed test whose
  filter is not updated would silently stop the check biting, so each unit
  re-runs the revert checks of the files it touched.
- **Living documents** that cite a renamed test or item (README, OPERATIONS,
  trackers, build-log plans) follow it; dated audit reports and past
  `log.md` entries do not.

## Order of work

Each unit is commit-sized, passes `scripts/gate.sh`, and leaves the test
count and the committed GraphQL schema unchanged, descriptions apart.

0. **011 unit 1 first:** `docs/api/schema.graphql`, `docs/api/node-schema.graphql`
   and their tests.
1. **`security`, `xtask`, the shell scripts** (`for i`, `s=`) — small; the
   procedure is proven here.
2. **`gl-node`** — the crate with the outside names: config keys, GraphQL,
   bank inbox and invite files.
3. **`p2p` src** — `protocol.rs`'s wire names pinned.
4. **`p2p` tests** — `convergence.rs`, `m50_wire.rs` hold most of the
   single letters (test nodes).
5. **`ledger` src** — model, parse, serialize, DAG, read model, service.
6. **`ledger` tests.**
7. **Enforcement:**
   - `clippy.toml` with `allowed-idents-below-min-chars` naming only the
     generic letters in use, and `min_ident_chars = "deny"` in
     `[workspace.lints.clippy]`;
   - `cargo xtask names`: a Rust check of the names the code defines against
     a list of abbreviations (the ones removed here, plus the UI repo's
     list), with the accepted terms of art listed beside it; `gate.sh` runs
     it;
   - CLAUDE.md, *Conventions*: names are full words.

## Risks

- **An outside name changes by accident** — a GraphQL field, a config key,
  a wire variant. Caught by the schema test, the config tests and the wire
  tests (`m50_wire`, `format_v2`), and checked by reading every attribute
  added.
- **A revert check stops biting** when its test is renamed and its filter is
  not: each unit re-runs the revert checks of the files it touched.
- **Size:** thousands of edits in signing, merge, parse and serialize code.
  Units are per crate so a reviewer reads renames only; the reviewer agent
  is asked to look for any change that is not a rename.
- **Merge pain** for work in flight: none today; nothing else starts until
  the units are committed.

## Alternatives rejected

- **A scripted rename across the workspace** (sed or an LSP bulk rename):
  fast, but it cannot choose `event` over `directive`, and it renames outside
  names too.
- **Only new code follows the rule:** the existing names are what make the
  code hard to read.

## Proof

- Per unit: the gate, the same test count, the schema test, and the revert
  checks of the touched files.
- Unit 7: revert checks that bite — a reintroduced single-letter binding
  fails clippy, a reintroduced `txn` fails `cargo xtask names`, an accepted
  term (`url`) passes.
- Docs: CLAUDE.md; CHANGELOG *Changed*: none for users (internal names
  only), one line noting the convention for contributors.
