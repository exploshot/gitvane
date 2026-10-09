use gitvane_core::repository_provider_links::{
    ProviderEndpoint, REVIEW_TAB_AMBIGUOUS_LOCAL_LINK, REVIEW_TAB_NO_LOCAL_LINK,
    REVIEW_TAB_NO_MATCHING_REMOTE, REVIEW_TAB_SELECTED_REMOTE_MISMATCH, RepositoryLinkDiscovery,
    ReviewFuture, ReviewTabRepositoryAdmission, link_review_tab_repository_impl,
    persist_review_tab_link, repository_link_discovery,
    resolve_review_tab_repository_impl as resolve_review_tab_repository_core,
};
use gitvane_core::review_drafts::ConnectedAccountIdentity;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::time::Duration;
use store::{
    CommitOid, CredentialReference, LocalDirectoryPath, ProviderAccountRecord, ProviderHost,
    ProviderRepositoryRecord, PullRequestRecord, PullRequestState, RecordId,
    RepositoryProviderLinkOutcome, RepositoryRecord, ReviewDraftRecord, ReviewDraftState,
    ReviewDraftVerdict, SqlStore, StoredDeployment, StoredProviderKind, WorktreePresence,
    WorktreeRecord, open_app_sql_store,
};
use tempfile::TempDir;

const HOST: &str = "github.com";
const FULL_PATH: &str = "exploshot/gitvane";
const MIXED_CASE_FULL_PATH: &str = "ExploShot/GitVane";
const OTHER_PATH: &str = "exploshot/other";
const REMOTE_ID: &str = "42";
const ACCOUNT_ID: &str = "1001";
const CREDENTIAL: &str =
    "keychain:owner-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FAILED_DISCOVERY_OPERATION: &str = "test_review_tab_discovery";
const FAILED_DISCOVERY_DETAIL: &str = "candidate remotes unavailable";
const LINK_RACE_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_HTTPS_PORT: u16 = 443;
const RELINK_TIMESTAMP: i64 = 2;
const REVIEW_FIXTURE_NUMBER: i32 = 14;
const REVIEW_FIXTURE_TIMESTAMP: i64 = 1;

struct TestReviewTabAdmission<F> {
    worktree: F,
    candidate_git_dirs: Option<Vec<String>>,
}

struct ObservedReviewTabAdmission {
    observed: Arc<tokio::sync::Notify>,
}

impl ReviewTabRepositoryAdmission for ObservedReviewTabAdmission {
    fn worktree(&self, git_dir: &Path) -> Result<Option<String>, shared_errors::Error> {
        granted_worktree(git_dir)
    }

    fn discover(
        &self,
        repo_path: String,
        git_dir: String,
    ) -> ReviewFuture<'_, RepositoryLinkDiscovery, shared_errors::Error> {
        Box::pin(async move {
            let discovery = repository_link_discovery(Path::new(&repo_path), Path::new(&git_dir));
            self.observed.notify_one();
            discovery
        })
    }

    fn persist<'a>(
        &'a self,
        store: &'a SqlStore,
        repository: RepositoryRecord,
        provider_repository: ProviderRepositoryRecord,
        expected_link: Option<store::RepositoryProviderLinkRecord>,
        endpoint: ProviderEndpoint,
        updated_at: i64,
    ) -> ReviewFuture<'a, RepositoryProviderLinkOutcome, shared_errors::Error> {
        Box::pin(async move {
            persist_review_tab_link(
                store,
                self,
                repository,
                provider_repository,
                expected_link,
                &endpoint,
                updated_at,
            )
            .await
        })
    }
}

struct FailingDiscoveryAdmission {
    failed_git_dir: String,
}

struct UnavailableRelinkAdmission;

impl ReviewTabRepositoryAdmission for UnavailableRelinkAdmission {
    fn worktree(&self, git_dir: &Path) -> Result<Option<String>, shared_errors::Error> {
        granted_worktree(git_dir)
    }

    fn discover(
        &self,
        repo_path: String,
        git_dir: String,
    ) -> ReviewFuture<'_, RepositoryLinkDiscovery, shared_errors::Error> {
        Box::pin(
            async move { repository_link_discovery(Path::new(&repo_path), Path::new(&git_dir)) },
        )
    }

    fn discover_for_relink(
        &self,
        repo_path: String,
        _git_dir: String,
    ) -> ReviewFuture<'_, RepositoryLinkDiscovery, shared_errors::Error> {
        Box::pin(async move {
            Err(shared_errors::Error::RepositoryNotInSession {
                path: Some(PathBuf::from(repo_path)),
            })
        })
    }

    fn persist<'a>(
        &'a self,
        store: &'a SqlStore,
        repository: RepositoryRecord,
        provider_repository: ProviderRepositoryRecord,
        expected_link: Option<store::RepositoryProviderLinkRecord>,
        endpoint: ProviderEndpoint,
        updated_at: i64,
    ) -> ReviewFuture<'a, RepositoryProviderLinkOutcome, shared_errors::Error> {
        Box::pin(async move {
            persist_review_tab_link(
                store,
                self,
                repository,
                provider_repository,
                expected_link,
                &endpoint,
                updated_at,
            )
            .await
        })
    }
}

struct RestoringGrantAdmission {
    old_git_dir: PathBuf,
    restored: Arc<AtomicBool>,
}

impl ReviewTabRepositoryAdmission for RestoringGrantAdmission {
    fn worktree(&self, git_dir: &Path) -> Result<Option<String>, shared_errors::Error> {
        if git_dir == self.old_git_dir.as_path() && !self.restored.load(Ordering::SeqCst) {
            return Ok(None);
        }
        granted_worktree(git_dir)
    }

    fn discover(
        &self,
        repo_path: String,
        git_dir: String,
    ) -> ReviewFuture<'_, RepositoryLinkDiscovery, shared_errors::Error> {
        Box::pin(
            async move { repository_link_discovery(Path::new(&repo_path), Path::new(&git_dir)) },
        )
    }

    fn persist<'a>(
        &'a self,
        store: &'a SqlStore,
        repository: RepositoryRecord,
        provider_repository: ProviderRepositoryRecord,
        expected_link: Option<store::RepositoryProviderLinkRecord>,
        endpoint: ProviderEndpoint,
        updated_at: i64,
    ) -> ReviewFuture<'a, RepositoryProviderLinkOutcome, shared_errors::Error> {
        Box::pin(async move {
            self.restored.store(true, Ordering::SeqCst);
            persist_review_tab_link(
                store,
                self,
                repository,
                provider_repository,
                expected_link,
                &endpoint,
                updated_at,
            )
            .await
        })
    }
}

impl ReviewTabRepositoryAdmission for FailingDiscoveryAdmission {
    fn worktree(&self, git_dir: &Path) -> Result<Option<String>, shared_errors::Error> {
        granted_worktree(git_dir)
    }

