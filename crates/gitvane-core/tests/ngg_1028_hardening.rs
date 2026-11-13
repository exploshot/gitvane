use std::fs::{File, create_dir_all, remove_file};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gitvane_core::cli_provider::resolve_linked_account;
use gitvane_core::repository_provider_links::{
    RemoteRepositoryIdentitySnapshot, RepositoryLinkDiscovery,
};
use gitvane_core::review_drafts::{
    StaleAnchorRequest, ensure_review_draft_anchor_plan_current, plan_review_draft_anchors,
    resolve_review_draft_anchors, validate_review_draft_anchor_resolutions,
};
use gitvane_core::stack_commands::{STACK_SERVICES, StackJobContext, delete_stack_impl};
use providers::contract::time::Clock;
use shared_errors::{Error, ReviewAnchorRejection, StackRejection};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::{AnchorResolution, DiffSide, STACK_SCHEMA_VERSION};
use store::{
    CommitOid, CredentialReference, DraftCommentRecord, LocalDirectoryPath, ProviderAccountRecord,
    ProviderHost, ProviderRepositoryRecord, PullRequestRecord, PullRequestState, RecordId,
    RepoRelativePath, RepositoryRecord, ReviewDraftRecord, ReviewDraftState, ReviewDraftVerdict,
    StackOperationRecord, StackOperationStateRecord, StackProvenanceRecord, StackRecord,
    StoredDeployment, StoredProviderKind, StoredStackOperationKind,
};

const HOST: &str = "git.example.test";
const DEFAULT_HTTPS_PORT: u16 = 443;
const NON_DEFAULT_HTTPS_PORT: u16 = 8443;
const ACCOUNT_NUMBER: &str = "42";
const STACK_ID: &str = "stack-1028";
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PREVIOUS_HEAD_OID: &str = "cccccccccccccccccccccccccccccccccccccccc";
const CREDENTIAL: &str = "keychain:git.example.test/test";
const INITIAL_TIMESTAMP: i64 = 1;
const OLD_SIDE_TARGET_LINE: u32 = 2;
const RELOCATED_BEYOND_OLD_SIDE: u32 = 4;
const EXPECTED_STALE_COMMENTS: usize = 1;
const REPLACEMENT_LINE: i32 = 20;
const FORGED_HEAD_OID: &str = "dddddddddddddddddddddddddddddddddddddddd";
const FORGED_LINE_START: u32 = 99;
const FORGED_LINE_END: u32 = 100;
const DRAFT_ANCHOR_PATH: &str = "src/lib.rs";

struct SavingClock {
    store: Arc<store::SqlStore>,
    draft: ReviewDraftRecord,
    comment: DraftCommentRecord,
    saved: AtomicBool,
}

impl Clock for SavingClock {
    fn unix_seconds(&self) -> shared_errors::Result<i64> {
        if !self.saved.swap(true, Ordering::SeqCst) {
            let store = Arc::clone(&self.store);
            let draft = self.draft.clone();
            let comment = self.comment.clone();
            std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .expect("clock runtime")
                            .block_on(store.save_review_draft(draft, vec![comment]))
                    })
                    .join()
                    .expect("clock thread")
            })?;
        }
        Ok(INITIAL_TIMESTAMP + 1)
    }
}

