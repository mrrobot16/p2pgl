# Plan: start-over's banks named in the refusal (from intent.md, 2026-12-30)

Status: approved (2026-12-30).

## Files that change
- `crates/gl-node/src/ledger_admin.rs`: `Refusal`, the three places that
  refuse with `BANKS_CONNECTED`, `with_banks_removed`, the descriptions of
  `startLedgerOver`, `restoreLedgerArchive`, `removeLedger` and
  `LedgerArchive.kind`, and their tests.
- `crates/gl-node/src/ledger_cli.rs`: the `--remove-banks` hint.
- `docs/api/node-schema.graphql` (regenerated), `docs/api/curl/node.md`,
  README (*Adding and removing ledgers while the node runs*, *Starting a
  company over*, *Restoring, downloading and deleting an archive*), CHANGELOG
  (*Added*), `scripts/revert_specs/start_over.json`.
- Bookkeeping: 023's log gets unit 3's hash (0025f06), and the index's
  rows for 023 (done) and 024.

## How it is built (one unit)
- **`Refusal` gains `banks: Option<BanksHeld>`**, with
  `enum BanksHeld { Named(Vec<String>), PlaidOff }`, set by
  `refused_for_banks(message, banks)` and none from `refused`.
  `into_error` sets `code` as now, then `banks` (a list of strings) or
  `plaidOff: true`. `with_banks_removed` keeps it; `logged` logs the
  code and message as now.
- **The three places:**
  - `start_over`, without `removeBanks`: `Named(bank_names(connections))`,
    the names its message already gives.
  - `banks_of` (start-over and restore), Plaid not running for the
    company: `PlaidOff`.
  - `refuse_with_banks` (`removeLedger`, and a start-over's *a bank
    connected meanwhile*): `Named` from the company's Plaid service's
    `connections()` when it has one, `PlaidOff` when it hasn't. A
    `connections()` that fails, or lists none, leaves `banks` out: the
    refusal still comes, as now, from the count.
- **`plaidOff` means** that no Plaid service runs for the company on this
  server: `plaid.enabled` off, or, for `removeLedger`, a company that
  isn't served. Either way the names can't be read without it and the
  same call can't succeed. The descriptions say so.
- **The command line:** `graphql_errors` stays as it is. Before
  `explained`, ledger_cli asks the answer whether an error is
  `BANKS_CONNECTED` with `extensions.banks` and without `plaidOff`, and
  passes that to `explained`, which gives the hint from it, not from the
  words `removeBanks: true`. *As built:* only to a start-over run without
  `--remove-banks`: one run with it can still be refused for a bank
  connected meanwhile, whose message holds neither word the hint explains
  (the review).
- **`LedgerArchive.kind`'s description** lists the five values; the
  schema file is regenerated (its test checks it).

## Risks
- **Small, and no replication, boot, signature or file-format change.**
  A refusal only gains extensions; the message and code are as before, so
  a 0.11.0 UI and the UI's generated client are unchanged.
- **The command line against a 0.11.0 node** gives no hint, as that node
  sends no extension. The command line and the node it talks to are one
  install, so this comes only with a node left on 0.11.0 by hand; the
  message still names `removeBanks: true`.
- **Riskiest step: `refuse_with_banks`.** It runs with the company's Plaid
  service closed. `connections()` reads the store under its own lock and
  doesn't look at `closed`, so it answers there; its test runs a removal
  during a connect.

## Alternatives rejected
- **A code of its own for Plaid off** (`PLAID_OFF`): a 0.11.0 reader
  branching on `BANKS_CONNECTED` would miss it. Kept as decided.
- **Item ids beside the names** (decided against): `removedBanks` gives
  strings, and the UI asked for names.
- **The names with Plaid off, from the store's item ids:** they can be
  listed without the key, but an item id means nothing to a person; the
  UI shows the message as it is there.

## Proof
- Tests, each extended where it already refuses:
  - `a_start_over_removes_the_banks_only_when_told_and_archives_their_mappings`:
    `extensions.banks` is `["First Platypus Bank"]`, no `plaidOff`.
  - The start-over and restore refusals with a token stored and Plaid off:
    `plaidOff: true`, no `banks`.
  - `a_ledger_with_connected_banks_is_not_removed` (Plaid off):
    `plaidOff: true`; `a_removal_waits_for_a_connect_and_reopens_on_refusal`
    (Plaid on): `banks` names the bank.
  - New: `a_refusal_after_banks_were_removed_keeps_what_it_names`
    (`with_banks_removed` on a `Named` refusal).
  - `a_refusal_says_what_to_do_on_the_command_line`: the hint comes for
    an answer with `banks`, whatever its words; not with `plaidOff`, nor
    for a reworded message holding `removeBanks: true` without the
    extension.
- Revert checks (`start_over.json`): SO-R57 start-over's names left out;
  SO-R58 `banks_of`'s `plaidOff` left out; SO-R59 `refuse_with_banks`
  without names; SO-R60 `refuse_with_banks` without `plaidOff`; SO-R61
  `with_banks_removed` dropping it; SO-R62 the command line back on the
  message's words.
- Docs: README's three sections name the extensions; CHANGELOG *Added*;
  `docs/api/curl/node.md`'s start-over refusal.
