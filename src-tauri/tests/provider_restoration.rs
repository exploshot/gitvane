use std::collections::HashSet;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

use tokio::sync::oneshot;

use ngg::provider_commands::ProviderService;
use providers::contract::{
    auth::{ApiCredentialStore, ApiToken},
    identity::AccountScope,
};
use shared_errors::{Error, Result};
use shared_types::WorktreeViewPatch;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use workspace_runtime::history_index::{HistoryAdmission, HistoryIndexService, HistoryOwner};
use workspace_runtime::jobs::{GitOperationKind, GitScheduler, named_job_for_scope};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const SQL_APP_DIRECTORY: &str = "app";
const GITHUB_HOST: &str = "github.com";
const MIXED_CASE_LOGIN: &str = "Reviewer-Mixed";
const FOREIGN_CREDENTIAL_REFERENCE: &str =
    "keychain:owner-v1-0000000000000000000000000000000000000000000000000000000000000000";
const VALIDATION_DETAIL_PREFIX: &str = "validation rejected input:";
const RECONCILIATION_WAIT: Duration = Duration::from_secs(5);
const FIRST_RECONCILIATION: u8 = 1;
const SUPERSEDED_RECONCILIATION: u8 = 2;
const LATEST_RECONCILIATION: u8 = 3;
const LOCAL_READ_DEADLINE: Duration = Duration::from_secs(2);
const RECENT_REPOSITORY_FIXTURE_COUNT: i64 = 3;
const LOCAL_REPOSITORY_POPULATION_FLOOR: usize = 2;
const RESTORED_SEARCH: &str = "saved workspace search";
const WORKSPACE_RESTORE_JOB: &str = "workspace-restore";
const MISSING_RESTORED_WORKSPACE: &str = "saved workspace view is missing";
const HISTORY_FIXTURE_COMMITS: usize = 3;
const HISTORY_INDEX_POPULATION_FLOOR: usize = 2;
const HISTORY_INDEX_DEADLINE: Duration = Duration::from_secs(5);
const HISTORY_INDEX_POLL: Duration = Duration::from_millis(20);

fn sql_store(directory: &tempfile::TempDir) -> Arc<store::SqlStore> {
    Arc::new(store::open_peer_sql_store(&directory.path().join(SQL_APP_DIRECTORY)).unwrap())
}

#[derive(Default)]
struct Credentials {
    present: Mutex<HashSet<String>>,
    loaded: Mutex<Vec<String>>,
    fail_disconnect: AtomicBool,
}
impl ApiCredentialStore for Credentials {
    fn load(&self, scope: &AccountScope) -> Result<ApiToken> {
        self.loaded.lock().unwrap().push(scope.id());
        if !self.present.lock().unwrap().contains(&scope.id()) {
            return Err(Error::Provider {
                provider: "fixture".into(),
                detail: "API credential is not connected".into(),
            });
        }
        ApiToken::new("fixture-credential-never-in-profile")
    }
    fn save(&self, scope: &AccountScope, _token: &ApiToken) -> Result<()> {
        self.present.lock().unwrap().insert(scope.id());
        Ok(())
    }
    fn disconnect(&self, scope: &AccountScope) -> Result<()> {
        if self.fail_disconnect.load(Ordering::SeqCst) {
            return Err(Error::Provider {
                provider: "fixture".into(),
                detail: "Keychain is locked".into(),
            });
        }
        self.present.lock().unwrap().remove(&scope.id());
        Ok(())
    }
}

