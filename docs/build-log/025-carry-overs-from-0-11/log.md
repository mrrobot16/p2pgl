# Log: what 0.11.0 left open

## 2026-12-30 — Unit 1: an import's two rules and its two tests

- **What changed:**
  - An import never writes back what a person deleted: a deleted entry
    alike counts as had, one for one (`SKIPPED`, its `txid` the version
    deleted), for a new import and for the same file sent again. A
    person's own adds are judged as before.
  - Approving again after an undo restores what the undo deleted, never
    a copy; undoing that undo then lists the entries as changed since
    and changes nothing.
  - An import's own entries never count as had for its others, so two
    payments alike of one file, approved one at a time, are both written
    (found while building; the second was skipped before). Nor does an
    entry the books had for one of its places count again for another, so
    two alike into books with one write the other (found in review; this
    predated 025, which widened it to deleted entries).
  - `entered` counts the entries an approval restored too.
  - The two tests 0.11.0 left: an approval whose note was lost, and a
    statement's row put back at the inbox's limits.
  - Files: `crates/ledger/src/service/correcting.rs` (`import_staged`
    takes `ImportedEntry` and `claimed`; `Import`; `judge_new`),
    `read_model.rs` (`entries_alike`'s description), the ledger test's
    import helper; `crates/gl-node/src/graphql/imports.rs` (`states`,
    `to_restore`, `still_waiting`, `new_entry`, `approve_import`, the
    `StagedState` and `entered` descriptions), `bank_returns.rs`
    (`put_back_rows`, its test), the new `import_again_tests.rs` (seven
    tests), `docs/api/schema.graphql` (descriptions only), README
    (*Importing a Beancount file*'s approval rules), CHANGELOG (*Fixed*).
- **Bookkeeping:** 024's hash (e008111, on 0025f06) in its log and the
  index.
- **Gate:** passed (2026-12-30): fmt, clippy, anchors, names, guard;
  2,137 tests passed, 0 failed.
- **Revert checks:** new IM-R134 to IM-R141 and IM-R143 to IM-R146 (IM-R142
  dropped as VR-R101's twin), with IM-R8, IM-R102 to IM-R104, IM-R112,
  CO-R95, CO-R117, CO-R118, VR-R93, VR-R101 and VR-R102 re-anchored: each
  bites, by a failing test. After the review's fixes, the 12 they touch
  were run again (IM-R8, 136, 137, 140, 141, 143 to 146; VR-R93, 101,
  102): 12 of 12 bite. `--check-all`: 1,518 checks in 28 files, every
  anchor once.
- **Departures from the plan:** `plan.md`, unit 1's *As built*: no flag on
  `Add` (the import's own way in says it); an entry the import wrote and
  a person deleted is skipped, one an undo deleted waits (the maintainer,
  asked while building); the import's own entries don't count as had;
  the approval keeps only the chosen entries still waiting under the
  write lock (`still_waiting`); the statements' put-back moved into
  `put_back_rows`; only the undo of the approval itself makes an entry
  wait again (the chain of undos isn't followed; the README says so).
- **Review:** the reviewer subagent, on the diff (no build). Applied:
  - (High) an entry the books had for one place counted again for
    another across approvals: the set passed over became `claimed`, the
    entries every place stands for (written or had), with
    `a_file_with_two_alike_into_books_with_one_writes_the_other`
    (IM-R144).
  - The restore beside an add alike, the plan's riskiest case, had no
    test: `an_import_with_one_written_and_one_new_alike_restores_one_and_adds_one`
    now approves both in one batch after an undo (IM-R140 bites it).
  - The write lock's re-check had no test: moved into `still_waiting`,
    with `an_entry_restored_before_the_approval_writes_is_left_out`
    (IM-R145); restores counted in `entered`, IM-R146.
  - The deleted-version lookup in `judge_new` changed nothing (`states`
    reads it): dropped.
  - The README's first rule contradicted the second: rewritten, with
    the undo chain's limit said. `entered` says "or restored"; the
    schema regenerated. The parameter `txid` in a test helper renamed
    (the gate's name check).
  - Not applied: a single entry whose books hold one alike deleted and
    one live is shown `SKIPPED` by the deleted one (journal order), a
    nit; IM-R141 overlaps VR-R93 (both turn passing over off), kept for
    its own test.
- **Commit:** e10f1ad (on e008111)

## 2026-12-30 — Unit 2: the match test's divergence

- **What changed:**
  - The cause, named: the test's read, not the servers. A query's fields
    are read at the same time (async-graphql 7.2.1 resolves a query's
    fields together; only a mutation's run one after another), each
    taking the books' read lock on its own. In the failed run C's
    `entryHistory` had the match made again, and its
    `journalPage(fromBank: true)` was read just before the match's two
    records came in, when the current version had no bank link: total 0,
    the balance -900 either way.
  - Why the torn read went that way: the fields start in the query's
    order, and neither resolver waits on anything before the books' lock,
    so a torn answer has its earlier field older (`journalPage` here; 024's
    failure tore the same way). The test stopped at the first answer whose
    `entryHistory` had the match: the read most likely to be torn. A
    peer's records come in under one write lock, and a reader waits behind
    a writer queued.
  - `settled` in `shipped_binary.rs`: `once`, then the same answer read
    again, so nothing came in between its fields. `alike_on` (41 calls)
    uses it, and so do the comparisons written out by hand that 024 and
    017 left: `servers_settle_corrections_alike`'s four (its variable
    `settled` renamed `with_both_edits`) and the import test's own
    `alike`.
  - A ledger test, `a_match_lost_and_made_again_counts_alike_in_every_order`:
    the match test's records on two servers, read in 1,000 orders of
    arrival, count the same records and the same current version, the
    match made again; and after each record, as a query would read it
    then, the history's current version is the entry's and is counted.
  - Files: `crates/gl-node/tests/shipped_binary.rs` (`settled`,
    `alike_on`, the five comparisons), `crates/ledger/src/service/tests/corrections.rs`
    (the test, `synchronize`, `read_in`), `scripts/revert_specs/corrections.json`
    (CO-R155, CO-R156).
- **Bookkeeping:** unit 1's hash (e10f1ad, on e008111) in this log and
  the index.
- **Tried:** 5,000 random orders of the same 15 records first, with no
  difference; three other reverts in `arrived` (the two `stop_counting`
  calls, a settled version pushed) don't bite the test, since the rest of
  `arrived` does what each does in this case.
- **Not done:** a request reading the books once for all its fields, so
  a client never gets an answer from two moments. It would hold the
  books' read lock for the whole request; left for the maintainer to
  decide. Other `once` reads of several fields on a server still taking
  records (Pending's, say) are less exposed, `alike_on` having settled
  the server just before; noted for unit 3's look at the failures.
- **Gate:** passed (2026-12-30), after the review's fixes: fmt, clippy,
  anchors, names, guard; 2,138 tests passed, 0 failed. The run before
  them failed on the name `sync` alone (its tests all passed); one
  between failed to build, the variable renamed left in three messages.
- **Revert checks:** CO-R155 and CO-R156, new: 2 of 2 bite, by the new
  test, after the review's fixes too. `--check-all`: 1,520 checks in 28
  files, every anchor once. The match test passed three runs alone.
- **Departures from the plan:** no test fails before the fix and passes
  after: the race can't be made to happen on demand. Nothing in the
  README or CHANGELOG: no behaviour changed.
- **Review:** the reviewer subagent, on the diff (no build). Applied:
  - (High) `sync` refused by the name check: `synchronize`, its comment
    saying records held already are taken as known.
  - Five comparisons across servers written out by hand, not through
    `alike_on`, could still read torn: they use `settled` now.
  - The ledger test checked only the end: it checks after each record
    too that the history's current version is counted (it is, in every
    order), which rules out the other explanation: a server, between
    records, showing a current version not counted.
  - `settled`'s time starts once `holds` is true, not before `once`.
  - The log: why the torn read went that way, the server-side change not
    made, 41 calls (not 42); the test's last unused delivery dropped.
- **Commit:** ffb7b78 (on e10f1ad)

## 2026-12-30 — Unit 3: the revert tool and the two other failures

- **What changed:**
  - The revert tool's stale build: `synchronize_tree` copies by content
    (`rsync -rlp --checksum`, no times). A file a check put back after
    its build keeps its newer time when the next run makes the scratch
    copy the repo's, and a file the repo changed is written with the time
    it is written, so cargo never takes a build with a revert in it as up
    to date. The old release binaries in `releases/` are no longer
    copied. Test: `a_file_put_back_keeps_a_time_newer_than_the_build`.
  - A port taken from a ledger's server in the tests: a likely cause, not
    brought back on demand. `free_datagram_ports` picked a ledger's port
    by binding port 0, which the system answers from 49152 to 65535 here
    (32768 to 60999 on Linux) and, for UDP, at random
    (`net.inet.udp.randomize_ports` is 1; TCP's is 0); it gave the port
    back, and seconds later the server bound it. Any process bound to
    port 0 meanwhile, another test's server say, could have been given
    it. That fits both failures seen: a node finding its port taken
    (018 unit 5, `Address already in use`) and `ledger join` finding its
    one port in use (023 unit 3, `LEDGER_CONFLICT`). It picks from 20000
    to 32000 now, one after another in a run, each free on every address
    as the node checks it. Test:
    `the_ports_picked_for_a_ledger_are_never_the_systems_to_give`.
  - The bank mock's loopback connection (017): no cause found beyond
    017's. Most likely the outbound firewall on this machine, which holds
    a freshly linked binary's first connections (1.5 to 27 s, measured in
    M-22's look at the HTTP server), past the node's 10 s to connect to
    Plaid; 017 unit 6 has the mock wait out a first connection of its
    own. Its first connection now says how long it was held, past a
    second, so a test that fails at `PLAID_UNREACHABLE` shows whether the
    hold was on.
  - Files: `xtask/src/revert_check.rs`, `crates/gl-node/tests/shipped_binary.rs`
    (`free_datagram_ports`, its test), `crates/gl-node/src/plaid.rs` (the
    mock), `scripts/revert_specs/tooling.json` (X-R12, X-R13),
    `scripts/revert_specs/shipped_binary.json` (SB-R4, SB-R5).
- **Bookkeeping:** unit 2's hash (ffb7b78, on e10f1ad) in this log and
  the index.
- **After the tool's change:** its scratch folder
  (`$TMPDIR/openledger-revert-check`, or `REVERT_CHECK_DIR`) was deleted
  once, so no build the old tool left stale stays: a file whose content
  is the repo's keeps the time it has, so a build already stale would
  have stayed so until its crate changed. Every check of 025 was run
  again from it (below).
- **Tried, for the bank mock:** the logs kept (none since 017 unit 6 has
  the failure) and every build log since 018 (none says it); one stress
  run, the node's tests relinked and the 172 bank tests run at once:
  all passed in 13.6 s, no first connection held past a second. Not
  tried: making the hold happen; it can't be on demand.
- **Left:** `once` reads of several fields on a server still taking
  records (Pending's, in the match test) can read torn as unit 2's did;
  less exposed, `alike_on` having settled the server just before. The
  HTTP port picker (`free_port`) works as the UDP one did, by port 0;
  TCP ports aren't given at random here, and no failure of it has been
  seen. `cargo xtask measure-imports` picks its ports below the system's
  range too, with its own range.
- **A request read once for all its fields** (unit 2's open question): the
  UI session answered that it doesn't need it (each of its totals adds up
  one field's rows, and the next read mends a torn one); left as it is.
- **Gate:** passed (2026-12-30), after the review's fixes and the reruns:
  fmt, clippy, anchors, names, guard; 2,140 tests passed, 0 failed. The
  run before the review's fixes passed too (2,140).
- **Revert checks:** X-R12, X-R13, SB-R4 and SB-R5, new, with every check
  of 025 run again from a scratch folder made afresh: 29 of 29 bite
  (tooling 2, shipped binary 2, corrections 5 with CO-R155 and CO-R156,
  imports 17, void and restore 3), each by a failing test.
  `--check-all`: 1,524 checks in 28 files, every anchor once.
- **Departures from the plan:** none.
- **Review:** the reviewer subagent, on the diff (no build). Applied:
  - (Moderate) the new copy leaves a build already stale as it is: the
    scratch folder deleted once, every 025 check run again.
  - "A cause found" was more than shown: now a likely cause, with the
    randomized UDP ports; 018 unit 5's failure named for what it was.
  - The shared count of ports tried pinned too (SB-R5). Not pinned: a
    port checked on loopback alone, not every address; no test holds a
    port on another address.
  - The picker's comment says what it can't cover: a host giving port-0
    sockets from lower down, and two test processes at once.
  - `releases/` (135 MB of old binaries) no longer copied and checksummed
    each run; an assertion that repeated another dropped.
  - Not changed: the xtask test would fail falsely on a file system
    keeping times to the second (none here or in CI).
- **Commit:** 3322ee2 (on ffb7b78)

## 2026-12-30 — The 0.12.0 release

- **What changed:**
  - The version, 0.12.0: `Cargo.toml` (and `Cargo.lock`), the installer's
    `RELEASE_VERSION`, the README's three answers that show it.
  - CHANGELOG: `[Unreleased]` became `[0.12.0] — 2026-12-30`, with the
    release's summary, status, how to upgrade and its known limits, and
    a new empty `[Unreleased]` above it.
  - `docs/OPERATIONS.md`, *To 0.12.0*: how an installed server upgrades
    (the installer is 0.11.0's but for its version), no config key, and
    the import that passes over what was deleted (unit 1).
  - Nothing in `deploy/gl-node.production.json`: no config key is added
    or changed since v0.11.0.
- **Decided before the tag** (the maintainer, 2026-12-30): one bank row
  on two entries ships as it is, a person mending it; sign-in comes
  before 0.13.0 and the store after it.
- **Gate:** passed on the release tree before its commit: fmt, clippy,
  anchors, names, guard; 2,140 tests passed, 0 failed; its pass recorded
  for exactly the committed files, so `release.sh` took it.
- **Release build and checks:** `scripts/release.sh --previous
  target/release-dist/0.11.0/gl-node-0.11.0-darwin-arm64`, run by the
  maintainer on the committed tree: passed. The binaries for macOS (arm64)
  and Linux (arm64, and amd64 cross-compiled, booted under emulation to a
  passing health check), the Docker image `openledger/gl-node:0.12.0`,
  `install.sh`, `SHA256SUMS` and `RELEASE-INFO.txt`, in
  `target/release-dist/0.12.0/`.
- **Published** (the maintainer, 2026-12-30): tag `v0.12.0` on 92171bf
  and the GitHub release "p2pgl 0.12.0 release" with the six files, its
  text the CHANGELOG's 0.12.0 section. Checked after: the tag on
  `origin` is the same, and each file published has the checksum built.
- **Departures from the plan:** the release is a unit of this entry, as
  0.11.0's was of 017's last.
- **Commit:** 92171bf (on 3322ee2), released as v0.12.0
