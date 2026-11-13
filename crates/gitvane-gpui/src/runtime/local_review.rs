use std::path::Path;
use std::sync::Arc;

use git_engine::GitEnvironmentPolicy;
use gitvane_core::stack_journal::block_on;
use shared_errors::{Error, Result};
use shared_types::{
    AdvanceLocalPullRequestHeadRequest, GetLatestLocalCheckRunRequest,
    ListLocalReviewThreadsRequest, LocalCheckRunRefusal, LocalMergeRefusal, LocalMergeStrategy,
    LocalPullRequestAdvanceOutcome, LocalPullRequestAdvanceRefusal, LocalPullRequestId,
    LocalPullRequestRecord, LocalPullRequestSource, LocalRepositoryIdentity, LocalReviewAuthor,
    LocalReviewThreadListOutcome, LocalReviewThreadMutationOutcome, LocalReviewThreadRefusal,
    MergeLocalPullRequestOutcome, MergeLocalPullRequestRequest, ReplyLocalReviewThreadRequest,
    ResolveLocalReviewThreadRequest, RunLocalChecksOutcome, RunLocalChecksRequest,
};
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::local_checks::{BackendGuest, LocalCheckGuest};
use workspace_runtime::local_review_quality;

use super::{RepositoryRuntime, RuntimeFuture, repository_text, run_on};
use crate::copy;
use crate::model::{LocalReviewSnapshot, MergeChoice};
use crate::pull_requests::now_seconds;

fn refused(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn advance_refusal(reason: &LocalPullRequestAdvanceRefusal) -> &'static str {
    match reason {
        LocalPullRequestAdvanceRefusal::Changed { .. } => copy::LOCAL_REVIEW_CHANGED,
        LocalPullRequestAdvanceRefusal::Busy => copy::LOCAL_REVIEW_BUSY,
        LocalPullRequestAdvanceRefusal::Missing => copy::LOCAL_REVIEW_MISSING,
        LocalPullRequestAdvanceRefusal::Corrupt { .. } => copy::LOCAL_REVIEW_CORRUPT,
    }
}

fn check_refusal(reason: &LocalCheckRunRefusal) -> &'static str {
    match reason {
        LocalCheckRunRefusal::Missing => copy::LOCAL_REVIEW_MISSING,
        LocalCheckRunRefusal::NotOpen => copy::LOCAL_REVIEW_NOT_OPEN,
        LocalCheckRunRefusal::VmUnavailable => copy::LOCAL_REVIEW_VM_UNAVAILABLE,
        LocalCheckRunRefusal::GuestTaskUnsupported => copy::LOCAL_REVIEW_GUEST_UNSUPPORTED,
        LocalCheckRunRefusal::HeadMoved { .. } => copy::LOCAL_REVIEW_HEAD_MOVED,
    }
}

fn merge_refusal(reason: &LocalMergeRefusal) -> &'static str {
    match reason {
        LocalMergeRefusal::ChecksRed { .. } => copy::LOCAL_REVIEW_CHECKS_RED,
        LocalMergeRefusal::ChecksNotRun => copy::LOCAL_REVIEW_CHECKS_NOT_RUN,
        LocalMergeRefusal::UnresolvedThreads { .. } => copy::LOCAL_REVIEW_UNRESOLVED_THREADS,
        LocalMergeRefusal::ThreadStateUnavailable | LocalMergeRefusal::CheckStateUnavailable => {
            copy::LOCAL_REVIEW_STATE_UNAVAILABLE
        }
        LocalMergeRefusal::Missing => copy::LOCAL_REVIEW_MISSING,
        LocalMergeRefusal::NotOpen => copy::LOCAL_REVIEW_NOT_OPEN,
        LocalMergeRefusal::HeadChanged { .. }
        | LocalMergeRefusal::BaseChanged { .. }
        | LocalMergeRefusal::TargetMoved { .. } => copy::LOCAL_REVIEW_CHANGED,
        LocalMergeRefusal::Conflicts { .. } => copy::LOCAL_REVIEW_CONFLICTS,
        LocalMergeRefusal::DirtyTargetWorktree { .. } => copy::LOCAL_REVIEW_DIRTY_TARGET,
        LocalMergeRefusal::Busy => copy::LOCAL_REVIEW_BUSY,
        LocalMergeRefusal::Corrupt { .. } => copy::LOCAL_REVIEW_CORRUPT,
    }
}