struct StalledCredentials {
    started: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl ApiCredentialStore for StalledCredentials {
    fn load(&self, _scope: &AccountScope) -> Result<ApiToken> {
        self.started.send(()).map_err(|error| Error::Provider {
            provider: "fixture".into(),
            detail: error.to_string(),
        })?;
        self.release.lock().unwrap().recv().map_err(|error| Error::Provider {
            provider: "fixture".into(),
            detail: error.to_string(),
        })?;
        ApiToken::new("fixture-credential-never-in-profile")
    }

    fn save(&self, _scope: &AccountScope, _token: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _scope: &AccountScope) -> Result<()> {
        Ok(())
    }
}

struct StalledDisconnectCredentials {
    started: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl ApiCredentialStore for StalledDisconnectCredentials {
    fn load(&self, _scope: &AccountScope) -> Result<ApiToken> {
        Err(Error::CredentialStoreUnavailable {
            reason: shared_errors::CredentialStoreUnavailableReason::PromptPending,
        })
    }

    fn save(&self, _scope: &AccountScope, _token: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _scope: &AccountScope) -> Result<()> {
        self.started.send(()).map_err(|error| Error::Provider {
            provider: "fixture".into(),
            detail: error.to_string(),
        })?;
        self.release.lock().unwrap().recv().map_err(|error| Error::Provider {
            provider: "fixture".into(),
            detail: error.to_string(),
        })?;
        Ok(())
    }
}

#[tokio::test]
async fn stalled_keychain_deletion_does_not_delay_cached_account_or_inbox_listing() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    let saved = profile(1);
    let connection_id = saved.account.connection_id.clone();
    store::put_provider_profile(&database, &saved).unwrap();
    let scope = gitvane_core::provider_commands::profile_scope(&saved).unwrap();
    let registration =
        gitvane_core::provider_adapter::account_registration(&scope, &saved.account).unwrap();
    database.register_provider_account(registration).await.unwrap();
    let population = store::list_provider_profiles(&database).unwrap().profiles.len();
    assert!(population >= 1);
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let service = Arc::new(
        ProviderService::with_credentials(
            Arc::clone(&database),
            Arc::clone(&database),
            Arc::new(StalledDisconnectCredentials {
                started: started_tx,
                release: Mutex::new(release_rx),
            }),
        )
        .unwrap(),
    );
    let disconnecting = {
        let service = Arc::clone(&service);
        tokio::spawn(async move { service.disconnect(&connection_id).await })
    };
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(LOCAL_READ_DEADLINE))
        .await
        .unwrap()
        .unwrap();
    let accounts = tokio::time::timeout(LOCAL_READ_DEADLINE, service.cached_accounts())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(accounts.unavailable.len(), population);
    let (cached, reconnect) =
        tokio::time::timeout(LOCAL_READ_DEADLINE, service.cached_inbox_accounts())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(cached.len(), population);
    assert_eq!(reconnect.len(), population);
    assert!(!disconnecting.is_finished());
    release_tx.send(()).unwrap();
    disconnecting.await.unwrap().unwrap();
    assert!(store::list_provider_profiles(&database).unwrap().profiles.is_empty());
}

#[tokio::test]
async fn stalled_keychain_does_not_delay_cached_account_or_inbox_listing() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    store::put_provider_profile(&database, &profile(1)).unwrap();
    let population = store::list_provider_profiles(&database).unwrap().profiles.len();
    assert!(population >= 1);
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let credentials =
        Arc::new(StalledCredentials { started: started_tx, release: Mutex::new(release_rx) });
    let service = Arc::new(
        ProviderService::deferred_with_credentials(
            Arc::clone(&database),
            Arc::clone(&database),
            credentials,
        )
        .unwrap(),
    );
    let restoring = {
        let service = Arc::clone(&service);
        tokio::spawn(async move { service.restore().await })
    };
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(LOCAL_READ_DEADLINE))
        .await
        .unwrap()
        .unwrap();
    let accounts = tokio::time::timeout(LOCAL_READ_DEADLINE, service.cached_accounts())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(accounts.unavailable.len(), population);
    assert_eq!(
        accounts.unavailable[0].credential_store_reason,
        Some(shared_errors::CredentialStoreUnavailableReason::Slow)
    );
    let (cached, reconnect) =
        tokio::time::timeout(LOCAL_READ_DEADLINE, service.cached_inbox_accounts())
            .await
            .unwrap()
            .unwrap();
    assert!(cached.is_empty());
    assert_eq!(reconnect.len(), population);
    assert!(reconnect[0].credential_pending);
    release_tx.send(()).unwrap();
    restoring.await.unwrap().unwrap();
}

