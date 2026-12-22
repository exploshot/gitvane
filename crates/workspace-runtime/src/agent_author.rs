use git_engine::{
    AdvanceLocalPullRequestHeadOutcome, AgentWorktreeIdentity, CreateLocalPullRequestOutcome,
    GitEnvironmentPolicy, LocalPullRequest, LocalPullRequestId, LocalPullRequestState,
    MAX_LOCAL_PULL_REQUEST_TITLE_BYTES, OpenLocalPullRequestOutcome,
};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use shared_errors::{
    AgentRunError, AgentRunRequestField, Error, InvalidRequestSite, LocalReviewRefusal, Result,
};
use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::durable::AgentCli;
use shared_types::review_target::ReviewTarget;
use shared_types::{LocalPullRequestRecord, LocalRepositoryIdentity, LocalReviewProjectionFailure};
use store::{AgentRunRecord, SqlStore, StoredAgentRunDelivery, StoredDeliveredCommits};

use crate::agent_deliveries::record_delivery;
use crate::agent_runs::RunServices;
use crate::blocking::run_blocking;
use crate::dashboard_session::DashboardSession;
use crate::local_review_quality;
use crate::reads::ReadOperation;

pub const NEW_AUTHOR_PREFIX: &str = "author:";
pub const MULTIPLAN_AUTHOR_PREFIX: &str = "multiplan-author:";
pub const REVISION_AUTHOR_PREFIX: &str = "local-pr:";
pub const REVIEW_TARGET_PREFIX: &str = "review-target:";
pub const REVIEW_TARGET_INSTRUCTION: &str = "Review the commits in this range:";
pub const AUTHOR_COMMIT_INSTRUCTION: &str =
    "Commit the completed change in this isolated worktree.";
