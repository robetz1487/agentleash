#![cfg(test)]

use super::*;
use soroban_sdk::{
    testutils::{Address as _, Ledger as _, MockAuth, MockAuthInvoke},
    token::{StellarAssetClient, TokenClient},
    IntoVal,
};

const NOW: u64 = 1_700_000_000;
const DAY: u64 = 86_400;

struct Fixture {
    env: Env,
    client: AgentLeashClient<'static>,
    contract_id: Address,
    token: Address,
    owner: Address,
    agent: Address,
    merchant: Address,
    stranger: Address,
}

/// Vault initialized, owner minted 10_000, vault funded with 1_000.
/// Agent leash: per-tx 100, period 250/day, expires in 30 days.
/// Merchant allowlisted.
fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(NOW);

    let owner = Address::generate(&env);
    let agent = Address::generate(&env);
    let merchant = Address::generate(&env);
    let stranger = Address::generate(&env);
    let token_admin = Address::generate(&env);

    let sac = env.register_stellar_asset_contract_v2(token_admin);
    let token = sac.address();
    StellarAssetClient::new(&env, &token).mint(&owner, &10_000);

    let contract_id = env.register(AgentLeash, ());
    let client = AgentLeashClient::new(&env, &contract_id);
    client.initialize(&owner, &token);
    client.deposit(&owner, &1_000);
    client.set_agent(&agent, &100, &250, &DAY, &(NOW + 30 * DAY));
    client.set_allowlist(&agent, &merchant, &true);

    Fixture {
        env,
        client,
        contract_id,
        token,
        owner,
        agent,
        merchant,
        stranger,
    }
}

fn balance(f: &Fixture, who: &Address) -> i128 {
    TokenClient::new(&f.env, &f.token).balance(who)
}

#[test]
fn initialize_twice_fails() {
    let f = setup();
    assert_eq!(
        f.client.try_initialize(&f.owner, &f.token),
        Err(Ok(Error::AlreadyInitialized))
    );
    // A different would-be owner cannot take over either.
    assert_eq!(
        f.client.try_initialize(&f.stranger, &f.token),
        Err(Ok(Error::AlreadyInitialized))
    );
    assert_eq!(f.client.get_owner(), f.owner);
    assert_eq!(f.client.get_token(), f.token);
}

#[test]
fn deposit_and_owner_withdraw() {
    let f = setup();
    assert_eq!(f.client.vault_balance(), 1_000);
    f.client.deposit(&f.owner, &500);
    assert_eq!(f.client.vault_balance(), 1_500);
    f.client.owner_withdraw(&400);
    assert_eq!(f.client.vault_balance(), 1_100);
    assert_eq!(balance(&f, &f.owner), 10_000 - 1_500 + 400);
}

#[test]
fn deposit_and_withdraw_reject_bad_amounts() {
    let f = setup();
    assert_eq!(
        f.client.try_deposit(&f.owner, &0),
        Err(Ok(Error::InvalidAmount))
    );
    assert_eq!(
        f.client.try_deposit(&f.owner, &-5),
        Err(Ok(Error::InvalidAmount))
    );
    assert_eq!(
        f.client.try_owner_withdraw(&0),
        Err(Ok(Error::InvalidAmount))
    );
    assert_eq!(
        f.client.try_owner_withdraw(&1_001),
        Err(Ok(Error::InsufficientVaultBalance))
    );
}

#[test]
fn pay_within_limits_settles_immediately() {
    let f = setup();
    let result = f.client.agent_pay(&f.agent, &f.merchant, &60);
    assert_eq!(result, PayResult::Paid);
    assert_eq!(balance(&f, &f.merchant), 60);
    assert_eq!(f.client.vault_balance(), 940);
    assert_eq!(f.client.spent_in_period(&f.agent), 60);
}

#[test]
fn pay_to_non_allowlisted_merchant_reverts() {
    let f = setup();
    assert_eq!(
        f.client.try_agent_pay(&f.agent, &f.stranger, &10),
        Err(Ok(Error::MerchantNotAllowed))
    );
    assert_eq!(balance(&f, &f.stranger), 0);
    assert_eq!(f.client.vault_balance(), 1_000);
    // Removing from the allowlist also blocks previously allowed merchants.
    f.client.set_allowlist(&f.agent, &f.merchant, &false);
    assert!(!f.client.is_allowlisted(&f.agent, &f.merchant));
    assert_eq!(
        f.client.try_agent_pay(&f.agent, &f.merchant, &10),
        Err(Ok(Error::MerchantNotAllowed))
    );
}

