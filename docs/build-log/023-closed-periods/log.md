# Log: closed periods

## 2026-12-29 — Unit 1: the closing date and the rule

- **What changed:** an admin closes the books through a date, and every
  write of this server dated on or before it is refused, for every key,
  with `PERIOD_CLOSED` and the date (`plan.md`, *Unit 1, as built*).
  Files: `crates/ledger/src/closing_record.rs` (new: the record, the
  fold, the history); `read_model.rs` (the fold as records are indexed);
  `service/error.rs` (`PeriodClosed`); `service/authoring.rs`
  (`refuse_if_closed`, `record_closing_date_staged`, the checks on a new
  version, an open, an earlier open and a close), `correcting.rs` (the
  old version, a matched row), `opening.rs` (`openAccounts`);
  `crates/gl-node/src/graphql/closing.rs` (new: `setClosingDate`,
  `closingDate`, `closingDateHistory`), `mutation.rs`, `query.rs`,
  `mod.rs`, `access_control.rs` (an admin's call), `batches.rs`,
  `corrections.rs`, `bank_inbox.rs`, `bank_matching.rs`, `chart.rs`,
  `imports.rs` (the approval's check), `plaid.rs` (a sync's refusals),
  `anti_entropy_alpn.rs` and `crates/p2p/tests/convergence.rs` (the new
  error in their matches); tests: `closed_period_tests.rs` (new),
  `service/tests/closing_record.rs` (new), `plaid.rs`, `ledger_admin.rs`
  (start-over and restore); `scripts/revert_specs/closed_periods.json`
  (new), and three older checks anchored again (`corrections.json`
  CO-R152, `void_restore_batches.json` VR-R16, `web_ui_api.json`
  WU-R185); README (*Closing the books*), CHANGELOG, OPERATIONS (*To
  0.12.0*, *A closing date no admin can move*), the tracker's residuals
  (`OUTSTANDING_TASKS_09_27.md`), the schema, Insomnia. With it, the approved intent and plan,
  and 022's log and the index given unit 3's hash (6542cdd).
- **Gate:** passed, 2,120 tests, on the code as fixed after the review.
- **Revert checks:**
  - 25 of 25 bite (`closed_periods.json`: CP-R1 to CP-R25), each by a failing test.
  - CO-R152, VR-R16 and WU-R185 lost their anchors to this unit's lines. Anchored again, they bite. Every anchor occurs once (`--check-all`, 1,477 checks).
  - A first CP-R25 (the `closingDate` of an `openAccounts` input refusal) reported biting and didn't. Run again it failed nothing, and by hand too: that field can never be `PERIOD_CLOSED`. It was dropped, and the field reads null with a comment.
  - The false bite is the tool's (`xtask/src/revert_check.rs`). `rsync -a` puts the repo's old mtime back on a file the previous run's last check had reverted and restored, so cargo kept that crate's reverted build.
    - That check was CP-R24, in `ledger`'s `opening.rs`.
    - The first check of a run that rebuilds only another crate can then fail for the wrong reason.
    - Every other result here comes from a first check that edits the crate it tests (CP-R1), or from later in a run, where restores rewrite files with a fresh mtime.
- **Weight:** `closingDateHistory` was charged by the field (`no_heavy_field_takes_its_selection_for_free`); it is heavy now.
- **Review:** an independent read of the diff found every own write held and nothing a peer, boot, file or quarantine sends held. Taken from it:
  - **Important, accepted:** a move with `closing-order` at the clock's ceiling can't be followed, and the books stay closed through its date. Decided with the maintainer: documented, with the way out by hand, and in the tracker (*Unit 1, as built*).
  - The module doc and the plan said no record could shut days to come; one dated ahead can, until an admin's next move. Now said so.
  - CP-R25 couldn't bite (above).
  - `approveImport` refuses the whole import whichever entries a call names; the README says so, and the comment says why.
  - Two records of one key that differ in who or when are kept alike on every server (the new CP-R25).
  - A close's check comes after `ACCOUNT_NOT_OPEN`.
  - Two doc slips: README's "latest move to arrive", and a doubled "and" in `RefusedChange.code`.
  - The README says a sync's noted entry isn't sent again.
  - No second read was made of these.
- **Known and left:**
  - An append retried after the books were closed over it answers `PERIOD_CLOSED`, not `alreadyExisted`; nothing is written either way. The check sits before the retry's lookup, in the path every write shares.
  - `approveImport` counts as waiting an entry a peer entered since the finish, which the approval would pass over.
  - The "tomorrow is taken" test can fail if UTC midnight passes between its two calls.
  - The revert tool's stale build (above): touching each restored file, or `rsync` without `-t`, would fix it; not this unit's.