const LOCAL_PR_ID_PREFIX: &str = "local-";
const PULL_REQUEST_LOOKUP_OPERATION: &str = "agent_run_pull_request_lookup";
const PROJECTION_ATTEMPTS: usize = 3;
const PROJECTION_OPERATION: &str = "author_projection_compare_and_swap";
const PROJECTION_TABLE: &str = "local_pull_request_projection";
const PROJECTION_CONTENTION: &str = "local pull request projection changed repeatedly";
const PUBLISHED_REF_CHANGED: &str = "local pull request changed after Author publication";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthorTask {
    New { id: Option<LocalPullRequestId>, base_oid: String, title: String },
    Revision { id: LocalPullRequestId, expected_revision_oid: String, base_oid: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum AuthorArtifact {
    New { id: String, title: String, base_oid: String, head_oid: String },
    Revision { id: String, expected_revision_oid: String, head_oid: String },
    Unavailable { reason: AuthorArtifactUnavailableReason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthorArtifactUnavailableReason {
    WorktreeMissing,
    WorktreeChanged,
    RepositoryUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum AuthorPublishOutcome {
    Published { record: LocalPullRequestRecord },
    ProjectionPending { record: LocalPullRequestRecord, failure: LocalReviewProjectionFailure },
    Unavailable { reason: AuthorArtifactUnavailableReason },
    Refused { reason: AuthorPublishRefusal },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthorPublishRefusal {
    AlreadyExists,
    Changed,
    Missing,
    Busy,
    Corrupt,
    RevisionExhausted,
}

pub trait AuthorGit {
    fn open_author_pull_request(
        &self,
        repo_path: &str,
        id: &LocalPullRequestId,
    ) -> Result<LocalPullRequest>;
    fn head(&self, repo_path: &str, identity: &AgentWorktreeIdentity, base: &str)
    -> Result<String>;
    fn position_author_worktree(
        &self,
        repo_path: &str,
        identity: &AgentWorktreeIdentity,
        base: &str,
    ) -> Result<()>;
}

pub trait AuthorPublishGit {
    fn open(&self, repo_path: &str, id: &LocalPullRequestId)
    -> Result<OpenLocalPullRequestOutcome>;
    fn create(
        &self,
        repo_path: &str,
        request: &git_engine::CreateLocalPullRequestRequest,
        environment: GitEnvironmentPolicy,
    ) -> Result<CreateLocalPullRequestOutcome>;
    fn advance(
        &self,
        repo_path: &str,
        request: &git_engine::AdvanceLocalPullRequestHeadRequest,
        environment: GitEnvironmentPolicy,
    ) -> Result<AdvanceLocalPullRequestHeadOutcome>;
    fn matches_advance(
        &self,
        repo_path: &str,
        id: &LocalPullRequestId,
        expected_revision_oid: &str,
        observed_revision_oid: &str,
    ) -> Result<bool>;
}

pub struct GitAuthor;

impl AuthorGit for GitAuthor {
    fn open_author_pull_request(
        &self,
        repo_path: &str,
        id: &LocalPullRequestId,
    ) -> Result<LocalPullRequest> {
        match git_engine::open_local_pull_request(repo_path, id)? {
            OpenLocalPullRequestOutcome::Found(value) => Ok(value),
            OpenLocalPullRequestOutcome::Missing | OpenLocalPullRequestOutcome::Refused(_) => {
                Err(unavailable())
            }
        }
    }

    fn head(
        &self,
        repo_path: &str,
        identity: &AgentWorktreeIdentity,
        base: &str,
    ) -> Result<String> {
        git_engine::committed_agent_worktree_head(repo_path, identity, base)
    }

    fn position_author_worktree(
        &self,
        repo_path: &str,
        identity: &AgentWorktreeIdentity,
        base: &str,
    ) -> Result<()> {
        git_engine::position_agent_worktree(repo_path, identity, base)
    }
}

impl AuthorPublishGit for GitAuthor {
    fn open(
        &self,
        repo_path: &str,
        id: &LocalPullRequestId,
    ) -> Result<OpenLocalPullRequestOutcome> {
        git_engine::open_local_pull_request(repo_path, id)
    }

    fn create(
        &self,
        repo_path: &str,
        request: &git_engine::CreateLocalPullRequestRequest,
        environment: GitEnvironmentPolicy,
    ) -> Result<CreateLocalPullRequestOutcome> {
        git_engine::create_local_pull_request(repo_path, request, environment)
    }

    fn advance(
        &self,
        repo_path: &str,
        request: &git_engine::AdvanceLocalPullRequestHeadRequest,
        environment: GitEnvironmentPolicy,
    ) -> Result<AdvanceLocalPullRequestHeadOutcome> {
        git_engine::advance_local_pull_request_head(repo_path, request, environment)
    }

    fn matches_advance(
        &self,
        repo_path: &str,
        id: &LocalPullRequestId,
        expected_revision_oid: &str,
        observed_revision_oid: &str,
    ) -> Result<bool> {
        git_engine::matches_local_pull_request_head_advance(
            repo_path,
            id,
            expected_revision_oid,
            observed_revision_oid,
        )
    }
}

fn validate_author_title(title: &str) -> Result<()> {
    if title.trim().is_empty()
        || title.len() > MAX_LOCAL_PULL_REQUEST_TITLE_BYTES
        || title.chars().any(char::is_control)
    {
        return Err(invalid_task_ref());
    }
    Ok(())
}

pub const MAX_AUTHOR_TITLE_BYTES: usize = 256;

pub fn author_task_ref(target_sha: &str, title: &str) -> Result<String> {
    validate_oid(target_sha)?;
    if title.len() > MAX_AUTHOR_TITLE_BYTES {
        return Err(invalid_task_ref());
    }
    validate_author_title(title)?;
    Ok(format!("{NEW_AUTHOR_PREFIX}{target_sha}:{title}"))
}

fn instructions_or_refuse(instructions: &str) -> Result<&str> {
    let instructions = instructions.trim();
    if instructions.is_empty() {
        return Err(Error::invalid_agent_run(InvalidRequestSite::RunInputInstructionsInvalid));
    }
    Ok(instructions)
}

#[derive(Debug, Clone, Copy)]
pub struct RunBrief<'a> {
    pub title: &'a str,
    pub instructions: &'a str,
    pub antigravity_account: Option<&'a AccountId>,
}

fn run_request(
    services: &RunServices,
    repository: &str,
    kind: RunKind,
    task_ref: String,
    task: String,
    brief: RunBrief<'_>,
) -> Result<AgentRunRequest> {
    let input = AgentRunInput::new(BoundedText::new(task)?, Vec::new())?;
    let input = match brief.antigravity_account {
        Some(account) => {
            input.with_selected_cli(AgentCli::Antigravity).with_account_pin(account.clone())
        }
        None => services.pin_run_cli(kind, input)?,
    };
    let isolation = services.effective_isolation_for(kind, Some(&input))?;
    AgentRunRequest::new(
        AgentRunId::generate()?,
        repository.to_owned(),
        kind,
        task_ref,
        isolation,
        input,
    )?
    .with_origin(Some(brief.title.trim().to_owned()), None, None)
}

pub fn author_run_request(
    services: &RunServices,
    repository: &str,
    head: &str,
    brief: RunBrief<'_>,
) -> Result<AgentRunRequest> {
    let instructions = instructions_or_refuse(brief.instructions)?;
    let task_ref = author_task_ref(head, brief.title.trim())?;
    let task = format!("{instructions}\n\n{AUTHOR_COMMIT_INSTRUCTION}");
    run_request(services, repository, RunKind::Author, task_ref, task, brief)
}

async fn resolve_review_range(
    session: &DashboardSession,
    repository: &str,
    current_head: &str,
    target: &ReviewTarget,
) -> Result<(String, String)> {
    target.validate()?;
    let path = PathBuf::from(repository);
    let resolve = |revision: String| async {
        session
            .read(path.clone(), ReadOperation::ResolveRevision { revision })
            .await?
            .into_resolve_revision()
    };
    let (base, head) = match target {
        ReviewTarget::Branch { name } => {
            let head = resolve(format!("refs/heads/{name}")).await?;
            let base = session
                .read(
                    path.clone(),
                    ReadOperation::ResolveMergeBase {
                        base_sha: current_head.to_owned(),
                        head_sha: head.clone(),
                    },
                )
                .await?
                .into_resolve_merge_base()?;
            (base, head)
        }
        ReviewTarget::CommitRange { base_oid, head_oid } => {
            (resolve(base_oid.clone()).await?, resolve(head_oid.clone()).await?)
        }
    };
    if base == head {
        return Err(Error::invalid_agent_run(InvalidRequestSite::ReviewRangeEmpty));
    }
    let ancestor = session
        .read(
            path,
            ReadOperation::IsAncestor { ancestor_sha: base.clone(), descendant_sha: head.clone() },
        )
        .await?
        .into_is_ancestor()?;
    if !ancestor {
        return Err(Error::invalid_agent_run(InvalidRequestSite::AgentRunDtoValidation));
    }
    Ok((base, head))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRange {
    pub base_oid: String,
    pub head_oid: String,
}

pub fn parse_review_task(value: &str) -> Result<Option<ReviewRange>> {
    let Some(range) = value.strip_prefix(REVIEW_TARGET_PREFIX) else { return Ok(None) };
    let (base_oid, head_oid) = range.split_once(':').ok_or_else(invalid_task_ref)?;
    validate_oid(base_oid)?;
    validate_oid(head_oid)?;
    if base_oid.eq_ignore_ascii_case(head_oid) {
        return Err(invalid_task_ref());
    }
    Ok(Some(ReviewRange { base_oid: base_oid.to_owned(), head_oid: head_oid.to_owned() }))
}

pub fn prepare_reviewer_worktree(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
    task_ref: &str,
    git: &impl AuthorGit,
) -> Result<()> {
    let Some(range) = parse_review_task(task_ref)? else { return Ok(()) };
    git.position_author_worktree(repo_path, identity, &range.head_oid)
}

pub async fn review_run_request(
    session: &DashboardSession,
    services: &RunServices,
    repository: &str,
    current_head: &str,
    target: &ReviewTarget,
    brief: RunBrief<'_>,
) -> Result<AgentRunRequest> {
    let instructions = instructions_or_refuse(brief.instructions)?;
    let (base, head) = resolve_review_range(session, repository, current_head, target).await?;
    let task_ref = format!("{REVIEW_TARGET_PREFIX}{base}:{head}");
    let task = format!("{instructions}\n\n{REVIEW_TARGET_INSTRUCTION} {base}..{head}");
    run_request(services, repository, RunKind::Reviewer, task_ref, task, brief)
}

fn parse_new_author(id: Option<LocalPullRequestId>, body: &str) -> Result<AuthorTask> {
    let (base_oid, title) = body.split_once(':').ok_or_else(invalid_task_ref)?;
    validate_oid(base_oid)?;
    validate_author_title(title)?;
    Ok(AuthorTask::New { id, base_oid: base_oid.to_owned(), title: title.to_owned() })
}

fn parse_pull_request_id(id: &str) -> Result<LocalPullRequestId> {
    LocalPullRequestId::parse(id).map_err(|_| invalid_task_ref())
}

pub fn parse_author_task(value: &str) -> Result<Option<AuthorTask>> {
    if let Some(bound) = value.strip_prefix(MULTIPLAN_AUTHOR_PREFIX) {
        let (id, body) = bound.split_once(':').ok_or_else(invalid_task_ref)?;
        return parse_new_author(Some(parse_pull_request_id(id)?), body).map(Some);
    }
    if let Some(body) = value.strip_prefix(NEW_AUTHOR_PREFIX) {
        return parse_new_author(None, body).map(Some);
    }
    if let Some(revision) = value.strip_prefix(REVISION_AUTHOR_PREFIX) {
        let (id, revision) = revision.split_once(':').ok_or_else(invalid_task_ref)?;
        let (expected_revision_oid, base_oid) =
            revision.split_once(':').ok_or_else(invalid_task_ref)?;
        validate_oid(expected_revision_oid)?;
        validate_oid(base_oid)?;
        return Ok(Some(AuthorTask::Revision {
            id: parse_pull_request_id(id)?,
            expected_revision_oid: expected_revision_oid.to_owned(),
            base_oid: base_oid.to_owned(),
        }));
    }
    Ok(None)
}

pub fn prepare_author_worktree(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
    task_ref: &str,
    git: &impl AuthorGit,
) -> Result<()> {
    let Some(task) = parse_author_task(task_ref)? else { return Ok(()) };
    let base = match task {
        AuthorTask::New { base_oid, .. } => base_oid,
        AuthorTask::Revision { id, expected_revision_oid, base_oid } => {
            let pull_request = git.open_author_pull_request(repo_path, &id)?;
            if pull_request.revision_oid != expected_revision_oid
                || pull_request.head_oid != base_oid
                || pull_request.state != git_engine::LocalPullRequestState::Open
            {
                return Err(unavailable());
            }
            pull_request.head_oid
        }
    };
    git.position_author_worktree(repo_path, identity, &base)
}

pub fn author_artifact(
    repo_path: &str,
    record: &AgentRunRecord,
    git: &impl AuthorGit,
) -> Result<AuthorArtifact> {
    if record.run.kind != RunKind::Author
        || !matches!(record.run.state, RunState::Completed | RunState::Idle)
    {
        return Err(unavailable());
    }
    let task = parse_author_task(&record.task_ref)?.ok_or_else(unavailable)?;
    let (Some(worktree_id), Some(path), Some(admin_identity)) = (
        record.run.worktree_id,
        record.run.worktree_path.as_deref(),
        record.worktree_admin_identity.as_deref(),
    ) else {
        return Ok(AuthorArtifact::Unavailable {
            reason: AuthorArtifactUnavailableReason::WorktreeMissing,
        });
    };
    let identity = AgentWorktreeIdentity {
        repository_id: record.run.repository_id.clone(),
        worktree_id,
        canonical_path: path.into(),
        admin_identity: admin_identity.to_owned(),
    };
    match task {
        AuthorTask::New { id, base_oid, title } => {
            let Ok(head_oid) = git.head(repo_path, &identity, &base_oid) else {
                return Ok(AuthorArtifact::Unavailable {
                    reason: AuthorArtifactUnavailableReason::WorktreeChanged,
                });
            };
            Ok(AuthorArtifact::New {
                id: match id {
                    Some(id) => id.as_str().to_owned(),
                    None => local_pr_id_for_run(record.run.run_id),
                },
                title,
                base_oid,
                head_oid,
            })
        }
        AuthorTask::Revision { id, expected_revision_oid, base_oid } => {
            let pull_request = git.open_author_pull_request(repo_path, &id)?;
            if pull_request.state != git_engine::LocalPullRequestState::Open {
                return Err(unavailable());
            }
            let Ok(head_oid) = git.head(repo_path, &identity, &base_oid) else {
                return Ok(AuthorArtifact::Unavailable {
                    reason: AuthorArtifactUnavailableReason::WorktreeChanged,
                });
            };
            Ok(AuthorArtifact::Revision {
                id: id.as_str().to_owned(),
                expected_revision_oid,
                head_oid,
            })
        }
    }
}

pub(crate) fn local_pr_id_for_run(run_id: shared_types::agent_runtime::AgentRunId) -> String {
    format!("{LOCAL_PR_ID_PREFIX}{run_id}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestRef {
    Local(String),
    Head(String),
}

pub fn authored_pull_request(record: &AgentRunRecord) -> Result<Option<String>> {
    if record.run.kind != RunKind::Author {
        return Ok(None);
    }
    Ok(parse_author_task(&record.task_ref)?.map(|task| match task {
        AuthorTask::New { id: Some(id), .. } | AuthorTask::Revision { id, .. } => {
            id.as_str().to_owned()
        }
        AuthorTask::New { id: None, .. } => local_pr_id_for_run(record.run.run_id),
    }))
}

fn pull_request_ids(repo_path: &str, pull_request: PullRequestRef) -> Result<Vec<String>> {
    let head = match pull_request {
        PullRequestRef::Local(id) => return Ok(vec![id]),
        PullRequestRef::Head(head) => head,
    };
    match git_engine::list_local_pull_requests(repo_path)? {
        git_engine::ListLocalPullRequestsOutcome::Listed(records) => Ok(records
            .into_iter()
            .filter(|record| record.head_oid == head)
            .map(|record| record.id.as_str().to_owned())
            .collect()),
        git_engine::ListLocalPullRequestsOutcome::Refused(refusal) => {
            Err(Error::LocalReviewRefused { reason: LocalReviewRefusal::from(&refusal) })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestRunsStamp {
    repository_id: String,
    pull_requests: Vec<String>,
    run_clock: u64,
}

#[derive(Debug, Clone)]
pub struct PullRequestRuns {
    pub runs: Vec<AgentRun>,
    pub unreadable: usize,
    pub stamp: PullRequestRunsStamp,
}

pub async fn runs_behind_pull_request(
    store: &SqlStore,
    repo_path: String,
    pull_request: PullRequestRef,
    known: Option<PullRequestRunsStamp>,
) -> Result<Option<PullRequestRuns>> {
    let (repository_id, pull_requests) = run_blocking(PULL_REQUEST_LOOKUP_OPERATION, move || {
        let repository_id = git_engine::repository_identity(&repo_path)?
            .to_str()
            .map(str::to_owned)
            .ok_or(Error::invalid_agent_run(InvalidRequestSite::PathNotUtf8))?;
        Ok((repository_id, pull_request_ids(&repo_path, pull_request)?))
    })
    .await?;
    let run_clock = store.agent_run_event_clock().await?;
    let stamp = PullRequestRunsStamp { repository_id, pull_requests, run_clock };
    if known.as_ref() == Some(&stamp) {
        return Ok(None);
    }
    let mut runs = Vec::new();
    let mut unreadable = 0;
    if !stamp.pull_requests.is_empty() {
        for record in store.agent_run_records([stamp.repository_id.clone()].into()).await? {
            match record.and_then(|record| Ok((authored_pull_request(&record)?, record.run))) {
                Ok((Some(id), run)) if stamp.pull_requests.contains(&id) => runs.push(run),
                Ok(_) => {}
                Err(_) => unreadable += 1,
            }
        }
    }
    runs.sort_by_key(|run| std::cmp::Reverse(run.created_at_ms));
    Ok(Some(PullRequestRuns { runs, unreadable, stamp }))
}

pub async fn publish_author_run(
    repo_path: &str,
    record: &AgentRunRecord,
    store: &SqlStore,
    environment: GitEnvironmentPolicy,
) -> Result<AuthorPublishOutcome> {
    if git_engine::repository_identity(repo_path)?.as_path()
        != std::path::Path::new(&record.run.repository_id)
    {
        return Err(Error::RepositoryNotInSession { path: None });
    }
    let artifact = if record.run.kind == RunKind::Author
        && record.run.state == RunState::Completed
        && record.run.disposition == WorktreeDisposition::Removed
    {
        AuthorArtifact::Unavailable { reason: AuthorArtifactUnavailableReason::WorktreeMissing }
    } else {
        author_artifact(repo_path, record, &GitAuthor)?
    };
    let delivery = author_delivery(record, &artifact)?;
    let outcome = publish_author_artifact(repo_path, artifact, store, environment).await?;
    if let (
        Some(delivery),
        AuthorPublishOutcome::Published { .. } | AuthorPublishOutcome::ProjectionPending { .. },
    ) = (delivery, &outcome)
    {
        record_delivery(store, delivery).await;
    }
    Ok(outcome)
}

pub(crate) fn author_delivery(
    record: &AgentRunRecord,
    artifact: &AuthorArtifact,
) -> Result<Option<StoredAgentRunDelivery>> {
    let (AuthorArtifact::New { id, head_oid, .. } | AuthorArtifact::Revision { id, head_oid, .. }) =
        artifact
    else {
        return Ok(None);
    };
    Ok(parse_author_task(&record.task_ref)?.map(|task| {
        let (AuthorTask::New { base_oid, .. } | AuthorTask::Revision { base_oid, .. }) = task;
        StoredAgentRunDelivery {
            run_id: record.run.run_id.to_hex(),
            repository_id: record.run.repository_id.clone(),
            local_pull_request_id: id.clone(),
            delivered_at_ms: record.run.updated_at_ms,
            commits: Some(StoredDeliveredCommits { base_oid, head_oid: head_oid.clone() }),
            local_merge: None,
            pull_request: None,
        }
    }))
}

pub async fn publish_author_artifact(
    repo_path: &str,
    artifact: AuthorArtifact,
    store: &SqlStore,
    environment: GitEnvironmentPolicy,
) -> Result<AuthorPublishOutcome> {
    publish_author_artifact_with_git(repo_path, artifact, store, environment, &GitAuthor).await
}

pub async fn publish_author_artifact_with_git(
    repo_path: &str,
    artifact: AuthorArtifact,
    store: &SqlStore,
    environment: GitEnvironmentPolicy,
    git: &impl AuthorPublishGit,
) -> Result<AuthorPublishOutcome> {
    let id = match &artifact {
        AuthorArtifact::New { id, .. } | AuthorArtifact::Revision { id, .. } => {
            LocalPullRequestId::parse(id)?
        }
        AuthorArtifact::Unavailable { reason } => {
            return Ok(AuthorPublishOutcome::Unavailable { reason: reason.clone() });
        }
    };
    let existing = match git.open(repo_path, &id)? {
        OpenLocalPullRequestOutcome::Found(value) => Some(value),
        OpenLocalPullRequestOutcome::Missing => None,
        OpenLocalPullRequestOutcome::Refused(_) => {
            return Ok(AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Corrupt });
        }
    };
    let mut published_now = false;
    let result = match artifact {
        AuthorArtifact::New { title, base_oid, head_oid, .. } => match existing {
            Some(value)
                if value.state == LocalPullRequestState::Open
                    && value.title == title
                    && value.base_oid == base_oid
                    && value.head_oid == head_oid =>
            {
                value
            }
            Some(_) => {
                return Ok(AuthorPublishOutcome::Refused {
                    reason: AuthorPublishRefusal::AlreadyExists,
                });
            }
            None => match git.create(
                repo_path,
                &git_engine::CreateLocalPullRequestRequest {
                    id: id.clone(),
                    title: title.clone(),
                    base: base_oid.clone(),
                    head: head_oid.clone(),
                },
                environment,
            )? {
                CreateLocalPullRequestOutcome::Created(value) => {
                    published_now = true;
                    value
                }
                CreateLocalPullRequestOutcome::Refused(
                    git_engine::LocalPullRequestCreateRefusal::AlreadyExists { .. },
                ) => match git.open(repo_path, &id)? {
                    OpenLocalPullRequestOutcome::Found(value)
                        if value.state == LocalPullRequestState::Open
                            && value.title == title
                            && value.base_oid == base_oid
                            && value.head_oid == head_oid =>
                    {
                        value
                    }
                    _ => {
                        return Ok(AuthorPublishOutcome::Refused {
                            reason: AuthorPublishRefusal::AlreadyExists,
                        });
                    }
                },
                CreateLocalPullRequestOutcome::Refused(
                    git_engine::LocalPullRequestCreateRefusal::Busy,
                ) => {
                    return Ok(AuthorPublishOutcome::Refused {
                        reason: AuthorPublishRefusal::Busy,
                    });
                }
            },
        },
        AuthorArtifact::Revision { head_oid, expected_revision_oid, .. } => match existing {
            None => {
                return Ok(AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Missing });
            }
            Some(value) if value.state != LocalPullRequestState::Open => {
                return Ok(AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Corrupt });
            }
            Some(value)
                if value.head_oid == head_oid
                    && (value.revision_oid == expected_revision_oid
                        || git.matches_advance(
                            repo_path,
                            &id,
                            &expected_revision_oid,
                            &value.revision_oid,
                        )?) =>
            {
                value
            }
            Some(value) if value.revision_oid != expected_revision_oid => {
                return Ok(AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Changed });
            }
            Some(_) => match git.advance(
                repo_path,
                &git_engine::AdvanceLocalPullRequestHeadRequest {
                    id: id.clone(),
                    expected_revision_oid,
                    head: head_oid,
                },
                environment,
            )? {
                AdvanceLocalPullRequestHeadOutcome::Advanced(value) => {
                    published_now = true;
                    value
                }
                AdvanceLocalPullRequestHeadOutcome::Refused(reason) => {
                    let reason = match reason {
                        git_engine::LocalPullRequestAdvanceRefusal::Changed { .. } => {
                            AuthorPublishRefusal::Changed
                        }
                        git_engine::LocalPullRequestAdvanceRefusal::Missing => {
                            AuthorPublishRefusal::Missing
                        }
                        git_engine::LocalPullRequestAdvanceRefusal::Busy => {
                            AuthorPublishRefusal::Busy
                        }
                        git_engine::LocalPullRequestAdvanceRefusal::Corrupt(_) => {
                            AuthorPublishRefusal::Corrupt
                        }
                        git_engine::LocalPullRequestAdvanceRefusal::RevisionExhausted => {
                            AuthorPublishRefusal::RevisionExhausted
                        }
                    };
                    return Ok(AuthorPublishOutcome::Refused { reason });
                }
            },
        },
        AuthorArtifact::Unavailable { .. } => {
            return Err(unavailable());
        }
    };
    let current = match git.open(repo_path, &id)? {
        OpenLocalPullRequestOutcome::Found(value) => value,
        OpenLocalPullRequestOutcome::Missing => {
            if published_now {
                return reconcile_published_ref(repo_path, &id, &result, store, git).await;
            }
            return Ok(AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Missing });
        }
        OpenLocalPullRequestOutcome::Refused(_) => {
            if published_now {
                return reconcile_published_ref(repo_path, &id, &result, store, git).await;
            }
            return Ok(AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Corrupt });
        }
    };
    let changed = current.revision_oid != result.revision_oid;
    if changed {
        if published_now {
            return reconcile_published_ref(repo_path, &id, &result, store, git).await;
        }
        return Ok(AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Changed });
    }
    let record = local_review_quality::record(LocalRepositoryIdentity::new(repo_path), &current);
    match project_author_record(store, record.clone()).await {
        Ok(true) => {}
        Ok(false) => {
            if published_now {
                return reconcile_published_ref(repo_path, &id, &result, store, git).await;
            }
            return Ok(AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Changed });
        }
        Err(error) => {
            match git.open(repo_path, &id)? {
                OpenLocalPullRequestOutcome::Found(observed)
                    if observed.revision_oid == result.revision_oid => {}
                OpenLocalPullRequestOutcome::Found(_) => {
                    if published_now {
                        return reconcile_published_ref(repo_path, &id, &result, store, git).await;
                    }
                    return Ok(AuthorPublishOutcome::Refused {
                        reason: AuthorPublishRefusal::Changed,
                    });
                }
                OpenLocalPullRequestOutcome::Missing => {
                    if published_now {
                        return Ok(publication_pending(repo_path, &result, error));
                    }
                    return Ok(AuthorPublishOutcome::Refused {
                        reason: AuthorPublishRefusal::Missing,
                    });
                }
                OpenLocalPullRequestOutcome::Refused(_) => {
                    if published_now {
                        return Ok(publication_pending(repo_path, &result, error));
                    }
                    return Ok(AuthorPublishOutcome::Refused {
                        reason: AuthorPublishRefusal::Corrupt,
                    });
                }
            }
            return Ok(AuthorPublishOutcome::ProjectionPending {
                record,
                failure: local_review_quality::projection_failure(error),
            });
        }
    }
    let observed = match git.open(repo_path, &id)? {
        OpenLocalPullRequestOutcome::Found(value) => value,
        OpenLocalPullRequestOutcome::Missing => {
            if published_now {
                return reconcile_published_ref(repo_path, &id, &result, store, git).await;
            }
            return Ok(AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Missing });
        }
        OpenLocalPullRequestOutcome::Refused(_) => {
            if published_now {
                return reconcile_published_ref(repo_path, &id, &result, store, git).await;
            }
            return Ok(AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Corrupt });
        }
    };
    if observed.revision_oid != result.revision_oid {
        if published_now {
            return reconcile_published_ref(repo_path, &id, &result, store, git).await;
        }
        return Ok(AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Changed });
    }
    Ok(AuthorPublishOutcome::Published { record })
}