#[test]
fn pay_over_per_tx_limit_becomes_pending_then_approve_pays() {
    let f = setup();
    let result = f.client.agent_pay(&f.agent, &f.merchant, &150);
    assert_eq!(result, PayResult::Pending(0));
    // No funds moved yet.
    assert_eq!(balance(&f, &f.merchant), 0);
    assert_eq!(f.client.vault_balance(), 1_000);
    let request = f.client.get_request(&0).unwrap();
    assert_eq!(request.agent, f.agent);
    assert_eq!(request.merchant, f.merchant);
    assert_eq!(request.amount, 150);
    assert_eq!(request.created_at, NOW);
    assert_eq!(request.status, RequestStatus::Pending);

    f.client.approve_request(&0);
    assert_eq!(balance(&f, &f.merchant), 150);
    assert_eq!(f.client.vault_balance(), 850);
    assert_eq!(
        f.client.get_request(&0).unwrap().status,
        RequestStatus::Approved
    );
    // Approval counts toward the period budget.
    assert_eq!(f.client.spent_in_period(&f.agent), 150);
}

#[test]
fn pay_over_period_limit_becomes_pending() {
    let f = setup();
    // 100 + 100 settled; third 100 would exceed the 250 period limit.
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &100),
        PayResult::Paid
    );
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &100),
        PayResult::Paid
    );
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &100),
        PayResult::Pending(0)
    );
    assert_eq!(f.client.spent_in_period(&f.agent), 200);
    assert_eq!(balance(&f, &f.merchant), 200);
    // A smaller payment that still fits the remaining budget settles.
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &50),
        PayResult::Paid
    );
    assert_eq!(f.client.spent_in_period(&f.agent), 250);
}

#[test]
fn double_approve_fails() {
    let f = setup();
    f.client.agent_pay(&f.agent, &f.merchant, &150);
    f.client.approve_request(&0);
    assert_eq!(
        f.client.try_approve_request(&0),
        Err(Ok(Error::RequestNotPending))
    );
    assert_eq!(balance(&f, &f.merchant), 150);
}

#[test]
fn reject_then_approve_fails() {
    let f = setup();
    f.client.agent_pay(&f.agent, &f.merchant, &150);
    f.client.reject_request(&0);
    assert_eq!(
        f.client.get_request(&0).unwrap().status,
        RequestStatus::Rejected
    );
    assert_eq!(
        f.client.try_approve_request(&0),
        Err(Ok(Error::RequestNotPending))
    );
    assert_eq!(
        f.client.try_reject_request(&0),
        Err(Ok(Error::RequestNotPending))
    );
    assert_eq!(balance(&f, &f.merchant), 0);
    assert_eq!(f.client.vault_balance(), 1_000);
}

#[test]
fn unknown_request_fails() {
    let f = setup();
    assert_eq!(f.client.get_request(&42), None);
    assert_eq!(
        f.client.try_approve_request(&42),
        Err(Ok(Error::RequestNotFound))
    );
    assert_eq!(
        f.client.try_reject_request(&42),
        Err(Ok(Error::RequestNotFound))
    );
}

#[test]
fn revoke_blocks_immediately() {
    let f = setup();
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &10),
        PayResult::Paid
    );
    f.client.revoke_agent(&f.agent);
    assert!(f.client.get_policy(&f.agent).unwrap().revoked);
    assert_eq!(
        f.client.try_agent_pay(&f.agent, &f.merchant, &10),
        Err(Ok(Error::AgentRevoked))
    );
    // Owner can re-grant a leash; spent history is preserved.
    f.client.set_agent(&f.agent, &100, &250, &DAY, &(NOW + 30 * DAY));
    assert_eq!(f.client.spent_in_period(&f.agent), 10);
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &10),
        PayResult::Paid
    );
}

#[test]
fn expired_agent_blocked() {
    let f = setup();
    f.env.ledger().set_timestamp(NOW + 30 * DAY);
    assert_eq!(
        f.client.try_agent_pay(&f.agent, &f.merchant, &10),
        Err(Ok(Error::AgentExpired))
    );
}

