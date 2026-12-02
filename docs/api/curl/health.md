# Health

GET /health answers anyone with its status and version (`http.healthShowsVersion: false` leaves the version out); the detail (heads, peers, and the start times `startAt` and `finishedAt`) needs a key, on every node.

Set the variables first: [README](README.md).

## Health (no key: status and version)

```bash
curl -s "$OPENLEDGER_URL/health" | jq .
```

## Health (with key: version, heads, peers, startAt, finishedAt)

```bash
curl -s "$OPENLEDGER_URL/health" \
  -H "X-Api-Key: $OPENLEDGER_KEY" | jq .
```

## A company's health (needs a key it accepts)

```bash
curl -s "$OPENLEDGER_URL/ledgers/$LEDGER/health" \
  -H "X-Api-Key: $OPENLEDGER_KEY" | jq .
```
