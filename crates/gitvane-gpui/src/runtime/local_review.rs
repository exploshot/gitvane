use crate::symbols;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use git_engine::GitEnvironmentPolicy;
use gitvane_core::stack_journal::block_on;
use shared_errors::{AgentRunError, Error, Result};
use shared_types::endpoint::is_remote_endpoint;
use shared_types::local_agent_review::{
    LocalAgentReviewAvailability, LocalAgentReviewListOutcome, LocalAgentReviewOutcome,
    LocalAgentReviewReport, LocalAgentSuggestionOutcome, LocalAgentSuggestionState,
    SettleLocalAgentSuggestionRequest, StartLocalAgentReviewRequest,
};
use shared_types::{
    AdvanceLocalPullRequestHeadRequest, AgentRun, AgentRunId, DiffFile, DiffSide,
    GetLatestLocalCheckRunRequest, LocalCheckRunRefusal, LocalMergeRefusal, LocalMergeStrategy,
    LocalPullRequestAdvanceOutcome, LocalPullRequestAdvanceRefusal, LocalPullRequestDiffRefusal,
    LocalPullRequestId, LocalPullRequestRecord, LocalPullRequestSource, LocalReviewAuthor,
    LocalReviewThreadListOutcome, LocalReviewThreadMutationOutcome, LocalReviewThreadRefusal,
    LocalReviewUnreadableCause, MergeLocalPullRequestOutcome, MergeLocalPullRequestRequest,
    ReadLocalPullRequestDiffOutcome, ReplyLocalReviewThreadRequest,
    ResolveLocalReviewThreadRequest, RunLocalChecksOutcome, RunLocalChecksRequest,
};
use workspace_runtime::agent_author::{
    PullRequestRef, PullRequestRuns, PullRequestRunsStamp, runs_behind_pull_request,
};
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::local_agent_review::{self, CancellableReviewer, ReviewCancel};
use workspace_runtime::local_checks;
use workspace_runtime::local_review_bridge::{bridge_local_review, receiving_run};
use workspace_runtime::local_review_quality::{self, LocalReviewSnapshotRead};

use super::{RepositoryRuntime, RuntimeFuture, agent_bus_unavailable, repository_text, run_on};
use crate::copy;
use crate::messages::escape_control;
use crate::model::times::absolute_label;
use crate::model::{AgentReviewDigest, AgentSuggestionRow, LocalReviewSnapshot, MergeChoice};
use crate::pull_requests::now_seconds;
use shared_types::agent_bus::BusReviewBridge;

const LOCAL_REVIEW_STORE_OPERATION: &str = "local_review_store_read";

fn refused(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn unreadable_cause_copy(cause: LocalReviewUnreadableCause) -> ::texts::Text {
    match cause {
        LocalReviewUnreadableCause::NamespaceLimit => copy::LOCAL_REVIEW_UNREADABLE_NAMESPACE_LIMIT,
        LocalReviewUnreadableCause::Reference => copy::LOCAL_REVIEW_UNREADABLE_REFERENCE,
        LocalReviewUnreadableCause::Object => copy::LOCAL_REVIEW_UNREADABLE_OBJECT,
        LocalReviewUnreadableCause::Manifest => copy::LOCAL_REVIEW_UNREADABLE_MANIFEST,
        LocalReviewUnreadableCause::Revision => copy::LOCAL_REVIEW_UNREADABLE_REVISION,
        LocalReviewUnreadableCause::ComparisonCommit => copy::LOCAL_REVIEW_UNREADABLE_COMPARISON,
    }
}

fn advance_refusal(reason: &LocalPullRequestAdvanceRefusal) -> &'static str {
    match reason {
        LocalPullRequestAdvanceRefusal::Changed { .. } => copy::LOCAL_REVIEW_CHANGED,
        LocalPullRequestAdvanceRefusal::Busy => copy::LOCAL_REVIEW_BUSY.as_str(),
        LocalPullRequestAdvanceRefusal::Missing => copy::LOCAL_REVIEW_MISSING,
        LocalPullRequestAdvanceRefusal::Corrupt { .. } => copy::LOCAL_REVIEW_CORRUPT.as_str(),
    }
}

fn diff_refusal(reason: &LocalPullRequestDiffRefusal) -> &'static str {
    match reason {
        LocalPullRequestDiffRefusal::Changed { .. } => copy::LOCAL_REVIEW_CHANGED,
        LocalPullRequestDiffRefusal::Missing => copy::LOCAL_REVIEW_MISSING,
        LocalPullRequestDiffRefusal::Corrupt { .. } => copy::LOCAL_REVIEW_CORRUPT.as_str(),
    }
}