fn thread_refusal(reason: &LocalReviewThreadRefusal) -> &'static str {
    match reason {
        LocalReviewThreadRefusal::Changed { .. } => copy::LOCAL_REVIEW_CHANGED,
        LocalReviewThreadRefusal::PullRequestMissing => copy::LOCAL_REVIEW_MISSING,
        LocalReviewThreadRefusal::PullRequestNotOpen => copy::LOCAL_REVIEW_NOT_OPEN,
        LocalReviewThreadRefusal::ThreadMissing => copy::LOCAL_REVIEW_THREAD_MISSING,
        LocalReviewThreadRefusal::DuplicateThread | LocalReviewThreadRefusal::DuplicateComment => {
            copy::LOCAL_REVIEW_DUPLICATE
        }
        LocalReviewThreadRefusal::ThreadLimit { .. }
        | LocalReviewThreadRefusal::CommentLimit { .. }
        | LocalReviewThreadRefusal::BodyTooLarge { .. } => copy::LOCAL_REVIEW_LIMIT,
        LocalReviewThreadRefusal::AnchorOutsideDiff => copy::LOCAL_REVIEW_ANCHOR_OUTSIDE,
        LocalReviewThreadRefusal::Busy => copy::LOCAL_REVIEW_BUSY,
        LocalReviewThreadRefusal::Corrupt { .. } => copy::LOCAL_REVIEW_CORRUPT,
    }
}

fn checks_guest() -> Result<Option<BackendGuest>> {
    let data_dir = app_data_dir()?;
    let Some(resources) = gitvane_core::agent_run_setup::discover_packaged_resource_directory()?
    else {
        return Ok(None);
    };
    Ok(gitvane_core::agent_run_setup::locate_installed_worker_backend(&resources, &data_dir)?
        .map(BackendGuest::new))
}

