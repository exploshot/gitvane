use agents::{AccountPool, PoolAdmission, PoolPackage, SystemAccountPoolClock};
use gitvane_core::model_providers::{
    ModelProviderAvailability, ModelProviderLane, mutate, mutate_with_probe, snapshot,
    snapshot_with_probe,
};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_runtime::AgentRunId;
use std::sync::Arc;
use store::{AccountRegistryMutation, open_app_sql_store};

const ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000097";
const ACCOUNT_TIMESTAMP: i64 = 1;
const INITIAL_CAP: usize = 1;
const INCREASED_CAP: usize = 3;
const CODEX_CREDENTIAL_FILE: &str = "auth.json";
const OVERSIZED_CREDENTIAL_BYTES: usize = 1_048_577;
const LOOPBACK_ENDPOINT: &str = "http://127.0.0.1:1";

#[test]
fn provider_mutations_reconcile_pool_and_report_missing_profile() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("sql store"));
    let profiles = directory.path().join("profiles");
    let initial = snapshot(Arc::clone(&store), &profiles).expect("empty snapshot");
    assert_eq!(initial.accounts.len(), 0);
    let id = AccountId::try_from(ACCOUNT_ID.to_owned()).expect("account ID");
    let profile = AccountProfile {
        id: id.clone(),
        tool: AccountToolKind::Codex,
        label: "Codex".to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: INITIAL_CAP,
        created_at_unix_seconds: ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
    };
    let profile_directory = profiles.join(profile.directory_name());
    let added = mutate(
        Arc::clone(&store),
        &profiles,
        initial.revision,
        AccountRegistryMutation::Add(profile),
    )
    .expect("add account");
    assert_eq!(added.accounts.len(), 1);
    assert!(matches!(added.accounts[0].availability, ModelProviderAvailability::Unavailable));
    let login_command = format!(
        "/usr/bin/env -i PATH=\"$PATH\" HOME='{0}' XDG_CONFIG_HOME='{0}' CODEX_HOME='{0}' codex login",
        profile_directory.display(),
    );
    assert_eq!(added.accounts[0].login_command.as_deref(), Some(login_command.as_str()));
    assert_eq!(added.available_capacity, 0);
    std::fs::create_dir_all(&profile_directory).expect("profile directory");
    let increased = mutate(
        Arc::clone(&store),
        &profiles,
        added.revision,
        AccountRegistryMutation::SetConcurrency {
            account: id.clone(),
            concurrency_cap: INCREASED_CAP,
        },
    )
    .expect("increase concurrency");
    assert_eq!(increased.accounts[0].concurrency_cap, INCREASED_CAP);
    assert!(matches!(increased.accounts[0].availability, ModelProviderAvailability::SignedOut));
    assert_eq!(
        increased.accounts[0].login_command.is_some(),
        added.accounts[0].login_command.is_some()
    );
    assert_eq!(increased.available_capacity, 0);
    std::fs::write(profile_directory.join(CODEX_CREDENTIAL_FILE), b"credential")
        .expect("credential");
    let invalid = snapshot(Arc::clone(&store), &profiles).expect("invalid credential snapshot");
    assert!(matches!(invalid.accounts[0].availability, ModelProviderAvailability::Unavailable));
    assert_eq!(invalid.available_capacity, 0);
    std::fs::write(
        profile_directory.join(CODEX_CREDENTIAL_FILE),
        vec![b' '; OVERSIZED_CREDENTIAL_BYTES],
    )
    .expect("credential");
    let oversized = snapshot(Arc::clone(&store), &profiles).expect("oversized credential snapshot");
    assert!(matches!(oversized.accounts[0].availability, ModelProviderAvailability::Unavailable));
    assert_eq!(oversized.available_capacity, 0);
    std::fs::write(profile_directory.join(CODEX_CREDENTIAL_FILE), br#"{"session":"present"}"#)
        .expect("credential");
    let signed_in = snapshot(Arc::clone(&store), &profiles).expect("signed-in snapshot");
    assert!(matches!(signed_in.accounts[0].availability, ModelProviderAvailability::SignedIn));
    assert_eq!(signed_in.available_capacity, INCREASED_CAP);
    let removed = mutate(
        Arc::clone(&store),
        &profiles,
        increased.revision,
        AccountRegistryMutation::Remove(id),
    )
    .expect("remove account");
    assert!(removed.accounts.is_empty());
    assert!(store.load_model_account_pool_state().expect("pool state").is_none());
    let restored = mutate(
        Arc::clone(&store),
        &profiles,
        removed.revision,
        AccountRegistryMutation::Add(AccountProfile {
            id: AccountId::try_from(ACCOUNT_ID.to_owned()).expect("account ID"),
            tool: AccountToolKind::Codex,
            label: "Codex".to_owned(),
            credential: AccountCredentialReference::SubscriptionProfile,
            enabled: true,
            concurrency_cap: INITIAL_CAP,
            created_at_unix_seconds: ACCOUNT_TIMESTAMP,
            updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
        }),
    )
    .expect("readd account");
    assert_eq!(restored.accounts.len(), 1);
    assert!(store.load_model_account_pool_state().expect("restored pool").is_some());
}

