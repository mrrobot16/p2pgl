# Build log

Every piece of work bigger than a one-line fix gets an entry here: why it is
being built, how, and how each step went. The entry is written before any code
and committed with it, so the history of the code can be read alongside the
reasons for it. Security findings keep their own trackers in `docs/audits/`.

## Layout

```
docs/build-log/
├── README.md            this file: the flow, the layout, the index below
├── _templates/          intent.md, plan.md, log.md
└── NNN-short-name/      one folder per piece of work, e.g. 001-peer-discovery/
    ├── intent.md        what and why
    ├── plan.md          how
    ├── log.md           one entry per commit-sized unit
    └── notes/           optional: research the plan relies on
```

Folders are numbered with three digits in the order the work starts, and never
renumbered; a dropped piece of work keeps its folder with its reason in
`log.md`. Copy the files from `_templates/` to start one.

## The flow: intent → plan → code → log

1. **`intent.md`** — what problem, for whom, and how we will know it worked.
   Written in plain language with Claude from a conversation; the maintainer
   corrects it and approves it (its status line then reads *approved* with the
   date).
2. **`plan.md`** — how: the files that change, the order of work, the risks,
   and the tests (and revert checks) that will prove it. Claude drafts it from
   the intent; the maintainer questions it ("what could break? which step is
   riskiest? what did you reject?") until someone new could build from it.
3. **Code**, as one or more commit-sized units, each passing `scripts/gate.sh`
   with its revert checks. If the work departs from the plan, `plan.md` is
   updated in the same unit, so the code and the plan agree.
4. **`log.md`** — each unit adds an entry when it is ready to commit: what
   changed, the gate result, the revert checks, any departure from the plan,
   and the commit hash once the maintainer has committed.

**`notes/`** holds what the plan was built on and someone later would want to
check: a library's API as read at the time, a measurement, a spike's result.

Keep `intent.md` and `plan.md` to about a page each. A change too small to need
them (a typo, a one-line fix) gets no entry.

## Index

| # | Work | Status |
|---|---|---|
| [001](001-peer-discovery/) | Peer discovery without a third party: own relay + direct addresses | done (d84083a) |
| [002](002-users-and-roles/) | People, keys and roles: a key per person, admin / write / read, who entered each write | done (4 of 4, cd51455) |
| [003](003-multi-ledger-node/) | Several company ledgers on one node, isolated, added at runtime | done (5 of 5, acbce10) |
| [004](004-no-python/) | No Python in the repo: revert checks and measurements in Rust, the git guard in shell | done (5adc9a4) |
| [005](005-installer/) | A one-command production install on a Linux server (Docker, HTTPS, backups, upgrades) | step 7 of 7 (0.3.0, then the real-network rehearsal) in progress |
| [006](006-list-accounts/) | List a ledger's accounts over GraphQL, posted to or not | done (54b4454) |
| [007](007-plaid-commitments/) | Keep what we told Plaid: bank connections, token secrecy, MFA before Link, retention in the installer | step 6f (OAuth redirect URI) done; steps 1–2, 7 on hold |
| [008](008-bank-feed-inbox/) | Bank-feed inbox: fetched bank transactions wait for a bookkeeper to classify them before any entry is written | done (3 of 3, fcec9e2) |
| [009](009-node-logs/) | One log line per HTTP request, and `openledger logs [--tail]` | done (3 of 3, e5f93ec) |
| [010](010-every-request-logged/) | A log line for every request, strangers' and `/health` included (no cap); strangers' lines can be turned off (`http::stranger`) | done (b83fb6a) |
| [011](011-web-ui-on-gl-node/) | gl-node's GraphQL API for a web UI, built first; a new UI (own repo, Vercel) follows | in progress: unit 1, the published schema (43a6e4f); unit 2, `me` and the company label (c5f42ee); units 2a and 2b, the trial balance per currency and the node endpoint through the installer's proxy (ba329b4); unit 2c, rate limits per key (62cb5ff); unit 3, account metadata (420ae5d); unit 4, entry and posting metadata (345cf8e); unit 5, the UI's own records (1fe29c7); unit 6, the register (4962d99); unit 7a, the fiscal year start and the Net Income split, with the 0.6.0 release preparation, the installer's files surviving a power cut, and the sandbox webhooks (dee54ce, v0.6.0); unit 14, compressed answers (9b6a6b3); unit 13, the journal newest first and pages with their total (55f2cc1); unit 1b, ignored bank transactions listed and restored (6ea3feb); unit 5b, the bank feed's entries of an account (eb674e5); units 2d, the inbox by bank account, and 18, one heavy request no longer holding up the others (775d600); unit 6b, a register of an account and its sub-accounts (9045b66); unit 3b, the bank's own balance (dc63d84); unit 6c, a register's balance within the period, and the 0.7.0 release preparation (afad5b7); the audit's curve25519-dalek advisory (afad5b7, released as v0.7.0); unit 8, `/health`'s start times (2a5c608); unit 8b, a public node's version without a key (e75afcb); units 8c, `/health`'s version without a key by default, and 21, a restarted company waits for its port (812b555); unit 20, a timed-out request's answer a browser can read (504) (aaeb76c); unit 3c, an account opened earlier, and the 0.8.0 release preparation (f1f562e, released as v0.8.0); unit 12, several periods from one read (da4bbd1); units 12b, the statement of cash flows, and 4b, a bank transaction split (e0d477d); unit 8a, the books as a clean Beancount file (30c6370); the 0.9.0 release preparation (a81295e, released as v0.9.0); unit 15, peer details (fb38928); unit 7b, the income statement grouped by a tag or by payee (912301b); unit 7c, every heavy field charged for what it selects (5029440); unit 24, the download's title and currencies (released in 0.10.0); unit 26, when an entry was entered (d16d8de); unit 27, a chart of accounts opened in one call (bdd1012); unit 28, a register row's other lines (9d958ec); unit 29, the voided entries listed (3f34904) |
| [012](012-full-word-names/) | No single-letter or abbreviated names in the Rust code (generics and lifetimes aside); clippy denies single letters | done (5617759, 8e37f3d): clippy denies single letters, `cargo xtask names` abbreviations |
| [013](013-sign-in/) | Signing in with an email and a password: logins on each server, setup codes from an admin, sessions sent as a key, "keep me signed in" and an admin's cap; released as 0.13.0 | in progress: unit 1, logins, setup codes and sessions (not committed) |
| [014](014-corrections/) | Editing and deleting entries: a reversal plus a replacement, shown as one entry with a history | done (released in 0.10.0, v0.10.0 on 72030a7); unit 1, current versions, done (f2d9bfd, 48e9b03); unit 2, editing and deleting, done (adbb87a); unit 3, the history, done (2f4b4e7); unit 4a, the bank feed, done (00af8db); unit 4b, what the bank does after, done (2824a90); unit 4c, the UI's review, done (bad810b); unit 5, several servers and the release, done (72030a7) |
| [015](015-start-over/) | Starting a company's books over: the books in use archived (restorable at any time), four options for what to keep | done (released in 0.11.0, v0.11.0 on 76edb17): unit 1, archives and a clean slate without banks (3f2f34d); unit 2, restore, download and delete (d84424f); unit 3, accounts and the app's dimensions (91414f0); unit 4, banks (83883d4); unit 5, the command line, two servers and the 0.11.0 release preparation (7c5004d) |
| [016](016-void-restore-batches/) | Voiding an entry, restoring a deleted one, and several changes as one batch with one undo | done (released in 0.11.0, v0.11.0 on 76edb17): unit 1, restoring a deleted entry (1043e63); unit 2, voiding an entry (f883210, 63f258f); unit 3, several changes as one batch (72b3779); unit 4, undoing a batch, and several servers (5419f52) |
| [017](017-imports/) | Importing transactions from files: a Beancount file, QuickBooks Online exports and bank statements, through a review list | done (released in 0.11.0, v0.11.0 on 76edb17): unit 1, new entries in a batch (a63181a); unit 2, the review list, with Beancount files (27b0939); unit 2b, the accounts a refused file names (5d46614); unit 3, entries the app read (75cd34b); unit 4, Pending without Plaid (71b7fac); unit 5a, statement rows in Pending (3a22c57); unit 5b, booking a statement's rows (b7199e4); unit 5c, the possible duplicate (189f729); unit 6, several servers, the upgrade and large files (76edb17) |
| [018](018-match-bank-transactions/) | Matching a bank row to an entry the books already have, and taking the match off | done (released in 0.12.0, v0.12.0 on 92171bf): unit 1, the rule and a match (0366088); units 1b, what its review found, and 2, a row back (5e72a15); unit 3, transfers (f38493f); unit 4, suggestions (205653b); units 5, several servers, the upgrade from 0.11.0, measured, and 6, a candidate's own keys (3114d8e) |
| [019](019-cleared-marks/) | Cleared marks: a line of an asset or liability account marked as shown by the bank, in a record of its own | done (released in 0.12.0, v0.12.0 on 92171bf): unit 1, the record, the rule, `setCleared` and `Posting.cleared` (f851eb4); unit 2, the register (5f644f2); unit 3, between servers, the previous release, measured (17f8160) |
| [020](020-reconcile-an-account/) | Reconciling an account against a statement: the ticked lines add up to the statement and become reconciled, in a record of its own | done (released in 0.12.0, v0.12.0 on 92171bf): unit 1, the record, the rule, `reconcileAccount` and `RECONCILED` (ee2dfcb); unit 2, `reconciling` (492c600); unit 3, between servers, the previous release, measured (689585a) |
| [021](021-statement-rows-across-uploads/) | Statement uploads: a bank's id names a row only when the date and amount agree, and a row like another upload's row is marked a possible duplicate | done (released in 0.12.0, v0.12.0 on 92171bf): one unit, the bank's id and the mark across uploads (2e7fd80) |
| [022](022-reconciliation-history-and-undo/) | Reconciliation history and undo: an account's reconciliations and their reports, undoing one with every later one, and one line set back | done (released in 0.12.0, v0.12.0 on 92171bf): unit 1, undo and one line set back (957a464); unit 2, history and reports (fe3a8d3); unit 3, between servers, the previous release, measured (6542cdd) |
| [023](023-closed-periods/) | Closed periods: a closing date for the company's books, writes dated on or before it refused, and the changes made after a close listed | done (released in 0.12.0, v0.12.0 on 92171bf): unit 1, the closing date and the rule (52710b7); unit 2, exceptions (9955ac8); unit 3, between servers, the previous release, measured (0025f06) |
| [024](024-start-over-banks-named/) | Start-over's banks named in the refusal: `BANKS_CONNECTED` carries `extensions.banks` or `extensions.plaidOff`, `LedgerArchive.kind`'s five values, the command line's hint from the extension | done (released in 0.12.0, v0.12.0 on 92171bf): one unit, the banks named and Plaid off said (e008111) |
| [025](025-carry-overs-from-0-11/) | What 0.11.0 left open: an import passes over what was deleted and restores what it wrote, two tests, the revert tool's stale build, the match test's divergence and two other failures | done (released in 0.12.0, v0.12.0 on 92171bf): unit 1, an import passes over what was deleted and restores what it wrote (e10f1ad); unit 2, the match test's divergence was the test's read (ffb7b78); unit 3, the revert tool's stale build and a test port race (3322ee2) |
| — | Relay with a company's own certificate authority (`relayCaCert`) | planned (decision C, 2026-10-09) |
| — | Windows support. Before it starts: `link_directory` in `crates/ledger/src/journal.rs` is unused on Windows, so `cargo clippy --target x86_64-pc-windows-gnu -- -D warnings` fails (it did before 012 too); and the `#[cfg(not(unix))]` code has never been built or tested (012 found std names broken there), so add a Windows build to CI first | noted, not planned (maintainer, 2026-11-25) |
