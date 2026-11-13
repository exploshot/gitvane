use std::path::{Path, PathBuf};
use std::sync::Arc;

use git_engine::GitEnvironmentPolicy;
use gitvane_core::stack_journal::block_on;
use shared_errors::{Error, Result};
use shared_types::local_agent_review::{
    LocalAgentReviewAvailability, LocalAgentReviewListOutcome, LocalAgentReviewOutcome,
    LocalAgentReviewReport, LocalAgentSuggestionOutcome, LocalAgentSuggestionState,
    SettleLocalAgentSuggestionRequest, StartLocalAgentReviewRequest,
};
use shared_types::{
    AdvanceLocalPullRequestHeadRequest, DiffFile, GetLatestLocalCheckRunRequest,
    ListLocalReviewThreadsRequest, LocalCheckRun, LocalCheckRunRefusal, LocalMergeRefusal,
    LocalMergeStrategy, LocalPullRequestAdvanceOutcome, LocalPullRequestAdvanceRefusal,
    LocalPullRequestDiffRefusal, LocalPullRequestId, LocalPullRequestRecord,
    LocalPullRequestSource, LocalRepositoryIdentity, LocalReviewAuthor, LocalReviewThread,
    LocalReviewThreadListOutcome, LocalReviewThreadMutationOutcome, LocalReviewThreadRefusal,
    MergeLocalPullRequestOutcome, MergeLocalPullRequestRequest, ReadLocalPullRequestDiffOutcome,
    ReadLocalPullRequestDiffRequest, ReplyLocalReviewThreadRequest,
    ResolveLocalReviewThreadRequest, RunLocalChecksOutcome, RunLocalChecksRequest,
};
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::local_agent_review::{self, CancellableReviewer, ReviewCancel};
use workspace_runtime::local_checks::{BackendGuest, LocalCheckGuest};
use workspace_runtime::local_review_quality;

use super::{RepositoryRuntime, RuntimeFuture, repository_text, run_on};
use crate::copy;
use crate::model::{AgentReviewDigest, AgentSuggestionRow, LocalReviewSnapshot, MergeChoice};
use crate::pull_requests::now_seconds;

const HISTORY_ID_CHARS: usize = 8;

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

fn diff_refusal(reason: &LocalPullRequestDiffRefusal) -> &'static str {
    match reason {
        LocalPullRequestDiffRefusal::Changed { .. } => copy::LOCAL_REVIEW_CHANGED,
        LocalPullRequestDiffRefusal::Missing => copy::LOCAL_REVIEW_MISSING,
        LocalPullRequestDiffRefusal::Corrupt { .. } => copy::LOCAL_REVIEW_CORRUPT,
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

fn availability_text(reason: &LocalAgentReviewAvailability) -> &'static str {
    match reason {
        LocalAgentReviewAvailability::RepositoryUnavailable
        | LocalAgentReviewAvailability::WorktreeUnavailable => copy::LOCAL_REVIEW_AGENT_REPOSITORY,
        LocalAgentReviewAvailability::PullRequestUnavailable => copy::LOCAL_REVIEW_MISSING,
        LocalAgentReviewAvailability::RevisionChanged => copy::LOCAL_REVIEW_CHANGED,
        LocalAgentReviewAvailability::RuntimeUnavailable => copy::LOCAL_REVIEW_AGENT_RUNTIME,
        LocalAgentReviewAvailability::MalformedOutput
        | LocalAgentReviewAvailability::DiffUnavailable => copy::LOCAL_REVIEW_AGENT_OUTPUT,
        LocalAgentReviewAvailability::SuggestionUnavailable => {
            copy::LOCAL_REVIEW_AGENT_SUGGESTION_UNAVAILABLE
        }
        LocalAgentReviewAvailability::StorageUnavailable => copy::LOCAL_REVIEW_STATE_UNAVAILABLE,
    }
}

fn agent_history(reports: &[LocalAgentReviewReport]) -> Vec<String> {
    reports
        .iter()
        .map(|report| {
            [
                report.run_id.to_hex().chars().take(HISTORY_ID_CHARS).collect::<String>(),
                report
                    .source_revision_oid
                    .as_str()
                    .chars()
                    .take(HISTORY_ID_CHARS)
                    .collect::<String>(),
                format!(
                    "{}{}",
                    report.suggestions.len(),
                    copy::LOCAL_REVIEW_AGENT_HISTORY_SUGGESTIONS_SUFFIX
                ),
            ]
            .join(copy::LOCAL_REVIEW_AGENT_HISTORY_SEPARATOR)
        })
        .collect()
}