    fn discover(
        &self,
        repo_path: String,
        git_dir: String,
    ) -> ReviewFuture<'_, RepositoryLinkDiscovery, shared_errors::Error> {
        let failed_git_dir = self.failed_git_dir.clone();
        Box::pin(async move {
            if git_dir == failed_git_dir {
                return Err(shared_errors::Error::Repo {
                    operation: FAILED_DISCOVERY_OPERATION,
                    path: Some(PathBuf::from(git_dir)),
                    detail: FAILED_DISCOVERY_DETAIL.to_string(),
                });
            }
            repository_link_discovery(Path::new(&repo_path), Path::new(&git_dir))
        })
    }

    fn persist<'a>(
        &'a self,
        store: &'a SqlStore,
        repository: RepositoryRecord,
        provider_repository: ProviderRepositoryRecord,
        expected_link: Option<store::RepositoryProviderLinkRecord>,
        endpoint: ProviderEndpoint,
        updated_at: i64,
    ) -> ReviewFuture<'a, RepositoryProviderLinkOutcome, shared_errors::Error> {
        Box::pin(async move {
            persist_review_tab_link(
                store,
                self,
                repository,
                provider_repository,
                expected_link,
                &endpoint,
                updated_at,
            )
            .await
        })
    }
}

impl<F> ReviewTabRepositoryAdmission for TestReviewTabAdmission<F>
where
    F: Fn(&Path) -> Result<Option<String>, shared_errors::Error> + Sync,
{
    fn candidate_git_dirs(&self) -> Result<Option<Vec<String>>, shared_errors::Error> {
        Ok(self.candidate_git_dirs.clone())
    }

    fn worktree(&self, git_dir: &Path) -> Result<Option<String>, shared_errors::Error> {
        (self.worktree)(git_dir)
    }

    fn discover(
        &self,
        repo_path: String,
        git_dir: String,
    ) -> ReviewFuture<'_, RepositoryLinkDiscovery, shared_errors::Error> {
        Box::pin(async move {
            git_engine::discover_repository_root(Path::new(&git_dir), false)?;
            repository_link_discovery(Path::new(&repo_path), Path::new(&git_dir))
        })
    }

    fn persist<'a>(
        &'a self,
        store: &'a SqlStore,
        repository: RepositoryRecord,
        provider_repository: ProviderRepositoryRecord,
        expected_link: Option<store::RepositoryProviderLinkRecord>,
        endpoint: ProviderEndpoint,
        updated_at: i64,
    ) -> ReviewFuture<'a, RepositoryProviderLinkOutcome, shared_errors::Error> {
        Box::pin(async move {
            persist_review_tab_link(
                store,
                self,
                repository,
                provider_repository,
                expected_link,
                &endpoint,
                updated_at,
            )
            .await
        })
    }
}

async fn resolve_review_tab_repository_impl<F>(
    store: &SqlStore,
    identity: &ConnectedAccountIdentity,
    connection_id: &str,
    remote_id: &str,
    admitted_worktree: F,
) -> Result<(RecordId, String, Vec<shared_errors::Error>), shared_errors::Error>
where
    F: Fn(&Path) -> Result<Option<String>, shared_errors::Error> + Sync,
{
    resolve_review_tab_repository_core(
        store,
        identity,
        connection_id,
        remote_id,
        TestReviewTabAdmission { worktree: admitted_worktree, candidate_git_dirs: None },
    )
    .await
}

fn granted_worktree(git_dir: &Path) -> Result<Option<String>, shared_errors::Error> {
    if !git_dir.exists() {
        return Ok(None);
    }
    let root = git_engine::discover_repository_root(git_dir, false)?;
    if root == git_dir {
        return Ok(None);
    }
    Ok(Some(root.to_str().expect("worktree path").to_string()))
}

async fn fixture_with_path(
    full_path: &str,
) -> (TempDir, SqlStore, ConnectedAccountIdentity, RecordId) {
    let root = TempDir::new().expect("fixture directory");
    let store = open_app_sql_store(&root.path().join("state")).expect("fixture store");
    let account_id = RecordId::generate().expect("account id");
    let identity = ConnectedAccountIdentity {
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse(HOST).expect("host"),
        origin: providers::transport::origin::InstanceOrigin::parse(&format!("https://{HOST}"))
            .expect("fixture origin"),
        remote_account_id: ACCOUNT_ID.to_string(),
    };
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: identity.provider_kind,
            deployment: identity.deployment,
            host: identity.host.clone(),
            origin: identity.origin.canonical(),
            remote_account_id: identity.remote_account_id.clone(),
            credential_reference: CredentialReference::parse(CREDENTIAL).expect("credential"),
            login: None,
        })
        .await
        .expect("account stored");
    let provider_id = RecordId::generate().expect("provider repository id");
    store
        .upsert_provider_repository(ProviderRepositoryRecord {
            id: provider_id.clone(),
            provider_account_id: account_id,
            remote_repository_id: REMOTE_ID.to_string(),
            display_name: "gitvane".to_string(),
            full_path: full_path.to_string(),
        })
        .await
        .expect("provider repository stored");
    (root, store, identity, provider_id)
}

async fn fixture() -> (TempDir, SqlStore, ConnectedAccountIdentity, RecordId) {
    fixture_with_path(FULL_PATH).await
}

async fn known_clone(
    store: &SqlStore,
    root: &TempDir,
    name: &str,
    path: &str,
    record_worktree: bool,
) -> RecordId {
    let worktree = root.path().join(name);
    let repository = git2::Repository::init(&worktree).expect("clone initialized");
    repository.remote("origin", &format!("git@{HOST}:{path}.git")).expect("remote configured");
    let canonical = git_engine::repository_identity(worktree.to_str().expect("worktree path"))
        .expect("repository identity");
    let id = RecordId::generate().expect("local repository id");
    store
        .upsert_repository(RepositoryRecord {
            id: id.clone(),
            canonical_git_dir: LocalDirectoryPath::parse(canonical.to_str().expect("git dir"))
                .expect("local directory"),
            display_name: name.to_string(),
            last_opened_at: 1,
            pinned_rank: None,
        })
        .await
        .expect("known repository stored");
    store::record_authorized_repository(
        store,
        store::DurableGrantee::Gui,
        canonical.to_str().expect("git dir"),
        worktree.to_str().expect("worktree path"),
    )
    .expect("known repository granted");
    if record_worktree {
        store
            .upsert_worktree(WorktreeRecord {
                id: RecordId::generate().expect("worktree id"),
                repository_id: id.clone(),
                last_known_path: LocalDirectoryPath::parse(
                    worktree.to_str().expect("worktree path"),
                )
                .expect("worktree directory"),
                last_seen_at: 1,
                presence: WorktreePresence::Present,
            })
            .await
            .expect("known worktree stored");
    }
    id
}

