# Plan: statement rows across uploads (from intent.md, 2026-12-23)

Status: approved (2026-12-23).

## What a row is known by
A row of a statement is remembered in the statements' file
(`StatementRowRecord`) by `knownBy`: the bank's id for it, or a digest of
what it says. The record gains what the rules below need, each left out of
a file where it is empty, and dropped unread by 0.11.0:

- `date`, `amount`, `currency`: what the row said. Today they are only in
  the row while it waits or is ignored, and gone once it is booked.
- `met`: the row whose id this one has while it says another date or
  amount.

## The rule for a bank's id
When an upload's row has the bank's id, of the account's rows under that
id the first whose date, amount and currency agree is that row: it is
skipped, and is this upload's too. If the account has rows under the id
and none agrees, the row is new, and `met` names the first of them. In
one upload too: two rows of one id that say the same are one row, and two
that don't are two.

A row taken before this release has no date kept. The account's next
upload keeps it, read where the row still waits or is ignored. One booked
before that upload is taken to agree, as 0.11.0 took it: the id alone.

## The rule for a possible duplicate
`possibleDuplicate` is worked out when the inbox is read, as now
(`possible_duplicates::looks_like`), for the rows of the page. For a
statement's row it names, beside what it names today:

- **another row waiting** on the same ledger account, of its date, amount
  and currency, that is a statement's row with no upload in common with
  it. Each of the two names the other.
- **an entry in the books** whose line on that account, of that date and
  amount, is the bank's line of an entry booked from, or matched to, a
  statement's row with no upload in common with it. Today every such
  entry is taken for another payment.
- **the row it met** (`met`), where nothing above was found at all: the row itself while it waits (`transactionId`), or the
  entry booked from it (`txid`), found by its link. Nothing once that row
  was ignored or is gone.

Rows with an upload in common are never marked as alike. A row no
upload has any more (its uploads were taken back out after it was booked)
has none in common with any.

## The API
No field is added. Two descriptions change: `PossibleDuplicate.txid` and
`.transactionId` say what they may now name; `uploadBankStatement` says
when a row with the bank's id is skipped.

## Files that change
- `crates/gl-node/src/bank_inbox.rs`: the record's new keys.
- `crates/gl-node/src/statement_inbox.rs`: the rule for a bank's id.
- `crates/gl-node/src/graphql/possible_duplicates.rs`: a row's uploads and
  `met`; the two new cases.
- `crates/gl-node/src/graphql/bank_inbox.rs`, `match_candidates.rs`: what
  a waiting row carries to the rule; the descriptions.
