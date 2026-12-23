# Plan: matching a bank row to an entry in the books (from intent.md, 2026-12-18)

Status: approved (2026-12-18).

## How a match is kept
A match is an edit of the entry (014). Its new version has the row's link
(`plaid-<id>` or `bankfile-<id>`) and, on the line it is of, keys of the
node's own:

- `bank-row`: the link. It says which line the row is.
- `bank-date`, and `bank-description` and `bank-payee` where the row had
  them: what the bank said, so the row can be rebuilt from the books.

So the row lives in the books once matched, as a booked row does: the
server that has the inbox keeps nothing more, and a row goes back to
Pending from what the entry says, on a server restored from a backup too.
An unmatch is an edit that takes the link and the line's keys off.

**The bank's lines, one rule** (`ledger::corrections`): for each bank link
of an entry, the line marked with it; a link no line is marked with is the
one the entry was booked from, and its line is the first, as today. Every
use of "the bank's line" reads this: the edit rule, `bankLine`, the void
refusal, what goes back to Pending, and the possible-duplicate mark.

## The API
- `matchBankTransactions(items: [{ transactionId, txid }])`, write key, up
  to 200, each on its own: `{ transactionId ok txid code message }`, `txid`
  the entry's new version. Refused: `NOT_IN_INBOX`, `ACCOUNT_NOT_MAPPED`,
  `ALREADY_BOOKED` (the row's link is on an entry), `NO_SUCH_TRANSACTION`,
  `NOT_CURRENT` (changed since, or deleted), `VOIDED`, `NOT_EDITABLE` (a
  reversal's txid), `NO_MATCHING_LINE` (no line on the row's account of its
  amount and currency that has no row yet). (Units 1b and 2 refused an
  entry that had a row, `ALREADY_HAS_A_BANK_ROW`; unit 3 took that off.)
- `unmatchBankTransactions(items: [{ txid, transactionId }])`, write key,
  on any server: `{ txid ok currentTxid code bankOutcome }`. `NOT_MATCHED`
  where the row is what the entry was booked from, or isn't on it.
- `InboxEntry.suggestedMatches`: up to three entries, each a
  `MatchCandidate` (unit 4 as built; planned as a `Transaction`),
  nearest date first, worked out with the page as `possibleDuplicate` is
  (with `suggested`, for every row asked for),
  only when asked for. Only entries the row can be matched to: never one
  whose line already holds a row, which stays `possibleDuplicate`'s case.
  `bankInbox(suggested: true)` gives the rows that have one, with their
  total.
- `bankMatchCandidates(transactionId, from, to, search, first, offset)`:
  every entry the row could be matched to, any date, nearest first, with a
  total; `search` narrows by payee or narration.
- `Posting.bankLine` is true for each of a bank's lines, booked or matched.
  A matched line says which row it is in its `metadata`, which the API
  already gives: `bank-row`, `bank-date`, `bank-description`, `bank-payee`.
  No `Posting.bankRow`: with its fields `finishImport` would offer 66
  fields and `entryHistory` 64, over the 63 a heavy field's weight covers.
- `entryHistory` gains the kinds `MATCHED` and `UNMATCHED`.
- A delete of an entry with two rows: `bankOutcome` is the one that leaves
  most to do (`WAITING_FOR_BANK_SERVER` before `IN_INBOX`), and
  `bankOutcomes`, `[{ transactionId outcome }]`, lists each row's, on
  `deleteTransactions`, the one call that answers a `bankOutcome` (a
  batch's deletes answer none). One `excludeFromInbox` is for both rows.

## Files that change
- `crates/ledger/src/corrections.rs`: the line keys, `bank_lines`.
- `crates/ledger/src/service/correcting.rs`: `match_bank_rows_staged`, and
  its unmatch; `keeps_the_bank_line` by the one rule (the date is
  kept only where the entry was booked from a row); a line's keys refused
  from a client and from a typed line.
- `crates/ledger/src/read_model.rs`: the unmatches and the matches that
  lost, for the server that has the row.
- `crates/ledger/src/service/importing.rs`: an import leaves the line's
  keys off with the link.
- `crates/gl-node/src/graphql/bank_matching.rs` (new): the calls, the
  candidates. `bank_inbox.rs`, `bank_returns.rs` (a row back from a matched
  line, each link of an entry), `possible_duplicates.rs`, `corrections.rs`
  (`bank_standing` for several rows), `register.rs`, `query.rs`, `types.rs`.
- README, CHANGELOG, `docs/OPERATIONS.md` (*To 0.12.0*), the schema and
  Insomnia (the curl pages don't have the bank inbox).

## Order of work
1. **The rule and a match:** the line keys, the one rule for the bank's
   lines, `matchBankTransactions` for both inboxes, the history's kind. One
   row, one line; the entry then follows the bank's rules. Until unit 3 an
   entry takes one row (unit 1b): what puts a deleted entry's row back, and
   books it again, knows one.
2. **A row back:** `unmatchBankTransactions`; a matched entry deleted,
   excluded, restored; all of it from another server; a match that lost to
   another server's change of the entry.
3. **Transfers:** a second row on an entry, booked and matched in either
   order, a bank feed's with a statement's; delete and restore with two
   rows; `bankOutcomes`. The possible-duplicate mark reads the one rule.
4. **Suggestions:** `suggestedMatches` and `bankMatchCandidates`.
5. **Several servers, the upgrade from 0.11.0, measured:** three servers;
   0.11.0 on books with matches; a page of Pending with suggestions on
   books of 50,000 entries.

## Risks
- **A bank row lost.** A match takes the row out of the inbox and writes an
  edit. If that edit loses to another server's edit of the same version,
  no entry carries the link. The server that has the row finds such a match
  among the changes that lost and puts the row back (unit 2). Tested with
  two servers each changing the entry while apart.
- **The first-line rule is everywhere.** Seven places take the first line
  for the bank's. Each moves to the one rule in unit 1, with a revert check
  each; an entry booked from the bank must answer exactly as before.
- **Mixed versions.** 0.11.0 locks a matched entry's first line and date,
  and puts a deleted one's first line back as its row. OPERATIONS: upgrade
  every server first. The rehearsal starts 0.11.0 on books with matches.
- **Two rows, one entry.** Delete, restore, exclude and the bank's later
  changes each handle every row of an entry, where they took the first.
- **A page's cost.** Suggestions widen the one read of the books by ten
  days either side. Measured in unit 5.

## Alternatives rejected
- **The matched row kept in the inbox's file,** not in the books: a second
  place to keep in step, lost with the file, and unknown to other servers.
- **A match as a record of its own,** beside the entry: every list and
  report would join the two; an edit is what the books already carry.
- **Moving the matched line first,** to keep the first-line rule: a
  transfer has two.

## Proof
Each unit's tests are the UI's calls, on one server and across a restart,
with revert checks for: a match that changes an amount, a row matched
twice, a line given two rows, a matched line edited, a matched entry
voided, an unmatch that leaves the link, a row not put back (unmatch,
delete, a lost match), a booked entry answering differently than in
0.11.0, a client or a typed line setting the keys.

## Unit 2, as built (2026-12-21)
- **An unmatch is an edit that takes the link and the line's keys off,**
  and nothing else says it: no key of its own. The server with the row
  finds it from the books.
- **One rule finds every row that is off its entry.** The read model lists
  the versions a row was matched to. For each that isn't current: if the
  entry's current version has the row, the match lives on; if the entry
  is deleted with the row on it, the delete puts the row back, as before;
  otherwise the row is off the entry (the match was taken off, or lost to
  another server's edit of the version it was made from), and it goes
  back as the bank sent it, unless another entry has it by now. Each
  version is noted in the inbox's file, beside the deletes, once nothing
  is left to do for it; one whose row waits for its account or for room,
  and one whose entry's delete isn't handled yet, is looked at again.
- **A refused unmatch says the entry's version now** (`currentTxid` with
  `NOT_CURRENT`), as a delete does.
- **`unmatchBankTransactions` answers `{ txid ok code message currentTxid
  bankOutcome }`,** `txid` the one sent, as a delete answers.

## Unit 3, as built (2026-12-22)
- **A line holds one row, an entry as many as it has lines on bank
  accounts.** The rule of unit 1 already said so; this unit makes what
  comes after a match know it. A delete puts back every row of the entry,
  each noted by itself, so that one put back doesn't settle another that
  waits for its account or for room; a restore takes each out.
- **`bankOutcomes`** on `deleteTransactions` alone: `changeTransactions`
  and `undoBatch` answer no `bankOutcome`, so they have none to list.
- **One call, both rows.** Two items naming one txid: the second is
  matched to the version the first made.
- **A booked entry continued** (a deleted entry's row booked again from
  the inbox) comes back with the rows it was booked from. A row that was
  matched to it waits by itself.
- **The possible-duplicate mark** reads the one rule: a line a row was
  matched to, wherever it is, is that kind's bank line.

## Unit 4, as built (2026-12-22)
- **A suggestion is a `MatchCandidate`, not a `Transaction`:** `txid date
  payee narration postings line`. A `Transaction` offers 42 fields, and
  `bankInbox` 28 without it: with it, 71, over the 63 a heavy field's
  weight covers. This type has what the UI session said Pending shows (the
  date, the words, the lines with their keys), and brings `bankInbox` to
  50. `line` says which line the row would be, so a client needn't work
  the rule out again. `bankMatchCandidates` answers the same type.
- **One rule for "the row can be matched to this entry":**
  `ledger::corrections::matching_line`, which the match itself reads. So
  what is suggested is what a match takes.
- **Nearest first, then the journal's order:** of two entries as many days
  from the row, the earlier comes first.
- **A row at zero is suggested nothing,** as it looks like nothing
  (`possibleDuplicate`); its search still lists what it could be matched
  to, never a voided entry.
- **`bankMatchCandidates` refuses** a row that doesn't wait on this server
  (`NOT_IN_INBOX`) and a bank feed's row of an account not mapped
  (`ACCOUNT_NOT_MAPPED`), as a match does; `first` is 50 unless said, at
  most 1000.

## Unit 5, as built (2026-12-22)
- **Three servers, on the shipped binary:** a cheque typed on one server
  is what another's Pending suggests; the match, an edit of the matched
  entry, the match taken off, a match that lost to edits made while the
  servers were apart (its row back, and matched again) and a transfer's
  two rows deleted from a third server: every server answers the same.
- **A record's tags and links are sorted when the API writes it,** as the
  file has them. The three servers showed a transfer's two bank links in
  the order matched on the server that matched, and sorted on the others:
  one record, answered two ways, until that server restarted. It was so
  for any entry sent with its links out of order.
- **The rehearsal is from 0.11.0,** with a row matched to a typed entry:
  0.11.0 reads those books with the same balances and takes the matched
  entry for one from the bank; this release finds the match as it left
  it; the rollback to the backup and the upgrade from it are as before.
- **Measured** (`cargo xtask measure-imports --entries 0 --existing 50000
  --pending-rows 5000`, the release build, 10 cores): a page of 200 rows
  with suggestions 0.02 s, of 1,000 rows 0.08 s; `suggested: true` over
  5,000 rows 0.04 s; a row's candidates 0.01 s; one call of 200 rows, 106
  of them matched and 94 refused (rows alike are suggested one entry),
  0.9 s. A page's cost, the plan's risk, is small.
- **Left as they are, and said in the README:** one row on two entries,
  which takes changes on two servers that hadn't synced (a lost match
  that stands again after its row was booked anew; a restore that hadn't
  heard the row moved): the node writes nothing by itself, and a person
  deletes the entry too many or takes the match off. And `bankChange` on
  a transfer with two of a bank feed's rows shows the first that changed:
  a list would take `entryHistory` past the 63 fields.

## Unit 6, as built (2026-12-22)
Asked by the UI session once it had read units 4 and 5: Pending names a
suggestion as QuickBooks does, "Check 1001, 12/03/2026, Landlord", and
the UI keeps an entry's kind and number on the entry, in its `ui-type`
and `ui-ref` keys. A `MatchCandidate` had the lines' keys and not the
entry's.

- **`MatchCandidate.metadata: [Metadata!]!`**, the entry's own keys as
  `Transaction.metadata` gives them: every key but the node's
  `openledger-…`, sorted, `entered-by` and `entered-at` among them. On
  `suggestedMatches` and on `bankMatchCandidates`, which are made by one
  function.
- **Its weight:** `bankInbox` offers 53 fields (50 before) and
  `bankMatchCandidates` 26 (23), of the 63 a field may.
- **Not built:** tags and links, which the UI doesn't need to name a
  suggestion; `transaction(txid:)` has them.

## Decided for unit 2 (maintainer, 2026-12-21)
- **A deleted matched entry's row, booked from Pending, is a new entry.**
  It doesn't continue the deleted one, as a row booked again continues the
  entry that was booked from it: the entry a person typed and the bank's
  row were two things, and stay two.
- **A deleted entry restored while another entry has its bank row comes
  back without the row:** as the person typed it, with no bank link. The
  books then show both, and the person deletes the one that is too many.

## What the UI session said (2026-12-18)
The shape suits. Taken, each in the unit named:

- **A suggestion is the entry itself** (unit 4): `suggestedMatches` gives
  `Transaction`s, so Pending can name the nearest (date, payee, type and
  number) or say "3 matches found", and list the three with *Find other
  match*. Only entries the row can be matched to.
- **A filter** (unit 4): `bankInbox(suggested: true)` with its total, for
  QuickBooks' *Suggested matches* and its count. The UI loads an account's
  whole inbox and pages it in the browser.
- **`bankOutcomes`** (unit 3), one for each row, wherever `bankOutcome` is.
- **`search`** on `bankMatchCandidates` (unit 4): with any date allowed, a
  common amount can have hundreds of entries.
- One row to several entries, which QuickBooks has, is fine to leave.
