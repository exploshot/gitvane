use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use std::sync::Arc;
use store::{AccountRegistryMutation, open_app_sql_store};
use workspace_runtime::model_providers::{ModelProviderAvailability, mutate, snapshot};

const ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000097";
const ACCOUNT_TIMESTAMP: i64 = 1;
const INITIAL_CAP: usize = 1;
const INCREASED_CAP: usize = 3;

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
    assert!(matches!(added.accounts[0].availability, ModelProviderAvailability::SignedOut));
    assert_eq!(added.available_capacity, 0);
    std::fs::create_dir_all(profile_directory).expect("profile directory");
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
    assert_eq!(increased.available_capacity, INCREASED_CAP);
    let removed = mutate(
        Arc::clone(&store),
        &profiles,
        increased.revision,
        AccountRegistryMutation::Remove(id),
    )
    .expect("remove account");
    assert!(removed.accounts.is_empty());
}
