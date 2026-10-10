use std::sync::Arc;

use gitvane_core::provider_adapter::Adapter;
use gitvane_core::provider_service::{Connection, ProviderService};
use gitvane_core::review_analysis::{
    ReviewFileRepository, get_review_analysis_manifest, get_review_analysis_page,
    get_review_precompute_progress, project_review_file, rank_pull_request_inbox,
    resolve_review_file_repository, resolve_review_pull_request_id,
};
use gitvane_core::review_hotspots::{ReviewHotspotWindow, analyze_with_repository_hotspots};
use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{AccountId, AccountScope, Deployment, ProviderInstance},
};
use providers::github::GithubAdapter;
use providers::transport::{ApiClient, HttpTransport, ResponseFuture, origin::InstanceOrigin};
use reqwest::Request;
use review_analysis::ReviewOrderRuleInput;
use shared_errors::Error;
use shared_errors::ReviewOrderRuleSource;
use shared_types::{
    ReviewAnalysisInventory, ReviewAnalysisScope, ReviewChangeKind, ReviewFile,
    ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile,
    ReviewLineUnavailableReason, ReviewNodeRanking, ReviewOrderRuleTable, ReviewPriority,
    WorkspaceReview, provider::ProviderKind,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::review_precompute::ReviewPrecomputeQueue;

const STORE_DIRECTORY: &str = "app";
const MISSING_CHECKOUT: &str = "/unavailable/review-checkout";
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const HOST: &str = "github.com";
const API_ORIGIN: &str = "https://api.github.com";
const WEB_ORIGIN: &str = "https://github.com";
const REMOTE_ID: &str = "42";
const REMOTE_ACCOUNT_ID: &str = "1001";
const CONNECTION_ID: &str = "fixture-connection";
const FULL_PATH: &str = "fixture/repository";
const CREDENTIAL_REFERENCE: &str = "keychain:fixture";
const HOTSPOT_REVIEW_TIME: i64 = 1_700_000_100;
const FIRST_REVIEW_FILE: &str = "docs/alpha.md";
const SECOND_REVIEW_FILE: &str = "notes/beta.md";

fn commit_hotspot_review(repository: &git2::Repository) -> String {
    let mut index = repository.index().expect("review index");
    for path in [FIRST_REVIEW_FILE, SECOND_REVIEW_FILE] {
        index.add_path(std::path::Path::new(path)).expect("stage review file");
    }
    index.write().expect("write review index");
    let tree_oid = index.write_tree().expect("review tree oid");
    let tree = repository.find_tree(tree_oid).expect("review tree");
    let signature = git2::Signature::new(
        "Review fixture",
        "review@example.test",
        &git2::Time::new(HOTSPOT_REVIEW_TIME, 0),
    )
    .expect("review signature");
    let parent = repository.head().ok().and_then(|head| head.peel_to_commit().ok());
    let oid = match parent {
        Some(parent) => repository
            .commit(Some("HEAD"), &signature, &signature, "review", &tree, &[&parent])
            .expect("review commit"),
        None => repository
            .commit(Some("HEAD"), &signature, &signature, "review", &tree, &[])
            .expect("initial review commit"),
    };
    oid.to_string()
}

#[test]
fn repository_hotspots_change_order_and_broken_history_records_unavailability() {
    let directory = tempfile::tempdir().expect("review fixture directory");
    let repository = git2::Repository::init(directory.path()).expect("review repository");
    for file in [FIRST_REVIEW_FILE, SECOND_REVIEW_FILE] {
        let path = directory.path().join(file);
        std::fs::create_dir_all(path.parent().expect("review file parent"))
            .expect("review file directory");
        std::fs::write(path, "before\n").expect("initial review file");
    }
    let base_oid = commit_hotspot_review(&repository);
    std::fs::write(
        directory.path().join(SECOND_REVIEW_FILE),
        "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n",
    )
    .expect("hotspot history file");
    commit_hotspot_review(&repository);
    std::fs::write(directory.path().join(FIRST_REVIEW_FILE), "after\n").expect("first review file");
    std::fs::write(directory.path().join(SECOND_REVIEW_FILE), "after\n")
        .expect("second review file");
    let head_oid = commit_hotspot_review(&repository);
    let inventory = ReviewAnalysisInventory {
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitHub,
            provider_account_id: "account".to_owned(),
            provider_repository_id: "repository".to_owned(),
            pull_request_id: "request".to_owned(),
            base_oid,
            head_oid,
        },
        completeness: ReviewInventoryCompleteness::Complete,
        files: [FIRST_REVIEW_FILE, SECOND_REVIEW_FILE]
            .into_iter()
            .enumerate()
            .map(|(index, path)| ReviewInventoryFile {
                id: format!("file-{index}"),
                path: path.to_owned(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::Complete,
            })
            .collect(),
    };
    let path = directory.path().to_str().expect("review repository path");
    let (baseline, _) = review_analysis::analyze_pull_request_with_rules_and_publication(
        path,
        &inventory,
        &ReviewOrderRuleTable::default(),
        &ReviewOrderRuleSource::Global,
        &mut |_, _, _, _| Ok(()),
        &mut |_| Ok("baseline".to_owned()),
        &mut |_| Ok(()),
    )
    .expect("baseline review analysis");
    assert_eq!(baseline.files.len(), inventory.files.len());
    let baseline_first = baseline
        .files
        .iter()
        .find(|file| file.path == FIRST_REVIEW_FILE)
        .expect("first baseline file");
    let baseline_second = baseline
        .files
        .iter()
        .find(|file| file.path == SECOND_REVIEW_FILE)
        .expect("second baseline file");
    assert!(baseline_first.ranking.order_rank < baseline_second.ranking.order_rank);
    let mut published = Vec::new();
    let (analysis, _) = analyze_with_repository_hotspots(
        path,
        &inventory,
        ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &ReviewOrderRuleSource::Global,
        },
        ReviewHotspotWindow { analyzed_at: HOTSPOT_REVIEW_TIME, checkpoint: &|| Ok(()) },
        &mut |_, _, _, _| Ok(()),
        &mut |_| Ok("generation".to_owned()),
        &mut |page| {
            published.push(page);
            Ok(())
        },
    )
    .expect("published review analysis");
    assert_eq!(analysis.files.len(), inventory.files.len());
    let published_files = published.iter().flat_map(|page| &page.files).collect::<Vec<_>>();
    assert_eq!(published_files.len(), inventory.files.len());
    assert!(!published_files.is_empty());
    let first = published_files
        .iter()
        .find(|file| file.path == FIRST_REVIEW_FILE)
        .expect("first published file");
    let second = published_files
        .iter()
        .find(|file| file.path == SECOND_REVIEW_FILE)
        .expect("second published file");
    assert!(second.ranking.order_rank < first.ranking.order_rank);
    std::fs::write(directory.path().join(".git/refs/heads/broken"), format!("{HEAD_OID}\n"))
        .expect("broken unrelated ref");
    assert!(git_engine::get_commit_graph(path).is_err());
    let mut published_summary = None;
    let (degraded, _) = analyze_with_repository_hotspots(
        path,
        &inventory,
        ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &ReviewOrderRuleSource::Global,
        },
        ReviewHotspotWindow { analyzed_at: HOTSPOT_REVIEW_TIME, checkpoint: &|| Ok(()) },
        &mut |_, _, _, _| Ok(()),
        &mut |partition| {
            published_summary = Some(partition.summary.clone());
            Ok("degraded-generation".to_owned())
        },
        &mut |_| Ok(()),
    )
    .expect("published review without hotspot history");
    assert_eq!(degraded.files.len(), inventory.files.len());
    assert!(degraded.summary.contains("Hotspot history unavailable:"));
    assert_eq!(published_summary, Some(degraded.summary));
}

