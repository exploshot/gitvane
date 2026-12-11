use agents::{AccountPool, SystemAccountPoolClock};
use gitvane_core::model_providers::{
    ModelProviderAvailability, mutate, mutate_with_probe, snapshot, snapshot_with_probe,
};
use shared_types::account_registry::{
    AccountCredentialReference, AccountProfile, AccountRegistry, AccountToolKind,
};
use std::sync::Arc;
use std::time::Duration;
use store::AccountRegistryMutation;
use workspace_runtime::agent_run_accounts::model_accounts;

fn reconcile_pool(
    store: Arc<store::SqlStore>,
    registry: &AccountRegistry,
    revision: String,
) -> shared_errors::Result<bool> {
    AccountPool::new_durable_at_revision(
        registry,
        model_accounts(registry),
        Arc::new(SystemAccountPoolClock),
        store,
        revision,
    )
    .map(|pool| pool.is_some())
}

const ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000097";
const ACCOUNT_TIMESTAMP: i64 = 1;
const ACCOUNT_CAP: usize = 1;
const INCREASED_CAP: usize = 2;
const LOOPBACK_ENDPOINT: &str = "http://127.0.0.1:1";
const CODEX_CREDENTIAL_FILE: &str = "auth.json";
const VALID_CREDENTIAL_BYTES: &[u8] = br#"{"session":"present"}"#;
const PROBE_START_TIMEOUT: Duration = Duration::from_secs(5);

fn endpoint_profile(endpoint: &str) -> AccountProfile {
    AccountProfile {
        id: shared_types::account_registry::AccountId::try_from(ACCOUNT_ID.to_owned())
            .expect("account ID"),
        tool: AccountToolKind::Codex,
        label: "Local Codex".to_owned(),
        credential: AccountCredentialReference::Endpoint { url: endpoint.to_owned() },
        enabled: true,
        concurrency_cap: ACCOUNT_CAP,
        created_at_unix_seconds: ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
    }
}

#[tokio::test]
async fn prepared_probe_keeps_account_and_endpoint_from_one_revision_after_removal() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
    let profiles = directory.path().join("profiles");
    let initial = snapshot(Arc::clone(&store), &profiles).expect("initial snapshot");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("probe listener");
    let endpoint = format!("https://{}/", listener.local_addr().expect("listener address"));
    let profile = endpoint_profile(&endpoint);
    let account = profile.id.clone();
    let added = mutate(
        Arc::clone(&store),
        &profiles,
        initial.revision,
        AccountRegistryMutation::Add(profile),
    )
    .expect("add account");
    let pending_store = Arc::clone(&store);
    let pending_profiles = profiles.clone();
    let pending =
        tokio::spawn(async move { snapshot_with_probe(pending_store, &pending_profiles).await });
    let (probe, _) = tokio::time::timeout(PROBE_START_TIMEOUT, listener.accept())
        .await
        .expect("probe deadline")
        .expect("endpoint probe");
    assert!(probe.peer_addr().expect("probe peer").ip().is_loopback());
    let (registry, added_revision) =
        store.load_configured_account_registry_revision().expect("added registry");
    assert_eq!(added.revision, added_revision);
    assert_eq!(registry.accounts().len(), 1);
    assert!(matches!(
        &registry.accounts()[0].credential,
        AccountCredentialReference::Endpoint { url } if url == &endpoint
    ));
    let (_, later_revision) = store
        .mutate_configured_account_registry(
            added_revision.clone(),
            AccountRegistryMutation::Remove(account),
        )
        .expect("remove account between preparation and probe");
    drop(probe);
    let probed = pending.await.expect("probe task").expect("probe prepared snapshot");
    assert_ne!(probed.revision, later_revision);
    assert_eq!(probed.revision, added_revision);
    assert_eq!(probed.accounts.len(), 1);
    assert_eq!(probed.accounts[0].id, ACCOUNT_ID);
    assert!(matches!(probed.accounts[0].availability, ModelProviderAvailability::Unreachable));
}

#[tokio::test]
async fn committed_mutation_reports_its_own_revision_after_peer_removal() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
    let profiles = directory.path().join("profiles");
    let initial = snapshot(Arc::clone(&store), &profiles).expect("initial snapshot");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("probe listener");
    let endpoint = format!("https://{}/", listener.local_addr().expect("listener address"));
    let profile = endpoint_profile(&endpoint);
    let account = profile.id.clone();
    let pending_store = Arc::clone(&store);
    let pending_profiles = profiles.clone();
    let pending = tokio::spawn(async move {
        mutate_with_probe(
            pending_store,
            &pending_profiles,
            initial.revision,
            AccountRegistryMutation::Add(profile),
        )
        .await
    });
    let (probe, _) = tokio::time::timeout(PROBE_START_TIMEOUT, listener.accept())
        .await
        .expect("probe deadline")
        .expect("endpoint probe");
    let (_, applied_revision) =
        store.load_configured_account_registry_revision().expect("applied registry");
    let (_, later_revision) = store
        .mutate_configured_account_registry(
            applied_revision.clone(),
            AccountRegistryMutation::Remove(account),
        )
        .expect("remove account");
    drop(probe);
    let applied = pending.await.expect("mutation task").expect("committed mutation snapshot");
    assert_ne!(applied_revision, later_revision);
    assert_eq!(applied.revision, applied_revision);
    assert_eq!(applied.accounts.len(), 1);
    assert_eq!(applied.accounts[0].id, ACCOUNT_ID);
    assert_eq!(applied.accounts[0].concurrency_cap, ACCOUNT_CAP);
    assert!(store.load_model_account_pool_state().expect("pool state").is_none());
}

