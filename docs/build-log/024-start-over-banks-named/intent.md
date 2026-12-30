# Intent: start-over's banks named in the refusal

Status: approved (2026-12-30).

## Problem
`startLedgerOver` refuses an option that removes this server's bank
connections, without `removeBanks: true`, with `BANKS_CONNECTED`, and
names the banks only in its message (*… has bank connections on this
server: A, B. This option removes them …*). The same code comes when
Plaid is off for the company on this server, where sending again with
`removeBanks: true` can't help. The UI (its `docs/api-gaps.md` item 36,
`docs/parity/start-over.md`) reads the names, and which case it is, from
those words, which may change; so does `gl-node ledger start-over`, which
adds its `--remove-banks` hint when the message holds `removeBanks: true`.
And `LedgerArchive.kind` is documented as `clean-slate` or `restore`,
while a start-over's archive is named by its option.

## Proposed outcome
- **The code stays `BANKS_CONNECTED`**, as 0.11.0 shipped it, and the
  message keeps its words, so a 0.11.0 UI or command line reads it as
  before.
- **`extensions.banks`:** a refusal on a server where the company's
  bank connections can be read lists them (for start-over's, the banks
  `removeBanks: true` would remove), a list of strings, each the
  bank's name, or its item id when it has none, as `removedBanks` names
  them.
- **`extensions.plaidOff: true`:** a refusal that comes where Plaid isn't
  running for the company on this server, so the names can't be read and
  sending again can't help.
- **`LedgerArchive.kind`'s description** lists the five values:
  `clean-slate`, `keep-accounts`, `fetch-again`, `drop-bank-accounts`
  (a start-over, by its option) and `restore` (the books a restore
  replaced).
- **`gl-node ledger start-over`** gives its `--remove-banks` hint from
  the extension, not the message's words: when `banks` is there and
  `plaidOff` isn't.

## Who it is for
The UI's start-over dialog, which asks again (*Remove them and start
over*) naming the banks, or shows the message as it is when Plaid is
off; and an operator on the command line.

## Constraints
- Nothing else about the refusal changes: nothing written, the same code
  and message, the same order of checks.
- A bank connected while a start-over runs still stops it as now.
- No new GraphQL type or field: an error's extensions are not in the
  schema, so the mutation's description and the README document them.
- The schema files are regenerated (the description), and the UI's
  generated client sees no change of shape.

## How we will know it worked
- `startLedgerOver` with `CLEAN_SLATE` on a company with two banks, no
  `removeBanks`: `BANKS_CONNECTED`, `extensions.banks` the two names,
  no `plaidOff`, nothing changed.
- The same with Plaid off for the company: `BANKS_CONNECTED`,
  `extensions.plaidOff: true`, no `banks`.
- The command line's hint follows the extension, and a message reworded
  in a test still gets it.
- A revert check bites for each: the names left out, `plaidOff` left
  out, and the command line back on the message's words.

## Decided (2026-12-30)
- Every `BANKS_CONNECTED` refusal carries the extension, not only
  start-over's: `removeLedger`'s (*disconnect them first*), `restoreLedgerArchive`'s
  with Plaid off, and a start-over stopped by a bank connected while it
  ran. One rule for a reader.
- `banks` is a list of strings, as `removedBanks` is: the bank's name, or
  its item id when it has none.
