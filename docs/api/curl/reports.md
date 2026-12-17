# Books: reports

Read-only: any key the ledger accepts (read role or above).

Set the variables first: [README](README.md).

## Accounts (chart of accounts)

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "{ accounts { name openedOn closedOn currencies metadata { key value } } }",
  "variables": {}
}
JSON
```

## Trial balance

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($at: Date!) { trialBalance(at: $at) { at exact totalDebits { number currency } totalCredits { number currency } rows { account debits { number currency } credits { number currency } exact } } }",
  "variables": {
    "at": "2026-12-31"
  }
}
JSON
```

## Balance sheet

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($at: Date!) { balanceSheet(at: $at) { at exact assets { account balances { number currency } exact } liabilities { account balances { number currency } exact } equity { account balances { number currency } exact } } }",
  "variables": {
    "at": "2026-12-31"
  }
}
JSON
```

## Income statement

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($from: Date!, $to: Date!) { incomeStatement(from: $from, to: $to) { from to exact net { number currency } income { account balances { number currency } } expenses { account balances { number currency } } } }",
  "variables": {
    "from": "2026-01-01",
    "to": "2026-12-31"
  }
}
JSON
```

## Income statement by payee or project

`by` is `{ "payee": true }`, or `{ "key": "ui-dim-project" }` for a metadata
key.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($from: Date!, $to: Date!, $by: ReportGrouping!) { groupedIncomeStatement(from: $from, to: $to, groupBy: $by) { groups { value exact net { number currency } income { account balances { number currency } } expenses { account balances { number currency } } } total { net { number currency } } } }",
  "variables": {
    "from": "2026-01-01",
    "to": "2026-12-31",
    "by": { "payee": true }
  }
}
JSON
```

## Several periods at once

Each column is what the single report answers for its period or date, all
from one read of the books. At most 120 (`TOO_MANY_PERIODS`).

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($periods: [PeriodInput!]!) { incomeStatements(periods: $periods) { from to exact net { number currency } income { account balances { number currency } } expenses { account balances { number currency } } } }",
  "variables": {
    "periods": [
      { "from": "2026-01-01", "to": "2026-03-31" },
      { "from": "2026-04-01", "to": "2026-06-30" },
      { "from": "2026-01-01", "to": "2026-06-30" }
    ]
  }
}
JSON
```

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($dates: [Date!]!) { balanceSheets(dates: $dates) { at exact assets { account balances { number currency } } liabilities { account balances { number currency } } equity { account balances { number currency } } } }",
  "variables": {
    "dates": ["2026-03-31", "2026-06-30"]
  }
}
JSON
```

## Statement of cash flows

Net income, a row per account in operating, investing and financing, each
cash account's change, and the cash at the start and end. At most 120
periods (`TOO_MANY_PERIODS`).

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($periods: [PeriodInput!]!) { cashFlowStatements(periods: $periods) { from to exact netIncome { number currency } operating { account balances { number currency } } operatingTotal { number currency } investing { account balances { number currency } } investingTotal { number currency } financing { account balances { number currency } } financingTotal { number currency } cash { account balances { number currency } } netChange { number currency } cashAtStart { number currency } cashAtEnd { number currency } } }",
  "variables": {
    "periods": [
      { "from": "2026-01-01", "to": "2026-12-31" }
    ]
  }
}
JSON
```

## Journal

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($account: String, $from: Date, $to: Date, $link: String, $limit: Int!, $offset: Int!) { journal(account: $account, from: $from, to: $to, link: $link, limit: $limit, offset: $offset) { txid date flag payee narration tags links enteredBy enteredByName enteredAt metadata { key value } postings { account amount { number currency } metadata { key value } } } }",
  "variables": {
    "account": null,
    "from": null,
    "to": null,
    "link": null,
    "limit": 100,
    "offset": 0
  }
}
JSON
```

## Register (one account's lines, newest first)

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($account: String!, $from: Date, $to: Date, $where: [MetadataMatch!]!, $oldestFirst: Boolean!, $limit: Int!, $offset: Int!) { register(account: $account, from: $from, to: $to, where: $where, oldestFirst: $oldestFirst, limit: $limit, offset: $offset) { id txid date payee narration amount { number currency } balance { number currency } exact otherAccounts otherLines { account amount { number currency } metadata { key value } } entryMetadata { key value } lineMetadata { key value } } }",
  "variables": {
    "account": "Assets:Bank:Checking",
    "from": null,
    "to": null,
    "where": [],
    "oldestFirst": false,
    "limit": 100,
    "offset": 0
  }
}
JSON
```

## Transaction by txid (paste one from the journal)

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($txid: TxId!) { transaction(txid: $txid) { txid date flag payee narration postings { account amount { number currency } } author signature parents enteredByName enteredAt } }",
  "variables": {
    "txid": "0000000000000000000000000000000000000000000000000000000000000000"
  }
}
JSON
```

## Account balance

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($name: String!, $at: Date) { account(name: $name, at: $at) { account exact balances { number currency } } }",
  "variables": {
    "name": "Assets:Bank:Checking",
    "at": null
  }
}
JSON
```

## Verify (DAG integrity)

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "{ verify { ok nodesChecked errors truncated quarantined quarantinedTotal unparsableBlocks balanceAssertions { evaluated passed failed ok failures { account date expected actual currency } } } }",
  "variables": {}
}
JSON
```

## Node health (GraphQL)

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "{ health { status heads peers version } peers { id } }",
  "variables": {}
}
JSON
```

## The company's other servers

Every server the company syncs with, connected or not. `addresses` is empty
unless the key is an admin's or the operator's.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "{ meshPeers { id name webAddress addresses connected lastHeardFrom } }",
  "variables": {}
}
JSON
```

## The books as a Beancount file

A clean file for an accountant, `bean-check` or Fava: the company's title and
operating currencies first, then no envelope metadata, one `open` per
account, no access records. Any key the company accepts. Behind
the installer's HTTPS proxy, set `GRAPHQL_PATH=/ledgers/default/graphql`
for the `default` company: the proxy forwards `/ledgers/*`, not
`/ledger.bean`.

```bash
curl -fsS "$OPENLEDGER_URL${GRAPHQL_PATH%/graphql}/ledger.bean" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -OJ
```
