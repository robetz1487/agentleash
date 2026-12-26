/* AgentLeash — read-only demo dashboard (Stellar testnet).
 *
 * Technical choice: raw Soroban JSON-RPC + a minimal hand-written XDR codec,
 * zero dependencies and no build step. Rationale: the demo must run from a
 * plain static file server in front of judges; a CDN SDK is one more thing
 * that can fail (offline venue, CDN outage, version drift), while the read
 * surface we need is tiny — simulateTransaction for view functions plus
 * Horizon REST for account balances. The codec below only encodes the
 * argument types the views take (Address, u32, u64) and decodes ScVal
 * results generically (bool / ints / i128 / symbol / string / vec / map /
 * address), so it does not depend on exact struct field names in the
 * contract: policy and request structs are rendered from whatever fields
 * come back, with friendly labels for known names.
 *
 * This page NEVER signs or submits anything. simulateTransaction is a
 * read-only dry run; the "source account" in the simulated envelope is just
 * the public owner address from config.json and needs no secret key.
 */
"use strict";

/* ------------------------------------------------------------------ */
/* StrKey (base32 + version byte + CRC16-XModem)                       */
/* ------------------------------------------------------------------ */
const B32 = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const B32_REV = Object.fromEntries([...B32].map((c, i) => [c, i]));

function base32Decode(str) {
  const clean = str.replace(/=+$/, "").toUpperCase();
  const out = [];
  let bits = 0, acc = 0;
  for (const ch of clean) {
    const v = B32_REV[ch];
    if (v === undefined) throw new Error("invalid base32 character: " + ch);
    acc = (acc << 5) | v;
    bits += 5;
    if (bits >= 8) { bits -= 8; out.push((acc >> bits) & 0xff); }
  }
  return Uint8Array.from(out);
}

function base32Encode(bytes) {
  let out = "", bits = 0, acc = 0;
  for (const b of bytes) {
    acc = (acc << 8) | b;
    bits += 8;
    while (bits >= 5) { bits -= 5; out += B32[(acc >> bits) & 31]; }
  }
  if (bits > 0) out += B32[(acc << (5 - bits)) & 31];
  return out;
}

function crc16(bytes) {
  let crc = 0;
  for (const b of bytes) {
    crc ^= b << 8;
    for (let i = 0; i < 8; i++) crc = (crc & 0x8000) ? ((crc << 1) ^ 0x1021) : (crc << 1);
    crc &= 0xffff;
  }
  return crc;
}

const VERSION_ACCOUNT = 6 << 3;   // 'G...'
const VERSION_CONTRACT = 2 << 3;  // 'C...'

/* Returns { version, payload: Uint8Array(32) } or throws. */
function strkeyDecode(str) {
  if (typeof str !== "string") throw new Error("not a string");
  const raw = base32Decode(str.trim());
  if (raw.length !== 35) throw new Error("bad strkey length");
  const body = raw.slice(0, 33);
  const given = raw[33] | (raw[34] << 8); // little-endian
  if (crc16(body) !== given) throw new Error("bad strkey checksum");
  return { version: body[0], payload: body.slice(1) };
}

function strkeyEncode(version, payload) {
  const body = new Uint8Array(33);
  body[0] = version;
  body.set(payload, 1);
  const crc = crc16(body);
  const raw = new Uint8Array(35);
  raw.set(body, 0);
  raw[33] = crc & 0xff;
  raw[34] = (crc >> 8) & 0xff;
  return base32Encode(raw);
}

function isValidStrkey(str, version) {
  try {
    const d = strkeyDecode(str);
    return version === undefined || d.version === version;
  } catch { return false; }
}

/* ------------------------------------------------------------------ */
/* Minimal XDR writer / reader                                         */
/* ------------------------------------------------------------------ */
class XdrWriter {
  constructor() { this.bytes = []; }
  u32(n) {
    const v = n >>> 0;
    this.bytes.push((v >>> 24) & 255, (v >>> 16) & 255, (v >>> 8) & 255, v & 255);
    return this;
  }
  i32(n) { return this.u32(n); }
  u64(big) {
    let v = BigInt(big);
    const tmp = new Array(8);
    for (let i = 7; i >= 0; i--) { tmp[i] = Number(v & 255n); v >>= 8n; }
    this.bytes.push(...tmp);
    return this;
  }
  raw(u8) { for (const b of u8) this.bytes.push(b); return this; }
  /* XDR variable-length opaque / string: length + bytes + zero padding to 4 */
  varOpaque(u8) {
    this.u32(u8.length);
    this.raw(u8);
    const pad = (4 - (u8.length % 4)) % 4;
    for (let i = 0; i < pad; i++) this.bytes.push(0);
    return this;
  }
  str(s) { return this.varOpaque(new TextEncoder().encode(s)); }
  toUint8() { return Uint8Array.from(this.bytes); }
}