async fn select_clone(
    store: &SqlStore,
    identity: &ConnectedAccountIdentity,
    root: &TempDir,
    name: &str,
) {
    let selected = root.path().join(name);
    let git_dir = git_engine::repository_identity(selected.to_str().expect("selected path"))
        .expect("selected identity");
    let discovery = repository_link_discovery(&selected, &git_dir).expect("selected remotes");
    link_review_tab_repository_impl(store, identity, "connection", REMOTE_ID, discovery)
        .await
        .expect("selected clone linked");
}

#[tokio::test]
async fn silently_links_an_open_clone_recorded_only_as_a_repository_grant() {
    let (root, store, identity, provider_id) = fixture().await;
    let worktree = root.path().join("open-clone");
    let repository = git2::Repository::init(&worktree).expect("clone initialized");
    repository.remote("origin", &format!("git@{HOST}:{FULL_PATH}.git")).expect("remote configured");
    let worktree_path = worktree.to_str().expect("worktree path");
    let git_dir = git_engine::repository_identity(worktree_path).expect("repository identity");
    let git_dir_path = git_dir.to_str().expect("git dir");
    store::record_authorized_repository(
        &store,
        store::DurableGrantee::Gui,
        git_dir_path,
        worktree_path,
    )
    .expect("open repository granted");
    assert_eq!(store.list_repositories().await.expect("known clones").len(), 0);
    assert_eq!(
        store::load_authorized_repositories(&store, store::DurableGrantee::Gui)
            .expect("grants loaded")
            .grants
            .len(),
        1
    );

    let (resolved, path, _) = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect("open clone resolved");
    assert_eq!(path, git_dir_path);
    assert_eq!(store.list_repositories().await.expect("linked clones").len(), 1);
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("link lookup")
        .expect("link persisted");
    assert_eq!(link.local_repository_id, resolved);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_review_tabs_share_the_granted_clones_local_repository_id() {
    let (root, store, identity, provider_id) = fixture().await;
    let worktree = root.path().join("open-clone");
    let repository = git2::Repository::init(&worktree).expect("clone initialized");
    repository.remote("origin", &format!("git@{HOST}:{FULL_PATH}.git")).expect("remote configured");
    let worktree_path = worktree.to_str().expect("worktree path");
    let git_dir = git_engine::repository_identity(worktree_path).expect("repository identity");
    let git_dir_path = git_dir.to_str().expect("git dir");
    store::record_authorized_repository(
        &store,
        store::DurableGrantee::Gui,
        git_dir_path,
        worktree_path,
    )
    .expect("open repository granted");
    assert_eq!(store.list_repositories().await.expect("known clones").len(), 0);

    let store = Arc::new(store);
    let identity = Arc::new(identity);
    let barrier = Arc::new(Barrier::new(2));
    let resolve =
        |store: Arc<SqlStore>, identity: Arc<ConnectedAccountIdentity>, barrier: Arc<Barrier>| {
            tokio::spawn(async move {
                resolve_review_tab_repository_impl(
                    &store,
                    &identity,
                    "connection",
                    REMOTE_ID,
                    move |git_dir| {
                        let worktree = granted_worktree(git_dir)?;
                        tokio::task::block_in_place(|| barrier.wait());
                        Ok(worktree)
                    },
                )
                .await
            })
        };
    let first = resolve(Arc::clone(&store), Arc::clone(&identity), Arc::clone(&barrier));
    let second = resolve(Arc::clone(&store), Arc::clone(&identity), Arc::clone(&barrier));
    let first_id = first.await.expect("first task completed").expect("first tab linked").0;
    let second_id = second.await.expect("second task completed").expect("second tab linked").0;
    assert_eq!(first_id, second_id);

    let provider_repository = store
        .find_provider_repository(provider_id.clone())
        .await
        .expect("provider repository lookup")
        .expect("provider repository");
    let stale_id = RecordId::generate().expect("stale caller id");
    assert_ne!(stale_id, first_id);
    let outcome = store
        .persist_repository_provider_link(
            RepositoryRecord {
                id: stale_id,
                canonical_git_dir: LocalDirectoryPath::parse(git_dir_path)
                    .expect("canonical git dir"),
                display_name: "open-clone".to_string(),
                last_opened_at: 1,
                pinned_rank: None,
            },
            provider_repository,
            1,
        )
        .await
        .expect("stale caller converged on linked clone");
    let RepositoryProviderLinkOutcome::Linked(link) = outcome else {
        panic!("same canonical path must reuse the linked local repository");
    };
    assert_eq!(link.local_repository_id, first_id);
    assert_eq!(store.list_repositories().await.expect("linked clones").len(), 1);
    let stored = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("link lookup")
        .expect("link persisted");
    assert_eq!(stored.local_repository_id, first_id);
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_link_adopts_a_concurrent_link_to_the_same_case_insensitive_clone_path() {
    let (root, store, identity, provider_id) = fixture().await;
    let worktree = root.path().join("open-clone");
    let repository = git2::Repository::init(&worktree).expect("clone initialized");
    repository.remote("origin", &format!("git@{HOST}:{FULL_PATH}.git")).expect("remote configured");
    let worktree_path = worktree.to_str().expect("worktree path");
    let git_dir = git_engine::repository_identity(worktree_path).expect("repository identity");
    let git_dir_path = git_dir.to_str().expect("git dir");
    store::record_authorized_repository(
        &store,
        store::DurableGrantee::Gui,
        git_dir_path,
        worktree_path,
    )
    .expect("open repository granted");
    let provider_repository = store
        .find_provider_repository(provider_id.clone())
        .await
        .expect("provider repository lookup")
        .expect("provider repository");
    let concurrent_id = RecordId::generate().expect("concurrent local id");
    let concurrent_repository = RepositoryRecord {
        id: concurrent_id.clone(),
        canonical_git_dir: LocalDirectoryPath::parse(&git_dir_path.to_ascii_uppercase())
            .expect("case variant path"),
        display_name: "open-clone".to_string(),
        last_opened_at: 1,
        pinned_rank: None,
    };

    let (resolved, _, _) =
        resolve_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, |git_dir| {
            let result = granted_worktree(git_dir)?;
            let outcome = tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(store.persist_repository_provider_link(
                    concurrent_repository.clone(),
                    provider_repository.clone(),
                    1,
                ))
            })
            .expect("concurrent link persisted");
            assert!(matches!(outcome, RepositoryProviderLinkOutcome::Linked(_)));
            Ok(result)
        })
        .await
        .expect("concurrent link adopted");
    assert_eq!(resolved, concurrent_id);
    assert_eq!(store.list_repositories().await.expect("linked clones").len(), 1);
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("link lookup")
        .expect("concurrent link retained");
    assert_eq!(link.local_repository_id, concurrent_id);
}

