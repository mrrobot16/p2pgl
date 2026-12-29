# Plan: reconciliation history and undo (from intent.md, 2026-12-28)

Status: approved (2026-12-28).

## The records
Two new things are written, each signed and sent to every server like the
records of 019 and 020, and neither changes an entry.

**An undo** is an `event` of its own type, dated the day it was made:

```beancount
2026-12-28 event "openledger-reconciliation-undone" "Assets:Bank:Checking USD, 2 reconciliations"
  by: "ana"
  at: "2026-12-28T15:04:05Z"
  record: "9c1e…"
  account: "Assets:Bank:Checking"
  undone: "5f0c… 7a2d…"
```

`undone` holds reconciliation ids (32 hex each), the chosen one first, at
most 1,000 a record; an account reconciled monthly for 80 years has fewer.
An undo has no order: there is no redo, so "this reconciliation is undone"
is a set every server adds to, whatever the order records arrive in. Of two
undos of one reconciliation (two servers apart), history names the earlier
by `at`, then the lower `by`, then the lower `record`.

**A line set back** rides on the record of cleared marks (019), with a third
key beside `cleared` and `uncleared`:

```beancount
2026-12-28 event "openledger-cleared" "0 marked, 1 unmarked, 1 set back"
  by: "ana"
  at: "2026-12-28T15:04:05Z"
  record: "…"
  mark-order: "4812"
  uncleared: "<line>"
  unreconciled: "<line>"
```

The same line is in `uncleared`, so the tick goes in the same record. Its
`mark-order` is one past the highest order any mark, unmark,
reconciliation or set-back naming the line has, so it stands after the
reconciliation it takes the line from.

## The rule
`ClearedMarks` keeps, for each line name, every reconciliation naming it
(id and order), not only the latest, and the highest order of a set-back
naming it; and the set of undone reconciliation ids. A line is reconciled
by: of the reconciliations naming it that aren't undone and whose order is
above its last set-back's, the one with the highest order; of two of one
order, the lower id, as 020 had it. With no undo and no set-back this is
020's rule exactly, so 020's records read the same.

- `reconciled_order_after` counts set-backs too, so a reconciliation made
  after a set-back reconciles the line again.
- `Statements` keeps every reconciliation by id (its parts taken as one:
  account, date, ending balance, order, `by`, `at`, the names held), not
  only each account's last. `last(account, currency)` is the latest that
  isn't undone, by 020's order. So after an undo the account's last
  statement is the one before, and `STATEMENT_NOT_AFTER_LAST` lets the
  undone statement's date through again.
- A record typed into the `.bean` is read the same way: an undo names ids,
  a set-back names lines. A set-back key on a line of an expense account
  changes nothing, as for marks.

## What a reconciliation's report says
All of it is worked out from the records and the books when asked; nothing
of it is stored but what the records hold.

- **As finished:** a line's name holds its amount (`entry:alike:number:
  currency:account`), so payments (the negative lines) and deposits (the
  rest) are read from the names. The beginning balance is the ending
  balance less what the lines come to. Exact sums, as 020's (`ExactSum`).
- **Each line:** its entry's id, the current txid and the line's place
  (null when the entry is deleted or no longer has the line), date, payee,
  narration, the entry's metadata (as `MatchCandidate.metadata` gives it),
  the amount from the name, and what the line is now (`ClearedStatus`).
  A line whose entry this server doesn't hold yet has only the name's
  amount, with `held: false`.
- **Changed since:** for each line, at most one change, the first of these
  that is true:
  1. `SET_BACK`: a set-back after this reconciliation names it; who and
     when from that record.
  2. `DELETED`, `VOIDED`, `EDITED`: the entry is deleted, voided, or its
     current version no longer has the line (an edit changed its account
     or amount). Who and when from the entry's history: the latest
     applied change that took the line away.
  3. `RECONCILED_AGAIN`: the line is reconciled by another reconciliation
     (two servers apart). Who and when from that reconciliation.

  `amount` is what the change moves the next beginning balance by: less
  the line's amount for 1 and 2, nothing for 3. `changedSince` on the
  reconciliation is their sum. An undo is not a change of a line: an
  undone reconciliation's report lists what was done to its lines, as a
  standing one's does.

## The API
Added to `docs/api/schema.graphql`; names as the UI session asked.

```graphql
type Reconciliation {            # 020's, with more fields
  id: String!
  account: String!
  statementDate: Date!
  endingBalance: Amount!
  lines: Int!
  finishedAt: String!            # UTC, by the clock of the server it was made on
  finishedBy: String             # user id; null: the operator key
  finishedByName: String
  beginningBalance: Amount!      # as finished
  payments: StatementLines!      # as finished
  deposits: StatementLines!
  changedSince: Amount!
  complete: Boolean!             # every part held on this server
  undone: Boolean!
  undoneAt: String
  undoneBy: String
  undoneByName: String
}

