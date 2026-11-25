# Intent: no single-letter or abbreviated names in the Rust code

Status: draft (2026-11-24; scope settled the same day: single letters and
abbreviations, every crate).

## Problem

The code is hard to read in places: 772 names are a single letter (`d` for a
directive, `e` for an error or an entry, `a`, `b`, `c` for nodes in tests,
`i` for anything counted), and about 2,300 names the code defines are built
from abbreviations (`id`, `svc`, `dir`, `txn`, `ctx`, `max`, `config`, …).
Counted on 2026-11-24 with clippy's `min_ident_chars` (generic type
parameters exempt) and a scan of defined names. The new UI repo already
forbids both; this repo should read the same way.

## Proposed outcome

- No name this code defines — a variable, parameter, closure or pattern
  binding, loop variable, field, function, type or constant — is a single
  letter or an abbreviation.
- Behaviour is unchanged: no operator, client, file or other node can tell.
- The gate keeps it that way: clippy refuses a new single-letter name, and
  a check refuses a listed abbreviation.

## Who it is for

Whoever reads or changes this code: the maintainer, reviewers, auditors, and
Claude.

## Constraints

- Nothing outside changes: config keys, GraphQL names, CLI flags, metadata
  keys, files on disk, the `.bean`, wire and signed formats. A renamed field,
  variant or resolver that serde or async-graphql names keeps its old
  outside name with `#[serde(rename)]` or `#[graphql(name)]`.
- No test changes what it checks; revert checks keep biting.
- Dated audit reports are records and are not edited; living documents
  (README, OPERATIONS, trackers, revert specs) follow a renamed test.

## How we will know it worked

- `scripts/gate.sh` passes after every unit, with the same number of tests.
- The committed GraphQL schemas (011 unit 1) are unchanged.
- At the end: clippy's `min_ident_chars` is on in the workspace, an
  abbreviation check is in the gate, both find nothing, and revert checks
  show each catching a reintroduced name.

## Decisions

Made (maintainer, 2026-11-24):

1. **Single letters go**, except generic type parameters (`T`, `K`, `F`, …)
   and lifetimes (`'a`), which stay.
2. **Abbreviations go too**, in every crate (*settled* after narrowing to
   single letters once): `id` → identifier, `txn` → transaction, `ctx` →
   context, `dir` → directory, `svc` → service, `max`/`min` →
   maximum/minimum, `config` → configuration, `err` → error, `tx`/`rx` →
   sender/receiver, `len` → length, `app` → application, `auth` →
   authentication, `info` → information, `init` → initialize, `sync` →
   synchronize, `noop` → disabled, `hex` → hexadecimal, `v3`/`v4` →
   version three/four, `p2p`/`udp`/`tcp` → peer to peer/datagram/stream.
   Kept: other acronyms (`url`, `http`, `json`, `cbor`, `dag`, `api`, …),
   the `p2p` crate name, module and file names, and names from outside the
   code (std, serde, iroh, trait methods).
3. **Names only:** comments, doc text and messages keep their wording,
   except where they name a renamed item.
4. **011's schema file and its test come first**, so a renamed field cannot
   change the API unnoticed.
5. **Shell scripts:** their single-letter variables go in unit 1; nothing
   more. The git guard (`.claude/hooks/guard_git.sh`) keeps its names: it
   enforces who commits, and its revert checks pin its text.
