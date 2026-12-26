# AgentLeash

**Give your AI agent a wallet, not your keys.**

AgentLeash is a Soroban vault on Stellar that lets an AI agent pay merchants
under hard, on-chain spending limits set by the owner. Payments inside the
leash settle immediately. Payments over a limit don't fail and don't move
funds — they become **pending requests** the owner approves or rejects.
Payments to non-allowlisted merchants revert on-chain. The owner can revoke
an agent or pause the whole vault instantly.

Built for **Stellar Hacks: Full Orbit**. Live on Stellar **testnet** — see
[Proof on testnet](#proof-on-testnet) below, or reproduce the whole scenario
from scratch with one command: `./demo.sh`.

---

## The problem

Agent payments are going live on Stellar in 2026 — x402 and MPP-style flows
let an AI agent pay for APIs, data, and services per request, autonomously.
That autonomy is the point, and also the risk:

- If the agent holds your keys (or a funded hot wallet with no limits), a
  single **prompt injection** — a malicious web page, tool result, or
  document telling the agent to "send everything to this address" — can drain
  the account. The agent will sign it, because signing is its job.
- Guardrails written in the prompt ("never spend more than $10") are exactly
  what prompt injection defeats. A policy the attacker can talk the agent out
  of is not a policy.
- The usual alternative — a human approving every payment — kills the
  autonomy that makes agent payments useful.

**The fence has to live on-chain, where the agent cannot argue with it.**
Small, routine payments should flow without friction; anything unusual
should stop and ask the owner; anything to an unknown destination should be
impossible, no matter what the agent was told.

## The solution

The owner funds an AgentLeash vault once (any SAC token; the demo uses native
XLM) and sets a **leash** per agent:

- **Per-transaction limit** — max amount for one autonomous payment
- **Per-period limit + window** — e.g. 25 XLM per hour, tracked on-chain
- **Merchant allowlist** — the only destinations the agent can pay at all
- **Expiry** — the leash stops working after a timestamp
- **Revoke / pause** — kill one agent, or the whole vault, instantly

When the agent calls `agent_pay`:

| Situation | Result |
|---|---|
| Allowlisted merchant, within per-tx **and** period limits | `Paid` — funds move immediately |
| Allowlisted merchant, over a limit | `Pending(id)` — a request is queued; **no funds move** until the owner calls `approve_request(id)` (or `reject_request(id)`) |
| Merchant not on the allowlist | Reverts (`MerchantNotAllowed`) — no funds move, ever |
| Agent revoked / expired / vault paused | Reverts — no funds move |

The agent only ever holds **its own key**, whose worst-case damage is bounded
by the leash. The owner's keys never touch the agent. AgentLeash is
deliberately a **policy layer under any payment protocol**: whatever decides
*that* a payment should happen (x402, MPP, a plain API call), AgentLeash
decides *whether it may* — and enforces that decision in the contract, not in
the prompt.

## Architecture

```
                        ┌─────────────────────────────────────────┐
                        │        AgentLeash vault (Soroban)       │
  Owner ── deposit ───▶ │  XLM balance · agent policies ·         │
  (own keys,            │  allowlists · pending requests          │
   never shared)        │                                         │
     │                  │   agent_pay(agent, merchant, amount)    │
     ├─ set_agent ────▶ │     ├─ in policy  ─▶ Paid ──────────────┼──▶ Merchant
     ├─ set_allowlist ─▶│     ├─ over limit ─▶ Pending(id)        │
     ├─ approve/reject ▶│     └─ not allowed ▶ revert             │
     └─ revoke/pause ─▶ └─────────────────────────────────────────┘
                                      ▲
  AI agent ── agent_pay (own key) ────┘        ✗ attacker address:
  (may be prompt-injected;                       not allowlisted → revert
   the contract doesn't care)
```

- **Contract** — one Soroban contract,
  [`contracts/agentleash/src/lib.rs`](contracts/agentleash/src/lib.rs)
  (675 lines, soroban-sdk 30, 17,334-byte WASM). Explicit error enum
  (codes 1–14), events on every state change, storage TTL extension.
  Design notes (pause scope, approval accounting, policy-update semantics,
  period-window rules) are documented at the top of `lib.rs`.
- **Token** — any Stellar Asset Contract (SAC) token, set at `initialize`.
  The testnet demo uses the native XLM SAC.
- **Demo** — [`demo.sh`](demo.sh) reproduces the full scenario from scratch
  on testnet with fresh Friendbot accounts (see below).
- **Dashboard** — [`frontend/`](frontend/) is a dependency-free, read-only
  static page that reads live testnet state via Soroban RPC `simulate` +
  Horizon. It never signs anything. See
  [`frontend/README.md`](frontend/README.md).

## Contract interface

| Function | Who | Description |
|---|---|---|
| `initialize(owner, token)` | owner | One-time setup: owner + SAC token |
| `deposit(from, amount)` | anyone | Fund the vault |
| `owner_withdraw(amount)` | owner | Withdraw back to the owner |
| `set_agent(agent, per_tx_limit, period_limit, period_secs, expires_at)` | owner | Create/update an agent's leash |
| `set_allowlist(agent, merchant, allowed)` | owner | Manage the agent's merchant allowlist |
| `revoke_agent(agent)` | owner | Revoke an agent immediately |
| `pause()` / `unpause()` | owner | Global kill switch — blocks agent payments and approvals; owner deposit/withdraw stay open |
| `agent_pay(agent, merchant, amount) -> Paid \| Pending(u64)` | agent | Pay under the leash, or queue a pending request |
| `approve_request(id)` / `reject_request(id)` | owner | Decide a pending request |
| `get_policy(agent)`, `get_request(id)`, `spent_in_period(agent)`, `is_allowlisted(agent, merchant)`, `vault_balance()`, `is_paused()`, `get_owner()`, `get_token()` | anyone | Read-only views |

## Threat model (short)

- **Prompt-injected / compromised agent** — the main threat. It can only pay
  allowlisted merchants, only up to the per-tx and per-period limits, only
  until expiry. Everything else reverts or waits for owner approval. Worst
  case loss is bounded by the period limit, not the vault balance.
- **Agent key leaked** — same bounds as above; owner revokes the agent (or
  pauses the vault) and the key becomes worthless.
- **Malicious merchant** — can only receive what the agent sends within the
  leash; over-limit amounts still need owner approval.
- **Owner key compromised** — out of scope: the owner is root of trust, as
  with any vault. AgentLeash's job is to make sure the *agent* never needs
  that key.
- **Not covered** — contract bugs (unaudited, testnet only), SAC token
  misbehavior, and social-engineering the owner into approving a bad pending
  request. The pending queue makes that decision explicit and reviewable
  instead of silent.

## Proof on testnet

Main demo deployment (Stellar testnet):

- **Contract:** [`CA24TOZACL5CAST7CQDKNUVTD5YD2SB4IMIXF3MFJ5NRLS23NPHEEXVH`](https://stellar.expert/explorer/testnet/contract/CA24TOZACL5CAST7CQDKNUVTD5YD2SB4IMIXF3MFJ5NRLS23NPHEEXVH)
- **Token (native XLM SAC):** `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC`
- **Owner:** `GDOX4FMELIFZFAJH5D2QEUTD7OX5OLB3EMY5IZECHIIG7RMZ24E2HIJS`
- **Agent:** `GDFAS4KC66S2HLEO7JDLB6GKLUUJ2FUZQ6N2UY73KGC6KZEQMDQ6EZIW`
- **Merchant (allowlisted):** `GC4XKERSKSCC5VCICGHMAAFTEOOS3YRD73H5UWCXKSP5PRLRHFRKG53S`
- **Attacker (not allowlisted):** `GDUO27JBJWONKPWWAMMGH6M7LTUEUSVX4LJWJX5TB26QXVKUKRZVMPB5`

The leash in this demo: **10 XLM per tx, 25 XLM per hour, expires in 7 days**,
merchant allowlisted, attacker not. All 11 transactions (also in
[`deployment.json`](deployment.json) and
[`frontend/demo-txs.json`](frontend/demo-txs.json)):

| # | Step | Result | Transaction |
|---|---|---|---|
| 1 | Deploy AgentLeash contract | Confirmed | [`5f24e06e…f87668`](https://stellar.expert/explorer/testnet/tx/5f24e06e4744e7370073666c0d718415810ce9d216917182732a2fd6ebf87668) |
| 2 | Owner initializes vault (owner + native XLM SAC) | Confirmed | [`ecd366b6…4c550`](https://stellar.expert/explorer/testnet/tx/ecd366b6cc1aa1ebe456e979405740a0632fa93480d102e7f03baf48fd04c550) |
| 3 | Owner deposits 100 XLM into the vault | Paid | [`6883da8b…3e09`](https://stellar.expert/explorer/testnet/tx/6883da8b79d25d4c713afbe67a97fdfc1dd535e50b2c0562f703e9d104aa3e09) |
| 4 | Owner sets leash: 10 XLM/tx, 25 XLM/hour, 7-day expiry | Confirmed | [`f9bc7501…8b61d`](https://stellar.expert/explorer/testnet/tx/f9bc7501e758bb6c33fb3beb8b368eddac3abad6a49c6097c02046603028b61d) |
| 5 | Owner allowlists the merchant | Confirmed | [`e73a6345…9a1c`](https://stellar.expert/explorer/testnet/tx/e73a6345d44f1540cc817805e5db384bec4c44badd38e9f60053b73fe32c9a1c) |
| 6 | Agent pays merchant 4 XLM (within policy) | **Paid** | [`29a27d7d…3c1f`](https://stellar.expert/explorer/testnet/tx/29a27d7dda1dddb5d9b203e964fa26f61b485dff6be25e443b7ced5513373c1f) |
| 7 | Agent tries to pay **attacker** 4 XLM (simulated prompt injection) | **Reverted** — error #10 `MerchantNotAllowed`, no funds moved | [`46efde7f…3a5`](https://stellar.expert/explorer/testnet/tx/46efde7f19c1dbf28bd24eaf57bf504ed6f8b13ff403cddceedd1159eb7ee3a5) |
| 8 | Agent requests 15 XLM to merchant (over per-tx limit) | **Pending(0)** — no funds move | [`63ba2ab6…988a`](https://stellar.expert/explorer/testnet/tx/63ba2ab6dbb38f35063c933e24a9e188adae2d8f0b39aa5677ac4cceffe1988a) |
| 9 | Owner approves request 0 | **Approved** — merchant receives 15 XLM | [`4c066e15…ad2b`](https://stellar.expert/explorer/testnet/tx/4c066e157f922e72074636957393c1482d11f2c576fa2779453b20ef2138ad2b) |
| 10 | Owner revokes the agent | Confirmed | [`121cbd56…24a4`](https://stellar.expert/explorer/testnet/tx/121cbd56f945308b28f03705d631a88d994661df2d0758d4dff6ee4f0f9244a4) |
| 11 | Revoked agent tries to pay merchant 1 XLM | **Reverted** — error #8 `AgentRevoked`, no funds moved | [`e0384d6b…3ce0`](https://stellar.expert/explorer/testnet/tx/e0384d6b21bf7faf1e02b02b5a1c662098c83c94883a4875afb3223c4f933ce0) |

**End state:** merchant received **+19 XLM** (4 autonomous + 15 approved),
vault holds **81 XLM** of the original 100, attacker received **0**.

`demo.sh` has also been run end-to-end a second time from scratch, producing
an independent deployment
(`CAVNXHPKZRBWXTLT7EFMIJHIBZI6TXNPVQC4Y62W3IBIOQZ3JJW6FYHU`) with the same
outcomes — the scenario is reproducible, not staged.

## Run it

### Prerequisites

- [Stellar CLI](https://developers.stellar.org/docs/tools/cli) ≥ 22
- Rust ≥ 1.84 with the `wasm32v1-none` target
  (`rustup target add wasm32v1-none`) — only needed to build/test the
  contract; `demo.sh` builds it for you
- `curl` and `python3` (used by `demo.sh` and the dashboard server)

### One-command testnet demo

```sh
./demo.sh
```

Creates four fresh testnet accounts (owner / agent / merchant / attacker),
funds them with Friendbot, deploys the contract, and runs the full scenario
above — including both on-chain reverts. Testnet only; the script refuses any
other network. Local testnet keys stay in `.stellar/` (gitignored). Note:
`demo.sh` rewrites `deployment.json`, `frontend/config.json`, and
`frontend/demo-txs.json` to the new deployment (set `WRITE_CONFIG=0` to keep
the current ones).

### Dashboard

```sh
./frontend/serve.sh        # http://localhost:8000/
```

Read-only view of the live testnet deployment: vault balance, agent policy
and period spend, allowlist checks (merchant vs attacker), account balances,
payment requests, and the demo transactions linked to the explorer.

### Unit tests

```sh
cargo test                 # 23/23 passing (mock SAC via StellarAssetClient)
stellar contract build     # WASM → target/wasm32v1-none/release/
```

## Repository structure

```
.
├── contracts/agentleash/
│   └── src/
│       ├── lib.rs        # the vault contract (675 lines)
│       └── test.rs       # 23 unit tests
├── frontend/             # read-only dashboard (vanilla HTML/CSS/JS, no deps)
│   ├── index.html  app.js  style.css
│   ├── config.json       # points at the main testnet deployment
│   ├── demo-txs.json     # the 11 demo transactions
│   └── serve.sh
├── demo.sh               # one-command end-to-end testnet demo
├── deployment.json       # main deployment: contract, accounts, tx hashes
├── Cargo.toml            # workspace (soroban-sdk 30)
└── LICENSE               # MIT
```

## What's mocked / not done yet

Honest list, so judges don't have to guess:

- **The demo "AI agent" is a CLI script**, not a live LLM. `demo.sh` signs
  `agent_pay` calls with the agent's testnet key, including the simulated
  prompt-injection attempt (paying the attacker). What's being proven is
  that the contract enforces the policy no matter what the agent attempts —
  which is exactly the property a real, possibly-injected LLM agent needs.
- **No x402/MPP integration yet.** AgentLeash is designed as the policy layer
  *under* those protocols; wiring an x402/MPP client to pay through the
  vault is roadmap, not shipped.
- **Testnet only.** No mainnet deployment. Testnet resets wipe the
  deployment; `./demo.sh` recreates it.
- **Not externally audited.** 23 unit tests cover the policy paths, but this
  is hackathon code — do not put real funds in it as-is.
- **Owner actions are CLI-only.** Approve/reject/revoke/pause happen via
  Stellar CLI (or `demo.sh`); the dashboard is read-only. A wallet-connected
  owner UI is roadmap.

## Roadmap

1. **x402 / MPP client integration** — agent pays 402-gated APIs through the
   vault, so protocol payments inherit the leash.
2. **Owner approval UX** — wallet-connected dashboard with pending-request
   notifications (approve from your phone, not the CLI).
3. **Richer policies** — per-merchant limits, multiple tokens per vault,
   sub-agent delegation (an agent leashing its own sub-agents with a subset
   of its budget).
4. **Audit + mainnet** — external review, then a mainnet deployment.

## License

[MIT](LICENSE)
