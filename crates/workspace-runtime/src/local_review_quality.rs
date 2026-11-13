use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use shared_errors::{Error, MultiplanRejection, Result};
use shared_types::{
    AdvanceLocalPullRequestHeadRequest, CreateLocalPullRequestRequest,
    GetLatestLocalCheckRunRequest, ListLocalReviewThreadsRequest, LocalCheckRun,
    LocalCheckRunRefusal, LocalCheckStatus, LocalCommitOid, LocalMergeProjection,
    LocalMergeRefusal, LocalPullRequestAdvanceOutcome, LocalPullRequestAdvanceRefusal,
    LocalPullRequestCreateOutcome, LocalPullRequestCreateRefusal, LocalPullRequestDiff,
    LocalPullRequestDiffRefusal, LocalPullRequestId, LocalPullRequestProjection,
    LocalPullRequestRecord, LocalPullRequestRevisionOid, LocalPullRequestSource,
    LocalPullRequestState, LocalRepositoryIdentity, LocalReviewAnchorOutcome, LocalReviewAuthor,
    LocalReviewComment, LocalReviewProjectionFailure, LocalReviewThread,
    LocalReviewThreadListOutcome, LocalReviewThreadListing, LocalReviewThreadMutation,
    LocalReviewThreadMutationOutcome, LocalReviewThreadRefusal, MergeLocalPullRequestOutcome,
    MergeLocalPullRequestRequest, ReadLocalPullRequestDiffOutcome, ReadLocalPullRequestDiffRequest,
    ReplyLocalReviewThreadRequest, ResolveLocalReviewThreadRequest, RunLocalChecksOutcome,
    RunLocalChecksRequest,
};

use crate::flow_execution::FlowProgress;
use crate::local_checks::{
    LocalCheckGuest, LocalCheckMutationGate, resolve_local_check_programs,
    run_flow_check_suite_contained, run_flow_check_suite_contained_with_gate,
    run_local_check_suite_contained, run_review_check_suite_contained_with_checkpoint,
    run_review_check_suite_contained_with_gate,
};
use crate::mutations::{
    LocalMergePolicy, merge_local_pull_request_mutation_on_target_with_checkpoint as merge_mutation,
};
use crate::reads::{ReadOperation, ReadResult};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};

const INVALID_PATH: &str = "local review repository path is not UTF-8";
const INVALID_CLOCK: &str = "local review projection timestamp is unavailable";
const REVISION_EXHAUSTED: &str = "Local pull request revision counter is exhausted";
const CORRUPT_LOCAL_PULL_REQUEST: &str = "local pull request data is corrupt";
const MERGED_PULL_REQUEST_MISSING: &str = "merged local pull request is missing";
const MERGED_PULL_REQUEST_UNREADABLE: &str = "merged local pull request is unreadable";
const PROJECTION_OPERATION: &str = "local_pull_request_projection";
const PROJECTION_TABLE: &str = "local_pull_request_projection";

fn path_str(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| Error::Validation { reason: INVALID_PATH.to_owned() })
}

fn identity(path: &Path) -> Result<LocalRepositoryIdentity> {
    Ok(LocalRepositoryIdentity::new(path_str(path)?))
}

fn timestamp() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Validation { reason: INVALID_CLOCK.to_owned() })?;
    i64::try_from(elapsed.as_secs())
        .map_err(|_| Error::Validation { reason: INVALID_CLOCK.to_owned() })
}

pub fn source(source: LocalPullRequestSource) -> String {
    match source {
        LocalPullRequestSource::Commit { oid } => oid.as_str().to_owned(),
        LocalPullRequestSource::Branch { name } => name,
    }
}

pub fn record(
    identity: LocalRepositoryIdentity,
    value: &git_engine::LocalPullRequest,
) -> LocalPullRequestRecord {
    LocalPullRequestRecord {
        repository_identity: identity,
        id: shared_types::LocalPullRequestId::new(value.id.as_str()),
        title: value.title.clone(),
        state: match value.state {
            git_engine::LocalPullRequestState::Open => LocalPullRequestState::Open,
            git_engine::LocalPullRequestState::Merged => LocalPullRequestState::Closed,
        },
        base_oid: LocalCommitOid::new(value.base_oid.clone()),
        head_oid: LocalCommitOid::new(value.head_oid.clone()),
        revision: value.revision,
        revision_oid: LocalPullRequestRevisionOid::new(value.revision_oid.clone()),
    }
}

pub async fn publish(store: &store::SqlStore, record: LocalPullRequestRecord) -> Result<()> {
    store
        .upsert_local_pull_request_projection(store::LocalPullRequestProjectionRecord {
            record,
            projected_at: timestamp()?,
            generation: None,
        })
        .await
}

