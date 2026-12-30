# Plan: what 0.11.0 left open (from intent.md, 2026-12-30)

Status: approved (2026-12-30).

## Files that change
- `crates/ledger/src/service/correcting.rs` (`BatchedChange::Add`,
  `judge_new`), `crates/ledger/src/read_model.rs` (`entries_alike`'s
  description), their tests.
- `crates/gl-node/src/graphql/imports.rs` (`approve_import`, `states`),
  the `StagedState` descriptions, the import tests;
  `docs/api/schema.graphql` (regenerated, descriptions only).
- Unit 2: wherever the match divergence's cause is; `shipped_binary.rs`.
- Unit 3: `xtask/src/revert_check.rs`; the bank tests' mock of Plaid and
  `ledger join`'s port, where a cause is found.
- README (*Importing transactions*), CHANGELOG, revert specs (`imports.json`,
  `match_bank.json`, `tooling.json`); bookkeeping: 024's hash (e008111)
  in its log and the index.

## Order of work (three units)
1. **The import's two rules and its two tests.**
   - `BatchedChange::Add` gains `deleted_counts: bool`, true only from
     `approveImport`. With it, `judge_new` passes over the books'
     entries alike one for one whether in the books or deleted, and a
     deleted one answers as `Have` with the txid `deletedEntries` shows
     for it. Without it, as now.
   - `states`: an entry whose `have` was deleted is `SKIPPED` with that
     txid, not `WAITING`. An entry whose `written` was deleted is
     `WAITING`, as now.
   - `approveImport`: a waiting entry whose `written` was deleted is
     approved by `BatchedChange::Restore(written)`, not by an `Add`. The
     undo of that undo then meets the entry changed since and lists it.
   - The two tests: a node stopped between an approval's commit and its
     note, done by putting back the import's file as it was before the
     approval, then restarting; and a put-back at the inbox's limits, by
     the rule the code has (read first, then tested).
   - *As built (2026-12-30):*
     - No flag on `Add`: an import's batch is told by its own way in,
       `import_staged`, which takes the import's new entries and restores
       (`ImportedEntry`) and `claimed`, the entries its places stand for
       already: those it wrote, and those the books had for one (the
       review: without the second, a file with two alike into books with
       one wrote neither, the books' one counted for both places across
       two approvals). Staging and approving both judge that way.
     - The same file sent again is the same import, so `states` tells an
       undo from a person: the entry it wrote, deleted by an undo of one
       of the import's batches, waits; deleted otherwise, it is `SKIPPED`
       by the version deleted (the maintainer, 2026-12-30).
     - The import's own entries never count as had for its others: with
       the restore beside an add of an entry alike, the add would
       otherwise be passed over for the entry restored. That also mends
       what nobody had noted: two payments alike of one file, approved
       one at a time, wrote one.
     - Under the write lock the approval keeps only the chosen entries
       that still wait (`still_waiting`): its own entries no longer count
       as had, so one restored meanwhile would otherwise be written again.
     - Only the undo of the approval itself makes an entry wait again: one
       brought back after it and deleted by an undo of that is `SKIPPED`.
       Following the chain of undos was left out; the README says so.
     - A passed-over entry is kept by its first version, as before; the
       import shows a deleted one by the version deleted, as `states`
       reads it (the review: a second lookup in `judge_new` changed
       nothing).
     - An undo lists an entry changed since as a refusal `NOT_CURRENT`
       with no place, and changes nothing: that is the "lists it".
     - The node was not restarted for the lost note: the import is read
       from its file at each call, so putting the file back is the same.
     - The statements' put-back moved out of its closure
       (`put_back_rows`) to be tested as the bank feed's is.
