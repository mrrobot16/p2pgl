# Intent: editing and deleting entries

Status: approved (2026-12-08).

## Problem
An entry posted by mistake can't be fixed from the app. The books only ever
grow, so a wrong category, a wrong date or a bank transaction posted twice
stays until someone types a reversing entry by hand.

## Proposed outcome
To the person it is an edit or a delete, as in QuickBooks. In the books
nothing is changed or removed: a delete adds an entry that reverses the old
one, and an edit adds that and the corrected entry. Lists and reports show
each entry once, as it is now; its history shows every version, who made each
change, and when. A posted bank transaction can be edited, or put back in the
inbox.

Decided (maintainer):

1. **A reversal plus a replacement** (2026-11-24), so plain Beancount adds up
   to the corrected books. One exception (2026-12-08): where two servers
   change one entry before they sync, the node's own `.bean` may be off for
   that entry. The API and the clean download are right.
2. **In 0.10.0** (2026-12-08), ahead of the imports.
3. **Anyone who can enter can edit and delete** any entry: every write and
   admin key. Read keys can't (2026-12-08).
4. **An edit wins over a delete** made on another server before they synced;
   of two edits, the later one (2026-12-08).
5. **A change that would break a balance assertion is refused**
   (2026-12-08).

## Who it is for
Bookkeepers and accountants, through the web UI (its item 23).

## Not now
Void (the row stays, at zero), restoring a deleted entry, a batch as one
change with one undo, cleared marks, reconciliation, and closed periods:
gl-node has none yet, so nothing is refused for its date.

## Done when
A bookkeeper edits an entry, deletes another and undoes a bank posting, and
on every server of the company the lists, reports, balances and the clean
download show the books as corrected, after a restart too.
