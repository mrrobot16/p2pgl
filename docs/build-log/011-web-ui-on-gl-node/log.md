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
- **Commit:** —