#[tokio::test]
async fn silently_links_the_only_known_clone_with_a_matching_remote() {
    let (root, store, identity, provider_id) = fixture().await;
    known_clone(&store, &root, "unrelated", OTHER_PATH, true).await;
    let local_id = known_clone(&store, &root, "matching", FULL_PATH, true).await;
    assert_eq!(store.list_repositories().await.expect("known clones").len(), 2);

    let (resolved, _, _) = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect("review repository resolved");
    assert_eq!(resolved, local_id);
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("link lookup")
        .expect("link persisted");
    assert_eq!(link.local_repository_id, local_id);
}

#[tokio::test]
async fn corrupt_saved_grant_does_not_hide_a_healthy_matching_clone() {
    let (root, store, identity, provider_id) = fixture().await;
    let local_id = known_clone(&store, &root, "matching", FULL_PATH, true).await;
    let database = root.path().join("state").join(store::SQL_DATABASE_FILE_NAME);
    let connection = rusqlite::Connection::open(database).expect("fixture database");
    connection
        .execute(
            "INSERT INTO durable_authorized_repositories (grantee, record_key, payload) VALUES (?1, ?2, ?3)",
            rusqlite::params!["gui", "0-corrupt-grant", vec![0xff_u8]],
        )
        .expect("corrupt grant inserted");

    let (resolved, _, recoveries) = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect("healthy clone linked despite corrupt grant");

    assert_eq!(resolved, local_id);
    assert_eq!(recoveries.len(), 1);
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("link lookup")
        .expect("link persisted");
    assert_eq!(link.local_repository_id, local_id);
}

#[tokio::test]
async fn mixed_case_cached_path_matches_lowercase_remote_for_auto_and_manual_links() {
    let (root, store, identity, provider_id) = fixture_with_path(MIXED_CASE_FULL_PATH).await;
    let local_id = known_clone(&store, &root, "automatic", FULL_PATH, true).await;
    let (resolved, _, _) = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect("mixed-case provider repository auto-linked");
    assert_eq!(resolved, local_id);
    assert!(
        store
            .find_repository_provider_link_by_provider_repository(provider_id)
            .await
            .expect("provider link lookup")
            .is_some()
    );

    let (root, store, identity, provider_id) = fixture_with_path(MIXED_CASE_FULL_PATH).await;
    let local_id = known_clone(&store, &root, "manual", FULL_PATH, true).await;
    let selected = root.path().join("manual");
    let git_dir = git_engine::repository_identity(selected.to_str().expect("selected path"))
        .expect("selected identity");
    let mut discovery = repository_link_discovery(&selected, &git_dir).expect("selected remotes");
    for remote in &mut discovery.identities {
        remote.host = HOST.to_ascii_uppercase();
    }
    link_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, discovery)
        .await
        .expect("mixed-case provider repository manually linked");
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("provider link lookup")
        .expect("provider link persisted");
    assert_eq!(link.local_repository_id, local_id);
}

#[tokio::test]
async fn links_a_known_clone_without_a_stored_worktree_record() {
    let (root, store, identity, _) = fixture().await;
    let local_id = known_clone(&store, &root, "matching", FULL_PATH, false).await;
    assert_eq!(store.list_repositories().await.expect("known repositories").len(), 1);
    assert_eq!(store.list_worktrees(local_id.clone()).await.expect("known worktrees").len(), 0);

    let (resolved, _, _) = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect("known clone resolved");
    assert_eq!(resolved, local_id);
}

#[tokio::test]
async fn skips_a_worktree_less_known_repository_and_links_the_matching_known_clone() {
    let (root, store, identity, _) = fixture().await;
    let bare_path = root.path().join("bare.git");
    git2::Repository::init_bare(&bare_path).expect("bare repository initialized");
    store
        .upsert_repository(RepositoryRecord {
            id: RecordId::generate().expect("bare repository id"),
            canonical_git_dir: LocalDirectoryPath::parse(bare_path.to_str().expect("bare path"))
                .expect("bare directory"),
            display_name: "bare".to_string(),
            last_opened_at: 1,
            pinned_rank: None,
        })
        .await
        .expect("bare repository stored");
    let local_id = known_clone(&store, &root, "matching", FULL_PATH, true).await;
    assert_eq!(store.list_repositories().await.expect("known repositories").len(), 2);

    let (resolved, _, _) = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect("matching clone resolved");
    assert_eq!(resolved, local_id);
}

#[tokio::test]
async fn leaves_an_unmatched_known_clone_unlinked() {
    let (root, store, identity, provider_id) = fixture().await;
    known_clone(&store, &root, "other", OTHER_PATH, true).await;
    assert_eq!(store.list_repositories().await.expect("known clones").len(), 1);

    let error = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect_err("no matching remote");
    assert!(error.to_string().contains(REVIEW_TAB_NO_MATCHING_REMOTE));
    assert!(
        store
            .find_repository_provider_link_by_provider_repository(provider_id)
            .await
            .expect("link lookup")
            .is_none()
    );
}

#[tokio::test]
async fn revoked_gui_grant_is_not_scanned_or_linked() {
    let (root, store, identity, provider_id) = fixture().await;
    let local_id = known_clone(&store, &root, "revoked", FULL_PATH, true).await;
    let repository =
        store.find_repository(local_id).await.expect("repository lookup").expect("repository");
    assert!(
        store::remove_authorized_repository(
            &store,
            store::DurableGrantee::Gui,
            repository.canonical_git_dir.as_str(),
        )
        .expect("grant revoked")
    );
    assert_eq!(store.list_repositories().await.expect("known repositories").len(), 1);
    assert_eq!(
        store::load_authorized_repositories(&store, store::DurableGrantee::Gui)
            .expect("grants loaded")
            .grants
            .len(),
        0
    );

    let error = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect_err("revoked clone refused");
    assert!(error.to_string().contains(REVIEW_TAB_NO_LOCAL_LINK));
    assert!(
        store
            .find_repository_provider_link_by_provider_repository(provider_id)
            .await
            .expect("link lookup")
            .is_none()
    );
}

#[tokio::test]
async fn durable_grant_without_a_live_session_grant_is_not_scanned() {
    let (root, store, identity, provider_id) = fixture().await;
    known_clone(&store, &root, "outside-session", FULL_PATH, true).await;
    assert_eq!(
        store::load_authorized_repositories(&store, store::DurableGrantee::Gui)
            .expect("grants loaded")
            .grants
            .len(),
        1
    );

    let error =
        resolve_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, |_| {
            Ok(None)
        })
        .await
        .expect_err("clone outside the live session refused");
    assert!(error.to_string().contains(REVIEW_TAB_NO_LOCAL_LINK));
    assert!(
        store
            .find_repository_provider_link_by_provider_repository(provider_id)
            .await
            .expect("link lookup")
            .is_none()
    );
}