fn check_refusal(reason: &LocalCheckRunRefusal) -> &'static str {
    match reason {
        LocalCheckRunRefusal::Missing => copy::LOCAL_REVIEW_MISSING,
        LocalCheckRunRefusal::NotOpen => copy::LOCAL_REVIEW_NOT_OPEN.as_str(),
        LocalCheckRunRefusal::VmUnavailable => copy::LOCAL_REVIEW_VM_UNAVAILABLE.as_str(),
        LocalCheckRunRefusal::GuestTaskUnsupported => copy::LOCAL_REVIEW_GUEST_UNSUPPORTED.as_str(),
        LocalCheckRunRefusal::HeadMoved { .. } => copy::LOCAL_REVIEW_HEAD_MOVED.as_str(),
    }
}

fn merge_refusal(reason: &LocalMergeRefusal) -> &'static str {
    match reason {
        LocalMergeRefusal::ChecksRed { .. } => copy::LOCAL_REVIEW_CHECKS_RED.as_str(),
        LocalMergeRefusal::ChecksNotRun => copy::LOCAL_REVIEW_CHECKS_NOT_RUN.as_str(),
        LocalMergeRefusal::UnresolvedThreads { .. } => {
            copy::LOCAL_REVIEW_UNRESOLVED_THREADS.as_str()
        }
        LocalMergeRefusal::CheckStateUnavailable => copy::LOCAL_REVIEW_STATE_UNAVAILABLE,
        LocalMergeRefusal::Missing => copy::LOCAL_REVIEW_MISSING,
        LocalMergeRefusal::NotOpen => copy::LOCAL_REVIEW_NOT_OPEN.as_str(),
        LocalMergeRefusal::HeadChanged { .. }
        | LocalMergeRefusal::BaseChanged { .. }
        | LocalMergeRefusal::TargetMoved { .. } => copy::LOCAL_REVIEW_CHANGED,
        LocalMergeRefusal::Conflicts { .. } => copy::LOCAL_REVIEW_CONFLICTS.as_str(),
        LocalMergeRefusal::Busy => copy::LOCAL_REVIEW_BUSY.as_str(),
        LocalMergeRefusal::ChangedDuringMerge => copy::LOCAL_REVIEW_CHANGED_DURING_MERGE.as_str(),
        LocalMergeRefusal::Corrupt { cause } => unreadable_cause_copy(*cause).as_str(),
    }
}

fn thread_refusal(reason: &LocalReviewThreadRefusal) -> &'static str {
    match reason {
        LocalReviewThreadRefusal::Changed { .. } => copy::LOCAL_REVIEW_CHANGED,
        LocalReviewThreadRefusal::PullRequestNotOpen => copy::LOCAL_REVIEW_NOT_OPEN.as_str(),
        LocalReviewThreadRefusal::ThreadMissing => copy::LOCAL_REVIEW_THREAD_MISSING.as_str(),
        LocalReviewThreadRefusal::DuplicateThread | LocalReviewThreadRefusal::DuplicateComment => {
            copy::LOCAL_REVIEW_DUPLICATE.as_str()
        }
        LocalReviewThreadRefusal::ThreadLimit { .. }
        | LocalReviewThreadRefusal::CommentLimit { .. }
        | LocalReviewThreadRefusal::BodyTooLarge { .. } => copy::LOCAL_REVIEW_LIMIT.as_str(),
        LocalReviewThreadRefusal::AnchorOutsideDiff => copy::LOCAL_REVIEW_ANCHOR_OUTSIDE.as_str(),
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

fn history_row(report: &LocalAgentReviewReport, run: Option<&AgentRun>) -> String {
    let started = run.and_then(|run| absolute_label(run.created_at_ms));
    let agent = run.and_then(|run| run.provider.as_deref()).map(escape_control);
    let suggestions = copy::local_review_suggestions(report.suggestions.len());
    [started, agent, Some(suggestions)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(symbols::DOT_SEPARATOR)
}

fn agent_digest(
    reports: Vec<LocalAgentReviewReport>,
    record: &LocalPullRequestRecord,
) -> Option<AgentReviewDigest> {
    let mut current =
        reports.into_iter().filter(|report| report.source_revision_oid == record.revision_oid);
    let LocalAgentReviewReport { api_audit, dependency_audit, suggestions: newest, .. } =
        current.next()?;
    Some(AgentReviewDigest {
        api_audit,
        dependency_audit,
        suggestions: newest
            .into_iter()
            .chain(current.flat_map(|report| report.suggestions))
            .filter(|suggestion| {
                matches!(suggestion.state, LocalAgentSuggestionState::Pending)
                    && suggestion.source_revision_oid == record.revision_oid
            })
            .map(|suggestion| AgentSuggestionRow {
                id: suggestion.id,
                file_path: suggestion.file_path,
                line: suggestion.line,
                old_side: matches!(suggestion.side, DiffSide::Old),
                body: suggestion.body,
                replacement: suggestion.replacement,
            })
            .collect(),
    })
}

fn thread_mutation(outcome: LocalReviewThreadMutationOutcome) -> Result<Option<String>> {
    match outcome {
        LocalReviewThreadMutationOutcome::Updated { result } => {
            Ok(result.projection_failure.map(|failure| failure.detail))
        }
        LocalReviewThreadMutationOutcome::Refused { reason } => {
            Err(refused(thread_refusal(&reason)))
        }
    }
}

async fn mutate_review(
    session: Arc<DashboardSession>,
    path: PathBuf,
    run: impl FnOnce(&Path, &Path, &Arc<store::SqlStore>) -> Result<Option<String>> + Send + 'static,
) -> Result<Option<String>> {
    let store = session.store();
    let common = session.stack_identity(&path)?;
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
            run(&canonical, &common, &store)
        })
        .await
}