#[test]
fn unknown_agent_blocked() {
    let f = setup();
    assert_eq!(f.client.get_policy(&f.stranger), None);
    assert_eq!(f.client.spent_in_period(&f.stranger), 0);
    assert_eq!(
        f.client.try_agent_pay(&f.stranger, &f.merchant, &10),
        Err(Ok(Error::AgentNotFound))
    );
    assert_eq!(
        f.client.try_revoke_agent(&f.stranger),
        Err(Ok(Error::AgentNotFound))
    );
    assert_eq!(
        f.client.try_set_allowlist(&f.stranger, &f.merchant, &true),
        Err(Ok(Error::AgentNotFound))
    );
}

#[test]
fn pause_blocks_agent_pay_and_approve_but_not_owner() {
    let f = setup();
    // Create a pending request before pausing.
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &150),
        PayResult::Pending(0)
    );
    f.client.pause();
    assert!(f.client.is_paused());
    assert_eq!(
        f.client.try_agent_pay(&f.agent, &f.merchant, &10),
        Err(Ok(Error::Paused))
    );
    assert_eq!(
        f.client.try_approve_request(&0),
        Err(Ok(Error::Paused))
    );
    // Owner can still deposit, withdraw, and reject while paused.
    f.client.deposit(&f.owner, &100);
    f.client.owner_withdraw(&100);
    f.client.reject_request(&0);
    // Unpause restores agent payments.
    f.client.unpause();
    assert!(!f.client.is_paused());
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &10),
        PayResult::Paid
    );
}

#[test]
fn period_resets_after_period_secs() {
    let f = setup();
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &100),
        PayResult::Paid
    );
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &100),
        PayResult::Paid
    );
    assert_eq!(f.client.spent_in_period(&f.agent), 200);
    // Just before the window ends, the budget is still spent.
    f.env.ledger().set_timestamp(NOW + DAY - 1);
    assert_eq!(f.client.spent_in_period(&f.agent), 200);
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &100),
        PayResult::Pending(0)
    );
    // At window end the budget resets logically and payments settle again.
    f.env.ledger().set_timestamp(NOW + DAY);
    assert_eq!(f.client.spent_in_period(&f.agent), 0);
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &100),
        PayResult::Paid
    );
    assert_eq!(f.client.spent_in_period(&f.agent), 100);
}

#[test]
fn insufficient_vault_balance_reverts() {
    let f = setup();
    // Even an over-limit (would-be pending) payment reverts if the vault
    // cannot cover it.
    assert_eq!(
        f.client.try_agent_pay(&f.agent, &f.merchant, &1_001),
        Err(Ok(Error::InsufficientVaultBalance))
    );
    assert_eq!(f.client.get_request(&0), None);
    // Approve also checks the balance at approval time.
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &900),
        PayResult::Pending(0)
    );
    f.client.owner_withdraw(&500);
    assert_eq!(
        f.client.try_approve_request(&0),
        Err(Ok(Error::InsufficientVaultBalance))
    );
    f.client.deposit(&f.owner, &500);
    f.client.approve_request(&0);
    assert_eq!(balance(&f, &f.merchant), 900);
}

#[test]
fn invalid_amounts_and_policy_validation() {
    let f = setup();
    assert_eq!(
        f.client.try_agent_pay(&f.agent, &f.merchant, &0),
        Err(Ok(Error::InvalidAmount))
    );
    assert_eq!(
        f.client.try_agent_pay(&f.agent, &f.merchant, &-1),
        Err(Ok(Error::InvalidAmount))
    );
    assert_eq!(
        f.client.try_set_agent(&f.agent, &-1, &250, &DAY, &(NOW + DAY)),
        Err(Ok(Error::InvalidLimit))
    );
    assert_eq!(
        f.client.try_set_agent(&f.agent, &100, &-1, &DAY, &(NOW + DAY)),
        Err(Ok(Error::InvalidLimit))
    );
    assert_eq!(
        f.client.try_set_agent(&f.agent, &100, &250, &0, &(NOW + DAY)),
        Err(Ok(Error::InvalidPeriod))
    );
}