fn publication_pending(
    repo_path: &str,
    result: &LocalPullRequest,
    error: Error,
) -> AuthorPublishOutcome {
    AuthorPublishOutcome::ProjectionPending {
        record: local_review_quality::record(LocalRepositoryIdentity::new(repo_path), result),
        failure: local_review_quality::projection_failure(error),
    }
}

fn published_ref_changed() -> Error {
    Error::Store {
        operation: PROJECTION_OPERATION,
        table: PROJECTION_TABLE.to_owned(),
        detail: PUBLISHED_REF_CHANGED.to_owned(),
    }
}

async fn reconcile_published_ref(
    repo_path: &str,
    id: &LocalPullRequestId,
    result: &LocalPullRequest,
    store: &SqlStore,
    git: &impl AuthorPublishGit,
) -> Result<AuthorPublishOutcome> {
    for _ in 0..PROJECTION_ATTEMPTS {
        let OpenLocalPullRequestOutcome::Found(current) = git.open(repo_path, id)? else {
            return Ok(publication_pending(repo_path, result, published_ref_changed()));
        };
        let record =
            local_review_quality::record(LocalRepositoryIdentity::new(repo_path), &current);
        match project_author_record(store, record).await {
            Ok(true) => {}
            Ok(false) => {
                return Ok(publication_pending(repo_path, result, published_ref_changed()));
            }
            Err(error) => return Ok(publication_pending(repo_path, result, error)),
        }
        match git.open(repo_path, id)? {
            OpenLocalPullRequestOutcome::Found(observed)
                if observed.revision_oid == current.revision_oid =>
            {
                return Ok(publication_pending(repo_path, result, published_ref_changed()));
            }
            OpenLocalPullRequestOutcome::Found(_) => {}
            OpenLocalPullRequestOutcome::Missing | OpenLocalPullRequestOutcome::Refused(_) => {
                return Ok(publication_pending(repo_path, result, published_ref_changed()));
            }
        }
    }
    Ok(publication_pending(repo_path, result, published_ref_changed()))
}

