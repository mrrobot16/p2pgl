# Log: gl-node's API for a web UI

Status: in progress.

One entry per commit-sized unit, newest last, written when the unit is ready
to commit. The commit hash is filled in once the maintainer has committed.

## 2026-11-24 — Unit 1: the published schema

- **What changed:** the GraphQL schema a node serves is committed:
  `docs/api/schema.graphql` (a ledger's endpoint) and
  `docs/api/node-schema.graphql` (the node endpoint). Tests in
  `crates/gl-node/src/graphql/published_schema.rs` build both schemas as a
  running node does and fail when a file differs, naming the first line
  that does; `cargo xtask schema` (`xtask/src/schema.rs`) rewrites the files
  by running those tests with `GL_NODE_WRITE_SCHEMA` set. `node_schema` now
  builds through `node_schema_builder`, so the test and the node use the
  same builder. README *The published schema*, CHANGELOG *Added*.
- **Gate:** `scripts/gate.sh` — 1,782 passed, 0 failed, 0 ignored. The third
  run: the first two failed on the git-guard test, compiled before the repo
  moved from `code/edgar/` and rebuilt here, and once on a network test
  under load that passed alone and on the next run. The revert check NL-R24
  followed the node endpoint's `.extension(LogFields)` into
  `node_schema_builder` (`node_logs.json`).
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` — 3 of 3 bite
  (a changed description on each endpoint, file not regenerated; the
  difference always reported as line 1); `node_logs.json` NL-R24 bites at
  its moved anchor.
- **Review:** nothing Important. Fixed from its nits: the files are written
  only when `GL_NODE_WRITE_SCHEMA` is `1`, so a variable left in a shell
  cannot make a gate run rewrite them; a read error other than a missing
  file is reported as itself; `cargo xtask schema` fails if the tests passed
  without writing both files; the difference test has its `Bug-catch:` and
  revert check.
- **Departures from the plan:** a second file, `node-schema.graphql`, for
  the node endpoint (the UI creates companies there); `plan.md` updated.
- **Commit:** 43a6e4f

## 2026-11-25 — Unit 2: `me` and the company label

- **What changed:** a ledger's endpoint answers `me` (any key): the
  company's name (`LedgerName`, now schema data, so `/ledgers/acme/graphql`
  says `acme`) and label, the key's role — `OPERATOR` for the node's own
  key — the person's id, name and expiry, and `allowedFields`
  (`crates/gl-node/src/graphql/me.rs`). The fields are read once from the
  schema itself and judged by `access_control::field_role`, the rule the
  role check enforces, less what this node's settings refuse:
  `PEOPLE_FIELDS` without an access list, `PEOPLE_CHANGE_FIELDS` off
  `auth.adminNodes`, `BANK_FEED_FIELDS` where this node does not hold the
  company's Plaid, `SANDBOX_FIELDS` off the sandbox. The label is a ledger
  record, `event "openledger-label"` (`ledger::label_record`, indexed by
  the DAG like the access records), the current one the latest by
  lamport then content id (`crates/gl-node/src/company_label.rs`), held
  to a person's name's rule. `setLabel` (admin) writes it as
  `change_access` writes an access record, the caller judged again under
  the lock; `LedgerService::record_label_event_staged` shares the access
  writer, now `record_node_event_staged`, and `LocalWrite::Access` became
  `LocalWrite::Event`. The node endpoint: `LedgerInfo.label`, and
  `addLedger(…, label)`, the label checked before anything is made and
  written through the new ledger's own `setLabel` as the operator;
  `gl-node ledger add --label`, `ledger list` prints it, and the
  installer's `openledger company add NAME --label TEXT`. CORS preflights
  carry `Access-Control-Max-Age: 7200`. README *Who am I, and the
  company's label*, the CORS row and the ledger CLI; CHANGELOG *Added*;
  OPERATIONS; the schema files; `docs/api/curl/` and the Insomnia
  collection.
- **Decisions (maintainer, 2026-11-25):** the label is a ledger record an
  admin sets, at creation or later; `me` gives the role, `OPERATOR` for the
  node's key, and the field names the key may run, bare; after the UI's
  review, `allowedFields` also leaves out what the node's settings refuse
  (the Plaid question answered there, no new type); `/node/graphql`
  through the installer's proxy is unit 2b, opt-in; per-key rate limits
  are unit 2c.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R4 to
  WU-R24, 21 of 21 bite. The first run found two that did not: WU-R5 only
  accepted a malformed `record` value (now it skips the check), and WU-R15
  was hidden by `setLabel`'s own re-check of the caller (the test now
  wants the role check's refusal, "needs admin", and a write key's `me`
  without `setLabel`). Anchors moved and still biting: `users.json` U-R17
  and U-R18 (the access writer, now shared), `ledgers.json` L-R34 (the
  served arm of `add_joined`).
- **Review:** nothing Important. Fixed: `allowedFields` listed
  `updateBankWebhooks` on a node whose Plaid has no `plaid.webhookUrl`,
  which refuses it (`PLAID_NO_WEBHOOK_URL`): `WEBHOOK_FIELDS` leaves it out
  (WU-R23). From its nits: `addLedger`'s label is written before `busy` is
  let go; only the node endpoint's `ledgers` waits on each ledger's lock
  for its label (`labelled_states`; WU-R24); `revokeAccess` and
  `renameUser` are sent off `auth.adminNodes` too; the module doc no longer
  says the settings' lists follow the schema by themselves. Kept as it is:
  `gl-node ledger list` asks for `label`, so a new CLI against a node from
  before this unit fails; the CLI runs beside its own node (the same
  binary, in the installer's container).
- **Departures from the plan:** `setLabel` drops spaces at either end
  rather than refusing them (a person's name's rule), as the schema
  description says; a label record carries `by` and a fresh `record` value,
  so going back to an earlier label is a new record; `allowedFields` also
  leaves out what the node's settings refuse (the UI's review), including
  `updateBankWebhooks` without a webhook URL (this review). `plan.md`
  updated.
- **Gate:** `scripts/gate.sh` — 1,800 passed, 0 failed, 0 ignored (fmt,
  clippy, anchors, names, guard). The first run failed `names` on
  `CORS_PREFLIGHT_MAX_AGE` (now `…_MAXIMUM_AGE`). The verifier's run, before
  the review's fixes, passed too.
- **Commit:** 4060756