#[tokio::test]
async fn stalled_keychain_does_not_queue_recent_repository_workspace_or_history_reads() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    let recent_profile = RecentRepositoryProfile::Development;
    let entries = (1..=RECENT_REPOSITORY_FIXTURE_COUNT)
        .map(|index| RecentRepositoryEntry {
            path: directory
                .path()
                .join(format!("repository-{index}"))
                .to_string_lossy()
                .into_owned(),
            opened_at: index,
            availability: None,
            remote: None,
        })
        .collect::<Vec<_>>();
    workspace_runtime::recent_repositories::replace(&database, recent_profile, entries)
        .await
        .unwrap();
    let stored =
        workspace_runtime::recent_repositories::list(&database, recent_profile).await.unwrap();
    let population = stored.len();
    assert!(population >= LOCAL_REPOSITORY_POPULATION_FLOOR);
    let worktree = directory.path().join("workspace-checkout");
    let history_population = {
        let repository = git2::Repository::init(&worktree).unwrap();
        let tree_id = repository.treebuilder(None).unwrap().write().unwrap();
        let tree = repository.find_tree(tree_id).unwrap();
        let signature = git2::Signature::now("history fixture", "history@example.test").unwrap();
        let mut parent = None;
        for index in 0..HISTORY_FIXTURE_COMMITS {
            let parents =
                parent.iter().map(|id| repository.find_commit(*id).unwrap()).collect::<Vec<_>>();
            let references = parents.iter().collect::<Vec<_>>();
            parent = Some(
                repository
                    .commit(
                        Some("HEAD"),
                        &signature,
                        &signature,
                        &format!("history commit {index}"),
                        &tree,
                        &references,
                    )
                    .unwrap(),
            );
        }
        let mut revisions = repository.revwalk().unwrap();
        revisions.push_head().unwrap();
        revisions.collect::<std::result::Result<Vec<_>, _>>().unwrap().len()
    };
    assert!(history_population >= HISTORY_INDEX_POPULATION_FLOOR);
    store::patch_worktree_view_state(
        &database,
        &WorktreeViewPatch {
            worktree_path: worktree.to_string_lossy().into_owned(),
            changes: [("search".into(), serde_json::json!(RESTORED_SEARCH))].into(),
        },
    )
    .unwrap();
    store::put_provider_profile(&database, &profile(1)).unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let credentials =
        Arc::new(StalledCredentials { started: started_tx, release: Mutex::new(release_rx) });
    let service = Arc::new(
        ProviderService::deferred_with_credentials(
            Arc::clone(&database),
            Arc::clone(&database),
            credentials,
        )
        .unwrap(),
    );
    let restoring = {
        let service = Arc::clone(&service);
        tokio::spawn(async move { service.restore().await })
    };
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(LOCAL_READ_DEADLINE))
        .await
        .unwrap()
        .unwrap();
    assert!(!restoring.is_finished());
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let restore_job = named_job_for_scope(WORKSPACE_RESTORE_JOB, &worktree).unwrap();
    let restore_scope = worktree.clone();
    let view_store = Arc::clone(&database);
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&worktree).unwrap(),
            &worktree,
            GrantSource::UserDialog,
        )
        .unwrap();
    let admission = HistoryAdmission::new(
        Arc::clone(&scope),
        Arc::new(scope.admit(&worktree).unwrap()),
        HistoryOwner::in_process(),
    )
    .unwrap();
    let history = Arc::new(HistoryIndexService::new(
        Arc::new(store::open_in_memory().unwrap()),
        scope,
        scheduler.clone(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| Ok(())),
    ));
    let index_history = Arc::clone(&history);
    let index_admission = admission.clone();
    let index_repo = worktree.to_string_lossy().into_owned();
    let (recent, view, indexed) = tokio::join!(
        tokio::time::timeout(
            LOCAL_READ_DEADLINE,
            workspace_runtime::recent_repositories::load(&database, recent_profile, Vec::new()),
        ),
        tokio::time::timeout(
            LOCAL_READ_DEADLINE,
            scheduler.run(
                GitOperationKind::Read,
                Some(restore_scope),
                Some(restore_job.clone()),
                move |_| {
                    let read = store::get_worktree_view_state(&view_store, &worktree)?;
                    let state = read.state.ok_or_else(|| Error::Validation {
                        reason: MISSING_RESTORED_WORKSPACE.into(),
                    })?;
                    Ok(state.search)
                },
            ),
        ),
        tokio::time::timeout(
            HISTORY_INDEX_DEADLINE,
            tokio::task::spawn_blocking(move || {
                index_history.start_admitted_history(index_repo, None, index_admission, false)
            }),
        ),
    );
    let started_history = indexed.unwrap().unwrap().unwrap();
    let completed_history = tokio::time::timeout(HISTORY_INDEX_DEADLINE, async {
        loop {
            let status = history.progress(&admission, &started_history.snapshot)?;
            if status.is_complete {
                break Ok::<_, Error>(status);
            }
            tokio::time::sleep(HISTORY_INDEX_POLL).await;
        }
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(completed_history.indexed_count as usize, history_population);
    let recent = recent.unwrap().unwrap();
    assert_eq!(recent.len(), population);
    assert_eq!(recent, stored);
    assert_eq!(view.unwrap().unwrap(), RESTORED_SEARCH);
    assert!(matches!(
        scheduler.poll(&restore_job).unwrap().phase,
        shared_types::JobPhase::Succeeded
    ));
    assert!(!restoring.is_finished());
    release_tx.send(()).unwrap();
    restoring.await.unwrap().unwrap();
}

#[tokio::test]
async fn disconnect_during_keychain_approval_is_not_reversed_by_restore() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    let saved = profile(1);
    let connection_id = saved.account.connection_id.clone();
    store::put_provider_profile(&database, &saved).unwrap();
    let population = store::list_provider_profiles(&database).unwrap().profiles.len();
    assert!(population >= 1);
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let credentials =
        Arc::new(StalledCredentials { started: started_tx, release: Mutex::new(release_rx) });
    let service = Arc::new(
        ProviderService::deferred_with_credentials(
            Arc::clone(&database),
            Arc::clone(&database),
            credentials,
        )
        .unwrap(),
    );
    let restoring = {
        let service = Arc::clone(&service);
        tokio::spawn(async move { service.restore().await })
    };
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(LOCAL_READ_DEADLINE))
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(LOCAL_READ_DEADLINE, service.disconnect(&connection_id))
        .await
        .unwrap()
        .unwrap();
    release_tx.send(()).unwrap();
    let listing = restoring.await.unwrap().unwrap();
    let remaining = store::list_provider_profiles(&database).unwrap().profiles.len();
    assert_eq!(remaining, 0);
    assert_eq!(listing.accounts.len(), remaining);
    assert_eq!(listing.unavailable.len(), remaining);
}
fn profile(id: u64) -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|https://api.github.com:443|{id}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: id.to_string(),
            login: format!("reviewer-{id}"),
            api_origin: "https://api.github.com:443".into(),
            web_origin: "https://github.com:443".into(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

#[tokio::test]
async fn reopening_restores_exact_account_credentials_and_keeps_missing_profiles_visible() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    for id in [1, 2] {
        store::put_provider_profile(&database, &profile(id)).unwrap();
    }
    drop(database);
    let database = sql_store(&directory);
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    let service = ProviderService::with_credentials(
        Arc::clone(&database),
        sql_store(&directory),
        credentials.clone(),
    )
    .unwrap();
    let listing = service.accounts().await.unwrap();
    assert_eq!(listing.accounts.len(), 1);
    assert_eq!(listing.unavailable.len(), 1);
    assert_eq!(listing.accounts[0].connection_id, profile(1).account.connection_id);
    assert_eq!(listing.unavailable[0].connection_id, profile(2).account.connection_id);
    assert!(listing.unavailable[0].can_disconnect);
    assert_eq!(
        *credentials.loaded.lock().unwrap(),
        vec![profile(1).account.connection_id, profile(2).account.connection_id]
    );
    assert!(
        !serde_json::to_string(&listing).unwrap().contains("fixture-credential-never-in-profile")
    );
    credentials.present.lock().unwrap().insert(profile(2).account.connection_id);
    let retried = service.restore().await.unwrap();
    assert_eq!(retried.accounts.len(), 2);
    assert!(retried.unavailable.is_empty());
}

