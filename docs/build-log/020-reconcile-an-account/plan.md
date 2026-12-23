# Plan: reconcile an account (from intent.md, 2026-12-23)

Status: approved (2026-12-23).

## The record
A reconciliation is an `event` of the node's own type, as a cleared mark
is, dated the statement's date:

```beancount
2026-12-31 event "openledger-reconciled" "Assets:Bank:Checking 4210.55 USD, 37 lines"
  by: "ana"
  record: "5f0c…"
  at: "2027-01-04T15:04:05Z"
  mark-order: "4127"
  reconciliation: "9d3e…"
  part: "1 of 1"
  account: "Assets:Bank:Checking"
  ending-balance: "4210.55 USD"
  reconciled: "ab12…:1:-900.00:USD:Assets:Bank:Checking cd34…:1:-75.00:USD:Assets:Bank:Checking"
```

- **A line has the name a cleared mark gives it** (019): its entry, which
  of the entry's lines alike it is, its amount, its currency, its account.
  So intent decision 1 needs no more code: a line whose amount or account
  an edit changes no longer has the name that was reconciled, and a line
  edited back, or an entry restored, has it again.
- **Up to 1,000 lines a record,** as for a mark. A reconciliation of more
  lines is written as parts: one record for each 1,000 lines, all with one
  `reconciliation` id and `part: "2 of 5"`, in one commit, so a server
  writes all of them or none. A reconciliation takes up to 20,000 lines,
  what the UI's session loads; past that the call asks for an earlier
  statement date first.
- **Between servers a part is a record like any other.** A server that
  holds two parts of five has those lines reconciled and the others not
  yet. Until the rest arrive its beginning balance for the account is not
  the statement's ending balance, and it says so (`beginningBalanceOff`).
- **Not a `ui-` record:** no client writes one but through
  `reconcileAccount`. One typed into the `.bean` by the operator is taken,
  as a mark typed there is.

## The rule
Two things are kept for a line's name, each by the latest record naming
it, and neither changes the other:

- **Cleared or not** (019): the latest mark or unmark.
- **Reconciled, and by which reconciliation:** the record with the highest
  `mark-order` naming the line under `reconciled`; of two with one order,
  the one with the lower `reconciliation` id. The next entry adds what
  sets a line back (a later record naming it as no longer reconciled).

A line of an entry's current version is **reconciled** when the entry
isn't voided, the line's account is an asset or a liability, and a record
names it as reconciled. Otherwise it is cleared or not by 019's rule. A
mark or an unmark never takes `RECONCILED` off: one made on a server that
hadn't heard of the reconciliation yet changes nothing that shows. One
function in `ledger` gives a line's status, and every read goes by it.

A record written here takes an order one past the highest held for its
lines, as a mark does; an order past the clock's ceiling counts as none,
and only a record's first 1,000 names count.

**An account's last reconciliation** in a currency is the record held for
them with the latest statement date; of two with one date, the higher
order.

## Which lines a statement takes
For an account, a currency and a statement date, the lines that are, by
the rule above, **cleared and not reconciled**, on that account itself
(not its sub-accounts), in that currency, and:

