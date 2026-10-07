use std::path::Path;
use std::sync::Arc;

use gitvane_core::provider_service::ProviderService;
use gitvane_core::repository_provider_links::{
    LocalRepositoryIdResolution, RemoteBranchReviewProviderTarget, RepositoryLinkDiscovery,
    ReviewFuture, ReviewTabRepositoryAdmission, check_start_pull_request_for_local,
    resolve_local_repository_id_with_admission, resolve_remote_branch_review_for_local,
    resolve_reverse_link_for_remote_url, snapshot_remote_branch_review_at,
    start_pull_request_url_for_target,
};
use shared_errors::{Error, PullRequestStartRejection};
use shared_types::provider::ProviderRepository;
use shared_types::{
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewRequest,
    ResolveRemoteBranchReviewResolution, ReverseRepositoryLinkResolution,
};
use store::{LocalDirectoryPath, RecordId, RepositoryRecord, open_app_sql_store};

const REMOTE_URL: &str = "https://github.com/team/project.git";
const LOCAL_REPOSITORY_NOT_ADMITTED: &str = "local repository has no admitted worktree";
const INVALID_REMOTE_REF: &str = "refs/heads/topic";

struct FixedAdmission(Option<String>);

impl ReviewTabRepositoryAdmission for FixedAdmission {
    fn worktree(&self, _: &Path) -> Result<Option<String>, Error> {
        Ok(self.0.clone())
    }

    fn discover(&self, _: String, _: String) -> ReviewFuture<'_, RepositoryLinkDiscovery, Error> {
        Box::pin(async { Err(Error::Validation { reason: "discovery is unused".to_string() }) })
    }
}

#[tokio::test]
async fn reverse_remote_url_reports_an_unconnected_host() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = open_app_sql_store(directory.path()).expect("store");

    let resolution = resolve_reverse_link_for_remote_url(&store, REMOTE_URL)
        .await
        .expect("reverse link resolution");

    assert_eq!(
        resolution,
        ReverseRepositoryLinkResolution::UnconnectedHost { host: "github.com".to_string() }
    );
}

#[tokio::test]
async fn local_id_resolution_requires_an_admitted_worktree() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = open_app_sql_store(directory.path()).expect("store");
    let repository =
        git2::Repository::init(directory.path().join("project")).expect("repository initialized");
    let id = RecordId::generate().expect("repository id");
    let git_dir = LocalDirectoryPath::parse(repository.path().to_str().expect("git directory"))
        .expect("local directory");
    store
        .upsert_repository(RepositoryRecord {
            id: id.clone(),
            canonical_git_dir: git_dir,
            display_name: "project".to_string(),
            last_opened_at: 1,
            pinned_rank: None,
        })
        .await
        .expect("repository stored");

    let unavailable =
        resolve_local_repository_id_with_admission(&store, id.as_str(), &FixedAdmission(None))
            .await
            .expect("unavailable resolution");
    let resolved = resolve_local_repository_id_with_admission(
        &store,
        id.as_str(),
        &FixedAdmission(Some(directory.path().join("project").to_str().expect("path").to_string())),
    )
    .await
    .expect("resolved path");

    assert_eq!(
        unavailable,
        LocalRepositoryIdResolution::Unavailable { reason: LOCAL_REPOSITORY_NOT_ADMITTED }
    );
    assert_eq!(
        serde_json::to_value(&unavailable).expect("serialized resolution"),
        serde_json::json!({"kind": "unavailable", "reason": LOCAL_REPOSITORY_NOT_ADMITTED})
    );
    assert_eq!(
        resolved,
        LocalRepositoryIdResolution::Resolved {
            repo_path: directory.path().join("project").to_str().expect("path").to_string()
        }
    );
}

#[test]
fn invalid_remote_reference_is_a_typed_unavailable_snapshot() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository = git2::Repository::init(directory.path()).expect("repository initialized");

    let snapshot =
        snapshot_remote_branch_review_at(repository.path(), INVALID_REMOTE_REF.to_string())
            .expect("snapshot resolution");

    assert!(matches!(
        snapshot,
        gitvane_core::repository_provider_links::RemoteBranchReviewSnapshotOutcome::Unavailable(
            RemoteBranchReviewUnavailableReason::InvalidRemoteReference
        )
    ));
}

#[tokio::test]
async fn local_branch_resolution_and_start_check_share_invalid_reference_handling() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository_path = directory.path().join("project");
    git2::Repository::init(&repository_path).expect("repository initialized");
    let store = Arc::new(open_app_sql_store(&directory.path().join("state")).expect("store"));
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store)).expect("provider service");
    let metadata =
        git_engine::repository_metadata(repository_path.to_str().expect("repository path"))
            .expect("repository metadata");
    let request = ResolveRemoteBranchReviewRequest {
        repo_path: repository_path.to_str().expect("repository path").to_string(),
        remote_ref_name: INVALID_REMOTE_REF.to_string(),
        expected_oid: String::new(),
    };

    let review = resolve_remote_branch_review_for_local(
        &store,
        &provider,
        metadata.common(),
        request.clone(),
    )
    .await
    .expect("review resolution");
    let start =
        check_start_pull_request_for_local(&store, &provider, metadata.common(), request).await;

    assert_eq!(
        review,
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::InvalidRemoteReference
        }
    );
    assert!(matches!(
        start,
        Err(Error::PullRequestStart { reason: PullRequestStartRejection::RemoteNotLinked })
    ));
}

#[tokio::test]
async fn start_target_reports_disconnected_account() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let provider = ProviderService::new(Arc::clone(&store), store).expect("provider service");
    let target = RemoteBranchReviewProviderTarget {
        provider_account_id: RecordId::generate().expect("account id"),
        repository: ProviderRepository {
            connection_id: "disconnected".to_string(),
            remote_id: "repository".to_string(),
            full_path: "team/project".to_string(),
            web_url: String::new(),
            can_write: false,
        },
    };

    let result = start_pull_request_url_for_target(&provider, &target, "topic").await;

    assert!(matches!(
        result,
        Err(Error::PullRequestStart { reason: PullRequestStartRejection::DisconnectedAccount })
    ));
}
