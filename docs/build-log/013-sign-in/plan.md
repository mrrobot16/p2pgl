# Plan: sign-in with email and password (from intent.md, 2026-12-30)

Status: draft (2026-12-30). The maintainer said to build without a separate
approval of this plan, so each unit's log says where it departs from it.

## Where logins live
`logins.json` in the company's folder, beside `ledger.bean`, node-private
(`FileTrust::NodePrivate`: 0600, this uid, written through a synced temp
file renamed over it, as the import store writes). It is not the secret
store: that needs `GL_NODE_SECRETS_KEY`, which only a server with Plaid has,
and Plaid holds its one instance. The file has no secret in the clear, only
hashes and emails:

- per person, by user id: the email (trimmed, lowercased, unique in the
  company), the password's Argon2id hash (PHC string), the setup code's
  SHA-256 and when it lapses, and the sessions;
- per session: the token's SHA-256, when it began, when it was last used,
  and whether "keep me signed in" was ticked;
- the company's cap, `sessionLimitHours`, or none.

Start-over leaves it in place (people keep their user ids), removal moves it
with the folder, and nothing of it is written to the books. The logins hang
off `AccessSource`, which the auth check and the admin API both hold; it is
opened on first use from the ledger's folder.

## Answers to the intent's open questions
- **The cap** is kept on each server, in `logins.json`: the intent's
  constraint is that nothing replicates that didn't before.
- **A setup code** is 32 lowercase hex digits (128 bits), lasts 7 days
  unused, and is one per login. Making one ends the password and every
  session of that person.
- **Sessions** are kept as hashes in the file, so they survive a restart.
  The last-used time is written only when it has moved 5 minutes or more;
  that is the only time a request writes the file. A person has at most 20
  sessions, and the oldest is dropped past that.
- **A token** is `session_` and 64 hex digits, sent as `X-Api-Key` like a
  key, so nothing in the UI's transport or CORS changes. The prefix tells it
  from a key.
- **A password** is 12 to 256 characters, with no class rules. The hash is
  Argon2id, 19 MiB, 2 passes, 1 lane (OWASP's floor), with at most 4 hashes
  at once on a server to bound memory. An unknown email hashes against a
  dummy so it takes as long. Unit 3 measures the hash on the installer's
  smallest server.
- **Without the box ticked** a session ends 1 hour after its last use or 12
  hours after it began. Ticked, it has no limit. The cap bounds both, from
  when the session began.
- **An older server** has no `/sign-in`. It answers it as any path it
  doesn't have, 401 `UNAUTHORIZED` (checked on 0.12.0), not
  `SIGN_IN_REFUSED`, so the UI can tell it and ask for a key.

## The surface
- `POST /sign-in` (and `/ledgers/<name>/sign-in`), with
  `{email, password, keepSignedIn}`, answers `{session, keepSignedIn,
  endsBy}`. A wrong password, an unknown email, a login with no password,
  a person off the access list, and a company not served all answer the
  same 401, `SIGN_IN_REFUSED`.
- `POST /set-password`, with `{code, password}`, answers `{userId}`. A bad
  code, or a company not served, answers 401 `SETUP_CODE_REFUSED`. A
  password outside the rule answers 400 `INVALID_INPUT`, judged only after
  the code is good, so no name can be probed; the code then still works.
- `POST /sign-out` with the session as `X-Api-Key` ends it and answers 200
  whatever was sent.
- These routes are behind the request guard and are charged to the
  strangers' per-address table: the existing limit, no new rule (intent).
- Admin GraphQL: `setUpLogin(userId, email)` answers the setup code
  (`email` is needed for a new login and optional after);
  `removeLogin(userId)`; `logins`; `setSessionLimit(hours)` and
  `sessionLimit`. These are people fields, refused with `NO_ACCESS_LIST`
  where there is none, but not access-record changes, so a server outside
  `auth.adminNodes` may set up its own logins.
- `revokeAccess` also removes the login on the server it runs on. On other
  servers the access list already refuses the sessions.
- `me.session`: whether the caller is in a session, whether the box was
  ticked, and when it ends at the latest.

## Order of work
1. **Logins, setup codes, sessions.** `logins.rs` with the file and its
   rules; `/set-password`, `/sign-in`, `/sign-out`; the auth check takes a
   session; `setUpLogin`, `removeLogin`, `logins`, `setSessionLimit`,
   `sessionLimit`; revoke removes the login. README *Signing in*,
   CHANGELOG *Added*. (*As built:* the cap's two fields came here from
   unit 2, since without them its code was dead and the gate's clippy
   refuses dead code.)
2. **`me.session` and the command line.** `me.session`; `gl-node user
   login USER EMAIL` and `user logins`.
3. **The shipped binary, measured, and the 0.13.0 release preparation.**
   Sign in, restart, and still be signed in; an upgrade from 0.12.0; the
   Argon2 time on a small server; OPERATIONS *To 0.13.0*.

## Risks
- **The riskiest step is unit 1's auth check.** A session must never be
  taken as a key or as the operator key, and must lose its role the moment
  the access list drops the person. The role is always read from the access
  list, never stored in the session.
- **Memory.** Each Argon2 hash takes 19 MiB, and anyone can ask for one;
  the cap of 4 at once bounds that.
- **Writes on the request path.** A session's last-used time is written
  at most every 5 minutes, on a blocking thread, with the logins' lock held.
- **Nothing replicates**, so there is no two-server risk beyond "a login
  works only on its own server", which the intent accepts.

## Alternatives rejected
- **GraphQL for sign-in.** Its mutations are closed to callers without a
  key (deny by default). Opening some for strangers would weaken that one
  rule, so the three keyless calls are routes of their own, as `/health` is.
- **The secret store.** See *Where logins live*.
- **An `Authorization: Bearer` header.** It would need CORS and the UI's
  transport changed, for nothing the prefix doesn't already give.

## Proof
- `logins.rs` unit tests, each with a `Bug-catch:`:
  - a code is used once and lapses after 7 days;
  - a new code ends the password and the sessions;
  - the idle and total limits, a ticked session with no limit, and the cap;
  - the file is reread whole and is node-private;
  - there are at most 20 sessions.
  (*As built:* no `Debug` test: the file's types have no `Debug` at all,
  and `Logins`' own shows only the folder, so no revert could fail one.)
- HTTP tests through the ledger router:
  - set a password, sign in, run `me`, sign out;
  - an unknown company answers as a wrong password;
  - a revoked person's session is refused;
  - a read person's session is refused a mutation.
  (*As built:* no test of a session on another company: each company has
  its own folder, so its own logins, and its own access list, whose user
  ids are another company's none; the test node that serves two companies
  keeps both in one folder, so it can't show it.)
- Revert checks in `scripts/revert_specs/sign_in.json`, one per rule
  above.
- Docs: README *Signing in*, CHANGELOG, OPERATIONS (unit 3), and the
  schema.