#[tokio::test]
async fn manual_selection_of_a_different_repository_writes_no_link() {
    let (root, store, identity, provider_id) = fixture().await;
    let local_id = known_clone(&store, &root, "other", OTHER_PATH, true).await;
    let selected = root.path().join("other");
    let git_dir = git_engine::repository_identity(selected.to_str().expect("selected path"))
        .expect("selected identity");
    let discovery = repository_link_discovery(&selected, &git_dir).expect("selected remotes");

    let error =
        link_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, discovery)
            .await
            .expect_err("mismatched selection refused");
    assert!(error.to_string().contains(REVIEW_TAB_SELECTED_REMOTE_MISMATCH));
    assert!(
        store
            .find_repository_provider_link_by_provider_repository(provider_id)
            .await
            .expect("provider link lookup")
            .is_none()
    );
    assert!(
        store
            .find_repository_provider_link_by_local_repository(local_id)
            .await
            .expect("local link lookup")
            .is_none()
    );
}

#[tokio::test]
async fn leaves_multiple_matching_clones_for_manual_selection() {
    let (root, store, identity, provider_id) = fixture().await;
    let first_id = known_clone(&store, &root, "first", FULL_PATH, true).await;
    known_clone(&store, &root, "second", FULL_PATH, true).await;
    assert_eq!(store.list_repositories().await.expect("known clones").len(), 2);

    let error = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect_err("ambiguous matching remotes");
    assert!(error.to_string().contains(REVIEW_TAB_AMBIGUOUS_LOCAL_LINK));
    assert!(
        store
            .find_repository_provider_link_by_provider_repository(provider_id)
            .await
            .expect("link lookup")
            .is_none()
    );

    let selected = root.path().join("first");
    let git_dir = git_engine::repository_identity(selected.to_str().expect("selected path"))
        .expect("selected identity");
    let discovery = repository_link_discovery(&selected, &git_dir).expect("selected remotes");
    link_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, discovery)
        .await
        .expect("manual resolution");
    let (resolved, _, _) = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect("manually selected clone resolved");
    assert_eq!(resolved, first_id);
}

#[tokio::test]
async fn recovery_propagates_repository_path_check_errors() {
    let (root, store, identity, _) = fixture().await;
    let non_directory = root.path().join("not-a-directory");
    std::fs::write(&non_directory, "file").expect("non-directory path created");
    let inaccessible_path = non_directory.join("repository");
    let inaccessible_path_str = inaccessible_path.to_str().expect("repository path");
    store::record_authorized_repository(
        &store,
        store::DurableGrantee::Gui,
        "candidate-git-dir",
        inaccessible_path_str,
    )
    .expect("repository grant recorded");

    let result =
        resolve_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, |_| {
            Ok(Some(inaccessible_path_str.to_string()))
        })
        .await;

    assert!(matches!(
        result,
        Err(shared_errors::Error::Repo {
            operation: "check_repository_path",
            path: Some(path),
            ..
        }) if path == inaccessible_path
    ));
}

#[tokio::test]
async fn undiscoverable_candidate_prevents_unique_auto_link() {
    let (root, store, identity, provider_id) = fixture().await;
    known_clone(&store, &root, "first", FULL_PATH, true).await;
    known_clone(&store, &root, "second", FULL_PATH, true).await;
    let grants =
        store::load_authorized_repositories(&store, store::DurableGrantee::Gui).expect("grants");
    assert_eq!(grants.grants.len(), 2);
    let failed_git_dir = git_engine::repository_identity(
        root.path().join("second").to_str().expect("second clone path"),
    )
    .expect("second clone identity")
    .to_str()
    .expect("second git dir")
    .to_string();

    let error = resolve_review_tab_repository_core(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        FailingDiscoveryAdmission { failed_git_dir },
    )
    .await
    .expect_err("indeterminate candidate must prevent auto-link");
    assert!(matches!(
        error,
        shared_errors::Error::Repo { operation: FAILED_DISCOVERY_OPERATION, .. }
    ));
    assert!(
        store
            .find_repository_provider_link_by_provider_repository(provider_id)
            .await
            .expect("provider link lookup")
            .is_none()
    );
}

#[tokio::test]
async fn deleted_linked_clone_is_replaced_by_a_new_matching_open_clone() {
    let (root, store, identity, provider_id) = fixture().await;
    let deleted_id = known_clone(&store, &root, "deleted", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "deleted").await;
    let original_link = store
        .find_repository_provider_link_by_provider_repository(provider_id.clone())
        .await
        .expect("original link lookup")
        .expect("original link");
    assert_eq!(original_link.local_repository_id, deleted_id);
    std::fs::remove_dir_all(root.path().join("deleted")).expect("old clone removed");
    let replacement_id = known_clone(&store, &root, "replacement", FULL_PATH, true).await;

    let (resolved, _, _) = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect("new clone auto-linked");
    assert_eq!(resolved, replacement_id);
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("replacement link lookup")
        .expect("replacement link");
    assert_eq!(link.local_repository_id, replacement_id);
}

#[tokio::test]
async fn linked_clone_with_changed_remote_is_replaced_by_matching_clone() {
    let (root, store, identity, provider_id) = fixture().await;
    let old_id = known_clone(&store, &root, "changed", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "changed").await;
    let changed = git2::Repository::open(root.path().join("changed")).expect("linked clone");
    changed
        .remote_set_url("origin", &format!("git@{HOST}:{OTHER_PATH}.git"))
        .expect("remote changed");
    let replacement_id = known_clone(&store, &root, "replacement", FULL_PATH, true).await;

    let (resolved, _, _) = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect("matching clone auto-linked");
    assert_ne!(resolved, old_id);
    assert_eq!(resolved, replacement_id);
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("replacement link lookup")
        .expect("replacement link");
    assert_eq!(link.local_repository_id, replacement_id);
}

#[tokio::test]
async fn relink_recheck_treats_lost_admission_as_unavailable() {
    let (root, store, identity, provider_id) = fixture().await;
    known_clone(&store, &root, "old", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "old").await;
    let replacement_id = known_clone(&store, &root, "replacement", FULL_PATH, true).await;
    let original_link = store
        .find_repository_provider_link_by_provider_repository(provider_id.clone())
        .await
        .expect("original link lookup")
        .expect("original link");
    let replacement = store
        .find_repository(replacement_id.clone())
        .await
        .expect("replacement lookup")
        .expect("replacement repository");
    let provider_repository = store
        .find_provider_repository(provider_id.clone())
        .await
        .expect("provider repository lookup")
        .expect("provider repository");

    persist_review_tab_link(
        &store,
        &UnavailableRelinkAdmission,
        replacement,
        provider_repository,
        Some(original_link),
        &ProviderEndpoint { host: HOST.to_owned(), port: DEFAULT_HTTPS_PORT },
        RELINK_TIMESTAMP,
    )
    .await
    .expect("relink succeeds after old admission disappears");

    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("relinked lookup")
        .expect("relinked repository");
    assert_eq!(link.local_repository_id, replacement_id);
}