#[tokio::test]
async fn corrupt_profile_does_not_hide_a_valid_restored_account_or_touch_its_credential() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    store::put_provider_profile(&database, &profile(1)).unwrap();
    rusqlite::Connection::open(directory.path().join(SQL_APP_DIRECTORY).join("state.sqlite3"))
        .unwrap()
        .execute(
            "INSERT INTO durable_provider_profiles (record_key, payload) VALUES (?1, ?2)",
            ("corrupt", vec![99_u8]),
        )
        .unwrap();
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    let service =
        ProviderService::with_credentials(database, sql_store(&directory), credentials.clone())
            .unwrap();
    let listing = service.accounts().await.unwrap();
    assert_eq!(listing.accounts.len(), 1);
    assert_eq!(listing.unavailable.len(), 1);
    assert_eq!(listing.unavailable[0].connection_id, "corrupt");
    assert!(!listing.unavailable[0].can_disconnect);
    assert_eq!(*credentials.loaded.lock().unwrap(), vec![profile(1).account.connection_id]);
}

#[tokio::test]
async fn disconnect_removes_profile_and_keychain_and_allows_already_missing_credentials() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    for id in [1, 2] {
        store::put_provider_profile(&database, &profile(id)).unwrap();
    }
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    let service = ProviderService::with_credentials(
        Arc::clone(&database),
        sql_store(&directory),
        credentials.clone(),
    )
    .unwrap();
    assert_eq!(service.accounts().await.unwrap().accounts.len(), 1);
    assert_eq!(service.accounts().await.unwrap().unavailable.len(), 1);
    for id in [1, 2] {
        service.disconnect(&profile(id).account.connection_id).await.unwrap();
    }
    assert_eq!(credentials.present.lock().unwrap().len(), 0);
    assert_eq!(store::list_provider_profiles(&database).unwrap().profiles.len(), 0);
    let listing = service.restore().await.unwrap();
    assert_eq!(listing.accounts.len(), 0);
    assert_eq!(listing.unavailable.len(), 0);
}

