# Log: start-over's banks named in the refusal

## 2026-12-30 — The banks named, Plaid off said, and the archive's kinds

- **What changed:** every `BANKS_CONNECTED` refusal names the banks in
  `extensions.banks` (each bank's name, or its item id, as `removedBanks`
  does) or says `extensions.plaidOff: true` where no Plaid service runs
  for the company on this server; the code and the message are as
  before. `gl-node ledger start-over` gives its `--remove-banks` hint
  from the extension. `LedgerArchive.kind`'s description lists its five
  values. Files: `crates/gl-node/src/ledger_admin.rs` (`Refusal.banks`,
  `BanksHeld`, `refused_for_banks`, `banks_held_by`; `into_error` sets
  the extension; `with_banks_removed` keeps it; the three refusing
  places; the descriptions of `removeLedger`, `startLedgerOver` and
  `LedgerArchive.kind`; five tests extended, one new),
  `crates/gl-node/src/ledger_cli.rs` (`refusal_of`, `banks_removable`;
  its refusal test rewritten around answers), `start_over.rs` (the
  archive's `kind`), `docs/api/node-schema.graphql` (regenerated,
  descriptions only), README (*Adding and removing ledgers while the
  node runs*, *Starting a company over*, *Restoring, downloading and
  deleting an archive*), CHANGELOG, `docs/api/curl/node.md`.
- **Bookkeeping:** 023's log has unit 3's hash (0025f06), and the index
  shows 023 done.
- **Gate:** `scripts/gate.sh` after the review's fixes and the race's:
  2,129 passed, 0 failed, 0 ignored. The one before them failed in the
  race below.
- **Revert checks:** `scripts/revert_specs/start_over.json`: SO-R57 to
  SO-R62 new, SO-R54 re-anchored on `explained`'s new signature; 7 of 7
  bite, each by a failing test. `--check-all`: 1,505 checks, every
  anchor once. After the review: SO-R62 re-anchored, SO-R63 new;
  8 of 8 bite (SO-R54, SO-R57 to SO-R63), each by a failing test;
  `--check-all` 1,506 checks, every anchor once.
- **Departures from the plan:** the `--remove-banks` hint comes only to a
  start-over run without it (SO-R63), after the review; `plan.md` says so
  under *As built*.
- **Review** (one read of the diff, no build): no high or moderate
  finding. Applied: (low) the hint to a start-over that passed
  `--remove-banks` already, refused for a bank connected meanwhile, whose
  message holds neither word the hint explains, now left out; (low)
  `restoreLedgerArchive`'s description and README *Restoring…* name
  `plaidOff`, as the plan said; (nit) two `Bug-catch` lines rewrapped;
  (nit) a service listing no connection gives no `banks: []`. Left: the
  `plaidOff` wording for a company mid-restart, already covered by *no
  Plaid service runs*.
- **A test's race, found and fixed:** the first gate failed in 014's
  `servers_settle_corrections_alike` (2,128 passed, 1 failed). A's answer
  held the delete in `deletedEntries` but not in `journal` or
  `entryHistory`: each field reads the books apart, and the delete landed
  between them, while the test waited on `deletedEntries` alone. It now
  waits for all three. Nothing of 024 is in that path.
- **Commit:** e008111 (on 0025f06)
