#![no_std]
//! AgentLeash — a Soroban vault that gives an AI agent a wallet, not your keys.
//!
//! The owner funds the vault once and grants each agent a *leash*: a per-transaction
//! limit, a per-period limit, a merchant allowlist, and an expiry. Payments inside
//! the leash settle immediately on-chain. Payments that exceed either limit do not
//! move funds; they are recorded as pending requests the owner can approve or reject.
//! The owner can revoke an agent or pause the whole vault at any time.
//!
//! Design decisions (documented for reviewers):
//! - Pause scope: `pause()` blocks `agent_pay` and `approve_request` (no
//!   agent-originated outflow while paused). Owner `deposit`/`owner_withdraw`,
//!   `reject_request`, `revoke_agent`, and policy management stay available so the
//!   owner can always recover funds and tighten the leash during an incident.
//! - Approving a pending request counts the amount toward the agent's spent total
//!   for the current period window (starting a fresh window if the old one has
//!   elapsed), so an approval cannot be used to silently double the period budget.
//!   The owner may still approve even if the agent was revoked or has expired:
//!   approval is an explicit owner decision about a payment requested earlier.
//! - Updating an existing agent's policy preserves its spent total and period
//!   window, so re-setting a policy cannot reset the period budget.
//! - `deposit` uses SEP-41 `transfer` (authorized by `from`) rather than
//!   `transfer_from`, so funding the vault is a single transaction with no prior
//!   allowance approval.
//! - The period window starts at the first settled payment after a reset; a
//!   pending (unsettled) request does not start the window.

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype,
    token::TokenClient, Address, Env,
};

/// Ledgers per day at ~5s ledger close time.
const DAY_IN_LEDGERS: u32 = 17_280;
/// Bump storage TTL to ~30 days whenever it drops below ~15 days.
const TTL_THRESHOLD: u32 = 15 * DAY_IN_LEDGERS;
const TTL_EXTEND_TO: u32 = 30 * DAY_IN_LEDGERS;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    AlreadyInitialized = 1,
    NotInitialized = 2,
    InvalidAmount = 3,
    InvalidLimit = 4,
    InvalidPeriod = 5,
    Paused = 6,
    AgentNotFound = 7,
    AgentRevoked = 8,
    AgentExpired = 9,
    MerchantNotAllowed = 10,
    InsufficientVaultBalance = 11,
    RequestNotFound = 12,
    RequestNotPending = 13,
    Overflow = 14,
}

/// Per-agent spending policy (the "leash").
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Policy {
    /// Max amount for a single auto-approved payment. 0 = every payment needs approval.
    pub per_tx_limit: i128,
    /// Max total auto-approved (+ owner-approved) amount per period window.
    pub period_limit: i128,
    /// Length of the spending window in seconds. Must be > 0.
    pub period_secs: u64,
    /// Unix timestamp at/after which the agent may no longer pay.
    pub expires_at: u64,
    /// Amount settled in the current window.
    pub spent: i128,
    /// Start timestamp of the current window; 0 = no window started yet.
    pub period_start: u64,
    /// Revoked agents keep their policy record but can no longer pay.
    pub revoked: bool,
}

#[contracttype]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum RequestStatus {
    Pending = 0,
    Approved = 1,
    Rejected = 2,
}

/// A payment that exceeded the agent's limits and awaits an owner decision.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Request {
    pub id: u64,
    pub agent: Address,
    pub merchant: Address,
    pub amount: i128,
    pub created_at: u64,
    pub status: RequestStatus,
}

/// Outcome of `agent_pay`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PayResult {
    /// Settled immediately; funds moved to the merchant.
    Paid,
    /// Over a limit; recorded as pending request with this id. No funds moved.
    Pending(u64),
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DataKey {
    Owner,
    Token,
    Paused,
    NextRequestId,
    Policy(Address),
    Allowlist(Address, Address),
    Request(u64),
}

// ----- Events -----