- Their tests; `crates/gl-node/tests/shipped_binary.rs` (the rehearsal
  from 0.11.0 uploads a statement again over rows 0.11.0 kept);
  `scripts/revert_specs/statement_rows.json` (new, `SR-R…`); README (the
  bank inbox's statements), CHANGELOG (*Changed*, *Added*), OPERATIONS
  (*To 0.12.0*), the schema, Insomnia.

## Order of work
One unit: the record's keys, the id's rule, the two cases of the mark,
the docs, the gate, the revert checks, a review, and the rehearsal from
0.11.0. `measure-imports --statement-rows` is run again, to see that a
page of Pending with its possible duplicates takes what it took.

## Risks
- **More marks.** A company that uploads overlapping statements of two
  kinds sees every overlapping row marked. That is the point; the cost is
  a person deciding each. The UI may offer to ignore them together.
- **A payment that repeats on one day, across two uploads** (two coffees
  at one price): the second upload's rows are marked though they are
  other payments, when the uploads share no row. A mark decides nothing.
- **A bank that corrects a row's date or amount under one id** now gives a
  second row, marked, where 0.11.0 kept one. The UI session asked for
  this.
- **Rows booked before this release** are still known by their id alone.
- **0.11.0 after this release** (a rollback without the backup) drops the
  new keys when it next writes the file: rows taken meanwhile are then
  known as 0.11.0 knows them.

## Alternatives rejected
- **A day either way** for the mark: marks a recurring charge against its
  neighbour (the UI session's answer 1).
- **A row with an id taken for an earlier row without one** that says the
  same, so that a file sent first without ids and then with them skips
  whole: it would need the id written onto the earlier row, and the only
  rows without ids that could meet it are those the UI sends before
  0.12.0 is tagged.
- **A reason beside the mark:** not needed (answer 3).

## Proof
- `statement_inbox` tests: an id with the same date and amount skipped;
  with another date, with another amount, taken and `met` kept; in one
  upload; a third upload meets the row that agrees; a row of 0.11.0's
  file, waiting and booked.
- `possible_duplicates` and `bank_inbox` tests: two uploads alike marked
  both ways; one upload's rows alike not marked; an entry booked from
  another upload's row named; a bank feed's row against a statement's as
  before; the row met named, waiting and booked.
- `shipped_binary`: the rehearsal from 0.11.0.
- A revert check for each rule (`SR-R…`), each biting.

## As built (2026-12-23)
- **The record's keys** as planned: `date`, `amount`, `currency` on every
  new row, with the bank's id or without, and `met`.
- **The rule for a bank's id** is in `statement_inbox::take`. A row taken
  before the date was kept has it kept by the account's next upload,
  read where the row still waits or is ignored; from then on it is held
  against it like any other. One booked before that upload is taken to
  agree with a row of its id, but only where no row of the id says the
  same. The plan read a waiting row's date at each upload and kept
  nothing, which let a row booked later be taken for the wrong one (from
  the first review); and after 0.11.0 has run on the file again, a row
  booked by then has nothing kept beside one that waits and is asked
  again, so the row that says the same is looked for first (from the
  second).
- **The rule for the mark** is in `possible_duplicates::looks_like`. A
  waiting row carries its uploads and the row it met; an entry's line
  carries, for each statement's row it is, that row's uploads, or none
  for a row this server doesn't have, which is marked as before. Two of
  a bank feed's rows alike stay two payments.
- **A matched line is compared by the bank's own date for its row,** not
  by its entry's (from the review; not in the plan): a cheque typed on
  the 9th and matched to a row of the 11th is the payment of the 11th, so
  another upload's row of the 11th is marked with it and one of the 9th
  is not. A row can be matched to an entry of any date, so the entries
  with a matched line, which the read model keeps apart, are gone
  through whatever their dates, beside the entries of the page's days
  (from the second review: a first fix read ten days either side). This
  holds for a bank feed's rows too: one alike an entry matched to a
  statement's row is now compared by that row's date.
- **The row met** is named only where nothing at all is alike (the plan
  had each place filled on its own, which could name a row and an entry
  of two payments): while it waits by its id, and afterwards by the
  entry that has its link, a voided one aside. Those entries are read in one more pass over the
  books for the whole page, whatever their dates.
- **No field was added.** The descriptions of `possibleDuplicate`, its two
  fields, `uploadBankStatement`, `StatementRow.bankId` and
  `StatementUpload.skipped` say what is new.
- **Older tests changed:** 017's upload test sent a row with a known
  `bankId` under another date and amount and expected it skipped; it now
  says the same date and amount in other words. 018's transfer test held
  a row alike by its entry's date for another payment; it now sends that
  row by the bank's date in the matched row's own upload, and two more by
  another upload, one of each date.
- **Nine older revert checks** were anchored on lines this unit changed
  (`imports.json`: IM-R117, R119, R121, R122, R125, R127, R128, R130;
  `match_bank.json`: MB-R47). IM-R125, a transfer's other side, no longer
  bit for a statement's rows, which are of another upload than the other
  account's: it is held by a bank feed's rows now, in a test of the rule
  itself.
- **The rehearsal from 0.11.0:** 0.11.0 takes a row with a bank's id; on
  this release the day listed anew gives that id to another payment, and
  both rows are taken and marked, read from 0.11.0's file. 0.11.0 then
  reads the statements' file this release wrote, and a statement sent
  again afterwards adds nothing.
