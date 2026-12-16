# Intent: voiding, restoring, and batches with one undo

Status: approved (2026-12-15).

## Problem
Since 0.10.0 an entry can be edited or deleted, one at a time and with no way
back. An entry deleted by mistake has to be typed again. A cancelled cheque
can only be deleted, so its number leaves the register. Forty entries
changed at once are forty changes, and forty to take back by hand.

## Proposed outcome
- **Void:** the entry stays in every list and register, on its date, with
  its payee, number and memo, and every amount at zero. Balances and reports
  no longer count it. Its history shows what it was.
- **Restore:** a deleted entry comes back as it was when it was deleted: the
  same entry, with its id and its history. A voided one comes back as it was
  before the void.
- **A batch:** up to 100 edits, voids, deletes and restores sent as one
  change. One undo puts each of them back.

In the books nothing is changed or removed, as in 014. A void is an edit
whose new version has every line at zero. A restore adds a version that
brings an earlier one back. Plain Beancount still adds up to the books.

Decided (maintainer, 2026-12-15):

1. **Who:** every write and admin key, as for edits and deletes (014,
   decision 3).
2. **A voided entry can be restored or deleted, not edited.** To change it,
   restore it first.
3. **An entry from the bank feed can't be voided.** The bank says the money
   moved; it is deleted, back to the inbox or excluded.
4. **A batch is all or nothing.** If one of its changes is refused, none is
   made, and the answer names each one refused and why.
5. **A batch can be undone at any time.** An entry someone changed since is
   left as it is and listed; the others go back. The undo is a batch too, so
   it can be undone.

## Who it is for
Bookkeepers and accountants, through the web UI: *Void* and *Restore* in a
transaction's window and the deleted list, and the register's batch actions.
Importing transactions from a file (later) writes its entries as one batch,
so a bad import can be taken back out.

## Constraints
- 014's rules hold: a reversal is what makes a change count, every server
  works out the same books from the records it holds, and a change that
  would break a balance assertion is refused.
- The new keys are the node's alone. No client, and no line typed into the
  `.bean`, may set them.
- Every server of a company is upgraded before the first void, restore or
  batch: 0.10.0 counts them right, but shows a void as an edit, and its own
  edits would copy the new keys.
- `editTransaction` and `deleteTransactions` stay as they are.

## Not now
Going back to an older version of an entry that is neither voided nor
deleted (an edit does it). New entries in a batch (the import's, later).
Batches of more than 100. Cleared marks, reconciliation and closed periods.

## How we will know it worked
A bookkeeper voids a cheque, and its row stays at zero with its number;
restores an entry deleted by mistake; changes the category of forty entries
as one batch and undoes it with one call. On every server of the company the
lists, registers, reports and the clean download agree, after a restart too.

## Open questions
- What the old app's register *Batch* did, row by row: the UI session knows.
  The plan assumes edits, voids, deletes and restores cover it.