class XdrReader {
  constructor(u8) { this.b = u8; this.pos = 0; }
  take(n) {
    if (this.pos + n > this.b.length) throw new Error("XDR underflow");
    const s = this.b.slice(this.pos, this.pos + n);
    this.pos += n;
    return s;
  }
  u32() { const s = this.take(4); return ((s[0] << 24) | (s[1] << 16) | (s[2] << 8) | s[3]) >>> 0; }
  i32() { return this.u32() | 0; }
  u64() { let v = 0n; for (const b of this.take(8)) v = (v << 8n) | BigInt(b); return v; }
  i64() { const v = this.u64(); return v >= (1n << 63n) ? v - (1n << 64n) : v; }
  varOpaque() {
    const len = this.u32();
    const data = this.take(len);
    const pad = (4 - (len % 4)) % 4;
    this.take(pad);
    return data;
  }
  str() { return new TextDecoder().decode(this.varOpaque()); }
}

function bytesToBase64(u8) {
  let s = "";
  for (let i = 0; i < u8.length; i += 0x8000) {
    s += String.fromCharCode(...u8.subarray(i, i + 0x8000));
  }
  return btoa(s);
}
function base64ToBytes(b64) {
  const s = atob(b64);
  const u8 = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) u8[i] = s.charCodeAt(i);
  return u8;
}

/* ------------------------------------------------------------------ */
/* ScVal encode (only the argument types the views need)               */
/* ------------------------------------------------------------------ */
const SCV = { BOOL: 0, VOID: 1, ERROR: 2, U32: 3, I32: 4, U64: 5, I64: 6,
  TIMEPOINT: 7, DURATION: 8, U128: 9, I128: 10, U256: 11, I256: 12,
  BYTES: 13, STRING: 14, SYMBOL: 15, VEC: 16, MAP: 17, ADDRESS: 18 };

function writeScAddress(w, strkey) {
  const { version, payload } = strkeyDecode(strkey);
  if (version === VERSION_ACCOUNT) {
    w.u32(0);        // SC_ADDRESS_TYPE_ACCOUNT
    w.u32(0);        // PUBLIC_KEY_TYPE_ED25519
    w.raw(payload);
  } else if (version === VERSION_CONTRACT) {
    w.u32(1);        // SC_ADDRESS_TYPE_CONTRACT
    w.raw(payload);
  } else {
    throw new Error("unsupported address version byte: " + version);
  }
}

const scVal = {
  address(strkey) { const w = new XdrWriter(); w.u32(SCV.ADDRESS); writeScAddress(w, strkey); return w; },
  u32(n) { const w = new XdrWriter(); w.u32(SCV.U32); w.u32(n); return w; },
  u64(n) { const w = new XdrWriter(); w.u32(SCV.U64); w.u64(BigInt(n)); return w; },
  bool(b) { const w = new XdrWriter(); w.u32(SCV.BOOL); w.u32(b ? 1 : 0); return w; },
  symbol(s) { const w = new XdrWriter(); w.u32(SCV.SYMBOL); w.str(s); return w; },
};

/* ------------------------------------------------------------------ */
/* ScVal decode (generic — struct field names are not assumed)         */
/* Soroban encodings: Option<T> = Void | T;  unit enum = Vec[Symbol]; */
/* tuple enum = Vec[Symbol, ...];  struct = Map{Symbol: value}.        */
/* ------------------------------------------------------------------ */
function readScAddress(r) {
  const type = r.u32();
  if (type === 0) {           // account
    const keyType = r.u32();
    if (keyType !== 0) throw new Error("unsupported account key type " + keyType);
    return strkeyEncode(VERSION_ACCOUNT, r.take(32));
  }
  if (type === 1) return strkeyEncode(VERSION_CONTRACT, r.take(32));
  if (type === 2) {           // muxed account: u64 id + ed25519 key
    r.u64();
    return strkeyEncode(VERSION_ACCOUNT, r.take(32));
  }
  if (type === 3) return "claimable-balance:" + [...r.take(36)].map(b => b.toString(16).padStart(2, "0")).join("");
  if (type === 4) return "liquidity-pool:" + [...r.take(32)].map(b => b.toString(16).padStart(2, "0")).join("");
  throw new Error("unsupported ScAddress type " + type);
}

