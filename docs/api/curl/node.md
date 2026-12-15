# Node endpoint (companies)

POST /node/graphql — the operator key only. Add, list, restart and remove company ledgers.

Set the variables first: [README](README.md).

## List ledgers

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "{ ledgers { name label served reason nodeId listenPort } }",
  "variables": {}
}
JSON
```

## Add a company (a mesh of its own)

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $ports: String, $label: String) { addLedger(name: $name, newMeshPorts: $ports, label: $label) { name label served reason nodeId listenPort } }",
  "variables": {
    "name": "acme",
    "ports": "4433-4532",
    "label": "Acme Plumbing LLC"
  }
}
JSON
```

## Add a ledger (own settings)

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $settings: String) { addLedger(name: $name, settings: $settings) { name served reason nodeId listenPort } }",
  "variables": {
    "name": "notes",
    "settings": "{}"
  }
}
JSON
```

## Restart a ledger

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!) { restartLedger(name: $name) { name served reason nodeId listenPort } }",
  "variables": {
    "name": "acme"
  }
}
JSON
```

## Start a company's books over (the old books archived)

`confirmName` must be the company's name. `keep` is `CLEAN_SLATE` (no accounts) or
`KEEP_ACCOUNTS` (the accounts open now, as they are); either keeps the people,
label, fiscal year and the app's dimensions. A company with bank connections is
refused until the bank options come.

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $keep: StartOverKeep!, $confirmName: String!) { startLedgerOver(name: $name, keep: $keep, confirmName: $confirmName) { ledger { name served nodeId } archive { id kind at nodeId meshId } people accounts } }",
  "variables": {
    "name": "acme",
    "keep": "KEEP_ACCOUNTS",
    "confirmName": "acme"
  }
}
JSON
```

## A company's archived books

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($name: String!) { ledgerArchives(name: $name) { id kind at by entries accounts people bytes nodeId meshId } }",
  "variables": {
    "name": "acme"
  }
}
JSON
```

## Restore a company's archived books (its current books archived first)

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $archive: String!, $confirmName: String!) { restoreLedgerArchive(name: $name, archive: $archive, confirmName: $confirmName) { ledger { name served nodeId } restored { id } archive { id kind } people } }",
  "variables": {
    "name": "acme",
    "archive": "20261213T100000Z-clean-slate",
    "confirmName": "acme"
  }
}
JSON
```

## Download an archive's books (`AS_STORED` or `CLEAN`)

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq -r '.data.ledgerArchiveFile' > acme-archive.bean
{
  "query": "query($name: String!, $archive: String!) { ledgerArchiveFile(name: $name, archive: $archive, form: CLEAN) }",
  "variables": {
    "name": "acme",
    "archive": "20261213T100000Z-clean-slate"
  }
}
JSON
```

## Delete an archive for good

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $archive: String!, $confirmName: String!) { deleteLedgerArchive(name: $name, archive: $archive, confirmName: $confirmName) { id kind at } }",
  "variables": {
    "name": "acme",
    "archive": "20261213T100000Z-clean-slate",
    "confirmName": "acme"
  }
}
JSON
```

## Remove a ledger (moved aside, not deleted)

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!) { removeLedger(name: $name) { name movedTo } }",
  "variables": {
    "name": "acme"
  }
}
JSON
```

## Invite another server to a company

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $address: String!) { inviteLedger(name: $name, address: $address) }",
  "variables": {
    "name": "acme",
    "address": "ledger.example.com"
  }
}
JSON
```

## Join a company (on the new server)

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($invitation: String!, $address: String!, $ports: String!) { joinLedger(invitation: $invitation, address: $address, newMeshPorts: $ports) { reply trusts ledger { name served nodeId listenPort } } }",
  "variables": {
    "invitation": "PASTE-THE-INVITATION",
    "address": "ledger2.example.com",
    "ports": "4433-4532"
  }
}
JSON
```

## Accept the new server's reply (on every server already in the mesh)

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($reply: String!) { acceptLedger(reply: $reply) { nodeId address ledger { name served nodeId listenPort } } }",
  "variables": {
    "reply": "PASTE-THE-REPLY"
  }
}
JSON
```

## Name a peer (on this server only)

No restart. `peer` is an `id` from `meshPeers`. A value left out is cleared.

```bash
curl -s -X POST "$OPENLEDGER_URL/node/graphql" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($name: String!, $peer: String!, $peerName: String, $webAddress: String) { setPeerDetails(name: $name, nodeId: $peer, peerName: $peerName, webAddress: $webAddress) { nodeId name webAddress } }",
  "variables": {
    "name": "acme",
    "peer": "PASTE-THE-PEER-ID",
    "peerName": "Miami office",
    "webAddress": "https://ledger2.example.com"
  }
}
JSON
```
