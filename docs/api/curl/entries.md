# Books: entries

Writes: a key with the write role (or the operator key).

Set the variables first: [README](README.md).

## Open an account

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $date: Date!, $currencies: String, $metadata: [MetadataInput!]) { openAccount(name: $name, date: $date, currencies: $currencies, metadata: $metadata) }",
  "variables": {
    "name": "Assets:Bank:Checking",
    "date": "2026-01-01",
    "currencies": "USD",
    "metadata": [
      { "key": "ui-id", "value": "7c2e5d1a-0b3f-4c1e-9a77-2f6d0c4b8e10" },
      { "key": "ui-name", "value": "Checking" },
      { "key": "ui-category", "value": "BANK" }
    ]
  }
}
JSON
```

`metadata` is optional: `ui-` keys of at most 100 characters, each once,
values of at most 1,000 characters, none empty (README *Account metadata*).

## Change an account's metadata

Only the keys given change; an empty value clears a key.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $metadata: [MetadataInput!]!) { updateAccount(name: $name, metadata: $metadata) }",
  "variables": {
    "name": "Assets:Bank:Checking",
    "metadata": [
      { "key": "ui-name", "value": "Main" },
      { "key": "ui-category", "value": "" }
    ]
  }
}
JSON
```

## Open an account (any currency)

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $date: Date!) { openAccount(name: $name, date: $date) }",
  "variables": {
    "name": "Income:Sales",
    "date": "2026-01-01"
  }
}
JSON
```

## Append a transaction

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid date narration alreadyExisted enteredByName enteredAt metadata { key value } postings { account amount { number currency } metadata { key value } } } }",
  "variables": {
    "input": {
      "date": "2026-01-15",
      "flag": "*",
      "payee": "Acme Client",
      "narration": "Invoice 1001",
      "tags": [],
      "links": ["inv-1001"],
      "metadata": [
        { "key": "ui-id", "value": "9b1d4e2a-6c3f-4d8e-a1b7-0f5e2c9d3a61" },
        { "key": "ui-type", "value": "INVOICE" }
      ],
      "postings": [
        {
          "account": "Assets:Bank:Checking",
          "amount": {
            "number": "1500.00",
            "currency": "USD"
          },
          "metadata": [{ "key": "ui-product", "value": "P-104" }]
        },
        {
          "account": "Income:Sales",
          "amount": {
            "number": "-1500.00",
            "currency": "USD"
          }
        }
      ]
    }
  }
}
JSON
```

## Append a transaction (one amount elided)

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid postings { account amount { number currency } } } }",
  "variables": {
    "input": {
      "date": "2026-01-16",
      "flag": "*",
      "narration": "Elided posting balances it",
      "postings": [
        {
          "account": "Assets:Bank:Checking",
          "amount": {
            "number": "250.00",
            "currency": "USD"
          }
        },
        {
          "account": "Income:Sales"
        }
      ]
    }
  }
}
JSON
```

## Edit a transaction

`txid` is the entry's current version, and `input` the whole entry as it
should be. If it was changed since, the answer is `NOT_CURRENT`, with the
current one in `currentTxid`.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($txid: TxId!, $input: TransactionInput!) { editTransaction(txid: $txid, input: $input) { txid date narration alreadyExisted enteredByName enteredAt metadata { key value } postings { account amount { number currency } bankLine metadata { key value } } } }",
  "variables": {
    "txid": "YOUR_TXID_HERE",
    "input": {
      "date": "2026-01-15",
      "flag": "*",
      "payee": "Acme Client",
      "narration": "Invoice 1001, corrected",
      "links": ["inv-1001"],
      "metadata": [
        { "key": "ui-id", "value": "9b1d4e2a-6c3f-4d8e-a1b7-0f5e2c9d3a61" },
        { "key": "ui-type", "value": "INVOICE" }
      ],
      "postings": [
        {
          "account": "Assets:Bank:Checking",
          "amount": { "number": "1450.00", "currency": "USD" },
          "metadata": [{ "key": "ui-product", "value": "P-104" }]
        },
        {
          "account": "Income:Sales",
          "amount": { "number": "-1450.00", "currency": "USD" }
        }
      ]
    }
  }
}
JSON
```

## Delete transactions

At most 100, each deleted or refused on its own. An entry from the bank feed
goes back to the bank inbox, or among the ignored with `excludeFromInbox`;
`bankOutcome` says which, and `REMOVED_BY_BANK` when the bank withdrew it.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items) { txid ok code message currentTxid bankOutcome } }",
  "variables": {
    "items": [{ "txid": "YOUR_TXID_HERE", "excludeFromInbox": false }]
  }
}
JSON
```

## What the bank did to an entry

An entry from the bank feed that the bank changed or withdrew after it was
booked, on the server with the company's banks; null otherwise.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($txid: TxId!) { transaction(txid: $txid) { txid date links bankChange { kind date amount { number currency } heardAt } } }",
  "variables": { "txid": "YOUR_TXID_HERE" }
}
JSON
```

