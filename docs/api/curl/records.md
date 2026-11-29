# Books: the UI's own records

Writes: a key with the write role (or the operator key). Reads: any key.

Set the variables first: [README](README.md). What these records are: the
README's *The UI's own records*.

## Write a record

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "mutation($type: String!, $description: String!, $metadata: [MetadataInput!]!) { writeRecord(type: $type, description: $description, metadata: $metadata) { id date type description metadata { key value } } }",
  "variables": {
    "type": "ui-dimension-value",
    "description": "P-104",
    "metadata": [
      { "key": "ui-dimension", "value": "project" },
      { "key": "ui-label", "value": "Kitchen remodel" }
    ]
  }
}
JSON
```

## List a type's records

```bash
curl -s -X POST "$OPENLEDGER_URL$GRAPHQL_PATH" \
  -H "Content-Type: application/json" \
  -H "X-Api-Key: $OPENLEDGER_KEY" \
  -d @- <<'JSON' | jq .
{
  "query": "query($type: String!, $limit: Int!, $offset: Int!) { records(type: $type, limit: $limit, offset: $offset) { id date type description metadata { key value } } }",
  "variables": {
    "type": "ui-dimension-value",
    "limit": 100,
    "offset": 0
  }
}
JSON
```
