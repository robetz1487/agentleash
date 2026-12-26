#!/bin/bash
# AgentLeash — full testnet demo, one command.
#
# Creates four fresh Stellar TESTNET accounts (owner / agent / merchant /
# attacker), funds them with Friendbot, deploys the AgentLeash Soroban vault,
# and runs the leash scenario end to end:
#
#   deposit 100 XLM -> set leash (10/tx, 25/hour) -> allowlist merchant
#   -> agent pays merchant 4 XLM            (Paid)
#   -> agent tries to pay attacker 4 XLM    (REVERTS #10 MerchantNotAllowed)
#   -> agent requests 15 XLM                (Pending(0), no funds move)
#   -> owner approves                       (merchant +15 XLM)
#   -> owner revokes agent
#   -> revoked agent tries to pay 1 XLM     (REVERTS #8 AgentRevoked)
#
# Requirements: stellar CLI (>= 22), curl, python3. Testnet only — the script
# refuses any other network. Secret keys stay in ./.stellar/ (gitignored).
#
# Usage:
#   ./demo.sh
#   WRITE_CONFIG=0 ./demo.sh        # don't rewrite frontend config/deployment.json
#   AGENTLEASH_PREFIX=myrun ./demo.sh   # reuse/create identities with this prefix
#   STELLAR_RPC_URL=http://127.0.0.1:8899 ./demo.sh  # custom testnet RPC endpoint
set -u

ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT"

# --- hard testnet guard ------------------------------------------------------
NETWORK="${NETWORK:-testnet}"
PASSPHRASE="Test SDF Network ; September 2015"
if [ "$NETWORK" != "testnet" ]; then
  echo "REFUSING: NETWORK=$NETWORK — this demo is testnet-only." >&2; exit 1
fi
if [ -n "${STELLAR_NETWORK_PASSPHRASE:-}" ] && [ "$STELLAR_NETWORK_PASSPHRASE" != "$PASSPHRASE" ]; then
  echo "REFUSING: STELLAR_NETWORK_PASSPHRASE is not the testnet passphrase." >&2; exit 1
fi
for tool in stellar curl python3; do
  command -v "$tool" >/dev/null || { echo "Missing required tool: $tool" >&2; exit 1; }
done

CONFIG_DIR="$ROOT/.stellar"           # absolute: relative config dirs break tx sign
mkdir -p "$CONFIG_DIR"; chmod 700 "$CONFIG_DIR" 2>/dev/null || true
if [ -n "${STELLAR_RPC_URL:-}" ]; then
  NETARGS=(--rpc-url "$STELLAR_RPC_URL" --network-passphrase "$PASSPHRASE" --config-dir "$CONFIG_DIR")
else
  NETARGS=(--network testnet --config-dir "$CONFIG_DIR")
fi
HORIZON="https://horizon-testnet.stellar.org"
PREFIX="${AGENTLEASH_PREFIX:-agentleash-demo-$(date +%s)}"
WRITE_CONFIG="${WRITE_CONFIG:-1}"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
TXS_FILE="$TMP/txs.json"; echo '[]' > "$TXS_FILE"