async fn read_snapshot(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    id: &LocalPullRequestId,
) -> Result<LocalReviewSnapshot> {
    let repository = repository_text(path)?;
    let engine_id = git_engine::LocalPullRequestId::parse(id.as_str())?;
    let pull_request = match git_engine::open_local_pull_request(repository, &engine_id)? {
        git_engine::OpenLocalPullRequestOutcome::Found(pull_request) => pull_request,
        git_engine::OpenLocalPullRequestOutcome::Missing => {
            return Err(refused(copy::LOCAL_REVIEW_MISSING));
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(_) => {
            return Err(refused(copy::LOCAL_REVIEW_UNREADABLE));
        }
    };
    let record =
        local_review_quality::record(LocalRepositoryIdentity::new(repository), &pull_request);
    let listing = local_review_quality::list_threads(
        path,
        ListLocalReviewThreadsRequest {
            repository_path: repository.to_owned(),
            local_pull_request_id: id.clone(),
            expected_revision_oid: record.revision_oid.clone(),
        },
    )?;
    let threads = match listing {
        LocalReviewThreadListOutcome::Listed { result } => result.threads,
        LocalReviewThreadListOutcome::Refused { reason } => {
            return Err(refused(thread_refusal(&reason)));
        }
    };
    let check = local_review_quality::latest_check(
        common,
        store,
        GetLatestLocalCheckRunRequest {
            repository_path: repository.to_owned(),
            id: id.clone(),
            head_oid: record.head_oid.clone(),
        },
    )
    .await?;
    Ok(LocalReviewSnapshot { record, threads, check })
}

impl RepositoryRuntime {
    pub fn open_local_review(
        &self,
        path: std::path::PathBuf,
        id: LocalPullRequestId,
    ) -> RuntimeFuture<LocalReviewSnapshot> {
        let session = Arc::clone(&self.session);
        let store = session.store();
        run_on(&self.handle, async move {
            let common = session.stack_identity(&path)?;
            let parts = session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
                    let snapshot = block_on(read_snapshot(&canonical, &common, &store, &id))?;
                    Ok((snapshot.record, snapshot.threads, snapshot.check))
                })
                .await?;
            Ok(LocalReviewSnapshot { record: parts.0, threads: parts.1, check: parts.2 })
        })
    }

    pub fn advance_local_review(
        &self,
        path: std::path::PathBuf,
        record: LocalPullRequestRecord,
        head: String,
    ) -> RuntimeFuture<()> {
        let session = Arc::clone(&self.session);
        let store = session.store();
        run_on(&self.handle, async move {
            let request = AdvanceLocalPullRequestHeadRequest {
                repository_path: repository_text(&path)?.to_owned(),
                id: record.id,
                expected_revision_oid: record.revision_oid,
                head: LocalPullRequestSource::Branch { name: head },
            };
            let outcome = session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
                    block_on(local_review_quality::advance(
                        &canonical,
                        &store,
                        request,
                        GitEnvironmentPolicy::ScrubInherited,
                    ))
                })
                .await?;
            match outcome {
                LocalPullRequestAdvanceOutcome::Advanced { .. } => Ok(()),
                LocalPullRequestAdvanceOutcome::Refused { reason } => {
                    Err(refused(advance_refusal(&reason)))
                }
            }
        })
    }

    pub fn run_local_checks(
        &self,
        path: std::path::PathBuf,
        record: LocalPullRequestRecord,
    ) -> RuntimeFuture<()> {
        let session = Arc::clone(&self.session);
        let store = session.store();
        run_on(&self.handle, async move {
            let common = session.stack_identity(&path)?;
            let guest = checks_guest()?;
            let request = RunLocalChecksRequest {
                repository_path: repository_text(&path)?.to_owned(),
                id: record.id,
                expected_head_oid: record.head_oid,
            };
            let outcome = session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
                    block_on(local_review_quality::run_checks(
                        &canonical,
                        &common,
                        &store,
                        request,
                        guest.as_ref().map(|guest| guest as &dyn LocalCheckGuest),
                    ))
                })
                .await?;
            match outcome {
                RunLocalChecksOutcome::Started { .. } => Ok(()),
                RunLocalChecksOutcome::Refused { reason } => Err(refused(check_refusal(&reason))),
            }
        })
    }

    pub fn merge_local_review(
        &self,
        path: std::path::PathBuf,
        record: LocalPullRequestRecord,
        target_branch: String,
        choice: MergeChoice,
    ) -> RuntimeFuture<()> {
        let session = Arc::clone(&self.session);
        let store = session.store();
        run_on(&self.handle, async move {
            let common = session.stack_identity(&path)?;
            let (strategy, squash_message) = match choice {
                MergeChoice::Merge => (LocalMergeStrategy::Merge, None),
                MergeChoice::Squash => (LocalMergeStrategy::Squash, Some(record.title.clone())),
            };
            let request = MergeLocalPullRequestRequest {
                repository_path: repository_text(&path)?.to_owned(),
                id: record.id,
                strategy,
                expected_head_oid: record.head_oid,
                expected_base_oid: record.base_oid,
                target_branch,
                squash_message,
            };
            let outcome = session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
                    block_on(local_review_quality::merge(
                        &canonical,
                        &common,
                        &store,
                        request,
                        GitEnvironmentPolicy::ScrubInherited,
                    ))
                })
                .await?;
            match outcome {
                MergeLocalPullRequestOutcome::Merged { .. } => Ok(()),
                MergeLocalPullRequestOutcome::Refused { reason } => {
                    Err(refused(merge_refusal(&reason)))
                }
            }
        })
    }

    pub fn reply_local_review_thread(
        &self,
        path: std::path::PathBuf,
        record: LocalPullRequestRecord,
        thread_id: String,
        body: String,
    ) -> RuntimeFuture<()> {
        let session = Arc::clone(&self.session);
        let store = session.store();
        run_on(&self.handle, async move {
            let request = ReplyLocalReviewThreadRequest {
                repository_path: repository_text(&path)?.to_owned(),
                local_pull_request_id: record.id,
                expected_revision_oid: record.revision_oid,
                thread_id,
                comment_id: store::RecordId::generate()?.as_str().to_owned(),
                author: LocalReviewAuthor::Human,
                body,
                created_at: now_seconds()?,
            };
            let outcome = session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
                    block_on(local_review_quality::reply_thread(
                        &canonical,
                        &store,
                        request,
                        GitEnvironmentPolicy::ScrubInherited,
                    ))
                })
                .await?;
            thread_mutation(outcome)
        })
    }

    pub fn resolve_local_review_thread(
        &self,
        path: std::path::PathBuf,
        record: LocalPullRequestRecord,
        thread_id: String,
        resolved: bool,
    ) -> RuntimeFuture<()> {
        let session = Arc::clone(&self.session);
        let store = session.store();
        run_on(&self.handle, async move {
            let request = ResolveLocalReviewThreadRequest {
                repository_path: repository_text(&path)?.to_owned(),
                local_pull_request_id: record.id,
                expected_revision_oid: record.revision_oid,
                thread_id,
                resolved,
            };
            let outcome = session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
                    block_on(local_review_quality::resolve_thread(
                        &canonical,
                        &store,
                        request,
                        GitEnvironmentPolicy::ScrubInherited,
                    ))
                })
                .await?;
            thread_mutation(outcome)
        })
    }
}

fn thread_mutation(outcome: LocalReviewThreadMutationOutcome) -> Result<()> {
    match outcome {
        LocalReviewThreadMutationOutcome::Updated { .. } => Ok(()),
        LocalReviewThreadMutationOutcome::Refused { reason } => {
            Err(refused(thread_refusal(&reason)))
        }
    }
}
