# People and keys

Who is calling (any key), the company's label, and the ledger's access list. The label and the access list need an admin key or the operator key; the access list, a ledger that signs (a company).

Set the variables first: [README](README.md).

## Who am I (me)

The company's name and label, the key's role (`OPERATOR` for the node's key), the person's id, name and expiry, and every query and mutation the key may run here.

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "{ me { ledger label fiscalYearStart role userId name expires allowedFields bankFeed } }",
  "variables": {}
}
JSON
```

## Set the company label (admin)

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($label: String!) { setLabel(label: $label) }",
  "variables": {
    "label": "Acme Plumbing LLC"
  }
}
JSON
```

## Set the fiscal year start (admin)

`MM-DD`, a day every year has. The balance sheet then splits Retained
Earnings from this year's Net Income (README *Balance Sheet*).

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($start: String!) { setFiscalYearStart(start: $start) }",
  "variables": {
    "start": "07-01"
  }
}
JSON
```

## Access list

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "{ accessList { userId name role expires expired } }",
  "variables": {}
}
JSON
```

## Grant access (new person)

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String, $role: AccessRole!, $expires: Date) { grantAccess(name: $name, role: $role, expires: $expires) { userId name role expires key } }",
  "variables": {
    "name": "Ana Ruiz",
    "role": "WRITE",
    "expires": null
  }
}
JSON
```

## Change a role / new key (existing person)

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($user: String!, $role: AccessRole!, $expires: Date) { grantAccess(userId: $user, role: $role, expires: $expires) { userId name role expires key } }",
  "variables": {
    "user": "PASTE-A-USER-ID",
    "role": "READ",
    "expires": "2026-12-31"
  }
}
JSON
```

## Rename a person

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($user: String!, $name: String!) { renameUser(userId: $user, name: $name) }",
  "variables": {
    "user": "PASTE-A-USER-ID",
    "name": "Ana Ruiz Pérez"
  }
}
JSON
```

## Revoke access

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($user: String!) { revokeAccess(userId: $user) }",
  "variables": {
    "user": "PASTE-A-USER-ID"
  }
}
JSON
```