impl RepositoryRuntime {
    pub fn pull_request_runs(
        &self,
        path: PathBuf,
        pull_request: PullRequestRef,
        known: Option<PullRequestRunsStamp>,
    ) -> RuntimeFuture<Option<PullRequestRuns>> {
        let store = self.session.store();
        run_on(&self.handle, async move {
            let repository = repository_text(&path)?.to_owned();
            if is_remote_endpoint(&repository) {
                return Ok(None);
            }
            runs_behind_pull_request(&store, repository, pull_request, known).await
        })
    }

    pub fn local_review_send_target(
        &self,
        path: PathBuf,
        id: String,
    ) -> RuntimeFuture<Option<AgentRunId>> {
        let bus = self.run_services.bus.clone();
        let store = self.session.store();
        run_on(&self.handle, async move {
            let bus = bus.ok_or_else(agent_bus_unavailable)?;
            let repository = repository_text(&path)?.to_owned();
            receiving_run(&bus, &store, repository, &id).await
        })
    }

    pub fn send_local_review_comments(
        &self,
        path: PathBuf,
        id: String,
        message: String,
        run: AgentRunId,
    ) -> RuntimeFuture<BusReviewBridge> {
        let bus = self.run_services.bus.clone();
        let store = self.session.store();
        run_on(&self.handle, async move {
            let bus = bus.ok_or_else(agent_bus_unavailable)?;
            let repository = repository_text(&path)?.to_owned();
            bridge_local_review(&bus, &store, repository, &id, message, Some(run)).await
        })
    }

