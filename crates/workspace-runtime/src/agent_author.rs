use git_engine::{
    AdvanceLocalPullRequestHeadOutcome, AdvanceLocalPullRequestHeadRequest, AgentWorktreeIdentity,
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, GitEnvironmentPolicy,
    LocalPullRequest, LocalPullRequestId, MAX_LOCAL_PULL_REQUEST_TITLE_BYTES,
    OpenLocalPullRequestOutcome,
};
use serde::{Deserialize, Serialize};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_runtime::{RunKind, RunState};
use specta::Type;
use store::AgentRunRecord;

pub const NEW_AUTHOR_PREFIX: &str = "author:";
pub const REVISION_AUTHOR_PREFIX: &str = "local-pr:";
const LOCAL_PR_ID_PREFIX: &str = "local-";
const COMMIT_OID_BYTES: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthorTask {
    New { base_oid: String, title: String },
    Revision { id: LocalPullRequestId, expected_revision_oid: String, base_oid: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", content = "data")]
pub enum AuthorArtifact {
    New { id: String, title: String, base_oid: String, head_oid: String },
    Revision { id: String, expected_revision_oid: String, head_oid: String },
    Unavailable { reason: AuthorArtifactUnavailableReason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum AuthorArtifactUnavailableReason {
    WorktreeMissing,
    WorktreeChanged,
    RepositoryUnavailable,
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
    fn create(
        &self,
        repo_path: &str,
        request: &CreateLocalPullRequestRequest,
    ) -> Result<CreateLocalPullRequestOutcome>;
    fn advance_author_pull_request(
        &self,
        repo_path: &str,
        request: &AdvanceLocalPullRequestHeadRequest,
    ) -> Result<AdvanceLocalPullRequestHeadOutcome>;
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

    fn create(
        &self,
        repo_path: &str,
        request: &CreateLocalPullRequestRequest,
    ) -> Result<CreateLocalPullRequestOutcome> {
        git_engine::create_local_pull_request(
            repo_path,
            request,
            GitEnvironmentPolicy::ScrubInherited,
        )
    }

    fn advance_author_pull_request(
        &self,
        repo_path: &str,
        request: &AdvanceLocalPullRequestHeadRequest,
    ) -> Result<AdvanceLocalPullRequestHeadOutcome> {
        git_engine::advance_local_pull_request_head(
            repo_path,
            request,
            GitEnvironmentPolicy::ScrubInherited,
        )
    }
}

pub fn parse_author_task(value: &str) -> Result<Option<AuthorTask>> {
    if let Some(new_task) = value.strip_prefix(NEW_AUTHOR_PREFIX) {
        let (base_oid, title) = new_task.split_once(':').ok_or_else(unavailable)?;
        validate_oid(base_oid)?;
        if title.trim().is_empty()
            || title.len() > MAX_LOCAL_PULL_REQUEST_TITLE_BYTES
            || title.chars().any(char::is_control)
        {
            return Err(unavailable());
        }
        return Ok(Some(AuthorTask::New {
            base_oid: base_oid.to_owned(),
            title: title.to_owned(),
        }));
    }
    if let Some(revision) = value.strip_prefix(REVISION_AUTHOR_PREFIX) {
        let (id, revision) = revision.split_once(':').ok_or_else(unavailable)?;
        let (expected_revision_oid, base_oid) = revision.split_once(':').ok_or_else(unavailable)?;
        validate_oid(expected_revision_oid)?;
        validate_oid(base_oid)?;
        return Ok(Some(AuthorTask::Revision {
            id: LocalPullRequestId::parse(id)?,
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
    if record.run.kind != RunKind::Author || record.run.state != RunState::Completed {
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
        AuthorTask::New { base_oid, title } => {
            let head_oid = match git.head(repo_path, &identity, &base_oid) {
                Ok(head_oid) => head_oid,
                Err(_) => {
                    return Ok(AuthorArtifact::Unavailable {
                        reason: AuthorArtifactUnavailableReason::WorktreeChanged,
                    });
                }
            };
            Ok(AuthorArtifact::New {
                id: format!("{LOCAL_PR_ID_PREFIX}{}", record.run.run_id),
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
            let head_oid = match git.head(repo_path, &identity, &base_oid) {
                Ok(head_oid) => head_oid,
                Err(_) => {
                    return Ok(AuthorArtifact::Unavailable {
                        reason: AuthorArtifactUnavailableReason::WorktreeChanged,
                    });
                }
            };
            Ok(AuthorArtifact::Revision {
                id: id.as_str().to_owned(),
                expected_revision_oid,
                head_oid,
            })
        }
    }
}

pub fn publish_author(
    repo_path: &str,
    record: &AgentRunRecord,
    git: &impl AuthorGit,
) -> Result<LocalPullRequest> {
    match author_artifact(repo_path, record, git)? {
        AuthorArtifact::Unavailable { .. } => Err(unavailable()),
        AuthorArtifact::New { id, title, base_oid, head_oid } => {
            let request = CreateLocalPullRequestRequest {
                id: LocalPullRequestId::parse(&id)?,
                title,
                base: base_oid,
                head: head_oid,
            };
            match git.create(repo_path, &request)? {
                CreateLocalPullRequestOutcome::Created(value) => Ok(value),
                CreateLocalPullRequestOutcome::Refused(_) => Err(unavailable()),
            }
        }
        AuthorArtifact::Revision { id, expected_revision_oid, head_oid } => {
            let request = AdvanceLocalPullRequestHeadRequest {
                id: LocalPullRequestId::parse(&id)?,
                expected_revision_oid,
                head: head_oid,
            };
            match git.advance_author_pull_request(repo_path, &request)? {
                AdvanceLocalPullRequestHeadOutcome::Advanced(value) => Ok(value),
                AdvanceLocalPullRequestHeadOutcome::Refused(_) => Err(unavailable()),
            }
        }
    }
}

fn validate_oid(value: &str) -> Result<()> {
    if value.len() != COMMIT_OID_BYTES || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(unavailable());
    }
    Ok(())
}

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::InvalidRequest }
}
