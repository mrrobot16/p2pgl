# Health

GET /health answers anyone; the detail (version, heads, peers, and the start times `startAt` and `finishedAt`) needs a key on a public node, except the version where the node sets `http.healthShowsVersion`.

Set the variables first: [README](README.md).

## Health (no key)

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