#[tokio::test]
async fn linked_clone_without_live_grant_keeps_link_until_grant_returns() {
    let (root, store, identity, provider_id) = fixture().await;
    let local_id = known_clone(&store, &root, "linked", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "linked").await;
    let original = store
        .find_repository_provider_link_by_provider_repository(provider_id.clone())
        .await
        .expect("link lookup")
        .expect("persisted link");

    let error =
        resolve_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, |_| {
            Ok(None)
        })
        .await
        .expect_err("linked clone outside live session refused");
    assert!(matches!(error, shared_errors::Error::RepositoryNotInSession { .. }));
    let retained = store
        .find_repository_provider_link_by_provider_repository(provider_id.clone())
        .await
        .expect("retained link lookup")
        .expect("link retained");
    assert_eq!(retained.id, original.id);

    let (resolved, _, _) = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect("restored grant resolves original link");
    assert_eq!(resolved, local_id);
    let restored = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("restored link lookup")
        .expect("original link still present");
    assert_eq!(restored.id, original.id);
}

#[tokio::test]
async fn linked_clone_metadata_error_preserves_the_stored_link() {
    let (root, store, identity, provider_id) = fixture().await;
    let local_id = known_clone(&store, &root, "linked", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "linked").await;
    let original = store
        .find_repository_provider_link_by_provider_repository(provider_id.clone())
        .await
        .expect("link lookup")
        .expect("persisted link");
    let blocker = root.path().join("metadata-blocker");
    std::fs::write(&blocker, "file").expect("metadata blocker written");
    let repository = store
        .find_repository(local_id.clone())
        .await
        .expect("repository lookup")
        .expect("repository exists");
    store
        .upsert_repository(RepositoryRecord {
            canonical_git_dir: LocalDirectoryPath::parse(
                blocker.join(".git").to_str().expect("blocked git directory path"),
            )
            .expect("blocked git directory"),
            ..repository
        })
        .await
        .expect("repository path updated");

    let error =
        resolve_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, |_| {
            Ok(None)
        })
        .await
        .expect_err("metadata error propagated");
    assert!(matches!(error, shared_errors::Error::Repo { .. }));
    let retained = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("retained link lookup")
        .expect("link retained");
    assert_eq!(retained.id, original.id);
}

#[tokio::test]
async fn ungranted_link_relinks_the_only_live_matching_clone_and_rebinds_draft() {
    let (root, store, identity, provider_id) = fixture().await;
    let old_id = known_clone(&store, &root, "old", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "old").await;
    let original_link = store
        .find_repository_provider_link_by_provider_repository(provider_id.clone())
        .await
        .expect("original link lookup")
        .expect("original link");
    let replacement_id = known_clone(&store, &root, "replacement", FULL_PATH, true).await;
    let old_git_dir =
        git_engine::repository_identity(root.path().join("old").to_str().expect("old clone path"))
            .expect("old clone identity");
    let pull_request_id = RecordId::generate().expect("pull request id");
    let head_oid = CommitOid::parse(HEAD_OID).expect("head oid");
    store
        .upsert_pull_request(PullRequestRecord {
            id: pull_request_id.clone(),
            provider_repository_id: provider_id.clone(),
            remote_pull_request_id: "pr-14".to_string(),
            number: 14,
            title: "ungranted clone draft".to_string(),
            state: PullRequestState::Open,
            head_oid: head_oid.clone(),
            fetched_at: 1,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: Default::default(),

            display: Default::default(),
        })
        .await
        .expect("pull request stored");
    let draft_id = RecordId::generate().expect("draft id");
    store
        .save_review_draft(
            ReviewDraftRecord {
                id: draft_id.clone(),
                pull_request_id,
                local_repository_id: old_id,
                worktree_id: None,
                base_oid: CommitOid::parse(BASE_OID).expect("base oid"),
                head_oid,
                state: ReviewDraftState::Drafting,
                verdict: ReviewDraftVerdict::Pending,
                body: "saved comment".to_string(),
                updated_at: 1,
            },
            Vec::new(),
        )
        .await
        .expect("draft stored");

    let (resolved, _, _) =
        resolve_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, |git_dir| {
            if git_dir == old_git_dir.as_path() { Ok(None) } else { granted_worktree(git_dir) }
        })
        .await
        .expect("live replacement linked");

    assert_eq!(resolved, replacement_id);
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("replacement link lookup")
        .expect("replacement link");
    assert_eq!(link.id, original_link.id);
    assert_eq!(link.local_repository_id, replacement_id);
    let draft = store.find_review_draft(draft_id).await.expect("draft lookup").expect("draft");
    assert_eq!(draft.local_repository_id, replacement_id);
    assert_eq!(draft.body, "saved comment");
}

#[tokio::test]
async fn restored_grant_keeps_original_link_after_replacement_scan() {
    let (root, store, identity, provider_id) = fixture().await;
    let original_id = known_clone(&store, &root, "old", FULL_PATH, true).await;
    known_clone(&store, &root, "replacement", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "old").await;
    let original = store
        .find_repository_provider_link_by_provider_repository(provider_id.clone())
        .await
        .expect("original link lookup")
        .expect("original link");
    let old_git_dir =
        git_engine::repository_identity(root.path().join("old").to_str().expect("old clone path"))
            .expect("old clone identity");
    let restored = Arc::new(AtomicBool::new(false));
    let admission = RestoringGrantAdmission { old_git_dir, restored: Arc::clone(&restored) };

    let (resolved, _, _) =
        resolve_review_tab_repository_core(&store, &identity, "connection", REMOTE_ID, admission)
            .await
            .expect("restored grant resolves original link");

    assert!(restored.load(Ordering::SeqCst));
    assert_eq!(resolved, original_id);
    let retained = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("retained link lookup")
        .expect("retained link");
    assert_eq!(retained, original);
}

#[tokio::test(flavor = "multi_thread")]
async fn ungranted_auto_relink_preserves_concurrent_manual_selection() {
    let (root, store, identity, provider_id) = fixture().await;
    known_clone(&store, &root, "old", FULL_PATH, true).await;
    known_clone(&store, &root, "automatic", FULL_PATH, true).await;
    let selected_id = known_clone(&store, &root, "selected", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "old").await;
    let old_git_dir =
        git_engine::repository_identity(root.path().join("old").to_str().expect("old clone path"))
            .expect("old clone identity");
    let selected = root.path().join("selected");
    let selected_git_dir =
        git_engine::repository_identity(selected.to_str().expect("selected path"))
            .expect("selected identity");
    let selected_discovery =
        repository_link_discovery(&selected, &selected_git_dir).expect("selected remotes");
    let automatic_git_dir = git_engine::repository_identity(
        root.path().join("automatic").to_str().expect("automatic path"),
    )
    .expect("automatic identity");

    let error =
        resolve_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, |git_dir| {
            if git_dir == old_git_dir.as_path() || git_dir == selected_git_dir.as_path() {
                return Ok(None);
            }
            if git_dir == automatic_git_dir.as_path() {
                tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(link_review_tab_repository_impl(
                        &store,
                        &identity,
                        "connection",
                        REMOTE_ID,
                        selected_discovery.clone(),
                    ))
                })?;
            }
            granted_worktree(git_dir)
        })
        .await
        .expect_err("concurrent manual selection retained");

    assert!(error.to_string().contains("repository provider link changed during automatic relink"));
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("link lookup")
        .expect("manual link retained");
    assert_eq!(link.local_repository_id, selected_id);
}

