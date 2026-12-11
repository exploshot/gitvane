use shared_errors::{AccountRegistryRejection as Rejection, Error};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountSelection,
    AccountToolKind, ToolAccountSelection,
};
use std::sync::{Arc, Barrier};
use store::engine::{DEFAULT_COMMIT_LIMITS, DURABLE_ACCOUNT_REGISTRY, Engine, RecordKey, WriteSet};
use store::{
    AccountRegistryMutation, durable_engine_path, open_app_sql_store, open_peer_sql_store,
};

use crate::sql_support::scratch;

const FIRST_ID: &str = "0f7a1c2d-3b4e-4f5a-8b9c-0d1e2f3a4b5c";
const SECOND_ID: &str = "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
const CREATED_AT: i64 = 1_757_000_000;
const CONCURRENCY: usize = 1;
const INCREASED_CONCURRENCY: usize = 2;
const REGISTRY_ENCODING_VERSION: u8 = 1;

#[test]
fn malformed_pool_state_is_rejected() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("sql store");
    let error = store
        .compare_model_account_pool_state(None, "{".to_owned())
        .expect_err("malformed pool state");
    assert!(matches!(error, Error::AgentRun { reason: shared_errors::AgentRunError::Persistence }));
}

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
fn removing_selected_default_promotes_fallback() {
    let directory = scratch();
    let registry = AccountRegistry::new(
        vec![profile(FIRST_ID), profile(SECOND_ID)],
        vec![ToolAccountSelection {
            tool: AccountToolKind::Codex,
            selection: AccountSelection {
                default_account: id(FIRST_ID),
                fallbacks: vec![id(SECOND_ID)],
            },
        }],
        Vec::new(),
    )
    .expect("registry with fallback");
    let mut payload = vec![REGISTRY_ENCODING_VERSION];
    payload.extend(serde_json::to_vec(&registry).expect("encoded registry"));
    let engine = Engine::open(&durable_engine_path(directory.path()), DEFAULT_COMMIT_LIMITS)
        .expect("durable engine");
    let mut seed = WriteSet::new();
    seed.put(&DURABLE_ACCOUNT_REGISTRY, &RecordKey::new(), &payload).expect("stage registry");
    engine.submit(seed).expect("submit registry").wait().expect("seed registry");
    engine.close().expect("close durable engine");
    let store = open_app_sql_store(directory.path()).expect("sql store");
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(revision, AccountRegistryMutation::Remove(id(FIRST_ID)))
        .expect("remove default");
    let registry = store.load_configured_account_registry().expect("updated registry");
    assert_eq!(registry.accounts().len(), 1);
    assert_eq!(registry.global_selections().len(), 1);
    assert_eq!(registry.global_selections()[0].selection.default_account, id(SECOND_ID));
    assert!(registry.global_selections()[0].selection.fallbacks.is_empty());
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
    assert!(store.compare_model_account_pool_state(None, state).expect("pool state"));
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
    assert!(store.compare_model_account_pool_state(None, before.clone()).expect("pool state"));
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
    let result = store.compare_model_account_pool_state(Some(before.clone()), after);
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
    assert!(gui.compare_model_account_pool_state(None, first_pool.clone()).expect("first pool"));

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
        peer.compare_model_account_pool_state(Some(first_pool.clone()), latest_pool.clone())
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

#[test]
fn stale_pool_admission_obeys_reduced_registry_cap() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("sql store");
    let (_, revision) = store.load_configured_account_registry_revision().expect("empty");
    let mut account = profile(FIRST_ID);
    account.concurrency_cap = INCREASED_CONCURRENCY;
    let (_, revision) = store
        .mutate_configured_account_registry(revision, AccountRegistryMutation::Add(account))
        .expect("account added");
    let before = serde_json::json!({
        "accounts": [{ "account": { "id": FIRST_ID }, "held": 1 }],
        "leases": { "first": { "account_id": FIRST_ID, "generation": 1 } }
    })
    .to_string();
    assert!(store.compare_model_account_pool_state(None, before.clone()).expect("pool state"));
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::SetConcurrency {
                account: id(FIRST_ID),
                concurrency_cap: CONCURRENCY,
            },
        )
        .expect("reduce cap");
    let after = serde_json::json!({
        "accounts": [{ "account": { "id": FIRST_ID }, "held": 2 }],
        "leases": {
            "first": { "account_id": FIRST_ID, "generation": 1 },
            "second": { "account_id": FIRST_ID, "generation": 1 }
        }
    })
    .to_string();
    assert!(matches!(
        store.compare_model_account_pool_state(Some(before.clone()), after),
        Err(Error::AgentRun { reason: shared_errors::AgentRunError::PoolNoAccounts })
    ));
    assert_eq!(store.load_model_account_pool_state().expect("pool state"), Some(before));
}

#[test]
fn lease_replacement_rechecks_registry_eligibility() {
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
        "accounts": [{ "account": { "id": FIRST_ID }, "held": 1 }],
        "leases": { "run": { "account_id": FIRST_ID, "generation": 1 } }
    })
    .to_string();
    assert!(store.compare_model_account_pool_state(None, before.clone()).expect("pool state"));
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::SetEnabled { account: id(FIRST_ID), enabled: false },
        )
        .expect("account disabled");
    let after = serde_json::json!({
        "accounts": [{ "account": { "id": FIRST_ID }, "held": 1 }],
        "leases": { "run": { "account_id": FIRST_ID, "generation": 2 } }
    })
    .to_string();
    let result = store.compare_model_account_pool_state(Some(before.clone()), after);
    assert!(matches!(
        result,
        Err(Error::AgentRun { reason: shared_errors::AgentRunError::PoolNoAccounts })
    ));
    assert_eq!(store.load_model_account_pool_state().expect("pool state"), Some(before));
}

#[test]
fn concurrent_registry_writers_cannot_replace_each_others_updates() {
    let directory = scratch();
    let gui = Arc::new(open_app_sql_store(directory.path()).expect("gui sql store"));
    let peer = Arc::new(open_peer_sql_store(directory.path()).expect("peer sql store"));
    let (_, revision) = gui.load_configured_account_registry_revision().expect("empty registry");
    let barrier = Arc::new(Barrier::new(2));
    let mut writers = Vec::new();
    for (store, account) in [(gui.clone(), FIRST_ID), (peer, SECOND_ID)] {
        let revision = revision.clone();
        let barrier = barrier.clone();
        writers.push(std::thread::spawn(move || {
            barrier.wait();
            store.mutate_configured_account_registry(
                revision,
                AccountRegistryMutation::Add(profile(account)),
            )
        }));
    }
    let outcomes: Vec<_> =
        writers.into_iter().map(|writer| writer.join().expect("writer thread")).collect();
    assert_eq!(outcomes.len(), 2);
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| matches!(
                outcome,
                Err(Error::AccountRegistry { reason: Rejection::RevisionConflict })
            ))
            .count(),
        1
    );
    let registry = gui.load_configured_account_registry().expect("committed registry");
    assert_eq!(registry.accounts().len(), 1);
}
