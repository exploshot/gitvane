use std::path::Path;

use providers::review_repository::ReviewRepositoryIdentity;
use shared_errors::{Error, ReviewRepositoryRejection};
use shared_types::ReviewAnalysisScope;

pub(crate) fn managed_request(
    identity: &ReviewRepositoryIdentity,
    scope: &ReviewAnalysisScope,
    number: u64,
) -> shared_errors::Result<git_engine::ManagedReviewRequest> {
    let base = store::CommitOid::parse(&scope.base_oid)?;
    let head = store::CommitOid::parse(&scope.head_oid)?;
    Ok(git_engine::ManagedReviewRequest {
        key: identity.key().clone(),
        remote: identity.remote().clone(),
        base: base.as_str().parse().map_err(|_| Error::ReviewRepository {
            reason: ReviewRepositoryRejection::MissingCommit,
        })?,
        head: head.as_str().parse().map_err(|_| Error::ReviewRepository {
            reason: ReviewRepositoryRejection::MissingCommit,
        })?,
        head_ref: providers::review_capture::change_request_head_ref(
            identity.scope().instance().kind(),
            number,
        ),
    })
}

pub(crate) fn open_review_root(
    app_data_dir: &Path,
) -> shared_errors::Result<git_engine::ManagedReviewRoot> {
    git_engine::ManagedReviewRoot::open(app_data_dir)
}

pub(crate) fn new_review_control() -> git_engine::ManagedReviewControl {
    git_engine::ManagedReviewControl::new()
}

pub(crate) fn open_review_sandbox(
    root: &git_engine::ManagedReviewRoot,
    request: &git_engine::ManagedReviewRequest,
    control: &git_engine::ManagedReviewControl,
) -> shared_errors::Result<git_engine::ManagedReviewLease> {
    git_engine::managed_review::open_managed_review_repository_controlled(root, request, control)
}

pub(crate) fn find_review_sandbox(
    root: &git_engine::ManagedReviewRoot,
    request: &git_engine::ManagedReviewRequest,
) -> shared_errors::Result<Option<git_engine::ManagedReviewLease>> {
    git_engine::managed_review::find_managed_review_repository(root, request)
}

pub(crate) fn prepare_review_sandbox(
    root: &git_engine::ManagedReviewRoot,
    request: &git_engine::ManagedReviewRequest,
    credentials: &dyn git_engine::CredentialSource,
    control: &git_engine::ManagedReviewControl,
) -> shared_errors::Result<git_engine::ManagedReviewLease> {
    git_engine::ensure_managed_review_repository(root, request, credentials, control)
}

#[doc = "# Safety"]
#[doc = "Call once before spawning any thread."]
pub unsafe fn initialize_git_network() -> shared_errors::Result<()> {
    unsafe { git_engine::network_timeouts::configure_network_timeouts() }
}

pub use git_engine::{
    CredentialSource, ManagedReviewControl, ManagedReviewLease, ManagedReviewRequest,
    ManagedReviewRoot, RemoteEntry, ReviewCommitFetch, checked_review_file_diff,
    fetch_missing_review_commits, list_remotes, missing_review_commits,
};

pub(crate) fn run_review_sandbox<T>(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    successful_analysis: bool,
    operation: impl FnOnce(&Path) -> shared_errors::Result<T>,
) -> shared_errors::Result<T> {
    git_engine::managed_review::with_managed_review_repository(
        root,
        request,
        successful_analysis,
        operation,
    )
}

pub(crate) fn run_review_sandbox_controlled<T>(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
    operation: impl FnOnce(&Path) -> shared_errors::Result<T>,
) -> shared_errors::Result<T> {
    git_engine::managed_review::with_managed_review_repository_controlled(
        root, request, false, control, operation,
    )
}
