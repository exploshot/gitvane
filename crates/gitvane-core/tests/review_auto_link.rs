#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use gitvane_core::repository_provider_links::{
    ProviderEndpoint, REVIEW_TAB_AMBIGUOUS_LOCAL_LINK, REVIEW_TAB_NO_LOCAL_LINK,
    REVIEW_TAB_SELECTED_REMOTE_MISMATCH, RepositoryLinkDiscovery, ReviewFuture,
    ReviewTabRepositoryAdmission, link_review_tab_repository_impl, persist_review_tab_link,
    repository_link_discovery,
    resolve_review_tab_repository_impl as resolve_review_tab_repository_core,
};
use gitvane_core::review_drafts::ConnectedAccountIdentity;
use std::path::Path;
use store::{
    CommitOid, CredentialReference, LocalDirectoryPath, OutboxState, ProviderAccountRecord,
    ProviderHost, ProviderRepositoryRecord, PullRequestRecord, PullRequestState, RecordId,
    RepositoryProviderLinkOutcome, RepositoryRecord, ReviewDraftRecord, ReviewDraftVerdict,
    SqlStore, StoredDeployment, StoredProviderKind, WorktreePresence, WorktreeRecord,
    open_app_sql_store,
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
const REVIEW_FIXTURE_NUMBER: i32 = 14;
const REVIEW_FIXTURE_TIMESTAMP: i64 = 1;

struct TestReviewTabAdmission<F> {
    worktree: F,
    candidate_git_dirs: Option<Vec<String>>,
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
        .seed_provider_repository(ProviderRepositoryRecord {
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
        .seed_repository(RepositoryRecord {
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
        .seed_repository(RepositoryRecord {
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
        state: OutboxState::Queued,
        verdict: ReviewDraftVerdict::Pending,
        body: "saved comment".to_string(),
        updated_at: 1,
    };
    store.save_review_draft(original_draft.clone(), Vec::new(), None).await.expect("draft stored");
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
    let stale_save = store.save_review_draft(original_draft, Vec::new(), None).await;
    assert!(matches!(stale_save, Err(shared_errors::Error::Validation { .. })));
    let still_relinked = store
        .find_review_draft(stored.id)
        .await
        .expect("relinked draft lookup")
        .expect("relinked draft retained");
    assert_eq!(still_relinked.local_repository_id, replacement_id);
    let revision = store::review_draft_revision(&still_relinked, &[]).expect("draft revision");
    let mut replacement_save = still_relinked;
    replacement_save.body = "saved through replacement".to_string();
    store
        .save_review_draft(replacement_save.clone(), Vec::new(), Some(revision))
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
                state: OutboxState::Queued,
                verdict: ReviewDraftVerdict::Pending,
                body: "saved comment".to_string(),
                updated_at: REVIEW_FIXTURE_TIMESTAMP,
            },
            Vec::new(),
            None,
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