fn agent_digest(
    reports: Vec<LocalAgentReviewReport>,
    record: &LocalPullRequestRecord,
) -> Option<AgentReviewDigest> {
    let report =
        reports.into_iter().find(|report| report.source_revision_oid == record.revision_oid)?;
    Some(AgentReviewDigest {
        api_audit: report.api_audit,
        dependency_audit: report.dependency_audit,
        suggestions: report
            .suggestions
            .into_iter()
            .filter(|suggestion| {
                matches!(suggestion.state, LocalAgentSuggestionState::Pending)
                    && suggestion.source_revision_oid == record.revision_oid
            })
            .map(|suggestion| AgentSuggestionRow {
                id: suggestion.id,
                location: format!(
                    "{}{}{}",
                    suggestion.file_path,
                    copy::LOCAL_REVIEW_LINE_SEPARATOR,
                    suggestion.line
                ),
                body: suggestion.body,
                replacement: suggestion.replacement,
            })
            .collect(),
    })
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

type RawSnapshot = (
    LocalPullRequestRecord,
    Vec<LocalReviewThread>,
    Option<LocalCheckRun>,
    Vec<LocalAgentReviewReport>,
);

async fn read_snapshot(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    id: &LocalPullRequestId,
) -> Result<RawSnapshot> {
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
    let reports =
        match local_agent_review::list_admitted_local_agent_reviews(store, repository, id.as_str())
            .await?
        {
            LocalAgentReviewListOutcome::Available { reports } => reports,
            LocalAgentReviewListOutcome::Unavailable(reason) => {
                return Err(refused(availability_text(&reason)));
            }
        };
    Ok((record, threads, check, reports))
}

fn thread_mutation(outcome: LocalReviewThreadMutationOutcome) -> Option<String> {
    match outcome {
        LocalReviewThreadMutationOutcome::Updated { result } => {
            result.projection_failure.map(|failure| {
                format!(
                    "{}{}{}",
                    copy::LOCAL_REVIEW_PROJECTION_FAILED,
                    copy::LOCAL_REVIEW_HEADER_SEPARATOR,
                    failure.detail
                )
            })
        }
        LocalReviewThreadMutationOutcome::Refused { reason } => {
            Some(thread_refusal(&reason).to_owned())
        }
    }
}

impl RepositoryRuntime {
    pub fn open_local_review(
        &self,
        path: PathBuf,
        id: LocalPullRequestId,
    ) -> RuntimeFuture<LocalReviewSnapshot> {
        let session = Arc::clone(&self.session);
        let store = session.store();
        run_on(&self.handle, async move {
            let common = session.stack_identity(&path)?;
            let (record, threads, check, reports) = session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
                    block_on(read_snapshot(&canonical, &common, &store, &id))
                })
                .await?;
            let history = agent_history(&reports);
            let agent = agent_digest(reports, &record);
            Ok(LocalReviewSnapshot { record, threads, check, agent, history })
        })
    }

    pub fn revise_local_review_with_agent(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
        cancel: ReviewCancel,
    ) -> RuntimeFuture<()> {
        let session = Arc::clone(&self.session);
        let cell = Arc::clone(&self.run_services);
        run_on(&self.handle, async move {
            let services = super::resolve_run_services(&cell, &session)?;
            if !services.local_reviewer_available()? {
                return Err(refused(copy::LOCAL_REVIEW_AGENT_RUNTIME));
            }
            services.reconcile().await?;
            let request = StartLocalAgentReviewRequest {
                repository_path: repository_text(&path)?.to_owned(),
                local_pull_request_id: record.id,
                expected_revision_oid: record.revision_oid,
            };
            let reviewer = CancellableReviewer::new(services, cancel);
            match local_agent_review::start_bound_local_agent_review(
                session.repository_scope(),
                &path,
                &reviewer,
                session.store(),
                request,
            )
            .await?
            {
                LocalAgentReviewOutcome::Available(_) => Ok(()),
                LocalAgentReviewOutcome::Unavailable(reason) => {
                    Err(refused(availability_text(&reason)))
                }
            }
        })
    }

    pub fn settle_local_agent_suggestion(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
        suggestion_id: String,
        accept: bool,
    ) -> RuntimeFuture<()> {
        self.review_mutation(path, move |canonical, _, store| {
            let repository = repository_text(canonical)?.to_owned();
            let request = SettleLocalAgentSuggestionRequest {
                repository_path: repository.clone(),
                local_pull_request_id: record.id,
                expected_revision_oid: record.revision_oid,
                suggestion_id,
                accept,
            };
            let outcome = block_on(local_agent_review::settle_serialized_local_agent_suggestion(
                &app_data_dir()?,
                store,
                &repository,
                &request,
            ))?;
            Ok(match outcome {
                LocalAgentSuggestionOutcome::Accepted | LocalAgentSuggestionOutcome::Rejected => {
                    None
                }
                LocalAgentSuggestionOutcome::Unavailable(reason) => {
                    Some(availability_text(&reason).to_owned())
                }
            })
        })
    }

    pub fn local_review_diff(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
    ) -> RuntimeFuture<Vec<DiffFile>> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let outcome = session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
                    local_review_quality::diff(
                        &canonical,
                        ReadLocalPullRequestDiffRequest {
                            repository_path: repository_text(&canonical)?.to_owned(),
                            id: record.id,
                            expected_revision_oid: record.revision_oid,
                        },
                    )
                })
                .await?;
            match outcome {
                ReadLocalPullRequestDiffOutcome::Found { diff } => Ok(diff.files),
                ReadLocalPullRequestDiffOutcome::Refused { reason } => {
                    Err(refused(diff_refusal(&reason)))
                }
            }
        })
    }

    fn review_mutation(
        &self,
        path: PathBuf,
        run: impl FnOnce(&Path, &Path, &store::SqlStore) -> Result<Option<String>> + Send + 'static,
    ) -> RuntimeFuture<()> {
        let session = Arc::clone(&self.session);
        let store = session.store();
        run_on(&self.handle, async move {
            let common = session.stack_identity(&path)?;
            let refusal = session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
                    run(&canonical, &common, &store)
                })
                .await?;
            match refusal {
                None => Ok(()),
                Some(reason) => Err(Error::Validation { reason }),
            }
        })
    }

    pub fn advance_local_review(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
        head: String,
    ) -> RuntimeFuture<()> {
        self.review_mutation(path, move |canonical, _, store| {
            let request = AdvanceLocalPullRequestHeadRequest {
                repository_path: repository_text(canonical)?.to_owned(),
                id: record.id,
                expected_revision_oid: record.revision_oid,
                head: LocalPullRequestSource::Branch { name: head },
            };
            let outcome = block_on(local_review_quality::advance(
                canonical,
                store,
                request,
                GitEnvironmentPolicy::ScrubInherited,
            ))?;
            Ok(match outcome {
                LocalPullRequestAdvanceOutcome::Advanced { .. } => None,
                LocalPullRequestAdvanceOutcome::Refused { reason } => {
                    Some(advance_refusal(&reason).to_owned())
                }
            })
        })
    }

    pub fn run_local_checks(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
    ) -> RuntimeFuture<()> {
        self.review_mutation(path, move |canonical, common, store| {
            let guest = checks_guest()?;
            let request = RunLocalChecksRequest {
                repository_path: repository_text(canonical)?.to_owned(),
                id: record.id,
                expected_head_oid: record.head_oid,
            };
            let outcome = block_on(local_review_quality::run_checks(
                canonical,
                common,
                store,
                request,
                guest.as_ref().map(|guest| guest as &dyn LocalCheckGuest),
            ))?;
            Ok(match outcome {
                RunLocalChecksOutcome::Started { .. } => None,
                RunLocalChecksOutcome::Refused { reason } => {
                    Some(check_refusal(&reason).to_owned())
                }
            })
        })
    }

    pub fn merge_local_review(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
        target_branch: String,
        choice: MergeChoice,
    ) -> RuntimeFuture<()> {
        self.review_mutation(path, move |canonical, common, store| {
            let (strategy, squash_message) = match choice {
                MergeChoice::Merge => (LocalMergeStrategy::Merge, None),
                MergeChoice::Squash => (LocalMergeStrategy::Squash, Some(record.title.clone())),
            };
            let request = MergeLocalPullRequestRequest {
                repository_path: repository_text(canonical)?.to_owned(),
                id: record.id,
                strategy,
                expected_head_oid: record.head_oid,
                expected_base_oid: record.base_oid,
                target_branch,
                squash_message,
            };
            let outcome = block_on(local_review_quality::merge(
                canonical,
                common,
                store,
                request,
                GitEnvironmentPolicy::ScrubInherited,
            ))?;
            Ok(match outcome {
                MergeLocalPullRequestOutcome::Merged { .. } => None,
                MergeLocalPullRequestOutcome::Refused { reason } => {
                    Some(merge_refusal(&reason).to_owned())
                }
            })
        })
    }

    pub fn reply_local_review_thread(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
        thread_id: String,
        body: String,
    ) -> RuntimeFuture<()> {
        self.review_mutation(path, move |canonical, _, store| {
            let request = ReplyLocalReviewThreadRequest {
                repository_path: repository_text(canonical)?.to_owned(),
                local_pull_request_id: record.id,
                expected_revision_oid: record.revision_oid,
                thread_id,
                comment_id: store::RecordId::generate()?.as_str().to_owned(),
                author: LocalReviewAuthor::Human,
                body,
                created_at: now_seconds()?,
            };
            let outcome = block_on(local_review_quality::reply_thread(
                canonical,
                store,
                request,
                GitEnvironmentPolicy::ScrubInherited,
            ))?;
            Ok(thread_mutation(outcome))
        })
    }

    pub fn resolve_local_review_thread(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
        thread_id: String,
        resolved: bool,
    ) -> RuntimeFuture<()> {
        self.review_mutation(path, move |canonical, _, store| {
            let request = ResolveLocalReviewThreadRequest {
                repository_path: repository_text(canonical)?.to_owned(),
                local_pull_request_id: record.id,
                expected_revision_oid: record.revision_oid,
                thread_id,
                resolved,
            };
            let outcome = block_on(local_review_quality::resolve_thread(
                canonical,
                store,
                request,
                GitEnvironmentPolicy::ScrubInherited,
            ))?;
            Ok(thread_mutation(outcome))
        })
    }
}
