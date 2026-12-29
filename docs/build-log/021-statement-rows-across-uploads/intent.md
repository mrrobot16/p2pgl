# Intent: statement rows across uploads

Status: approved (2026-12-23).

## Problem
Two rules of 0.11.0's bank statement uploads don't hold for a real bank's
files (the UI session read one bank's exports of a checking account, by
counts; its `docs/api-gaps.md`, item 35):

- **A payment is lost without a word.** A row that has the bank's id is
  taken to be the row the account already has under that id, whatever its
  date and amount. This bank's id is the day and the row's place in that
  day. A later download that lists a day with one payment more gives an
  earlier payment's id to another payment, which is then skipped.
- **Every payment waits twice.** The same days uploaded as a CSV and then
  as a QFX are two sets of rows: the bank writes each payment's text
  differently in each file, and only the QFX has ids. Nothing marks the
  second set as likely duplicates: a row is only compared with rows of
  the other kind (a bank feed's for a statement's).

## Proposed outcome
- **A bank's id names a row only when the date and the amount agree.** A
  row whose id the account has, under another date or another amount, is
  taken as a new row, and marked as a possible duplicate of the row it
  met.
- **A statement's row like another upload's row is marked.** A row waiting
  is a possible duplicate when another upload of the same account has a
  row of its date, amount and currency, waiting or booked. Rows of one
  upload stay apart, as now: alike, they are as many payments.

Nothing is decided for the person: a marked row waits like any other.

Decided (maintainer, 2026-12-23): both are in 0.12.0, as one unit.

The UI session's answers (2026-12-23):

1. The same date, amount and currency, and nothing a day apart: in the
   samples every row of the CSV meets one of its day and amount in the
   QFX, and a day either way would mark a recurring charge against its
   neighbour.
2. An id that agrees while the amount doesn't is a new row too, as when
   the date doesn't.
3. No reason is given with the mark: naming the row is enough. The field
   that names a row (`possibleDuplicate.transactionId`) may then name a
   row of the same kind, from another upload, and its description says so.

## Who it is for
Bookkeepers who upload statements, through the web UI's Pending list, and
the UI, which shows the mark and what it names.

## Constraints
- A statement sent again still adds nothing, in however many calls.
- Rows alike in one upload are still as many payments.
- The API's shape stays: `possibleDuplicate { txid transactionId }`,
  `uploadBankStatement { added skipped }`. Only what they say widens.
- A file of statement rows written by 0.11.0 is read as it is, and 0.11.0
  reads one this release wrote.
- Statement rows stay on the server they were sent to: nothing here
  travels between servers.
- Every root field of the API still offers fewer than 64 fields.

## Not now
A cheque's number on a statement's row, and the statement's ending
balance read from its file (asked by the UI session for later). A row with
an id taken for an earlier row without one that says the same: the pair
is marked, and a person decides.

## How we will know it worked
A QFX of a day with two payments is uploaded; then one of the same day
with a third payment listed first, so that each id names the payment
after: three rows wait, and the ones whose ids met another payment are
marked, naming it. A CSV and a QFX of the same days are uploaded: every
row of each is marked, naming its like in the other; the same CSV sent
again adds nothing and marks nothing more. A file of rows 0.11.0 wrote is
read, and its rows are skipped and marked by the same rules.

## Open questions
None: the UI session's three answers are above, and how a row taken
before this release is compared is in `plan.md`.