pub async fn publish_if_unchanged(
    store: &store::SqlStore,
    record: LocalPullRequestRecord,
    expected: Option<store::LocalPullRequestProjectionRecord>,
) -> Result<bool> {
    store
        .upsert_local_pull_request_projection_if_unchanged(
            store::LocalPullRequestProjectionRecord {
                record,
                projected_at: timestamp()?,
                generation: None,
            },
            expected,
        )
        .await
}

pub fn projection_failure(error: Error) -> LocalReviewProjectionFailure {
    match error {
        Error::Store { operation, table, detail } => {
            LocalReviewProjectionFailure { operation: operation.to_owned(), table, detail }
        }
        error => LocalReviewProjectionFailure {
            operation: PROJECTION_OPERATION.to_owned(),
            table: PROJECTION_TABLE.to_owned(),
            detail: error.to_string(),
        },
    }
}

pub async fn create(
    path: &Path,
    store: &store::SqlStore,
    request: CreateLocalPullRequestRequest,
    environment: git_engine::GitEnvironmentPolicy,
) -> Result<LocalPullRequestCreateOutcome> {
    create_with_publish(path, request, environment, |record| async {
        publish(store, record).await?;
        Ok(LocalPullRequestProjection::Current)
    })
    .await
}

pub async fn create_with_publish<F, Fut>(
    path: &Path,
    request: CreateLocalPullRequestRequest,
    environment: git_engine::GitEnvironmentPolicy,
    publish_record: F,
) -> Result<LocalPullRequestCreateOutcome>
where
    F: FnOnce(LocalPullRequestRecord) -> Fut,
    Fut: Future<Output = Result<LocalPullRequestProjection>>,
{
    let identity = identity(path)?;
    let engine = git_engine::CreateLocalPullRequestRequest {
        id: git_engine::LocalPullRequestId::parse(request.id.as_str())?,
        title: request.title,
        base: source(request.base),
        head: source(request.head),
    };
    match git_engine::create_local_pull_request(path_str(path)?, &engine, environment)? {
        git_engine::CreateLocalPullRequestOutcome::Created(value) => {
            let record = record(identity, &value);
            let projection = publish_record(record.clone()).await?;
            Ok(LocalPullRequestCreateOutcome::Created { record, projection })
        }
        git_engine::CreateLocalPullRequestOutcome::Refused(reason) => {
            let reason = match reason {
                git_engine::LocalPullRequestCreateRefusal::AlreadyExists {
                    observed_revision_oid,
                } => LocalPullRequestCreateRefusal::AlreadyExists {
                    observed_revision_oid: observed_revision_oid
                        .map(LocalPullRequestRevisionOid::new),
                },
                git_engine::LocalPullRequestCreateRefusal::Busy => {
                    LocalPullRequestCreateRefusal::Busy
                }
            };
            Ok(LocalPullRequestCreateOutcome::Refused { reason })
        }
    }
}

pub async fn advance(
    path: &Path,
    store: &store::SqlStore,
    request: AdvanceLocalPullRequestHeadRequest,
    environment: git_engine::GitEnvironmentPolicy,
) -> Result<LocalPullRequestAdvanceOutcome> {
    advance_with_publish(path, request, environment, |record| async {
        publish(store, record).await?;
        Ok(LocalPullRequestProjection::Current)
    })
    .await
}

pub async fn advance_with_publish<F, Fut>(
    path: &Path,
    request: AdvanceLocalPullRequestHeadRequest,
    environment: git_engine::GitEnvironmentPolicy,
    publish_record: F,
) -> Result<LocalPullRequestAdvanceOutcome>
where
    F: FnOnce(LocalPullRequestRecord) -> Fut,
    Fut: Future<Output = Result<LocalPullRequestProjection>>,
{
    let identity = identity(path)?;
    let engine = git_engine::AdvanceLocalPullRequestHeadRequest {
        id: git_engine::LocalPullRequestId::parse(request.id.as_str())?,
        expected_revision_oid: request.expected_revision_oid.as_str().to_owned(),
        head: source(request.head),
    };
    match git_engine::advance_local_pull_request_head(path_str(path)?, &engine, environment)? {
        git_engine::AdvanceLocalPullRequestHeadOutcome::Advanced(value) => {
            let record = record(identity, &value);
            let projection = publish_record(record.clone()).await?;
            Ok(LocalPullRequestAdvanceOutcome::Advanced { record, projection })
        }
        git_engine::AdvanceLocalPullRequestHeadOutcome::Refused(reason) => {
            let reason = match reason {
                git_engine::LocalPullRequestAdvanceRefusal::Changed {
                    expected_revision_oid,
                    observed_revision_oid,
                } => LocalPullRequestAdvanceRefusal::Changed {
                    expected_revision_oid: LocalPullRequestRevisionOid::new(expected_revision_oid),
                    observed_revision_oid: observed_revision_oid
                        .map(LocalPullRequestRevisionOid::new),
                },
                git_engine::LocalPullRequestAdvanceRefusal::Busy => {
                    LocalPullRequestAdvanceRefusal::Busy
                }
                git_engine::LocalPullRequestAdvanceRefusal::Missing => {
                    LocalPullRequestAdvanceRefusal::Missing
                }
                git_engine::LocalPullRequestAdvanceRefusal::RevisionExhausted => {
                    return Err(Error::Validation { reason: REVISION_EXHAUSTED.to_owned() });
                }
                git_engine::LocalPullRequestAdvanceRefusal::Corrupt(cause) => {
                    LocalPullRequestAdvanceRefusal::Corrupt { cause: format!("{cause:?}") }
                }
            };
            Ok(LocalPullRequestAdvanceOutcome::Refused { reason })
        }
    }
}

