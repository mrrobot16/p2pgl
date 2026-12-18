# Intent: matching a bank row to an entry in the books

Status: draft (2026-12-18).

## Problem
A payment is often in the books before the bank shows it: a cheque written
on Monday, a card payment entered from its receipt, a history brought in by
an import. When the bank's row then arrives in Pending, a bookkeeper can
only book it, which enters the payment a second time, or ignore it, which
leaves the books with no word that the bank has it. Since 0.11.0 such a row
is marked as a possible duplicate, and nothing can be done with the mark.

## Proposed outcome
- **Match:** a row waiting in Pending, a bank feed's or a statement's, is
  matched to an entry the books already have. The row leaves Pending. The
  entry stays as it is, on its own date, and now says which bank row it is
  and what the bank's date for it was.
- **Unmatch:** the match is taken off. The entry is as it was before, and
  the row waits in Pending again.
- **Suggestions:** each waiting row names the entries it could be: a line
  on its account, of its amount, within ten days of its date, the nearest
  first. A person can look for any other entry of that account and amount.

In the books nothing is changed or removed, as in 014: a match is an edit
whose new version carries the bank's link, and an unmatch is an edit that
takes it off. Plain Beancount still adds up to the books.

Decided (maintainer, 2026-12-18):

1. **Any date.** A row may be matched to an entry of any date. The node
   suggests only those within ten days. The entry keeps its own date.
2. **The same amount.** The entry must have a line on the row's ledger
   account of the row's amount and currency. A row that differs, by a
   bank's fee say, is matched after the entry is edited to what the bank
   took.
3. **One row, one entry.** A deposit of 300 is not matched to three
   payments of 100, 120 and 80. It matches one entry of 300.
4. **A transfer takes a row from each account.** One entry between two
   bank accounts can be matched to the row each bank shows for it, a bank
   feed's or a statement's. A line holds at most one row.
5. **A matched entry follows the bank's rules.** The matched line's account
   and amount can't be changed, and the entry can't be voided. Its
   category, payee and memo can be changed. Deleted, its row goes back to
   Pending, or among the ignored when the delete says to exclude it.

Proposed, for the maintainer to confirm with this intent:

6. **Who and where:** every write and admin key, on the server that has the
   row, as for booking. Unmatching and deleting work on any server; the row
   goes back on the server that has it.
7. **Unmatch is for a match.** An entry booked from a row has nothing else
   behind it: it is deleted, as today. Where a transfer was booked from one
   account's row and matched to the other's, only the match comes off.
8. **A matched entry's date can still be edited:** it is the person's own,
   not the bank's. The bank's date is kept beside the match.
9. **Up to 200 a call,** each matched or refused on its own, as booking.

## Who it is for
Bookkeepers, through the web UI's Pending tab: *Match* beside *Categorise*
on a row, the suggested matches, *Find other match*, and *Undo* on the
Posted tab. A company that imports its history and then connects its bank
matches what the bank fetches again, where today it ignores it row by row.

## Constraints
- 014's rules hold: every server works out the same books from the records
  it holds, and one of two changes to one version wins everywhere.
- A bank row is never lost: one whose match is undone, deleted, or lost to
  another server's change of the same entry, waits in Pending again.
- What says a line is the bank's is the node's alone. No client, and no
  line typed into the `.bean`, may set it.
- Every server of a company is upgraded before the first match: 0.11.0
  takes a matched entry for one booked from the bank, and its first line
  for the bank's.
- Booking, ignoring and the possible-duplicate mark stay as they are.

## Not now
Several entries for one row, or several rows for one line. A difference
settled in the match itself. Matching by a rule (0.13.0). Cleared marks
and reconciling, which come next and build on this: a line with a bank row
is a line the bank has.

## How we will know it worked
A bookkeeper matches a cheque's bank row to the entry typed a week before:
the row leaves Pending, the entry is on the Posted list with its own date,
and its line names the row. Unmatched, the row waits again as the bank sent
it. A transfer booked from the chequing account's row is matched to the
savings account's row. On every server of the company the entry is the
same, a delete on one puts the row back on the server that has it, and all
of it holds after a restart.

## Open questions
- What the Pending tab shows for a suggestion, and whether it filters by
  "has a suggested match": the UI session says.
- What a delete of an entry with two rows answers for `bankOutcome`, which
  holds one today.