type ReconciliationReport {
  reconciliation: Reconciliation!
  lines(limit: Int! = 1000, offset: Int! = 0): ReconciledLinePage!
  changes(limit: Int! = 1000, offset: Int! = 0): ReconciliationChangePage!
}

type ReconciledLine {
  entryId: String!
  txid: TxId                     # current version; null: deleted, or not held
  line: Int                      # place in that version; null: not there now
  held: Boolean!
  date: Date
  payee: String
  narration: String
  metadata: [MetadataEntry!]!
  amount: Amount!
  cleared: ClearedStatus!        # what the line is now
}

type ReconciliationChange {
  kind: ReconciliationChangeKind!  # SET_BACK, EDITED, DELETED, VOIDED, RECONCILED_AGAIN
  entryId: String!
  txid: TxId                     # the version it is now; null when deleted
  line: Int
  amount: Amount!                # what it moves the next beginning balance by
  enteredBy: String              # null: the operator key
  enteredByName: String
  at: String!
}
# ReconciledLinePage and ReconciliationChangePage: rows and total, as RegisterPage.

extend type Query {
  reconciliations(account: String!, currency: String): [Reconciliation!]!  # latest first, undone ones too
  lastStatements: [Reconciliation!]!   # each account and currency's last, undone ones passed over
  reconciliation(id: String!): ReconciliationReport   # null: no such id held
}
# Reconciling gains lastReconciliation: Reconciliation (the whole one).

