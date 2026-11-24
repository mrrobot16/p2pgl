# Where the UI's data lives, and how the `.bean` stays Beancount (2026-11-24)

Worked out with the maintainer while settling 011's decisions 3, 9, 11, 13
and 14. The record list is the existing UI's types (`lib/services/*`,
`src/modules/accounting/domain/models.ts` in `newgl-ui`). Names written
below as `ui-…` are the proposal; units 3 and 4 fix them.

## Three places, all on the node or in the browser

```
data/ledgers/acme/
  ledger.json, ledger.bean, ledger.bean.journal   the books (exist)
  bank-inbox.json, secrets.json                   008 and 007 (exist)
  store/store.db                                  new (013): SQLite
  store/files/<hash>                              new (013): receipts, attachments
```

| Place | Holds | Changes | Replicates | Others read it |
|---|---|---|---|---|
| `.bean` | The books and what every node must agree on | Never: new records | Yes, signed | Yes, plain Beancount |
| Store | People, catalogue, drafts, files | Freely | Between the company's nodes (decision 3) | Through gl-node |
| Browser | One person's screen preferences | Freely | No | No |

Rule of thumb: an auditor or another node needs it to read the books → the
`.bean`; a person, a draft or a file → the store; how one person likes the
screen → the browser. Nothing lives outside gl-node and the browser.

## Each record

| Record | In the `.bean` | In the store |
|---|---|---|
| Account | `open` with `ui-id`, `ui-name`, `ui-code`, `ui-category`, `ui-subtype` | — |
| Entry (expense, check, deposit, transfer, journal, sales receipt) | The transaction with `ui-id`, `ui-type`, `ui-ref`, `ui-customer`/`ui-vendor`; payee and memo as plain text | Drafts |
| Invoice / bill | Once posted: the entry (A/R or A/P) with `ui-due`, link `^inv-<id>` / `^bill-<id>`; the payment is a second entry with the same link | Drafts, attachments |
| Recurring template | A ledger record; each entry it makes carries `ui-recurring` and the occurrence date, so a second node cannot post it again | Half-filled form |
| Reconciliation | A `balance` assertion at the statement end, plus a record of the entries cleared; service charge, interest and adjustment are entries | Draft, statement files |
| Cleared mark (`C`) | A ledger record, changed through corrections; `R` comes from the reconciliation | — |
| Bank rule | A ledger record, so every node's feed classifies alike | — |
| Excluded feed row | — (the 008 inbox's `ignoreBankTransactions`) | — |
| Customer, vendor | Their id on entries, their name as payee | Everything else (a vendor's tax id never in the ledger) |
| Product / service | `ui-product` on invoice lines | The catalogue |
| Receipt, attachment | Optionally a `document` naming the file | The file and its fields |
| Estimate, employee, mileage | — | Everything |
| Organization | The company label (`me`); base currency in a ledger record | Industry, size, country |
| AI key | — | The node's secret store; never returned |
| Payment methods, check numbers, columns | — | — (browser) |

Derived, not stored: an invoice or bill is `DRAFT` in the store, `OPEN` once
posted, `PAID` once a payment carries its link; a transaction is `VOIDED` or
`DELETED` by a 012 correction; a reconciliation's discrepancies compare its
cleared set with the corrected books.

## Dimensions

```beancount
2026-01-01 custom "ui-dimension" "project"
  ui-label: "Project"
  ui-level: "line"
2026-02-01 custom "ui-dimension-value" "project" "P-104"
  ui-label: "Kitchen remodel"

2026-11-20 * "Home Depot" "Tile"
  ui-id: "7c2e…"
  ui-dim-location: "Austin"
  Expenses:Materials     812.40 USD
    ui-dim-project: "P-104"
  Assets:Bank:Checking  -812.40 USD
```

`ui-dim-` keeps dimensions apart from system keys. Level `entry` or `line`.
A dimension whose values are personal is marked `ui-store: "private"`: its
values live in the store and entries carry only an id. Tags stay for free
labels.

## Keeping the `.bean` Beancount

- Metadata, links, tags, `balance` and `custom` records are standard;
  Beancount and Fava ignore `custom` types they do not know. gl-node's own
  envelope metadata (`openledger-…`) is already in every file.
- **A correction is a reversal plus a replacement**, so plain sums are the
  corrected books. Never a record that only marks an entry deleted.
- **Changing a dimension's value is also a reversal plus a replacement**: a
  record saying only "now project B" would leave Fava's project reports on
  the old value.
- A `document` must name a file that exists: the download carries
  `documents/` beside the `.bean`, with relative paths.
- Two downloads: the full signed journal (audit, backup, can be loaded
  back) and a clean file of the books as corrected, without envelope
  metadata, each entry once in its final form.
- gl-node refuses `custom`, `option`, `include`, `plugin`, `query`,
  `pushtag`/`poptag` and `pushmeta`/`popmeta` (CT-15). Our records need
  `custom` (or `event`, as access records use); the base currency cannot be
  an `option`. Accepting other people's files with `option`, `include` and
  push/pop is a separate, later unit; `plugin` is Python and never will be.

## What can change later

Hard once real books are written: the metadata names and value formats, the
record style (`custom` or `event`), the correction shape, link names. Each
is decided by the unit that first writes it, and a `ui-schema` record says
which version a ledger uses. Everything else — the store's engine and sync,
the downloads, the API (additions, and while our UI is its only client,
renames), the UI — can change at any time.