function readI128(r) {
  const hi = r.i64(), lo = r.u64();
  return (hi << 64n) | lo;
}
function readU256(r) {
  let v = 0n;
  for (let i = 0; i < 4; i++) v = (v << 64n) | r.u64();
  return v;
}

function decodeScVal(r) {
  const type = r.u32();
  switch (type) {
    case SCV.BOOL: return r.u32() !== 0;
    case SCV.VOID: return null;
    case SCV.ERROR: {
      const errType = r.u32();
      const code = r.u32();
      return { __error: true, errType, code };
    }
    case SCV.U32: return r.u32();
    case SCV.I32: return r.i32();
    case SCV.U64: case SCV.TIMEPOINT: case SCV.DURATION: return r.u64();
    case SCV.I64: return r.i64();
    case SCV.U128: { const hi = r.u64(), lo = r.u64(); return (hi << 64n) | lo; }
    case SCV.I128: return readI128(r);
    case SCV.U256: return readU256(r);
    case SCV.I256: {
      const v = readU256(r);
      return v >= (1n << 255n) ? v - (1n << 256n) : v;
    }
    case SCV.BYTES: return "0x" + [...r.varOpaque()].map(b => b.toString(16).padStart(2, "0")).join("");
    case SCV.STRING: case SCV.SYMBOL: return r.str();
    case SCV.VEC: {
      const present = r.u32();
      if (!present) return null;
      const len = r.u32();
      const arr = [];
      for (let i = 0; i < len; i++) arr.push(decodeScVal(r));
      return arr;
    }
    case SCV.MAP: {
      const present = r.u32();
      if (!present) return null;
      const len = r.u32();
      const obj = {};
      const pairs = [];
      let allStringKeys = true;
      for (let i = 0; i < len; i++) {
        const k = decodeScVal(r);
        const v = decodeScVal(r);
        pairs.push([k, v]);
        if (typeof k === "string") obj[k] = v; else allStringKeys = false;
      }
      return allStringKeys ? obj : pairs;
    }
    case SCV.ADDRESS: return readScAddress(r);
    default: throw new Error("unsupported ScVal type " + type);
  }
}

function decodeScValBase64(b64) {
  return decodeScVal(new XdrReader(base64ToBytes(b64)));
}

/* ------------------------------------------------------------------ */
/* Build an unsigned InvokeHostFunction envelope for simulation only   */
/* ------------------------------------------------------------------ */
function buildSimTxBase64(sourceAccount, contractId, fnName, argWriters) {
  const src = strkeyDecode(sourceAccount);
  if (src.version !== VERSION_ACCOUNT) throw new Error("simulation source must be a G... account");
  const w = new XdrWriter();
  w.u32(2);                    // ENVELOPE_TYPE_TX
  // Transaction
  w.u32(0);                    // sourceAccount: KEY_TYPE_ED25519 (MuxedAccount)
  w.raw(src.payload);
  w.u32(100);                  // fee (stroops; never actually charged in simulation)
  w.u64(0n);                   // seqNum (simulation does not consume it)
  w.u32(0);                    // cond: PRECOND_NONE
  w.u32(0);                    // memo: MEMO_NONE
  w.u32(1);                    // operations: 1
  w.u32(0);                    // op sourceAccount: absent
  w.u32(24);                   // OperationBody: INVOKE_HOST_FUNCTION
  w.u32(0);                    // HostFunction: HOST_FUNCTION_TYPE_INVOKE_CONTRACT
  writeScAddress(w, contractId);
  w.str(fnName);               // functionName: ScSymbol
  w.u32(argWriters.length);    // args: Vec<ScVal>
  for (const a of argWriters) w.raw(a.toUint8());
  w.u32(0);                    // auth: empty (view functions need no auth)
  w.u32(0);                    // Transaction ext: v0
  w.u32(0);                    // signatures: none — read-only simulation
  return bytesToBase64(w.toUint8());
}

/* ------------------------------------------------------------------ */
/* Soroban RPC + Horizon (read-only)                                   */
/* ------------------------------------------------------------------ */
let rpcSeq = 0;
async function rpcCall(rpcUrl, method, params) {
  const res = await fetch(rpcUrl, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: ++rpcSeq, method, params }),
  });
  if (!res.ok) throw new Error("RPC HTTP " + res.status);
  const json = await res.json();
  if (json.error) throw new Error("RPC error: " + (json.error.message || JSON.stringify(json.error)));
  return json.result;
}

/* Simulate one view call. Returns { value, latestLedger }.
   Throws with the host error string when the contract call itself fails
   (e.g. view panics / argument type mismatch). */