#[contractevent(topics = ["agentleash", "initialized"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Initialized {
    #[topic]
    pub owner: Address,
    pub token: Address,
}

#[contractevent(topics = ["agentleash", "deposited"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Deposited {
    #[topic]
    pub from: Address,
    pub amount: i128,
}

#[contractevent(topics = ["agentleash", "owner_withdrawn"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerWithdrawn {
    #[topic]
    pub owner: Address,
    pub amount: i128,
}

#[contractevent(topics = ["agentleash", "agent_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentSet {
    #[topic]
    pub agent: Address,
    pub per_tx_limit: i128,
    pub period_limit: i128,
    pub period_secs: u64,
    pub expires_at: u64,
}

#[contractevent(topics = ["agentleash", "allowlist_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllowlistSet {
    #[topic]
    pub agent: Address,
    #[topic]
    pub merchant: Address,
    pub allowed: bool,
}

#[contractevent(topics = ["agentleash", "agent_revoked"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentRevoked {
    #[topic]
    pub agent: Address,
}

#[contractevent(topics = ["agentleash", "paused"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PausedEvent {
    pub paused: bool,
}

#[contractevent(topics = ["agentleash", "paid"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Paid {
    #[topic]
    pub agent: Address,
    #[topic]
    pub merchant: Address,
    pub amount: i128,
}

#[contractevent(topics = ["agentleash", "pending_created"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingCreated {
    #[topic]
    pub id: u64,
    #[topic]
    pub agent: Address,
    pub merchant: Address,
    pub amount: i128,
}

#[contractevent(topics = ["agentleash", "request_approved"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RequestApproved {
    #[topic]
    pub id: u64,
    #[topic]
    pub agent: Address,
    pub merchant: Address,
    pub amount: i128,
}

#[contractevent(topics = ["agentleash", "request_rejected"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RequestRejected {
    #[topic]
    pub id: u64,
    #[topic]
    pub agent: Address,
    pub merchant: Address,
    pub amount: i128,
}

#[contract]
pub struct AgentLeash;

fn bump_instance(env: &Env) {
    env.storage()
        .instance()
        .extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
}

fn bump_persistent(env: &Env, key: &DataKey) {
    env.storage()
        .persistent()
        .extend_ttl(key, TTL_THRESHOLD, TTL_EXTEND_TO);
}

fn get_owner(env: &Env) -> Result<Address, Error> {
    env.storage()
        .instance()
        .get(&DataKey::Owner)
        .ok_or(Error::NotInitialized)
}

fn get_token(env: &Env) -> Result<Address, Error> {
    env.storage()
        .instance()
        .get(&DataKey::Token)
        .ok_or(Error::NotInitialized)
}

/// Load the owner and require its authorization.
fn require_owner(env: &Env) -> Result<Address, Error> {
    let owner = get_owner(env)?;
    owner.require_auth();
    Ok(owner)
}

fn is_paused(env: &Env) -> bool {
    env.storage()
        .instance()
        .get(&DataKey::Paused)
        .unwrap_or(false)
}

fn get_policy(env: &Env, agent: &Address) -> Option<Policy> {
    env.storage()
        .persistent()
        .get(&DataKey::Policy(agent.clone()))
}

fn save_policy(env: &Env, agent: &Address, policy: &Policy) {
    let key = DataKey::Policy(agent.clone());
    env.storage().persistent().set(&key, policy);
    bump_persistent(env, &key);
}

fn is_allowlisted(env: &Env, agent: &Address, merchant: &Address) -> bool {
    env.storage()
        .persistent()
        .get(&DataKey::Allowlist(agent.clone(), merchant.clone()))
        .unwrap_or(false)
}

fn vault_balance(env: &Env) -> Result<i128, Error> {
    let token = get_token(env)?;
    Ok(TokenClient::new(env, &token).balance(&env.current_contract_address()))
}

