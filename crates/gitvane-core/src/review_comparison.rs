use std::collections::HashSet;
use std::sync::Arc;

use providers::contract::identity;
use shared_errors::{Error, Result, ReviewCaptureRejection};
use shared_types::provider::ProviderChangedFile;
use shared_types::{DiffFileStatus, WorkspaceReview};
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::review_inventory::{LocalReviewFile, ReviewCommitFetchOutcome};

use crate::provider_service::ProviderService;
use crate::review_analysis::admitted_linked_review_repository;
use crate::review_analysis_start::{
    LinkedCommitsProbe, fetch_linked_commits, probe_linked_commits, resolve_target,
};

const LINKED_PATH_UNAVAILABLE: &str = "linked repository path is unavailable";
const LINE_COUNT_INVALID: &str = "local review line count is out of range";
const COMPARISON_INTERRUPTED: &str = "local review comparison was interrupted";

fn rejected(reason: ReviewCaptureRejection) -> Error {
    Error::ReviewCapture { reason }
}

pub async fn prepare_review_comparison(
    review: &WorkspaceReview,
    base_oid: String,
    head_oid: String,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    scope: Arc<RepositoryScope>,
) -> Result<String> {
    let target = resolve_target(review, store, provider).await?;
    let (_, admission) = admitted_linked_review_repository(&target.repository.id, store, &scope)
        .await?
        .ok_or_else(|| rejected(ReviewCaptureRejection::LocalRepositoryRequired))?;
    let oids = vec![head_oid.clone(), base_oid.clone()];
    match probe_linked_commits(admission.clone(), Arc::clone(&scope), oids).await? {
        LinkedCommitsProbe::Present => {}
        LinkedCommitsProbe::Unavailable(error) => return Err(error),
        LinkedCommitsProbe::Missing => {
            let connection = provider.review_capture_connection(&review.connection_id).await?;
            let repository = identity::RepositoryIdentity::new(
                connection.adapter.scope().clone(),
                identity::RemoteRepositoryId::new(&target.repository.remote_repository_id)?,
                identity::RepositoryLocator::parse(&target.repository.full_path)?,
            );
            let current = connection.adapter.request(&repository, review.number).await?;
            if current.id != target.pull_request.remote_pull_request_id {
                return Err(rejected(ReviewCaptureRejection::ChangeRequestMismatch));
            }
            if current.head_oid != head_oid {
                return Err(rejected(ReviewCaptureRejection::FenceChangedDuringCapture));
            }
            let fetched = fetch_linked_commits(
                admission.clone(),
                Arc::clone(&scope),
                &connection,
                &target,
                store,
                current,
            )
            .await?;
            if fetched == ReviewCommitFetchOutcome::NoMatchingRemote {
                return Err(rejected(ReviewCaptureRejection::LocalComparisonUnavailable));
            }
        }
    }
    tokio::task::spawn_blocking(move || {
        scope.validate_repository_admission(&admission)?;
        admission.with_binding(|| {
            let path = admission
                .canonical()
                .to_str()
                .ok_or_else(|| Error::Validation { reason: LINKED_PATH_UNAVAILABLE.to_owned() })?;
            git_engine::resolve_merge_base(path, &base_oid, &head_oid)
        })
    })
    .await
    .map_err(|_| Error::Validation { reason: COMPARISON_INTERRUPTED.to_owned() })?
}

pub fn missing_from_provider(
    provider: &[ProviderChangedFile],
    local: Vec<LocalReviewFile>,
) -> Result<Vec<ProviderChangedFile>> {
    let known: HashSet<&str> = provider
        .iter()
        .flat_map(|file| {
            let renamed_source = (file.kind == DiffFileStatus::Renamed)
                .then_some(file.previous_path.as_deref())
                .flatten();
            [Some(file.path.as_str()), renamed_source]
        })
        .flatten()
        .collect();
    local
        .into_iter()
        .filter(|file| !known.contains(file.path.as_str()))
        .map(provider_file_of)
        .collect()
}

fn provider_file_of(file: LocalReviewFile) -> Result<ProviderChangedFile> {
    let count = |value: usize| {
        u64::try_from(value)
            .map_err(|_| Error::Validation { reason: LINE_COUNT_INVALID.to_owned() })
    };
    Ok(ProviderChangedFile {
        additions: Some(count(file.additions)?),
        deletions: Some(count(file.deletions)?),
        kind: file.status,
        path: file.path,
        previous_path: file.previous_path,
        mode_change: None,
        binary: None,
        patch: None,
        blob_oid: None,
    })
}