async function simulateView(cfg, contractId, fnName, argWriters) {
  const tx = buildSimTxBase64(cfg.owner, contractId, fnName, argWriters);
  const result = await rpcCall(cfg.rpcUrl, "simulateTransaction", { transaction: tx });
  if (result.error) throw new Error(String(result.error));
  const first = result.results && result.results[0];
  if (!first || !first.xdr) throw new Error("simulateTransaction returned no result");
  return { value: decodeScValBase64(first.xdr), latestLedger: result.latestLedger };
}

async function horizonXlmBalance(cfg, account) {
  const res = await fetch(cfg.horizonUrl.replace(/\/$/, "") + "/accounts/" + account);
  if (res.status === 404) return null; // account not funded / does not exist yet
  if (!res.ok) throw new Error("Horizon HTTP " + res.status);
  const json = await res.json();
  const native = (json.balances || []).find(b => b.asset_type === "native");
  return native ? native.balance : null; // decimal string, already in XLM
}

/* ------------------------------------------------------------------ */
/* Formatting helpers                                                  */
/* ------------------------------------------------------------------ */
const STROOPS_PER_XLM = 10000000n;

function formatXlm(stroops) {
  if (stroops === null || stroops === undefined) return "—";
  let v = BigInt(stroops);
  const neg = v < 0n;
  if (neg) v = -v;
  const whole = v / STROOPS_PER_XLM;
  const frac = (v % STROOPS_PER_XLM).toString().padStart(7, "0").replace(/0+$/, "");
  const wholeStr = whole.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  return (neg ? "-" : "") + wholeStr + (frac ? "." + frac : "") + " XLM";
}

function shortAddr(a) {
  if (!a || typeof a !== "string" || a.length < 12) return a || "—";
  return a.slice(0, 6) + "…" + a.slice(-6);
}

function formatTimestamp(sec) {
  const n = Number(sec);
  if (!Number.isFinite(n) || n <= 0) return "—";
  return new Date(n * 1000).toLocaleString(undefined, {
    year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
  });
}

function formatDuration(sec) {
  const n = Number(sec);
  if (!Number.isFinite(n)) return "—";
  if (n % 86400 === 0) return (n / 86400) + (n === 86400 ? " day" : " days");
  if (n % 3600 === 0) return (n / 3600) + (n === 3600 ? " hour" : " hours");
  if (n % 60 === 0) return (n / 60) + " min";
  return n + " s";
}

/* Enum values arrive as Vec[Symbol, ...] or a bare Symbol. */
function enumName(v) {
  if (typeof v === "string") return v;
  if (Array.isArray(v) && typeof v[0] === "string") return v[0];
  return null;
}

function statusClass(status) {
  const s = String(status || "").toLowerCase();
  if (["paid", "approved", "success", "succeeded", "completed", "executed"].includes(s)) return "ok";
  if (["pending", "awaiting_approval", "awaitingapproval"].includes(s)) return "warn";
  if (["rejected", "reverted", "failed", "denied", "blocked", "revoked", "expired"].includes(s)) return "bad";
  return "neutral";
}

/* Field-name aliases: the dashboard tolerates naming differences between
   this slice and the contract slice; unknown fields are still rendered. */
const POLICY_ALIASES = {
  perTxLimit: ["per_tx_limit", "max_per_tx", "tx_limit", "limit_per_tx", "per_transaction_limit", "max_amount_per_tx", "single_tx_limit"],
  periodLimit: ["period_limit", "max_per_period", "limit_per_period", "period_cap", "window_limit", "daily_limit"],
  periodSeconds: ["period_seconds", "period_duration", "window_seconds", "period_length", "period", "window"],
  approvalThreshold: ["approval_threshold", "owner_approval_threshold", "require_approval_above", "threshold", "large_payment_threshold"],
  expiry: ["expiry", "expires_at", "expiration", "valid_until", "expiry_timestamp", "expires"],
};
const REQUEST_ALIASES = {
  agent: ["agent"],
  merchant: ["merchant", "to", "recipient", "destination", "payee"],
  amount: ["amount", "value"],
  status: ["status", "state"],
  createdAt: ["created_at", "created", "timestamp", "requested_at"],
};

function pickField(obj, aliases) {
  if (!obj || typeof obj !== "object" || Array.isArray(obj)) return { key: null, value: undefined };
  for (const k of aliases) if (k in obj) return { key: k, value: obj[k] };
  return { key: null, value: undefined };
}