/// Effective spent total at `now`, applying the window reset logically.
/// Returns `(spent, window_start)` where `window_start` is the start of the
/// window the returned spent belongs to (== `now` if the window has reset and
/// a payment settling now would open a fresh window).
fn effective_spent(policy: &Policy, now: u64) -> (i128, u64) {
    if policy.period_start == 0 {
        return (0, now);
    }
    match policy.period_start.checked_add(policy.period_secs) {
        Some(window_end) if now >= window_end => (0, now),
        _ => (policy.spent, policy.period_start),
    }
}

/// Record a settled amount against the agent's period budget.
fn record_spent(env: &Env, agent: &Address, policy: &mut Policy, amount: i128, now: u64) {
    let (spent, window_start) = effective_spent(policy, now);
    policy.spent = spent.saturating_add(amount);
    policy.period_start = window_start;
    save_policy(env, agent, policy);
}

#[contractimpl]
impl AgentLeash {
    /// One-time setup. `token` is the SAC address the vault holds
    /// (e.g. the native XLM SAC on testnet). Reverts if already initialized.
    /// The owner must authorize, proving consent to own this vault.
    pub fn initialize(env: Env, owner: Address, token: Address) -> Result<(), Error> {
        if env.storage().instance().has(&DataKey::Owner) {
            return Err(Error::AlreadyInitialized);
        }
        owner.require_auth();
        env.storage().instance().set(&DataKey::Owner, &owner);
        env.storage().instance().set(&DataKey::Token, &token);
        env.storage().instance().set(&DataKey::Paused, &false);
        env.storage()
            .instance()
            .set(&DataKey::NextRequestId, &0u64);
        bump_instance(&env);
        Initialized { owner, token }.publish(&env);
        Ok(())
    }

    /// Fund the vault. Anyone may deposit; `from` must authorize.
    /// Allowed while paused (funding the vault is never blocked).
    pub fn deposit(env: Env, from: Address, amount: i128) -> Result<(), Error> {
        let token = get_token(&env)?;
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        from.require_auth();
        TokenClient::new(&env, &token).transfer(
            &from,
            &env.current_contract_address(),
            &amount,
        );
        bump_instance(&env);
        Deposited { from, amount }.publish(&env);
        Ok(())
    }

    /// Withdraw vault funds back to the owner. Owner only.
    /// Allowed while paused so the owner can always recover funds.
    pub fn owner_withdraw(env: Env, amount: i128) -> Result<(), Error> {
        let owner = require_owner(&env)?;
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        if vault_balance(&env)? < amount {
            return Err(Error::InsufficientVaultBalance);
        }
        let token = get_token(&env)?;
        TokenClient::new(&env, &token).transfer(
            &env.current_contract_address(),
            &owner,
            &amount,
        );
        bump_instance(&env);
        OwnerWithdrawn { owner, amount }.publish(&env);
        Ok(())
    }

    /// Create or update an agent's leash. Owner only.
    /// Updating preserves the spent total/window and clears revocation
    /// (re-granting a leash to a previously revoked agent).
    pub fn set_agent(
        env: Env,
        agent: Address,
        per_tx_limit: i128,
        period_limit: i128,
        period_secs: u64,
        expires_at: u64,
    ) -> Result<(), Error> {
        require_owner(&env)?;
        if per_tx_limit < 0 || period_limit < 0 {
            return Err(Error::InvalidLimit);
        }
        if period_secs == 0 {
            return Err(Error::InvalidPeriod);
        }
        let (spent, period_start) = match get_policy(&env, &agent) {
            Some(existing) => (existing.spent, existing.period_start),
            None => (0, 0),
        };
        let policy = Policy {
            per_tx_limit,
            period_limit,
            period_secs,
            expires_at,
            spent,
            period_start,
            revoked: false,
        };
        save_policy(&env, &agent, &policy);
        bump_instance(&env);
        AgentSet {
            agent,
            per_tx_limit,
            period_limit,
            period_secs,
            expires_at,
        }
        .publish(&env);
        Ok(())
    }

