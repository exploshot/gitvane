use agents::{AccountPool, SystemAccountPoolClock};
use gitvane_core::model_providers::{
    ModelProviderAvailability, mutate, snapshot, snapshot_with_probe,
};
use shared_errors::{Error, MicroVmRefusal};
use shared_types::account_registry::{
    AccountCredentialReference, AccountProfile, AccountRegistry, AccountToolKind, KeyAccountUse,
};
use std::sync::Arc;
use std::time::Duration;
use store::AccountRegistryMutation;
use store::account_disk::{AccountDisk, FIRST_SIGN_IN};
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
const SIGNED_IN_MARKER: &str = "antigravity-signed-in";
const ACCOUNT_TIMESTAMP: i64 = 1;
const ACCOUNT_CAP: usize = 1;
const INCREASED_CAP: usize = 2;
const LOOPBACK_ENDPOINT: &str = "http://127.0.0.1:1";
const DISK_BYTES: u64 = 4096;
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
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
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

#[test]
fn an_antigravity_account_stays_when_its_disk_cannot_be_deleted() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
    let profiles = directory.path().join("profiles");
    let profile = AccountProfile {
        tool: AccountToolKind::Antigravity,
        credential: AccountCredentialReference::SubscriptionProfile,
        ..endpoint_profile(LOOPBACK_ENDPOINT)
    };
    let account = profile.id.clone();
    let blocker = profiles.join(profile.directory_name()).join(SIGNED_IN_MARKER);
    std::fs::create_dir_all(&blocker).expect("undeletable marker");
    let remove = |revision| {
        mutate(
            Arc::clone(&store),
            &profiles,
            revision,
            AccountRegistryMutation::Remove(account.clone()),
        )
    };
    let current = || store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(
            current().1,
            AccountRegistryMutation::Add(profile.clone()),
        )
        .expect("add account");
    assert!(remove(current().1).is_err());
    let (kept, revision) = current();
    assert_eq!(kept.accounts(), std::slice::from_ref(&profile));
    std::fs::remove_dir(&blocker).expect("remove blocker");
    remove(revision).expect("second try");
    assert!(current().0.accounts().is_empty());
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
fn removing_an_account_in_use_changes_nothing() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
    let profiles = directory.path().join("profiles");
    let initial = snapshot(Arc::clone(&store), &profiles).expect("initial snapshot");
    let profile = AccountProfile {
        credential: AccountCredentialReference::SubscriptionProfile,
        ..endpoint_profile(LOOPBACK_ENDPOINT)
    };
    let account = profile.id.clone();
    let sign_in_directory = profiles.join(profile.directory_name());
    let added = mutate(
        Arc::clone(&store),
        &profiles,
        initial.revision,
        AccountRegistryMutation::Add(profile),
    )
    .expect("add account");
    std::fs::create_dir_all(&sign_in_directory).expect("profile directory");
    let held =
        AccountDisk::lease(&sign_in_directory, AccountToolKind::Codex, FIRST_SIGN_IN, DISK_BYTES)
            .expect("sign-in in use");
    held.record_sign_in().expect("signed in");
    let removed = mutate(
        Arc::clone(&store),
        &profiles,
        added.revision.clone(),
        AccountRegistryMutation::Remove(account),
    );
    assert!(matches!(
        removed,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::AccountDiskInUse, .. })
    ));
    let (registry, revision) = store.load_configured_account_registry_revision().expect("registry");
    assert_eq!(revision, added.revision);
    assert_eq!(registry.accounts().len(), 1);
    assert!(held.path().is_file());
}