/* Heuristic rendering for any struct field we do not specifically know. */
function renderFieldValue(key, value) {
  if (value === null || value === undefined) return "—";
  if (typeof value === "boolean") return value ? "Yes" : "No";
  const k = String(key).toLowerCase();
  if (typeof value === "bigint" || typeof value === "number") {
    if (/(limit|amount|threshold|spent|balance|cap|value)/.test(k)) return formatXlm(value);
    if (/(expir|_at|time|deadline|until)/.test(k)) return formatTimestamp(value);
    if (/(period|window|duration|seconds)/.test(k)) return formatDuration(value);
    return String(value);
  }
  if (typeof value === "string") {
    if (isValidStrkey(value)) return shortAddr(value);
    return value;
  }
  const en = enumName(value);
  if (en) return en;
  return JSON.stringify(value, (_, v) => (typeof v === "bigint" ? v.toString() : v));
}

function prettyLabel(key) {
  return String(key).replace(/_/g, " ").replace(/\b\w/g, c => c.toUpperCase());
}

/* Node export for offline/live codec tests; ignored in the browser. */
if (typeof module !== "undefined" && module.exports) {
  module.exports = {
    base32Decode, base32Encode, strkeyDecode, strkeyEncode, isValidStrkey,
    scVal, decodeScValBase64, buildSimTxBase64, simulateView, rpcCall,
    horizonXlmBalance, formatXlm, enumName, statusClass,
    VERSION_ACCOUNT, VERSION_CONTRACT,
  };
}