#[tokio::test]
async fn failed_keychain_disconnect_keeps_profile_and_reports_an_unavailable_account() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    store::put_provider_profile(&database, &profile(1)).unwrap();
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    credentials.fail_disconnect.store(true, Ordering::SeqCst);
    let service = ProviderService::with_credentials(
        Arc::clone(&database),
        sql_store(&directory),
        credentials.clone(),
    )
    .unwrap();
    assert_eq!(service.accounts().await.unwrap().accounts.len(), 1);
    assert!(service.disconnect(&profile(1).account.connection_id).await.is_err());
    assert_eq!(store::list_provider_profiles(&database).unwrap().profiles.len(), 1);
    assert_eq!(credentials.present.lock().unwrap().len(), 1);
    let listing = service.accounts().await.unwrap();
    assert_eq!(listing.accounts.len(), 0);
    assert_eq!(listing.unavailable.len(), 1);
    assert!(listing.unavailable[0].detail.contains("Keychain is locked"));
    credentials.fail_disconnect.store(false, Ordering::SeqCst);
    service.disconnect(&profile(1).account.connection_id).await.unwrap();
    assert_eq!(store::list_provider_profiles(&database).unwrap().profiles.len(), 0);
}

#[tokio::test]
async fn repeated_restore_reuses_live_connections_without_rereading_the_keychain() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    for id in [1, 2] {
        store::put_provider_profile(&database, &profile(id)).unwrap();
    }
    let credentials = Arc::new(Credentials::default());
    for id in [1, 2] {
        credentials.present.lock().unwrap().insert(profile(id).account.connection_id);
    }
    let service = ProviderService::with_credentials(
        Arc::clone(&database),
        sql_store(&directory),
        credentials.clone(),
    )
    .unwrap();
    assert_eq!(credentials.loaded.lock().unwrap().len(), 2);

    let first = service.restore().await.unwrap();
    assert_eq!(first.accounts.len(), 2);
    assert!(first.unavailable.is_empty());
    assert_eq!(credentials.loaded.lock().unwrap().len(), 2);

    let second = service.restore().await.unwrap();
    assert_eq!(second.accounts.len(), 2);
    assert!(second.unavailable.is_empty());
    assert_eq!(credentials.loaded.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn restore_retries_missing_credentials_but_never_reloads_connected_ones() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    for id in [1, 2] {
        store::put_provider_profile(&database, &profile(id)).unwrap();
    }
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    let service = ProviderService::with_credentials(
        Arc::clone(&database),
        sql_store(&directory),
        credentials.clone(),
    )
    .unwrap();
    assert_eq!(credentials.loaded.lock().unwrap().len(), 2);

    let first = service.restore().await.unwrap();
    assert_eq!(first.accounts.len(), 1);
    assert_eq!(first.unavailable.len(), 1);
    assert_eq!(credentials.loaded.lock().unwrap().len(), 3);

    credentials.present.lock().unwrap().insert(profile(2).account.connection_id);
    let second = service.restore().await.unwrap();
    assert_eq!(second.accounts.len(), 2);
    assert!(second.unavailable.is_empty());
    assert_eq!(credentials.loaded.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn disconnect_drops_the_cached_connection_so_restore_cannot_resurrect_it() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    store::put_provider_profile(&database, &profile(1)).unwrap();
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    let service = ProviderService::with_credentials(
        Arc::clone(&database),
        sql_store(&directory),
        credentials.clone(),
    )
    .unwrap();
    assert_eq!(credentials.loaded.lock().unwrap().len(), 1);
    assert_eq!(service.restore().await.unwrap().accounts.len(), 1);
    assert_eq!(credentials.loaded.lock().unwrap().len(), 1);

    service.disconnect(&profile(1).account.connection_id).await.unwrap();
    let after = service.restore().await.unwrap();
    assert_eq!(after.accounts.len(), 0);
    assert!(after.unavailable.is_empty());
    assert_eq!(credentials.loaded.lock().unwrap().len(), 1);
}

// see NGG-358
#[tokio::test]
async fn restore_writes_the_provider_account_row_and_lists_its_id() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    let mut mixed = profile(1);
    mixed.account.login = MIXED_CASE_LOGIN.to_string();
    store::put_provider_profile(&database, &mixed).unwrap();
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(mixed.account.connection_id.clone());
    let sql = sql_store(&directory);
    let service =
        ProviderService::with_credentials(Arc::clone(&database), Arc::clone(&sql), credentials)
            .unwrap();
    assert!(sql.list_provider_accounts().await.unwrap().is_empty());

    let listing = service.restore().await.unwrap();
    let rows = sql.list_provider_accounts().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(listing.accounts.len(), 1);
    assert_eq!(listing.accounts[0].provider_account_id, rows[0].id.as_str());
    assert_eq!(listing.accounts[0].connection_id, mixed.account.connection_id);
    assert_eq!(rows[0].provider_kind, store::StoredProviderKind::GitHub);
    assert_eq!(rows[0].deployment, store::StoredDeployment::Cloud);
    assert_eq!(rows[0].host, store::ProviderHost::parse(GITHUB_HOST).unwrap());
    assert_eq!(rows[0].remote_account_id, mixed.account.account_id);
    assert_eq!(rows[0].login.as_deref(), Some(MIXED_CASE_LOGIN.to_ascii_lowercase().as_str()));

    let again = service.restore().await.unwrap();
    assert_eq!(sql.list_provider_accounts().await.unwrap().len(), 1);
    assert_eq!(again.accounts[0].provider_account_id, listing.accounts[0].provider_account_id);
    assert_eq!(
        service.accounts().await.unwrap().accounts[0].provider_account_id,
        listing.accounts[0].provider_account_id
    );
}

