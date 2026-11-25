# Plan: no single-letter or abbreviated names in the Rust code (from intent.md, 2026-11-24)

## How each rename is made

- **Abbreviations by rust-analyzer's rename**, driven from a list: each name
  the code defines (function, type, field, variant, constant, binding,
  parameter, test) whose snake_case or CamelCase segments hold a listed
  abbreviation gets the segment spelled out (`ledgers_dir` →
  `ledgers_directory`, `MAX_RECORD_BYTES` → `MAXIMUM_RECORD_BYTES`,
  `TransactionId` → `TransactionIdentifier`). rust-analyzer renames every
  reference, across crates, and no string or comment; it refuses a name
  that is not the code's own (std, serde, iroh, a trait method), which
  stays.
- **Single letters by hand:** a name is drafted from the binding's type and
  use, every draft is read, then applied the same way. `d` in
  `Directive::Event(d)` becomes `event`, `e` becomes `error` or `entry`, `a`,
  `b`, `c` in mesh tests become `node_a`, `node_b`, `node_c`.
- **A new name must not already be in scope**: checked before each rename,
  so no binding starts to shadow or be shadowed by another.
- **Outside names pinned first:** before a field, variant, resolver or
  resolver argument that serde or async-graphql names is renamed, it gets
  its old outside name as an attribute (`#[serde(rename = "ledgersDir")]`,
  `#[graphql(name = "txid")]`). The schema test (011 unit 1) catches any
  GraphQL change; the config, invite and inbox tests catch serde ones
  (`deny_unknown_fields` makes a missed one fail to load).
- **Not renamed:** module and file names, the `p2p` crate, acronyms other
  than `p2p`/`udp`/`tcp` (`url`, `http`, `json`, `cbor`, `dag`, …), and
  string literals.
- **Doc comments** that name a renamed item follow it.
- **Revert specs** (`scripts/revert_specs/*.json`): every `old`/`new` anchor
  and every test-name filter in `runs` follows the code in the same unit;
  each unit re-runs the revert checks of the files it touched.
- **Living documents** that cite a renamed test or item follow it; dated
  audit reports and past `log.md` entries do not.

## Order of work

Each unit is commit-sized, passes `scripts/gate.sh`, and leaves the test
count and the committed GraphQL schemas unchanged.

0. **011 unit 1 first:** the published schemas and their tests (done).
1. **`security`, `xtask`, the shell scripts' single letters** (done).
2. **`gl-node`:** abbreviations (about 1,100 names defined), then its 115
   single letters. The crate with most outside names: config keys,
   GraphQL, the bank inbox, invites, Plaid's API.
3. **`p2p`:** abbreviations (about 510), then 304 single letters;
   `protocol.rs`'s wire names pinned.
4. **`ledger`:** abbreviations (about 650), then 342 single letters.
5. **Enforcement:** `clippy.toml` with `allowed-idents-below-min-chars`
   naming only the generic letters in use and `min_ident_chars = "deny"` in
   `[workspace.lints.clippy]`; `cargo xtask names`, a check of the names the
   code defines against the abbreviation list, run by `gate.sh`; revert
   checks for both; CLAUDE.md *Conventions*.

A unit may split in two (abbreviations, then single letters) if it is too
large to review as one.

## Risks

- **An outside name changes by accident:** the attribute is added before
  the rename; the schema, config, invite, inbox and wire tests catch a miss.
- **Debug output changes:** `{:?}` of a renamed struct prints the new field
  names, in logs only; no test or tool reads them.
- **A revert check stops biting** when its test is renamed and its filter is
  not: each unit re-runs the revert checks of the files it touched.
- **A rename that is not only a rename:** units are per crate, and the
  reviewer agent looks for any change that is not a rename or a pin.

## Alternatives rejected

- **Text search-and-replace:** it cannot tell a name from a string, a
  comment or another crate's item of the same spelling.
- **Only new code follows the rule:** the existing names are what make the
  code hard to read.

## Proof

- Per unit: the gate, the same test count, the schema test, and the revert
  checks of the touched files.
- Unit 5: revert checks that bite — a reintroduced single-letter binding
  fails clippy, a reintroduced `txn` fails `cargo xtask names`, a generic
  `T` and an accepted acronym (`url`) pass.
- Docs: CLAUDE.md; CHANGELOG: nothing for users (internal names only).