- the entry is dated on or before the statement date; and
- where a bank row was matched to the line (018), the bank's own date for
  it (`bank-date`) is on or before the statement date too. A cheque dated
  30 December that the bank paid on 2 January is left out of December's
  statement without anyone saying so (the UI session's answer 3). A line
  an entry was booked from has no such date: the entry's date is the
  bank's.

Then without the lines the call names in `leaveOut`: the person's own
exceptions. A line in `leaveOut` that isn't one of the lines taken is left
out all the same and is no error.

An entry dated after the statement that the bank paid before it is not
taken: the person moves the entry's date (which keeps its mark).

The sums, the session's table (`registerPage … to: statementDate`) and
`reconcileAccount` read this one function, so the strip, the rows and what
is finished are the same lines.

## The API
```graphql
enum ClearedStatus { NOT_CLEARED CLEARED RECONCILED }

type Query {
  # Where an account stands, and with statementDate what a statement of
  # that date comes to. Any key.
  reconciling(
    account: String!
    currency: String             # needed when the account has lines in more than one
    statementDate: Date
    endingBalance: Decimal
    leaveOut: [StatementLine!]   # up to 1,000
  ): Reconciling!
}

type Reconciling {
  account: String!
  currency: String!
  lastStatementDate: Date        # null: never reconciled
  lastEndingBalance: Amount
  beginningBalance: Amount!      # what the reconciled lines come to now
  beginningBalanceOff: Amount    # beginningBalance less lastEndingBalance; null: never reconciled
  payments: StatementLines       # null without statementDate
  deposits: StatementLines
  clearedBalance: Amount         # beginningBalance and the lines taken
  difference: Amount             # endingBalance less clearedBalance; null without endingBalance
}

type StatementLines { count: Int!  total: Amount! }
input StatementLine { txid: TxId!  line: Int! }

type Mutation {
  # Write or admin key.
  reconcileAccount(
    account: String!
    currency: String
    statementDate: Date!
    endingBalance: Decimal!
    leaveOut: [StatementLine!]
  ): Reconciliation!
}

type Reconciliation {
  id: String!
  account: String!
  statementDate: Date!
  endingBalance: Amount!
  lines: Int!
}
```

- **Payments and deposits** as the UI session asked: payments are the
  lines that lower the account's balance in Beancount's sign, deposits the
  others. Each total keeps its sign.
- **`reconcileAccount` refuses the whole call** with an error that
  carries `code`, as `editTransaction` does (not the `{ ok code }` answer
  first proposed to the UI: one account, one outcome):
  `DIFFERENCE_NOT_ZERO` (with `difference` beside `code`);
  `STATEMENT_NOT_AFTER_LAST` (with `lastStatementDate`);
  `NO_SUCH_ACCOUNT`; `NOT_A_CLEARABLE_ACCOUNT` (not an asset or a
  liability; 019's code); `CURRENCY_NEEDED` (the account has lines in
  more than one currency and the call names none); `CURRENCY_NOT_HELD`;
  `TOO_MANY_LINES` (more than 20,000: reconcile to an earlier statement
  date first); `INVALID_INPUT` (more than 1,000 in `leaveOut`).
  `reconciling` answers the same codes for the account and the currency.
- **A statement no line is on** (a quiet month, the ending balance the
  beginning's) is finished like any other: one record of no lines.
- **`setCleared` refuses a reconciled line,** marking or unmarking, with
  `RECONCILED`; the line's answer says `cleared: RECONCILED`. Setting one
  line back comes with the next entry.
- **`RECONCILED` on `Posting.cleared`, `RegisterRow.cleared`** and in the
  `cleared` filter of `register` and `registerPage`. The old register's
  *No reconciled* is `[NOT_CLEARED, CLEARED]`.
- **The bank's date is on the row already:** a matched line's
  `lineMetadata` has `bank-date` (018). No field is added for it.
- **Weights:** `reconciling` offers about 27 fields and
  `reconcileAccount` about 8. `Posting` and `RegisterRow` gain none: the
  status is a value. `approveImport` stays at 62.

## Files that change
- `crates/ledger/src/reconciliation_record.rs` (new): the record's words,
  its parts, what it holds read back.
- `crates/ledger/src/cleared_record.rs`: the fold keeps the reconciled
  names beside the marks; a line's status (three values) in place of
  cleared or not.
- `crates/ledger/src/read_model.rs`: the records taken as they are
  indexed; a line's status; an account's last reconciliation; the lines a
  statement takes and what they come to.
- `crates/ledger/src/service/authoring.rs`: writing a reconciliation's
  parts in one commit.
- `crates/gl-node/src/graphql/reconciliation.rs` (new) and its tests:
  `reconciling`, `reconcileAccount`.
- `crates/gl-node/src/graphql/`: `types.rs` (`RECONCILED`), `cleared.rs`
  (the refusal), `register.rs` and `query.rs` (a status where a yes or no
  was), `mutation.rs`, `mod.rs`.
- `crates/gl-node/tests/shipped_binary.rs`, `xtask/src/measure_imports.rs`.
- `scripts/revert_specs/reconciliation.json` (new, `RC-R…`); README,
  CHANGELOG, OPERATIONS, the schema, the Insomnia collection.

## Order of work
1. **The record, the rule and finishing.** The record and its parts; the
   fold and a line's status; the lines a statement takes; an account's
   last reconciliation; `reconcileAccount`; `RECONCILED` on lines, rows
   and the filter; `setCleared`'s refusal. The upgrade rehearsal from
   0.11.0 with a reconciliation in the books.
2. **`reconciling`:** where an account stands and what a statement comes
   to, from the function unit 1 finishes by. A test that the sums it
   gives and the lines `reconcileAccount` then takes are the same, with a
   bank's line dated after the statement and a line left out.
3. **Between servers, on 0.11.0, measured.** Three servers on the shipped
   binary: a reconciliation made on one shows on the others; one made
   while another server edits one of its lines; two of one account made
   apart; a mark made in ignorance of it. A 0.11.0 server between two on
   this release keeps the records and passes them on. `measure-imports`
   on books of 50,000 entries: a finish of 20,000 lines, `reconciling`
   before and after, the register asked for reconciled lines, memory.

One commit a unit. Each ends with the gate, its revert checks and a
review.

## Risks
- **A part missing.** A server that never gets one part of a
  reconciliation shows a beginning balance that is off for good. Parts
  travel as every record does, and anti-entropy brings what is missing;
  unit 3 shows a reconciliation of several parts arriving whole.
- **Two servers finishing one account apart.** Both records stand, and
  the account's reconciled lines then need not come to either ending
  balance. The node says by how much (`beginningBalanceOff`); what to do
  about it is the next entry's (history, undo, setting a line back).
  Until then the person can't mend it but by changing an entry.
- **The fold's meaning must not change after release.** 019's records
  are in books already (unreleased, but in the maintainer's own). This
  entry adds a key to read and changes nothing of what a mark means.
- **`reconciling` after every tick** walks the account's lines. The
  register's filter does the same in 0.06 s on 50,000 entries; unit 3
  measures this call.
- **The names' size.** A part of 1,000 lines on an account with a very
  long name can pass the size a record may have; the call is then
  refused whole, as `setCleared` is (019, known and left).
- **A record typed into the `.bean`** with the highest order holds its
  lines as reconciled until the next entry's set-back exists, and then
  refuses it as a mark's does. Known from 019.
- **A record dated far ahead** (found in unit 1's review): an account's
  last statement is the record's date, so one typed into a `.bean`, or
  sent by a peer, dated years from now keeps every statement before it
  from being finished, and nothing in this entry takes it back. The call
  itself refuses a statement dated after tomorrow. The next entry's undo
  must take a reconciliation's statement back with its lines.

## Alternatives rejected
- **A Beancount `balance` at the statement's end** (the data-placement
  note): fails whenever something is outstanding. Intent, point 5.
- **The call names the lines to reconcile.** The UI saves each tick as a
  mark, so the node already knows them; 20,000 lines in a request is
  1.8 MB of a 2 MiB limit; and the zero check refuses a finish whose
  lines changed under the person.
- **One register for cleared and reconciled** (the highest order of any
  record says): a mark made on a server that hadn't heard of the
  reconciliation would take `RECONCILED` off.
- **The beginning balance from the last record** rather than from the
  reconciled lines: a reconciled line deleted since would leave a hole
  the next statement finishes over. QuickBooks reads it from the lines
  too.
- **A bank's line judged by its entry's date alone:** December could not
  be finished with a cheque the bank paid in January matched to its row,
  since a bank's line can't be unticked.
- **A draft kept by the server:** intent decision 4.

## Proof
- `ledger` tests: a record and its parts written and read back; the fold
  in every order, parts and a mark in ignorance among them; a line's
  status through an edit of the amount and back, a void, a delete and a
  restore; the lines a statement takes, by each date and with `leaveOut`.
- `gl-node` tests: the intent's December and January; each refusal; a
  quiet month; more than 1,000 lines as parts in one commit; a read key
  refused; a restart; `setCleared` on a reconciled line; the register's
  filter; `reconciling`'s sums against what is finished.
- `shipped_binary`: unit 3's servers; the rehearsal from 0.11.0.
- A revert check for each rule above (`RC-R…`), each biting.
- README (*Reconciling an account*), CHANGELOG (*Added*), OPERATIONS
  (*To 0.12.0*, *Sizing*).

## Unit 1, as built (2026-12-23)
- **The record** is as planned. One function in `ledger`
  (`reconciliation_record::body`) says what a part holds, and one
  (`record_reconciliation_staged`) writes all of a reconciliation's parts
  or none: it asks once whether they fit together, before the clock is
  read, and takes the parts already staged back out when one can't be.
- **The fold is beside the marks'** (`ClearedMarks::take_reconciled`),
  in the read model, taken as each record is indexed. A line's status is
  one function's (`named_lines`), which `setCleared`, every read and the
  statement's rule go by. `ReadModel::cleared_lines` gives a status where
  it gave a yes or no.
- **Which lines a statement takes** is `ReadModel::statement_lines`: it
  also gives what the account's reconciled lines come to, so the zero
  check and unit 2's sums read one walk of the account's entries.
- **An account's last statement** is kept as the records are indexed
  (`Statements`). Of two of one date and one order the lower
  reconciliation id is the last, then the higher balance, then the one
  written with more decimals, so two servers holding records typed alike
  say the same.
- **`reconcileAccount`** as planned, with `Reconciliation { id account
  statementDate endingBalance lines }`. `CURRENCY_NEEDED` is also the
  answer for an account with no line yet when the call names no
  currency; with one named, such an account is reconciled, to a
  statement of no lines. `NO_SUCH_ACCOUNT` is an account never opened
  or closed that has no line.
- **From the review:** a statement dated after tomorrow is refused
  (`STATEMENT_IN_THE_FUTURE`), since its date would be the account's
  last statement; a currency is checked as any currency is, by the call
  and by the books; a currency the account was reconciled in before is
  taken though no line in it is left; and what a statement's lines come
  to is added up exactly, as a balance is, so that the order they are
  read in can't change whether a statement adds up.
- **`setCleared`** answers `RECONCILED` for a reconciled line, with
  `cleared: RECONCILED`, before it looks at anything else of the line.
- **`RECONCILED`** on `Posting.cleared` and `RegisterRow.cleared` and in
  the register's filter came with the status: no field was added.
  `reconcileAccount` offers 7 fields.
- **0.11.0:** the rehearsal ran with a reconciliation in the books.
  0.11.0 started on them, verified them, kept the record in the file,
  and this version read the line as reconciled again after it.
- **Not in this unit:** `reconciling` (unit 2); records passed between
  servers, by 0.11.0 too, and the measurements (unit 3). The README says
  how the records add up between servers, which the fold's test shows
  for every order of arrival.

## Unit 2, as built (2026-12-23)
- **`reconciling`** as planned: one read of the books under the read
  lock, by the function `reconcileAccount` finishes by
  (`ReadModel::statement_lines`), so the sums and what is finished can't
  differ. It checks the account, the currency and `leaveOut` as the call
  does, with the call's own function, and says nothing of the
  statement's date: a client compares it with `lastStatementDate`.
- **Without `statementDate`** the four sums are null, whatever else is
  given; `difference` needs `endingBalance` too.
- **`beginningBalanceOff`** is worked out exactly, as the difference is.
  It is a warning, not a bar: the test finishes a statement while it
  isn't zero.
- **From the review:** a record whose ending balance is past what an
  amount may be says no statement, so it can't make the query fail for
  its account; the docs name every cause of a beginning that is off, and
  say that a zero difference still leaves the call's refusals for the
  statement's date and size.
- **Its weight:** `reconciling` offers 28 fields.
- **Not in this unit:** every account's last statement in one call, which
  the UI session wants with history (the next entry).

## Unit 3, as built (2026-12-23)
- **Three servers, on the shipped binary:** a statement finished on one
  shows on the others, with where the account stands. Two Aprils of one
  account finished apart both stand: every line either names is
  reconciled, there is one last statement, and each server says the
  beginning is off by the same amount. A tick and an untick made by a
  server that hadn't heard of a reconciliation take nothing off it. A
  reconciliation stands on an entry another server reworded meanwhile;
  with the line's amount changed it is off everywhere, and put back it
  is on again. A reconciliation of 1,998 lines, two records, made on one
  server is whole on the others. A restart reads the same.
- **0.11.0 between two servers on this release** keeps the records in
  its file and passes them on: the third server, started with only the
  0.11.0 one to hear from, shows the lines as reconciled. Run with
  0.11.0's binary; `release.sh --previous` runs it.
- **Measured** (`measure-imports --cleared-lines 20000 --reconcile` on
  books of 50,000 entries): the figures are in OPERATIONS, *Sizing*. The
  tool checks that the call took the lines the query counted and that
  the account then stands at the statement.
- **No product code changed** in this unit.
- **From the review:** the three-server test waits for the untick made
  in ignorance to reach the other two servers before it holds the lines
  against it; the tool counts a reconciliation's records in the books'
  file once the node has stopped, and refuses `--reconcile` with more
  than 20,000 lines; the README says two reconciliations made apart may
  leave the account off, not that they do.

## What the UI session said (2026-12-23)
- **Each tick is saved as it is made:** a click sends `setCleared` at
  once, *Mark all visible* up to 1,000 lines a call, and the UI then asks
  `reconciling` again, so the strip is the node's sums. *Close without
  saving* sends the opposite of the session's ticks. Finish takes no
  lines, only `leaveOut`.
- **The strip is covered** by the fields proposed; the start screen uses
  the first four. Payments lower the account's balance in Beancount's
  sign, deposits raise it; for a liability the UI relabels them.
- **Codes wanted:** a difference that isn't zero, a statement date not
  after the last, an account that can't be reconciled.
- **A bank's line is judged by the bank's date,** so `leaveOut` is for
  the person's own exceptions. The reverse case is left to the person,
  who moves the entry's date. The row should show the bank's date.
- **No filter for money in or out:** the session loads its lines whole
  and its tabs choose among them.
- **One account at a time** for 0.12.0; every account's last statement in
  one call is wanted with history.
- **A session** is the account's lines not yet reconciled, to the
  statement date, loaded with `registerPage` in pages of 1,000, up to
  20,000 lines; past that the UI asks for an earlier statement date. A
  finish takes that many lines.

## For the UI, from the maintainer (2026-12-23)
A cleared entry is not locked in the UI: it is edited like any other, and
its tick comes off if the line's amount or account changes. The warning
before an edit is for a reconciled line only.
