# Intent: reconcile an account

Status: approved (2026-12-23).

## Problem
A bookkeeper who has ticked an account's lines against the bank's statement
(019) can't close the statement. Nothing says that the ticked lines add up
to the statement's ending balance, nothing sets them apart from the lines
ticked for next month, and next month's work has no balance to start from.
The old UI's *Reconcile* screen, and the register's `R`, wait for this.

## Proposed outcome
- **Where an account stands:** for an account, the node says what its
  reconciled lines come to, which is where the next statement begins (zero
  for an account never reconciled), and the date and ending balance of
  its last reconciliation. When the two balances differ, a reconciled
  line was changed since, and the node says by how much.
- **While ticking:** for a statement's date and ending balance, the node
  says what the ticked lines come to: the beginning balance, the payments
  and the deposits ticked, the cleared balance, and the difference from
  the statement's ending balance. A tick is a cleared mark (019).
- **Finish:** the bookkeeper names the account and the statement's date
  and ending balance. When the ticked lines up to that date bring the
  account's reconciled lines to the ending balance, they become
  reconciled: a third status, `RECONCILED`, beside `NOT_CLEARED` and
  `CLEARED`, on an entry's lines and the register's rows, and in the
  register's filter. A line the bank cleared after the statement's date
  can be left out.

In the books no entry is changed: a reconciliation is a record of its own,
as a cleared mark is, signed and sent to every server. It holds the
account, the statement's date and ending balance, and the lines. It moves
no money, and plain Beancount still adds up to the books.

Decided (maintainer, 2026-12-23), each after reading what QuickBooks
Online does:

1. **A reconciled line can still be changed.** gl-node takes an edit, a
   delete or a void of an entry with a reconciled line, as QuickBooks
   does after its warning. The warning is the UI's: the row says
   `RECONCILED`. A line whose amount or account changed, or whose entry is
   deleted or voided, is no longer reconciled, and the next entry's
   history lists it as changed since. No call that edits gets a new
   argument.
2. **Finished only at zero.** gl-node refuses to finish while the lines
   and the statement's ending balance differ. QuickBooks' *Add adjustment
   and finish* is the UI's to offer: it posts the adjustment as an
   ordinary entry, then finishes with that line among the rest.
3. **One line can be set back,** as QuickBooks lets `R` be taken off one
   line in the register. It is built with undo, in the next entry; until
   then marking refuses a reconciled line.
4. **Save for later needs nothing new from gl-node.** The ticks are
   cleared marks (019), in the books and on every server. The statement's
   date and ending balance stay in the browser until the statement is
   finished. A draft kept by the server can be added later.

Approved with this intent (maintainer, 2026-12-23):

5. **No `balance` line is written.** The note on where data lives
   (`011/notes/data-placement.md`) said a reconciliation writes a
   Beancount `balance` at the statement's end. That would be wrong
   whenever a cheque is still on its way: the books' balance on that day
   is the statement's plus what hasn't cleared, so the `balance` would
   fail in `verify`. The statement's ending balance is kept in the
   reconciliation's record instead.
6. **Who and where:** every write and admin key, on any server of the
   company, as for a cleared mark.
7. **Which accounts:** assets and liabilities, as for a cleared mark. One
   currency at a time: an account that holds two currencies is reconciled
   once for each.
8. **Which lines:** lines of the account that are cleared and not
   reconciled yet, of entries that count (not voided, not deleted), dated
   on or before the statement's date. A line a bank row was matched to
   goes by the bank's own date too: a cheque of 30 December that the bank
   paid on 2 January is not on December's statement. The person can
   leave out other lines.
9. **Statements in order:** a reconciliation's statement date is after
   the account's last one.
10. **Two servers:** of two reconciliations of one account made while
    servers were apart, both records stand. A line both name is
    reconciled once. What then no longer adds up is shown when history is
    built (the next entry), not hidden.

## Who it is for
Bookkeepers, through the web UI: the *Reconcile* screen (start, the
session with its summary strip and ticks, finish) and the register's `R`.
Reconciliation history, undo and the list of what changed since come with
the next entry and read the records this one writes.

## Constraints
- Every server works out the same reconciled lines from the records it
  holds, in whatever order they arrive.
- A reconciliation never changes a balance, a report or an entry's history
  of edits.
- What says a line is reconciled is the node's record alone, written only
  by the call that finishes a reconciliation.
- A `.bean` with reconciliations in it is still one plain Beancount reads.
- A server still on 0.11.0 keeps the record and passes it on, as it does a
  cleared mark's.
- Matching, booking and editing stay as they are. Cleared marks too, but
  that marking refuses a reconciled line.
- Every root field of the API still offers fewer than 64 fields: the
  status is a value of `ClearedStatus`, not a new field.

## Not now
The list of an account's reconciliations, one reconciliation's lines,
undoing one, setting one line back, and what changed since (the next
entry). A draft of an unfinished reconciliation kept by the server.
Closed periods. The statement's file attached to a reconciliation: gl-node
keeps no files. An adjustment, a service charge or interest entered from
the reconcile screen: they are entries, made with the calls there are.

## How we will know it worked
A bookkeeper reconciles the chequing account against December's statement:
the node gives a beginning balance of zero; with three of four lines
ticked the difference is the fourth line's amount, and finishing is
refused; with the fourth ticked the difference is zero and finishing
answers done. The four lines read `RECONCILED` in the register and on
their entries, the register asked for reconciled lines gives those four,
and the entries' txids and histories are as before. For January's
statement the node gives December's ending balance as the beginning. On
every server of the company the reconciled lines are the same, after a
restart, and with a 0.11.0 server between two on this release.

## Open questions
None left. The UI session's answers, and how a reconciliation of more
lines than one record holds is written, are in `plan.md`.