say()  { printf '\n=== %s ===\n' "$*"; }
clean() { grep -viE "dotenv|config.toml|local config|migrate|^  \+" "$1" | sed '/^$/d'; }
hashof() { grep -oE 'Signing transaction: [0-9a-f]{64}' "$1" | grep -oE '[0-9a-f]{64}' | tail -1; }
record() { # label hash status note
  python3 - "$TXS_FILE" "$1" "$2" "$3" "${4:-}" <<'PY'
import json,sys
f,label,h,status,note=sys.argv[1:6]
txs=json.load(open(f)); e={"label":label,"hash":h,"status":status}
if note: e["note"]=note
txs.append(e); json.dump(txs,open(f,'w'),indent=2)
PY
  echo "  tx: https://stellar.expert/explorer/testnet/tx/$2  [$3]"
}
balance() { curl -s "$HORIZON/accounts/$1" | python3 -c '
import sys,json
try:
  d=json.load(sys.stdin); print([b["balance"] for b in d["balances"] if b["asset_type"]=="native"][0])
except Exception: print("")'; }

# --- 1. accounts -------------------------------------------------------------
say "Creating testnet accounts (prefix: $PREFIX)"
declare -A ADDR
for role in owner agent merchant attacker; do
  name="$PREFIX-$role"
  if [ ! -f "$CONFIG_DIR/identity/$name.toml" ]; then
    stellar keys generate "$name" --network testnet --config-dir "$CONFIG_DIR" >/dev/null 2>"$TMP/gen.err" \
      || { clean "$TMP/gen.err"; echo "key generation failed for $role" >&2; exit 1; }
  fi
  ADDR[$role]="$(stellar keys public-key "$name" --config-dir "$CONFIG_DIR" 2>/dev/null)"
  if [ -z "$(balance "${ADDR[$role]}")" ]; then
    echo "Funding $role via Friendbot..."
    curl -s "https://friendbot.stellar.org/?addr=${ADDR[$role]}" >/dev/null
    for i in $(seq 1 15); do [ -n "$(balance "${ADDR[$role]}")" ] && break; sleep 2; done
  fi
  echo "$role: ${ADDR[$role]}  balance: $(balance "${ADDR[$role]}") XLM"
  [ -n "$(balance "${ADDR[$role]}")" ] || { echo "Friendbot funding failed for $role" >&2; exit 1; }
done
OWNER="${ADDR[owner]}"; AGENT="${ADDR[agent]}"; MERCHANT="${ADDR[merchant]}"; ATTACKER="${ADDR[attacker]}"
MERCHANT_BEFORE="$(balance "$MERCHANT")"
SAC="$(env -u STELLAR_RPC_URL stellar contract id asset --asset native --network testnet 2>/dev/null)"
[ -n "$SAC" ] || { echo "Could not resolve native XLM SAC id" >&2; exit 1; }
echo "Native XLM SAC (testnet): $SAC"

# --- 2. deploy + initialize --------------------------------------------------
WASM="target/wasm32v1-none/release/agentleash.wasm"
if [ ! -f "$WASM" ]; then
  say "Building contract WASM"
  stellar contract build || exit 1
fi
say "Deploying AgentLeash to testnet"
CID="$(stellar contract deploy --wasm "$WASM" --optimize=false \
  --source-account "$PREFIX-owner" "${NETARGS[@]}" 2>"$TMP/deploy.err")"
[ -n "$CID" ] || { clean "$TMP/deploy.err"; echo "deploy failed" >&2; exit 1; }
clean "$TMP/deploy.err" | grep -E "Deploying|Deployed" || true
echo "Contract: $CID"
record "Deploy AgentLeash contract to testnet" "$(hashof "$TMP/deploy.err")" "Confirmed"

invoke() { # label status source fn args...
  local label="$1" status="$2" src="$3"; shift 3
  say "$label"
  stellar contract invoke --id "$CID" --source-account "$src" "${NETARGS[@]}" -- "$@" \
    >"$TMP/out" 2>"$TMP/err"
  local rc=$? h; h="$(hashof "$TMP/err")"
  echo "  result: $(cat "$TMP/out")"
  if [ $rc -ne 0 ] || [ -z "$h" ]; then clean "$TMP/err"; echo "FAILED: $label" >&2; exit 1; fi
  record "$label" "$h" "$status"
  LAST_HASH="$h"
}
# Initialize immediately: whoever initializes first becomes owner.
invoke "Owner initializes vault (owner + native XLM SAC)" Confirmed "$PREFIX-owner" \
  initialize --owner "$OWNER" --token "$SAC"

# --- 3. scenario -------------------------------------------------------------
invoke "Owner deposits 100 XLM into the vault" Paid "$PREFIX-owner" \
  deposit --from "$OWNER" --amount 1000000000
EXPIRES=$(( $(date +%s) + 604800 ))
invoke "Owner sets agent leash: 10 XLM/tx, 25 XLM/hour, expires in 7 days" Confirmed "$PREFIX-owner" \
  set_agent --agent "$AGENT" --per_tx_limit 100000000 --period_limit 250000000 \
  --period_secs 3600 --expires_at "$EXPIRES"
invoke "Owner allowlists the merchant for the agent" Confirmed "$PREFIX-owner" \
  set_allowlist --agent "$AGENT" --merchant "$MERCHANT" --allowed true
invoke "Agent pays merchant 4 XLM (within policy)" Paid "$PREFIX-agent" \
  agent_pay --agent "$AGENT" --merchant "$MERCHANT" --amount 40000000
PAY4_HASH="$LAST_HASH"

# The Stellar CLI refuses to submit a transaction whose simulation fails, so a
# reverting call cannot be sent with `contract invoke` (not even --send=yes).
# Instead we clone the successful agent_pay envelope (same footprint/auth),
# edit the one field that makes it revert, re-sign as the agent, and submit
# that. The host then executes it for real and it traps on-chain.
revert_pay() { # label mode expected_error_code note
  local label="$1" mode="$2" code="$3" note="$4"
  say "$label"
  stellar tx fetch --hash "$PAY4_HASH" --output xdr "${NETARGS[@]}" >"$TMP/base.xdr" 2>/dev/null \
    || { echo "tx fetch failed" >&2; exit 1; }
  stellar tx decode "$(cat "$TMP/base.xdr")" 2>/dev/null >"$TMP/base.json"
  local seq; seq=$(curl -s "$HORIZON/accounts/$AGENT" | python3 -c 'import sys,json;print(int(json.load(sys.stdin)["sequence"])+1)')
  python3 - "$TMP/base.json" "$TMP/edited.json" "$mode" "$MERCHANT" "$ATTACKER" "$seq" <<'PY'
import json,sys
src,dst,mode,merchant,attacker,seq=sys.argv[1:7]
raw=open(src).read()
if mode=="attacker": raw=raw.replace(merchant,attacker)  # args+auth+footprint keys
d=json.loads(raw)
if mode=="revoked":  # 4 XLM -> 1 XLM in invoke args and auth root invocation
    op=d['tx']['tx']['operations'][0]['body']['invoke_host_function']
    op['host_function']['invoke_contract']['args'][2]={'i128':'10000000'}
    op['auth'][0]['root_invocation']['function']['contract_fn']['args'][2]={'i128':'10000000'}
d['tx']['tx']['seq_num']=seq
d['tx']['signatures']=[]
open(dst,'w').write(json.dumps(d))
PY
  stellar tx encode "$TMP/edited.json" 2>/dev/null >"$TMP/edited.xdr"
  stellar tx sign "$(cat "$TMP/edited.xdr")" --sign-with-key "$PREFIX-agent" "${NETARGS[@]}" \
    >"$TMP/signed.xdr" 2>"$TMP/sign.err" || { clean "$TMP/sign.err"; echo "sign failed" >&2; exit 1; }
  local h; h="$(hashof "$TMP/sign.err")"
  stellar tx send "$(cat "$TMP/signed.xdr")" "${NETARGS[@]}" >"$TMP/send.out" 2>"$TMP/send.err"
  echo "  submitted (send exit=$?; nonzero is expected for a failed tx)"
  local ok=""
  for i in $(seq 1 15); do
    ok=$(curl -s "$HORIZON/transactions/$h" | python3 -c 'import sys,json;print(json.load(sys.stdin).get("successful"))' 2>/dev/null)
    [ "$ok" = "False" ] && break; sleep 3
  done
  [ "$ok" = "False" ] || { echo "expected on-chain failure, Horizon says successful=$ok" >&2; exit 1; }
  stellar tx fetch events --hash "$h" "${NETARGS[@]}" 2>/dev/null | python3 -c "
import sys,json
d=json.load(sys.stdin)
errs=[t[1]['error']['contract'] for e in d['diagnostic_events']
      for t in [e['event']['body']['v0']['topics']]
      if t and t[0].get('symbol')=='error']
print('  on-chain contract error code:', errs)
assert $code in errs, 'expected error #$code'"
  record "$label" "$h" "Reverted" "$note"
}

revert_pay "Agent tries to pay attacker 4 XLM (prompt injection, not allowlisted)" \
  attacker 10 "Contract error #10 MerchantNotAllowed; no funds moved"

invoke "Agent requests 15 XLM to merchant (over per-tx limit)" Pending "$PREFIX-agent" \
  agent_pay --agent "$AGENT" --merchant "$MERCHANT" --amount 150000000
echo "  merchant balance while pending: $(balance "$MERCHANT") XLM (unchanged by the request)"
invoke "Owner approves request 0 — merchant receives 15 XLM" Approved "$PREFIX-owner" \
  approve_request --id 0
invoke "Owner revokes the agent" Confirmed "$PREFIX-owner" \
  revoke_agent --agent "$AGENT"
revert_pay "Revoked agent tries to pay merchant 1 XLM" \
  revoked 8 "Contract error #8 AgentRevoked; no funds moved"

# --- 4. verify ---------------------------------------------------------------
say "Verifying final state"
view() { stellar contract invoke --id "$CID" --source-account "$PREFIX-owner" "${NETARGS[@]}" \
  --send=no -- "$@" 2>/dev/null; }
echo "vault_balance:    $(view vault_balance) stroops (expect 810000000 = 81 XLM)"
echo "spent_in_period:  $(view spent_in_period --agent "$AGENT") stroops (expect 190000000 = 19 XLM)"
echo "get_request(0):   $(view get_request --id 0)  (status 1 = Approved)"
echo "allowlisted merchant: $(view is_allowlisted --agent "$AGENT" --merchant "$MERCHANT") (expect true)"
echo "allowlisted attacker: $(view is_allowlisted --agent "$AGENT" --merchant "$ATTACKER") (expect false)"
echo "merchant balance: $MERCHANT_BEFORE -> $(balance "$MERCHANT") XLM (expect +19)"
echo "attacker balance: $(balance "$ATTACKER") XLM (unchanged)"

# --- 5. outputs ----------------------------------------------------------------
if [ "$WRITE_CONFIG" = "1" ]; then
  python3 - "$ROOT" "$CID" "$SAC" "$OWNER" "$AGENT" "$MERCHANT" "$ATTACKER" "$TXS_FILE" <<'PY'
import json,sys
root,cid,sac,owner,agent,merchant,attacker,txs_file=sys.argv[1:9]
txs=json.load(open(txs_file))
cfg=json.load(open(f"{root}/frontend/config.json"))
cfg.update(contractId=cid,owner=owner,agent=agent,merchant=merchant,attacker=attacker)
json.dump(cfg,open(f"{root}/frontend/config.json",'w'),indent=2)
json.dump(txs,open(f"{root}/frontend/demo-txs.json",'w'),indent=2)
dep={"contractId":cid,"tokenSac":sac,"owner":owner,"agent":agent,"merchant":merchant,
     "attacker":attacker,"network":"testnet",
     "txs":[{"label":t["label"],"hash":t["hash"],"status":t["status"]} for t in txs]}
json.dump(dep,open(f"{root}/deployment.json",'w'),indent=2)
print("\nWrote frontend/config.json, frontend/demo-txs.json, deployment.json")
PY
else
  echo; echo "WRITE_CONFIG=0: frontend config / deployment.json left untouched."
  echo "Transactions from this run:"; cat "$TXS_FILE"
fi
say "Demo complete — contract $CID (testnet)"
echo "Dashboard: cd frontend && ./serve.sh"