    /// Allow or disallow a merchant for an agent. Owner only.
    /// The agent must already have a policy (catches typos in setup).
    pub fn set_allowlist(
        env: Env,
        agent: Address,
        merchant: Address,
        allowed: bool,
    ) -> Result<(), Error> {
        require_owner(&env)?;
        if get_policy(&env, &agent).is_none() {
            return Err(Error::AgentNotFound);
        }
        let key = DataKey::Allowlist(agent.clone(), merchant.clone());
        env.storage().persistent().set(&key, &allowed);
        bump_persistent(&env, &key);
        bump_instance(&env);
        AllowlistSet {
            agent,
            merchant,
            allowed,
        }
        .publish(&env);
        Ok(())
    }

    /// Revoke an agent effective immediately. Owner only.
    /// The policy record is kept (marked revoked) for auditability.
    pub fn revoke_agent(env: Env, agent: Address) -> Result<(), Error> {
        require_owner(&env)?;
        let mut policy = get_policy(&env, &agent).ok_or(Error::AgentNotFound)?;
        policy.revoked = true;
        save_policy(&env, &agent, &policy);
        bump_instance(&env);
        AgentRevoked { agent }.publish(&env);
        Ok(())
    }

    /// Global kill switch. Owner only. Blocks `agent_pay` and
    /// `approve_request`; owner deposit/withdraw and policy management
    /// remain available.
    pub fn pause(env: Env) -> Result<(), Error> {
        require_owner(&env)?;
        env.storage().instance().set(&DataKey::Paused, &true);
        bump_instance(&env);
        PausedEvent { paused: true }.publish(&env);
        Ok(())
    }

    pub fn unpause(env: Env) -> Result<(), Error> {
        require_owner(&env)?;
        env.storage().instance().set(&DataKey::Paused, &false);
        bump_instance(&env);
        PausedEvent { paused: false }.publish(&env);
        Ok(())
    }

    /// Pay a merchant from the vault under the agent's leash.
    ///
    /// Settles immediately (`PayResult::Paid`) when the amount is within both
    /// the per-transaction and period limits. Otherwise records a pending
    /// request (`PayResult::Pending(id)`) and moves no funds.
    pub fn agent_pay(
        env: Env,
        agent: Address,
        merchant: Address,
        amount: i128,
    ) -> Result<PayResult, Error> {
        agent.require_auth();
        // Fail fast if uninitialized, before any other check.
        let token = get_token(&env)?;
        if is_paused(&env) {
            return Err(Error::Paused);
        }
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        let mut policy = get_policy(&env, &agent).ok_or(Error::AgentNotFound)?;
        if policy.revoked {
            return Err(Error::AgentRevoked);
        }
        let now = env.ledger().timestamp();
        if now >= policy.expires_at {
            return Err(Error::AgentExpired);
        }
        if !is_allowlisted(&env, &agent, &merchant) {
            return Err(Error::MerchantNotAllowed);
        }
        if vault_balance(&env)? < amount {
            return Err(Error::InsufficientVaultBalance);
        }

        let (spent, _window_start) = effective_spent(&policy, now);
        let within_period = spent
            .checked_add(amount)
            .map(|total| total <= policy.period_limit)
            .unwrap_or(false);

        if amount <= policy.per_tx_limit && within_period {
            TokenClient::new(&env, &token).transfer(
                &env.current_contract_address(),
                &merchant,
                &amount,
            );
            record_spent(&env, &agent, &mut policy, amount, now);
            bump_instance(&env);
            Paid {
                agent,
                merchant,
                amount,
            }
            .publish(&env);
            Ok(PayResult::Paid)
        } else {
            let id: u64 = env
                .storage()
                .instance()
                .get(&DataKey::NextRequestId)
                .unwrap_or(0);
            let next_id = id.checked_add(1).ok_or(Error::Overflow)?;
            let request = Request {
                id,
                agent: agent.clone(),
                merchant: merchant.clone(),
                amount,
                created_at: now,
                status: RequestStatus::Pending,
            };
            let key = DataKey::Request(id);
            env.storage().persistent().set(&key, &request);
            bump_persistent(&env, &key);
            env.storage()
                .instance()
                .set(&DataKey::NextRequestId, &next_id);
            bump_instance(&env);
            PendingCreated {
                id,
                agent,
                merchant,
                amount,
            }
            .publish(&env);
            Ok(PayResult::Pending(id))
        }
    }

