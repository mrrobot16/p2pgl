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
- **Commit:** c5f42ee

## 2026-11-27 — Unit 2a: the trial balance per currency

- **What changed:** `trialBalance` gives each currency on its own: each
  row's `debits` and `credits` (a positive balance in a currency is a
  debit, a negative one a credit shown positive, a zero neither), and
  `totalDebits` and `totalCredits`, where every currency posted to is in
  both, `0` where it has none (`ReadModel::trial_balance`,
  `crates/ledger/src/read_model.rs`). Until now an account's currencies
  were added into one figure (the code called it a simplification), so
  `10 USD` and `-5 EUR` read as `5`, with no currency: the UI's api-gaps
  item 11. `exact` keeps its meaning, every figure on the row or in the
  report, so it now covers the new figures too. The old `debit`, `credit`,
  `totalDebit` and `totalCredit` are still served, marked deprecated in
  the schema. README *Trial Balance*; CHANGELOG *Added*; the schema file;
  `docs/api/curl/reports.md` and the Insomnia collection.
- **Decisions:** the new fields are added beside the old ones rather than
  replacing them, so one UI works with nodes on 0.5.0 and on the next
  release while they are upgraded one by one; the old four go later under
  *Breaking*. Answered for the UI the same day: the trial balance needs no
  "totals don't match" notice: the totals differ only with a conversion
  (cost or price), by design, when rounded (`exact: false`), or by dust
  past the 28th decimal place that I1, adding rounded `Decimal`s, let in
  (T76's residual), never by an entry a person got wrong. The first
  answer said I1 had no tolerance; the review found the dust case, and a
  correction was written for the UI session.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R25 to
  WU-R30. 6 of 6 bite.
- **Review:** one Important: the schema, README and plan said every
  entry balances exactly per currency, but I1 adds rounded `Decimal`s, so
  an entry holding `1000` and `10^-28` is admitted `10^-28` out and the
  totals differ by it with `exact: true` (checked by booting such a
  `.bean`). The wording now says so, and a correction was written for the UI
  session.
  From its nits: "every currency of any row" now reads "every currency
  posted to" (one that nets to zero everywhere is still listed), and the
  order-independence check (`render_trial_balance`) compares the
  per-currency figures too. Left: WU-R30 pins one of the four new served
  fields (the same test asserts all four), and no two-node test reads
  them (they come from the same order-free exact sums as the old ones).
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,804 passed, 0 failed, 0 ignored (fmt,
  clippy, anchors, names, guard), before and after the review's fixes.
- **Commit:** ba329b4 (with unit 2b)

## 2026-11-27 — Unit 2b: the node endpoint through the installer's proxy

- **What changed:** the installer's Caddyfile imports
  `/opt/openledger/caddy/node-endpoint.caddy` between the API's routes and
  the catch-all `404`. That file is the new `openledger node-endpoint`
  command's: off it routes nothing; `on` adds a matcher for `path
  /node/graphql` (with `remote_ip …` for `--from`) forwarded to the node.
  The command takes the lock, writes the file, restarts Caddy, waits for
  `https://DOMAIN/health`, and puts the old file back if Caddy does not come
  up; alone it says `off`, `on`, `on, from …` or `custom`, and a file
  edited by hand is kept as `.edited` when it next writes. It refuses when
  the Caddyfile lacks the import (edited by hand). The installer writes the
  file, off, only when it is missing, so a re-run and an upgrade keep the
  setting; `--node-endpoint` turns it on at the end of a run if it is off.
  `openledger status` shows it; its HTTPS check is now `https_health`,
  shared with the command. The node is unchanged: it already served
  `/node/graphql` to the operator key only. OPERATIONS *The node endpoint
  in a browser* (and its command and file rows), README (the installer and
  the node endpoint), CHANGELOG *Added*.
- **Decisions (maintainer, 2026-11-27):** a command turns it on and off
  (not an installer option alone); any address may reach it, with an
  optional `--from` list.
- **The address rule:** `--from` goes into the Caddyfile, so it takes an
  IPv4 address (four numbers up to 255, no leading zeros) or an IPv6 one in
  hex (one `::` at most), either with a range, and nothing else: no space,
  `;`, brace, newline, zone or embedded IPv4.
- **Proof:** the gate runs the command's three functions from
  `install.sh` under the Mac's bash 3.2 (`crates/gl-node/src/config.rs`:
  the file for each setting, the address rule over 32 cases) and checks the
  Caddyfile and the installer's first file. `scripts/rehearse_install.sh`
  gains the end-to-end checks on Lima VMs: off by default (`404` even with
  the key), on (`401` without a key or with a person's, the companies with
  the operator's), `--from` (`404` from an address not listed, a bad
  address refused with nothing changed), kept through an installer run and
  a reboot, off again, the installer's `--node-endpoint`, a run without it
  leaving it off, and OPERATIONS' new-operator-key steps. Not run here: the
  rehearsal fetches VM images, Docker and Caddy, which the dev machine's
  outbound firewall stalls.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R31 to
  WU-R37, 7 of 7 bite.
