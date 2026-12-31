# Log: sign-in with email and password

Status: in progress.

## 2026-12-30 — Unit 1: logins, setup codes and sessions

- **What changed:** a person on the access list signs in with an email
  and a password, and the session the sign-in answers is sent as
  `X-Api-Key`, carrying the role the access list gives them at each
  request. An admin sets up a login with `setUpLogin(userId, email)`,
  which answers a setup code; the person sets their password with it,
  `POST /set-password`, then signs in and out with `POST /sign-in` and
  `POST /sign-out`, each also under `/ledgers/<name>/`. `removeLogin`,
  `logins`, `setSessionLimit` and `sessionLimit` are admin fields, and
  `revokeAccess` removes the person's login on the server it runs on.
  Logins are kept in `logins.json` in the company's folder, hashes only.
  Files:
  - `crates/gl-node/src/logins.rs` (new): the file and its rules (setup
    codes, Argon2id, sessions and their limits, the cap). Its tests are
    in `logins_tests.rs` (20).
  - `crates/gl-node/src/sign_in.rs` (new): the three keyless calls and
    their refusals. Its tests are in `sign_in_tests.rs` (7), through the
    node's router.
  - `crates/gl-node/src/auth.rs`: `AccessSource` holds the logins
    (`logins`, `session_caller`), and the key check sends a token with
    the session prefix there.
  - `crates/gl-node/src/access_list.rs`: `caller_of`, shared by keys and
    sessions.
  - `crates/gl-node/src/ledgers.rs`: the keyless routes in each company's
    router; `dispatch_keyless`, charged to the strangers' budget, a
    company not served answering as a refusal there; `serve` factored out
    of `dispatch`.
  - `crates/gl-node/src/main.rs`: the six routes, behind the request
    guard.
  - `crates/gl-node/src/graphql/logins.rs` (new), `mutation.rs` and
    `query.rs`: the admin fields; revoke removes the login.
  - `access_control.rs` (`ADMIN_FIELDS`) and `graphql/me.rs`
    (`PEOPLE_FIELDS`): the five fields.
  - `Cargo.toml` (argon2 optimized in test builds), `crates/gl-node/Cargo.toml`
    and `Cargo.lock`: argon2 0.5.3, with blake2 0.10.6 and password-hash
    0.5.0, the only crates added (the lockfile was written by hand so
    nothing else moved; checked with `--locked`).
  - `docs/api/schema.graphql` (regenerated), README (*Signing in with an
    email and a password*), CHANGELOG (*Added*).
- **Checked against 0.12.0:** the running 0.12.0 node answers
  `POST /sign-in` with 401 `UNAUTHORIZED`, as any path it doesn't have,
  not 404 as the plan first said. The README and the plan say so.
- **Gate:** passed (2026-12-30): fmt, clippy, anchors, names, guard;
  2,167 tests passed, 0 failed. `--check-all`: 1,561 checks in 29 files,
  every anchor once.
- **Revert checks:** `scripts/revert_specs/sign_in.json`, new, 37 checks
  (SI-R1 to SI-R37; SI-R27 to SI-R37 added after the review). The first
  run, of SI-R1 to SI-R26 before the review: 26 of 26 bite. After the
  review's rework, all 37 were run: 35 bit and two (SI-R4, SI-R5) no
  longer compiled, their text written for `set_up` before it moved into
  `change`; re-anchored over the whole insert, both bite. Every check
  bites by a failing test. L-R1 (`ledgers.json`) and U-R21
  (`users.json`) were re-anchored, the code around them having changed
  (`serve` factored out, `caller_of`): both bite. Unpinned: the re-checks
  after the hash, of the setup code in `set_password` and of the stored
  password in `sign_in` (a change landing while a hash runs); no test
  races a hash against a change.
- **Departures from the plan:** the cap's fields (`setSessionLimit`,
  `sessionLimit`) are in this unit, not unit 2 (`plan.md` says why). An
  older server's answer is 401, not 404. Three tests first written were
  dropped, since no revert could make them fail: a login with no password
  signing no one in (an unset password is checked against the dummy
  hash, which nothing matches), a new password ending the sessions (the
  setup code before it already has), and a key never taken as a session
  (a key has no session's hash). The code that only they covered went
  with them: `set_password`'s clearing of the sessions, and the session
  lookup's own prefix check (the key check routes by the prefix).
- **Review:** the reviewer subagent, on the diff (no build). Applied:
  - (High) the hash limit's permit was held by the caller, so a caller
    that stopped waiting freed it while its hash still ran, and more than
    four could run at once: the permit moves into the blocking closure,
    with `the_hash_limit_holds_when_callers_stop_waiting` (SI-R28).
  - (Moderate) a change whose caller stopped waiting could stop between
    writing the file and swapping the state: `change` runs in its own
    task, with `a_change_its_caller_stops_waiting_for_still_lands`
    (SI-R27).
  - (Moderate) an unknown email, a company not served and a server with
    no access list answered at once, telling them from a wrong password
    by time: each now checks a password against the dummy hash, with
    `an_unknown_email_is_checked_against_a_hash` and
    `a_refused_sign_in_checks_a_password_wherever_it_is_refused`
    (SI-R29, SI-R37).
  - (Moderate) an unreadable logins file answered 500, telling the
    caller it existed: the keyless calls answer as with no logins and
    log the cause.
  - An unticked session idled from the last use written, up to five
    minutes behind: the last use is kept in memory at every request
    (SI-R30).
  - A login left behind by a revoke on another server kept its email
    from the next person: `setUpLogin` takes the people on the list and
    drops such a login's claim (SI-R31, SI-R32).
  - Two `Logins` on one folder could each write over the other: one
    instance per folder, `Logins::shared` (SI-R33).
  - A file of another format was read, and the file had no size limit:
    `a_file_of_another_format_is_refused` and
    `a_file_past_the_limit_is_not_written` (SI-R34, SI-R35); the cap's
    range has SI-R36.
  - A file's parse error could quote what it read: only its line and
    column are logged.
  - The README's sign-out example lacked its content type (the guard
    answers 415), and a test's `code` variable hid the `code` helper.
- **Commit:** —
