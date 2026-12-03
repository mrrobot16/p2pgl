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
  "query": "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid date narration alreadyExisted enteredByName metadata { key value } postings { account amount { number currency } metadata { key value } } } }",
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