    /// Approve a pending request: settle it to the merchant. Owner only.
    /// Counts toward the agent's period spent total. Blocked while paused.
    pub fn approve_request(env: Env, id: u64) -> Result<(), Error> {
        require_owner(&env)?;
        if is_paused(&env) {
            return Err(Error::Paused);
        }
        let key = DataKey::Request(id);
        let mut request: Request = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(Error::RequestNotFound)?;
        if request.status != RequestStatus::Pending {
            return Err(Error::RequestNotPending);
        }
        if vault_balance(&env)? < request.amount {
            return Err(Error::InsufficientVaultBalance);
        }
        let token = get_token(&env)?;
        TokenClient::new(&env, &token).transfer(
            &env.current_contract_address(),
            &request.merchant,
            &request.amount,
        );
        request.status = RequestStatus::Approved;
        env.storage().persistent().set(&key, &request);
        bump_persistent(&env, &key);
        // Count the approval against the agent's period budget so approving
        // cannot silently double it. The policy record always exists for a
        // request created by agent_pay, but tolerate its absence.
        if let Some(mut policy) = get_policy(&env, &request.agent) {
            let now = env.ledger().timestamp();
            record_spent(&env, &request.agent, &mut policy, request.amount, now);
        }
        bump_instance(&env);
        RequestApproved {
            id,
            agent: request.agent,
            merchant: request.merchant,
            amount: request.amount,
        }
        .publish(&env);
        Ok(())
    }

    /// Reject a pending request. Owner only. Allowed while paused.
    pub fn reject_request(env: Env, id: u64) -> Result<(), Error> {
        require_owner(&env)?;
        let key = DataKey::Request(id);
        let mut request: Request = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(Error::RequestNotFound)?;
        if request.status != RequestStatus::Pending {
            return Err(Error::RequestNotPending);
        }
        request.status = RequestStatus::Rejected;
        env.storage().persistent().set(&key, &request);
        bump_persistent(&env, &key);
        bump_instance(&env);
        RequestRejected {
            id,
            agent: request.agent,
            merchant: request.merchant,
            amount: request.amount,
        }
        .publish(&env);
        Ok(())
    }

    // ----- Views -----

    pub fn get_policy(env: Env, agent: Address) -> Option<Policy> {
        get_policy(&env, &agent)
    }

    pub fn get_request(env: Env, id: u64) -> Option<Request> {
        env.storage().persistent().get(&DataKey::Request(id))
    }

    /// Amount settled in the agent's current period window, applying the
    /// window reset logically. 0 for unknown agents.
    pub fn spent_in_period(env: Env, agent: Address) -> i128 {
        match get_policy(&env, &agent) {
            Some(policy) => effective_spent(&policy, env.ledger().timestamp()).0,
            None => 0,
        }
    }

    pub fn is_allowlisted(env: Env, agent: Address, merchant: Address) -> bool {
        is_allowlisted(&env, &agent, &merchant)
    }

    pub fn vault_balance(env: Env) -> Result<i128, Error> {
        vault_balance(&env)
    }

    pub fn is_paused(env: Env) -> bool {
        is_paused(&env)
    }

    pub fn get_owner(env: Env) -> Result<Address, Error> {
        get_owner(&env)
    }

    pub fn get_token(env: Env) -> Result<Address, Error> {
        get_token(&env)
    }
}

mod test;