// see NGG-358
#[tokio::test]
async fn an_unregistrable_account_is_listed_unavailable_while_the_others_stay_connected() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    let credentials = Arc::new(Credentials::default());
    for id in [1, 2] {
        store::put_provider_profile(&database, &profile(id)).unwrap();
        credentials.present.lock().unwrap().insert(profile(id).account.connection_id.clone());
    }
    let sql = sql_store(&directory);
    sql.upsert_provider_account(store::ProviderAccountRecord {
        id: store::RecordId::generate().unwrap(),
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse(GITHUB_HOST).unwrap(),
        origin: format!("https://{}:443", GITHUB_HOST),
        remote_account_id: profile(1).account.account_id,
        credential_reference: store::CredentialReference::parse(FOREIGN_CREDENTIAL_REFERENCE)
            .unwrap(),
        login: None,
    })
    .await
    .unwrap();
    let service =
        ProviderService::with_credentials(Arc::clone(&database), Arc::clone(&sql), credentials)
            .unwrap();

    for listing in [service.restore().await.unwrap(), service.accounts().await.unwrap()] {
        assert_eq!(listing.accounts.len(), 1);
        assert_eq!(listing.accounts[0].connection_id, profile(2).account.connection_id);
        assert_eq!(listing.unavailable.len(), 1);
        assert_eq!(listing.unavailable[0].connection_id, profile(1).account.connection_id);
        assert!(listing.unavailable[0].can_disconnect);
        assert!(listing.unavailable[0].detail.starts_with(VALIDATION_DETAIL_PREFIX));
    }
    let rows = sql.list_provider_accounts().await.unwrap();
    assert_eq!(rows.len(), 2);
}

