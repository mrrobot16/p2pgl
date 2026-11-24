# Plan for later: the AI plugin (2026-11-24)

Worked out with the maintainer while settling 011's decision 6. Not started:
when the time comes this becomes a build-log entry of its own (intent, then
plan) for the gl-node side, and the plugin's repo gets the rest.

## What it is

The existing UI's AI features — categorizing bank and CSV rows, mapping CSV
columns, naming the business behind a payee, and chat that drafts invoices,
journal entries and the rest — as a **paid plugin**: a separate service,
written in Rust, in its own private repo (this repo is MIT; the plugin is
not). gl-node stays free and calls no model.

One rule throughout: **the plugin proposes, a person posts.** It never holds
a key to anyone's books and never writes to gl-node. Every entry is saved by
the person's own session, after they saw it, attributed to them
(`entered-by`), and may carry `ui-suggested-by: "plugin"` or `"chat"`.

```
categorizing:  gl-node ──rows + account names──► plugin ──► Claude
               gl-node ◄──────── suggestions ──────┘
chat:          browser ──message──► plugin ──► Claude
               browser ◄── tool request ──┘    (browser runs it against
               browser ──── answer ──────►      gl-node, as the person)
               browser ◄── draft card ────┘   → person presses Post
```

## The three parts

**1. In gl-node (free, this repo).**
- **Suggestions without AI:** bank rules first, then the ledger's history
  ("this payee went to `Expenses:Office` the last 14 times"). Every bank
  inbox item and CSV import row gains `suggestion { account, confidence,
  reason, source: rule | history | plugin }`, kept with the inbox and
  drafts, never in the ledger.
- **The provider client:** off by default; `ai.provider.url` in the config,
  the licence key in the node's secret store. The node calls the provider
  after a bank fetch (in the background) and during a CSV import, sends only
  date, payee, memo and amount for the rows in question plus the open
  account names, and drops any answer naming an account that is not open.
  A provider that is down or slow changes nothing: rules and history still
  answer. The request log names the call, never its data (009).
- Chat needs nothing in gl-node: its tools are the queries and mutations the
  screens already use.

**2. The protocol (open, this repo).** A small crate, `crates/gl-plugin-protocol`:
the request and answer types, versioned (`/v1/…`), with golden JSON files
that both sides test against. Open, so anyone — a company running its own
model — can write a provider.
- `POST /v1/suggest`: accounts and rows in; per row `{ id, account,
  confidence, reason, payee? }` out.
- `POST /v1/map-columns`: up to four sample rows in; column roles, header
  row, date format and amount layout out.
- `POST /v1/chat`: one turn (below).

**3. The plugin (paid, its own repo).** A Rust workspace with the same bar as
this one (fmt, clippy `-D warnings`, every test), depending on the protocol
crate.
- **Claude over HTTPS.** Anthropic has no official Rust SDK, so raw HTTPS
  (`reqwest`), as gl-node calls Plaid: the Messages API, typed handling of
  429 and 5xx with retries, prompt caching (the chart of accounts and
  examples in a cached prefix), the Batch API for large imports, and a
  check of `stop_reason` before reading an answer.
- **Categorizing and column mapping** use structured outputs
  (`output_config.format`): the account must be one of the company's open
  accounts, so the model cannot invent one. No forced tool calls (current
  models refuse them).
- **The model.** Default `claude-opus-5-5`, effort `low` for classification,
  with refusal fallbacks on. The plan measures `claude-haiku-5-5` (about 40
  times cheaper) on the eval set; the maintainer chooses.
- **Chat.** The browser keeps the conversation and sends it each turn; the
  plugin stores none. The plugin sends it to Claude with the tools and
  streams back either text, a tool request, or a draft. History is
  append-only, with Claude's blocks passed back unchanged.
  - Read tools, run by the browser as the person: accounts, balances, the
    register, find a customer, vendor or product (names and ids only), open
    invoices and bills, reports.
  - Draft tools, which write nothing: journal entry, expense, check,
    deposit, transfer, invoice, bill, payments, a correction (void or edit),
    and a batch as one card. A draft is the data the matching form takes;
    the UI and gl-node compute totals and check balance, accounts and
    contacts, so a wrong guess is refused, not booked.
  - Text from bank feeds and payees is data, not instructions: the card
    shows exactly what will be written, and nothing else can be.
- **Accounts, licences and billing:** companies' licence keys, plans, usage
  metering and limits (the old "free plan" lives here), and a payments
  provider.
- **Data:** nothing kept beyond the request; logs carry counts and timings,
  never rows or messages.

## Order, when it starts

1. **gl-node: rule and history suggestions** — with the bank rules and CSV
   import area of 011. Free, no plugin needed.
2. **The protocol crate** and its golden files.
3. **Plugin: the repo, the Claude client**, recorded fixtures so tests make
   no live calls, and an eval set built from a test ledger.
4. **Plugin: `/v1/suggest`**, the model measured; **gl-node: the provider
   client.**
5. **Plugin and gl-node: `/v1/map-columns`.**
6. **Plugin: licences, plans, metering, payments.** UI: Settings → AI
   (connect, on/off per company, usage and plan).
7. **Plugin: `/v1/chat`** with read tools, then draft tools for entries,
   then invoices and bills (after the store and those areas), then
   corrections (after 015). UI: the chat panel and draft cards.
8. Later, perhaps: the same tools as an MCP server on the person's own
   machine, with the same propose-then-confirm rule.

## Defaults the maintainer can change

- **Who calls whom:** gl-node calls the plugin (outbound works behind a home
  router, and no key leaves the node); the browser runs chat's tools.
- **Every post needs a click**, batches included; no auto-posting.
- **The plugin starts from scratch** in Rust; `newgl-ai`'s prompts and its
  eval cases are worth reading first.
- **Hosting:** ours. A self-hosted plugin with the company's own Anthropic
  key is a later option.
- **Opt-in per company:** what is sent goes to the plugin and to Anthropic.

## Risks

- **Data leaves the node.** Opt-in per company, only the fields above, never
  store data such as customers' details beyond names and ids.
- **Prompt injection** through memos and payee names: nothing posts without
  the person seeing the exact entry.
- **Cost runaway:** limits per plan, rows per call capped, large imports
  batched.
- **Model changes** shift answers: the eval set gates any change of model or
  prompt.
- **Dependence on one vendor:** the protocol is open and the plugin is
  swappable; without it, rules and history still work.

## Proof

- Both sides test against the protocol crate's golden files.
- gl-node: an answer naming an account that is not open is dropped; a
  provider that is down or slow leaves rules and history answering; the
  request log carries no row data.
- Plugin: tests on recorded fixtures; the eval set's accuracy on a held-out
  part, reported per model, before a model is chosen.
- Chat: no tool writes; a posted draft goes through the normal mutation,
  attributed to the person, and is refused when it does not balance.