async fn project_author_record(store: &SqlStore, record: LocalPullRequestRecord) -> Result<bool> {
    for _ in 0..PROJECTION_ATTEMPTS {
        let existing = store
            .get_local_pull_request_projection(
                record.repository_identity.clone(),
                record.id.clone(),
            )
            .await?;
        if let Some(current) = &existing
            && (current.record.revision > record.revision
                || (current.record.revision == record.revision
                    && current.record.revision_oid != record.revision_oid))
        {
            return Ok(false);
        }
        if local_review_quality::publish_if_unchanged(store, record.clone(), existing).await? {
            return Ok(true);
        }
    }
    Err(Error::Store {
        operation: PROJECTION_OPERATION,
        table: PROJECTION_TABLE.to_owned(),
        detail: PROJECTION_CONTENTION.to_owned(),
    })
}

fn validate_oid(value: &str) -> Result<()> {
    if !git_engine::is_full_oid_hex(value) {
        return Err(invalid_task_ref());
    }
    Ok(())
}

fn invalid_task_ref() -> Error {
    Error::AgentRun {
        reason: AgentRunError::InvalidRequestField { field: AgentRunRequestField::TaskRef },
    }
}

fn unavailable() -> Error {
    Error::invalid_agent_run(InvalidRequestSite::AuthorUnavailable)
}