struct NoHttp;

impl HttpTransport for NoHttp {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async { panic!("repository resolution must not make an HTTP request") })
    }
}

fn review(number: u64) -> WorkspaceReview {
    WorkspaceReview {
        connection_id: "missing-connection".to_owned(),
        remote_id: "missing-remote".to_owned(),
        full_path: "missing/repository".to_owned(),
        number,
    }
}

#[tokio::test]
async fn resolve_review_id_rejects_out_of_range_number_before_provider_access() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
    );
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store)).expect("provider service");
    let result = resolve_review_pull_request_id(&review(0), &store, &provider).await;
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[tokio::test]
async fn cached_analysis_reads_and_progress_reject_out_of_range_review() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
    );
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store)).expect("provider service");
    let review = review(0);
    let manifest = get_review_analysis_manifest(&review, &store, &provider).await;
    let page = get_review_analysis_page(&review, 0, &store, &provider).await;
    let progress = get_review_precompute_progress(
        &review,
        HEAD_OID,
        &store,
        &provider,
        &ReviewPrecomputeQueue::default(),
    )
    .await;
    assert!(matches!(manifest, Err(Error::Validation { .. })));
    assert!(matches!(page, Err(Error::Validation { .. })));
    assert!(matches!(progress, Err(Error::Validation { .. })));
}