    pub fn open_local_review(
        &self,
        path: PathBuf,
        id: LocalPullRequestId,
    ) -> RuntimeFuture<LocalReviewSnapshot> {
        self.on_session(move |session| async move {
            let store = session.store();
            let (canonical, common) = {
                let admission = session.repository_scope().admit(&path)?;
                (admission.canonical().to_path_buf(), admission.common().to_path_buf())
            };
            let (record, threads) = match local_review_quality::local_review_snapshot(
                &|operation| session.read(path.clone(), operation),
                id.clone(),
            )
            .await?
            {
                LocalReviewSnapshotRead::Found { record, threads } => (*record, threads),
                LocalReviewSnapshotRead::Missing => {
                    return Err(refused(copy::LOCAL_REVIEW_MISSING));
                }
                LocalReviewSnapshotRead::Unreadable { cause } => {
                    return Err(refused(unreadable_cause_copy(cause).as_str()));
                }
            };
            let threads = match threads {
                LocalReviewThreadListOutcome::Listed { result } => result.threads,
                LocalReviewThreadListOutcome::Refused { reason } => {
                    return Err(refused(thread_refusal(&reason)));
                }
            };
            let head_oid = record.head_oid.clone();
            let (check, reports, history) = run_blocking(LOCAL_REVIEW_STORE_OPERATION, move || {
                block_on(async {
                    let repository = repository_text(&canonical)?;
                    let check = local_review_quality::latest_check(
                        &common,
                        &store,
                        GetLatestLocalCheckRunRequest {
                            repository_path: repository.to_owned(),
                            id: id.clone(),
                            head_oid,
                        },
                    )
                    .await?;
                    let reports = match local_agent_review::list_admitted_local_agent_reviews(
                        &store,
                        repository,
                        id.as_str(),
                    )
                    .await?
                    {
                        LocalAgentReviewListOutcome::Available { reports } => reports,
                        LocalAgentReviewListOutcome::Unavailable(reason) => {
                            return Err(refused(availability_text(&reason)));
                        }
                    };
                    let mut history = Vec::with_capacity(reports.len());
                    for report in &reports {
                        let run = match store.get_agent_run(report.run_id).await {
                            Ok(record) => Some(record.run),
                            Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => None,
                            Err(error) => return Err(error),
                        };
                        history.push(history_row(report, run.as_ref()));
                    }
                    Ok((check, reports, history))
                })
            })
            .await?;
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
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let services = super::resolve_run_services(&cell, &session)?;
            if !services.local_reviewer_available(repository_text(&path)?)? {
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
    ) -> RuntimeFuture<Option<String>> {
        let settle = move |canonical: &Path, _: &Path, store: &Arc<store::SqlStore>| -> Result<_> {
            let repository = repository_text(canonical)?.to_owned();
            let request = SettleLocalAgentSuggestionRequest {
                repository_path: repository.clone(),
                local_pull_request_id: record.id,
                expected_revision_oid: record.revision_oid,
                suggestion_id,
                accept,
            };
            let outcome = block_on(local_agent_review::settle_admitted_local_agent_suggestion(
                store,
                &repository,
                &request,
            ))?;
            match outcome {
                LocalAgentSuggestionOutcome::Accepted | LocalAgentSuggestionOutcome::Rejected => {
                    Ok(None)
                }
                LocalAgentSuggestionOutcome::Unavailable(reason) => {
                    Err(refused(availability_text(&reason)))
                }
            }
        };
        self.on_session(move |session| async move {
            let _settlement = local_agent_review::hold_suggestion_settlement(&app_data_dir()?)
                .await
                .ok_or_else(|| {
                    refused(availability_text(&LocalAgentReviewAvailability::StorageUnavailable))
                })?;
            mutate_review(session, path, settle).await
        })
    }

    pub fn local_review_diff(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
    ) -> RuntimeFuture<Vec<DiffFile>> {
        self.on_session(move |session| async move {
            let outcome = local_review_quality::local_review_diff(
                &|operation| session.read(path.clone(), operation),
                record.id,
                record.revision_oid,
            )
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
        run: impl FnOnce(&Path, &Path, &Arc<store::SqlStore>) -> Result<Option<String>> + Send + 'static,
    ) -> RuntimeFuture<Option<String>> {
        self.on_session(move |session| mutate_review(session, path, run))
    }

    pub fn advance_local_review(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
        head: String,
    ) -> RuntimeFuture<Option<String>> {
        self.review_mutation(path, move |canonical, _, _| {
            let request = AdvanceLocalPullRequestHeadRequest {
                repository_path: repository_text(canonical)?.to_owned(),
                id: record.id,
                expected_revision_oid: record.revision_oid,
                head: LocalPullRequestSource::Branch { name: head },
            };
            let outcome = local_review_quality::advance(
                canonical,
                request,
                GitEnvironmentPolicy::ScrubInherited,
            )?;
            match outcome {
                LocalPullRequestAdvanceOutcome::Advanced { .. } => Ok(None),
                LocalPullRequestAdvanceOutcome::Refused { reason } => {
                    Err(refused(advance_refusal(&reason)))
                }
            }
        })
    }

    pub fn run_local_checks(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
    ) -> RuntimeFuture<Option<String>> {
        self.review_mutation(path, move |canonical, common, store| {
            let guest = local_checks::repository_check_guest(
                store,
                common,
                gitvane_core::flow_start::installed_worker_backend,
            )?;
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
                guest.as_deref(),
            ))?;
            match outcome {
                RunLocalChecksOutcome::Started { .. } => Ok(None),
                RunLocalChecksOutcome::Refused { reason } => Err(refused(check_refusal(&reason))),
            }
        })
    }

    pub fn merge_local_review(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
        target_branch: String,
        choice: MergeChoice,
    ) -> RuntimeFuture<Option<String>> {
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
            match outcome {
                MergeLocalPullRequestOutcome::Merged { .. } => Ok(None),
                MergeLocalPullRequestOutcome::Refused { reason } => {
                    Err(refused(merge_refusal(&reason)))
                }
            }
        })
    }

    pub fn reply_local_review_thread(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
        thread_id: String,
        body: String,
    ) -> RuntimeFuture<Option<String>> {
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
            let outcome = block_on(local_review_quality::reply_thread(canonical, store, request))?;
            thread_mutation(outcome)
        })
    }

    pub fn resolve_local_review_thread(
        &self,
        path: PathBuf,
        record: LocalPullRequestRecord,
        thread_id: String,
        resolved: bool,
    ) -> RuntimeFuture<Option<String>> {
        self.review_mutation(path, move |canonical, _, store| {
            let request = ResolveLocalReviewThreadRequest {
                repository_path: repository_text(canonical)?.to_owned(),
                local_pull_request_id: record.id,
                expected_revision_oid: record.revision_oid,
                thread_id,
                resolved,
            };
            let outcome =
                block_on(local_review_quality::resolve_thread(canonical, store, request))?;
            thread_mutation(outcome)
        })
    }
}
