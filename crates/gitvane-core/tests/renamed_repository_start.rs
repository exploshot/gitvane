use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitvane_core::repository_provider_links::{
    PullRequestStartSource, RemoteBranchReviewProviderTarget, RemoteBranchReviewSnapshot,
    RemoteBranchReviewSnapshotOutcome, RemoteBranchReviewSource, ReviewFuture,
    start_pull_request_url_impl,
};
use shared_errors::{Error, PullRequestStartRejection};
use shared_types::provider::ProviderRepository;
use shared_types::{
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewRequest,
    ResolveRemoteBranchReviewResolution, WorkspaceReview,
};
use store::RecordId;

const REPOSITORY_PATH: &str = "/repositories/project";
const REMOTE_REF_NAME: &str = "origin/feature";
const REMOTE_URL: &str = "https://github.com/org/repository.git";
const SOURCE_BRANCH: &str = "feature";
const OBSERVED_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CONNECTION_ID: &str = "github|https://github.com|42";
const REMOTE_ID: &str = "repository-1219";
const PROVIDER_ACCOUNT_ID: &str = "00000000000000000000000000000042";
const ORIGINAL_FULL_PATH: &str = "org/repository";
const RENAMED_FULL_PATH: &str = "org/renamed-repository";
const START_URL: &str = "https://github.com/org/repository/compare/main...feature";
const INITIAL_TARGET_CALLS: usize = 0;
const FIRST_TARGET_CALL: usize = 0;
const EXPECTED_TARGET_CALLS: usize = 2;
const REVIEW_NUMBER: u64 = 1;

struct RenamedRepositorySource {
    target_calls: AtomicUsize,
}

impl RemoteBranchReviewSource<Error> for RenamedRepositorySource {
    fn snapshot(
        &self,
        _: String,
        _: String,
    ) -> ReviewFuture<'_, RemoteBranchReviewSnapshotOutcome, Error> {
        Box::pin(async { Ok(snapshot()) })
    }

    fn target<'a>(
        &'a self,
        _: &'a RemoteBranchReviewSnapshot,
    ) -> ReviewFuture<
        'a,
        Result<RemoteBranchReviewProviderTarget, RemoteBranchReviewUnavailableReason>,
        Error,
    > {
        let call = self.target_calls.fetch_add(1, Ordering::SeqCst);
        let provider_account_id = RecordId::parse(PROVIDER_ACCOUNT_ID).expect("account id");
        Box::pin(async move {
            let full_path =
                if call == FIRST_TARGET_CALL { ORIGINAL_FULL_PATH } else { RENAMED_FULL_PATH };
            Ok(Ok(RemoteBranchReviewProviderTarget {
                provider_account_id,
                repository: ProviderRepository {
                    connection_id: CONNECTION_ID.to_owned(),
                    remote_id: REMOTE_ID.to_owned(),
                    full_path: full_path.to_owned(),
                    web_url: START_URL.to_owned(),
                    can_write: true,
                },
            }))
        })
    }

    fn resolve_live<'a>(
        &'a self,
        _: &'a RemoteBranchReviewProviderTarget,
        _: &'a str,
        _: &'a str,
    ) -> ReviewFuture<'a, ResolveRemoteBranchReviewResolution, Error> {
        Box::pin(async {
            Ok(ResolveRemoteBranchReviewResolution::Resolved {
                review: WorkspaceReview {
                    connection_id: CONNECTION_ID.to_owned(),
                    remote_id: REMOTE_ID.to_owned(),
                    full_path: ORIGINAL_FULL_PATH.to_owned(),
                    number: REVIEW_NUMBER,
                },
            })
        })
    }

    fn account_connected<'a>(
        &'a self,
        _: &'a RemoteBranchReviewProviderTarget,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { true })
    }
}

impl PullRequestStartSource<Error> for RenamedRepositorySource {
    fn start_url<'a>(
        &'a self,
        _: &'a RemoteBranchReviewProviderTarget,
        _: &'a str,
    ) -> ReviewFuture<'a, String, Error> {
        Box::pin(async { Ok(START_URL.to_owned()) })
    }
}

fn snapshot() -> RemoteBranchReviewSnapshotOutcome {
    RemoteBranchReviewSnapshotOutcome::Snapshot(RemoteBranchReviewSnapshot {
        canonical_git_dir: "/repositories/project/.git".to_owned(),
        remote_ref_name: REMOTE_REF_NAME.to_owned(),
        remote_url: REMOTE_URL.to_owned(),
        source_branch: SOURCE_BRANCH.to_owned(),
        observed_oid: OBSERVED_OID.to_owned(),
    })
}

#[tokio::test]
async fn pull_request_start_rejects_repository_renamed_after_url_creation() {
    let source = RenamedRepositorySource { target_calls: AtomicUsize::new(INITIAL_TARGET_CALLS) };
    let request = ResolveRemoteBranchReviewRequest {
        repo_path: REPOSITORY_PATH.to_owned(),
        remote_ref_name: REMOTE_REF_NAME.to_owned(),
        expected_oid: OBSERVED_OID.to_owned(),
    };

    let result = start_pull_request_url_impl(&source, request, snapshot()).await;

    assert!(matches!(
        result,
        Err(Error::PullRequestStart { reason: PullRequestStartRejection::RemoteNotLinked })
    ));
    assert_eq!(source.target_calls.load(Ordering::SeqCst), EXPECTED_TARGET_CALLS);
}
