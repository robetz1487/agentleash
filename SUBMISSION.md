# AgentLeash — DoraHacks submission text (ready to paste)

> For Agung: copy each section into the matching DoraHacks form field.
> Replace the two `PASTE_..._HERE` placeholders before submitting.
> Deadline: **29 Dec 2026** (Stellar Hacks: Full Orbit).

---

## Project title

AgentLeash

## Tagline

Give your AI agent a wallet, not your keys.

## Short description (2–3 sentences)

AgentLeash is a Soroban vault that lets an AI agent pay merchants on Stellar
under hard on-chain limits set by the owner: per-transaction and per-period
caps, a merchant allowlist, and an expiry. Payments inside the leash settle
instantly, over-limit payments become pending requests the owner approves or
rejects, and payments to non-allowlisted addresses revert on-chain — so a
prompt-injected agent cannot drain the wallet.

## Long description

### The problem

Agent payments are going live on Stellar in 2026 — x402 and MPP-style flows
let an AI agent pay for APIs, data, and services per request, autonomously.
That autonomy is the point, and also the risk. If the agent holds your keys
or a funded hot wallet with no limits, a single prompt injection — a
malicious web page, tool result, or document telling the agent to "send
everything to this address" — can drain the account, and the agent will sign
it because signing is its job. Guardrails written in the prompt ("never spend
more than $10") are exactly what prompt injection defeats. And a human
approving every payment kills the autonomy that makes agent payments useful.
The fence has to live on-chain, where the agent cannot argue with it.

### The solution

The owner funds an AgentLeash vault once (any SAC token; the demo uses native
XLM on testnet) and sets a leash per agent: a per-transaction limit, a
per-period limit with its window (e.g. 25 XLM/hour), a merchant allowlist,
and an expiry timestamp. The agent only ever holds its own key — the owner's
keys never touch the agent.

When the agent calls `agent_pay`:

- Allowlisted merchant, within limits → **Paid**, funds move immediately.
- Allowlisted merchant, over a limit → **Pending(id)**: a request is queued
  and no funds move until the owner approves or rejects it.
- Merchant not allowlisted → the transaction **reverts**
  (`MerchantNotAllowed`). No funds move, ever.
- Agent revoked, expired, or vault paused → reverts. The owner can revoke an
  agent or pause the whole vault instantly (kill switch).

AgentLeash is deliberately a policy layer under any payment protocol:
whatever decides that a payment should happen (x402, MPP, a plain API call),
AgentLeash decides whether it may — and enforces that decision in the
contract, not in the prompt.

### How it works

One Soroban contract (`contracts/agentleash/src/lib.rs`, 675 lines,
soroban-sdk 30, 17,334-byte WASM) with an explicit error enum (codes 1–14),
events on every state change, and storage TTL extension. Owner functions:
`initialize`, `deposit`, `owner_withdraw`, `set_agent`, `set_allowlist`,
`revoke_agent`, `pause`/`unpause`, `approve_request`/`reject_request`. Agent
function: `agent_pay(agent, merchant, amount) -> Paid | Pending(u64)`. Plus
read-only views (`get_policy`, `get_request`, `spent_in_period`,
`is_allowlisted`, `vault_balance`, …). 23/23 unit tests pass. A
dependency-free read-only dashboard (`frontend/`) shows the live testnet
state via Soroban RPC simulate + Horizon, and `./demo.sh` reproduces the
entire scenario from scratch on testnet with one command.

### Proof on testnet

Contract: `CA24TOZACL5CAST7CQDKNUVTD5YD2SB4IMIXF3MFJ5NRLS23NPHEEXVH`
(https://stellar.expert/explorer/testnet/contract/CA24TOZACL5CAST7CQDKNUVTD5YD2SB4IMIXF3MFJ5NRLS23NPHEEXVH)
Token: native XLM SAC `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC`

Demo leash: 10 XLM/tx, 25 XLM/hour, 7-day expiry, merchant allowlisted.
Owner deposited 100 XLM. Key transactions (full list of 11 in the repo's
`deployment.json`):

- Agent pays merchant 4 XLM within policy → Paid:
  https://stellar.expert/explorer/testnet/tx/29a27d7dda1dddb5d9b203e964fa26f61b485dff6be25e443b7ced5513373c1f
- Agent tries to pay an attacker 4 XLM (simulated prompt injection, not
  allowlisted) → reverted, error #10 MerchantNotAllowed, no funds moved:
  https://stellar.expert/explorer/testnet/tx/46efde7f19c1dbf28bd24eaf57bf504ed6f8b13ff403cddceedd1159eb7ee3a5
- Agent requests 15 XLM (over per-tx limit) → Pending(0), no funds move:
  https://stellar.expert/explorer/testnet/tx/63ba2ab6dbb38f35063c933e24a9e188adae2d8f0b39aa5677ac4cceffe1988a
- Owner approves → merchant receives 15 XLM:
  https://stellar.expert/explorer/testnet/tx/4c066e157f922e72074636957393c1482d11f2c576fa2779453b20ef2138ad2b
- Owner revokes the agent; revoked agent tries to pay 1 XLM → reverted,
  error #8 AgentRevoked:
  https://stellar.expert/explorer/testnet/tx/e0384d6b21bf7faf1e02b02b5a1c662098c83c94883a4875afb3223c4f933ce0

End state: merchant +19 XLM (4 autonomous + 15 approved), vault 81 XLM,
attacker 0. `demo.sh` was also run end-to-end a second time from scratch
(independent deployment
`CAVNXHPKZRBWXTLT7EFMIJHIBZI6TXNPVQC4Y62W3IBIOQZ3JJW6FYHU`) with the same
outcomes — the scenario is reproducible, not staged.

### What's mocked / not done yet (honest list)

The demo "AI agent" is a CLI script signing with its own testnet key,
including the simulated prompt-injection attempt — not a live LLM. What's
proven is that the contract enforces the policy no matter what the agent
attempts, which is exactly the property a real, possibly-injected LLM agent
needs. There is no x402/MPP integration yet: AgentLeash is the policy layer
under those protocols, and wiring an x402/MPP client through the vault is the
top roadmap item, followed by a wallet-connected owner approval UI,
per-merchant limits / multi-token / sub-agent delegation, and an external
audit before any mainnet deployment. Testnet only; not externally audited.

## Tech stack

Stellar / Soroban smart contract in Rust (soroban-sdk 30), native XLM via its
Stellar Asset Contract (SAC), Stellar CLI for deploy/invoke, vanilla
HTML/CSS/JS read-only dashboard (raw Soroban RPC simulate + Horizon, no SDK,
no CDN, no build step), bash demo script with Friendbot-funded testnet
accounts.

## How to run the demo

Prerequisites: Stellar CLI ≥ 22, Rust ≥ 1.84 with the `wasm32v1-none` target,
`curl`, `python3`.

```sh
./demo.sh              # full testnet scenario from scratch (one command)
./frontend/serve.sh    # read-only dashboard at http://localhost:8000/
cargo test             # 23/23 unit tests
```

## Links

- GitHub repo: PASTE_GITHUB_REPO_URL_HERE
- Demo video (optional): PASTE_VIDEO_URL_HERE
- Testnet contract: https://stellar.expert/explorer/testnet/contract/CA24TOZACL5CAST7CQDKNUVTD5YD2SB4IMIXF3MFJ5NRLS23NPHEEXVH

---

## Checklist for Agung (push + submit)

1. **Create a public GitHub repo** named `agentleash` (suggested; alternatives:
   `agentleash-stellar`, `stellar-agentleash`). Do **not** initialize it with a
   README/license/.gitignore on GitHub — this folder already has them, and a
   local git repo with the first commit is ready.
2. **Push** from this folder (`~/workspace/stellar-hacks-full-orbit/`):
   ```sh
   git remote add origin https://github.com/<your-username>/agentleash.git
   git branch -M main
   git push -u origin main
   ```
3. **Verify no secrets were pushed:** on GitHub, confirm there is no
   `.stellar/` folder and no `target/` folder in the repo. (Both are in
   `.gitignore`, and a secret-key pattern scan of the project came back clean
   on 26 Dec 2026 — this is just a visual double-check.) The testnet keys in
   `.stellar/` stay on this machine only; they only ever held Friendbot XLM.
4. **Fill the DoraHacks form** for Stellar Hacks: Full Orbit **before
   29 Dec 2026**, pasting the sections above. Replace
   `PASTE_GITHUB_REPO_URL_HERE` with the repo URL from step 1 (and the video
   placeholder if you record one; otherwise delete that line).
5. **Optional but recommended: record a ~2-minute demo video** (script below),
   upload it (YouTube unlisted is fine), and paste the link into the form.

### 2-minute video script (optional)

- **0:00–0:20 — The problem.** Show the dashboard (`./frontend/serve.sh`).
  Say: "AI agents are starting to pay for things on Stellar via x402 and MPP.
  But if your agent holds your keys, one prompt injection can drain your
  wallet. AgentLeash gives the agent a wallet with hard on-chain limits —
  not your keys."
- **0:20–0:45 — The leash.** Point at the dashboard: vault balance 81 XLM,
  agent policy 10 XLM/tx and 25 XLM/hour, merchant allowlisted, attacker not
  allowlisted. Say: "The owner sets the limits once, on-chain. The agent
  only holds its own key."
- **0:45–1:15 — It works, and attacks don't.** Scroll the demo transactions.
  Click the 4 XLM Paid tx on stellar.expert, then the attacker tx: "Within
  policy, payment is instant. A prompt-injected payment to an attacker
  reverts on-chain — MerchantNotAllowed. No funds moved."
- **1:15–1:40 — Over-limit needs the owner.** Click the Pending tx, then the
  approve tx: "15 XLM is over the per-tx limit, so it becomes a pending
  request. Nothing moves until the owner approves — then the merchant gets
  paid. Merchant ends +19 XLM, vault 81, attacker zero."
- **1:40–2:00 — Revoke + reproduce.** Click the revoke and AgentRevoked
  revert txs: "Revoke is instant. Everything here is live on testnet, and
  one command — `./demo.sh` — reproduces the whole scenario from scratch.
  Next step: wiring x402/MPP clients to pay through the vault."