#[test]
fn zero_per_tx_limit_means_everything_needs_approval() {
    let f = setup();
    f.client.set_agent(&f.agent, &0, &250, &DAY, &(NOW + 30 * DAY));
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &1),
        PayResult::Pending(0)
    );
    f.client.approve_request(&0);
    assert_eq!(balance(&f, &f.merchant), 1);
}

#[test]
fn updating_policy_preserves_spent() {
    let f = setup();
    f.client.agent_pay(&f.agent, &f.merchant, &100);
    // Owner raises limits mid-period; the spent 100 must not reset.
    f.client.set_agent(&f.agent, &500, &250, &DAY, &(NOW + 30 * DAY));
    assert_eq!(f.client.spent_in_period(&f.agent), 100);
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &200),
        PayResult::Pending(0)
    );
}

#[test]
fn non_owner_cannot_administer() {
    let f = setup();
    // Pending request for the approve check.
    f.client.agent_pay(&f.agent, &f.merchant, &150);
    // Drop all mocked authorizations: nobody is authorized now, so every
    // owner-only call must fail its require_auth check.
    f.env.set_auths(&[]);
    assert!(f
        .client
        .try_set_agent(&f.agent, &100, &250, &DAY, &(NOW + DAY))
        .is_err());
    assert!(f
        .client
        .try_set_allowlist(&f.agent, &f.merchant, &true)
        .is_err());
    assert!(f.client.try_revoke_agent(&f.agent).is_err());
    assert!(f.client.try_pause().is_err());
    assert!(f.client.try_unpause().is_err());
    assert!(f.client.try_approve_request(&0).is_err());
    assert!(f.client.try_reject_request(&0).is_err());
    assert!(f.client.try_owner_withdraw(&1).is_err());
    // State is untouched.
    f.env.mock_all_auths();
    assert!(!f.client.is_paused());
    assert_eq!(f.client.vault_balance(), 1_000);
    assert_eq!(
        f.client.get_request(&0).unwrap().status,
        RequestStatus::Pending
    );
}

#[test]
fn other_agent_cannot_use_first_agents_policy() {
    let f = setup();
    let other_agent = Address::generate(&f.env);
    // Authorize ONLY other_agent for an agent_pay call that names f.agent.
    // The contract requires f.agent's authorization, so this must fail even
    // though the invocation itself is authorized by someone.
    let args = soroban_sdk::vec![
        &f.env,
        f.agent.clone().into_val(&f.env),
        f.merchant.clone().into_val(&f.env),
        10i128.into_val(&f.env),
    ];
    f.env.mock_auths(&[MockAuth {
        address: &other_agent,
        invoke: &MockAuthInvoke {
            contract: &f.contract_id,
            fn_name: "agent_pay",
            args,
            sub_invokes: &[],
        },
    }]);
    assert!(f
        .client
        .try_agent_pay(&f.agent, &f.merchant, &10)
        .is_err());
    f.env.mock_all_auths();
    assert_eq!(balance(&f, &f.merchant), 0);
    assert_eq!(f.client.spent_in_period(&f.agent), 0);
}

#[test]
fn multiple_agents_have_independent_leashes() {
    let f = setup();
    let agent2 = Address::generate(&f.env);
    f.client
        .set_agent(&agent2, &10, &20, &DAY, &(NOW + 30 * DAY));
    // agent2 has no allowlist entry for the merchant yet.
    assert_eq!(
        f.client.try_agent_pay(&agent2, &f.merchant, &5),
        Err(Ok(Error::MerchantNotAllowed))
    );
    f.client.set_allowlist(&agent2, &f.merchant, &true);
    assert_eq!(
        f.client.agent_pay(&agent2, &f.merchant, &10),
        PayResult::Paid
    );
    assert_eq!(
        f.client.agent_pay(&agent2, &f.merchant, &11),
        PayResult::Pending(0)
    );
    // First agent's budget is unaffected.
    assert_eq!(f.client.spent_in_period(&f.agent), 0);
    assert_eq!(f.client.spent_in_period(&agent2), 10);
}

#[test]
fn request_ids_increment() {
    let f = setup();
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &150),
        PayResult::Pending(0)
    );
    assert_eq!(
        f.client.agent_pay(&f.agent, &f.merchant, &160),
        PayResult::Pending(1)
    );
    assert_eq!(f.client.get_request(&1).unwrap().amount, 160);
}