#[tokio::test]
async fn rank_inbox_with_no_connected_accounts_returns_empty_ranking() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
    );
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store)).expect("provider service");
    let ranking = rank_pull_request_inbox(&store, &provider).await.expect("inbox ranking");
    assert!(ranking.rows.is_empty());
    assert!(ranking.accounts.is_empty());
}

#[test]
fn unavailable_review_file_projection_does_not_open_missing_checkout() {
    let scope = ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: "account".to_owned(),
        provider_repository_id: "repository".to_owned(),
        pull_request_id: "request".to_owned(),
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
    };
    let file = ReviewFile {
        id: "file".to_owned(),
        path: "src/file.rs".to_owned(),
        previous_path: None,
        review_priority: ReviewPriority::Primary,
        change_kind: ReviewChangeKind::Runtime,
        explanation: String::new(),
        line_coverage: ReviewFileLineCoverage::Unavailable {
            reason: ReviewLineUnavailableReason::ProviderOmitted,
        },
        section_tree: None,
        ranking: ReviewNodeRanking::unmeasured(0, &ReviewOrderRuleTable::default()),
    };
    let diff = project_review_file(MISSING_CHECKOUT, &scope, &file, &|| Ok(()))
        .expect("unavailable diff projection");
    assert!(diff.is_none());
}

