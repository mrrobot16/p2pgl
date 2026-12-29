# Intent: reconciliation history and undo

Status: approved (2026-12-28).

## Problem
An account can be reconciled (020), but nothing can be taken back. A
statement finished against the wrong ending balance stays finished; a line
reconciled by mistake can't be set back, so marking refuses it; and once a
reconciled line is edited, deleted or voided, the only sign is that the
next beginning balance is off, with nothing saying which line moved it or
who did. The old UI's reconciliation history, its *Undo*, its report of a
past statement and the *Reconcile* page that lists each account's last
statement wait for this.

## Proposed outcome
- **History:** for an account, the node lists its reconciliations, the
  latest first: the statement's date, currency and ending balance, when
  it was finished and by whom, how many lines, and how much what changed
  since moves its beginning balance. An undone one stays listed, marked
  undone with who and when, and its report can still be read. For every
  account, the node gives the last statement in one call, for the
  *Reconcile* page.
- **One reconciliation's report:** the summary as it was when finished
  (beginning balance, payments and deposits, ending balance), each line it
  reconciled, and each line changed since: edited, deleted, voided, set
  back, or reconciled again by another, with who and when from the entry's
  history, and how much it moves the next beginning balance.
- **Undo:** an admin undoes a reconciliation. That one and every later
  reconciliation of the account in that currency are undone together, all
  or none, and the answer names them. The call says which ones the person
  was shown, and is refused if it would undo one more. Their lines are no longer
  reconciled; their ticks stay, so they read `CLEARED` and the statement
  can be finished again at once. The account's last statement is again
  the one before.
- **One line set back:** unmarking a reconciled line (`setCleared` with
  `cleared: false`), which 020 refuses, now takes both the reconciled
  status and the tick off: the line reads `NOT_CLEARED`, or `CLEARED`
  when a bank row is on it. The reconciliation stays and lists the line as
  set back.

In the books no entry is changed: an undo and a set-back are records of
their own, signed and sent to every server, as a reconciliation is.

Decided (maintainer, 2026-12-28), each after reading what QuickBooks
Online does:

1. **Who undoes:** admin keys only, as QuickBooks lets only the primary
   admin or an accountant undo. A write key may still set one line back.
2. **What an undo takes:** the reconciliation chosen and every later one
   of the account in that currency, as in QuickBooks, all or none. The UI
   asks first, naming them.
3. **Undone lines stay ticked:** they read `CLEARED`, as QuickBooks puts
   them back to cleared, and can be reconciled again at once. A line
   ticked by hand and never reconciled is left alone.
4. **One line set back:** any write key, by unmarking it; the line becomes
   not cleared and the reconciliation stays, as clicking the `R` blank in
   QuickBooks' register does.
5. **No redo:** an undo can't be undone; the person reconciles the
   statement again, as in QuickBooks. Unlike a batch's undo (016).
6. **A reconciliation's report:** the summary, the lines, and what changed
   since, with what, who, when and how much, as QuickBooks' report and
   its discrepancy report show.
7. **Two servers apart:** an undo names the reconciliations it undoes by
   id. A later reconciliation finished on a server cut off from it stands
   when the servers meet, and history shows that its beginning balance no
   longer adds up, as 020 decided for two reconciliations made apart.
8. **Who reads history:** every key, read keys included, as every
   QuickBooks user who sees reports can open these.
9. **Undone ones stay listed** (maintainer, 2026-12-28, through the UI
   session): marked undone, with who and when, their reports still
   readable. The last statement and the beginning balance pass them over.

## Who it is for
Bookkeepers and their accountants, through the web UI: *History by
account* with each reconciliation's report and *Undo*, the *Reconcile*
page's list of accounts, and the register's `R` taken off one line.

## Constraints
- Every server works out the same reconciled lines and the same last
  statements from the records it holds, in whatever order they arrive.
- An undo or a set-back never changes a balance, a report other than
  reconciliation's own, or an entry's history of edits.
- What says a line is reconciled, undone or set back is the node's records
  alone, written only by the calls that finish, undo and unmark.
- A `.bean` with these records in it is still one plain Beancount reads.
- A server still on 0.11.0 keeps the records and passes them on.
- 020's records keep their meaning: 0.12.0 isn't released, so the rule
  that folds them may change, but a record written by this branch's
  `reconcileAccount` reads the same after this entry.
- Every root field still offers fewer than 64 fields.

## Not now
Closed periods (the next entry). A draft of an unfinished reconciliation
kept by the server. The statement's file attached to a reconciliation.
Undoing only one reconciliation out of the middle. A list of lines that
weren't cleared as of a statement's date: the register's filter by status
and date gives it.

## How we will know it worked
A bookkeeper reconciles the chequing account for November and December.
History lists December then November, each with its lines and summary. A
December line is edited: December's report lists it as changed since, with
who and when, and January's beginning balance is off by its amount. A
write key's undo is refused before anything runs; an admin undoes
November, and the answer names November and December. Their lines read
`CLEARED`, history marks both undone, the account's last statement is none,
and November finishes again with the same ticks. A line set back reads
`NOT_CLEARED`, and its reconciliation's report lists it as set back. On
every server of the company all of this is the same, after a restart, and
with a 0.11.0 server between two on this release.

## Open questions
None left. The UI session's answers (2026-12-28) are in `plan.md`. Marking
(`cleared: true`) a reconciled line writes nothing and answers `ok` with
`RECONCILED`, so the UI's *Mark all visible* never meets a refusal.
