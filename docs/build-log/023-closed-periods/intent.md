# Intent: closed periods

Status: approved (2026-12-29).

## Problem
Once a month or a year is reconciled, reported on and filed, nothing keeps
it as it was. Anyone with a write key can type, edit, void, delete or
restore an entry dated in it, approve an import into it, or book a bank
row into it, and the figures already sent to a tax office or a lender
silently change. The old UI's *Close the books* setting waits for this.

## Proposed outcome
- **A closing date for the company's books:** an admin sets it, moves it
  forward when the next period is done, and moves it back to reopen. Each
  change is a record of its own, with who and when, and the node lists
  them, the latest first.
- **What is held to it:** every write that would add, change or take away
  an entry dated on or before the closing date: a new entry, an edit (from
  or to such a date), a void, a delete, a restore, an import's approval,
  a batch's undo, a bank row booked or matched. Opening or closing an
  account, and a `balance` line, dated then too. Refused for every key
  (`PERIOD_CLOSED`), with nothing written.
- **What a period's close doesn't touch:** reports, balances and the
  register read as before; nothing already in the books changes.
- **Between servers:** the closing date is the company's: every server
  works out the same one from the records it holds. An entry written on a
  server that hadn't yet heard of the close, while the servers were
  apart, is taken when it arrives, as every peer's entry is, so that the
  servers agree.
- **Changes made after the close:** the node lists the entries dated in
  a closed period that were written after it closed, by a server that
  was apart or while an admin had it reopened, with who and when.

## Who it is for
Bookkeepers and their accountants, through the web UI's *Close the books*
setting in the company's settings, and every screen that writes an entry,
which must tell a person why a change dated in a closed period isn't
taken.

## Constraints
- Every server works out the same closing date from the records it
  holds, in whatever order they arrive.
- A peer's entry is never refused for its date: the rule binds this
  server's own writes (authoring stays stricter than acceptance, as with
  a closed account, T98).
- A closing date sent by a peer binds this server's own writes, so a bad
  one (a date far ahead) must not shut a company's books for good: an
  admin can always move it back, and the plan says how a date in the
  future is treated (M-09).
- A `.bean` with the records in it is still one plain Beancount reads.
- A server still on 0.11.0 keeps the records and passes them on.
- Every root field still offers fewer than 64 fields.

## Not now
A closing date for one account alone. Separate dates for taxes and for
the books. A close that happens by itself each month. A period's figures
saved as they were at the close.

## How we will know it worked
An admin closes the books on 2026-11-30. A write key's new entry dated
2026-11-15, an edit of an October entry, a void of one, and an edit that
moves a December entry to November are each refused, an admin's too, with
nothing written; one dated 2026-12-01 is taken. The admin moves the date
back to 2026-10-31, voids the October entry and closes November again:
the void is listed as a change made after the close. A write key can't
move the date. The list of closing dates says who closed and when. On
every server of the company the same, after a restart, and with a 0.11.0
server between two on this release; an entry written dated November on a
server cut off from the close is taken when the servers meet, and listed
as made after it.

## Decided (maintainer, 2026-12-29)
Each after reading what QuickBooks Online and Xero do.

1. **A write dated in a closed period is refused for every key**, an
   admin's too (`PERIOD_CLOSED`), as Xero's lock date for everyone. To
   change a closed month an admin moves the date back, makes the change
   and closes again; each move is a record with who and when.
2. **Cleared marks, reconciliations, their undos and set-backs stay
   free** in a closed period: none changes an entry or a balance, and a
   month's last statement is often reconciled after the month is closed.
3. **A bank row dated in a closed period waits:** booking or matching it
   is refused (`PERIOD_CLOSED`), it stays in Pending, and the books keep
   the bank's date. An admin reopens, or the row is deleted.
4. **The changes made after the close are listed in this entry**, as
   QuickBooks Online's *Exceptions to Closing Date* report: entries dated
   in a closed period written after it closed, with who and when.

## Open questions
The UI session's answers (2026-12-29, its item 37) are in `plan.md`,
with what it asked back: an import's approval refused whole before
anything is written; starting over and restoring an archive; a closing
date after today.
