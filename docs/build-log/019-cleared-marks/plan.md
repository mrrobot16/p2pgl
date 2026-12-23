# Plan: cleared marks (from intent.md, 2026-12-23)

Status: approved (2026-12-23).

## The record
A mark is an `event` of the node's own type, as the company label is:

```beancount
2026-12-23 event "openledger-cleared" "2 marked, 1 unmarked"
  by: "ana"
  record: "5f0c…"
  mark-order: "4127"
  at: "2026-12-23T15:04:05Z"
  cleared: "ab12…:1:-900.00:USD:Assets:Bank cd34…:1:-75.00:USD:Assets:Bank"
  uncleared: "ef56…:1:-12.00:USD:Assets:Bank"
```

- **A line is named by what it is, not where it is:** the entry (its first
  version's txid, which no edit changes), the line's account, its amount
  and currency, and which of the entry's lines alike it is, counted from 1.
  Nothing in the name depends on a version, so a record means the same on
  a server that hasn't the entry yet, and after any edit.
- **This is decision 3 without more code:** a line whose account or amount
  an edit changes no longer has the name that was marked, and a line
  edited back has it again. An edit of anything else changes no name.
- **The later wins:** of the records naming one line, the one with the
  highest `mark-order` says whether it is cleared; of two with one order,
  which two servers apart can write, the one that takes the mark off.
  `mark-order` is in the record's body, from the clock 014's `edit-order`
  uses. Nothing of the envelope or the id is read: a record typed into a
  `.bean` can have another Lamport time, and so another v2 id, on the
  server that stamped it.
- **One record a call**, naming what was marked and what was unmarked.
  A call that changes nothing writes none.
- **Not a `ui-` record:** `writeRecord` writes only `ui-` types, so no
  client writes this one but through `setCleared`.

## The rule
A line of an entry's current version is **cleared** when the entry isn't
voided and either a bank row is on the line (`bank_lines`, 018) or the
latest record naming it marks it and its account is an asset or a
liability. A line of an older version, of a deleted entry or of a voided
one isn't. The rule is one function in `ledger`, used by every read, and
it applies the account rule to what it reads too: a record that names an
expense line, typed into the `.bean` or sent by a peer, marks nothing.

## The API
```graphql
enum ClearedStatus { NOT_CLEARED CLEARED }   # RECONCILED joins with reconciling

type Posting     { … cleared: ClearedStatus! }   # with bankLine: can't be unticked
type RegisterRow { … line: Int!  bankLine: Boolean!  cleared: ClearedStatus! }   # the row's own line

register(…, cleared: [ClearedStatus!]): [RegisterRow!]!     # null or empty: every line
registerPage(…, cleared: [ClearedStatus!]): RegisterPage!   # total counts those asked

input ClearedLineInput { txid: TxId!  line: Int!  cleared: Boolean! }
type ClearedLine { txid: TxId!  line: Int!  ok: Boolean!  cleared: ClearedStatus
                   code: String  message: String }
setCleared(lines: [ClearedLineInput!]!): [ClearedLine!]!
```

- **`setCleared`** takes up to 1,000 lines, each the current version's
  txid and the line counted from 0, as `MatchCandidate.line`. Each is
  answered on its own; those accepted are written as one record, or none
  of them if the write fails. A write key, on any server.
- **Refused, each line by itself:** `NO_SUCH_TRANSACTION`, `NOT_CURRENT`
  (the txid is an older version), `NO_SUCH_LINE`, `VOIDED`,
  `NOT_A_CLEARABLE_ACCOUNT` (not `Assets:` or `Liabilities:`), `BANK_LINE`
  (unmarking a line a bank row is on), and a line given twice in a call.
- **Answered as done, with nothing written:** a line already as asked, and
  marking a bank's line.
- **Weight:** one field on `Posting` takes every field that gives lines up
  by one: `approveImport`, the largest, to 62 of the 63 allowed. With the
  row's three fields `register` goes to 52 and `registerPage` to 54.
  Reconciling adds a value to the enum, not a field.
- **`RegisterRow.line`** is the row's line counted from 0, what
  `setCleared` takes; until now it was only the end of `id`.
- **The filter is a list** so that it keeps its type when `RECONCILED`
  joins: the old register's *No reconciled* is then `[NOT_CLEARED,
  CLEARED]`.

## Files that change
- `crates/ledger/src/cleared_record.rs` (new): the type, a line's name
  written and read, the fold (`ClearedMarks`), the rule.
- `crates/ledger/src/dag.rs`: the records indexed as they are inserted,
  as the label's are; `crates/ledger/src/service/authoring.rs`:
  `record_cleared_event_staged`; `lib.rs`.
- `crates/gl-node/src/graphql/cleared.rs` (new): `setCleared`;
  `types.rs`, `query.rs`, `register.rs`, `mutation.rs`: the fields.
- `crates/gl-node/tests/shipped_binary.rs`, `xtask/src/measure_imports.rs`.
- `scripts/revert_specs/cleared_marks.json` (new, `CM-R…`).
- README, CHANGELOG, OPERATIONS, `docs/api/schema.graphql`, Insomnia.

## Order of work
1. **The record, the rule, `setCleared`, `Posting.cleared`.** A line is
   marked and unmarked and reads so wherever an entry's lines are given.
   Through edits, a void and its restore, a delete and its restore, a
   match and its unmatch, and a restart. The upgrade rehearsal runs with a
   mark in the books: 0.11.0 must start on them and keep the record.
2. **The register:** `RegisterRow.line`, `bankLine` and `cleared`, the
   `cleared` filter on `register` and `registerPage`, and the page's total
   of those asked.
3. **Between servers, and measured:** three servers on the shipped binary
   (marks on different lines while apart all stand; a mark and an unmark
   of one line, the later wins on all three; a mark that arrives before
   its entry). A server on 0.11.0 between two on this version passes the
   record on. Measured on books of 50,000 entries: a register page with
   and without the filter, and a call of 1,000 lines.

## Risks
- **A release that doesn't know the record** (unit 1, the riskiest): the
  code read says 0.11.0 takes any `event` from a peer and from its file,
  and checks no type. If the rehearsal shows otherwise, a rollback after
  the first mark would not start, and the record must then be one 0.11.0
  does take, or OPERATIONS must say every server is upgraded first and a
  rollback takes the marks out. Shown before anything else is built on it.
  Tried on 2026-12-23 with 0.11.0's binary, before any code: started on
  books with such a record typed into the `.bean`, it took the record,
  stamped and signed it, kept it in the file, and `verify` answered ok.
  The rehearsal shows the same for a record this version wrote.
- **Replication and arrival order:** the fold must give one answer for
  any order of arrival, and for a record whose entry comes later. Tested
  in `ledger` by folding every order, and in unit 3 between servers.
- **A long value:** 1,000 lines is a value of about 150 KB in one record,
  under the 1 MiB a record may be. A test writes and reads one at the
  limit, across a restart.
- **Two lines alike in one entry** are told apart only by their order:
  with the first of two removed by an edit, the second takes its name and
  its mark. Left so; the README says it.
- **An amount written two ways** (`900.0`, `900.00`) must be one name:
  the name holds the number without trailing zeros.
- **The filter reads every line of the account** to count its total: on
  50,000 lines, measured in unit 3.
- **Start over, imports, exports:** marks stay in the archive with their
  entries (015, already so); a `.bean` import leaves `event`s out (017);
  the downloaded file keeps the records, as it keeps the label.

## Alternatives rejected
- **A mark as an edit of its entry** (a key on the line): two records and
  a new txid for each tick, and a mark lost to any edit of the entry made
  on another server meanwhile. The maintainer chose the record.
- **A line named by a version's txid and its place:** a server holding the
  record before the version can't read it, and following a line through
  edits needs the versions' tree walked at every read.
- **A `ui-` record written by the UI:** any write key could then mark any
  line of any account, and each UI would fold them its own way.
- **A Beancount posting flag** (`* Assets:Bank …`): changing it is an edit
  of the entry.
- **Who marked and when on each line:** two more fields on `Posting` take
  `approveImport` past its weight. It is in the record; a query for it
  waits until the UI asks.

## Proof
- `ledger` tests: a name written and read back; the fold in every order;
  the rule through an edit of the amount and back, a void, a delete, a
  bank row on and off; an expense line named by a typed record.
- `gl-node` tests: `setCleared`'s answers and refusals; one record a call
  and none for a call that changes nothing; a read key refused; a restart;
  the register's rows, filter and total.
- `shipped_binary`: unit 3's three servers; the rehearsal from 0.11.0.
- A revert check for each rule above (`CM-R…`), each biting.
- README (*Cleared marks*), CHANGELOG (*Added*), OPERATIONS (*To 0.12.0*).

## Unit 1, as built (2026-12-23)
- **The record** is as planned, with `at` beside `by`. One function in
  `ledger` (`cleared_record::body`) says what it holds, so the node sizes
  a record before writing it by the same words it is written with.
- **The fold is in the read model** (`ReadModel::cleared_lines`), taken as
  each record is indexed: at boot, from a local write, from a peer. The
  DAG holds no index of its own for these records.
- **Two records of one order:** the one that takes the mark off says.
  The plan had the higher id decide; an id can differ between servers for
  a record typed into a `.bean`, and the fold now reads nothing but the
  record's body.
- **Which version:** only a line of the version that is the entry now is
  cleared. `setCleared` answers `NOT_CURRENT` for any other, a deleted
  entry and a reversal among them.
- **`GIVEN_TWICE`** is the code for a line a call names more than once.
- **The ledger's own limit:** `record_cleared_event_staged` refuses a
  record of no lines, of more than 1,000, or with a space in a name,
  whoever calls it.
- **0.11.0:** the rehearsal ran with a mark in the books. 0.11.0 started
  on them, verified them, kept the record in the file, and this version
  read the mark again after it.
- **A record from outside is held to limits** (from the review): an order
  past the clock's ceiling counts as none, only a record's first 1,000
  names count, and a record `setCleared` writes takes an order one past
  the highest held for its lines, so a typed record with an order the
  clock hasn't reached doesn't hold a line for good.
- **A call works out an entry's names once,** however many of its lines
  it names, and a line named twice is answered with what it is once the
  call is done.
- **Not in this unit:** a record passed on between servers, by 0.11.0
  too, is unit 3's. The README says how the records add up between
  servers, which the fold's test shows for every order of arrival; real
  servers show it in unit 3.

## Unit 2, as built (2026-12-23)
- **`RegisterRow.line`, `bankLine` and `cleared`,** as the UI session
  asked: the row's place in its entry, whether a bank row is on it, and
  its status, each by the rule `Posting` reads.
- **`cleared: [ClearedStatus!]`** on `register` and `registerPage`: only
  the rows of the statuses given. Null and an empty list give every row.
  The filter runs with the others, before the paging, so the page's
  `total` counts the rows asked for.
- **Its cost:** an entry's cleared lines are worked out once for an entry,
  however many rows it has on the account (from the review: an entry may
  have a thousand lines): for the entries of the page, and with the
  filter for every entry of the account in the dates asked for. Measured
  in unit 3, with an entry of many lines on the account among the cases.
- **Its weight:** `register` offers 52 fields and `registerPage` 54.

## Unit 3, as built (2026-12-23)
- **Three servers, on the shipped binary:** a tick made on one shows on
  the others; made apart, ticks on different lines all stand, and of an
  untick on one server and a later tick on another the tick stands; a
  tick made on one server while another rewords the entry is on the
  reworded entry, and one made while another changes the line's amount
  isn't, until the amount is put back; a server away all the while has
  the same, and its untick is everyone's. Every server verifies, and one
  has the same after a restart.
- **0.11.0 between two servers on this release** keeps each record in its
  file and passes it on: a tick made while the third server was stopped
  reaches it from the 0.11.0 server alone, the first being stopped by
  then. Upgraded, that server shows the ticks. Run with
  `GL_NODE_PREVIOUS_BINARY`, as the rehearsal is, and by `release.sh
  --previous`; skipped without.
- **A mark that arrives before its entry** has no test of its own between
  servers, where the order can't be set: the server that was away takes
  the entries and the marks together, in whatever order they come, and
  the fold's test in `ledger` takes every order.
- **Measured** (`cargo xtask measure-imports --entries 0 --existing 50000
  --cleared-lines 20000`, the release build): a call of 1,000 lines in
  0.01 s, and one of the 999 lines one entry has on the account in
  0.01 s; a page of the register in 0.03 s for 100 rows and 0.04 s for
  1,000, with the statuses or without; a page of 100 of the cleared rows
  with their total (20,000 of 50,000), or of the others, in 0.06 s; the
  999 rows of the one entry in 0.04 s. Memory: 467 MiB at boot, 707 MiB
  at its highest; 612 MiB in a run that marked 1,000 lines.

## What the UI session said (2026-12-23)
The shape suits. Taken, all in unit 2:

- **`RegisterRow.line`** and **`RegisterRow.bankLine`**: the place
  `setCleared` takes without reading it out of `id`, and what says a ✓ is
  the bank's and can't be unticked.
- **The filter as a list,** `cleared: [ClearedStatus!]`, null or empty for
  every line: the old register's *Reconcile status* has All, Reconciled,
  Clear, No status and No reconciled.
- **Who marked a line and when** isn't shown: it stays in the record, and
  a query waits until a screen asks.
- **No other screen** filters by cleared before reconciling.

How the UI will call it: a batch that changes fields and marks is
`changeTransactions`, then `setCleared` on the versions it made
(`BatchChange.to`), and its *Undo* sends the opposite `setCleared` too. A
new or edited entry saved with its ✓ ticked is the same two calls. A
voided row shows no ✓; `VOIDED` and `NOT_CURRENT` are shown for the line,
the row read again on `NOT_CURRENT`.