2. **The match test's divergence.** Read how `journalPage(fromBank:
   true)` decides an entry is the bank's, and what it depends on that
   could arrive in another order on C (the match record, the entry, the
   row). Bring it back in a test of the ledger crate where records can
   be sent in any order. If it's the servers, fix where it's decided,
   with a revert check; if it's the test, make it wait for what it reads.
   - *As built (2026-12-30):*
     - It's the test. `fromBank` is the entry's links and the record's
       `counted` flag; the ledger test (the match test's records on two
       servers, read in 1,000 orders of arrival) counts the same records
       and the same current version in every order.
     - A query's fields are read at the same time (async-graphql runs a
       query's fields together), each taking the books' read lock on its
       own: the failure's answer had C's `entryHistory` after the match
       made again and its `journalPage` from just before it, when the
       current version had no bank link.
     - `alike_on` now waits for an answer read twice alike (`settled`), so
       no record came in between its fields, and so do the five
       comparisons across servers written out by hand (the review). 024
       mended the same kind of read in one test by what it waited for.
     - The ledger test checks after each record too that the history's
       current version is counted (the review: the other explanation, a
       server between records showing one not counted, is ruled out).
     - No test fails before and passes after: the race can't be made to
       happen on demand. The ledger test stands for "the servers agree";
       its revert checks are on what lets records come in any order.
3. **The revert tool and the two other failures.**
   - `synchronize_tree` copies by content (`rsync -rlp --checksum`, no
     `-t`): a file whose content is the repo's keeps its time, and a
     changed one gets the time it is written. A test: a file put back
     after a build keeps a time newer than the build.
   - The bank mock's loopback connection and `ledger join`'s port: a
     bounded look each (the code, the logs kept, one stress run). A
     cause found is fixed; otherwise the test says what it waited for,
     and the log says what was tried.
   - *As built (2026-12-30):*
     - The revert tool as planned, with X-R12 (the repo's times copied)
       and X-R13 (files compared by time, which writes every file each
       run).
     - `ledger join`'s port: a likely cause. The tests picked a ledger's
       port by binding port 0, in the range the system gives such
       sockets, and gave it back; another server started meanwhile could
       be given it. They pick below that range now, one after another,
       each free on every address as the node checks it (SB-R4, SB-R5).
     - The bank mock: no cause found beyond 017's (the outbound firewall
       holding a fresh binary's first connections). Its first connection
       now says how long it was held, past a second.

## Risks
- **Unit 1, riskiest: the restore in an approval.** A batch refuses to
  change an entry alike to one it adds (`alike`). The restored entry is
  alike to the import's own entry, which the approval no longer adds, so
  nothing should collide, but an import with two entries alike, one
  written and deleted and one never approved, makes one `Restore` and
  one `Add`. Tested on that case. A restore is refused where a new entry
  would be too (a closed period, an account closed since), as one of the
  approval's refusals.
- **A skipped entry deleted later stays `SKIPPED`** where it waited
  before. That is the rule chosen, and the README says so.
- **Between servers:** no record changes; what an approval writes is a
  restore record or new entries, as 016 and 017 write them, so a 0.11.0
  server reads both.
- **Unit 2 may find a bug in the read model.** If it does, its fix needs
  a test across a restart and across two servers.

## Alternatives rejected
- **The deleted entry waiting with a mark** (decided against): approving
  everything would still write it back.
- **Refusing the undo of the undo** (decided against): the copies would
  still be written; the person would meet the refusal later.
- **The rule for every add, a person's included:** someone typing an
  entry alike to one they deleted would see it silently passed over.
- **The revert tool rebuilding from clean each check:** some minutes a
  check, where a copy by content costs a checksum of the tree.

## Proof
- Unit 1's tests: `a_file_imported_again_passes_over_what_was_deleted`,
  `approving_again_after_an_undo_restores_and_its_undo_leaves_it`,
  `an_import_with_one_written_and_one_new_alike_restores_one_and_adds_one`,
  `a_person_adding_an_entry_alike_to_a_deleted_one_still_writes_it`,
  `an_approval_whose_note_was_lost_writes_nothing_twice`,
  `a_row_put_back_at_the_inboxs_limits`.
- Unit 2: a test that fails on the cause before the fix.
- Unit 3: `a_file_put_back_keeps_a_time_newer_than_the_build`.
- Revert checks: the deleted counted as had (removed); the flag ignored
  (every add); `states` back to `WAITING`; the approval's `Add` in place
  of the `Restore`; unit 2's fix; `-t` back in the copy.
- Docs: README *Importing transactions* (what is passed over, approving again);
  CHANGELOG *Fixed*; the `StagedState` descriptions.