fn profile(web_origin: &str) -> ProviderProfile {
    let api_origin = format!("{web_origin}/api/v4");
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("gitlab|{api_origin}|{ACCOUNT_NUMBER}"),
            kind: ProviderKind::GitLab,
            deployment: ProviderDeployment::SelfHosted,
            account_id: ACCOUNT_NUMBER.to_owned(),
            login: "reviewer".to_owned(),
            api_origin,
            web_origin: web_origin.to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

fn profile_account(origin: &str) -> ProviderAccountRecord {
    ProviderAccountRecord {
        id: RecordId::generate().expect("account id"),
        provider_kind: StoredProviderKind::GitLab,
        deployment: StoredDeployment::SelfHosted,
        host: ProviderHost::parse(HOST).expect("provider host"),
        origin: origin.to_owned(),
        remote_account_id: ACCOUNT_NUMBER.to_owned(),
        credential_reference: CredentialReference::parse(CREDENTIAL).expect("credential"),
        login: Some("reviewer".to_owned()),
    }
}

async fn assert_profile_selected(
    target_origin: &str,
    remote_port: u16,
    mismatched_remote_port: Option<u16>,
) {
    let root = tempfile::tempdir().expect("fixture root");
    let sql = store::open_app_sql_store(root.path()).expect("fixture store");
    let origins = [
        format!("https://{HOST}:{DEFAULT_HTTPS_PORT}"),
        format!("https://{HOST}:{NON_DEFAULT_HTTPS_PORT}"),
        format!("https://{HOST}:{DEFAULT_HTTPS_PORT}/gitlab"),
    ];
    for origin in &origins {
        store::put_provider_profile(&sql, &profile(origin)).expect("profile stored");
    }
    let profiles = store::list_provider_profiles(&sql).expect("profiles listed");
    assert_eq!(profiles.profiles.len(), origins.len());
    let account = profile_account(target_origin);
    sql.upsert_provider_account(account.clone()).await.expect("account stored");
    sql.upsert_provider_repository(ProviderRepositoryRecord {
        id: RecordId::generate().expect("provider repository id"),
        provider_account_id: account.id,
        remote_repository_id: "repository-1028".to_owned(),
        display_name: "repository".to_owned(),
        full_path: "group/repository".to_owned(),
    })
    .await
    .expect("provider repository stored");
    let discovery = RepositoryLinkDiscovery {
        canonical_git_dir: root.path().join("repo/.git").to_str().expect("git path").to_owned(),
        identities: vec![RemoteRepositoryIdentitySnapshot {
            remote_name: "origin".to_owned(),
            host: HOST.to_owned(),
            port: remote_port,
            is_ssh: false,
            full_path: "group/repository".to_owned(),
        }],
        failures: Vec::new(),
    };
    if let Some(mismatched_remote_port) = mismatched_remote_port {
        let mut mismatched = discovery.clone();
        mismatched.identities[0].port = mismatched_remote_port;
        assert!(matches!(
            resolve_linked_account(&sql, mismatched).await,
            Err(Error::RecordNotFound { .. })
        ));
    }
    let selected = resolve_linked_account(&sql, discovery).await.expect("matching origin selected");
    assert_eq!(selected.profile.account.web_origin, target_origin);
}

#[tokio::test]
async fn cli_profile_match_distinguishes_ports() {
    assert_profile_selected(
        &format!("https://{HOST}:{NON_DEFAULT_HTTPS_PORT}"),
        NON_DEFAULT_HTTPS_PORT,
        Some(DEFAULT_HTTPS_PORT),
    )
    .await;
}

#[tokio::test]
async fn cli_profile_match_distinguishes_base_paths() {
    assert_profile_selected(
        &format!("https://{HOST}:{DEFAULT_HTTPS_PORT}/gitlab"),
        DEFAULT_HTTPS_PORT,
        None,
    )
    .await;
}

#[tokio::test]
async fn deleted_draft_comment_is_not_reported_as_relocated() {
    let root = tempfile::tempdir().expect("fixture root");
    let sql = store::open_app_sql_store(root.path()).expect("fixture store");
    let local_id = RecordId::generate().expect("local repository id");
    sql.upsert_repository(RepositoryRecord {
        id: local_id.clone(),
        canonical_git_dir: LocalDirectoryPath::parse(
            root.path().to_str().expect("fixture root path"),
        )
        .expect("canonical path"),
        display_name: "repository".to_owned(),
        last_opened_at: INITIAL_TIMESTAMP,
        pinned_rank: None,
    })
    .await
    .expect("local repository stored");
    let account = profile_account(&format!("https://{HOST}:443"));
    sql.upsert_provider_account(account.clone()).await.expect("account stored");
    let provider_repository_id = RecordId::generate().expect("provider repository id");
    sql.upsert_provider_repository(ProviderRepositoryRecord {
        id: provider_repository_id.clone(),
        provider_account_id: account.id,
        remote_repository_id: "repository-1028".to_owned(),
        display_name: "repository".to_owned(),
        full_path: "group/repository".to_owned(),
    })
    .await
    .expect("provider repository stored");
    let pull_request_id = RecordId::generate().expect("pull request id");
    sql.upsert_pull_request(PullRequestRecord {
        id: pull_request_id.clone(),
        provider_repository_id,
        remote_pull_request_id: "request-1028".to_owned(),
        number: 1,
        title: "Review".to_owned(),
        state: PullRequestState::Open,
        head_oid: CommitOid::parse(HEAD_OID).expect("head oid"),
        fetched_at: INITIAL_TIMESTAMP,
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
    let comment_id = RecordId::generate().expect("comment id");
    sql.save_review_draft(
        ReviewDraftRecord {
            id: draft_id.clone(),
            pull_request_id,
            local_repository_id: local_id,
            worktree_id: None,
            base_oid: CommitOid::parse(BASE_OID).expect("base oid"),
            head_oid: CommitOid::parse(HEAD_OID).expect("head oid"),
            state: ReviewDraftState::Drafting,
            verdict: ReviewDraftVerdict::Pending,
            body: "Review body".to_owned(),
            updated_at: INITIAL_TIMESTAMP,
        },
        vec![DraftCommentRecord {
            id: comment_id.clone(),
            review_draft_id: draft_id.clone(),
            path: RepoRelativePath::parse("src/lib.rs").expect("comment path"),
            side: store::DiffSide::Modified,
            line_start: 1,
            line_end: 2,
            context_hash: "context".to_owned(),
            body: "Comment".to_owned(),
            anchor_head_oid: CommitOid::parse(PREVIOUS_HEAD_OID).expect("previous head"),
            updated_at: INITIAL_TIMESTAMP,
        }],
    )
    .await
    .expect("draft saved");

    let plan =
        plan_review_draft_anchors(&sql, draft_id.as_str().to_owned()).await.expect("anchor plan");
    let requests = plan.stale_requests();
    assert!(requests.len() >= EXPECTED_STALE_COMMENTS);
    assert_eq!(requests.len(), EXPECTED_STALE_COMMENTS);
    assert!(sql.delete_draft_comment(comment_id.clone()).await.expect("comment deleted"));

    let result = ensure_review_draft_anchor_plan_current(&sql, &plan).await;
    assert!(matches!(
        result,
        Err(Error::RecordNotFound { table, detail })
            if table == store::engine::DRAFT_COMMENTS.name() && detail.contains(comment_id.as_str())
    ));
}

#[tokio::test]
async fn reconciliation_does_not_overwrite_a_replacement_draft_anchor() {
    let root = tempfile::tempdir().expect("fixture root");
    let sql = Arc::new(store::open_app_sql_store(root.path()).expect("fixture store"));
    let local_id = RecordId::generate().expect("local repository id");
    sql.upsert_repository(RepositoryRecord {
        id: local_id.clone(),
        canonical_git_dir: LocalDirectoryPath::parse(
            root.path().to_str().expect("fixture root path"),
        )
        .expect("canonical path"),
        display_name: "repository".to_owned(),
        last_opened_at: INITIAL_TIMESTAMP,
        pinned_rank: None,
    })
    .await
    .expect("local repository stored");
    let account = profile_account(&format!("https://{HOST}:443"));
    sql.upsert_provider_account(account.clone()).await.expect("account stored");
    let provider_repository_id = RecordId::generate().expect("provider repository id");
    sql.upsert_provider_repository(ProviderRepositoryRecord {
        id: provider_repository_id.clone(),
        provider_account_id: account.id,
        remote_repository_id: "repository-1183".to_owned(),
        display_name: "repository".to_owned(),
        full_path: "group/repository".to_owned(),
    })
    .await
    .expect("provider repository stored");
    let pull_request_id = RecordId::generate().expect("pull request id");
    sql.upsert_pull_request(PullRequestRecord {
        id: pull_request_id.clone(),
        provider_repository_id,
        remote_pull_request_id: "request-1183".to_owned(),
        number: 1,
        title: "Review".to_owned(),
        state: PullRequestState::Open,
        head_oid: CommitOid::parse(HEAD_OID).expect("head oid"),
        fetched_at: INITIAL_TIMESTAMP,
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
    let comment_id = RecordId::generate().expect("comment id");
    let draft = ReviewDraftRecord {
        id: draft_id.clone(),
        pull_request_id,
        local_repository_id: local_id,
        worktree_id: None,
        base_oid: CommitOid::parse(BASE_OID).expect("base oid"),
        head_oid: CommitOid::parse(HEAD_OID).expect("head oid"),
        state: ReviewDraftState::Drafting,
        verdict: ReviewDraftVerdict::Pending,
        body: "Review body".to_owned(),
        updated_at: INITIAL_TIMESTAMP,
    };
    let comment = DraftCommentRecord {
        id: comment_id.clone(),
        review_draft_id: draft_id.clone(),
        path: RepoRelativePath::parse("src/lib.rs").expect("comment path"),
        side: store::DiffSide::Modified,
        line_start: 1,
        line_end: 2,
        context_hash: "original-context".to_owned(),
        body: "Comment".to_owned(),
        anchor_head_oid: CommitOid::parse(PREVIOUS_HEAD_OID).expect("previous head"),
        updated_at: INITIAL_TIMESTAMP,
    };
    sql.save_review_draft(draft.clone(), vec![comment.clone()]).await.expect("draft saved");
    let plan =
        plan_review_draft_anchors(&sql, draft_id.as_str().to_owned()).await.expect("anchor plan");
    let requests = plan.stale_requests();
    assert!(requests.len() >= EXPECTED_STALE_COMMENTS);
    assert_eq!(requests.len(), EXPECTED_STALE_COMMENTS);

    let mut replacement_draft = draft;
    replacement_draft.updated_at = INITIAL_TIMESTAMP + 1;
    let mut replacement_comment = comment;
    replacement_comment.line_start = REPLACEMENT_LINE;
    replacement_comment.line_end = REPLACEMENT_LINE;
    replacement_comment.context_hash = "replacement-context".to_owned();
    replacement_comment.anchor_head_oid = CommitOid::parse(HEAD_OID).expect("head oid");
    replacement_comment.updated_at = INITIAL_TIMESTAMP + 1;
    let clock = SavingClock {
        store: Arc::clone(&sql),
        draft: replacement_draft,
        comment: replacement_comment,
        saved: AtomicBool::new(false),
    };
    clock.unix_seconds().expect("replacement saved");
    let result = ensure_review_draft_anchor_plan_current(&sql, &plan).await;
    assert!(matches!(result, Err(Error::Validation { .. })));
    let comments = sql.list_draft_comments(draft_id).await.expect("comments loaded");
    assert!(comments.len() >= EXPECTED_STALE_COMMENTS);
    assert_eq!(comments.len(), EXPECTED_STALE_COMMENTS);
    assert_eq!(comments[0].comment.line_start, REPLACEMENT_LINE);
    assert_eq!(comments[0].comment.context_hash, "replacement-context");
    assert_eq!(comments[0].anchor_state, store::AnchorState::Fresh);
}

#[tokio::test]
async fn forged_relocated_resolution_is_refused_without_persisting() {
    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    let repository = git2::Repository::init(&repo_path).expect("repository initialized");
    create_dir_all(repo_path.join("src")).expect("source directory");
    std::fs::write(repo_path.join(DRAFT_ANCHOR_PATH), "alpha\nneedle\nomega\n")
        .expect("previous source");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(DRAFT_ANCHOR_PATH)).expect("previous file staged");
    let previous_tree_id = index.write_tree().expect("previous tree id");
    let previous_tree = repository.find_tree(previous_tree_id).expect("previous tree");
    let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
    let previous_head = repository
        .commit(Some("HEAD"), &signature, &signature, "previous", &previous_tree, &[])
        .expect("previous commit");
    std::fs::write(repo_path.join(DRAFT_ANCHOR_PATH), "inserted\nalpha\nneedle\nomega\n")
        .expect("target source");
    index.add_path(Path::new(DRAFT_ANCHOR_PATH)).expect("target file staged");
    let target_tree_id = index.write_tree().expect("target tree id");
    let target_tree = repository.find_tree(target_tree_id).expect("target tree");
    let previous_commit = repository.find_commit(previous_head).expect("previous commit loaded");
    let target_head = repository
        .commit(Some("HEAD"), &signature, &signature, "target", &target_tree, &[&previous_commit])
        .expect("target commit");

    let sql = store::open_app_sql_store(root.path()).expect("fixture store");
    let local_id = RecordId::generate().expect("local repository id");
    sql.upsert_repository(RepositoryRecord {
        id: local_id.clone(),
        canonical_git_dir: LocalDirectoryPath::parse(repo_path.to_str().expect("repository path"))
            .expect("canonical path"),
        display_name: "repository".to_owned(),
        last_opened_at: INITIAL_TIMESTAMP,
        pinned_rank: None,
    })
    .await
    .expect("local repository stored");
    let account = profile_account(&format!("https://{HOST}:443"));
    sql.upsert_provider_account(account.clone()).await.expect("account stored");
    let provider_repository_id = RecordId::generate().expect("provider repository id");
    sql.upsert_provider_repository(ProviderRepositoryRecord {
        id: provider_repository_id.clone(),
        provider_account_id: account.id,
        remote_repository_id: "repository-1379".to_owned(),
        display_name: "repository".to_owned(),
        full_path: "group/repository".to_owned(),
    })
    .await
    .expect("provider repository stored");
    let pull_request_id = RecordId::generate().expect("pull request id");
    sql.upsert_pull_request(PullRequestRecord {
        id: pull_request_id.clone(),
        provider_repository_id,
        remote_pull_request_id: "request-1379".to_owned(),
        number: 1,
        title: "Review".to_owned(),
        state: PullRequestState::Open,
        head_oid: CommitOid::parse(&target_head.to_string()).expect("head oid"),
        fetched_at: INITIAL_TIMESTAMP,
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
    let comment_id = RecordId::generate().expect("comment id");
    sql.save_review_draft(
        ReviewDraftRecord {
            id: draft_id.clone(),
            pull_request_id,
            local_repository_id: local_id,
            worktree_id: None,
            base_oid: CommitOid::parse(&previous_head.to_string()).expect("base oid"),
            head_oid: CommitOid::parse(&target_head.to_string()).expect("target oid"),
            state: ReviewDraftState::Drafting,
            verdict: ReviewDraftVerdict::Pending,
            body: "Review body".to_owned(),
            updated_at: INITIAL_TIMESTAMP,
        },
        vec![DraftCommentRecord {
            id: comment_id.clone(),
            review_draft_id: draft_id.clone(),
            path: RepoRelativePath::parse(DRAFT_ANCHOR_PATH).expect("comment path"),
            side: store::DiffSide::Modified,
            line_start: 2,
            line_end: 2,
            context_hash: "context".to_owned(),
            body: "Comment".to_owned(),
            anchor_head_oid: CommitOid::parse(&previous_head.to_string()).expect("previous head"),
            updated_at: INITIAL_TIMESTAMP,
        }],
    )
    .await
    .expect("draft saved");

    let plan =
        plan_review_draft_anchors(&sql, draft_id.as_str().to_owned()).await.expect("anchor plan");
    let requests = plan.stale_requests();
    assert!(requests.len() >= EXPECTED_STALE_COMMENTS);
    assert_eq!(requests.len(), EXPECTED_STALE_COMMENTS);
    let repo_path = repo_path.to_str().expect("repository path");
    let mut resolutions = resolve_review_draft_anchors(
        repo_path.to_owned(),
        plan.base_oid().to_owned(),
        plan.head_oid().to_owned(),
        requests,
    )
    .expect("server resolution");
    let AnchorResolution::Relocated { anchor, .. } = &mut resolutions[0] else {
        panic!("fixture must relocate the anchor");
    };
    anchor.file_path = "src/foreign.rs".to_owned();
    anchor.head_oid = FORGED_HEAD_OID.to_owned();
    anchor.line_start = FORGED_LINE_START;
    anchor.line_end = FORGED_LINE_END;
    let result = validate_review_draft_anchor_resolutions(
        repo_path,
        plan.base_oid(),
        plan.head_oid(),
        plan.stale_requests(),
        resolutions,
    );
    assert!(matches!(
        result,
        Err(Error::ReviewAnchor { reason: ReviewAnchorRejection::ResolutionMismatch })
    ));
    let comments = sql.list_draft_comments(draft_id).await.expect("comments loaded");
    assert!(comments.len() >= EXPECTED_STALE_COMMENTS);
    assert_eq!(comments.len(), EXPECTED_STALE_COMMENTS);
    assert_eq!(comments[0].comment.id, comment_id);
    assert_eq!(comments[0].comment.line_start, 2);
    assert_eq!(comments[0].comment.anchor_head_oid.as_str(), previous_head.to_string());
    assert_eq!(comments[0].anchor_state, store::AnchorState::Stale);
}

#[test]
fn old_side_relocation_past_base_line_count_is_rejected() {
    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    let repository = git2::Repository::init(&repo_path).expect("repository initialized");
    std::fs::write(repo_path.join("file.txt"), "alpha\nneedle\nomega\n").expect("base source");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("file.txt")).expect("base file staged");
    let base_tree_id = index.write_tree().expect("base tree id");
    let base_tree = repository.find_tree(base_tree_id).expect("base tree");
    let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
    let base_oid = repository
        .commit(Some("HEAD"), &signature, &signature, "base", &base_tree, &[])
        .expect("base commit");
    std::fs::write(repo_path.join("file.txt"), "first\nsecond\nalpha\nneedle\nomega\n")
        .expect("head source");
    index.add_path(Path::new("file.txt")).expect("head file staged");
    let head_tree_id = index.write_tree().expect("head tree id");
    let head_tree = repository.find_tree(head_tree_id).expect("head tree");
    let base_commit = repository.find_commit(base_oid).expect("base commit loaded");
    let head_oid = repository
        .commit(Some("HEAD"), &signature, &signature, "head", &head_tree, &[&base_commit])
        .expect("head commit");
    let repo_path = repo_path.to_str().expect("repository path");
    let base_oid = base_oid.to_string();
    let head_oid = head_oid.to_string();
    let requests = vec![StaleAnchorRequest {
        path: "file.txt".to_owned(),
        side: DiffSide::Old,
        line_start: OLD_SIDE_TARGET_LINE,
        line_end: OLD_SIDE_TARGET_LINE,
        anchor_head_oid: base_oid.clone(),
    }];
    let resolutions = resolve_review_draft_anchors(
        repo_path.to_owned(),
        base_oid.clone(),
        head_oid.clone(),
        requests.clone(),
    )
    .expect("server resolution");
    assert!(!resolutions.is_empty());
    assert_eq!(resolutions.len(), requests.len());
    assert!(matches!(
        &resolutions[0],
        AnchorResolution::Relocated { anchor, .. }
            if anchor.side == DiffSide::Old
                && anchor.line_start == RELOCATED_BEYOND_OLD_SIDE
    ));
    let result = validate_review_draft_anchor_resolutions(
        repo_path,
        &base_oid,
        &head_oid,
        requests,
        resolutions,
    );
    assert!(matches!(
        result,
        Err(Error::ReviewAnchor { reason: ReviewAnchorRejection::RelocatedLineOutsideTargetDiff })
    ));
}

struct NoCancellation;

impl StackJobContext for NoCancellation {
    fn cancellation_requested(&self) -> shared_errors::Result<bool> {
        Ok(false)
    }

    fn complete_safe_point_cancellation(&self) -> shared_errors::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn refused_stack_deletion_preserves_restore_ref() {
    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    let repository = git2::Repository::init(&repo_path).expect("repository initialized");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree id");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    let commit_id = repository
        .commit(Some("refs/heads/main"), &signature, &signature, "Fixture", &tree, &[])
        .expect("commit");
    let sql =
        Arc::new(store::open_app_sql_store(&root.path().join("state")).expect("fixture store"));
    let repository_identity =
        git_engine::repository_identity(repo_path.to_str().expect("repository path"))
            .expect("repository identity")
            .to_str()
            .expect("repository identity path")
            .to_owned();
    sql.write_stack(StackRecord {
        id: STACK_ID.to_owned(),
        repository_identity: repository_identity.clone(),
        trunk_branch: "main".to_owned(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION as i32,
        provenance: StackProvenanceRecord::Native,
        nodes: Vec::new(),
        edges: Vec::new(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
        created_at_unix_ms: INITIAL_TIMESTAMP,
        updated_at_unix_ms: INITIAL_TIMESTAMP,
    })
    .await
    .expect("stack stored");
    let operation_id = RecordId::generate().expect("operation id");
    sql.begin_stack_operation(StackOperationRecord {
        id: operation_id.clone(),
        stack_id: STACK_ID.to_owned(),
        repository_identity: repository_identity.clone(),
        kind: StoredStackOperationKind::Restack,
        state: StackOperationStateRecord::Running,
        steps: Vec::new(),
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: INITIAL_TIMESTAMP,
        updated_at_unix_ms: INITIAL_TIMESTAMP,
    })
    .await
    .expect("operation stored");
    let restore_ref = format!(
        "{}{}/feature",
        git_engine::STACK_RESTACK_RESTORE_REF_PREFIX,
        operation_id.as_str()
    );
    repository.reference(&restore_ref, commit_id, false, "fixture").expect("restore ref");

    let deletion_store = Arc::clone(&sql);
    let result = tokio::task::spawn_blocking(move || {
        delete_stack_impl(
            &STACK_SERVICES,
            deletion_store,
            repo_path.to_str().expect("repository path").to_owned(),
            STACK_ID.to_owned(),
            repo_path,
            &NoCancellation,
        )
    })
    .await
    .expect("delete task");
    assert!(matches!(
        result,
        Err(Error::Stack {
            reason: StackRejection::IncompleteOperationsBlockDelete { stack_id }
        }) if stack_id == STACK_ID
    ));
    assert_eq!(
        repository.find_reference(&restore_ref).expect("restore ref retained").target(),
        Some(commit_id)
    );
    assert!(
        sql.load_stack(STACK_ID.to_owned(), repository_identity)
            .await
            .expect("stack lookup")
            .is_some()
    );
}

#[tokio::test]
async fn failed_restore_ref_deletion_keeps_stack_available_for_retry() {
    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    let repository = git2::Repository::init(&repo_path).expect("repository initialized");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree id");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    let commit_id = repository
        .commit(Some("refs/heads/main"), &signature, &signature, "Fixture", &tree, &[])
        .expect("commit");
    let sql =
        Arc::new(store::open_app_sql_store(&root.path().join("state")).expect("fixture store"));
    let repository_identity =
        git_engine::repository_identity(repo_path.to_str().expect("repository path"))
            .expect("repository identity")
            .to_str()
            .expect("repository identity path")
            .to_owned();
    sql.write_stack(StackRecord {
        id: STACK_ID.to_owned(),
        repository_identity: repository_identity.clone(),
        trunk_branch: "main".to_owned(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION as i32,
        provenance: StackProvenanceRecord::Native,
        nodes: Vec::new(),
        edges: Vec::new(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
        created_at_unix_ms: INITIAL_TIMESTAMP,
        updated_at_unix_ms: INITIAL_TIMESTAMP,
    })
    .await
    .expect("stack stored");
    let operation_id = RecordId::generate().expect("operation id");
    sql.begin_stack_operation(StackOperationRecord {
        id: operation_id.clone(),
        stack_id: STACK_ID.to_owned(),
        repository_identity: repository_identity.clone(),
        kind: StoredStackOperationKind::Restack,
        state: StackOperationStateRecord::Completed,
        steps: Vec::new(),
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: INITIAL_TIMESTAMP,
        updated_at_unix_ms: INITIAL_TIMESTAMP,
    })
    .await
    .expect("operation stored");
    let restore_ref = format!(
        "{}{}/feature",
        git_engine::STACK_RESTACK_RESTORE_REF_PREFIX,
        operation_id.as_str()
    );
    repository.reference(&restore_ref, commit_id, false, "fixture").expect("restore ref");
    let lock_path = repository.path().join(format!("{restore_ref}.lock"));
    create_dir_all(lock_path.parent().expect("lock parent")).expect("lock directory");
    File::create(&lock_path).expect("restore ref lock");

    let deletion_store = Arc::clone(&sql);
    let deletion_repo = repo_path.clone();
    let first_result = tokio::task::spawn_blocking(move || {
        delete_stack_impl(
            &STACK_SERVICES,
            deletion_store,
            deletion_repo.to_str().expect("repository path").to_owned(),
            STACK_ID.to_owned(),
            deletion_repo,
            &NoCancellation,
        )
    })
    .await
    .expect("first delete task");
    assert!(first_result.is_err());
    assert!(
        sql.load_stack(STACK_ID.to_owned(), repository_identity.clone())
            .await
            .expect("stack lookup")
            .is_some()
    );

    remove_file(lock_path).expect("remove restore ref lock");
    let deletion_store = Arc::clone(&sql);
    let deletion_repo = repo_path.clone();
    let retry_result = tokio::task::spawn_blocking(move || {
        delete_stack_impl(
            &STACK_SERVICES,
            deletion_store,
            deletion_repo.to_str().expect("repository path").to_owned(),
            STACK_ID.to_owned(),
            deletion_repo,
            &NoCancellation,
        )
    })
    .await
    .expect("retry delete task");
    assert!(retry_result.is_ok());
    assert!(repository.find_reference(&restore_ref).is_err());
    assert!(
        sql.load_stack(STACK_ID.to_owned(), repository_identity)
            .await
            .expect("stack lookup")
            .is_none()
    );
}