pub fn diff(
    path: &Path,
    request: ReadLocalPullRequestDiffRequest,
) -> Result<ReadLocalPullRequestDiffOutcome> {
    let identity = identity(path)?;
    let id = git_engine::LocalPullRequestId::parse(request.id.as_str())?;
    let expected = request.expected_revision_oid;
    match git_engine::open_local_pull_request(path_str(path)?, &id)? {
        git_engine::OpenLocalPullRequestOutcome::Missing => {
            Ok(ReadLocalPullRequestDiffOutcome::Refused {
                reason: LocalPullRequestDiffRefusal::Missing,
            })
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(value) => {
            Ok(ReadLocalPullRequestDiffOutcome::Refused {
                reason: LocalPullRequestDiffRefusal::Corrupt { cause: format!("{value:?}") },
            })
        }
        git_engine::OpenLocalPullRequestOutcome::Found(value) => {
            let record = record(identity, &value);
            if record.revision_oid != expected {
                return Ok(ReadLocalPullRequestDiffOutcome::Refused {
                    reason: LocalPullRequestDiffRefusal::Changed {
                        expected_revision_oid: expected,
                        observed_revision_oid: Some(record.revision_oid),
                    },
                });
            }
            let files = git_engine::diff_tree_to_tree(
                path_str(path)?,
                record.base_oid.as_str(),
                record.head_oid.as_str(),
            )?;
            Ok(ReadLocalPullRequestDiffOutcome::Found {
                diff: LocalPullRequestDiff { record, files },
            })
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalReviewUnreadableCause {
    NamespaceLimit,
    Reference,
    Object,
    Manifest,
    Revision,
    ComparisonCommit,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LocalReviewSnapshotRead {
    Found { record: Box<LocalPullRequestRecord>, threads: LocalReviewThreadListOutcome },
    Missing,
    Unreadable { cause: LocalReviewUnreadableCause },
}

pub fn read_snapshot(path: &Path, id: &LocalPullRequestId) -> Result<LocalReviewSnapshotRead> {
    let engine_id = git_engine::LocalPullRequestId::parse(id.as_str())?;
    match git_engine::open_local_pull_request(path_str(path)?, &engine_id)? {
        git_engine::OpenLocalPullRequestOutcome::Missing => Ok(LocalReviewSnapshotRead::Missing),
        git_engine::OpenLocalPullRequestOutcome::Refused(refusal) => {
            use git_engine::LocalPullRequestCorruption as Corruption;
            let cause = match refusal {
                git_engine::LocalPullRequestReadRefusal::NamespaceLimit { .. } => {
                    LocalReviewUnreadableCause::NamespaceLimit
                }
                git_engine::LocalPullRequestReadRefusal::Corrupt(corruption) => match corruption {
                    Corruption::MalformedReference { .. }
                    | Corruption::SymbolicReference { .. }
                    | Corruption::MissingTarget { .. } => LocalReviewUnreadableCause::Reference,
                    Corruption::MissingObject { .. }
                    | Corruption::WrongObjectKind { .. }
                    | Corruption::ObjectTooLarge { .. }
                    | Corruption::InvalidTreeShape => LocalReviewUnreadableCause::Object,
                    Corruption::InvalidManifest
                    | Corruption::UnsupportedSchema { .. }
                    | Corruption::UnsupportedState
                    | Corruption::InconsistentId
                    | Corruption::InconsistentPredecessor => LocalReviewUnreadableCause::Manifest,
                    Corruption::BrokenParentLayout => LocalReviewUnreadableCause::Revision,
                    Corruption::MissingComparisonCommit { .. } => {
                        LocalReviewUnreadableCause::ComparisonCommit
                    }
                },
            };
            Ok(LocalReviewSnapshotRead::Unreadable { cause })
        }
        git_engine::OpenLocalPullRequestOutcome::Found(value) => {
            let record = record(identity(path)?, &value);
            let threads = list_threads(
                path,
                ListLocalReviewThreadsRequest {
                    repository_path: path_str(path)?.to_owned(),
                    local_pull_request_id: id.clone(),
                    expected_revision_oid: record.revision_oid.clone(),
                },
            )?;
            Ok(LocalReviewSnapshotRead::Found { record: Box::new(record), threads })
        }
    }
}

pub async fn local_review_snapshot<R, F>(
    read: &R,
    id: LocalPullRequestId,
) -> Result<LocalReviewSnapshotRead>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    read(ReadOperation::LocalReviewSnapshot { id }).await?.into_local_review_snapshot()
}

pub async fn local_review_diff<R, F>(
    read: &R,
    id: LocalPullRequestId,
    expected_revision_oid: LocalPullRequestRevisionOid,
) -> Result<ReadLocalPullRequestDiffOutcome>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let outcome = read(ReadOperation::LocalReviewDiff { id, expected_revision_oid })
        .await?
        .into_local_review_diff()?;
    Ok(*outcome)
}

pub fn thread(value: git_engine::LocalReviewThread) -> LocalReviewThread {
    let anchor_outcome = match value.anchor_outcome {
        git_engine::LocalReviewAnchorOutcome::Kept => LocalReviewAnchorOutcome::Kept,
        git_engine::LocalReviewAnchorOutcome::Moved { previous } => {
            LocalReviewAnchorOutcome::Moved { previous }
        }
        git_engine::LocalReviewAnchorOutcome::Orphaned { reason } => {
            LocalReviewAnchorOutcome::Orphaned { reason }
        }
    };
    LocalReviewThread {
        id: value.id,
        anchor: value.anchor,
        anchor_outcome,
        comments: value
            .comments
            .into_iter()
            .map(|comment| LocalReviewComment {
                id: comment.id,
                author: match comment.author {
                    git_engine::LocalReviewAuthor::Human => LocalReviewAuthor::Human,
                    git_engine::LocalReviewAuthor::Agent { name } => {
                        LocalReviewAuthor::Agent { name }
                    }
                },
                body: comment.body,
                created_at: comment.created_at,
            })
            .collect(),
        resolved: value.resolved,
    }
}

pub fn thread_refusal(value: git_engine::LocalReviewThreadRefusal) -> LocalReviewThreadRefusal {
    match value {
        git_engine::LocalReviewThreadRefusal::Changed {
            expected_revision_oid,
            observed_revision_oid,
        } => LocalReviewThreadRefusal::Changed {
            expected_revision_oid: LocalPullRequestRevisionOid::new(expected_revision_oid),
            observed_revision_oid: observed_revision_oid.map(LocalPullRequestRevisionOid::new),
        },
        git_engine::LocalReviewThreadRefusal::PullRequestMissing => {
            LocalReviewThreadRefusal::PullRequestMissing
        }
        git_engine::LocalReviewThreadRefusal::PullRequestNotOpen => {
            LocalReviewThreadRefusal::PullRequestNotOpen
        }
        git_engine::LocalReviewThreadRefusal::ThreadMissing => {
            LocalReviewThreadRefusal::ThreadMissing
        }
        git_engine::LocalReviewThreadRefusal::DuplicateThread => {
            LocalReviewThreadRefusal::DuplicateThread
        }
        git_engine::LocalReviewThreadRefusal::DuplicateComment => {
            LocalReviewThreadRefusal::DuplicateComment
        }
        git_engine::LocalReviewThreadRefusal::ThreadLimit { max } => {
            LocalReviewThreadRefusal::ThreadLimit { max: max as u64 }
        }
        git_engine::LocalReviewThreadRefusal::CommentLimit { max } => {
            LocalReviewThreadRefusal::CommentLimit { max: max as u64 }
        }
        git_engine::LocalReviewThreadRefusal::BodyTooLarge { max_bytes } => {
            LocalReviewThreadRefusal::BodyTooLarge { max_bytes: max_bytes as u64 }
        }
        git_engine::LocalReviewThreadRefusal::AnchorOutsideDiff => {
            LocalReviewThreadRefusal::AnchorOutsideDiff
        }
        git_engine::LocalReviewThreadRefusal::Busy => LocalReviewThreadRefusal::Busy,
        git_engine::LocalReviewThreadRefusal::Corrupt(cause) => {
            LocalReviewThreadRefusal::Corrupt { cause: format!("{cause:?}") }
        }
    }
}

fn review_author(value: LocalReviewAuthor) -> git_engine::LocalReviewAuthor {
    match value {
        LocalReviewAuthor::Human => git_engine::LocalReviewAuthor::Human,
        LocalReviewAuthor::Agent { name } => git_engine::LocalReviewAuthor::Agent { name },
    }
}

pub fn thread_mutation_outcome(
    value: git_engine::LocalReviewThreadMutationOutcome,
    publish_result: impl FnOnce(&git_engine::LocalPullRequest) -> Result<()>,
) -> LocalReviewThreadMutationOutcome {
    match value {
        git_engine::LocalReviewThreadMutationOutcome::Refused(reason) => {
            LocalReviewThreadMutationOutcome::Refused { reason: thread_refusal(reason) }
        }
        git_engine::LocalReviewThreadMutationOutcome::Updated { pull_request, thread: changed } => {
            let revision_oid = LocalPullRequestRevisionOid::new(pull_request.revision_oid.clone());
            let (projection, projection_failure) = match publish_result(&pull_request) {
                Ok(()) => (LocalPullRequestProjection::Current, None),
                Err(error) => (
                    LocalPullRequestProjection::RebuildPending {
                        authoritative_revision_oid: revision_oid.clone(),
                    },
                    Some(projection_failure(error)),
                ),
            };
            LocalReviewThreadMutationOutcome::Updated {
                result: Box::new(LocalReviewThreadMutation {
                    revision_oid,
                    thread: thread(*changed),
                    projection,
                    projection_failure,
                }),
            }
        }
    }
}

async fn publish_thread_mutation(
    path: &Path,
    store: &store::SqlStore,
    outcome: git_engine::LocalReviewThreadMutationOutcome,
) -> Result<LocalReviewThreadMutationOutcome> {
    let identity = identity(path)?;
    let published = match &outcome {
        git_engine::LocalReviewThreadMutationOutcome::Updated { pull_request, .. } => {
            publish(store, record(identity, pull_request)).await
        }
        git_engine::LocalReviewThreadMutationOutcome::Refused(_) => Ok(()),
    };
    Ok(thread_mutation_outcome(outcome, |_| published))
}

pub async fn resolve_thread(
    path: &Path,
    store: &store::SqlStore,
    request: ResolveLocalReviewThreadRequest,
    environment: git_engine::GitEnvironmentPolicy,
) -> Result<LocalReviewThreadMutationOutcome> {
    let engine = git_engine::SetLocalReviewThreadResolutionRequest {
        id: git_engine::LocalPullRequestId::parse(request.local_pull_request_id.as_str())?,
        expected_revision_oid: request.expected_revision_oid.as_str().to_owned(),
        thread_id: request.thread_id,
        resolved: request.resolved,
    };
    let outcome =
        git_engine::set_local_review_thread_resolution(path_str(path)?, &engine, environment)?;
    publish_thread_mutation(path, store, outcome).await
}

pub async fn reply_thread(
    path: &Path,
    store: &store::SqlStore,
    request: ReplyLocalReviewThreadRequest,
    environment: git_engine::GitEnvironmentPolicy,
) -> Result<LocalReviewThreadMutationOutcome> {
    let engine = git_engine::ReplyLocalReviewThreadRequest {
        id: git_engine::LocalPullRequestId::parse(request.local_pull_request_id.as_str())?,
        expected_revision_oid: request.expected_revision_oid.as_str().to_owned(),
        thread_id: request.thread_id,
        comment_id: request.comment_id,
        author: review_author(request.author),
        body: request.body,
        created_at: request.created_at,
    };
    let outcome = git_engine::reply_local_review_thread(path_str(path)?, &engine, environment)?;
    publish_thread_mutation(path, store, outcome).await
}

pub fn list_threads(
    path: &Path,
    request: ListLocalReviewThreadsRequest,
) -> Result<LocalReviewThreadListOutcome> {
    let id = git_engine::LocalPullRequestId::parse(request.local_pull_request_id.as_str())?;
    match git_engine::list_local_review_threads(
        path_str(path)?,
        &id,
        request.expected_revision_oid.as_str(),
    )? {
        git_engine::ListLocalReviewThreadsOutcome::Listed { revision_oid, threads } => {
            Ok(LocalReviewThreadListOutcome::Listed {
                result: LocalReviewThreadListing {
                    revision_oid: LocalPullRequestRevisionOid::new(revision_oid),
                    threads: threads.into_iter().map(thread).collect(),
                },
            })
        }
        git_engine::ListLocalReviewThreadsOutcome::Refused(reason) => {
            Ok(LocalReviewThreadListOutcome::Refused { reason: thread_refusal(reason) })
        }
    }
}

pub async fn run_checks(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    request: RunLocalChecksRequest,
    guest: Option<&dyn LocalCheckGuest>,
) -> Result<RunLocalChecksOutcome> {
    run_checks_inner(
        path,
        common,
        store,
        request,
        guest,
        CheckHooks { progress: None, scope: None, admission: None, gate: None },
    )
    .await
}

pub async fn run_flow_checks(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    request: RunLocalChecksRequest,
    guest: Option<&dyn LocalCheckGuest>,
    progress: &dyn FlowProgress,
) -> Result<RunLocalChecksOutcome> {
    run_checks_inner(
        path,
        common,
        store,
        request,
        guest,
        CheckHooks { progress: Some(progress), scope: None, admission: None, gate: None },
    )
    .await
}

pub struct ScopedCheckHooks<'a> {
    pub scope: &'a RepositoryScope,
    pub admission: Option<&'a RepositoryAdmission>,
    pub gate: &'a dyn LocalCheckMutationGate,
}

struct CheckHooks<'a> {
    progress: Option<&'a dyn FlowProgress>,
    scope: Option<&'a RepositoryScope>,
    admission: Option<&'a RepositoryAdmission>,
    gate: Option<&'a dyn LocalCheckMutationGate>,
}

pub async fn run_flow_checks_with_repository_scope(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    request: RunLocalChecksRequest,
    guest: Option<&dyn LocalCheckGuest>,
    progress: &dyn FlowProgress,
    hooks: ScopedCheckHooks<'_>,
) -> Result<RunLocalChecksOutcome> {
    run_checks_inner(
        path,
        common,
        store,
        request,
        guest,
        CheckHooks {
            progress: Some(progress),
            scope: Some(hooks.scope),
            admission: hooks.admission,
            gate: Some(hooks.gate),
        },
    )
    .await
}

async fn run_checks_inner(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    request: RunLocalChecksRequest,
    guest: Option<&dyn LocalCheckGuest>,
    hooks: CheckHooks<'_>,
) -> Result<RunLocalChecksOutcome> {
    let CheckHooks { progress, scope, admission, gate } = hooks;
    let repository_identity = identity(common)?;
    let repo_path = path_str(path)?;
    let id = git_engine::LocalPullRequestId::parse(request.id.as_str())?;
    match admitted(scope, admission, path, || git_engine::open_local_pull_request(repo_path, &id))?
    {
        git_engine::OpenLocalPullRequestOutcome::Found(record)
            if record.head_oid == request.expected_head_oid.as_str() => {}
        git_engine::OpenLocalPullRequestOutcome::Found(record) => {
            return Ok(RunLocalChecksOutcome::Refused {
                reason: LocalCheckRunRefusal::HeadMoved {
                    observed_head_oid: LocalCommitOid::new(record.head_oid),
                },
            });
        }
        git_engine::OpenLocalPullRequestOutcome::Missing => {
            return Ok(RunLocalChecksOutcome::Refused { reason: LocalCheckRunRefusal::Missing });
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(reason) => {
            return Ok(RunLocalChecksOutcome::Refused { reason: local_check_refusal(reason)? });
        }
    }
    let definitions = store.list_local_check_definitions(repository_identity.clone()).await?;
    let checks = resolve_local_check_programs(definitions, guest);
    let outcome = match progress {
        Some(progress) => match gate {
            Some(gate) => {
                run_flow_check_suite_contained_with_gate(
                    repo_path,
                    request.id.as_str(),
                    request.expected_head_oid.as_str(),
                    checks,
                    guest,
                    progress,
                    gate,
                )
                .await?
            }
            None => {
                run_flow_check_suite_contained(
                    repo_path,
                    request.id.as_str(),
                    request.expected_head_oid.as_str(),
                    checks,
                    guest,
                    progress,
                )
                .await?
            }
        },
        None => {
            run_local_check_suite_contained(
                repo_path,
                request.id.as_str(),
                request.expected_head_oid.as_str(),
                checks,
                guest,
            )
            .await?
        }
    };
    if let RunLocalChecksOutcome::Started { run } = &outcome
        && recordable_local_check_run(run)
    {
        if let Some(progress) = progress {
            progress.ensure_active()?;
        }
        store.record_local_check_run(repository_identity, request.id, run.clone()).await?;
    }
    Ok(outcome)
}

pub async fn run_checks_with_gate(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    request: RunLocalChecksRequest,
    guest: Option<&dyn LocalCheckGuest>,
    checkpoint: &dyn Fn() -> Result<()>,
    gate: Option<&dyn LocalCheckMutationGate>,
) -> Result<RunLocalChecksOutcome> {
    checkpoint()?;
    let repository_identity = identity(common)?;
    let repo_path = path_str(path)?;
    let id = git_engine::LocalPullRequestId::parse(request.id.as_str())?;
    match git_engine::open_local_pull_request(repo_path, &id)? {
        git_engine::OpenLocalPullRequestOutcome::Found(record)
            if record.head_oid == request.expected_head_oid.as_str() => {}
        git_engine::OpenLocalPullRequestOutcome::Found(record) => {
            return Ok(RunLocalChecksOutcome::Refused {
                reason: LocalCheckRunRefusal::HeadMoved {
                    observed_head_oid: LocalCommitOid::new(record.head_oid),
                },
            });
        }
        git_engine::OpenLocalPullRequestOutcome::Missing => {
            return Ok(RunLocalChecksOutcome::Refused { reason: LocalCheckRunRefusal::Missing });
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(reason) => {
            return Ok(RunLocalChecksOutcome::Refused { reason: local_check_refusal(reason)? });
        }
    }
    let definitions = store.list_local_check_definitions(repository_identity.clone()).await?;
    let outcome = match gate {
        Some(gate) => {
            run_review_check_suite_contained_with_gate(
                repo_path,
                request.id.as_str(),
                request.expected_head_oid.as_str(),
                definitions,
                guest,
                checkpoint,
                gate,
            )
            .await?
        }
        None => {
            run_review_check_suite_contained_with_checkpoint(
                repo_path,
                request.id.as_str(),
                request.expected_head_oid.as_str(),
                definitions,
                guest,
                checkpoint,
            )
            .await?
        }
    };
    checkpoint()?;
    if let RunLocalChecksOutcome::Started { run } = &outcome
        && recordable_local_check_run(run)
    {
        store.record_local_check_run(repository_identity, request.id, run.clone()).await?;
    }
    Ok(outcome)
}

pub fn local_check_refusal(
    refusal: git_engine::LocalPullRequestReadRefusal,
) -> Result<LocalCheckRunRefusal> {
    match refusal {
        git_engine::LocalPullRequestReadRefusal::NamespaceLimit { .. } => {
            Ok(LocalCheckRunRefusal::NotOpen)
        }
        git_engine::LocalPullRequestReadRefusal::Corrupt(cause) => {
            Err(Error::Validation { reason: format!("{CORRUPT_LOCAL_PULL_REQUEST}: {cause:?}") })
        }
    }
}

pub fn recordable_local_check_run(run: &LocalCheckRun) -> bool {
    !run.checks.iter().any(|check| matches!(check.status, LocalCheckStatus::LaunchFailed { .. }))
}

pub async fn latest_check(
    path: &Path,
    store: &store::SqlStore,
    request: GetLatestLocalCheckRunRequest,
) -> Result<Option<LocalCheckRun>> {
    store.latest_local_check_run(identity(path)?, request.id, request.head_oid).await
}

pub async fn merge(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    request: MergeLocalPullRequestRequest,
    environment: git_engine::GitEnvironmentPolicy,
) -> Result<MergeLocalPullRequestOutcome> {
    merge_with_target(
        path,
        common,
        store,
        request,
        MergeExecution { expected_target_oid: None, environment, scope: None, admission: None },
        || Ok(()),
    )
    .await
}

pub async fn merge_on_target(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    request: MergeLocalPullRequestRequest,
    expected_target_oid: &str,
    environment: git_engine::GitEnvironmentPolicy,
) -> Result<MergeLocalPullRequestOutcome> {
    merge_on_target_with_checkpoint(
        path,
        common,
        store,
        request,
        expected_target_oid,
        environment,
        || Ok(()),
    )
    .await
}

pub async fn merge_on_target_with_checkpoint(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    request: MergeLocalPullRequestRequest,
    expected_target_oid: &str,
    environment: git_engine::GitEnvironmentPolicy,
    checkpoint: impl Fn() -> Result<()>,
) -> Result<MergeLocalPullRequestOutcome> {
    merge_with_target(
        path,
        common,
        store,
        request,
        MergeExecution {
            expected_target_oid: Some(expected_target_oid),
            environment,
            scope: None,
            admission: None,
        },
        checkpoint,
    )
    .await
}

pub struct ScopedMergeTarget<'a> {
    pub expected_target_oid: &'a str,
    pub scope: Arc<RepositoryScope>,
    pub admission: Option<&'a RepositoryAdmission>,
}

struct MergeExecution<'a> {
    expected_target_oid: Option<&'a str>,
    environment: git_engine::GitEnvironmentPolicy,
    scope: Option<Arc<RepositoryScope>>,
    admission: Option<&'a RepositoryAdmission>,
}

pub async fn merge_on_target_with_repository_scope(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    request: MergeLocalPullRequestRequest,
    target: ScopedMergeTarget<'_>,
    environment: git_engine::GitEnvironmentPolicy,
    checkpoint: impl Fn() -> Result<()>,
) -> Result<MergeLocalPullRequestOutcome> {
    merge_with_target(
        path,
        common,
        store,
        request,
        MergeExecution {
            expected_target_oid: Some(target.expected_target_oid),
            environment,
            scope: Some(target.scope),
            admission: target.admission,
        },
        checkpoint,
    )
    .await
}

fn admitted<T>(
    scope: Option<&RepositoryScope>,
    admission: Option<&RepositoryAdmission>,
    path: &Path,
    operation: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let Some(scope) = scope else {
        return operation();
    };
    if let Some(admission) = admission {
        if admission.canonical() != path {
            return Err(Error::RepositoryNotInSession { path: Some(path.to_path_buf()) });
        }
        return scope.with_valid_admission(admission, || admission.with_binding(operation));
    }
    let admission = scope.admit(path)?;
    scope.with_valid_admission(&admission, || admission.with_binding(operation))
}

async fn merge_with_target(
    path: &Path,
    common: &Path,
    store: &store::SqlStore,
    request: MergeLocalPullRequestRequest,
    execution: MergeExecution<'_>,
    checkpoint: impl Fn() -> Result<()>,
) -> Result<MergeLocalPullRequestOutcome> {
    let MergeExecution { expected_target_oid, environment, scope, admission } = execution;
    let worktree = path_str(path)?;
    let common = path_str(common)?;
    let multiplan_guard =
        crate::multiplan::merge_guard(store, worktree, request.id.as_str(), &request.target_branch)
            .await?;
    let id = git_engine::LocalPullRequestId::parse(request.id.as_str())?;
    let unresolved = admitted(scope.as_deref(), admission, path, || {
        git_engine::unresolved_local_review_thread_count(worktree, &id)
    })?;
    let Ok(unresolved) = u64::try_from(unresolved) else {
        return Ok(MergeLocalPullRequestOutcome::Refused {
            reason: LocalMergeRefusal::ThreadStateUnavailable,
        });
    };
    let Ok(checks) = store
        .latest_local_check_verdict(
            LocalRepositoryIdentity::new(common),
            request.id.clone(),
            request.expected_head_oid.clone(),
        )
        .await
    else {
        return Ok(MergeLocalPullRequestOutcome::Refused {
            reason: LocalMergeRefusal::CheckStateUnavailable,
        });
    };
    let structural = crate::repository_settings::policy(store, Path::new(common))?;
    checkpoint()?;
    let mutation_scope = scope.clone();
    let outcome = match &multiplan_guard {
        Some(guard) => {
            let worktree = worktree.to_owned();
            let target_oid = expected_target_oid.map(str::to_owned);
            store::with_multiplan_merge_guard(
                store,
                guard.multiplan_id.clone(),
                guard.revision,
                guard.execution_id.clone(),
                crate::unix_millis::now().map_err(|_| Error::Multiplan {
                    reason: MultiplanRejection::TimestampUnavailable,
                })?,
                move || {
                    let outcome = admitted(
                        mutation_scope.as_deref(),
                        admission,
                        Path::new(&worktree),
                        || {
                            merge_mutation(
                                &worktree,
                                request,
                                target_oid.as_deref(),
                                checks,
                                unresolved,
                                LocalMergePolicy { environment, structural },
                                checkpoint,
                            )
                        },
                    )?;
                    let merged = matches!(&outcome, MergeLocalPullRequestOutcome::Merged { .. });
                    Ok((outcome, merged))
                },
            )?
        }
        None => admitted(scope.as_deref(), admission, path, || {
            merge_mutation(
                worktree,
                request,
                expected_target_oid,
                checks,
                unresolved,
                LocalMergePolicy { environment, structural },
                checkpoint,
            )
        })?,
    };
    if matches!(&outcome, MergeLocalPullRequestOutcome::Merged { .. }) {
        let projection_result = match admitted(scope.as_deref(), admission, path, || {
            git_engine::open_local_pull_request(worktree, &id)
        }) {
            Ok(git_engine::OpenLocalPullRequestOutcome::Found(value)) => {
                publish(store, record(LocalRepositoryIdentity::new(worktree), &value)).await
            }
            Ok(git_engine::OpenLocalPullRequestOutcome::Missing) => {
                Err(Error::Validation { reason: MERGED_PULL_REQUEST_MISSING.to_owned() })
            }
            Ok(git_engine::OpenLocalPullRequestOutcome::Refused(reason)) => {
                Err(Error::Validation {
                    reason: format!("{MERGED_PULL_REQUEST_UNREADABLE}: {reason:?}"),
                })
            }
            Err(error) => Err(error),
        };
        return Ok(completed_merge(outcome, projection_result));
    }
    Ok(outcome)
}

pub fn completed_merge(
    outcome: MergeLocalPullRequestOutcome,
    projection_result: Result<()>,
) -> MergeLocalPullRequestOutcome {
    match outcome {
        MergeLocalPullRequestOutcome::Merged { merge_oid, target_branch, .. } => {
            let projection = if projection_result.is_ok() {
                LocalMergeProjection::Current
            } else {
                LocalMergeProjection::RebuildPending
            };
            MergeLocalPullRequestOutcome::Merged { merge_oid, target_branch, projection }
        }
        refused => refused,
    }
}
