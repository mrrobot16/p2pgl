# Intent: cleared marks

Status: approved (2026-12-23).

## Problem
A bookkeeper who holds the bank's statement beside an account's register
has nothing to tick. The books can't say which lines the bank has shown
and which are still on their way: a cheque written and not yet cashed looks
the same as one the bank paid a month ago. The register's ✓ column, which
the old UI had, stays empty, and reconciling an account, which comes next,
has nothing to start from.

## Proposed outcome
- **Mark:** a line of an entry, on an asset or a liability account, is
  marked cleared: the bank (or the card, or the lender) has shown it. The
  mark can be taken off. Many lines are marked or unmarked in one call.
- **A bank's line is cleared by itself.** A line with a bank row on it, of
  an entry booked from Pending or matched to a row (018), reads as cleared
  with nothing written.
- **The register says it:** each line of an account's register says
  whether it is cleared, and the register can be asked for only the
  cleared lines or only the others.

In the books no entry is changed: a mark is a record of its own, signed
and sent to every server as an entry is, naming the lines it marks. It
moves no money, and plain Beancount still adds up to the books.

Decided (maintainer, 2026-12-22):

1. **A record of its own.** A mark isn't an edit of its entry: the entry
   keeps its txid and gets no new version. One record names many lines.
2. **A bank's line is always cleared.** While a bank row is on a line the
   line is cleared, and that can't be taken off. Taking the match off, or
   deleting the entry, is what ends it.
3. **A changed line loses its mark.** When an edit changes the amount or
   the account of a marked line, the mark comes off: what the bank showed
   was the old line. An edit of the date, the words or the entry's other
   lines keeps it.
4. **Assets and liabilities.** A line on an income, an expense or an
   equity account can't be marked.

Approved with this intent (maintainer, 2026-12-23):

5. **Who and where:** every write and admin key, on any server of the
   company. A mark needs nothing only one server has.
6. **Two servers:** marks made on different lines while servers were
   apart all stand. Of a mark and an unmark of one line, the later wins,
   on every server alike.
7. **Deleted and voided entries have no cleared lines,** and can't be
   marked. An entry restored as it was has its marks again; so has a line
   edited back to what was marked.
8. **Marking a line twice** changes nothing and is answered as done.
9. **Who marked a line and when** is in the record, as for an entry.

## Who it is for
Bookkeepers, through the web UI: the ✓ column of an account's register,
its filter by status, and the batch action on the rows selected. The next
piece of work, reconciling an account against a statement, starts from
the lines that are cleared.

## Constraints
- Every server works out the same marks from the records it holds, in
  whatever order they arrive.
- A mark never changes a balance, a report or an entry's history of edits.
- What says a line is cleared is the node's record alone: no key a client
  sends on a line sets it, and no client writes the record but through
  the call that marks. A record typed into the `.bean` by the operator is
  taken, as a company label typed there is.
- A `.bean` with marks in it is still one plain Beancount reads.
- Matching, booking and editing stay as they are.

## Not now
The reconciled status (`R`), a statement's balances and the cleared
balance of an account: reconciling, the next entry. Marks on income,
expense and equity lines. A mark the bank feed sets on an entry it didn't
book or match.

## How we will know it worked
A bookkeeper ticks three cheques in the chequing account's register and
unticks one: the register shows two as cleared, and asked for the cleared
lines gives those two and the lines that came from the bank. The entries'
txids and histories are as before. One of the two cheques is edited to
another amount and is no longer cleared. On every server of the company
the marks are the same, after marks made on two servers while apart, and
after a restart.

## Open questions
- Asked of the UI session, and answered (`plan.md`, *What the UI session
  said*): what the register's ✓ column and its filter need, who marked a
  line and when (not shown), and what the batch action sends.
- Whether a server still on 0.11.0 takes the new record and passes it
  on, and starts on books that have one: the plan says how unit 1 shows
  it.