#[tokio::test]
async fn review_reconciliation_coalesces_requests_while_a_scan_is_running() {
    let directory = tempfile::tempdir().unwrap();
    let database = sql_store(&directory);
    let service = ProviderService::with_credentials(
        Arc::clone(&database),
        database,
        Arc::new(Credentials::default()),
    )
    .unwrap();
    let runs = Arc::new(Mutex::new(Vec::new()));
    let active = Arc::new(AtomicBool::new(false));
    let (started_tx, started_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (finished_tx, finished_rx) = oneshot::channel();

    let first_runs = Arc::clone(&runs);
    let first_active = Arc::clone(&active);
    service
        .enqueue_review_reconciliation(async move {
            first_runs.lock().unwrap().push(FIRST_RECONCILIATION);
            first_active.store(true, Ordering::SeqCst);
            started_tx.send(()).unwrap();
            release_rx.await.unwrap();
            first_active.store(false, Ordering::SeqCst);
        })
        .await;
    tokio::time::timeout(RECONCILIATION_WAIT, started_rx).await.unwrap().unwrap();

    let superseded_runs = Arc::clone(&runs);
    service
        .enqueue_review_reconciliation(async move {
            superseded_runs.lock().unwrap().push(SUPERSEDED_RECONCILIATION);
        })
        .await;
    let latest_runs = Arc::clone(&runs);
    let latest_active = Arc::clone(&active);
    service
        .enqueue_review_reconciliation(async move {
            assert!(!latest_active.load(Ordering::SeqCst));
            latest_runs.lock().unwrap().push(LATEST_RECONCILIATION);
            finished_tx.send(()).unwrap();
        })
        .await;

    let running = runs.lock().unwrap().clone();
    assert_eq!(running.len(), 1);
    assert_eq!(running, vec![FIRST_RECONCILIATION]);
    release_tx.send(()).unwrap();
    tokio::time::timeout(RECONCILIATION_WAIT, finished_rx).await.unwrap().unwrap();
    let completed = runs.lock().unwrap().clone();
    assert_eq!(completed.len(), 2);
    assert_eq!(completed, vec![FIRST_RECONCILIATION, LATEST_RECONCILIATION]);
}
