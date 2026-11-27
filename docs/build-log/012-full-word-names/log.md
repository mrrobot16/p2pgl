# Log: no single-letter names in the Rust code

Status: done: units 1–5 (5617759), unit 6, the abbreviation check (8e37f3d).

One entry per commit-sized unit, newest last, written when the unit is ready
to commit. The commit hash is filled in once the maintainer has committed.

## 2026-11-24 — Unit 1: `security`, `xtask`, the shell scripts

- **What changed:** no single-letter name is left in `security` or `xtask`
  (clippy's `min_ident_chars`, generics exempt), and their abbreviations are
  spelled out:
  - `security/src/signing.rs`: `SignableMessage.content_id` is
    `content_identifier`, `NoopSignatureProvider` is
    `DisabledSignatureProvider`, `public_key_hex()` is
    `public_key_hexadecimal()`, `SignatureVersion::V3`/`V4` are
    `VersionThree`/`VersionFour`, `HexDecodeError` is
    `HexadecimalDecodeError`; their uses in `gl-node`, `p2p` and `ledger`
    follow (those names only). `mesh_id` → `mesh_identifier`, `SIG_PREFIX`
    → `SIGNATURE_PREFIX`, `sig`/`pk`/`msg`/`rng`/`txn`/`txid` locals
    spelled out, the error closures' `e` → `error`, `fmt`'s `f` →
    `formatter`; tests renamed where their names held an abbreviation. The
    signed formats' strings (`openledger-sig-v3`, `txid`, `directiveId`)
    are unchanged.
  - `xtask`: `Spec` → `Specification`, `args`/`arg` → `arguments`/`argument`,
    `dir` → `directory`, `sync_tree` → `synchronize_tree`, `ok` flags named
    for what they hold, `rss_kib`/`mib` → `resident_kibibytes`/`mebibytes`,
    `pid` → `process_identifier`, `ids` → `node_identifiers`, `(a, b)` →
    `(node_a, node_b)`, `hex` → `hexadecimal`, `p2p` → `peer_to_peer`,
    `udp`/`tcp` → `datagram`/`stream`; the `--p2p` flag, the measurement's
    JSON keys and every printed message are unchanged.
  - Shell: `s` → `state`/`status`, `f` → `settings_file`, `for i` →
    `attempt`/`number`, `jq`'s `$q` → `$query`, and the one-line `awk`
    programs' `s`/`n`/`a` → `total`/`count`/`field_count`/`parts`
    (`gate.sh`, `install.sh`, `mesh-init.sh`, `rehearse_backup.sh`,
    `rehearse_join.sh`, `release.sh`). Each script passes `bash -n`; the
    changed `jq` and `awk` lines were run on sample input.
- **Gate:** `scripts/gate.sh` — 1,782 passed, 0 failed, 0 ignored; its fmt
  step failed on lines the longer names made too long in `p2p` and
  `gl-node`, fixed with `cargo fmt --all` and checked with `gate.sh
  --quick`.
- **Revert checks:** `tooling.json` X-R1–X-R6 — 6 of 6 bite (X-R1's filter
  follows its renamed test).
- **Verifier and review:** the verifier's gate passed (1,782) and its revert
  checks bite; the review found nothing Important. Fixed from its nits: the
  usage line keeps `[args]` (printed text is unchanged), the disabled
  provider's test message names it, and a comment divider is back to 80
  columns.
- **Departures from the plan:** abbreviations in `security` and `xtask` were
  spelled out before the maintainer narrowed 012 to single letters; kept
  (intent.md decision 2). The git guard keeps its names (decision 5).
- **Commit:** 5617759 (with units 2–5)

## 2026-11-25 — Units 2–5: `gl-node`, `p2p`, `ledger`, enforcement

Units 1–5 are one change: unit 1 was not committed on its own, and the
later units rename names it introduced uses of.

- **What changed:** no single-letter name and no listed abbreviation is left
  in `gl-node`, `p2p` or `ledger` (generics and lifetimes aside):
  - Abbreviations spelled out in every name the code defines: `id` →
    `identifier`, `txn`/`txid` → `transaction`/`transaction_identifier`,
    `dir` → `directory`, `config` → `configuration`, `max`/`min` →
    `maximum`/`minimum`, `len` → `length`, `ctx` → `context`, `svc` →
    `service`, `err` → `error`, `tx`/`rx` → `sender`/`receiver`, `auth` →
    `authentication`, `sync` → `synchronize`, `p2p`/`udp`/`tcp`/`ipv4`
    spelled out, and the rest of the list in intent.md. Two collisions were
    named by hand: `BankBooking.txid` is `entry_identifier`, `PlaidEnv` is
    `PlaidNodeEnvironment`.
  - Single letters named from their type and use: `d` → the directive's
    kind (`transaction`, `open`, …), `e` → `error` or `entry`, `(a, b)` in
    sorts → `(first, second)`, `(k, v)` → `(key, value)`, `c`/`b` over
    characters and bytes → `character`/`byte`, mesh tests' `a`, `b`, `c` →
    `node_a`, `node_b`, `node_c`, `fmt`'s `f` → `formatter`; `const N` →
    `FULL_READ_EVERY`.
  - Found later by hand and in review: `P2pConfig` had become
    `P2Configuration` (now `PeerToPeerConfiguration`); `recv`, `amt`, `env`,
    `acked`, `feb`, `crypto_ledger` and `checked_mul_pow10` were spelled
    out; the generic `Fut` (renamed `Future`, which hid the trait) is back.
  - Comments that name a renamed item follow it (528 lines, names in
    backticks only), except a name that is also an outside name (one that
    occurs as a string in the code, such as `alg` or `head_txids`), text
    inside quotes, and the two `///` lines that become GraphQL descriptions
    (`MAX_REPORTED_ERRORS`, `MAX_LISTED_QUARANTINED`), so the schemas stay
    as they are. The trackers (`docs/audits/OUTSTANDING_TASKS*.md`) follow
    the renamed tests and functions they cite.
  - Kept: module and file names, the `p2p` crate, acronyms (`url`, `http`,
    `json`, `cbor`, `dag`), names from std, serde, iroh and trait methods
    (`cmp`, `partial_cmp`, `open_bi`), tracing log keys (`content_id =`),
    and every comment and message that does not name a renamed item.
- **Outside names pinned:** 42 `#[serde(rename)]` in `gl-node` (config
  keys, Plaid, the bank inbox, invites, JWK fields) and 25 in `p2p`
  (`protocol.rs`: the wire's `v`, `id`, `ids`, `head_txids`,
  `directive_ids` on `WireMessage`, `WireFrameV2` and `WireFrameV2Ref`);
  37 `#[graphql(name)]` added or merged into an existing `#[graphql]`
  attribute (async-graphql reads only the first). The committed schemas
  are byte for byte unchanged; a list of every serde name in every file,
  taken at HEAD and after, is identical.
- **Enforcement:** `clippy.toml` clears clippy's default exceptions
  (`allowed-idents-below-min-chars = []`) and `[workspace.lints.clippy]`
  denies `min_ident_chars`; CLAUDE.md *Conventions* states the rule.
- **Gate:** `scripts/gate.sh` on the final tree — 1,782 passed, 0 failed,
  0 ignored (the same count). The verifier's run had 1,781 and one failure,
  `graphql::bank_inbox::tests::mapping_booking_and_ignoring_each_write_a_line`,
  which passed 3 of 3 alone: it is flaky at HEAD too (its log check looks
  for `12.34` and finds it in a timestamp such as `15:49:12.344855Z`), and
  is left for its own fix.
- **Found by the gate:** the first full run failed 15 tests in `p2p` and
  `gl-node`: the wire names `id`, `ids`, `head_txids` and `directive_ids`
  had been renamed, because the pinning pass read struct fields and enum
  variants but not the fields of struct variants. Pinned; the serde-name
  comparison above was added to catch any other.
- **Revert checks:** `--check-all` — 462 checks in 19 files, every anchor
  once. All 182 checks whose spec text changed bite (audit_0927 12,
  bank_inbox 17, boot_load_history 5, h01_l23 4, installer 11, join 4,
  ledgers 24, list_accounts 1, node_logs 5, peer_discovery 7, plaid 63,
  residuals 3, secret_store 3, shipped_binary 1, tooling 1, users 21);
  PL-R8's `new` text had its byte literals mangled (`b'-'` → `byte'-'`)
  and did not compile until repaired. web_ui_api WU-R1–R3 bite.
- **The lint bites, by hand** (revert checks run tests, not clippy): a
  `let x = 1;` in `security` fails `cargo clippy -- -D warnings` with
  `min_ident_chars`; a generic `fn probe<T>(value: T) -> T` passes.
- **Departures from the plan:** rust-analyzer's rename was dropped after it
  renamed some definitions without their uses; renames were made in bulk
  and checked by the compiler, single letters by region with a check that
  the new name was not already in the region. `cargo xtask names` (the
  abbreviation check in the gate) is not built: a reintroduced abbreviation
  is caught only in review for now.
- **Found in review: code only Linux or Windows compiles.** The gate runs
  on macOS, so the bulk rename never saw `#[cfg(target_os = "linux")]` and
  `#[cfg(not(unix))]` code and renamed std names there as text:
  `as_ptr` → `as_pointer` (a Linux-only test helper in `journal.rs`, which
  would have failed CI on `ubuntu-latest`), `to_path_buf`, `is_err` and
  `Err` (`journal.rs`, `p2p_service.rs`, non-unix). Restored, and checked
  with CI's own `cargo clippy --workspace --all-targets --locked -- -D
  warnings` in a `rust:1.97.1` Linux container: passes. The same check for
  `x86_64-pc-windows-gnu` fails on one unused variable, `link_directory` in
  `journal.rs`, which is unused on Windows at HEAD too; left as it is.
- **Found in review: two revert checks no longer compiled**, so they did not
  bite: BI-R27 (`SYNC` → `SYNCHRONIZE`) and PL-R90 (`CallerId` →
  `CallerIdentifier`). Their spec text had not changed, so the run of
  changed checks missed them. Fixed; both bite. A scan of every check's
  `new` text finds no other name the code lacks (the rest are std names or
  names the revert introduces on purpose).
- **Verifier and review:** the verifier's gate had the flaky failure above
  and nothing else; `--check-all`, PL-R8, X-R1, NL-R24 and WU-R1–R3 bite;
  the lint bites and a generic passes (by hand, file restored); the `p2p`
  wire tests pass. The review's two Important findings are the two
  above. It found sound: string literals (only `#[serde(default = …)]`
  paths and one test message changed), the signed bytes in `signing.rs`,
  every serde and tracing outside name, GraphQL attributes, and no edit
  that is not a rename or a pin.
