use shared_errors::{AccountRegistryRejection as Rejection, Error};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use store::{AccountRegistryMutation, open_app_sql_store, open_peer_sql_store};

use crate::sql_support::scratch;

const FIRST_ID: &str = "0f7a1c2d-3b4e-4f5a-8b9c-0d1e2f3a4b5c";
const SECOND_ID: &str = "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
const CREATED_AT: i64 = 1_757_000_000;
const CONCURRENCY: usize = 1;
const INCREASED_CONCURRENCY: usize = 2;

fn id(value: &str) -> AccountId {
    AccountId::try_from(value.to_owned()).expect("canonical account id")
}

fn profile(value: &str) -> AccountProfile {
    AccountProfile {
        id: id(value),
        tool: AccountToolKind::Codex,
        label: format!("account {value}"),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: CONCURRENCY,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        created_at_unix_seconds: CREATED_AT,
        updated_at_unix_seconds: CREATED_AT,
    }
}

#[test]
fn registry_mutations_preserve_order_settings_and_revision() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("sql store");
    let (empty, initial_revision) =
        store.load_configured_account_registry_revision().expect("empty registry");
    assert!(empty.accounts().is_empty());
    let (first_registry, first_revision) = store
        .mutate_configured_account_registry(
            initial_revision.clone(),
            AccountRegistryMutation::Add(profile(FIRST_ID)),
        )
        .expect("first account");
    assert_eq!(first_registry.accounts().len(), 1);
    assert_eq!(first_registry.accounts()[0].id, id(FIRST_ID));
    let conflict = store.mutate_configured_account_registry(
        initial_revision,
        AccountRegistryMutation::Add(profile(SECOND_ID)),
    );
    assert!(matches!(
        conflict,
        Err(Error::AccountRegistry { reason: Rejection::RevisionConflict })
    ));
    let (_, second_revision) = store
        .mutate_configured_account_registry(
            first_revision,
            AccountRegistryMutation::Add(profile(SECOND_ID)),
        )
        .expect("second account");
    let (_, third_revision) = store
        .mutate_configured_account_registry(
            second_revision,
            AccountRegistryMutation::Reorder(vec![id(SECOND_ID), id(FIRST_ID)]),
        )
        .expect("reordered accounts");
    let (_, fourth_revision) = store
        .mutate_configured_account_registry(
            third_revision,
            AccountRegistryMutation::SetEnabled { account: id(FIRST_ID), enabled: false },
        )
        .expect("disabled first account");
    let (_, fifth_revision) = store
        .mutate_configured_account_registry(
            fourth_revision,
            AccountRegistryMutation::SetConcurrency {
                account: id(SECOND_ID),
                concurrency_cap: INCREASED_CONCURRENCY,
            },
        )
        .expect("changed concurrency");
    let (registry, loaded_revision) =
        store.load_configured_account_registry_revision().expect("updated registry");
    assert_eq!(loaded_revision, fifth_revision);
    assert_eq!(registry.accounts().len(), 2);
    assert_eq!(registry.accounts()[0].id, id(SECOND_ID));
    assert_eq!(registry.accounts()[0].concurrency_cap, INCREASED_CONCURRENCY);
    assert_eq!(registry.accounts()[1].id, id(FIRST_ID));
    assert!(!registry.accounts()[1].enabled);
    let (_, final_revision) = store
        .mutate_configured_account_registry(
            fifth_revision,
            AccountRegistryMutation::Remove(id(FIRST_ID)),
        )
        .expect("removed first account");
    let (registry, loaded_revision) =
        store.load_configured_account_registry_revision().expect("reduced registry");
    assert_eq!(loaded_revision, final_revision);
    assert_eq!(registry.accounts().len(), 1);
    assert_eq!(registry.accounts()[0].id, id(SECOND_ID));
}

