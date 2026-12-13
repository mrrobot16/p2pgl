# Intent: starting a company's books over

Status: draft (2026-12-13).

## Problem
A company that tried the app with test data, or connected the wrong bank, has
no way back to empty books. Deleting entries one by one adds reversals, so the
books never empty. The only way out today is to remove the company and add it
again (`removeLedger`, `addLedger`), which loses its people, its label and its
bank connections.

## Proposed outcome
The operator starts a company's books over, choosing what to keep. The books
in use are archived, never deleted, and any archive can be put back at any
time. Putting one back archives the books in use, so it can be undone too.
QuickBooks Online offers a one-way wipe, for young companies only; here the
archive makes it safe at any age.

The four ways to start over:

1. **Clean slate:** no accounts, no entries; bank connections removed.
2. **Fetch again:** no entries; every account kept; bank connections kept,
   and the bank's transactions fetched again from the start, into an empty
   bank inbox.
3. **Keep the accounts:** no entries; every account kept; bank connections
   removed.
4. **Drop the bank's accounts:** no entries; bank connections removed, with
   the accounts they were mapped to; every other account kept.

In every case the company keeps its name, its label, its settings and its
people, with their keys and roles. Whichever books are current, the people
are the company's current ones: a key revoked after a reset stays revoked
when an archive is put back.

Decided (maintainer, 2026-12-13):

1. **Archive, never delete.** Every reset and every restore archives the
   books in use first: the `.bean`, its journal, the bank inbox and the bank
   mappings of the time.
2. **Restore at any time,** by archive.
3. **The four options above.**
4. **The operator only,** with the operator key: from the app's operator
   session, the installer's CLI and the node endpoint. A company admin can't.
5. **Confirmed by typing the company's name,** for a reset, a restore and
   deleting an archive.
6. **Companies in `data/ledgers/` only.** The `default` company, the config
   file's ledger, can't start over.
7. **Several servers: a new mesh.** Starting over moves the company to a
   mesh of its own; the other servers keep the old books until they are
   invited again.
8. **Accounts kept (options 2–4):** each account open now, with its open
   date, currencies and metadata. Closed accounts, balance assertions, pads,
   notes and prices stay in the archive.
9. **A restore puts back the archive's own mesh,** so the servers that still
   hold those books sync with it again, and **its bank inbox and mappings.**
   Bank connections stay as they are now: one removed since is linked again.
10. **Every archive is kept** until the operator deletes it for good.

## Who it is for
A company's operator, after a trial with test data or a wrong bank, through
the web UI's operator session, the installer's CLI or the node endpoint.

## Constraints
- Nothing in a `.bean` is ever changed or deleted: an archive is the whole
  file as it was, its journal and bank inbox with it, downloadable as before.
  A restore may only add to it (the people as they are now).
- The new books are a new history. Records name their parents, so what is
  kept (people, the label, accounts) is written again by this server, not
  copied.
- Servers merge by union: a server that starts over in the same mesh is
  sent the old records back. Hence the new mesh.
- A bank connection removed is revoked at Plaid (007): putting an archive
  back can't bring it back.
- Plaid sends a transaction's history as far back as it was asked for when
  the bank was linked: "fetch again" reaches no further.

## How we will know it worked
The operator starts a company over with each of the four options, and the
books, accounts, bank inbox and bank connections are as the option says,
after a restart too. Its people sign in with the same keys. Putting the
archive back gives the books, balances and `verify` exactly as before the
reset, on the archive's mesh; putting the new books back after that gives
those. A key revoked between the two still doesn't work. A server still on
the old mesh neither sends the old books into the new ones nor receives the
new ones.

## Open questions (for the plan)
1. **The people written again:** where `auth.adminNodes` names other
   servers, records written by this one don't count. Refuse, or write them
   otherwise?
2. **"Fetch again":** how the bank's history is asked for from the start,
   and what happens to a bank transaction booked in an archive (it comes
   back to the inbox, as new).
3. **The label, fiscal year start and the UI's records:** which of them the
   new books carry, written again.
4. **Where archives live** in the company's folder, and how each is named
   and listed (date, option, the reset's operator).