#[test]
fn stale_reconciliation_preserves_newer_account_capacity() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
    let (_, initial_revision) =
        store.load_configured_account_registry_revision().expect("initial registry");
    let profile = endpoint_profile(LOOPBACK_ENDPOINT);
    let account = profile.id.clone();
    let (stale_registry, stale_revision) = store
        .mutate_configured_account_registry(initial_revision, AccountRegistryMutation::Add(profile))
        .expect("add account");
    assert!(
        reconcile_pool(Arc::clone(&store), &stale_registry, stale_revision.clone())
            .expect("initial reconciliation")
    );

    let (latest_registry, latest_revision) = store
        .mutate_configured_account_registry(
            stale_revision.clone(),
            AccountRegistryMutation::SetConcurrency { account, concurrency_cap: INCREASED_CAP },
        )
        .expect("increase capacity");
    assert!(
        reconcile_pool(Arc::clone(&store), &latest_registry, latest_revision)
            .expect("latest reconciliation")
    );
    let latest_pool = store.load_model_account_pool_state().expect("latest pool");

    assert!(
        !reconcile_pool(Arc::clone(&store), &stale_registry, stale_revision)
            .expect("stale reconciliation")
    );
    assert_eq!(store.load_model_account_pool_state().expect("preserved pool"), latest_pool);
    let statuses = AccountPool::load_existing(store, Arc::new(SystemAccountPoolClock))
        .expect("durable pool")
        .expect("configured pool")
        .snapshot()
        .expect("pool snapshot");
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].concurrency_cap, INCREASED_CAP);
}

#[test]
fn snapshot_reflects_registry_removal_after_pool_cleanup() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
    let profiles = directory.path().join("profiles");
    let initial = snapshot(Arc::clone(&store), &profiles).expect("initial snapshot");
    let profile = endpoint_profile(LOOPBACK_ENDPOINT);
    let account = profile.id.clone();
    let added = mutate(
        Arc::clone(&store),
        &profiles,
        initial.revision,
        AccountRegistryMutation::Add(profile),
    )
    .expect("add account");
    let (_, old_revision) =
        store.load_configured_account_registry_revision().expect("old registry");
    assert_eq!(old_revision, added.revision);
    let (_, new_revision) = store
        .mutate_configured_account_registry(
            old_revision.clone(),
            AccountRegistryMutation::Remove(account),
        )
        .expect("remove account between reads");
    assert!(store.load_model_account_pool_state().expect("pool state").is_none());
    assert_ne!(old_revision, new_revision);
    let fresh = snapshot(store, &profiles).expect("current snapshot");
    assert_eq!(fresh.revision, new_revision);
    assert!(fresh.accounts.is_empty());
}

#[test]
fn snapshot_reports_new_capacity_with_its_registry_revision() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
    let profiles = directory.path().join("profiles");
    let initial = snapshot(Arc::clone(&store), &profiles).expect("initial snapshot");
    let profile = endpoint_profile(LOOPBACK_ENDPOINT);
    let account = profile.id.clone();
    let added = mutate(
        Arc::clone(&store),
        &profiles,
        initial.revision,
        AccountRegistryMutation::Add(profile),
    )
    .expect("add account");
    let (_, old_revision) =
        store.load_configured_account_registry_revision().expect("old registry");
    assert_eq!(old_revision, added.revision);
    let increased = mutate(
        Arc::clone(&store),
        &profiles,
        old_revision.clone(),
        AccountRegistryMutation::SetConcurrency { account, concurrency_cap: INCREASED_CAP },
    )
    .expect("increase capacity between reads");
    assert_ne!(old_revision, increased.revision);
    let fresh = snapshot(store, &profiles).expect("current snapshot");
    assert_eq!(fresh.revision, increased.revision);
    assert_eq!(fresh.accounts[0].concurrency_cap, INCREASED_CAP);
}

#[test]
fn snapshot_marks_capacity_unavailable_until_pool_matches_committed_registry() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
    let profiles = directory.path().canonicalize().expect("canonical root").join("profiles");
    let initial = snapshot(Arc::clone(&store), &profiles).expect("initial snapshot");
    let mut profile = endpoint_profile(LOOPBACK_ENDPOINT);
    profile.credential = AccountCredentialReference::SubscriptionProfile;
    let profile_directory = profiles.join(profile.directory_name());
    std::fs::create_dir_all(&profile_directory).expect("profile directory");
    std::fs::write(profile_directory.join(CODEX_CREDENTIAL_FILE), VALID_CREDENTIAL_BYTES)
        .expect("credential");
    let account = profile.id.clone();
    let added = mutate(
        Arc::clone(&store),
        &profiles,
        initial.revision,
        AccountRegistryMutation::Add(profile),
    )
    .expect("add account");
    let (registry, revision) = store
        .mutate_configured_account_registry(
            added.revision,
            AccountRegistryMutation::SetConcurrency { account, concurrency_cap: INCREASED_CAP },
        )
        .expect("increase capacity before reconciliation");
    let pending = snapshot(Arc::clone(&store), &profiles).expect("pending snapshot");
    assert_eq!(pending.revision, revision);
    assert_eq!(pending.accounts.len(), 1);
    assert_eq!(pending.accounts[0].concurrency_cap, INCREASED_CAP);
    assert!(matches!(pending.accounts[0].availability, ModelProviderAvailability::Unavailable));
    assert_eq!(pending.available_capacity, 0);
    assert_eq!(pending.cooling_capacity, 0);

    assert!(reconcile_pool(Arc::clone(&store), &registry, revision).expect("reconcile"));
    let ready = snapshot(store, &profiles).expect("reconciled snapshot");
    assert_eq!(ready.accounts[0].concurrency_cap, INCREASED_CAP);
    assert!(matches!(ready.accounts[0].availability, ModelProviderAvailability::SignedIn));
    assert_eq!(ready.available_capacity, INCREASED_CAP);
}