#[tokio::test]
async fn auto_relinked_clone_owns_existing_persisted_review_draft() {
    let (root, store, identity, provider_id) = fixture().await;
    let old_id = known_clone(&store, &root, "old", FULL_PATH, true).await;
    let old_worktrees = store.list_worktrees(old_id.clone()).await.expect("old worktree lookup");
    assert_eq!(old_worktrees.len(), 1);
    select_clone(&store, &identity, &root, "old").await;
    let pull_request_id = RecordId::generate().expect("pull request id");
    let head_oid = CommitOid::parse(HEAD_OID).expect("head oid");
    store
        .upsert_pull_request(PullRequestRecord {
            id: pull_request_id.clone(),
            provider_repository_id: provider_id.clone(),
            remote_pull_request_id: "pr-14".to_string(),
            number: 14,
            title: "review draft relink".to_string(),
            state: PullRequestState::Open,
            head_oid: head_oid.clone(),
            fetched_at: 1,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: Default::default(),

            display: Default::default(),
        })
        .await
        .expect("pull request stored");
    let draft_id = RecordId::generate().expect("draft id");
    let original_draft = ReviewDraftRecord {
        id: draft_id.clone(),
        pull_request_id: pull_request_id.clone(),
        local_repository_id: old_id,
        worktree_id: Some(old_worktrees[0].id.clone()),
        base_oid: CommitOid::parse(BASE_OID).expect("base oid"),
        head_oid,
        state: ReviewDraftState::Drafting,
        verdict: ReviewDraftVerdict::Pending,
        body: "saved comment".to_string(),
        updated_at: 1,
    };
    store.save_review_draft(original_draft.clone(), Vec::new()).await.expect("draft stored");
    std::fs::remove_dir_all(root.path().join("old")).expect("old clone removed");
    let replacement_id = known_clone(&store, &root, "replacement", FULL_PATH, true).await;

    let (resolved, _, _) = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect("replacement auto-linked");
    assert_eq!(resolved, replacement_id);
    let stored = store.find_review_draft(draft_id).await.expect("draft lookup").expect("draft");
    assert_eq!(stored.local_repository_id, replacement_id);
    assert_eq!(stored.worktree_id, None);
    assert_eq!(stored.body, "saved comment");
    let stale_save = store.save_review_draft(original_draft, Vec::new()).await;
    assert!(matches!(stale_save, Err(shared_errors::Error::Validation { .. })));
    let still_relinked = store
        .find_review_draft(stored.id)
        .await
        .expect("relinked draft lookup")
        .expect("relinked draft retained");
    assert_eq!(still_relinked.local_repository_id, replacement_id);
    let mut replacement_save = still_relinked;
    replacement_save.body = "saved through replacement".to_string();
    store
        .save_review_draft(replacement_save.clone(), Vec::new())
        .await
        .expect("replacement clone saves draft");
    let through_pull_request = store
        .list_review_drafts_for_pull_request(pull_request_id)
        .await
        .expect("drafts for relinked pull request");
    assert_eq!(through_pull_request.len(), 1);
    assert_eq!(through_pull_request[0].local_repository_id, replacement_id);
    assert_eq!(through_pull_request[0].body, replacement_save.body);
}

#[tokio::test]
async fn manual_selection_replaces_a_live_existing_provider_link() {
    let (root, store, identity, provider_id) = fixture().await;
    let first_id = known_clone(&store, &root, "first", FULL_PATH, true).await;
    let second_id = known_clone(&store, &root, "second", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "first").await;
    let original_link = store
        .find_repository_provider_link_by_provider_repository(provider_id.clone())
        .await
        .expect("original link lookup")
        .expect("original link");
    assert_eq!(original_link.local_repository_id, first_id);

    select_clone(&store, &identity, &root, "second").await;
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("relinked provider lookup")
        .expect("relinked provider");
    assert_eq!(link.id, original_link.id);
    assert_eq!(link.local_repository_id, second_id);
    assert!(
        store
            .find_repository_provider_link_by_local_repository(first_id)
            .await
            .expect("old local link lookup")
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_resolution_preserves_a_concurrent_manual_relink() {
    let (root, store, identity, provider_id) = fixture().await;
    let old_id = known_clone(&store, &root, "old", FULL_PATH, true).await;
    let selected_id = known_clone(&store, &root, "selected", FULL_PATH, true).await;
    known_clone(&store, &root, "another", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "old").await;
    let original = store
        .find_repository_provider_link_by_provider_repository(provider_id.clone())
        .await
        .expect("original link lookup")
        .expect("original link");
    assert_eq!(original.local_repository_id, old_id);
    let changed = git2::Repository::open(root.path().join("old")).expect("old clone");
    changed
        .remote_set_url("origin", &format!("git@{HOST}:{OTHER_PATH}.git"))
        .expect("old remote changed");
    let selected_path = root.path().join("selected");
    let selected_git_dir =
        git_engine::repository_identity(selected_path.to_str().expect("selected path"))
            .expect("selected identity");
    let selected_discovery =
        repository_link_discovery(&selected_path, &selected_git_dir).expect("selected remotes");
    let old_git_dir =
        git_engine::repository_identity(root.path().join("old").to_str().expect("old path"))
            .expect("old identity");

    let error =
        resolve_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, |git_dir| {
            if git_dir == old_git_dir.as_path() {
                tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(link_review_tab_repository_impl(
                        &store,
                        &identity,
                        "connection",
                        REMOTE_ID,
                        selected_discovery.clone(),
                    ))
                })?;
            }
            granted_worktree(git_dir)
        })
        .await
        .expect_err("stale resolution observes changed link");

    assert!(error.to_string().contains("stale repository provider link changed"));
    let retained = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("retained link lookup")
        .expect("manual link retained");
    assert_eq!(retained.id, original.id);
    assert_eq!(retained.local_repository_id, selected_id);
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_cleanup_keeps_a_link_that_becomes_valid_while_waiting_for_guard() {
    let (root, store, identity, provider_id) = fixture().await;
    let local_id = known_clone(&store, &root, "selected", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "selected").await;
    let original = store
        .find_repository_provider_link_by_provider_repository(provider_id.clone())
        .await
        .expect("original link lookup")
        .expect("original link");
    let selected = git2::Repository::open(root.path().join("selected")).expect("selected clone");
    selected
        .remote_set_url("origin", &format!("git@{HOST}:{OTHER_PATH}.git"))
        .expect("selected remote changed");
    let guard = store.lock_provider_repository(provider_id.clone()).await.expect("provider guard");
    let store = Arc::new(store);
    let identity = Arc::new(identity);
    let observed = Arc::new(tokio::sync::Notify::new());
    let resolver = tokio::spawn({
        let store = Arc::clone(&store);
        let identity = Arc::clone(&identity);
        let observed = Arc::clone(&observed);
        async move {
            resolve_review_tab_repository_core(
                &store,
                &identity,
                "connection",
                REMOTE_ID,
                ObservedReviewTabAdmission { observed },
            )
            .await
        }
    });
    tokio::time::timeout(LINK_RACE_TIMEOUT, observed.notified())
        .await
        .expect("initial invalid discovery observed");
    selected
        .remote_set_url("origin", &format!("git@{HOST}:{FULL_PATH}.git"))
        .expect("selected remote restored");
    drop(guard);

    let (resolved, _, _) = tokio::time::timeout(LINK_RACE_TIMEOUT, resolver)
        .await
        .expect("resolution completed")
        .expect("resolver task completed")
        .expect("valid link retained");
    assert_eq!(resolved, local_id);
    let retained = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("retained link lookup")
        .expect("retained link");
    assert_eq!(retained, original);
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_discovery_does_not_replace_a_concurrent_manual_link() {
    let (root, store, identity, provider_id) = fixture().await;
    known_clone(&store, &root, "automatic", FULL_PATH, true).await;
    let selected_path = root.path().join("selected");
    let selected = git2::Repository::init(&selected_path).expect("selected clone initialized");
    selected
        .remote("origin", &format!("git@{HOST}:{FULL_PATH}.git"))
        .expect("selected remote configured");
    let selected_git_dir =
        git_engine::repository_identity(selected_path.to_str().expect("selected path"))
            .expect("selected identity");
    let selected_discovery =
        repository_link_discovery(&selected_path, &selected_git_dir).expect("selected remotes");

    let error =
        resolve_review_tab_repository_impl(&store, &identity, "connection", REMOTE_ID, |git_dir| {
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(link_review_tab_repository_impl(
                    &store,
                    &identity,
                    "connection",
                    REMOTE_ID,
                    selected_discovery.clone(),
                ))
            })?;
            granted_worktree(git_dir)
        })
        .await
        .expect_err("concurrent manual selection takes precedence");

    assert!(error.to_string().contains(REVIEW_TAB_AMBIGUOUS_LOCAL_LINK));
    let retained = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("retained link lookup")
        .expect("manual link retained");
    let selected_repository = store
        .find_repository(retained.local_repository_id)
        .await
        .expect("selected repository lookup")
        .expect("selected repository retained");
    assert_eq!(
        selected_repository.canonical_git_dir.as_str(),
        selected_git_dir.to_str().expect("selected git dir")
    );
}