#[tokio::test]
async fn unavailable_or_incomplete_linked_worktrees_use_managed_repository() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let app_dir = directory.path().join(STORE_DIRECTORY);
    let store = Arc::new(store::open_app_sql_store(&app_dir).expect("sql store"));
    let account_id = store::RecordId::generate().expect("account id");
    let repository_id = store::RecordId::generate().expect("repository id");
    let pull_request_id = store::RecordId::generate().expect("pull request id");
    let account = store::ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse(HOST).expect("host"),
        origin: InstanceOrigin::parse(WEB_ORIGIN).expect("origin").canonical(),
        remote_account_id: REMOTE_ACCOUNT_ID.to_owned(),
        credential_reference: store::CredentialReference::parse(CREDENTIAL_REFERENCE)
            .expect("credential reference"),
        login: Some("fixture".to_owned()),
    };
    store.upsert_provider_account(account.clone()).await.expect("account stored");
    let repository = store::ProviderRepositoryRecord {
        id: repository_id.clone(),
        provider_account_id: account_id.clone(),
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: FULL_PATH.to_owned(),
        full_path: FULL_PATH.to_owned(),
    };
    store.upsert_provider_repository(repository.clone()).await.expect("repository stored");
    let pull_request = store::PullRequestRecord {
        id: pull_request_id.clone(),
        provider_repository_id: repository_id.clone(),
        remote_pull_request_id: "900".to_owned(),
        number: 7,
        title: "fixture review".to_owned(),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(HEAD_OID).expect("head"),
        fetched_at: 1,
        base_oid: Some(store::CommitOid::parse(BASE_OID).expect("base")),
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),

        display: Default::default(),
    };
    store.upsert_pull_request(pull_request.clone()).await.expect("pull request stored");
    let checkout = directory.path().join("checkout");
    git2::Repository::init(&checkout).expect("local repository");
    let git_dir = git_engine::repository_identity(checkout.to_str().expect("checkout path"))
        .expect("repository identity");
    let local_id = store::RecordId::generate().expect("local repository id");
    let local = store::RepositoryRecord {
        id: local_id.clone(),
        canonical_git_dir: store::LocalDirectoryPath::parse(
            git_dir.to_str().expect("git directory"),
        )
        .expect("local path"),
        display_name: "checkout".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    store.upsert_repository(local.clone()).await.expect("local repository stored");
    store
        .persist_repository_provider_link(local, repository.clone(), 1)
        .await
        .expect("repository linked");
    let kind = providers::contract::identity::ProviderKind::GitHub;
    let api = InstanceOrigin::parse(API_ORIGIN).expect("API origin");
    let web = InstanceOrigin::parse(WEB_ORIGIN).expect("web origin");
    let instance = ProviderInstance::new(kind, Deployment::Cloud, api.clone(), web);
    let provider_scope =
        AccountScope::new(instance, AccountId::new(REMOTE_ACCOUNT_ID).expect("remote account"));
    let credential = BoundCredential::new(
        provider_scope.clone(),
        api,
        AuthScheme::default_for(kind),
        ApiToken::new("fixture-token").expect("token"),
    )
    .expect("bound credential");
    let adapter = Adapter::GitHub(
        GithubAdapter::new(ApiClient::new(credential, Arc::new(NoHttp)).expect("client"))
            .expect("adapter"),
    );
    let connection = Arc::new(Connection::new(
        shared_types::provider::ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: shared_types::provider::ProviderDeployment::Cloud,
            account_id: REMOTE_ACCOUNT_ID.to_owned(),
            login: "fixture".to_owned(),
            api_origin: API_ORIGIN.to_owned(),
            web_origin: WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        adapter,
        true,
    ));
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store)).expect("provider service");
    provider.install_test_connection(connection, account_id.clone()).await;
    let mut scope = ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: account_id.as_str().to_owned(),
        provider_repository_id: repository_id.as_str().to_owned(),
        pull_request_id: pull_request_id.as_str().to_owned(),
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
    };
    let selected = resolve_review_file_repository(
        &scope,
        &repository,
        &pull_request,
        &app_dir,
        &store,
        &provider,
        Arc::new(RepositoryScope::default()),
    )
    .await
    .expect("repository resolved");
    assert!(matches!(selected, Some(ReviewFileRepository::Managed { .. })));

    let stale = directory.path().join("stale-worktree");
    std::fs::write(&stale, "unreadable repository path").expect("stale path");
    let worktree_id = store::RecordId::generate().expect("worktree id");
    store
        .upsert_worktree(store::WorktreeRecord {
            id: worktree_id.clone(),
            repository_id: local_id.clone(),
            last_known_path: store::LocalDirectoryPath::parse(
                stale.to_str().expect("stale path text"),
            )
            .expect("stored stale path"),
            last_seen_at: 1,
            presence: store::WorktreePresence::Present,
        })
        .await
        .expect("stale worktree stored");
    let selected = resolve_review_file_repository(
        &scope,
        &repository,
        &pull_request,
        &app_dir,
        &store,
        &provider,
        Arc::new(RepositoryScope::default()),
    )
    .await
    .expect("stale path falls back");
    assert!(matches!(selected, Some(ReviewFileRepository::Managed { .. })));

    let other = directory.path().join("other-repository");
    git2::Repository::init(&other).expect("other repository");
    store
        .upsert_worktree(store::WorktreeRecord {
            id: worktree_id,
            repository_id: local_id,
            last_known_path: store::LocalDirectoryPath::parse(
                other.to_str().expect("other path text"),
            )
            .expect("stored other path"),
            last_seen_at: 2,
            presence: store::WorktreePresence::Present,
        })
        .await
        .expect("other worktree stored");
    let selected = resolve_review_file_repository(
        &scope,
        &repository,
        &pull_request,
        &app_dir,
        &store,
        &provider,
        Arc::new(RepositoryScope::default()),
    )
    .await
    .expect("mismatched path falls back");
    assert!(matches!(selected, Some(ReviewFileRepository::Managed { .. })));

    let admission_scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&checkout).expect("checkout identity");
    admission_scope
        .grant_repository_identity(identity, &checkout, GrantSource::UserDialog)
        .expect("selected checkout granted");
    let selected = resolve_review_file_repository(
        &scope,
        &repository,
        &pull_request,
        &app_dir,
        &store,
        &provider,
        Arc::clone(&admission_scope),
    )
    .await
    .expect("admitted checkout resolved");
    assert!(matches!(selected, Some(ReviewFileRepository::Managed { .. })));

    let checkout_repository = git2::Repository::open(&checkout).expect("checkout reopened");
    let tree_id = checkout_repository.index().expect("checkout index").write_tree().expect("tree");
    let tree = checkout_repository.find_tree(tree_id).expect("tree found");
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").expect("signature");
    let base = checkout_repository
        .commit(Some("HEAD"), &signature, &signature, "base", &tree, &[])
        .expect("base commit");
    let base_commit = checkout_repository.find_commit(base).expect("base found");
    let head = checkout_repository
        .commit(Some("HEAD"), &signature, &signature, "head", &tree, &[&base_commit])
        .expect("head commit");
    scope.base_oid = base.to_string();
    scope.head_oid = head.to_string();
    let selected = resolve_review_file_repository(
        &scope,
        &repository,
        &pull_request,
        &app_dir,
        &store,
        &provider,
        admission_scope,
    )
    .await
    .expect("complete checkout resolved");
    assert!(matches!(selected, Some(ReviewFileRepository::Linked { .. })));
}