#[test]
fn active_lease_allows_disable_but_refuses_removal() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("sql store");
    let (_, initial_revision) = store.load_configured_account_registry_revision().expect("empty");
    let (_, revision) = store
        .mutate_configured_account_registry(
            initial_revision,
            AccountRegistryMutation::Add(profile(FIRST_ID)),
        )
        .expect("first account");
    let state = serde_json::json!({
        "accounts": [{ "account": { "id": FIRST_ID }, "held": 1 }],
        "leases": {}
    })
    .to_string();
    assert!(
        store.compare_model_account_pool_state_observed(None, state, None).expect("pool state")
    );
    let mutations = [AccountRegistryMutation::Remove(id(FIRST_ID))];
    assert_eq!(mutations.len(), 1);
    for mutation in mutations {
        let result = store.mutate_configured_account_registry(revision.clone(), mutation);
        assert!(matches!(
            result,
            Err(Error::AccountRegistry { reason: Rejection::AccountInUse { .. } })
        ));
    }
    let (_, disabled_revision) = store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::SetEnabled { account: id(FIRST_ID), enabled: false },
        )
        .expect("disable leased account");
    let (registry, loaded_revision) =
        store.load_configured_account_registry_revision().expect("disabled registry");
    assert_eq!(loaded_revision, disabled_revision);
    assert_eq!(registry.accounts().len(), 1);
    assert!(!registry.accounts()[0].enabled);
}

#[test]
fn stale_pool_admission_cannot_lease_disabled_account() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("sql store");
    let (_, revision) = store.load_configured_account_registry_revision().expect("empty");
    let (_, revision) = store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(profile(FIRST_ID)),
        )
        .expect("account added");
    let before = serde_json::json!({
        "accounts": [{ "account": { "id": FIRST_ID }, "held": 0 }],
        "leases": {}
    })
    .to_string();
    assert!(
        store
            .compare_model_account_pool_state_observed(None, before.clone(), None)
            .expect("pool state")
    );
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::SetEnabled { account: id(FIRST_ID), enabled: false },
        )
        .expect("account disabled");
    let after = serde_json::json!({
        "accounts": [{ "account": { "id": FIRST_ID }, "held": 1 }],
        "leases": { "run": { "account_id": FIRST_ID, "generation": 1 } }
    })
    .to_string();
    let result = store.compare_model_account_pool_state_observed(Some(before.clone()), after, None);
    assert!(matches!(
        result,
        Err(Error::AgentRun { reason: shared_errors::AgentRunError::PoolNoAccounts })
    ));
    assert_eq!(store.load_model_account_pool_state().expect("pool state"), Some(before));
}

#[test]
fn stale_registry_revision_cannot_replace_newer_pool_configuration() {
    let directory = scratch();
    let gui = open_app_sql_store(directory.path()).expect("gui sql store");
    let peer = open_peer_sql_store(directory.path()).expect("peer sql store");
    let (_, revision) = gui.load_configured_account_registry_revision().expect("empty registry");
    let (_, stale_revision) = gui
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(profile(FIRST_ID)),
        )
        .expect("first account");
    let first_pool = serde_json::json!({
        "accounts": [{ "account": { "id": FIRST_ID }, "held": 0 }],
        "leases": {}
    })
    .to_string();
    assert!(
        gui.compare_model_account_pool_state_observed(None, first_pool.clone(), None)
            .expect("first pool")
    );

    let (_, latest_revision) = peer
        .mutate_configured_account_registry(
            stale_revision.clone(),
            AccountRegistryMutation::Add(profile(SECOND_ID)),
        )
        .expect("peer adds account");
    let latest_pool = serde_json::json!({
        "accounts": [
            { "account": { "id": FIRST_ID }, "held": 0 },
            { "account": { "id": SECOND_ID }, "held": 0 }
        ],
        "leases": {}
    })
    .to_string();
    assert!(
        peer.compare_model_account_pool_state_observed(
            Some(first_pool.clone()),
            latest_pool.clone(),
            None
        )
        .expect("peer reconciles pool")
    );
    assert_ne!(stale_revision, latest_revision);

    let result = gui
        .compare_model_account_pool_state_at_registry_revision(
            Some(latest_pool.clone()),
            first_pool,
            stale_revision,
        )
        .expect("stale reconciliation");
    assert_eq!(result, None);
    assert_eq!(gui.load_model_account_pool_state().expect("pool state"), Some(latest_pool));
    assert_eq!(
        gui.load_configured_account_registry_revision().expect("registry").1,
        latest_revision
    );
}