#[tokio::test]
async fn stale_link_without_replacement_returns_precondition_and_allows_manual_link() {
    let (root, store, identity, provider_id) = fixture().await;
    known_clone(&store, &root, "deleted", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "deleted").await;
    std::fs::remove_dir_all(root.path().join("deleted")).expect("old clone removed");

    let error = resolve_review_tab_repository_impl(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        granted_worktree,
    )
    .await
    .expect_err("no live clone remains");
    assert!(error.to_string().contains(REVIEW_TAB_NO_LOCAL_LINK));
    assert!(
        store
            .find_repository_provider_link_by_provider_repository(provider_id.clone())
            .await
            .expect("stale link lookup")
            .is_none()
    );

    let replacement_id = known_clone(&store, &root, "selected", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "selected").await;
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("manual link lookup")
        .expect("manual link");
    assert_eq!(link.local_repository_id, replacement_id);
}

#[tokio::test]
async fn selected_resolution_preserves_missing_link_owned_outside_scope_and_its_draft() {
    let (root, store, identity, provider_id) = fixture().await;
    let owner_id = known_clone(&store, &root, "owner", FULL_PATH, true).await;
    known_clone(&store, &root, "selected", FULL_PATH, true).await;
    select_clone(&store, &identity, &root, "owner").await;
    let original_link = store
        .find_repository_provider_link_by_provider_repository(provider_id.clone())
        .await
        .expect("original link lookup")
        .expect("original link");
    let pull_request_id = RecordId::generate().expect("pull request id");
    let head_oid = CommitOid::parse(HEAD_OID).expect("head oid");
    store
        .upsert_pull_request(PullRequestRecord {
            id: pull_request_id.clone(),
            provider_repository_id: provider_id.clone(),
            remote_pull_request_id: REMOTE_ID.to_string(),
            number: REVIEW_FIXTURE_NUMBER,
            title: "selected resolution scope".to_string(),
            state: PullRequestState::Open,
            head_oid: head_oid.clone(),
            fetched_at: REVIEW_FIXTURE_TIMESTAMP,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: Default::default(),

            display: Default::default(),
        })
        .await
        .expect("pull request stored");
    let draft_id = RecordId::generate().expect("draft id");
    store
        .save_review_draft(
            ReviewDraftRecord {
                id: draft_id.clone(),
                pull_request_id,
                local_repository_id: owner_id.clone(),
                worktree_id: None,
                base_oid: CommitOid::parse(BASE_OID).expect("base oid"),
                head_oid,
                state: ReviewDraftState::Drafting,
                verdict: ReviewDraftVerdict::Pending,
                body: "saved comment".to_string(),
                updated_at: REVIEW_FIXTURE_TIMESTAMP,
            },
            Vec::new(),
        )
        .await
        .expect("draft stored");
    std::fs::remove_dir_all(root.path().join("owner")).expect("owner clone removed");
    let selected_git_dir = git_engine::repository_identity(
        root.path().join("selected").to_str().expect("selected clone path"),
    )
    .expect("selected repository identity");

    let error = resolve_review_tab_repository_core(
        &store,
        &identity,
        "connection",
        REMOTE_ID,
        TestReviewTabAdmission {
            worktree: granted_worktree,
            candidate_git_dirs: Some(vec![
                selected_git_dir.to_str().expect("selected git directory").to_string(),
            ]),
        },
    )
    .await
    .expect_err("selected repository cannot take a missing unadmitted link");

    assert!(matches!(error, shared_errors::Error::RepositoryNotInSession { .. }));
    let current_link = store
        .find_repository_provider_link_by_provider_repository(provider_id)
        .await
        .expect("current link lookup")
        .expect("original link retained");
    assert_eq!(current_link, original_link);
    let draft = store.find_review_draft(draft_id).await.expect("draft lookup").expect("draft");
    assert_eq!(draft.local_repository_id, owner_id);
    assert_eq!(draft.body, "saved comment");
}