/* ------------------------------------------------------------------ */
/* Dashboard UI (browser only)                                         */
/* ------------------------------------------------------------------ */
if (typeof document !== "undefined") {
  const $ = id => document.getElementById(id);
  const PLACEHOLDER = "PENDING_DEPLOY";
  let cfg = null;
  let autoTimer = null;
  let requestIdType = "u64"; // remembered after first successful get_request

  function esc(s) {
    return String(s).replace(/[&<>"']/g, c =>
      ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  }

  function addrLink(addr, label) {
    if (!addr || !isValidStrkey(addr)) return esc(label || addr || "—");
    const kind = strkeyDecode(addr).version === VERSION_CONTRACT ? "contract" : "account";
    return `<a class="addr" href="${esc(cfg.explorerBase)}/${kind}/${esc(addr)}" target="_blank" rel="noopener" title="${esc(addr)}">${esc(label || shortAddr(addr))}</a>`;
  }

  function chip(text, cls) {
    return `<span class="chip chip-${cls}">${esc(text)}</span>`;
  }

  function row(label, valueHtml, sub) {
    return `<div class="row"><span class="row-label">${esc(label)}</span>` +
      `<span class="row-value">${valueHtml}${sub ? `<span class="row-sub">${esc(sub)}</span>` : ""}</span></div>`;
  }

  function setCard(id, html) { $(id).innerHTML = html; }

  function configProblems(c) {
    const problems = [];
    const need = [
      ["contractId", VERSION_CONTRACT, "AgentLeash contract ID (C…)"],
      ["owner", VERSION_ACCOUNT, "owner account (G…)"],
      ["agent", VERSION_ACCOUNT, "AI agent account (G…)"],
      ["merchant", VERSION_ACCOUNT, "merchant account (G…)"],
      ["attacker", VERSION_ACCOUNT, "attacker / non-allowlisted account (G…)"],
    ];
    for (const [field, version, label] of need) {
      const v = c[field];
      if (!v || v === PLACEHOLDER) problems.push({ field, label, reason: "still " + PLACEHOLDER });
      else if (!isValidStrkey(v, version)) problems.push({ field, label, reason: "not a valid " + (version === VERSION_CONTRACT ? "C…" : "G…") + " address" });
    }
    return problems;
  }

  const usable = (c, field, version) => isValidStrkey(c[field], version);

  async function loadJson(path, fallback) {
    try {
      const res = await fetch(path, { cache: "no-store" });
      if (!res.ok) return fallback;
      return await res.json();
    } catch { return fallback; }
  }

  function renderDemoTxs(txs) {
    const list = Array.isArray(txs) ? txs : (txs && Array.isArray(txs.transactions) ? txs.transactions : []);
    if (!list.length) {
      setCard("demo-txs-body",
        `<p class="muted">No demo transactions recorded yet. The deploy/demo script fills
         <code>demo-txs.json</code> with <code>{label, hash, status}</code> entries and they
         will appear here with explorer links.</p>`);
      return;
    }
    setCard("demo-txs-body", list.map(tx => {
      const status = tx.status || "—";
      const hash = typeof tx.hash === "string" ? tx.hash.trim() : "";
      const link = /^[0-9a-fA-F]{64}$/.test(hash)
        ? `<a class="addr" href="${esc(cfg.explorerBase)}/tx/${esc(hash.toLowerCase())}" target="_blank" rel="noopener" title="${esc(hash)}">${esc(hash.slice(0, 10))}…${esc(hash.slice(-6))} ↗</a>`
        : `<span class="muted">no hash</span>`;
      return `<div class="tx-row">
        <div class="tx-main"><span class="tx-label">${esc(tx.label || "Transaction")}</span>
        ${tx.note ? `<span class="row-sub">${esc(tx.note)}</span>` : ""}</div>
        ${chip(status, statusClass(status))}${link}</div>`;
    }).join(""));
  }

  function renderPolicy(policy, spent) {
    if (policy === null || policy === undefined) {
      setCard("policy-body", `<p class="muted">No active policy for this agent — it has not been
        granted spending rights, or its rights were <strong>revoked</strong> by the owner.</p>` +
        row("Spent in current period", esc(formatXlm(spent))));
      return;
    }
    if (typeof policy !== "object" || Array.isArray(policy)) {
      setCard("policy-body", `<p class="muted">Unexpected policy shape:</p><pre>${esc(renderFieldValue("policy", policy))}</pre>`);
      return;
    }
    const used = new Set();
    const grab = aliases => {
      const { key, value } = pickField(policy, aliases);
      if (key) used.add(key);
      return value;
    };
    const perTx = grab(POLICY_ALIASES.perTxLimit);
    const periodLimit = grab(POLICY_ALIASES.periodLimit);
    const periodSeconds = grab(POLICY_ALIASES.periodSeconds);
    const threshold = grab(POLICY_ALIASES.approvalThreshold);
    const expiry = grab(POLICY_ALIASES.expiry);

    let html = "";
    if (perTx !== undefined) html += row("Limit per transaction", esc(formatXlm(perTx)), perTx + " stroops");
    if (periodLimit !== undefined) {
      html += row("Limit per period" + (periodSeconds !== undefined ? " (" + formatDuration(periodSeconds) + ")" : ""),
        esc(formatXlm(periodLimit)), periodLimit + " stroops");
      if (spent !== null && spent !== undefined && BigInt(periodLimit) > 0n) {
        const pct = Math.min(100, Number((BigInt(spent) * 10000n) / BigInt(periodLimit)) / 100);
        html += `<div class="meter" role="img" aria-label="${pct}% of period limit spent">
          <div class="meter-fill" style="width:${pct}%"></div></div>`;
      }
    } else if (periodSeconds !== undefined) {
      html += row("Period length", esc(formatDuration(periodSeconds)));
    }
    html += row("Spent in current period", esc(formatXlm(spent)),
      spent !== null && spent !== undefined ? spent + " stroops" : "");
    if (threshold !== undefined) {
      html += row("Owner approval required above", esc(formatXlm(threshold)), threshold + " stroops");
    }
    if (expiry !== undefined) {
      const expired = Number(expiry) > 0 && Number(expiry) * 1000 < Date.now();
      html += row("Policy expiry", esc(formatTimestamp(expiry)) + " " +
        (expired ? chip("Expired", "bad") : chip("Active", "ok")));
    }
    for (const [k, v] of Object.entries(policy)) {
      if (!used.has(k)) html += row(prettyLabel(k), esc(renderFieldValue(k, v)));
    }
    setCard("policy-body", html);
  }

  function renderRequests(requests) {
    if (!requests.length) {
      setCard("requests-body", `<p class="muted">No payment requests on-chain yet. When the agent
        tries to pay above the approval threshold, the request lands here as
        ${chip("Pending", "warn")} until the owner approves or rejects it.</p>`);
      return;
    }
    const pending = requests.filter(r => statusClass(enumName(pickField(r.req, REQUEST_ALIASES.status).value)) === "warn").length;
    let html = `<p class="muted">${requests.length} request(s) on-chain · ${pending} pending owner approval</p>`;
    html += requests.map(({ id, req }) => {
      if (!req || typeof req !== "object" || Array.isArray(req)) {
        return `<div class="tx-row"><span class="tx-label">#${id}</span><span class="muted">${esc(renderFieldValue("request", req))}</span></div>`;
      }
      const used = new Set();
      const grab = aliases => {
        const { key, value } = pickField(req, aliases);
        if (key) used.add(key);
        return value;
      };
      const status = enumName(grab(REQUEST_ALIASES.status)) || "Unknown";
      const amount = grab(REQUEST_ALIASES.amount);
      const merchant = grab(REQUEST_ALIASES.merchant);
      const agent = grab(REQUEST_ALIASES.agent);
      const created = grab(REQUEST_ALIASES.createdAt);
      let extra = "";
      for (const [k, v] of Object.entries(req)) {
        if (!used.has(k) && k !== "id") extra += row(prettyLabel(k), esc(renderFieldValue(k, v)));
      }
      return `<div class="request">
        <div class="tx-row">
          <span class="tx-label">Request #${id}</span>
          ${amount !== undefined ? `<span class="tx-amount">${esc(formatXlm(amount))}</span>` : ""}
          ${chip(status, statusClass(status))}
        </div>
        ${merchant ? row("To merchant", addrLink(merchant)) : ""}
        ${agent ? row("Requested by agent", addrLink(agent)) : ""}
        ${created !== undefined ? row("Created", esc(formatTimestamp(created))) : ""}
        ${extra}
      </div>`;
    }).join("");
    setCard("requests-body", html);
  }

  async function fetchRequests() {
    const out = [];
    for (let id = 0; id < 20; id++) {
      const arg = () => requestIdType === "u64" ? scVal.u64(id) : scVal.u32(id);
      let res;
      try {
        res = await simulateView(cfg, cfg.contractId, "get_request", [arg()]);
      } catch (e) {
        if (id === 0 && requestIdType === "u64") {
          // Contract may key requests by u32 instead of u64 — retry once.
          requestIdType = "u32";
          res = await simulateView(cfg, cfg.contractId, "get_request", [arg()]);
        } else throw e;
      }
      if (res.value === null || res.value === undefined) break; // None → no more requests
      out.push({ id, req: res.value });
    }
    return out;
  }

  async function refresh() {
    const btn = $("refresh-btn");
    btn.disabled = true;
    btn.textContent = "Refreshing…";
    try {
      cfg = await loadJson("config.json", null);
      if (!cfg) {
        $("banner").hidden = false;
        $("banner").innerHTML = "<strong>config.json could not be loaded.</strong> Serve this folder over HTTP (see README) instead of opening the file directly.";
        return;
      }
      cfg.rpcUrl = cfg.rpcUrl || "https://soroban-testnet.stellar.org";
      cfg.horizonUrl = cfg.horizonUrl || "https://horizon-testnet.stellar.org";
      cfg.explorerBase = (cfg.explorerBase || "https://stellar.expert/explorer/testnet").replace(/\/$/, "");

      const problems = configProblems(cfg);
      const banner = $("banner");
      if (problems.length) {
        banner.hidden = false;
        banner.innerHTML = `<strong>Waiting for deployment.</strong> These <code>config.json</code>
          fields are not filled in yet: ` +
          problems.map(p => `<code>${esc(p.field)}</code> (${esc(p.label)} — ${esc(p.reason)})`).join(", ") +
          `. The dashboard reads live testnet state as soon as they are set; nothing here is mocked.`;
      } else {
        banner.hidden = true;
      }

      renderDemoTxs(await loadJson("demo-txs.json", []));

      const canReadContract = usable(cfg, "contractId", VERSION_CONTRACT) && usable(cfg, "owner", VERSION_ACCOUNT);
      const canReadAgent = canReadContract && usable(cfg, "agent", VERSION_ACCOUNT);

      // Accounts card (Horizon) — works per-account as soon as addresses exist.
      const accounts = [
        ["Owner (holds the keys)", cfg.owner],
        ["AI agent (leashed spender)", cfg.agent],
        ["Merchant (allowlisted)", cfg.merchant],
        ["Attacker (not allowlisted)", cfg.attacker],
      ];
      const accountRows = await Promise.all(accounts.map(async ([label, addr]) => {
        if (!isValidStrkey(addr, VERSION_ACCOUNT)) {
          return row(label, `<span class="muted">not configured</span>`);
        }
        let bal;
        try {
          bal = await horizonXlmBalance(cfg, addr);
        } catch (e) {
          return row(label, addrLink(addr), "Horizon error: " + e.message);
        }
        return row(label, addrLink(addr),
          bal === null ? "account not funded yet" : Number(bal).toLocaleString(undefined, { maximumFractionDigits: 7 }) + " XLM");
      }));
      setCard("accounts-body", accountRows.join(""));

      if (!canReadContract) {
        const waiting = `<p class="muted">Waiting for a deployed contract ID and owner address in <code>config.json</code>.</p>`;
        setCard("vault-body", waiting);
        setCard("policy-body", waiting);
        setCard("allowlist-body", waiting);
        setCard("requests-body", waiting);
        $("meta").textContent = "Testnet · read-only · not configured yet";
        return;
      }

      $("contract-line").innerHTML = "Contract " + addrLink(cfg.contractId, cfg.contractId);

      // Contract views via simulateTransaction (read-only, unsigned).
      const view = (fn, args) => simulateView(cfg, cfg.contractId, fn, args)
        .then(r => ({ ok: true, ...r }))
        .catch(e => ({ ok: false, error: e.message }));

      const [balance, paused, policy, spent, allowMerchant, allowAttacker, requests] = await Promise.all([
        view("vault_balance", []),
        view("is_paused", []),
        canReadAgent ? view("get_policy", [scVal.address(cfg.agent)]) : Promise.resolve(null),
        canReadAgent ? view("spent_in_period", [scVal.address(cfg.agent)]) : Promise.resolve(null),
        canReadAgent && usable(cfg, "merchant", VERSION_ACCOUNT)
          ? view("is_allowlisted", [scVal.address(cfg.agent), scVal.address(cfg.merchant)]) : Promise.resolve(null),
        canReadAgent && usable(cfg, "attacker", VERSION_ACCOUNT)
          ? view("is_allowlisted", [scVal.address(cfg.agent), scVal.address(cfg.attacker)]) : Promise.resolve(null),
        fetchRequests().then(r => ({ ok: true, value: r })).catch(e => ({ ok: false, error: e.message })),
      ]);

      const ledger = [balance, paused, policy].find(r => r && r.latestLedger)?.latestLedger;

      // Vault card
      let vaultHtml = "";
      vaultHtml += balance.ok
        ? row("Vault balance", `<span class="big">${esc(formatXlm(balance.value))}</span>`, balance.value + " stroops")
        : row("Vault balance", chip("read failed", "bad"), balance.error);
      vaultHtml += paused.ok
        ? row("Emergency pause", paused.value ? chip("Paused — agent payments blocked", "bad") : chip("Active", "ok"))
        : row("Emergency pause", chip("read failed", "bad"), paused.error);
      vaultHtml += row("Contract", addrLink(cfg.contractId));
      vaultHtml += row("Owner", addrLink(cfg.owner));
      setCard("vault-body", vaultHtml);

      // Policy card
      if (!canReadAgent) {
        setCard("policy-body", `<p class="muted">Waiting for the agent address in <code>config.json</code>.</p>`);
      } else if (policy && !policy.ok) {
        setCard("policy-body", `<p>${chip("read failed", "bad")}</p><p class="muted">${esc(policy.error)}</p>`);
      } else {
        renderPolicy(policy ? policy.value : null, spent && spent.ok ? spent.value : null);
        if (spent && !spent.ok) {
          $("policy-body").innerHTML += `<p class="muted">spent_in_period read failed: ${esc(spent.error)}</p>`;
        }
      }

      // Allowlist card
      const allowRow = (label, addr, res) => {
        if (!res) return row(label, `<span class="muted">not configured</span>`);
        if (!res.ok) return row(label, chip("read failed", "bad"), res.error);
        return row(label + " " + shortAddr(addr),
          res.value ? chip("Allowlisted — agent may pay", "ok") : chip("Blocked — agent cannot pay", "bad"));
      };
      setCard("allowlist-body",
        allowRow("Merchant", cfg.merchant, allowMerchant) +
        allowRow("Attacker", cfg.attacker, allowAttacker) +
        `<p class="muted">Checked live via <code>is_allowlisted(agent, …)</code>. The agent can only
         ever pay allowlisted merchants, no matter what a prompt injection tells it to do.</p>`);

      // Requests card
      if (requests.ok) renderRequests(requests.value);
      else setCard("requests-body", `<p>${chip("read failed", "bad")}</p><p class="muted">${esc(requests.error)}</p>`);

      $("meta").textContent = "Stellar testnet · read-only simulation · " +
        (ledger ? "ledger " + ledger + " · " : "") +
        "updated " + new Date().toLocaleTimeString();
    } catch (e) {
      $("meta").textContent = "Refresh failed: " + e.message;
    } finally {
      btn.disabled = false;
      btn.textContent = "↻ Refresh";
    }
  }

  function setAutoRefresh(on) {
    if (autoTimer) { clearInterval(autoTimer); autoTimer = null; }
    if (on) autoTimer = setInterval(refresh, 20000);
  }

  document.addEventListener("DOMContentLoaded", () => {
    $("refresh-btn").addEventListener("click", refresh);
    $("auto-refresh").addEventListener("change", e => setAutoRefresh(e.target.checked));
    refresh();
    setAutoRefresh($("auto-refresh").checked);
  });
}