extend type Mutation {
  undoReconciliation(id: String!, expected: [String!]!): [Reconciliation!]!  # admin; the chosen one first
}
```

- **`undoReconciliation`** is in `ADMIN_FIELDS`: a write key is refused
  before anything runs, and `me { allowedFields }` lists it for admin keys
  only. It undoes `id` and every later reconciliation of the account in
  that currency that isn't undone, all in one record or none. Refused,
  with nothing written: `NO_SUCH_RECONCILIATION`; `ALREADY_UNDONE`;
  `UNDO_TAKES_MORE` when it would undo one that `expected` doesn't name,
  with `undoes` (every id it would undo) in its extensions; `INVALID_INPUT`
  when `expected` names an id that isn't among them or more than 1,000. An
  id in `expected` undone meanwhile by someone else is fine: it is passed
  over, and the answer lists what this call undid.
- **`setCleared`** on a `RECONCILED` line: `cleared: false` sets it back
  (above) and answers `NOT_CLEARED`, or `CLEARED` when a bank row is on it;
  `cleared: true` writes nothing and answers `ok` with `RECONCILED`. The
  `RECONCILED` refusal goes. `BANK_LINE` stays for a bank line that isn't
  reconciled.
- **Read keys** read `reconciliations`, `lastStatements` and
  `reconciliation`, as every query.
- **Weight:** each root field stays under 64 fields. `Reconciliation` is
  flat; the report's lines and changes are only on `reconciliation(id)`,
  so `reconciling` grows by `Reconciliation`'s fields alone (28 now, about
  50 after). Measured by the schema test before each unit is ready.

## Files that change
- `crates/ledger/src/reconciliation_record.rs`: the undo's words, every
  reconciliation kept, `last` passing undone ones over, the as-finished
  summary from names.
- `crates/ledger/src/cleared_record.rs`: `unreconciled`, the fold above,
  `reconciled_order_after` with set-backs.
- `crates/ledger/src/read_model.rs`: the undo record taken; history,
  report lines and changes worked out.
- `crates/ledger/src/service/authoring.rs`: the undo record, staged.
- `crates/gl-node/src/graphql/reconciliation.rs`, `cleared.rs`, `query.rs`,
  `mutation.rs`, `types.rs`, `access_control.rs`; tests beside them;
  `tests/shipped_binary.rs`; `xtask/src/measure_imports.rs`.
- `scripts/revert_specs/reconciliation.json`, `cleared_marks.json`.
- README *Reconciling an account*, CHANGELOG (*Added*; the `RECONCILED`
  refusal's removal under *Breaking*, though it was never released),
  OPERATIONS, the schema, Insomnia.

## Order of work
1. **Undo and set-back**: the records, the rule, `undoReconciliation`,
  `setCleared` on a reconciled line, and `Reconciliation`'s new fields on
  what `reconcileAccount` and `undoReconciliation` answer.
2. **History**: `reconciliations`, `lastStatements`, `reconciliation(id)`
  with its lines and changes, and `Reconciling.lastReconciliation`.
3. **Between servers, the previous release, measured**: undos and
  set-backs across three servers with a 0.11.0 one between; the upgrade
  rehearsal; a report of 20,000 lines, history of 120 reconciliations,
  `lastStatements` over 100 accounts, and memory with them.

## Risks
- **The fold keeps more:** every reconciliation per line, not the latest.
  With 20,000 lines reconciled twice (apart) that is 40,000 entries;
  measured in unit 3.
- **Who and when for `EDITED`:** "the latest applied change that took the
  line away" needs the entry's history walked for each changed line; a
  report with thousands of edited lines is measured.
- **Undo across servers:** an undo names ids, so a reconciliation finished
  apart after it stands (decided). Its beginning balance is then off, and
  `beginningBalanceOff` and its report say so.
- **A set-back typed into the `.bean`** with an order past every other
  would stand after any later reconciliation of the line: the same as a
  mark typed so, accepted in 019.

## Alternatives rejected
- **Undo by order, like a mark:** a redo would then be possible, which was
  decided against, and an order-based undo arriving late could take a
  reconciliation it never saw.
- **Undo as a reconciliation of zero lines:** reads as a statement and
  would move the last statement's date.
- **Storing the summary in the record:** 020's records don't have it, and
  the names already hold every amount.
- **A separate set-back record type:** the tick and the reconciled status
  go together, and one record keeps them from arriving apart.

## Proof
- Ledger unit tests for the fold in every arrival order: undo before or
  after its reconciliation, set-back before or after, two undos of one id,
  a reconciliation made after a set-back, `last` after an undo.
- GraphQL tests as the UI's screens call them: the intent's whole story,
  each refusal, a write key's undo refused, `expected` short by one,
  *Mark all visible* over reconciled lines answering `ok`.
- Revert checks for each mechanism, in `reconciliation.json` and
  `cleared_marks.json`.
- The upgrade rehearsal with the 0.11.0 binary, and the mixed-version test.

## Unit 1, as built (2026-12-28)
- **Records:** as planned. The undo also says its `currency`, since an
  account is reconciled once for each. A set-back is the third key of a
  record of marks; `setCleared` puts each line set back in `uncleared`
  too, and the ledger refuses a set-back that isn't.
- **The rule:** `ClearedMarks` keeps every reconciliation naming a line,
  the highest set-back order and the undone ids; `reconciled_by` picks by
  the rule above. `Statements` keeps every reconciliation (`Held`: the
  statement, the names its parts hold, which parts), keyed by id and by
  account and currency, with each undo's who and when (the earliest).
  Two parts are one reconciliation when everything they say is alike, the
  balance written alike too; its lines are every line any of its records
  names, so two records typed for one part both count. Of two
  reconciliations typed alike but for what else they say, which stands
  for the id, and for an account's last, goes on past the balance to the
  account, the currency, who and when, so no two servers differ.
- **`Reconciliation`** gains, in this unit, `finishedAt`, `finishedBy`,
  `finishedByName`, `beginningBalance`, `payments`, `deposits`,
  `complete`, `undone`, `undoneAt`, `undoneBy` and `undoneByName`: 28
  fields in all, so `reconcileAccount` and `undoReconciliation` each offer
  28. Departures: `finishedAt` is nullable, for a reconciliation typed
  into the `.bean` without `at`; `changedSince` comes in unit 2 with the
  changes it adds up; `lines` counts the names held. A name writes its
  amount without trailing zeros (`-900`), so a total as finished is
  written with at least the ending balance's decimals, as `reconciling`
  writes the lines' own.
- **`reconcileAccount`** answers the reconciliation as the books then hold
  it, read after the commit, so its answer and history's will agree.
- **`setCleared`:** `RECONCILED` is no longer a refusal. The CHANGELOG
  corrects 020's *Added* entry rather than listing this under
  *Breaking*, as *Files that change* said: 0.12.0 isn't released, so no
  one has called the refusal. Marking a
  reconciled line answers `ok` with it; unmarking sets it back and answers
  `NOT_CLEARED`, or `CLEARED` for a bank's line.
- **Tests:** three GraphQL tests (`reconciliation_undo_tests.rs`): the
  intent's undo story with an admin and a write key, a line set back
  (a bank's line among them), and a set-back after a reconciliation typed
  past the clock; two ledger tests of the fold, the undos and set-backs in
  all 720 orders of arrival and the statements in each rotation. 020's
  test now marks a reconciled line and gets `ok`.
- **Revert checks:** RC-R48 to RC-R61, RC-R63 and RC-R65 to RC-R72 (23;
  RC-R62 and RC-R64 were dropped as the same reverts as RC-R59 and
  RC-R49). That a record taken twice adds no line is now the names' set,
  not a check. Re-anchored: RC-R1, RC-R2, RC-R6, RC-R10 (now "marking a
  reconciled line sets it back"), CM-R11, CM-R17, CM-R25.

## Unit 2, as built (2026-12-29)
- **The report** is worked out in `crates/ledger/src/reconciliation_report.rs`
  from the read model's public reads: each name is found again in its
  entry's current version (each entry looked up once a call), and its
  change is the first of the rule above. Who and when of a set-back come
  from the fold, which now keeps every set-back of a line with its `by`
  and `at` (`SetBack`, by order, then when and who, in any order of
  arrival): a report names the first after its reconciliation, the one
  that took the line from it. Of an edit, a void or a delete: the latest
  applied change of the entry from a version with the line to one
  without, its record's `entered-by`, and the kind is that change's, so
  a line edited away by Wes and its entry deleted by Ana reads `EDITED`
  by Wes; a deleted entry's line shows the version that change was made
  to. Of a reconciliation again: that reconciliation's `by` and `at`.
  A change's `at` written empty reads as null. A name with an amount past the cap is no line, as it is
  no amount in unit 1's totals.
- **Order:** lines, and changes in the same order, by the date of the
  version shown, then the entry and the name; lines of entries this
  server doesn't hold last.
- **`reconciliations`:** with `currency` null, every currency of the
  account; no refusals: an account never reconciled, or not one at all,
  lists none. Of two statements typed with one id, only the one the id
  names is listed. `lastStatements` is by account, then currency, and
  leaves out an account whose every reconciliation is undone.
- **`changedSince`** is worked out with the rest of the answer, under
  the same read, when the request selects it (`look_ahead`): once a
  reconciliation, however many aliases ask, and a list that doesn't ask
  reads no line. The report works it out from the lines it reads anyway.
  An undone reconciliation says what was done to its lines all the same.
- **One id, one account:** of two statements of one account typed with
  one id, history lists the one that would be the account's last; each
  account counts apart, as 020's last statement does, since every record
  typed without an id has the id "". (A reviewer's read caught a first
  try that counted ids across accounts, and took a last statement from
  every account but one.)
- **Departures from the API above:** `ReconciliationChange.at` is
  nullable, for a record typed without `at`, as `finishedAt` is.
  `ReconciliationReport` gains `id`: the test of what each root field
  offers needs a field holding no other. Counted from the schema,
  `Reconciliation` offers 31 fields, `Reconciling` 60 and
  `ReconciliationReport` 63, the most a heavy field may: the report can
  take no new field without one coming off.
- **Tests:** two GraphQL tests (`reconciliation_history_tests.rs`): *History
  by account* and its report through a set-back, edits away and back, an
  edit and a delete, an edit by one person and a delete by another, a
  void, a statement after the set-back, an undo and November finished
  again by someone else; a typed reconciliation naming a line of an
  entry not held. One ledger test of each reconciliation's set-back in
  either order of arrival, and the typed test lists an id once.
- **Revert checks:** RC-R73 to RC-R94 (22). Re-anchored: RC-R59, RC-R63,
  RC-R74, RC-R78, RC-R86. Not pinned: `changedSince` read once a request
  (a revert gives the same answers, only slower).
  `lastStatements`' order by account is pinned by its reversal (RC-R87):
  without the sort it would follow a hash map's, which a test catches
  only some of the time.

## Unit 3, as built (2026-12-29)
- **No product code.** Undos and set-backs are shown between servers on
  the shipped binary, with a server on 0.11.0 between two on this
  release, and in the upgrade rehearsal, and measured.
- **Three servers** (`undos_and_set_backs_are_the_companys_on_every_server`):
  March finished on A and undone on B; finished again on C. Apart, A
  undoes it again while B, knowing nothing of that, finishes April with
  another cheque and sets back one of March's. Together: April stands
  (the undo named only March), the set-back line is neither reconciled
  nor ticked, March's other lines keep their ticks, and every server
  says the beginning is off by -1,025.00 and lists the same three
  reconciliations; March's report says the same set-back everywhere. A
  set-back on C shows in April's report everywhere; May, finished on A
  after it, takes the line again and the beginning is right. April
  couldn't be finished again on its own date: the set-back leaves it
  standing, so the next statement is dated after it
  (`STATEMENT_NOT_AFTER_LAST`), which the test first tried and was
  refused.
- **With 0.11.0 between**
  (`the_previous_release_keeps_undos_and_set_backs_and_passes_them_on`):
  with C stopped A sets back one of March's cheques, finishes April and
  undoes it; the server on 0.11.0 comes to hold the set-back and the
  undo in its file, and C, with only it to hear from, has the cheque set
  back, April's cheque ticked and no more, and April listed undone. The
  server, upgraded, reads the same.
- **The upgrade rehearsal** gains a second ticked cheque; the
  reconciliation is undone, finished again, and that cheque set back
  from it. 0.11.0 on those files verifies them and keeps the undo and
  the set-back in its file, and this release afterwards lists the two
  reconciliations, the last statement and the report's `SET_BACK` as it
  left them.
- **Revert check:** RC-R95, a peer's undo not taken into what a server
  reads. The set-back between servers is a record of marks, whose peer
  path RC-R47 and CM-R32 already pin.
- **Measured** (`--history`, after `--reconcile`): OPERATIONS, *Sizing*.
  The fold's two reconciliations on each of 20,000 lines, and a report of
  20,000 changes, answer a page in 0.16 s at most. The times were about
  twice 020's for the phases 020 measured too, and 020's own commit,
  built and run the same day, gave the same: the machine, not the code.

## What the UI session said (2026-12-28)
1. The shapes fit *History by account*, its report, its summary and the
   *Reconcile* page, with names beside ids (`finishedByName`, each change's
   `enteredBy` and `enteredByName`); the entry's metadata and the line's
   place on each report line; the reconciliation's own fields in the
   report, so the report is one request; `Reconciling` with the last
   reconciliation; `me.allowedFields` listing the undo for admin keys
   only. Not needed: a count of lines not reconciled per account.
2. Undo takes the ids shown, not a count: `expected: [String!]!`, refused
   `UNDO_TAKES_MORE` with the ids it would take.
3. Undone ones listed, marked undone with `undoneAt`, `undoneBy` and
   `undoneByName`, their reports still readable (the maintainer's choice).
4. Pages of 1,000 with a total, for lines and changes alike.
5. `cleared: true` on a reconciled line answers `ok` with `RECONCILED`,
   with nothing written.
