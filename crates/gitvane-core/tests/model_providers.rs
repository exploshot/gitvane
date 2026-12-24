use agents::{AccountPool, PoolAdmission, PoolPackage, SystemAccountPoolClock};
use gitvane_core::model_providers::{mutate, snapshot};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use shared_types::agent_runtime::AgentRunId;
use std::sync::Arc;
use store::{AccountRegistryMutation, open_app_sql_store};

const ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000097";
const ACCOUNT_TIMESTAMP: i64 = 1;
const INITIAL_CAP: usize = 1;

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
            key_account_use: KeyAccountUse::Unasked,
            run_limit: None,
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
