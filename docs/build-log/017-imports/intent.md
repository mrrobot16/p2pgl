# Intent: importing transactions from files

Status: approved (2026-12-16).

## Problem
A company comes with history: books from the old app or any Beancount
file, transactions exported from QuickBooks Online, statements downloaded
from a bank it won't connect. Today every one of those has to be typed in
again.

## Proposed outcome
Three kinds of file are taken, each all or nothing, and nothing reaches the
books until a person has looked:

- **A Beancount `.bean` file,** read by the node, which already reads the
  format.
- **QuickBooks Online's transactions,** from its *Journal* report and from
  its *Transaction List by Date*, read by the web app.
- **A bank statement** (CSV, OFX), read by the web app, for an account with
  no bank connection.

A `.bean` file's and QuickBooks' transactions wait in a **review list**. A
person approves some or all; what is approved is written as one batch, which
one undo takes back out. A bank statement's rows wait in **Pending**, beside
the bank feed's, to be categorised the same way.

Decided (maintainer, 2026-12-16):

1. **All three kinds in 0.11.0.**
2. **A review list first** for `.bean` and QuickBooks transactions: nothing
   is in the books until approved.
3. **A transaction the books already have is skipped,** and the rest
   imported: the same file twice adds nothing.
4. **Accounts:** one the file itself opens is opened with the import. A
   transaction on an account nobody opens refuses the file.
5. **From a `.bean`, transactions and opens only.** Balance assertions,
   prices, notes, closes and the rest are left out, and counted.
6. **Bank statement rows:** one with the bank's id already seen (OFX), or
   the same as a row of an earlier upload, is skipped; one that only looks
   like something there (same account, date and amount) goes to Pending
   marked as a possible duplicate.
7. **Statements work on a server with no Plaid set up.**
8. **Both QuickBooks exports.**

## Who it is for
Bookkeepers moving a company in, and those with a bank they don't connect;
through the web UI. Write and admin keys, as for entering.

## Constraints
- Nothing reaches the `.bean` but approved entries, signed and attributed
  as `appendTransaction`'s: who approved, and when.
- The review list, like Pending, is kept beside the books on the server the
  file was sent to. It is not in the books and other servers don't have it.
- A file that fails adds nothing: not to the list, not to the books.
- 016's batches: an approval is a batch, and its undo deletes what it wrote.

## Not now
QuickBooks Desktop (IIF). The QuickBooks API. A `.bean` file's balance
assertions, prices, notes and closes. Rules that categorise uploaded bank
rows (bank rules, 0.13.0). Attachments.

## How we will know it worked
A bookkeeper sends the old app's `.bean`, sees its transactions in the
review list with those the books have left out, approves them, and the
registers and reports have them; one undo takes them back out. The same
with a QuickBooks *Journal* export. A bank's CSV lands in Pending on a
server with no Plaid, a second upload of it adds nothing, and its rows are
categorised into the books.

## Open questions
For the plan: the most entries one approval writes; how a possible
duplicate shows; what a manual bank account is beside a connected one.