Every entry the bank changed or withdrew, and how many, for the bank
transactions screen:

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "{ journalPage(bankChanged: true, newestFirst: true) { total entries { txid date payee bankChange { kind date amount { number currency } } } } bankInbox { bankChanged } }"
}
JSON
```

Every entry from the bank, newest first, with what waits for one ledger
account and whether this server holds the company's bank connections (the
banking screen in one call; a write key, for `bankInbox`):

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "{ me { bankFeed } journalPage(fromBank: true, newestFirst: true, limit: 100) { total entries { txid date payee narration links } } bankInbox(ledgerAccount: \"Assets:Bank:Checking\") { total transactions { transactionId itemId accountId date amount { number currency } description } waitingByAccount { itemId accountId ledgerAccount waiting } } }"
}
JSON
```

## What became of an entry

By the txid of any of its versions.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($txid: TxId!) { entryHistory(txid: $txid) { entryId currentTxid versionCount versions { txid current date narration postings { account amount { number currency } } } changes { kind from to byName at applied } } }",
  "variables": { "txid": "YOUR_TXID_HERE" }
}
JSON
```

## Deleted entries

The latest deleted first.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($limit: Int!, $offset: Int!) { deletedEntries(limit: $limit, offset: $offset) { total entries { transaction { txid entryId date payee narration } change { byName at } } } }",
  "variables": { "limit": 50, "offset": 0 }
}
JSON
```

## Several changes as one batch

All or none, at most 100: with any change refused, nothing is written and
`refused` lists each with its place.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($changes: [TransactionChange!]!) { changeTransactions(changes: $changes) { alreadyExisted batch { id byName at changeCount changes { entryId kind from to } } refused { place txid code message currentTxid assertionAccount assertionDate notOpen { account openedOn } } } }",
  "variables": { "changes": [
    { "void": "YOUR_TXID_HERE" },
    { "delete": { "txid": "ANOTHER_TXID_HERE", "excludeFromInbox": false } }
  ] }
}
JSON
```

## Undo a batch

Each entry still as the batch left it goes back; one changed since is in
`refused` with its version now. The undo is a batch, which can be undone.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($batch: String!) { undoBatch(batchId: $batch) { alreadyExisted batch { id undoes changeCount changes { entryId kind } } refused { txid code message currentTxid } } }",
  "variables": { "batch": "YOUR_BATCH_ID_HERE" }
}
JSON
```

## Batches of changes

The latest first.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($limit: Int!, $offset: Int!) { transactionBatches(limit: $limit, offset: $offset) { total batches { id byName at changeCount undoable undoes undoneBy } } }",
  "variables": { "limit": 50, "offset": 0 }
}
JSON
```

## Several entries by txid

At most 100, in the order asked; null for one not held.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($txids: [TxId!]!) { transactions(txids: $txids) { txid entryId current voided date payee narration postings { account amount { number currency } bankLine totalPrice } } }",
  "variables": { "txids": ["YOUR_TXID_HERE"] }
}
JSON
```

## Import a Beancount file

Begin, send the file's text in parts (2 MiB a request), finish. Nothing is
in the books until `approveImport`. Send the clean download
(`/ledgers/<name>/ledger.bean`), not a node's own file, which is refused.

```bash
ID=$(curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d '{"query":"mutation { beginImport(name: \"old.bean\", source: \"bean\") }"}' \
  | jq -r .data.beginImport)

jq -n --arg id "$ID" --rawfile text old.bean \
  '{query: "mutation($id: String!, $text: String!) { addToImport(id: $id, part: 0, text: $text) }",
    variables: {id: $id, text: $text}}' \
  | curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
      -H "Content-Type: application/json" -H "X-Api-Key: $OPENLEDGER_KEY" -d @- | jq .

curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<JSON | jq .
{
  "query": "mutation(\$id: String!) { finishImport(id: \$id) { alreadyExisted refusedTotal refused { place line code message } notOpenTotal notOpen { account openedOn firstDate } import { id waiting approved skipped accounts leftOut { kind count } } } }",
  "variables": { "id": "$ID" }
}
JSON
```

## Upload a bank statement

