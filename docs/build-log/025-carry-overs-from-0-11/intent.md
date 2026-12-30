# Intent: what 0.11.0 left open

Status: approved (2026-12-30).

## Problem
0.11.0 shipped with two ways an import puts back what a person took
out of the books, a few untested paths, a revert tool that can test a
stale build, and tests that fail now and then with no cause found
(017's log, *Known and left*; 018 and 023's logs).

- **A file imported again brings back entries deleted since.** An import
  passes over an entry the books have (`SKIPPED`), but one the books
  have deleted doesn't count as had (017 unit 1's rule), so it waits,
  and approving the import writes it again. A bank export that overlaps
  the last one does this to every entry a person deleted in the overlap.
- **Undo an approval, approve again, undo that undo: the entry is there
  twice.** The undo deletes what the approval wrote, and the entries
  wait again; approving again writes new copies, because the deleted
  ones don't count as had; undoing the undo restores the deleted ones
  beside the copies.
- **Untested:** a node stopped between an approval's commit and its note
  on the import; a row put back when the inbox is at its limits.
- **The revert tool can test a stale build:** it copies the tree with
  `rsync -a`, which sets each file's time back to the repo's. A file a
  check changed and put back then looks older than the build made with
  the change, and cargo may take that build as up to date, so a later
  check runs against a binary with an earlier check still in it.
- **Failures with no cause found:**
  - the bank tests' connection to their mock of Plaid on loopback (017);
  - `no free UDP port` in `ledger join` (018 unit 5);
  - 018's `a_match_is_the_companys_on_every_server` (seen once in 023
    unit 3's gate): C had the same current version and history as A,
    but counted it among `journalPage(fromBank: true)`'s entries 0 times
    against A's 1. A test's race, or servers that disagree.

## Proposed outcome
- **A deleted entry counts as had, for an import:** passed over, one for
  one, as a live one is (`SKIPPED`, its txid the deleted entry), so a
  person who wants it back restores it. Only imports: a person's own
  `changeTransactions` add is judged as now. An import's own entries,
  deleted since by an undo or by hand, still wait again, as now.
- **Approving again restores what the import wrote and was deleted,**
  instead of writing a copy. An undo already leaves an entry changed
  since as it is and lists it (016 unit 4), so undoing the undo then
  leaves the entry once.
- **The two paths tested.**
- **The revert tool copies by content,** keeping a file's time unless
  its content changed.
- **The match test's divergence looked at until its cause is named,**
  since servers may disagree, and fixed. **The two other failures get a
  bounded look:** fixed where a cause is found; otherwise written down
  with what was tried, and the test made to say what it waited for.

## Who it is for
A bookkeeper importing overlapping files or undoing an approval; the
maintainer, whose gate and revert checks should fail only for a reason.

## Constraints
- Nothing already in the books changes; no record format changes; a
  0.11.0 server between two on this release still agrees with them.
- An entry alike to a deleted one is passed over one for one, as live
  ones are: a file with two payments alike, into books with one deleted,
  enters one.
- No GraphQL shape changes: `SKIPPED` and `txid` already exist; only
  their descriptions grow.
- `rehearse_join.sh` with start-over in it stays the maintainer's to run
  (two virtual machines; it leaves loopback).

## How we will know it worked
- A file imported, an entry of it deleted, the file imported again: the
  entry is `SKIPPED`, naming the deleted entry, and approving writes
  nothing for it.
- Undo, approve again, undo the undo: the entry once, and the undo lists
  it as changed since.
- A node stopped between an approval's commit and its note, restarted:
  approving again writes nothing twice.
- A put-back at the inbox's limits: refused or taken as the limits say,
  nothing lost.
- The revert tool: a file put back after a check keeps a time newer than
  that check's build.
- The match test's divergence: its cause named, with a test that fails
  on it before the fix and passes after.
- Revert checks bite for each mechanism.

## Decided (2026-12-30)
- An entry alike to one deleted is passed over by an import (`SKIPPED`),
  not left waiting with a mark.
- After an undo, approving again restores; the undo's undo then leaves
  the entry as changed since.
- The revert tool's stale build is fixed here.
- The failures: the match divergence until found; the other two a
  bounded look, then a note.