#[test]
fn disabled_account_keeps_existing_lease_until_release() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("sql store"));
    let profiles = directory.path().join("profiles");
    let initial = snapshot(Arc::clone(&store), &profiles).expect("initial");
    let id = AccountId::try_from(ACCOUNT_ID.to_owned()).expect("account ID");
    let added = mutate(
        Arc::clone(&store),
        &profiles,
        initial.revision,
        AccountRegistryMutation::Add(AccountProfile {
            id: id.clone(),
            tool: AccountToolKind::Codex,
            label: "Codex".to_owned(),
            credential: AccountCredentialReference::SubscriptionProfile,
            enabled: true,
            concurrency_cap: INITIAL_CAP,
            created_at_unix_seconds: ACCOUNT_TIMESTAMP,
            updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
        }),
    )
    .expect("account added");
    let pool = AccountPool::load_existing(Arc::clone(&store), Arc::new(SystemAccountPoolClock))
        .expect("pool loaded")
        .expect("pool exists");
    let package = PoolPackage::new(AgentRunId::from_bytes([1; 16]), "codex".to_owned(), None, true)
        .expect("package");
    let lease = match pool.acquire(&package).expect("leased") {
        PoolAdmission::Leased(lease) => lease,
        PoolAdmission::Queued => panic!("expected lease"),
    };
    let disabled = mutate(
        Arc::clone(&store),
        &profiles,
        added.revision,
        AccountRegistryMutation::SetEnabled { account: id, enabled: false },
    )
    .expect("disable active account");
    assert_eq!(disabled.accounts.len(), 1);
    assert_eq!(disabled.accounts[0].running, 1);
    assert!(!disabled.accounts[0].enabled);
    pool.release(&lease).expect("existing lease completes");
    assert!(
        pool.acquire(
            &PoolPackage::new(AgentRunId::from_bytes([2; 16]), "codex".to_owned(), None, true)
                .expect("next package")
        )
        .is_err()
    );
}

#[tokio::test]
async fn live_snapshot_probes_endpoint_and_refreshes_persisted_capacity() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("sql store"));
    let profiles = directory.path().join("profiles");
    let initial =
        snapshot_with_probe(Arc::clone(&store), &profiles).await.expect("initial snapshot");
    let account = AccountId::try_from(ACCOUNT_ID.to_owned()).expect("account ID");
    let added = mutate_with_probe(
        Arc::clone(&store),
        &profiles,
        initial.revision,
        AccountRegistryMutation::Add(AccountProfile {
            id: account.clone(),
            tool: AccountToolKind::Codex,
            label: "Local Codex".to_owned(),
            credential: AccountCredentialReference::Endpoint { url: LOOPBACK_ENDPOINT.to_owned() },
            enabled: true,
            concurrency_cap: INITIAL_CAP,
            created_at_unix_seconds: ACCOUNT_TIMESTAMP,
            updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
        }),
    )
    .await
    .expect("add endpoint");
    assert_eq!(added.accounts.len(), 1);
    assert!(matches!(added.accounts[0].lane, ModelProviderLane::Local));
    assert!(matches!(added.accounts[0].availability, ModelProviderAvailability::Unreachable));
    assert_eq!(added.available_capacity, 0);
    let increased = mutate_with_probe(
        Arc::clone(&store),
        &profiles,
        added.revision,
        AccountRegistryMutation::SetConcurrency { account, concurrency_cap: INCREASED_CAP },
    )
    .await
    .expect("increase capacity");
    assert_eq!(increased.accounts[0].concurrency_cap, INCREASED_CAP);
    assert_eq!(increased.available_capacity, 0);
    let persisted = snapshot_with_probe(store, &profiles).await.expect("persisted snapshot");
    assert_eq!(persisted.accounts[0].concurrency_cap, INCREASED_CAP);
    assert!(matches!(persisted.accounts[0].availability, ModelProviderAvailability::Unreachable));
}