The rows the app read from a bank's CSV or OFX, for a ledger account: they
wait in the bank inbox, and nothing is written to the books. At most 5,000
a call; go on with `uploadId`.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($account: String!, $rows: [StatementRow!]!, $upload: String) { uploadBankStatement(ledgerAccount: $account, name: \"march.csv\", rows: $rows, uploadId: $upload) { id sent added skipped waiting } }",
  "variables": { "account": "Assets:Bank:Checking", "upload": null, "rows": [
    { "date": "2026-03-01", "amount": "-900.00", "currency": "USD", "description": "RENT", "bankId": "F1" },
    { "date": "2026-03-03", "amount": "-4.50", "currency": "USD", "description": "COFFEE" } ] }
}
JSON
```

The uploads, and taking one back out:

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "{ statementUploads { id ledgerAccount name byName at sent added skipped waiting } bankInbox(ledgerAccount: \"Assets:Bank:Checking\") { total transactions { transactionId source uploadId date amount { number currency } description } } }"
}
JSON

curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d '{"query":"mutation { removeStatementUpload(id: \"YOUR_UPLOAD_ID_HERE\") }"}' | jq .
```

## Import entries the app read (QuickBooks Online's exports)

`source` is `quickbooks-journal` or `quickbooks-transactions`; a part is
`entries`, at most 5,000, each as `appendTransaction` takes one. Finish,
list and approve as for a Beancount file.

```bash
ID=$(curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d '{"query":"mutation { beginImport(name: \"journal.csv\", source: \"quickbooks-journal\") }"}' \
  | jq -r .data.beginImport)

curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<JSON | jq .
{
  "query": "mutation(\$id: String!, \$entries: [TransactionInput!]) { addToImport(id: \$id, part: 0, entries: \$entries) }",
  "variables": { "id": "$ID", "entries": [
    { "date": "2026-02-01", "payee": "Corner Shop", "narration": "Lunch", "postings": [
      { "account": "Expenses:Food", "amount": { "number": "12.50", "currency": "USD" } },
      { "account": "Assets:Bank:Checking" } ] } ] }
}
JSON
```

## Approve an import's entries

With no `entries`, the first 2,000 still waiting, by date; call again until
`waiting` is 0. Each call is a batch, undone with `undoBatch`.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($id: String!, $entries: [Int!]) { approveImport(id: $id, entries: $entries) { batchId entered refused { place code message } import { waiting approved skipped batches } } }",
  "variables": { "id": "YOUR_IMPORT_ID_HERE" }
}
JSON
```

## The review list

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($id: String!) { stagedImports { id name byName at waiting approved skipped batches } stagedImport(id: $id) { entries(state: WAITING, limit: 100, offset: 0) { total entries { place line state txid entry { date payee narration postings { account amount { number currency } } } } } } }",
  "variables": { "id": "YOUR_IMPORT_ID_HERE" }
}
JSON
```

## Void entries

Each stays in the lists at zero (`voided`), or is refused on its own
(`VOIDED`: it is already; `NOT_VOIDABLE`: it is from the bank feed). At most
100.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { txid ok code message currentTxid alreadyExisted } }",
  "variables": { "txids": ["YOUR_TXID_HERE"] }
}
JSON
```

## Restore deleted or voided entries

A deleted entry comes back as it was when it was deleted, a voided one as it
was before the void, or each is refused on its own (`NOT_RESTORABLE`: it is
in the books and not voided, as `currentTxid`). At most 100.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($txids: [TxId!]!) { restoreTransactions(txids: $txids) { txid ok code message currentTxid alreadyExisted } }",
  "variables": { "txids": ["YOUR_TXID_HERE"] }
}
JSON
```

## Open many accounts in one call

A chart of accounts, all or none, at most 500: each account as `openAccount`
takes one, with entries written only if this call opens it. One the books
already have is in `skipped`.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened entries skipped { place name closed } refused { place name entry code message } } }",
  "variables": { "accounts": [
    { "name": "Assets:Bank:Checking", "date": "2026-01-01",
      "metadata": [{ "key": "ui-type", "value": "bank" }],
      "entries": [{ "date": "2026-01-01", "narration": "Opening balance", "postings": [
        { "account": "Assets:Bank:Checking", "amount": { "number": "1500.00", "currency": "USD" } },
        { "account": "Equity:Opening-Balances" } ] }] },
    { "name": "Equity:Opening-Balances", "date": "2026-01-01" }
  ] }
}
JSON
```

## Open an account earlier

For history older than the account, such as a bank feed's: the account then
takes entries from `date` on. It is refused when the date is not earlier
(`OPEN_NOT_EARLIER`).

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $date: Date!) { openAccountEarlier(name: $name, date: $date) }",
  "variables": {
    "name": "Income:Sales",
    "date": "2025-01-01"
  }
}
JSON
```

## Close an account

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $date: Date!) { closeAccount(name: $name, date: $date) }",
  "variables": {
    "name": "Assets:Bank:Checking",
    "date": "2026-12-31"
  }
}
JSON
```