- **Commit:** 5617759

## 2026-11-25 — Unit 6: `cargo xtask names`, the abbreviation check

- **What changed:** `cargo xtask names` (`xtask/src/names.rs`) parses every
  `.rs` file under `crates/` and `xtask/` with `syn` (already in the lock;
  `proc-macro2`'s `span-locations` for line and column) and refuses a name
  the code defines that holds a listed abbreviation, with the word to write
  instead. It reads functions, methods, parameters, every binding (`let`,
  `for`, `match`, `if let`, closures), fields, variants, types, traits,
  constants, statics and `use … as` aliases, in all code, so code behind a
  `#[cfg]` this machine does not build is read too. Not read: module and
  file names, the items of a trait impl (`fn cmp` in `impl Ord`), generic
  parameters, macro bodies, comments and strings. The list is the rename's,
  with `amt`, `acked`, `crypto`, `div`, `mul`, `pow`, `jan`, `feb` added.
- **The gate** runs it after the anchors (`== names`), in `--quick` too.
- **What it found:** 33 names the rename had left, which the Perl scans and
  the review missed: locals the region renamer had refused because the new
  name was in the region as a path or a field (`content_id` beside
  `LedgerService::content_identifier`, `mesh_id`, `svc`, `txn`, `src`),
  the `jan10` dates of two test modules, and `pow`/`div` in `wide.rs`
  (`divide_by_power_of_ten`, `TEN_TO_THE_19`). All renamed; the renamer now
  lets a path or field of the new name pass. The tests
  `m46_…_keep_every_acknowledged_record` and `ten_to_the_21_…` were renamed,
  and the trackers that cite them follow.
- **Tests and revert checks:** six tests in `names.rs`; X-R7 (bindings not
  read), X-R8 (CamelCase read as one word), X-R9 (a number hides an
  abbreviation) and X-R10 (trait-impl items checked) bite, 4 of 4. By hand:
  a `let txn = 1;` added to `security` fails `cargo xtask names` at its line
  (`write transaction`); the file was restored.
- **Gate:** `scripts/gate.sh` — fmt, clippy, anchors, names, guard ok; 1,790
  passed, 0 failed, 0 ignored (1,782, the seven tests in `names.rs`, and
  `captured_lines_carry_no_time` from the separate log-capture fix).
- **Commit:** 8e37f3d