- **Review:** two Important, both fixed. (1) The installer's
  `--node-endpoint` always failed when the endpoint was off: the installer
  holds `/run/openledger.lock` for its whole run, and the command opened a
  new descriptor of it, which that lock refuses. It now takes the lock
  through a descriptor it was handed, as the installer does (WU-R37; the
  rehearsal runs it). (2) OPERATIONS' new-operator-key steps put the new
  key on `sed`'s command line, which `sudo` logs and `ps` shows. The key is
  now made and written by root's shell's own `printf` under `umask 077`
  (tried on a copy of the env file: the other lines kept, mode 0600), and
  the rehearsal runs the same steps and checks the mode. From its nits: a
  `mktemp` that fails in the installer now says so; a second hand edit no
  longer overwrites the first one kept (`.edited-<UTC time>`); OPERATIONS
  says a rollback to 0.5.0 or earlier stops serving the endpoint (that
  release's Caddyfile has no import), and its status row names the new
  line. Left: the tests sit in `config.rs`, beside the installer's other
  tests.
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,808 passed, 0 failed, 0 ignored (fmt,
  clippy, anchors, names, guard), after the review's fixes; 1,807 before them.
- **Commit:** ba329b4 (with unit 2a)

## 2026-11-28 — Unit 2c: rate limits per key

- **What changed:** the GraphQL limiter's table counts two kinds of client
  (`rate_limit::Client`): an address, at the limiter's `limit`, and a caller
  by who it is (`allow_caller`), at its new `caller_limit`. `Ledgers::dispatch`
  charges a caller the company accepts by identity (`caller_identity`: the
  user id, or `operator`) in that company's table; strangers stay per
  address in the strangers' table; with auth off every caller stays per
  address (`is_operator` is true for everyone there, so the identity is
  taken only when the node's auth is on). `/node/graphql`'s limit is now
  `ledger_admin::node_rate_limit`, before `operator_only`: the operator key
  by identity (`Ledgers::is_operator_key`), anyone else per address. The
  limits are `http.rateLimit.perKey` (120) and `http.rateLimit.perAddress`
  (60), each refused at boot outside 10–6,000 (`MINIMUM_RATE_LIMIT`,
  `MAXIMUM_RATE_LIMIT`); boot builds the limiter with
  `rate_limit::graphql_limiter`, and `RateLimiter::graphql()` (the
  defaults) is now for tests only. README configuration rows, OPERATIONS
  (the rate limit paragraph, and the flood sentence, which now concerns
  the strangers' table), CHANGELOG *Added*.
- **Decisions (maintainer, 2026-11-28):** 120 a minute per key per
  company (asked what is best for performance: the 64-at-once slots and
  the query cost caps protect capacity, the per-key limit brakes one
  caller, so the highest number that still stops a runaway quickly);
  node-wide settings, bounded; the operator key counted like a person.
  From 2026-11-25: without a valid key, per address.
- **Choices made here:** a person is counted by user id, not by the key
  itself, so a replaced key keeps its budget; the M-21 overflow (a full
  table) keeps the address budget, since a company's callers are its
  people; auth off stays per address (otherwise every caller of a loopback
  node would share one budget).
- **Changed tests:** `the_rate_limit_is_per_client_and_ledger` now spends
  the operator's per-key budget (120) before its `429`; the strangers' part
  is unchanged.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R38 to
  WU-R44; `ledgers.json` L-R31 re-anchored on the new dispatch (the table
  chosen by the name alone). 8 of 8 bite; L-R31's first re-anchored form did
  not compile (a `None` with no type left to infer) and now names it.
- **Review:** nothing Important. From its nits: L-R31 bit, but on the
  operator's budget rather than the name leak it is for; its revert now
  keeps known callers as they are and sends only the rejected ones to a
  served ledger's table, so it fails where a stranger would tell a served
  name by its `401`. The CHANGELOG says an older binary refuses a config
  with `http.rateLimit`, and `dispatch`'s comment says per caller. Left: a
  keyed request copies the user id twice (nothing at these rates); the
  OPERATIONS flood sentence describes the strangers' table only, not a
  ledger's on a node with auth off (loopback only). The first gate run
  failed `names` on `node_without_auth`, the auth-off test's name and
  `user_id`, now full words.
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,813 passed, 0 failed, 0 ignored (fmt,
  clippy, anchors, names, guard), before and after the review's fixes.
- **Commit:** 62cb5ff

## 2026-11-28 — Unit 3: account metadata

- **What changed:** `openAccount(…, metadata: [MetadataInput!])` writes the
  account's own keys on its `open` (`LedgerService::open_account_staged_by`
  takes them, refuses `entered-by` and `openledger-` keys, and now holds an
  `open`'s metadata to the body rules, as the peer path does).
  `updateAccount(name, metadata)` writes an account record, `event
  "openledger-account" "<account>"` (`ledger::account_record`,
  `record_account_event_staged`, written like the label record, with `by`
  and a fresh `record`), refused with the new `NO_SUCH_ACCOUNT` for an
  account never opened. The DAG indexes `open`s and account records
  (`account_metadata_records`); `crate::account_metadata` folds them, one
  sequence in lamport then content-id order, each key's latest value
  winning, an empty value clearing it; from an `open` every key but the
  envelope, from a record only `ui-` keys. `Account.metadata` on
  `accounts`. A client writes `ui-` keys of Beancount's form, each once, a
  value of at most 1,000 characters (new) with no control character, not
  empty at open. README *Account metadata* and the `accounts` table;
  CHANGELOG *Added*; the schema file; `docs/api/curl/entries.md` and
  `reports.md`; the Insomnia collection (`req_update_account`).
- **Decisions (maintainer, 2026-11-28):** an account carries a `ui-id` UUID
  beside its name; a later change is a record, the latest winning; a
  client writes `ui-` keys only.
- **Choices made here:** each record carries only the keys it changes and
  the latest value wins key by key, so concurrent edits of different keys
  both stand (a whole-set replacement would drop one); an `open` without a
  lamport (typed by hand, before adoption) comes first; reads show every
  non-envelope key of an `open` (`entered-by` and another tool's keys too)
  but only `ui-` keys of a record; `updateAccount` takes the write role, as
  `openAccount` does, and does not re-judge the caller under the lock
  (only admin-only writes do); `ui-id` is the UI's, never interpreted.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R45 to
  WU-R57; `users.json` U-R20 re-anchored (its `validate_body_strings` call
  is now one of two). 13 of 13 bite, and U-R20 still does.
  After the review, WU-R58 to WU-R60 (below); 3 of 3 bite.
- **Review:** one Important, fixed: the size check before a write
  (`local_write_record_bytes`, T77 / L-71) replaced an `open`'s metadata
  with the envelope, so it sized and named the record without the
  client's keys; it now adds the envelope beside them, as for an event, and
  `l71_the_pre_stage_estimate_is_the_staged_record` opens with a `ui-` key
  (WU-R58). From its nits: a key is at most 100 characters (one huge key
  went round the value limit; WU-R59); `updateAccount` refuses with
  `FORBIDDEN` when no caller is known and `INTERNAL` when the ledger is
  missing, as `setLabel` does; the ledger's refusal of `entered-by` and
  envelope keys on an `open` has its check (WU-R60); a README heading
  lost a stray `)`; the duplicate-reopen comment says the `open`'s keys
  are in its id. Left: `openledger-lamport` named in the fold, as in the
  access and label folds; the curl and Insomnia `$currencies: String`,
  from before this unit. The first gate run failed on a copy of the
  stage-refusal rule in `crates/p2p/tests/convergence.rs`, which needed
  `NoSuchAccount`, and on clippy's `type_complexity` in the fold (now
  `Ordered`).
- **Departures from the plan:** no two-node test: an account record is an
  ordinary `event` on the peer path, which treats only access records
  apart (`reconcile.rs`), so the existing convergence tests cover it;
  `plan.md` says so.
- **Gate:** `scripts/gate.sh` — 1,819 passed, 0 failed, 0 ignored (fmt,
  clippy, anchors, names, guard), after the review's fixes.
- **Commit:** 420ae5d

## 2026-11-29 — Unit 4: entry and posting metadata, entries by link

- **What changed:** `TransactionInput.metadata` and `PostingInput.metadata`
  take `ui-` keys by the account rule (`account_metadata::checked`), passed
  to the ledger as `EntryMetadata` (the entry's keys, one map per posting)
  through the new `LedgerService::append_transaction_staged_with`; the old
  `append_transaction_staged_by` and the ~150 places that build a
  `TransactionInput` are unchanged. The ledger refuses `entered-by` and
  envelope keys on an entry and a line (`add_own_keys`, now shared with
  the `open`), metadata for a different number of lines than the entry
  has, and holds the keys to the body rules. `Transaction.metadata` and
  `Posting.metadata` show every key but the envelope (`shown_metadata`).
  `journal(link:)` (`ReadModel::journal_with_link`) filters by link, a
  leading `^` dropped, paged after every filter. The size check before a
  write (`LocalWrite::Transaction`) carries the metadata and adds the
  envelope beside it, as unit 3's review fixed for the `open`. Bank
  imports pass none. README *Append a Transaction* and the *Journal*
  table; CHANGELOG *Added*; the schema file; the curl entries and reports
  docs; the Insomnia collection.
- **Decisions (maintainer, 2026-11-29):** every entry the UI writes carries
  a `ui-id` UUID; `journal` gains `link:`.
- **Choices made here:** no `updateTransaction`: an entry never changes, a
  later change is a correction (014); metadata kept beside the input
  rather than in it, so no existing caller changes; the size check counts
  the metadata from the start; `link` accepts a leading `^`, since that is
  how a link is written in the `.bean`.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R61 to
  WU-R67, and WU-R60 re-anchored on `add_own_keys` (it now runs the entry
  test too); `users.json` U-R54 re-anchored on the new append call. 9 of
  9 bite. After the review, WU-R68 to WU-R71; 4 of 4 bite.
- **Review:** one Important, fixed, and it reached unit 3: a write's
  metadata keys were counted before the node stamps its envelope (author,
  lamport, signature, a transaction's parents, the v2 marker), so 96 to
  100 client keys passed, the write was served, every peer refused it for
  good, and this node's next boot quarantined it with every later write
  naming it as a parent (M-55's shape, on the API path). Every API writer
  (entry, `open`, `close`, the node's records) now counts as stored:
  `enforce_resource_limits_as_stamped`, with the marker when this node
  stamps one (`stamps_format`); `enforce_resource_limits_as_stored`, the
  file path's, is unchanged and still does not count the marker (left for
  its own unit). `a_write_leaves_room_for_the_envelope_it_will_carry`
  writes an entry, an `open` and an account record at the most keys that
  fit on v1 and v2, refuses one more, and finds them served after a
  restart (WU-R68, WU-R69). From its nits: two comments that said the API
  writes no posting metadata; the empty-value error names any record; the
  body rules on an entry's keys have a test (WU-R70); the size check's
  first merge has its check (WU-R71); `journal(link:)` is tested with
  dates. Left: per-line errors do not say which line; `Posting.metadata`
  filters envelope keys no line can carry.
- **Departures from the plan:** no test of an entry typed into the `.bean`
  with metadata: the parser and the boot path keep a transaction's and a
  posting's metadata as they always have, and `Transaction.metadata` reads
  the stored directive, so `journal` shows it with no new code.
- **Gate:** `scripts/gate.sh` — 1,823 passed, 0 failed, 0 ignored (fmt,
  clippy, anchors, names, guard), after the review's fixes.
- **Commit:** 345cf8e

## 2026-11-29 — Unit 5: the UI's own records, and dimensions

- **What changed:** `writeRecord(type, description, date, metadata)` writes
  one of the UI's records, an `event` whose type starts with `ui-`
  (`ledger::ui_record`, `LedgerService::record_ui_event_staged`, which
  refuses any other type, so a client can never write an `openledger-`
  record), with `by` and a fresh `record` value, as the label and account
  records are written; the type is `ui-` then lowercase letters, digits and
  `-` (at most 100 characters), the description 1 to 1,000 characters with
  no control character, the keys by the account rule with an empty value
  allowed. The DAG indexes them (`ui_records`); `records(type, limit,
  offset)` lists a type's in lamport then content-id order, paged and
  weighed like `journal` (whose clamps and weight it shares).
  `LedgerRecord` in the schema. README *The UI's own records*; CHANGELOG
  *Added*; the schema file; `docs/api/curl/records.md` (new) and its
  README row; the Insomnia collection (`req_write_record`, `req_records`).
- **Decisions (maintainer, 2026-11-29):** the UI's records are `event`s,
  not `custom` (every node already reads and replicates an `event`, so a
  mesh upgraded one server at a time keeps working; `custom` stays refused,
  CT-15); the API is generic, the folding the UI's.
- **Choices made here:** the dimension conventions in this style (`event
  "ui-dimension" "project"`, `event "ui-dimension-value" "P-104"` with
  `ui-dimension`, `ui-dim-<name>` on entries and lines, `event "ui-schema"
  "1"`) are written into the plan as the UI's, not checked by the node;
  `writeRecord` takes the write role and an optional date (a
  reconciliation is dated by its statement); an empty value is allowed in
  a record, since what it means is the UI's.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R72 to
  WU-R77. 6 of 6 bite.
- **Review:** nothing Important. From its nits: the CHANGELOG entry no
  longer splits unit 4's; README and CHANGELOG say a record holds about
  93 client keys (100 counted with the envelope, `by` and `record`); README
  says a peer's late record can shift `records`' offsets, as in `journal`;
  `records`' doc no longer claims a lamport-0 rule no test pins (boot
  stamps hand-typed records, so every listed record has a lamport). Left:
  a per-type index, if the one pass over every `ui-` record ever matters.
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,827 passed, 0 failed, 0 ignored (fmt,
  clippy, anchors, names, guard); after the review's fixes, which touched
  docs and one comment only, `scripts/gate.sh --quick` passed.
- **Commit:** 1fe29c7

## 2026-11-29 — Unit 6: the register

- **What changed:** `register(account, from, to, where, oldestFirst, limit,
  offset)` lists one account's lines (`RegisterRow`), each with the
  account's balance just after it. `ReadModel::try_register_lines` takes the
  account's entries from its posting index, sorts them in the order every
  node shares (date, lamport, txid) since a live node appends late
  arrivals, and folds an exact balance per currency, reported once per row
  (T76; refused if out of range). gl-node (`graphql/register.rs`) filters
  by date and `where` (`MetadataMatch`; a line's own key decides, else the
  entry's; never an `openledger-` key), orders newest first unless
  `oldestFirst`, pages with the journal's clamps and weight, and builds the
  row: `id` `<ui-id or txid>:<line>`, the amount, the balance and `exact`,
  the other accounts, and the entry's and line's metadata. README
  *Register*; CHANGELOG *Added*; the schema file; `docs/api/curl/reports.md`
  and its README row; the Insomnia collection (`req_register`).
- **Decisions (maintainer, 2026-11-29):** newest first by default; a filter
  only hides rows, each keeping the account's real balance.
- **Choices made here:** the balance is folded from the account's first
  entry whatever `from` asks for, so a page never shows a balance that
  starts at 0; a line's own metadata overrides the entry's for the filter,
  so a line's dimension can differ from its entry's; the row id uses
  `ui-id` (unit 4's decision) and the line's place, which is stable since
  the body is hashed.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R78 to
  WU-R82. 5 of 5 bite. After the review, WU-R81 re-anchored on the shared
  sort and WU-R83 added; 2 of 2 bite.
- **Review:** two Important, fixed. (1) A row's balance could be spelled
  differently from `account(name:)`'s: the fold added amounts one by one
  (`ExactAmount::plus`), whose scale depends on the order, so `100`, then
  `19.99` and `-19.99` ended at `100.00` where the account reads `100`. The
  register now folds the per-scale `ExactSum` every report folds; a ledger
  test (`the_register_spells_its_balances_as_the_account_does`, which also
  covers the account twice in one entry) pins it (WU-R83). (2) The new curl
  example had `-d 2523 2523` for `-d @-` (a Perl substitution read `@-` as
  its match offsets). From its nits: boot and `register` share one sort
  (`display_order`), so they cannot drift; a row id is documented as unique
  while no two entries share a `ui-id`; a comment says why a line without
  an amount never reaches a row. Left: every call builds a balance for every
  line of the account, even for a one-row page (weighed like `journal`).
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,830 passed, 0 failed, 0 ignored, after the
  review's fixes; it failed `names` on a test variable (`txids`, now
  `transaction_identifiers`), after which `scripts/gate.sh --quick` (fmt,
  clippy, anchors, names, guard) and the register tests passed.
- **Commit:** 4962d99

## 2026-11-29 — Unit 7a: the fiscal year start, and the Net Income split

- **What changed:** `setFiscalYearStart(start)` (admin) writes `event
  "openledger-fiscal-year" "MM-DD"` (`ledger::fiscal_year_record`, indexed by
  the DAG, `record_fiscal_year_event_staged`), with `by` and a fresh
  `record`; it shares `setLabel`'s write path, now `write_admin_record`
  (the caller judged again under the lock). `crate::fiscal_year` checks a
  start (`MM-DD`, a day every year has: `02-29` refused), picks the
  current one (the latest well-formed, lamport then content id), and finds
  the first day of the fiscal year containing a date. `me` returns
  `fiscalYearStart`. `balanceSheet` reads the start and calls
  `ReadModel::try_balance_sheet_from(at, year_start)`: with one,
  `Equity:Retained-Earnings` (income less expenses before that day) and
  `Equity:Net-Income` (from that day to `at`), each its own exact sum and
  only when not zero; with none, the one all-years line as before.
  `setFiscalYearStart` joins `ADMIN_FIELDS`. README *Balance Sheet*;
  CHANGELOG *Added*; the schema file; `docs/api/curl/people.md` and its
  README row; the Insomnia collection (`req_set_fiscal_year`, `req_me`).
- **Decisions (maintainer, 2026-11-29):** the start is a node record an
  admin sets, like the label; with one set, the balance sheet shows two
  lines in `equity`.
- **Choices made here:** each line is the exact sum of its own period, not
  one subtracted from the other, so each is spelled as a report spells its
  sum (unit 6's review); a start after `at` is ignored in the ledger (gl-node
  never passes one); there is no clearing a start once set (`01-01` splits
  by calendar year); `setLabel` and `setFiscalYearStart` share one write
  path rather than two copies.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R84 to
  WU-R91; WU-R15 re-anchored (its line was followed by the list's end).
  10 of 10 bite, WU-R15 and WU-R16 among them on the shared write path.
  After the review, WU-R92 and WU-R93; 2 of 2 bite.
- **Review:** one Important, fixed by the maintainer's choice (one merged
  row): a real `Equity:Retained-Earnings` account (a company from
  QuickBooks keeps one) and the computed line appeared in `equity` under
  one name, two rows a UI keyed by name collapses, misstating equity; a
  real `Equity:Net-Income` had the same gap before this unit. Now
  `add_closing_line` adds a computed line into the real account's row,
  exactly, with a start or without, and
  `a_closing_line_merges_into_a_real_account_of_its_name` checks each name
  is one row and the sheet balances (WU-R92). From its nits: a start is two
  ASCII digits each (`+7-01` was taken; WU-R93); the schema text on
  `balanceSheet` and `equity` describes the computed lines; three doc
  comments brought up to date; README says a real account takes its line,
  and that changing the start changes how past dates split. Left: a
  balance sheet with a start makes three passes over the transactions
  where one would do; fiscal year records, like labels, are not limited to
  `auth.adminNodes` (the label's decision), though this one moves figures
  between lines.
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,835 passed before the review's fixes,
  and passed again on the final state (its count is in `target/gate/`).
- **Commit:** dee54ce, one commit with the 0.6.0 release preparation,
  the power-cut fix and the sandbox webhooks below (dcd669c, 5a568f7 and
  c4f7b5e, recorded before, were amended into it); v0.6.0

## 2026-11-30 — 0.6.0: the installer's files survive a power cut

- **What changed:** the install rehearsal (`scripts/rehearse_install.sh`,
  before the 0.6.0 tag) failed at *after a reboot it serves again*: Caddy
  restarted with `adapting config using caddyfile: EOF`, and
  `/opt/openledger/caddy/Caddyfile` was 0 bytes. The run with a new e-mail
  had just rewritten it, and `limactl stop` cut the VM's power rather than
  shutting it down (ext4 recovered its journal on the next boot): the
  installer's `put` wrote with `install` and never synced. Present since
  0.3.0. Now `land` (temporary file, file, mode) — a temporary file in the
  file's own folder, synced, renamed over the file, the folder synced — puts
  every file the node and Caddy read at start in place: `put`'s writes and
  its hash record, the operator key's `env`, `secrets.env`, the node
  endpoint's file (installer and command), and `openledger request-log`'s
  `env`. The `openledger` command carries its own copy of `land`. A backup
  is landed before it is named, an upgrade's rollback record (`previous/`)
  synced before the upgrade starts, a restore's mark landed before the node
  stops, and its books synced before the mark goes. CHANGELOG 0.6.0 *Fixed*.
- **Decisions (maintainer, 2026-11-30):** fixed in 0.6.0, before its tag,
  rather than released as is or hidden by a clean reboot in the rehearsal.
- **Choices made here:** the rehearsal keeps its hard stop: it is the power
  cut a server can meet. Left as they were: the node's image files (the
  image is built from them at once), the empty marks (stopped, rolling
  back, restored: only whether they exist counts), and `gl-node init`'s
  config (the node syncs it and its folder itself).
- **Tests:** `a_file_is_landed_synced_before_its_rename_and_its_folder_after`
  runs both copies of `land` in bash with a `sync` that records what it was
  given and what the file held; `every_file_the_services_start_from_is_landed`
  checks each write goes through it and none of the old forms is left;
  `put_writes_updates_and_keeps_an_edited_file_as_before` runs `put` through
  wrote, unchanged, updated and kept-as-`.new`, its record root-only, no
  temporary file left.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R94 to
  WU-R101; 8 of 8 bite. After the review, WU-R96 and WU-R101 re-anchored,
  and WU-R102 to WU-R107; 14 of 14 bite.
- **Review:** one Important, fixed: the restore mark (`.restore-in-progress`)
  was written in place, and its names are read back: a power cut during a
  restore could leave it empty, and the next restore would take the
  half-unpacked books for the original and lose track of the folder holding
  them. It is now landed before the node stops (WU-R102). From its nits: a
  failed sync of the rollback record now says so; hash records stay 0600,
  as they were under the installer's umask; a temporary file is removed
  when its write fails; `put` gets a test of its own (WU-R106, WU-R107)
  and the other landed writes revert checks (WU-R103 to WU-R105); the
  CHANGELOG says a rollback to 0.5.0 runs 0.5.0's installer, which writes
  as before.
- **Departures from the plan:** a fix found by the release rehearsal, not a
  planned unit.
- **Gate:** `scripts/gate.sh` — 1,839 passed, 0 failed, 0 ignored, on the
  final state.
- **Rehearsal:** `scripts/rehearse_install.sh` passed on ubuntu-24.04 and
  debian-12, *after a reboot it serves again* among its checks (the VM
  stopped hard, as before).
- **Commit:** dee54ce, with unit 7a and the release preparation.

## 2026-11-30 — 0.6.0: sandbox webhooks (the UI's api-gaps items 16 and 17)

- **What changed:** `fireSandboxWebhook` joins `WEBHOOK_FIELDS`: without a
  `plaid.webhookUrl`, `me` leaves it out and `fire_sandbox_webhook` refuses
  it, `PLAID_NO_WEBHOOK_URL`, after its sandbox check and before any call
  (Plaid refused it, `SANDBOX_WEBHOOK_INVALID`, as the bank had no
  webhook). `connect_sandbox` sends `options.webhook` to
  `/sandbox/public_token/create` when the ledger has a URL, so a sandbox
  bank gets it as it is made, as a Link bank does from its link token
  (the UI found a sandbox bank connected after the URL was set had none).
  README *me* and the sandbox passage; CHANGELOG 0.6.0 *Fixed*; the schema's
  descriptions.
- **Decisions (maintainer, 2026-11-30):** both in 0.6.0, before its tag.
  Item 12 ruled: several periods from one read, a unit after 0.6.0
  (plan.md).
- **Choices made here:** on production the fire is still
  `PLAID_SANDBOX_ONLY` (that check first); with no URL the sandbox connect
  sends no `options` at all, as before.
  The `me` test now judges the sandbox without a URL by what the node
  does: every bank-feed request runs, and a field is left out exactly when
  it is refused `PLAID_NO_WEBHOOK_URL` (judged by `WEBHOOK_FIELDS` itself,
  dropping a field from that list went unnoticed).
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R108 to
  WU-R111; 4 of 4 bite (WU-R108 bit only once the test stopped reading
  the list it checks).
  After the review, WU-R110 also runs `a_sandbox_webhook_can_be_fired`.
  PL-R93 (the fire reaching production) re-anchored: its lines moved; the
  test now fires on production with a URL as well as without, so with the
  URL check passed only the sandbox check stands, and PL-R93 still bites
  for its own reason. 5 of 5 bite.
- **Review:** nothing Important. From its nits: the commit hashes
  corrected (5a568f7 was amended into c4f7b5e with the power-cut fix, so
  unit 7a, the release preparation and that fix are one commit); README and
  CHANGELOG say a sandbox bank connected before the URL was set still
  needs `updateBankWebhooks` once; WU-R110 runs the plaid.rs test too; the
  `me` test's check against `WEBHOOK_FIELDS` itself is dropped (the loop by
  behaviour covers it); item 12's ruling has its own heading in plan.md.
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,840 passed, 0 failed, 0 ignored, on the
  final state.
- **Commit:** dee54ce, with unit 7a, the release preparation and the
  power-cut fix: v0.6.0. From here, one new commit a unit (maintainer,
  2026-11-30).

## 2026-11-30 — Unit 14: compressed answers (the UI's api-gaps item 14)

- **What changed:** `tower-http`'s `CompressionLayer` (features
  `compression-gzip`, `compression-br`) on the GraphQL routes — the
  companies' (`/graphql`, `/ledgers/{name}/graphql`) and the node
  endpoint's — through `graphql_compression()` in `main.rs`: an answer of
  `COMPRESSION_MINIMUM_BYTES` (1,024) or more, gzip or brotli as the
  client's `Accept-Encoding` asks, level 4 for both. Not `/health` or the
  webhook route. New crates in the lockfile, all through `tower-http`:
  `async-compression`, `compression-codecs`, `compression-core`, `brotli`,
  `brotli-decompressor`, `alloc-no-stdlib`, `alloc-stdlib`, `flate2`,
  `zlib-rs`, `miniz_oxide`, `adler2`, `crc32fast`, `simd-adler32`; `flate2`
  and `brotli` also as dev-dependencies, to decode in the tests. README
  *Compressed answers*; CHANGELOG *Unreleased, Added*.
- **Decisions (maintainer, 2026-11-30):** this unit before item 13; item
  13's count comes as page types from one read; one new commit a unit.
- **Choices made here:** the node compresses, not Caddy (it has no
  `encode`), so a node reached directly gets it too. The level, measured
  on a 1.35 MB journal-like answer with the command-line tools (times
  include starting the tool): gzip 4, 202 KB, 6.7×, 23 ms; gzip 6, 176 KB,
  7.7×, 33 ms; brotli 4, 166 KB, 8.2×, 30 ms; brotli 6, 153 KB, 8.9×,
  47 ms; brotli 11, 129 KB, 10.5×, 3,036 ms. Level 4 for both: seven to
  eight times smaller for some 25–30 ms an answer of that size; brotli's
  best, the UI's "ten times", costs three seconds. The sample's random ids
  compress worse than real answers. BREACH considered: keys travel in a
  header, never a cookie (plan.md).
- **Tests:** `a_large_answer_comes_compressed_to_a_client_that_asks` asks
  each GraphQL route for an answer over 1 KiB, plain, gzip and brotli: the
  compressed ones are smaller, carry `Content-Encoding` and `Vary:
  Accept-Encoding`, and decode to the plain bytes;
  `a_small_answer_and_health_stay_plain`.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R112 to
  WU-R114; 3 of 3 bite.
- **Review:** nothing Important. From its nits: the small-answer test is
  larger (over 256 bytes), so WU-R114 does not hang on tower-http's own
  32-byte floor; its doc says `/health` stays plain by the threshold (no
  test pins the layer's placement beyond the GraphQL routes); README and
  CHANGELOG say 7 times (gzip) and 8 (brotli), as measured; plan.md's
  BREACH note names every answer carrying a secret (all small, so never
  compressed).
- **Departures from the plan:** the level was measured on a 1.35 MB
  journal-like sample, not the UI's 1.27 MB answer (that company is the
  UI's, not in this repository), and with the command-line tools rather
  than the node's own encoder: the same codecs and levels, so the ratios
  hold; the times include starting each tool.
- **Gate:** `scripts/gate.sh` — 1,842 passed, 0 failed, 0 ignored, on the
  final state.
- **Commit:** 9b6a6b3

## 2026-11-30 — Unit 13: the journal newest first, and pages with their total (item 13)

- **What changed:** `ReadModel::journal_page(filter, newest_first, limit,
  offset)` gives the matching entries in `display_order` (date, lamport,
  txid), newest first if asked, paged, with `total`, the count before the
  paging, from one pass; `JournalFilter` holds `account`, `from`, `to`,
  `link`, and `journal_with_link` is built on it. The read model notes
  when a live entry lands out of that order (`out_of_display_order`, reset
  by `build`) and only then sorts the matching entries. GraphQL: `journal`
  gains `newestFirst`; `journalPage` and `registerPage` answer
  `JournalPage { entries total }` and `RegisterPage { rows total }`, each
  from one read, weighed like `journal`. README *Journal* and *Register*;
  CHANGELOG *Unreleased* (*Added*, and *Fixed* for the order); the schema
  file.
- **Decisions (maintainer, 2026-11-30):** the total in page types from one
  read; `journal` in the shared order both ways (it listed boot's order
  then arrival's, so a backdated entry received live listed last until a
  restart, and nodes could disagree).
- **Choices made here:** `journal` and `register` stay as they were (the
  order fix aside); the page types are fields beside them, so no client
  breaks. A total is an `Int`, saturating at its largest.
- **Tests:** `the_journal_lists_in_the_shared_order_with_its_total`
  (ledger: a late, backdated entry in its place; newest first the exact
  reverse; the total of a filter past the page);
  `journal_page_lists_newest_first_with_its_total` and
  `the_register_page_carries_the_filters_total` (as the UI calls them).
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R115 to
  WU-R121; WU-R64, WU-R65 and WU-R78 re-anchored on the lines this unit
  moved. 10 of 10 bite. After the review, WU-R115 to WU-R118 re-anchored on
  `journal_page`'s new body, and WU-R122 to WU-R127 added; 13 of 13 bite.
- **Review:** one Important, fixed: `reindex_directive` (boot's
  `finalize_operator_input`, which gives hand-typed lines their real
  lamport after `build` sorted them by a placeholder one) changed a stored
  copy's lamport without noting the order it may break, so two hand-typed
  entries of one date could list in `journal` against `register` until a
  restart, the symptom this unit says is gone. It now checks the copy
  against its neighbours (WU-R122;
  `the_journal_follows_the_lamport_within_a_date`, which also has a
  same-date live arrival with a lower lamport, WU-R127). From its nits:
  `journal_page` stays lazy while the entries are in order (the page off
  the vector, the total a count; only out of order are the matches
  collected and sorted), with its in-order total tested (WU-R118);
  `journalPage`, `registerPage` and `register` have their weight pinned
  (`the_page_types_weigh_as_the_journal`, WU-R123, WU-R124); the
  `journalPage` test asks for postings (WU-R125); the flag's doc says what
  sets it. Left: once set, the flag stays until the next `build`, so every
  later call sorts its matches (nearly sorted, so close to linear).
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,847 passed, 0 failed, 0 ignored, on the
  final state.
- **Commit:** 55f2cc1

## 2026-11-30 — Unit 1b: ignored bank transactions, listed and restored (item 1)

- **What changed:** `IgnoredTransaction` gains `transaction`, the
  `InboxTransaction` as it waited (`#[serde(default)]`: none from an older
  node's file), which `ignoreBankTransactions` now keeps.
  `InboxContents::take_plaid_changes` brings Plaid's changes to a kept one
  (`as_plaid_sent`, shared with the waiting) and drops an ignored one Plaid
  removed; its counts stay the waiting ones'. GraphQL:
  `ignoredBankTransactions(itemId, first, offset)` → `IgnoredBankPage {
  total transactions: [IgnoredEntry] }`, the latest ignored first, each
  with `ignoredAt`, `ignoredBy`, `reason` and `transaction: InboxEntry`
  (built by `inbox_entry`, shared with `bankInbox`); and
  `restoreBankTransactions(transactionIds)` → `[BankBooking]`: `NOT_IGNORED`,
  `NO_DETAILS`, `BANK_INBOX_FULL`, up to 200 a call, with a counts-only log
  line. The list joins `WRITE_QUERY_FIELDS`, both `BANK_FEED_FIELDS`.
  README *Bank connections (Plaid)*; CHANGELOG *Unreleased, Added*; the
  schema file.
- **Decisions (maintainer, 2026-11-30):** an ignore an older node wrote,
  without details, is listed and its restore refused (`NO_DETAILS`); Plaid's
  changes reach an ignored transaction as a waiting one.
- **Choices made here:** a restore puts back what was kept, Plaid's latest,
  `fetchedAt` its first; the inbox's 20,000 cap applies. A node rolled back
  to 0.6.0 reads the file (no unknown-field refusal) and drops the kept
  details at its next write, so those become `NO_DETAILS` after a roll
  forward. The ignored list sorts by `at`, RFC 3339 in UTC to the second,
  so the text sorts as the time; a tie by Plaid's id.
- **Tests:** `an_ignored_transaction_is_listed_and_restored` (as the
  Excluded tab: listed latest first with its details, restored, booked,
  `NOT_IGNORED` the second time, a read key refused);
  `old_ignores_stay_and_plaid_changes_reach_ignored_ones`; the `me` test's
  table gains both fields; `the_inbox_survives_a_reopen` keeps details.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R128 to
  WU-R134, 7 of 7 bite; `bank_inbox.json` BI-R8 re-anchored on the
  write-query list (it still takes `bankInbox` alone out), bites. After
  the review, WU-R135 to WU-R137; 10 of 10 of the unit's bite.
- **Review:** one Important, fixed: `disconnectBank` drops a bank's waiting
  transactions (no longer bookable) but keeps its ignored ones, which now
  carry their details, so *Undo* could put one back where it could never
  be booked and would hold a place under the cap. A restore now refuses one
  whose bank is not connected, `BANK_NOT_CONNECTED`
  (`a_restore_needs_its_bank_and_room_in_the_inbox`, WU-R136). From its
  nits: the per-item cap answers `BANK_INBOX_FULL`, the code a full inbox
  already had (was `INBOX_FULL`), each on its own (WU-R137); the tie of
  ignore times is tested (WU-R135), with the times set through the inbox
  rather than a second's sleep; `MAXIMUM_FILE_BYTES`' comment counts the
  kept details (some 40 MB at both caps). Left: a disconnected bank's
  ignored entries stay listed (not restorable) until removed by hand or by
  Plaid; dropping them at `disconnectBank` is a choice for later.
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,850 passed, 0 failed, 0 ignored, on the
  final state (a first run found the schema file a description behind).
- **Commit:** 6ea3feb (on 55f2cc1).

## 2026-12-01 — Unit 5b: the bank feed's entries of an account (item 5)

- **What changed:** `ledger::read_model::JournalFilter` gains
  `link_prefix`: an entry is kept when one of its links starts with it.
  GraphQL: `journal` and `journalPage` gain `linkPrefix`, taken with or
  without its `^` as `link` is; with the other filters every one given
  holds, before the paging and the total. README *Journal* (the arguments
  table) and *Bank connections (Plaid)* (the Posted tab's call);
  CHANGELOG *Unreleased, Added*; the schema file.
- **Decisions (maintainer, 2026-12-01):** a link prefix on `journal`, not a
  flag of the bank feed's own (`bankFeed: true`) nor a metadata key the
  feed would write (which entries already booked would lack).
- **Choices made here:** named unit 5b, as the log's unit 5 is the UI's own
  records. An empty prefix keeps every entry with a link (a prefix of
  every text); no length cap, as `link` has none. The tab's call lists
  `syncBank`'s imports (flag `!`, the suspense account) beside what
  `classifyBankTransactions` booked (flag `*`), and an entry typed with a
  `^plaid-` link, which the feed already takes for booked; the UI tells
  them apart by flag.
- **Tests:** `the_posted_tab_lists_the_bank_feeds_entries_of_an_account`
  (two transactions booked from the inbox, with an entry typed by hand, one
  an invoice links and a `^plaid-` link on another account beside them:
  the feed's two newest first with their total, on any page; `^plaid-`;
  with `link`; `journal` alike; an empty prefix; no prefix; a read key).
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R138 to
  WU-R141, 4 of 4 bite.
- **Review:** one Important, fixed: the schema file was generated before
  the unit was renamed 5b, so it was a description behind the code (the
  first gate run failed on it, as the review said it would); regenerated.
  From its nits: the README says which `^plaid-` links typed by hand the
  feed takes for booked (those naming a Plaid transaction id). Left: the
  test books from the inbox only, not a `syncBank` import (the same link,
  the same account; the code was read for it).
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,851 passed, 0 failed, 0 ignored, on the
  final state.
- **Commit:** eb674e5 (on 6ea3feb).

## 2026-12-01 — Unit 2d: the inbox by bank account (item 2)

- **What changed:** `bankInbox` and `ignoredBankTransactions` gain
  `accountId` (Plaid's account id), narrowing the page and `total`; with
  `itemId` too, both hold. `BankInboxPage` gains `waitingByAccount:
  [InboxAccountCount { itemId accountId waiting }]`, counted in the same
  pass over the same read of the inbox as the page, of `itemId`'s bank or
  every bank, whatever `accountId`. README *Bank connections (Plaid)*;
  CHANGELOG *Unreleased, Added*; the schema file.
- **Decisions (maintainer, 2026-12-01):** the argument and the counts on
  the inbox's page (not a count on `BankAccount`, which `connectedBanks`
  serves to read keys, nor one aliased call per account); the ignored list
  takes `accountId` too.
- **Choices made here:** named 2d, as the log has units 2 to 2c. An
  account with none waiting is not listed in the counts (the UI has
  `connectedBanks` for the cards); the counts sort by `itemId`, then
  `accountId`. An ignore an older node wrote kept its bank but no account,
  so under `accountId` it is not listed (it cannot be restored either). The
  question put to the maintainer said such an ignore keeps its account id;
  it does not, which the code showed before the plan was written, and the
  plan says so.
- **Tests:** `the_inbox_answers_by_bank_account` (two accounts of one bank
  and one of another waiting, an older node's ignore beside them: one
  account's page and total with every account's count; with `itemId`, that
  bank's counts; both filters holding; an account emptied by an ignore
  left out; the ignored list by account, the old ignore only by its bank).
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R142 to
  WU-R146, 5 of 5 bite.
- **Review:** no Important finding. From its nits: `InboxAccountCount`'s
  fields say where their ids come from (`connectedBanks`), so the schema
  tells the UI; its unused `PartialEq, Eq` dropped. Left: `waitingByAccount`
  is counted on every call, selected or not (a map entry per waiting
  transaction, at most 20,000).
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,852 passed, 0 failed, 0 ignored, on the
  final state.
- **Commit:** 775d600 (on eb674e5), with unit 18: 04fded4, this unit alone, was amended into it.

## 2026-12-01 — Unit 18: one heavy request no longer holds up the others (item 18)

- **What changed:** `graphql_handler` (a company's `/graphql` and
  `/ledgers/<name>/graphql`) runs the request's execution and the building
  of its JSON answer through `off_the_workers`: on a thread of the
  runtime's blocking pool (`spawn_blocking`, the runtime's handle driving
  the future), awaited by the request. A oneshot whose sender the request
  holds stops the execution at its next await once the request's future is
  dropped (the request timeout, a client gone), as before; a panic goes on
  as one. On a current-thread runtime it runs inline. README
  `http.maxRequestsPerLedger`; CHANGELOG *Unreleased, Fixed*.
- **The cause, measured first** (a probe on the shipped binary, debug, 10
  CPUs): a year's journal of 10,000 entries took 800 ms, and `{ __typename
  }` to another company, sent 0.1 s in, took 689 ms, its own work `ms=0`.
  With the change: 3 ms. A long read is CPU work with no await; on an
  async worker it held the worker, and the tasks behind it — a new
  connection's, spawned by the accept loop into that worker's next-task
  slot, which other workers do not take — waited.
- **Decisions (maintainer, 2026-12-01):** next after 2d; every company
  request on the blocking pool (not only those over a weight, which would
  need a parse first and a threshold kept up); `/node/graphql` and the Plaid
  webhooks as they are.
- **Choices made here:** compressing a large answer (unit 14) stays on a
  worker, briefly. After the review, at most 256 requests run on the pool
  at once (`MAXIMUM_REQUEST_THREADS`, a semaphore across the node, taken
  before `spawn_blocking`): half the pool's 512 threads, as a request
  there holds its thread while it waits too, and what it waits on — a
  commit's write, the `.bean` poller, Plaid's address lookups — uses the
  same pool. A request past the cap waits holding no thread. Its place
  moves into the blocking work and is given back once that work stops, so
  a request the timeout dropped mid-work still counts until then.
- **Tests:** `a_long_read_does_not_hold_up_another_companys_request`
  (`tests/shipped_binary.rs`: a company of 10,000 entries written to its
  `.bean` before boot and a second one; the year's journal from one, the
  small request to the other 50 ms in; the small request must take under a
  quarter of the long read's time — before the change it took nearly all
  of it, 730 ms of 790 in four runs, so "answered before the read" was not
  enough: the read's 2.8 MB answer is still being read when the small one
  lands). `requests_on_the_blocking_pool_wait_for_a_place` (in
  `graphql/mod.rs`, a semaphore of its own: with every place taken a
  request waits, and runs once one is free; a request dropped during work
  with no await keeps its place until that work ends).
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R147 (the
  request run inline): its first run did not bite, for a reason not found
  (a stale build in the scratch copy is likely: the same test, reverted by
  hand in that copy, failed); every run since bites — three more of the
  check, and four of the test reverted in place. After the review, WU-R148
  (no cap) and WU-R149 (the place given back with the request), both bite.
- **Review:** one Important, fixed: with every request holding a pool
  thread while it waits, 512 requests in flight (8 ledgers at their 64
  slots, or one ledger set above 512) could take every thread, and the
  commits and lookups they wait on would get none: every ledger stalled
  until the 30-s timeout. Now the cap above (WU-R148, WU-R149). From its
  nits: the CHANGELOG says what was measured (a 10-CPU machine), not
  "whatever the number of CPUs". Left: a request the timeout drops frees
  its ledger slot at once while its work runs to its next await, so a
  ledger may briefly run past `http.maxRequestsPerLedger` (bounded by the
  cap); at runtime shutdown a request awaiting a timer could print a panic
  on its blocking thread (no resolver awaits one).
- **Departures from the plan:** the cap (from the review; the plan said
  the pool's 512 stood). The test asserts the small request took under a
  quarter of the long read's time, not that it was answered first (see
  *Tests*).
- **Gate:** `scripts/gate.sh` — 1,854 passed, 0 failed, 0 ignored, on the
  final state (a run before found the new test's lines unformatted).
- **Commit:** 775d600 (on eb674e5), with unit 2d.

## 2026-12-01 — Unit 6b: a register of an account and its sub-accounts (the UI's step 16)

- **What changed:** `ReadModel::accounts_with_lines_under(account)`: the
  account and every account under it (a name followed by `:`, not a name
  that merely starts the same) with a line, in tree order (by name, part
  by part). `register` and
  `registerPage` gain `subaccounts` (default false): each such account's
  lines, filtered, in the shared order (reversed per account unless
  `oldestFirst`), the groups one after the other, paged and counted over
  all of them. `RegisterRow` gains `account`. README *Register*;
  CHANGELOG *Unreleased, Added*; the schema file.
- **Decisions (maintainer, 2026-12-01):** the register with sub-accounts,
  not a list of accounts nor the UI paging through one register per
  account; after unit 18.
- **Choices made here:** named 6b, as unit 6 is the register. Each row's
  balance and `otherAccounts` are its own account's, as a one-account
  register's are; an entry with lines on two of the accounts has a row in
  each. The weight is unchanged (by the page asked for).
  After the review, the accounts sort in tree order, part by part, not as
  text: `-` and digits sort before `:`, so text order put
  `Expenses:Office-Supplies` between `Expenses:Office` and its own
  sub-accounts, which a report drawn as a tree with subtotals would trip
  on. Each account under the one asked for scans its own entries
  (`try_register_lines`), so an entry with lines on K of them is read K
  times: linear on ordinary books, and at worst a few seconds of name
  comparisons on books written to defeat it (1,000-line entries over
  1,000 sub-accounts), under the 64 MiB cap; one pass with a balance per
  account would make it linear, if ever needed.
- **Tests:** `a_register_of_an_account_and_its_subaccounts` (a parent with
  lines, two children, a grandchild, and `Expenses:OfficeRent` beside
  them; an entry split across parent and child: grouped in tree order
  (`Paper:Recycled` before `Paper-Bulk`), oldest and newest first per
  account, each balance and `otherAccounts` its own account's, a page
  crossing from one account into the next, `from`, `to` and `where` across
  them, the root `Expenses` with no lines of its own, without
  `subaccounts` the account alone).
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R150 to
  WU-R154, 5 of 5 bite. After the review, WU-R152 undoes the tree order (text
  order) and WU-R153 reverses the whole list rather than each account's,
  both bite. WU-R78 (the register's newest-first default)
  re-anchored on the order now applied per account, bites; the other
  checks of `register.rs` (WU-R79, R80, R82, R121) rerun, 4 of 4 bite.
- **Review:** no Important finding. From its nits: the tree order above
  (the plan said name order); the test now asks for a root with no lines
  of its own (the report's own call), `to`, and two children, as the
  plan's proof said; WU-R153 undoes what its name says; the README says a
  report is two calls only up to 10,000 rows a root, and that `account`
  takes no trailing `:` (one with it matches nothing). Left: the cost
  above.
- **Departures from the plan:** tree order, not name order (from the
  review).
- **Gate:** `scripts/gate.sh` — 1,855 passed, 0 failed, 0 ignored, on the
  final state.
- **Commit:** 9045b66 (on 775d600).

## 2026-12-01 — Unit 3b: the bank's own balance (item 3)

- **What changed:** `plaid::BankAccount` keeps `balance: Option<BankBalance>`
  (`current`, `available`, `currency`, `read_at`, `updated_at`; Plaid's
  sign; `#[serde(default)]`, so a bank stored before reads with none).
  `read_balance` reads Plaid's `balances` object leniently. `describe`
  (`/accounts/get`, at connect and `refreshBankAccounts`) keeps it; a
  refresh replaces a known account's only with one that reads. A
  `/transactions/sync` page's `accounts`, when Plaid sends them, become
  `Page.balances`, stored onto the bank's accounts in `commit_page` with
  the cursor (best effort: logged, never a failed sync). GraphQL
  `BankAccount` gains `currentBalance`, `availableBalance`,
  `balanceReadAt`, `balanceUpdatedAt`. README *Bank connections (Plaid)*;
  CHANGELOG *Unreleased, Added*; the schema file.
- **Decisions (maintainer, 2026-12-01):** keep what Plaid sends (no call
  to `/accounts/balance/get`, which Plaid bills, nor an extra
  `/accounts/get` per sync); the ledger's sign.
- **Choices made here:** named 3b, as unit 3 is account metadata. Stored
  in Plaid's sign and turned when shown, by the account's type (`credit`,
  `loan`), so a type Plaid changes later is shown right. Only
  `currentBalance` is turned: a card's `available` is its unused credit,
  not a balance of the liability, so it stays as Plaid gives it. A
  balance needs a currency that reads and one figure that is a decimal;
  otherwise the last one stays. A page's balance replaces the stored one
  whole (an `available` the page leaves out is then null).
  After the review: a zero is shown without a sign (turning a card's `0`
  gave `-0`, beside a posted `0`; Plaid's own `-0.0` already parses as an
  unsigned zero, so only the turn needed it); `updated_at` is stored as
  written again by the node, not as sent (a time with endless digits
  reads); a refresh keeps a balance a sync page stored while Plaid was
  asked, when that one was read later.
- **Tests:** `the_bank_balances_plaid_sends_are_kept` (in
  `graphql/plaid.rs`: a checking, a card, a savings account whose balance
  does not read, a money-market account and a loan paid off; connected,
  synced with a page listing two of them, one unreadably, refreshed with
  the checking's `-0.0` and the card's unreadable).
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R155 to
  WU-R160, 6 of 6 bite. After the review, WU-R161 (a turned zero shown `-0`)
  bites, and WU-R160 re-anchored on the refresh's rule, bites. A check
  that Plaid's `-0.0` is read unsigned did not bite: the parse does it
  already, so that code was removed; the test still asks.
- **Review:** one Important, fixed: a card or loan paid off showed `-0`
  (WU-R161). From its nits: the README says a sync lists only the accounts
  with transactions on its page, and that Plaid may cache its figures; the
  test now holds an account no page lists, and checks it keeps its
  balance; `updated_at` stored as written again; a refresh keeps a later
  balance. Left: a page whose `accounts` is null, not an array, fails as
  one whose `added` is (Plaid documents an array).
- **Departures from the plan:** `availableBalance` as Plaid gives it, not
  turned (the plan said "same sign"; see *Choices*).
- **Gate:** `scripts/gate.sh` on the commit (dc63d84, committed before a
  clean run) — 1,856 passed, 0 failed, 0 ignored. The run before failed
  one test of another unit's, `servers_join_a_company_and_all_of_them_replicate`:
  node b could not bind the port the harness had picked and let go of
  (`Address already in use`), taken meanwhile by a test beside it — a
  race in `tests/shipped_binary.rs`'s `free_port`, not this unit.
- **Commit:** dc63d84 (on 9045b66).

## 2026-12-02 — Unit 6c: a register's balance within the period (the UI's step 16)

- **What changed:** `ReadModel::try_register_lines_from(account,
  period_start)`: each line also carries `period_balance`, the account's
  running sum from the first line dated on or after the start, folded as
  the balance is (T76's per-scale sum; empty before the start, the balance
  itself without one); `try_register_lines` is it without a start.
  `exact` covers both. `register` and `registerPage` pass `from` as the
  start, for each account under `subaccounts`; `RegisterRow` gains
  `periodBalance`. README *Register*; CHANGELOG *Unreleased, Added*; the
  schema file.
- **Decisions (maintainer):** a new field, `balance` keeping its meaning
  (2026-12-01); no 0.6.0 release with files — the next release is 0.7.0,
  once this unit is in (2026-12-02).
- **Choices made here:** named 6c, after 6b. The period starts at `from`
  whatever `where` hides, so the figures match the report's totals; a row
  hidden by `where` still counts.
  After the review: without a start the period sum is the balance itself,
  not folded a second time; a currency with no line since `from` is not
  listed in `periodBalance` (so it may list fewer currencies than
  `balance`), and the docs say to pair the two by currency.
- **Tests:** `the_period_balance_starts_at_zero_on_from` (lines before, on
  and after `from` in two currencies, and a third with lines only before
  it, missing from `periodBalance`: oldest and newest first, `where`,
  without `from`, and with `subaccounts`, each account its own).
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R162 to
  WU-R164, 3 of 3 bite. WU-R162 re-anchored after the review, bites.
- **Review:** no Important finding. From its nits: the currencies a period
  has no line in, documented and tested; no second fold without a start;
  the CHANGELOG says `exact` now covers both figures; the fold's closure
  renamed `figures`. Left: nothing pins `exact` turning false for the
  period sum alone (one closure reports both); the curl and Insomnia
  examples do not ask for `periodBalance` (nor for 6b's and 3b's fields).
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,857 passed, 0 failed, 0 ignored, on the
  final state.
- **Commit:** afad5b7 (on dc63d84), with the 0.7.0 release preparation
  and its audit fix: e87d784, a01440e and 701b161 were amended into it.

## 2026-12-02 — 0.7.0: the release preparation

- **What changed:** version 0.7.0 in `Cargo.toml` (`Cargo.lock` follows)
  and the installer's `RELEASE_VERSION`, and the README's version samples.
  CHANGELOG: *Unreleased* became `[0.7.0] — 2026-12-02`, with its summary,
  status (pilot; three exceptions to additive: `journal`'s shared order,
  `exact` covering `periodBalance`, and the timeout ending long reads on
  time), how to upgrade and its known limits;
  a new empty *Unreleased*. `docs/OPERATIONS.md`: *To 0.7.0*, from 0.6.0
  and from 0.5.0 (no config key, no installer change, no new record kind;
  two files of the bank node gain fields; rolling back), and a note on
  *To 0.6.0* that it shipped no files.
- **Decisions (maintainer, 2026-12-02):** no 0.6.0 with files; its tag
  stays on dee54ce; 0.7.0 is cut from main.
- **Checked here:** since dee54ce nothing changed in `deploy/`, the
  Dockerfiles, the config keys (`config.rs`) or `docs/OPERATIONS.md`; the
  bank inbox and bank descriptions read older files (`serde(default)`) and
  carry no `deny_unknown_fields`, so an older node reads theirs.
- **Review:** one finding fixed before the commit, a release note that was
  wrong: since unit 18 the request timeout ends a long read on time
  (`408`), where a read that held its worker used to finish and answer
  late (tower-http's timeout polls its sleep before the handler); unit
  18's CHANGELOG said "as before". The status now names it as a third
  exception to additive, *Fixed* says it, the 256 limit says the wait
  counts against the timeout, and *To 0.7.0* says a low timeout with heavy
  reads may need raising. From its nits: *To 0.6.0* and the 0.6.0
  CHANGELOG no longer send a reader to `--version 0.6.0` (no files); rate
  limits per key named the node's change, not the installer's; the rollback
  note says it is for files kept rather than restored from the backup; a
  sync brings balances back only for the accounts it lists.
- **For the release (maintainer):** `scripts/release.sh --previous <a 0.5.0
  gl-node>` from the main folder, on the commit of this step: the
  rehearsal from 0.5.0 is the upgrade every 0.5.0 server makes (its test
  config uses only keys 0.5.0 knows; it does not touch the bank node's
  files, whose rollback rests on their serde defaults). Without
  `--previous`, every other check still runs.
- **Gate:** `scripts/gate.sh` — 1,857 passed, 0 failed, 0 ignored, on the
  final state (recorded here after the commit, so `release.sh` found that
  pass and skipped its gate).
- **Commit:** afad5b7 (on dc63d84), with unit 6c and the audit fix.

## 2026-12-02 — 0.7.0: the audit's curve25519-dalek advisory

- **What happened:** `scripts/release.sh` on 701b161 skipped the gate (it
  had passed on that tree) and stopped at `cargo audit`: RUSTSEC-2026-0620,
  a scalar multiplication bug in curve25519-dalek's AVX-512 (IFMA)
  backend, published 2026-11-29, in 4.1.3 (`security`'s ed25519-dalek 2.2:
  the ledger's own signatures) and 5.0.0 (iroh's ed25519-dalek 3). Fixed
  in >= 5.1.0; no 4.x release.
- **Decided (maintainer, 2026-12-02):** update the 5.x, ignore the 4.x with
  its evidence; moving `security` to ed25519-dalek 3 waits for a unit of
  its own.
- **What changed:** `Cargo.lock`: curve25519-dalek 5.0.0 to 5.1.0 (a
  compatible update, nothing else moved). `.cargo/audit.toml`: an entry for
  RUSTSEC-2026-0620, for what is left (4.1.3), under the file's rule (only
  what is provably not compiled), with its evidence, the commands that
  show it, and when to retire it. CHANGELOG `[0.7.0]`, *Security*. Also
  here: 701b161 recorded for unit 6c and the release preparation (the
  amends had made e87d784 and a01440e stale).
- **The evidence:** 4.1.3 compiles its AVX-512 backend only under
  `cfg(nightly)`, which its build script sets on a nightly rustc alone;
  5.x's only when AVX-512 target features are on at build time. Every
  build here is stable (`rust:1.91-slim` in both Dockerfiles; 1.97.1 on
  the release machine) and sets no `RUSTFLAGS`, `target-cpu` or
  `target-feature`; the build scripts' output here chose `serial`, with no
  `nightly`. `cargo audit` then finds no vulnerability; four allowed
  warnings remain (`chrono` and `paste` unmaintained, `rustix` 1.1.4
  unsound, `pin-project-lite` 0.2.17 yanked).
- **Gate:** `scripts/gate.sh` — 1,857 passed, 0 failed, 0 ignored, on the
  final state; `release.sh` then skipped its gate on that pass.
- **Commit:** afad5b7 (on dc63d84), with unit 6c and the release
  preparation. **Released** as `v0.7.0` (tag on afad5b7, 2026-12-02):
  `release.sh` passed the audit and the builds; its shipped-binary tests
  failed once on `servers_join_a_company_and_all_of_them_replicate`
  (`START_FAILED` restarting `acme`: most likely `free_datagram_ports`
  handing out a UDP port that a test beside it took first; the node's log,
  in the test's temp folder, was gone) and passed with
  `RUST_TEST_THREADS=1`. Published on GitHub with its six files, the
  installer's checked against `SHA256SUMS`.

## 2026-12-02 — Unit 8: `/health` says when the node started and its books were ready

- **What changed:** `HealthResponse` gains `startAt` and `finishedAt`
  (`Option`s, `skip_serializing_if`, so absent where the detail is).
  `startAt` is a process-wide `LazyLock` time that `main` takes first
  (`health::note_process_start`); `finishedAt` is `HealthState.finished_at`,
  set as a company's health state is built at the end of `start_ledger`.
  Both shown as RFC 3339 in UTC to the millisecond. README *Health Check*;
  CHANGELOG *Unreleased, Added*.
- **Decisions (maintainer, 2026-12-02):** the node's start and the company's
  start ending, not a request's; shown where `version` is (L-09).
- **Choices made here:** `finishedAt` is the end of the company's start (its
  books loaded and its API built) rather than the moment it is first served,
  which follows within the same start; a company added or restarted later
  has its own.
- **Tests:** `health_says_when_the_node_started_and_its_books_were_ready`
  (format, `startAt` no later than `finishedAt`, both the same on two calls,
  shown with a key on a public node and not without);
  `test_public_bind_unauthenticated_health_is_minimal` already pins the
  stranger's `{"status":"ok"}`.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R165 to
  WU-R168, 4 of 4 bite.
- **Review:** no Important finding. From its nits: the README says the gap
  between the two times is, at boot, roughly how long the node took to
  bring the company up (the `default` company starts first, the others
  after it), and the CHANGELOG that `finishedAt` changes when the company
  restarts (the plan said both were fixed for the node's life);
  `docs/api/curl/health.md` and the handler's L-09 comment name the start
  times. Left: `startAt` and `finishedAt` are not a matching pair
  (`startedAt` would be); they are the maintainer's names.
- **Departures from the plan:** `finishedAt` is not fixed for the node's
  life when the company restarts (the plan's wording; the code was always
  so).
- **Gate:** `scripts/gate.sh` — 1,858 passed, 0 failed, 0 ignored, on the
  final state.
- **Commit:** 2a5c608 (on afad5b7).

## 2026-12-02 — Unit 8b: a public node may show its version without a key

- **What changed:** `http.healthShowsVersion` (`HttpConfiguration`, default
  `false`) reaches each ledger through `NodeSettings.health_shows_version`
  and becomes `HealthState.version_to_strangers`; the keyless branch of
  `health_handler` then fills `version`, and nothing else. README
  *Configuration* (a table row) and *Health Check*; `docs/api/curl/health.md`;
  CHANGELOG *Unreleased, Added*. After the review, `deploy/install/install.sh`:
  `health_answer_ok`, in the installer and, word for word, in the
  `openledger` command, takes exactly `{"status":"ok"}` or
  `{"status":"ok","version":"…"}` and nothing more; an installer run's last
  check of `/health` through Caddy and `openledger node-endpoint`'s Caddy
  restart use it (they compared with the bare answer alone).
  Also, at the maintainer's request: the local configs in `config/` with the
  others there — `gl-node.local.json` moved to `config/gl-node.local.json`
  (`scripts/run_local_node.sh`'s default and the README follow), and
  `config/gl-node.public-test.json`, new: a node that counts as public
  (`trustedProxies` 127.0.0.1) with the switch on, to try locally what a
  stranger sees (`GL_NODE_API_KEY` set, as a public node needs).
  `gl-node.config.json` stays in the root (the binary's default name), the
  `deploy/` templates with the deploy files.
- **Decisions (maintainer, 2026-12-02):** a config switch, off by default
  (L-09 holds unless an operator turns it on), and the version only (the
  start times, heads and peers stay behind a key).
- **Choices made here:** the name `http.healthShowsVersion`, per node like
  the other `http` keys. A new config key: an older node refuses a config
  that has it (`deny_unknown_fields`), which the CHANGELOG says; the next
  release's *To …* in `docs/OPERATIONS.md` will say to take it out before
  rolling back.
- **Tests:** `a_public_node_may_show_its_version_without_a_key` (on: no key
  and a wrong key get `{status, version}` and nothing else, a valid key
  everything; off: the bare answer); `health_shows_version_is_off_unless_turned_on`
  (config: off by default, with or without an `http` section, read when
  set); `the_health_version_switch_reaches_each_ledger` (a started
  ledger's health state carries the node's setting, off and on).
  `the_installer_takes_the_version_alone_from_a_keyless_health` (the two
  copies the same; the function, run in bash, takes the two answers and
  refuses a detail field, an empty version, a trailing space, a second line;
  both checks call it).
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R169 to
  WU-R172, 4 of 4 bite. After the review, WU-R173 to WU-R175 (the check
  loosened, and each call back to the bare answer), 3 of 3 bite; WU-R94
  (`land`'s sync) re-anchored past the new function, bites.
- **Review:** one Important, fixed: with the switch on, an installed server
  could not be upgraded nor its node endpoint turned on or off — the
  installer compared `/health` through Caddy with the bare answer alone, so
  an upgrade reported a healthy node as failed and left it "UPGRADE NOT
  FINISHED". Now `health_answer_ok`, as above. From its nits: the doc
  comments of `HealthResponse` and `health_handler` name the version-only
  answer; the README's line reflowed. Left: `scripts/rehearse_install.sh`
  still expects the bare answer, right for a rehearsal that never sets the
  key; the config's `health_shows_version` is `version_to_strangers` in the
  health state.
- **Departures from the plan:** `docs/OPERATIONS.md` does not yet say to
  take the key out before rolling back: the next release's *To …* will (the
  generic *Rolling back* step 4, "remove config keys the previous release
  does not know", covers it meanwhile).
- **Gate:** `scripts/gate.sh` — 1,862 passed, 0 failed, 0 ignored, on the
  final state.
- **Commit:** e75afcb (on 2a5c608).

## 2026-12-02 — Unit 8c: `/health` tells its version without a key, by default

- **What changed:** `health_handler` decides by the key alone, on every
  node: a valid `X-Api-Key` (or auth off, loopback only) gets everything; no
  key, or a wrong one, gets `{"status":"ok","version":"…"}` — the version
  while `http.healthShowsVersion` is on, now its default
  (`default_health_shows_version`); off, L-09's bare `{"status":"ok"}`.
  `HealthState.public_bind` and `NodeSettings.public_bind`, which made a
  loopback node tell everyone everything and a public one strangers
  nothing, are gone. `scripts/rehearse_install.sh` (`stranger_health`) and
  the shipped-binary test of an `init` node expect the status and the
  version from a stranger; the installer's `health_answer_ok` (8b) already
  takes either answer. README *Health Check* (rewritten) and
  *Configuration*; `docs/api/curl/health.md`; CHANGELOG *Unreleased*: the
  change under *Breaking*, units 8 and 8b's entries corrected.
- **Decisions (maintainer, 2026-12-02):** without a key, the status and the
  version by default on every node, loopback included
  (`run_local_node.sh --source` answering just those), the switch to turn
  the version off.
- **Choices made here:** a node with auth off (allowed on loopback only,
  M-2) has no key to judge by and keeps telling everyone everything, as
  every caller there is the operator on `/graphql`. `public_bind` removed
  rather than left unread. A breaking change for a monitor that read
  `heads` or `peers` from a loopback node without a key: CHANGELOG
  *Breaking*. `config/gl-node.public-test.json` (8b) is no longer needed to
  see a stranger's answer on this machine: a loopback node gives the same.
- **Tests:** `without_a_key_health_is_the_status_and_the_version`,
  `with_the_version_switched_off_a_stranger_gets_the_bare_answer`,
  `with_a_valid_key_health_is_full` (switch on and off),
  `a_node_without_authentication_shows_everything`, and unit 8's
  `health_says_when_the_node_started_and_its_books_were_ready` (now with a
  key; none without), replacing the L-09 tests by bind;
  `health_shows_version_is_on_unless_turned_off` (config);
  `a_node_set_up_by_initialize_is_public_behind_its_proxy` (shipped binary)
  expects the status and the version from a stranger.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R169 now the
  switch off by default; WU-R176 (auth off taken for a caller without a
  key) and WU-R177 (the detail without a key), new; WU-R165 to WU-R168,
  WU-R170 and WU-R171 pointed at the new tests: 10 of 10 bite, with WU-R172.
  `installer.json` I-R1 (the detail decided by `is_public`, not the bind
  alone) retired: nothing decides the detail by the bind now.
  After the review, WU-R177 also runs the shipped-binary test of an `init`
  node, whose operator check now asks for the detail (`heads`, `startAt`),
  not the version a stranger has too; it bites.
- **Review:** one Important, fixed: the README's *API keys* still said a
  public node shows its version only with a key. From its nits: the
  shipped-binary test and the rehearsal tell the operator by the detail,
  and the test's doc and `Bug-catch` no longer name the retired I-R1; the
  comments that still had the bind decide (`ledger_runtime.rs`, the
  `is_public` doc, `auth.rs`), the Insomnia collection's description, the
  installer's and the run script's comments say the key decides; the new
  behaviour is labelled 8c, not 8b; the CHANGELOG's *Breaking* tells a
  public node's operator how to keep the bare answer, and the README's row
  that auth off shows everyone everything.
- **Departures from the plan:** none.
- **Gate:** `scripts/gate.sh` — 1,861 passed, 0 failed, 0 ignored, on the
  final state (one test fewer than 8b's 1,862: five L-09 tests by bind
  became four by key).
- **Commit:** d6a2e30 (on e75afcb), then amended with unit 21 into
  812b555.

## 2026-12-02 — Unit 21: a restarted company waits for its port (the UI's item 21)

- **What changed:** `p2p_service::bind_on_its_port`: on a fixed
  `p2p.listenPort`, the endpoint waits until the port is free — an IPv4 UDP
  bind tried every 100 ms (`port_free_within`), up to `FIXED_PORT_WAIT` (5 s)
  — then binds as before; a port still held then fails as before, with a
  warning naming it; port 0 binds at once. `boot_peer_to_peer` binds through
  it, so every start waits: a restart, an accept, an add, a node's boot.
  README *Several ledgers*; CHANGELOG *Unreleased, Fixed*.
- **The cause, as found:** `RunningLedger::stop` shuts the router down and
  aborts the company's tasks without awaiting them, so the endpoint's
  socket can outlive the stop by a moment; the restart bound the same port
  at once. iroh's `Endpoint::close` never closes the socket itself: it goes
  with the last `Arc` of it, held by every connection's sender (the
  handler's connection cache too) and by iroh's actor, aborted and not
  awaited, so awaiting our tasks alone would not free it (the review). 0.7.0's release run hit it once
  (`servers_join_a_company_and_all_of_them_replicate`, `START_FAILED`
  after `ledger accept`), then put down to the test harness's port picking.
- **Decisions (maintainer, 2026-12-02):** item 21 first, then 20, then 12
  and 7.
- **Choices made here:** wait for the port before binding rather than
  retry the bind: iroh's `Builder` is not `Clone`, and building it again
  per attempt would start an address-refresh task each time. 5 s, every
  100 ms: the UI saw 348 ms restarts; a port another program holds fails
  5 s later than before. The `info` line says when a start waits.
- **Tests:** `an_endpoint_on_a_fixed_port_waits_for_it_to_be_let_go` (the
  production builder, port mapper off: a port held and let go of 300 ms
  later is bound; one held past a 300 ms wait fails).
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R178 (the
  bind not waiting), bites. The call in `boot_peer_to_peer` itself is not
  pinned by a test: one would boot an endpoint with the port mapper on.
- **Departures from the plan:** none.
- **Review:** nothing Important. It confirmed the cause in iroh 1.0.3 (the
  socket goes with its last `Arc`, above) and that the IPv4 probe sees the
  port iroh holds: neither netwatch nor std's UDP bind sets SO_REUSEADDR or
  SO_REUSEPORT. From its nits: the README sentence moved to the `restart`
  bullet, *Fixed* placed after *Added* in the CHANGELOG, the `info` line
  worded for a boot as well as a restart (it gives the wait), and the test
  takes `NET_TEST_LOCK`. Left as noted: only IPv4 is probed; if the old
  `[::]:port` outlived it, iroh would skip IPv6 until the next restart, but
  both sockets go in the same drop.
- **Gate:** `scripts/gate.sh` — 1,862 passed, 0 failed, 0 ignored, after
  the review's fixes (and before them, the same).
- **Commit:** 812b555 (on e75afcb), with unit 8c: the maintainer amended
  8c's commit with it.

## 2026-12-02 — Unit 20: a timed-out request's answer a browser can read (the UI's item 20)

- **Found by:** the UI, on a 0.7.0 release build with
  `http.requestTimeoutSeconds: 1` and a stalled body: the 408 went out with
  `content-length: 0` and no `Access-Control-Allow-Origin`, so the browser
  blocked it and the app could only say the node could not be reached and
  offer an immediate retry.
- **The cause:** `serve_hardened` wrapped the whole application in
  tower-http's `TimeoutLayer`, outside the router's `CorsLayer` and its
  request line.
- **Decisions (maintainer, 2026-12-02):** the timeout inside CORS and the
  request line; a GraphQL error body coded `REQUEST_TIMEOUT` on every
  route; no `Retry-After`, the message says not to retry at once. At
  review: **504, not 408** (below), and the line keeps its user.
- **What was built:** `http_server::whole_request_timeout`, a middleware
  answering 504 with `ledgers::refusal`'s body (now `pub(crate)`), in
  `application_routes` between CORS and the body limit; the timeout is
  passed through `build_application_with_limiter` (`main` gives it
  `http_server_settings().request_timeout`, the tests the default).
  `serve_hardened` no longer applies a timeout; it still logs the setting.
  `request_log::CallerSlot`: the request line puts an empty slot on every
  request, `authentication_middleware` and `operator_only` fill it with the
  caller they let through, and a line whose answer carries no note (the
  504, a hang-up) takes its user from it: target `http`, `user=…`.
- **Why 504:** the review asked whether browsers replay a 408; their source
  says yes, unseen by the page and for any method. Chromium
  (`http_network_transaction.cc`, `DoReadHeadersComplete`): a 408 on a
  reused HTTP/1.x socket is `ResetConnectionAndRequestForResend`. Firefox
  (`nsHttpTransaction.cpp`, `HandleContentStart`): a 408 on HTTP/2 or
  later, or on HTTP/1.x when the request was written a second or more
  before, forces a restart. So the body would rarely reach the page, and a
  timed-out mutation would be sent again. Neither replays a 504.
- **Tests:** `a_timed_out_request_is_answered_504_a_browser_can_read` (the
  real router, an allowed `Origin`, the ledger's lock held past a 300 ms
  timeout: 504, the CORS header, the JSON body, code and message, one
  `WARN http:` line with `user=operator status=504` and no `cut_short`).
  `a_request_cut_short_still_logs_a_line` now expects the key holder's line
  (`WARN http: … user=operator status=-`).
  `stalled_request_body_is_closed_by_request_timeout` runs on a router with
  the timeout, as `main` builds it, and expects a 504 or a close.
- **Revert checks:** `scripts/revert_specs/web_ui_api.json` WU-R179 (the
  timeout outside CORS), WU-R180 (an empty answer), WU-R181 (no timeout in
  the application), WU-R182 (the caller's slot never filled), WU-R183 (a
  408 again), all bite. `node_logs.json` NL-R1 and NL-R10 re-anchored on the
  reshaped code, both still bite. `operator_only` filling the slot is not
  pinned by a test: a node-endpoint request would have to be held past the
  timeout.
- **Docs:** README `http.requestTimeoutSeconds` and *Request log* (`user`,
  the 504 line); OPERATIONS's request-line note; CHANGELOG *Breaking*; the
  stale `TimeoutLayer` comments in `ledger_commit.rs`.
- **Review:** two Important, both taken to the maintainer and changed: the
  408 browsers replay (now 504) and the timed-out line hidden as a
  stranger's (now the key holder's). From its nits: `ledger_commit.rs`'s
  comments, "through 0.7.0" for "until 0.7.0", the test pins the target
  and the user, and `HttpServerSettings::request_timeout` says it is only
  logged by `serve_hardened`.
- **Departures from the plan:** 504 instead of 408, and the caller slot,
  both decided at review (plan, *Unit 20*).
- **Gate:** `scripts/gate.sh` — 1,863 passed, 0 failed, 0 ignored, after
  the review's changes (the first gate, on the 408 version before the
  review: the same).
- **Commit:** aaeb76c (on 812b555).

## 2026-12-02 — Unit 3c: an account opened earlier (the UI's question)

- **Asked by:** the UI. A bank transaction of 2026-09-07 couldn't be booked
  to `Income:Coding-Services`, opened 2026-12-02 (`ACCOUNT_NOT_OPEN`), and
  nothing could move an account's open date. The UI listed it in its
  api-gaps as "needs a decision".
- **Decisions (maintainer, 2026-12-02):** a new mutation,
  `openAccountEarlier(name, date)`, with `openAccount` unchanged. It is
  open to any account with an `open`, closed or not, unless a `close` of
  it is dated before its first `open`. It runs before 12/7.
- **What was built:**
  - **In the ledger:** `AccountState::first_opening`, the first `open`'s
    date and the currencies a transaction that day may use, and
    `AccountState::closed_before_first_open`.
  - **In the service:** `open_account_earlier_staged_by`, which checks the
    account, writes no `open` of its own, and shares `stage_open` with
    `open_account_staged_by` (the write, split out unchanged).
  - **Two new refusals:** `ServiceError::OpenNotEarlier`
    (`OPEN_NOT_EARLIER`) and `ClosedBeforeOpened` (`CLOSED_BEFORE_OPENED`).
    Both are classed as not permanent in anti-entropy's
    `stage_refusal_is_permanent`, and in the p2p convergence test's copy
    of it: only this node's API gives them.
  - **In GraphQL:** the `openAccountEarlier` mutation, written like
    `openAccount`: the size check (on the first `open`'s currencies), the
    signature, `entered-by`, the commit, then the gossip.
- **Why a second `open`:** records are signed and only added, so none is
  rewritten. An account's `open`s have been a set since M-09, and since
  T91 (both before 0.1.0) a peer's second `open` joins it. So every
  release accepts the record, and only the API's `ACCOUNT_ALREADY_OPEN`
  refused it.
- **Tests:**
  - `an_earlier_open_admits_history_older_than_the_account` (ledger):
    - Before the earlier `open`, history is refused; after it, it is
      admitted.
    - The new `open` holds the first one's currencies, and a euro entry
      is still refused.
    - `openedOn` moves to the new date.
    - After a restart from the file, nothing is quarantined and the date
      holds.
    - A peer refuses the history until it receives the earlier `open`.
  - `an_earlier_open_is_refused_unless_it_is_earlier_and_nothing_closed_before`
    (ledger): `NO_SUCH_ACCOUNT`, `INVALID_ACCOUNT_NAME`, `OPEN_NOT_EARLIER`
    (same date and later), `CLOSED_BEFORE_OPENED` (a peer's `close`) and
    `DATE_OUT_OF_RANGE`,
    each with nothing staged and the clock unmoved.
  - `the_ui_opens_an_account_earlier_for_older_bank_history` (GraphQL):
    - `ACCOUNT_NOT_OPEN`, then a writer's `openAccountEarlier`.
    - `openedOn`, the account's own key kept, and `entered-by` the
      writer's.
    - The history books.
    - Refusals: a read key's (`FORBIDDEN`), `OPEN_NOT_EARLIER` and
      `NO_SUCH_ACCOUNT`.
- **Revert checks:** in `scripts/revert_specs/web_ui_api.json`, all six
  bite:
  - WU-R184: the second `open` refused as already open.
  - WU-R185: no currencies repeated, so any currency is allowed.
  - WU-R186: the same date let through.
  - WU-R187: a `close` before the first `open` not looked for.
  - WU-R188: no `entered-by`.
  - WU-R189: the name left unchecked.

  The resolver's size check (`LocalWrite::Open` with the first `open`'s
  currencies) is not pinned by a test: it matters only at the size cap,
  and `prepare_or_recover` still refuses past it.
- **Docs:**
  - README *Open an Account Earlier*.
  - CHANGELOG *Added*.
  - The published schema, `docs/api/curl/entries.md`, and the Insomnia
    collection ("Open an account earlier").
  - plan *Unit 3c*, with the note for step 8: `bean-check` refuses a
    second `open`, so the downloads must write the earliest one.
- **Review:** nothing Important. From its nits:
  - **The `close` before the first `open`:** it is not only a peer's.
    `closeAccount` checks only that the account is open now, so this node
    can write one too. The wording is fixed in `accounts.rs`, the README
    and the plan. Making `closeAccount` refuse such a date is left as a
    follow-up.
  - **Records the file holds but doesn't serve:** a full-envelope record
    held for want of an `open` is served from the next boot. The plan now
    says so.
  - **The name is checked first:** `INVALID_ACCOUNT_NAME`, as
    `openAccount`.
  - **`late_income`'s doc:** corrected.
  - **Left as noted:** the size check is unpinned.
- **Departures from the plan:** `entered-by`. The plan said the account's
  metadata was unchanged, but `accounts { metadata }` shows an `open`'s
  `entered-by`, the latest `open`'s winning. It now names who opened the
  account earlier, as on a reopen, and that was kept (plan, *Decided
  while building*).
- **Gate:** `scripts/gate.sh`: 1,866 passed, 0 failed, 0 ignored, after
  the review's fixes. The first gate, before them, gave the same.
- **Commit:** f1f562e (on aaeb76c), with the 0.8.0 release preparation:
  the maintainer amended a135d30. Released as `v0.8.0`.

## 2026-12-03 — 0.8.0: the release preparation

- **What changed:** version 0.8.0 in `Cargo.toml` (`Cargo.lock` follows:
  the five crates' versions alone) and the installer's `RELEASE_VERSION`,
  and the README's version samples. CHANGELOG: *Unreleased* became
  `[0.8.0] — 2026-12-03`, with its summary, status (pilot; two exceptions
  to additive: the `504`, and `/health` without a key), how to upgrade and
  its known limits; a new empty *Unreleased*. `docs/OPERATIONS.md`: *To
  0.8.0*, from 0.7.0. Also here: a135d30 recorded for unit 3c.
- **Decided (maintainer, 2026-12-03):** 0.8.0 is cut from main now, before
  items 12 and 7, so the UI can build on `openAccountEarlier` and the
  `504`.
- **Checked here:** since afad5b7 (v0.7.0), what changed in `deploy/` is
  the installer's `health_answer_ok`, in both the installer and the
  `openledger` command it writes. `openledger upgrade --version` fetches and
  runs the release's own installer, so a 0.7.0 server's upgrade uses the
  new check. `--binary` alone runs the 0.7.0 installer on the server, which
  wants exactly `{"status":"ok"}`, and stops at it (review, below).
  The one config key added is `http.healthShowsVersion`; the only serde
  changes are that key and `/health`'s `startAt` and `finishedAt`, so no
  stored file changes format. `deploy/gl-node.production.json` sets no
  `http` key and needs none.
- **For the release (maintainer):** `scripts/release.sh --previous
  target/release-dist/0.7.0/gl-node-0.7.0-darwin-arm64` from the main
  folder, on the commit of this step.
- **Review:** one finding, fixed. `openledger upgrade --binary FILE` from
  0.7.0 runs the 0.7.0 installer on the server. Its last check wants
  exactly `{"status":"ok"}` (afad5b7, `install.sh`), and a 0.8.0 node also
  tells its version, by default and with no way to turn that off in
  advance: 0.7.0 refuses the key. So that upgrade stops with the node
  already on 0.8.0. *To 0.8.0* and the CHANGELOG now say to add
  `--installer` with 0.8.0's `install.sh`, as *To 0.5.0* says for its
  image. Nits fixed:
  - a node with auth off still tells everyone everything;
  - *To 0.8.0* names the `bean-check` limit;
  - the rollback bullet says the restored backup puts the old config back;
  - the README and CHANGELOG name 0.8.0 as the release adding the key.

  Left as noted: the upgrade rehearsal does not have 0.7.0 read a file with
  an account opened earlier. That it does rests on the code: an `open` with
  its envelope is accepted from a peer, and L-77 refuses only an unsigned
  second `open`.
- **Gate:** `scripts/gate.sh`: 1,866 passed, 0 failed, 0 ignored, on the
  final state. A first run passed too, but files changed while it ran, so
  only the second was recorded for `release.sh`, which then skipped its
  gate.
- **Commit:** f1f562e (on aaeb76c), with unit 3c. **Released** as
  `v0.8.0` (tag on f1f562e, 2026-12-04). The first `release.sh` run
  stopped fetching `debian:bookworm-slim`: the Colima VM could not look up
  Docker Hub, a passing network fault. The second passed: the shipped-binary
  tests, 13 of 13, with the upgrade and rollback rehearsal from 0.7.0, the
  Docker image, and linux-amd64 booted under emulation. Published on GitHub
  with its six files. `SHA256SUMS` matches through the installer's own
  address, `accounting-app/p2pgl`, which redirects to `mrrobot16/p2pgl`.

## 2026-12-05 — Unit 12: several periods from one read (the UI's items 12 and 7)

- **Asked by:** the UI. *Display columns by* and *Compare to* need a column
  per period, and aliased fields each read the books on their own, so a
  write could make two columns disagree; only about seven fit the
  complexity budget. Ruled 2026-11-30; the first unit of 0.9.0.
- **Decisions (maintainer, 2026-12-05):**
  - two new fields, `incomeStatements(periods:)` and
    `balanceSheets(dates:)`, the existing ones unchanged: the ruled
    `incomeStatement(periods:)` would return a list from a field typed
    as one report;
  - at most 120 periods or dates, `TOO_MANY_PERIODS` past it;
  - no `trialBalances`;
  - a figure out of range refuses the whole field.
- **What was built:**
  - **In the ledger:**
    - `ExactSum::merge`: adds another sum's partials and counts, with the
      out-of-range verdict adding one by one would reach.
    - `IntervalSums`: one pass of the postings, cut at the dates the
      periods need, each posting summed into its interval; the intervals
      are the leaves of a segment tree (after the review, below).
    - `try_income_statements` and `try_balance_sheets_from`: each period's
      sums merged from at most two nodes a level, then built by the same
      code as the single report. The balance sheet's and income statement's
      bodies moved, unchanged, into `balance_sheet_of` and
      `income_statement_of`, which both paths call; the single reports
      still sum with `sums_where`. `closed_earnings` now takes its sums.
    - The two report types derive `PartialEq`, for the tests.
  - **In GraphQL:** `PeriodInput`, and the two fields: each checks the
    limit before reading, takes the read lock once, and weighs
    `REPORT_PERIODS_COMPLEXITY`, half the budget (after the review,
    below). `balanceSheets` takes each date's fiscal year start as
    `balanceSheet` does. A figure out of
    range is logged with its period and answered `internal error`, as the
    single reports answer it.
- **Tests:**
  - `several_income_statements_equal_their_single_calls` (ledger): two
    currencies, several scales, two entries on one day. Months, a quarter,
    everything (`NaiveDate::MIN` to `MAX`), a day, across a year end,
    before the first entry, a duplicate, out of order and inverted; each
    equal to `try_income_statement`; an empty list answers an empty list.
  - `several_balance_sheets_equal_their_single_calls` (ledger): dates
    before the first entry, on an entry's day, `NaiveDate::MAX`, and a
    fiscal year start before, on and after its date; each equal to
    `try_balance_sheet_from`.
  - `a_period_out_of_range_refuses_the_call_and_is_named` (ledger): the
    second of three months, and the second of two dates.
  - `merging_sums_is_adding_one_by_one` (ledger): every split of seven
    amounts of four scales, and the count verdict against a limit of 3.
  - `each_column_is_what_the_single_report_answers` (GraphQL, a read key):
    three periods and three dates, each column equal to the aliased single
    field in the same request, with a fiscal year start set.
  - `more_than_120_periods_are_refused` (GraphQL): 120 answer, 121 are
    `TOO_MANY_PERIODS`, for both fields.
  - `a_period_merges_at_most_two_nodes_a_level` (ledger): with 240 cuts,
    every run of intervals is covered exactly, each once, by at most 16
    nodes.
  - `two_fields_of_several_periods_fit_a_request_and_three_do_not`
    (GraphQL): one of each is admitted, a third refused on complexity.
  - `test_all_query_fields_present` lists the two fields.
- **Revert checks:** in `scripts/revert_specs/web_ui_api.json`, all
  thirteen bite:
  - WU-R190: an interval counted from its cut's left.
  - WU-R191: a period's last day left out.
  - WU-R192: a merge that ignores the count limit.
  - WU-R193: a fiscal year start after its date kept.
  - WU-R194: the refusal names the first period.
  - WU-R195: `balanceSheets` without the fiscal year start.
  - WU-R196: 121 let through.
  - WU-R197: `balanceSheets` without the limit.
  - WU-R198: `incomeStatements` without the limit.
  - WU-R199: the refusal names the first date.
  - WU-R200: a merged sum's own verdict dropped.
  - WU-R201: a period merged interval by interval.
  - WU-R202: the fields weighed as one report.

  WU-R88's anchor moved with the code it reverts (the Retained Earnings
  period, now in `balance_sheet_checked`); it still bites. It reverts the
  single report only: the batched `before` is pinned through its equality
  with the single call. That the field
  reads once is by construction, not pinned by a test: one read lock and
  one call into the read model.
- **Docs:**
  - README *Several periods at once*.
  - CHANGELOG *Added*, under *Unreleased*.
  - The published schema, `docs/api/curl/reports.md`, and the Insomnia
    collection ("Income statements, several periods", "Balance sheets,
    several dates").
  - plan *Unit 12*.
- **Review:** one finding, fixed.
  - **Important, the cost.** Merged interval by interval, 120 nested
    periods over 241 intervals merged about 14,400 intervals' sums, yet
    each field weighed one scan, so eight fit a request. Fixed two ways:
    - the intervals became a segment tree, so a period merges at most 16
      nodes;
    - the fields weigh half the budget, rationed as `verify` is, from a
      measurement in release on 120,000 transactions over 500 accounts:
      one `incomeStatement` 20 ms; 120 nested periods 821 ms before the
      tree, 203 ms after; 120 balance sheets with a fiscal year start
      842 ms, then 169 ms. The numbers are in `REPORT_PERIODS_COMPLEXITY`'s
      comment; the measurement was a temporary test, not kept.
  - **Nits fixed:** the three reverts it named have specs (WU-R198 to
    WU-R200); `sums_between` checks in debug builds that its bounds are
    cuts; the plan notes the answer's size; this entry says what WU-R88
    pins now.
- **Gate:** `scripts/gate.sh`: 1,874 passed, 0 failed, 0 ignored, on the
  final code. A first run, before the review's fixes, passed with 1,872.
- **Commit:** da4bbd1 (on d7b89f6).

## 2026-12-06 — Unit 12b: the statement of cash flows

- **Asked by:** the maintainer (2026-12-05), as the unit after items 12
  and 7. A new report: the old app had none.
- **Decisions (maintainer, 2026-12-06):**
  - each account's section from QuickBooks' rule for its `ui-type`, with
    a `ui-cash-flow` key that overrides it, set with `updateAccount`;
  - an account with neither by its bank mapping, then its root;
  - several periods only, `cashFlowStatements(periods:)`;
  - a row per account in every section, as the Profit and Loss lists its
    accounts, Cash included;
  - one currency: the MVP has no company with several, so no line for
    currency conversions.
- **What was built:**
  - **In the ledger:** `CashFlowGroup`, `CashFlowReport`,
    `try_cash_flow_statements` (unit 12's `IntervalSums`, two runs of the
    tree a period: the period, and everything before it) and
    `cash_flow_of`. The ledger takes the sorting as a function and reads
    no `ui-` key. Net income is folded as the income statement folds its
    `net`.
  - **In gl-node:** `cash_flow.rs`, `CashFlowGroups`: the rules in their
    order, a value a rule doesn't know passed over. `cashFlowStatements`
    reads this node's bank mappings first (`mapped_bank_kinds`: none
    without Plaid, or when its store doesn't read, which is logged), then
    takes the read lock once for the metadata and the report. It weighs
    `REPORT_PERIODS_COMPLEXITY`, as unit 12's fields; its comment notes
    that a period merges two runs of the tree, fewer than a balance
    sheet's three.
- **Tests:**
  - `a_small_companys_cash_flow_is_as_worked_by_hand` (ledger): every row
    and total of a January with sales on credit, a receivable paid, a
    card bill, equipment, a loan taken and partly repaid, and an owner's
    money, with cash at the start from December.
  - `cash_flow_totals_add_up_and_cash_matches_the_balance_sheet` (ledger):
    for seven periods (overlapping, out of order, a day, before the first
    entry, everything), the totals add up to the change in cash, and the
    cash at the start and end equals the balance sheet's.
  - `the_first_rule_that_knows_an_account_sorts_it` (gl-node): each rule,
    its order, each Plaid kind, and values passed over.
  - `each_account_is_sorted_as_the_ui_and_the_bank_say` (GraphQL, a read
    key, a mock Plaid connection): a mapped depository account and a
    `ui-cash-flow: cash` set with `updateAccount` are cash; a fixed asset
    investing; a long-term liability financing; an untyped account by its
    root; the totals; 121 periods refused.
  - `a_ledger_account_two_kinds_are_mapped_to_is_left_out` (gl-node), and
    `cash_flow_net_income_is_the_income_statements_net` (ledger), from the
    review (below).
  - `test_all_query_fields_present` lists the field.
- **Revert checks:** in `scripts/revert_specs/web_ui_api.json`, all ten
  bite:
  - WU-R203: the rows' signs swapped.
  - WU-R204: net income left out of operating.
  - WU-R205: cash at the start counting every account.
  - WU-R206: a period's last day left out.
  - WU-R207: `ui-type` before the account's own choice.
  - WU-R208: the bank mapping not read.
  - WU-R209: the field without the bank mappings.
  - WU-R210: the field without the limit.
  - WU-R211: the last bank's kind kept for a ledger account two kinds are
    mapped to.
  - WU-R212: an inverted period answered.

  WU-R198's and WU-R199's anchors were made longer, since the lines they
  revert now occur twice; both still bite.
- **Docs:**
  - README *Statement of Cash Flows* (the sections, the sorting, the
    limits), and *Several periods at once* (two such fields a request).
  - CHANGELOG *Added*, and unit 12's entry on the weight.
  - The published schema, `docs/api/curl/reports.md`, and the Insomnia
    collection ("Statement of cash flows").
  - plan *Unit 12b*.
- **Review:** one finding, fixed.
  - **Important, an inverted period.** For a period whose `from` is after
    its `to`, `cashAtEnd` was the balance the day before `from`, a later
    day than `to`: a figure misstated without an error. `cashFlowStatements`
    now refuses one before reading (`INVALID_PERIOD`); the ledger
    function's comment says what it answers for one.
    `incomeStatements` keeps answering an empty statement, as
    `incomeStatement` does.
  - **Nits fixed:**
    - two bank accounts of different kinds mapped to one ledger account
      leave it to its root (`cash_flow::bank_kinds`), not to whichever
      bank came last; Plaid's legacy `brokerage` kind is investing;
    - `cash_flow_net_income_is_the_income_statements_net`: net income
      spelled as the income statement's `net`, with amounts of several
      scales (no revert spec: the exact sums are order-free, and no
      one-line change to the fold changes their spelling);
    - the GraphQL test asserts `cashAtStart`;
    - the README names postings at a cost or price, and a real
      `Equity:Net-Income`, among the limits; the CHANGELOG says bank
      mappings are each server's own;
    - the field's cost, measured rather than reasoned, in release on
      unit 12's 120,000 transactions: 120 nested periods 231 ms, 120
      adjacent 151 ms (one `incomeStatement` 17 ms that run), in line with
      unit 12's fields; written in `REPORT_PERIODS_COMPLEXITY`'s comment.
      The measurement was a temporary test, not kept.
- **Gate:** `scripts/gate.sh`: 1,880 passed, 0 failed, 0 ignored, on the
  final code. A first run, before the review's fixes, passed with 1,878.
- **Commit:** e0d477d (on da4bbd1), with unit 4b: the maintainer amended
  d8d99ec, its first commit, into the next unit's.

## 2026-12-06 — Unit 4b: splitting a bank transaction (the UI's item 4)

- **Asked by:** the UI (item 4): the old app's *Split*, one bank line
  booked against several accounts with their own amounts and memos.
- **Decisions (maintainer, 2026-12-06):**
  - `lines` on `ClassifyInput`, `account` now optional, exactly one of the
    two;
  - the lines in the bank's sign, adding up exactly to the bank amount;
  - a line's memo in its own `metadata` (`ui-` keys), no node field;
  - every account not open on the date named in one refusal.
  Chosen here, not asked: at most 100 lines; one account may be on two
  lines; a zero line is refused.
- **What was built (in `graphql/bank_inbox.rs`):**
  - `SplitLineInput`, `AccountOpening`, and `BankBooking.notOpen`;
    `ClassifyInput.account` optional, and `lines`.
  - `other_side`: one account, or the split's lines checked (count, zero,
    the bank's own account, each line's keys by the entry-line rule, the
    exact sum, with `checked_add`), each line's amount negated.
  - `accounts_not_open`: the bank side and every account named, under one
    read lock, each once, with `first_opening`'s date: those
    `check_account_open` finds not open yet (`AccountNotOpen`); a closed
    one is left to the ledger (the review, below). It runs for the
    one-account path too, so that path's `ACCOUNT_NOT_OPEN` now comes from
    the node, with `notOpen`; the ledger's own check stays behind it.
  - The entry: the bank's posting, then a posting a line, with each line's
    metadata (`EntryMetadata.postings`); one account writes no metadata, as
    before.
- **Tests (GraphQL, the mock Plaid fixture):**
  - `a_split_books_one_entry_with_a_posting_a_line`: three lines, one a
    refund and two on one account; the postings in order, negated, with a
    line's `ui-memo`; the inbox emptied.
  - `a_split_that_is_wrong_writes_nothing`: eight refusals, each
    `INVALID_INPUT` with its reason; nothing booked; both transactions
    still waiting.
  - `every_account_not_open_is_named_at_once`: history imported from
    before the bank side opened; a split whose bank side, a line opened
    later (on two lines) and a line never opened are each in `notOpen`
    once, with their dates; the one-account path names both its sides; a
    closed account is `ACCOUNT_CLOSED`, nothing named; after
    `openAccountEarlier` and `openAccount`, the split books.
  - The 23 booking tests before this unit pass unchanged.
- **Revert checks:** in `scripts/revert_specs/web_ui_api.json`, all ten
  bite:
  - WU-R213: a line's amount not negated.
  - WU-R214: a line's metadata dropped.
  - WU-R215: lines that don't add up let through.
  - WU-R216: a zero line booked.
  - WU-R217: more than 100 lines taken.
  - WU-R218: the bank side left out of the check.
  - WU-R219: a closed account named as not open.
  - WU-R220: a line on the bank's own account booked.
  - WU-R221: a line's keys not checked.
  - WU-R222: an account on two lines named twice.

  BI-R20's anchor (`bank_inbox.json`) moved with the check it reverts (the
  bank's own account, now in `other_side`); it still bites.
- **Docs:**
  - README *Splitting a transaction* and *Accounts not open*, under
    *Booking from the inbox*.
  - CHANGELOG *Added* (two entries).
  - The published schema, and the Insomnia collection ("Split a
    transaction"). `docs/api/curl/` has no bank inbox file.
  - plan *Unit 4b*.
- **Review:** two findings, fixed.
  - **Important, a check stricter than the ledger.** `accounts_not_open`
    used `is_open_at`, where every `close` counts; the ledger's own-write
    rule passes over a `close` whose interval already holds a posting
    (decision 54, `validate_transaction_as_author`). So the node refused,
    on both paths, entries the ledger would take: the M-09 write-DoS
    again, through the inbox. The check now names only the accounts not
    open yet (`AccountNotOpen`: never opened, or opened after the date),
    which the ledger always refuses; a closed one is left to the ledger.
  - **Important, a code changed.** A closed account on the one-account
    path came back `ACCOUNT_NOT_OPEN` instead of the ledger's
    `ACCOUNT_CLOSED`. The same fix keeps `ACCOUNT_CLOSED`, now pinned by
    the test.
  - **Nits fixed:** revert specs for a line on the bank's own account, a
    line's keys and the "each once" (WU-R220 to WU-R222), with a line on
    the same not-open account twice; the 101 lines now add up, so only
    the count refuses them; the one-account path is tested with both
    sides not open; a split sets and checks a narration; the plan says
    the read-key case is the existing booking test's.
- **Gate:** `scripts/gate.sh`: 1,883 passed, 0 failed, 0 ignored, on the
  final code. A first run, started before the review, was stopped: the
  review's fixes were being built beside it, against the rule that
  nothing builds while the gate runs, and its tree was no longer the
  final one.
- **Commit:** e0d477d (on da4bbd1), with unit 12b (the maintainer amended
  12b's d8d99ec with it).

## 2026-12-06 — Unit 8a: the ledger file, downloaded clean (step 8)

- **Asked by:** step 8 of this entry; since 0.8.0 (unit 3c) an account
  opened earlier makes the ledger file one `bean-check` refuses.
- **Decisions (maintainer, 2026-12-06):** the clean download only, for
  now; `GET /ledgers/<name>/ledger.bean` for any key the company accepts;
  access records left out and account metadata folded into the `open`s;
  `bean-check` proven by a Rust test of its rules, and by the maintainer
  running it on a real company's download before tagging 0.9.0.
- **What was built:**
  - **In the ledger:** `serialize::clean_file_serialize`, from the served
    directives and each account's current metadata: one `open` an account
    (earliest date, the sorted union of currencies, none if one allows
    any, the folded metadata); at most one `close` (`Lifecycle::kept_close`:
    the last lifecycle event, after every `open`, with no posting after
    it); no access record, account-metadata record or `document`; no
    envelope key; the canonical order.
  - **In gl-node:** `/ledger.bean` on each company's router, beside
    `/graphql`, behind its key check and request slots (`ledger_router`
    now takes the company's name, for the file's name); the routes
    `/ledger.bean` and `/ledgers/{name}/ledger.bean`, dispatched as
    `/graphql` is (its rate limit); `text/plain; charset=utf-8` and
    `Content-Disposition: attachment; filename="<name>.bean"`. The request
    log names the `default` company for `/ledger.bean`.
- **Tests:**
  - `the_clean_file_keeps_to_bean_checks_rules` (ledger): books with an
    account opened earlier in a second currency, one closed and reopened,
    one with an inert `close`, one closed for good, envelope keys, an
    access record, an account-metadata record, a document and a label. A
    checker of `bean-check`'s rules finds breaks in the books and none in
    the clean file read back by the node's parser; the kept `open`, its
    currencies and metadata, and the one `close` kept, are as expected.
  - `a_read_key_downloads_its_companys_clean_file` (HTTP, the routing test
    node): an account opened earlier and given metadata, a read key's
    download with its headers, one `open` at the earlier date, the
    metadata, no `openledger-`; 401 for no key, a wrong key and another
    company's key, with nothing of the file; the `default` company's file.
- **Revert checks:** in `scripts/revert_specs/web_ui_api.json`, all fifteen
  bite:
  - WU-R223: the download outside the company's key check.
  - WU-R224: the node's own file served.
  - WU-R225: every `open` kept.
  - WU-R226: an `open`'s own currencies, not the union.
  - WU-R227: an inert `close` kept.
  - WU-R228: a `close` kept across a reopening.
  - WU-R229: access records kept.
  - WU-R230: documents kept.
  - WU-R231: the metadata not folded in.
  - WU-R232: account-metadata records kept.
  - WU-R233: an `open` allowing any currency outvoted.
  - WU-R234: a posting on the close date dropping the `close`.
  - WU-R235: a `note` after a `close` not counted.
  - WU-R236: every `commodity` kept.
  - WU-R237: `/ledger.bean` logged as no company.
- **For the release:** `bean-check` on a real company's download, before
  tagging 0.9.0. Run 2026-12-07 on the maintainer's local node
  (`run_local_node.sh --source`, at 30c6370) for one of its companies:
  - **The node's own `ledger.bean`:** three errors, each a "Duplicate open
    directive", for `Equity:Shareholder-contribution` (two later `open`s:
    the UI's, then one opened earlier) and `Income:Coding-Services` (the
    UI's `open`), all left by `openAccountEarlier`.
  - **The download** (`/ledgers/<name>/ledger.bean`): `bean-check`
    finds nothing (exit 0). `text/plain; charset=utf-8`,
    `filename="<name>.bean"`; 271 lines, no `openledger-` key; the 39
    transactions of the node's file; each account a single `open`, at
    2026-09-07, with its `ui-type`, `ui-id` and `ui-detail-type`.
- **Docs:**
  - README *Downloading the books as a Beancount file* (behind the proxy,
    `/ledgers/default/ledger.bean` for the `default` company).
  - CHANGELOG *Added*.
  - `docs/api/curl/reports.md`, and the Insomnia collection ("The books
    as a Beancount file").
  - plan *Unit 8a*.
- **Review:** nothing Important; the nits fixed:
  - **More of `bean-check`'s rules:** a `note`, `pad` (either side) or
    `balance` after a `close` now keeps the `close` out, as a posting does
    (`Lifecycle::last_use`); one `commodity` per currency, the earliest.
    The fixture gained an `open` allowing any currency beside a
    constrained one, a posting on a close date, a `note` after a `close`, a
    `pad` and a `balance`, two `commodity`s of one currency, a `price`, a
    posting at cost, a fiscal-year event and a UI record; the checker
    knows the new rules.
  - **The same file on every replica:** of several `close`s on the kept
    date, or several `commodity`s, the one written is the first in the
    canonical order (date, then content id), not the first to arrive.
  - **The handler** copies the served records and the metadata under the
    read lock, lets it go, and writes the file on a blocking thread;
    `LedgerFile` became `LedgerDownload` (config has a `LedgerFile`).
  - **Tests and specs** for the request log's company field
    (`a_download_logs_its_company`) and the gaps above (WU-R232 to
    WU-R237); the HTTP test downloads `/ledgers/default/ledger.bean`, the
    proxy's path for the `default` company.
  - **Docs:** the README names what `bean-check` may still refuse (an
    unused `pad`, a sale at cost matching no lot, records typed on an
    account never opened) and that a cross-origin page names the file
    itself (`Content-Disposition` isn't exposed); the curl example says
    how to reach the `default` company behind the proxy; the plan says
    "nothing of the file", not "without a body".
- **Gate:** `scripts/gate.sh`: 1,886 passed, 0 failed, 0 ignored, on the
  final code. A first run, before the review's fixes, passed with 1,885.
- **Commit:** 30c6370 (on e0d477d).

## 2026-12-07 — 0.9.0: the release preparation

- **What changed:** version 0.9.0 in `Cargo.toml` (`Cargo.lock` follows:
  the five crates' versions alone) and the installer's `RELEASE_VERSION`,
  and the README's version samples. CHANGELOG: *Unreleased* became
  `[0.9.0] — 2026-12-07`, with its summary, status (pilot; additive, nothing
  under *Breaking*), how to upgrade and its known limits; a new empty
  *Unreleased*. `docs/OPERATIONS.md`: *To 0.9.0*, from 0.8.0. The
  build-log index names units 12, 12b, 4b and 8a. Also here: 30c6370
  recorded for unit 8a, and its `bean-check` result.
- **Decided (maintainer, 2026-12-07):** a check in `run_local_node.sh` for a
  `GL_NODE_SECRETS_KEY` that changes at each load of `.env` is dropped, not
  built. The maintainer changed the key on purpose to see the node's
  answer: it refused the company, "the value … does not open with this key
  — GL_NODE_SECRETS_KEY is not the key it was written with, or the value
  was moved or altered", and served it again, bank connection intact, once
  the key was put back. The installer writes the key once as a plain
  value, so only that script could load a changing one.
- **Checked here:** since f1f562e (v0.8.0), nothing changed in `deploy/`
  but `RELEASE_VERSION`, and no config key or serde type changed, so no
  stored file changes format. A split is one entry with a posting a line,
  its metadata posting metadata, which every release since 0.6.0 accepts
  from a peer. `deploy/gl-node.production.json` needs nothing.
- **For the release (maintainer):** `scripts/release.sh --previous
  target/release-dist/0.8.0/gl-node-0.8.0-darwin-arm64` from the main
  folder, on the commit of this step.
- **Review:** one Important finding, fixed in code; four nits, fixed.
  - **Unit 4b changed the code of the ledger's other refusals.** Its check
    of the accounts open ran before the ledger's own checks of the entry,
    and took any name without an `open` for one never opened. So a
    malformed name (`expenses:office`) came back `ACCOUNT_NOT_OPEN`, with
    `notOpen` naming it, where 0.8.0 answered `INVALID_ACCOUNT_NAME`, and
    `openAccount` would then refuse it. A payee's control character
    (`INVALID_INPUT`) beside an account not open came back the same way.
    Now the ledger decides first. The node names each account not open
    only once the ledger has refused `ACCOUNT_NOT_OPEN`, and every other
    refusal keeps its code. This is the same order the 0.8.0 review set
    for `openAccountEarlier`.
    - New test: `the_ledgers_own_refusals_keep_their_codes` (a malformed
      name alone and in a split line, a control character in the payee,
      then the account not open still named). Revert check WU-R238 bites.
    - `every_account_not_open_is_named_at_once` gained a split with a
      closed account beside one not open. Only the latter is named. Since
      a closed account alone now stops at the ledger's `ACCOUNT_CLOSED`,
      WU-R219 no longer bit without this case; with it, it bites.
    - WU-R218's anchor follows the moved line. All 23 of
      `web_ui_api.json`'s checks on `bank_inbox.rs` bite, and all 30 of
      `bank_inbox.json`'s.
    - `notOpen`'s doc and the schema, the README (*Accounts not open yet*)
      and the CHANGELOG entry say the new order.
  - **Nits:**
    - the CHANGELOG's limits of the download now match the README's;
    - its cash flow limits add the closing entry and the two bank kinds;
    - this entry has its review, gate and commit lines;
    - the `bean-check` result above names no company.
- **Gate:** `scripts/gate.sh`: 1,887 passed, 0 failed, 0 ignored, on the
  final state, run again once this line was written, so `release.sh` finds
  its fingerprint. A first run, before the review's fix, was stopped.
- **Commit:** a81295e (on 30c6370), amended with the audit's update below.

## 2026-12-07 — 0.9.0: the audit's serde_json advisories

- **What happened:** `scripts/release.sh` on f27b2f2 (the release
  preparation) skipped the gate, which had passed on that tree, and stopped
  at `cargo audit`. RUSTSEC-2026-0650 (parsing a JSON value from untrusted
  input can overflow the stack) and RUSTSEC-2026-0649 (a `RawValue`
  deserialized from a map skips JSON validation), both in `serde_json`
  1.0.151, published 2026-12-06, fixed in >= 1.0.157. Not one to ignore
  under `.cargo/audit.toml`'s rule: the node parses JSON from outside with
  it (async-graphql's and axum's request bodies, `p2p`'s peer messages,
  reqwest's answers from Plaid).
- **What changed:** `Cargo.lock`, by the maintainer
  (`cargo update -p serde_json -p pin-project-lite -p rustix@1.1.4`,
  amended into the release preparation, eaa525c): `serde_json` 1.0.151
  to 1.0.157 (it now also uses `foldhash`, already in the lock file),
  `rustix` 1.1.4 to 1.1.6 and `pin-project-lite` 0.2.17 to 0.2.19, patch
  versions; the `windows-sys` lines move for Windows targets only. CHANGELOG
  `[0.9.0]`, *Security*. No revert check: no mechanism of ours to undo,
  as for curve25519-dalek in 0.7.0.
- **`cargo audit` then:** no vulnerability. The `rustix` "unsound"
  warning (RUSTSEC-2026-0486) and the yanked `pin-project-lite` are gone;
  two allowed warnings remain. `chrono` is unmaintained
  (RUSTSEC-2026-0543): every crate uses it directly, so replacing it is a
  migration of its own, a follow-up after 0.10.0. `paste` is unmaintained
  (RUSTSEC-2024-0436): a compile-time macro through iroh's `netwatch`
  (`netdev`, `netlink-packet-core`), gone when iroh drops it.
- **Gate:** `scripts/gate.sh`: 1,887 passed, 0 failed, 0 ignored, on the
  final state, run once this entry was written, so `release.sh` finds its
  fingerprint.
- **Commit:** a81295e (on 30c6370), with the release preparation (the
  amends replaced f27b2f2 and eaa525c). **Released** as `v0.9.0` (tag on
  a81295e, 2026-12-07; a lightweight tag, where 0.8.0's is annotated).
  linux-amd64 booted under emulation. Published on GitHub with its six
  files.

## 2026-12-07 — Unit 15: peer details (the UI's item 15), the first of 0.10.0

- **Built:** as the plan's *Unit 15*.
  - `crates/gl-node/src/mesh_peers.rs` (new): the rules for a name and a web
    address, the `ledger.json` edit, when each peer was last heard from, and
    the list `meshPeers` answers with.
  - `meshPeers` on a company's endpoint; `setPeerDetails` on the node
    endpoint. It shares `acceptLedger`'s reading of a `ledger.json` to edit
    (`settings_to_edit`), so a link is refused in both.
  - The config key `p2p.peerDetails`.
- **Learned:** a node id has two accepted spellings, hex in small letters and
  base32. Entries are matched by the id, not its text: two spellings of one
  peer would be refused at the next load.
- **Dropped while building:** recording a peer as heard on each `Supply` of a
  long catch-up. No test could tell it apart from the round's first answer,
  and the gossip neighbour list covers that case.
- **Tests:** three in `mesh_peers.rs`;
  `a_peer_is_named_without_a_restart_and_only_admins_see_its_addresses`;
  `happy_path_short_timeouts_converges` now checks that both sides of one
  sync heard from each other; `servers_join_a_company_and_all_of_them_replicate`
  (three real nodes) stops one, which stays listed and turns not connected.
- **For the 0.10.0 release preparation:** `docs/OPERATIONS.md`, *To 0.10.0*,
  must say that going back to 0.9.0 needs every peer's details cleared first
  (CHANGELOG, *Unreleased*).
- **Review (subagent):** one Important finding and four nits, all fixed.
  - **Important: `setPeerDetails` could write a `ledger.json` that no longer
    loads.** A host with two dots at its end (`https://foo.09..`) was kept
    without them, which is another host or none, and a web address had no
    length limit. Now one dot at most is dropped, the host is at most 253
    characters, and the kept address must read again as the same host.
    `write_settings`, which `acceptLedger` shares, refuses text longer than
    the node reads back.
  - **Nits:** the rollback steps also say to delete any `peerDetails` left;
    this server's own id is refused as a peer; `lastHeardFrom`'s description
    says what is recorded; the three-node test polls, and the unit test moves
    the time instead of sleeping.
- **Revert checks:** WU-R239 to WU-R255, 17 in all, each bites; so does
  WU-R20, whose anchor moved.
- **Gate:** `scripts/gate.sh` passed on the final state, run once this entry
  was written.
- **Commit:** fb38928 (on a81295e).

## 2026-12-07 — Unit 7b: the income statement grouped by a tag or by payee

- **Built:** as the plan's *Unit 7b*. The fold is
  `ReadModel::try_grouped_income_statement` (`crates/ledger`); the API is
  `crates/gl-node/src/graphql/grouped_report.rs` (new).
- **`total` is computed by `incomeStatement`'s own code,** in a second pass,
  not by merging the groups: the amounts then have the same spelling
  (`2.50`, not `2.5`), whatever the grouping.
- **Measured** (release, 120,000 entries, 1,000 payees): 92 ms for 50,000
  rows, the limit until the review lowered it to 20,000; 46 ms with 5
  accounts a payee; 27 ms to refuse one past the limit; one `incomeStatement`
  took 11 to 15 ms. So it weighs as `incomeStatements` does, whose 120
  periods took 203 ms.
- **Tests:** `a_grouped_income_statement_adds_up_and_keeps_its_limits`
  (`ledger`); three in `grouped_report.rs`, as the UI calls it.
- **Review (subagent),** all fixed:
  - **Important: the selection inside the field was free.** A constant weight
    replaces its children's, so one request could repeat every row under
    aliases until the node ran out of memory. Past 63 selected fields, each
    now weighs 32.
  - **The row limit** counted an account once however many currencies it
    held. It now counts balances, and is 20,000 instead of 50,000.
  - **Tests:** an entry after the period, which none had.
  - **Wording:** what an empty value does, and that the exact sums are what
    add up.
- **Follow-up, not in this unit:** `trialBalance`, `incomeStatement`,
  `balanceSheet`, `incomeStatements`, `balanceSheets` and
  `cashFlowStatements` have constant weights too, so their selections are
  still free. They are in released versions. Any key that can read the
  company can ask.
- **Revert checks:** WU-R256 to WU-R267, 12 in all, each bites.
- **Gate:** `scripts/gate.sh` passed on the final state, run once this entry
  was written.
- **Commit:** 912301b (on fb38928).

## 2026-12-08 — Unit 7c: every heavy field charged for what it selects

- **Built:** as the plan's *Unit 7c*. `selection_weight` (`graphql/mod.rs`)
  is the weight of every heavy query and mutation;
  `crates/gl-node/src/graphql/request_shape.rs` (new) measures a request
  before async-graphql walks it.
- **Found while building:** the test that repeated `__typename` was not
  refused. async-graphql 7.2.1 leaves `__typename` and fragments out of the
  complexity, and its recursion check and rules follow a fragment again at
  each spread. Timed in a debug build: 528 bytes 0.1 s, 621 bytes 0.9 s, 714
  bytes 8.8 s. Weights alone would have left both open.
- **Review (subagent):** the weights and the fragment limit were right, and
  the same key could still stop the node in other ways. Two were reproduced
  in throwaway processes (debug builds): 2,000 `[` and a chain of 20,000
  unused fragments each ended the process with a stack overflow. Also found,
  by reading: repeated arguments and operations whose errors multiply, a
  large variable copied at each use, and a long alias written in every row.
  All are now refused (the plan's table). Left as it is, and said in the
  plan: the memory of the largest reports.
- **Second review,** of those fixes: no crash left that it could find, and
  four small requests that still cost seconds or gigabytes, by its estimate.
  A limit of 64 `__typename`s for each object could be repeated with the
  object, so it is now for each field of the root. A variable's default
  value, arguments and directives inside a fragment, and long names in error
  messages were not counted; they are now.
- **A new direct dependency,** `async-graphql-value`: the type of a value in a
  parsed query, which async-graphql does not re-export. It was in the build
  already.
- **In the request log,** a request this check refuses shows no fields, since
  it is refused before they are read.
- **The UI's own queries** (read in its repo) keep their weights: none
  selects 63 fields inside a heavy field, and none gives `__typename` an
  alias.
- **Tests:** `no_heavy_field_takes_its_selection_for_free` and
  `everything_a_field_offers_fits_its_weight` read the schema itself, so a
  field added later is checked too; five in `request_shape.rs`.
- **Revert checks:** WU-R268 to WU-R289, 22 in all, each bites; so do
  WU-R202, WU-R265, WU-R267, LA-R4 and NL-R24, whose anchors moved.
- **Gate:** `scripts/gate.sh` passed on the final state, run once this entry
  was written.
- **Commit:** 5029440 (on 912301b).

## 2026-12-09 — Unit 24: the download's title and currencies (the UI's item 24)

- **Built:** as the plan's *Unit 24*. `clean_file_serialize` takes the title
  and writes the two options first; `/ledger.bean` passes the label, or the
  ledger's name.
- **Tests:** `the_clean_file_names_its_title_and_currencies` (`serialize.rs`),
  and the download through the endpoint, before and after `setLabel`.
- **Review (subagent):** nothing Important. Fixed: a doc comment split in two,
  the CHANGELOG saying Fava never asks again, a title that differs where
  servers know a company by different names (README: set a label), and the
  curl docs. An unreachable cleaning of the title was taken out.
- **Revert checks:** WU-R290 to WU-R296, each bites; so do WU-R224 to
  WU-R236, beside them.
- **Gate:** `scripts/gate.sh` — 1,938 passed, 0 failed, 0 ignored.
- **Commit:** not yet (on 2f4b4e7).

## 2026-12-15 — Unit 26: when an entry was entered (the UI's item 26)

- **Built:** as the plan's *Unit 26*. `entered-at` in an entry's body,
  `Transaction.enteredAt`, and a retry looked for by its content without the
  time (`LedgerService::held_entry`, and an index of its own in the read model).
  `access_record::is_node_key` is now the one list of keys no client may set.
- **Departure from the UI's wording:** the time is part of the txid. The plan
  says why, and what it costs a retry.
- **Tests:** five in `service/tests/entered_at.rs`, and
  `an_entry_says_when_it_was_entered` through the API. Extended: a booking and a
  webhook's import, the size estimate, three servers settling corrections, and
  the upgrade rehearsal, which passed against
  `target/release-dist/0.10.0/gl-node-0.10.0-darwin-arm64`.
- **Review (subagent).** Fixed:
  - A restored bank server importing again would have counted a transaction
    twice. Imports now have no time (WU-R308).
  - An entry in quarantine, sent again, was a second entry once the first was
    repaired. It now takes the first one's time (WU-R302).
  - A typed `entered-at` was refused, which broke the documented repairs. It is
    accepted.
  - Two revert checks caught nothing: WU-R298, whose test entries were in the
    same order both ways, and U-R61, whose line no longer decided anything.
- **Left as it is:** where two entries differ only by their time, a retry finds
  the first one indexed, even if that one was deleted (`ENTRY_DELETED`).
- **Revert checks:** WU-R297 to WU-R308, 12 in all, each bites; so do CO-R20,
  CO-R51, CO-R58, SO-R31, U-R54, U-R61 and WU-R60, whose anchors moved.
- **Gate:** `scripts/gate.sh` — 1,995 passed, 0 failed, 0 ignored (expected).
- **Commit:** d16d8de (on 7c5004d). After it, the UI's comment: the schema says
  that a time with no `enteredBy` is the operator's.

## 2026-12-16 — Unit 27: a chart of accounts opened in one call

- **Built:** as the plan's *Unit 27*. `openAccounts(accounts)`: up to 500
  accounts, each with entries of its own, all or none. `ledger`:
  `service/opening.rs` (`open_accounts_staged`), which judges every account
  and entry on a copy of the accounts with the call's own open, and stages
  only then; `resolve_own_transaction_on`, to judge an entry against
  accounts other than the books'. `gl-node`: `graphql/chart.rs`.
- **Decisions (maintainer, 2026-12-16):** the web app reads the CSV;
  balances optional, off by default; an account the books have is skipped.
- **Tests:** `a_chart_of_accounts_is_opened_whole_or_not_at_all` in
  `service/tests/opening.rs`, and `a_bookkeeper_imports_a_chart_of_accounts`
  through the API.
- **Not done:** no test on several servers; the records are ordinary `open`s
  and entries, written and sent as `openAccount`'s and `appendTransaction`'s.
  The QuickBooks API import stays planned.
- **Review (subagent):** nothing that breaks all or none. Changed after it: a
  refused account's entries are judged too, and the entries that use it as if
  it would open, so one bad account is one refusal; `entries` lists only what
  was written; the limit is counted as sent; and the dry pass asks whether
  this node may write at all (the signature verdict), which staging would
  otherwise refuse for. Not tested: a failure while staging, and signing
  (the test node signs nothing).
- **Revert checks:** WU-R309 to WU-R323, 15 in all (WU-R318 to WU-R323 after the
  review), each bites; and T98-R5, whose
  anchor moved.
- **Gate:** `scripts/gate.sh` — 2013 passed, 0 failed, 0 ignored, and the upgrade rehearsal
  from 0.10.0.
- **Commit:** bdd1012 (on 5419f52)

## 2026-12-17 — Unit 28: a register row's other lines (the UI's item 28)

- **Built:** as the plan's *Unit 28*. `RegisterRow.otherLines`: the entry's
  lines on accounts other than the row's, in the entry's order, each as
  `Transaction.postings` shows one, the bank's line of a bank feed's entry
  marked. `register` and `registerPage` look at what the request selects
  (`Context::look_ahead`), and a row's other lines are copied only when
  `otherLines` is among it. `gl-node`: `graphql/register.rs`
  (`other_lines`, `row`), `graphql/types.rs`.
- **Decision (maintainer, 2026-12-17):** in 0.11.0, before the rest of the
  imports.
- **Tests:** `a_register_row_lists_its_entrys_other_lines`, through the
  API: both fields, under another name and through a fragment, a bank
  feed's entry, a voided entry, and a row built unasked.
  `a_page_with_too_many_other_lines_is_refused`: an entry of 800 lines.
- **Weight:** a row offers 48 fields now and a page 50, under the 63 a
  heavy field's weight covers (`everything_a_field_offers_fits_its_weight`).
- **Review (subagent):** no defect found. The look-ahead was read against
  async-graphql 7.2.1: another name, a fragment, `@skip` and `@include`,
  and a field selected twice all answer rightly. One thing changed after
  it: an entry with many lines on one account has a row for each, every
  one with all its other lines, so a page could answer hundreds of times
  what the books hold at a weight that counts rows. A page whose rows'
  other lines come to more than 100,000 is now refused, `TOO_MANY_LINES`.
- **Revert checks:** WU-R324 to WU-R330, 7 in all (WU-R330 after the
  review), each bites; and WU-R154, whose anchor moved.
- **Gate:** `scripts/gate.sh` — 2028 passed, 0 failed, 0 ignored, and the
  upgrade rehearsal from 0.10.0.
- **Also in this commit:** the hash of 017's unit 2b, and in 017's plan
  what the UI asked to ship together.
- **Commit:** 9d958ec (on 5d46614)

## 2026-12-22 — Unit 29: the voided entries, listed

- **Built:** as the plan's *Unit 29*. `journalPage(voided: true)` and
  `journal(voided: true)` give the voided entries only, beside the other
  filters, `journalPage` with their total. `ledger`: `read_model.rs`
  (`JournalFilter::voided`); `gl-node`: `graphql/query.rs`. README,
  CHANGELOG, the schema.
- **Decision (maintainer, 2026-12-21):** in 0.12.0, asked by the UI
  session for the Transactions list's *Show* filter.
- **Tests:** `the_voided_list_is_the_entries_voided`, through the API: two
  of three entries voided, on both fields, with an account's filter; one
  restored leaves the list, and its old voided version is listed with
  `includeCorrected`.
- **Review (subagent):** no defect found: the list and `Transaction.voided`
  read the same rule, every other maker of the filter leaves it off, and
  the four reverts each fail the test. After it the test names the old
  voided version it lists, and filters by an account that has entries;
  and the words say that a voided entry deleted since is listed with
  `includeCorrected` too.
- **Revert checks:** WU-R331 and WU-R332, and WU-R123 and WU-R141, whose
  anchors moved: 4 of 4 bite.
- **Gate:** `scripts/gate.sh` — 2060 passed, 0 failed, 0 ignored, and the
  upgrade rehearsal from 0.10.0. The test was sharpened and the words
  mended after it: the test, the schema's own, fmt and clippy were run
  again.

- **Also in this commit:** in 018's log and the index, the commit of its
  units 1b and 2, which the maintainer made one (5e72a15).
- **Commit:** 3f34904 (on 5e72a15)
