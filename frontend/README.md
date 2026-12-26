# AgentLeash — demo dashboard (read-only)

Static frontend for the AgentLeash Soroban vault. **Give your AI agent a wallet, not your keys.**

Vanilla HTML/CSS/JS, no build step, no dependencies, no CDN. It reads live
Stellar **testnet** state and never signs or submits anything.

## Run

```sh
cd frontend
./serve.sh            # http://localhost:8000/
# or: python3 -m http.server 8000
```

Serve over HTTP — opening `index.html` as a `file://` URL will not work because
the page fetches `config.json` / `demo-txs.json`.

## What it shows

- **Vault** — `vault_balance()` and `is_paused()` from the contract.
- **Agent policy** — `get_policy(agent)` (per-tx limit, per-period limit,
  approval threshold, expiry — whatever fields the struct returns) plus
  `spent_in_period(agent)` with a progress meter against the period limit.
- **Merchant allowlist** — `is_allowlisted(agent, merchant)` vs
  `is_allowlisted(agent, attacker)`, checked live.
- **Accounts** — native XLM balances of owner / agent / merchant / attacker via Horizon.
- **Payment requests** — `get_request(0..19)` until the first `None`, with
  Paid / Pending / Rejected status chips.
- **Demo transactions** — entries from `demo-txs.json`, linked to the explorer.

Manual refresh button plus optional auto-refresh every 20 seconds.

## Config the deploy slice must fill in

`frontend/config.json` — replace every `"PENDING_DEPLOY"`:

| Field | Value |
|---|---|
| `contractId` | Deployed AgentLeash contract ID (`C…`, 56 chars) |
| `owner` | Owner account public key (`G…`) — also used as the (unsigned) simulation source |
| `agent` | AI agent account public key (`G…`) |
| `merchant` | Allowlisted merchant account (`G…`) |
| `attacker` | Non-allowlisted account used in the blocked-payment demo (`G…`) |

Already set, normally unchanged: `rpcUrl`
(`https://soroban-testnet.stellar.org`), `horizonUrl`
(`https://horizon-testnet.stellar.org`), `explorerBase`
(`https://stellar.expert/explorer/testnet`), `network` (`"testnet"`).

Until the placeholders are replaced, the page shows a clear
"Waiting for deployment" banner naming the missing fields — no mocked data.

`frontend/demo-txs.json` — a JSON array filled by the demo script, one entry
per demo transaction, in demo order:

```json
[
  { "label": "Owner deposits 100 XLM into the vault", "hash": "<64-hex tx hash>", "status": "Paid" },
  { "label": "Agent pays merchant 5 XLM (within policy)", "hash": "<64-hex tx hash>", "status": "Paid" },
  { "label": "Agent tries to pay attacker (not allowlisted)", "hash": "<64-hex tx hash>", "status": "Reverted" },
  { "label": "Agent requests 50 XLM — pending owner approval", "hash": "<64-hex tx hash>", "status": "Pending" }
]
```

`status` is free text; `Paid`/`Approved` render green, `Pending` amber,
`Rejected`/`Reverted`/`Failed` red. An optional `note` string is shown under
the label. An empty array (`[]`, the shipped placeholder) renders a tidy
"no demo transactions yet" message.

## Technical choice: raw JSON-RPC + minimal XDR codec (no SDK)

`app.js` talks to Soroban RPC directly (`simulateTransaction`) and Horizon
REST, with a small hand-written XDR codec instead of the Stellar JS SDK from a
CDN. Reasons: the demo must run from a plain static server in front of judges —
a CDN is one more failure point (venue network, CDN outage, version drift) —
and the read surface is tiny. The codec encodes only the argument types the
views take (`Address`, `u32`, `u64`) and decodes `ScVal` results generically
(bool / ints / `i128` / symbol / string / vec / map / address), so policy and
request structs render from whatever fields the contract returns; known field
names get friendly labels, unknown ones are still shown. If `get_request`
keys by `u32` instead of `u64`, the first failed call is retried as `u32`
automatically.

The codec + simulate path was verified live against the native XLM SAC on
testnet (`decimals` → 7, `symbol`/`name` → `"native"`, `balance` → `i128`)
before the AgentLeash contract existed. `app.js` also exports its codec under
Node (`module.exports`) for offline tests; the browser ignores that.

## Limitations

- **Read-only by design.** No wallet connection, no signing, no submission.
  Owner actions (approve / reject / revoke / pause / withdraw) happen through
  the demo script / Stellar CLI, then show up here on refresh.
- **The "AI agent" in the demo is a script** signing with its own testnet key.
  The point being demonstrated is that the contract enforces the policy
  regardless of what the agent (or a prompt injection driving it) attempts.
- Payment requests are scanned as IDs `0..19` (request IDs start at 0), stopping at the first `None`
  (per the contract's sequential-ID design). Requests beyond ID 20 are not shown.
- Testnet only. Testnet resets wipe the deployment; re-deploy and update
  `config.json` / `demo-txs.json` if that happens.
