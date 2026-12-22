use git_engine::{
    AdvanceLocalPullRequestHeadOutcome, AgentWorktreeIdentity, CreateLocalPullRequestOutcome,
    GitEnvironmentPolicy, LocalPullRequest, LocalPullRequestId, LocalPullRequestState,
};
use git_fixtures::commit_blobs;
use git2::{Oid, Repository};
use shared_errors::{Error, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition, WorktreeId,
};
use std::cell::{Cell, RefCell};
use store::AgentRunRecord;
use workspace_runtime::agent_author::{
    AuthorArtifact, AuthorArtifactUnavailableReason, AuthorGit, AuthorPublishOutcome,
    AuthorPublishRefusal, MULTIPLAN_AUTHOR_PREFIX, REVISION_AUTHOR_PREFIX, author_artifact,
    authored_pull_request, prepare_author_worktree, publish_author_artifact, publish_author_run,
};

const REPOSITORY: &str = "/repository";
const WORKTREE: &str = "/repository/agent";
const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const REVISION: &str = "cccccccccccccccccccccccccccccccccccccccc";
const NEXT_REVISION: &str = "dddddddddddddddddddddddddddddddddddddddd";
const ID: &str = "local-review";

struct FakeGit {
    pull_request: LocalPullRequest,
    positioned: RefCell<Option<String>>,
    head_reads: Cell<usize>,
    head_unavailable: Cell<bool>,
    head_base: RefCell<Option<String>>,
}

impl FakeGit {
    fn new() -> Self {
        Self {
            pull_request: LocalPullRequest {
                id: LocalPullRequestId::parse(ID).expect("valid id"),
                title: "Review".to_owned(),
                state: LocalPullRequestState::Open,
                base_oid: BASE.to_owned(),
                head_oid: HEAD.to_owned(),
                revision: 1,
                revision_oid: REVISION.to_owned(),
                merge_oid: None,
            },
            positioned: RefCell::new(None),
            head_reads: Cell::new(0),
            head_unavailable: Cell::new(false),
            head_base: RefCell::new(None),
        }
    }
}

impl AuthorGit for FakeGit {
    fn open_author_pull_request(
        &self,
        _repo_path: &str,
        _id: &LocalPullRequestId,
    ) -> Result<LocalPullRequest> {
        Ok(self.pull_request.clone())
    }

    fn head(
        &self,
        _repo_path: &str,
        _identity: &AgentWorktreeIdentity,
        base: &str,
    ) -> Result<String> {
        self.head_reads.set(self.head_reads.get() + 1);
        if self.head_unavailable.get() {
            return Err(Error::AgentRun {
                reason: shared_errors::AgentRunError::WorktreeChanged {
                    run_id: "missing".to_owned(),
                },
            });
        }
        *self.head_base.borrow_mut() = Some(base.to_owned());
        Ok(NEXT_REVISION.to_owned())
    }

    fn position_author_worktree(
        &self,
        _repo_path: &str,
        _identity: &AgentWorktreeIdentity,
        base: &str,
    ) -> Result<()> {
        *self.positioned.borrow_mut() = Some(base.to_owned());
        Ok(())
    }
}

fn record(task_ref: String, state: RunState) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([1; 16]),
            run_group_id: RunGroupId::new("group".to_owned()).expect("valid group"),
            repository_id: REPOSITORY.to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: Some(WorktreeId::from_bytes([2; 16])),
            worktree_path: Some(WORKTREE.to_owned()),
            kind: RunKind::Author,
            state,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: Some(IsolationClass::MicroVm),
            attempt: RunAttempt::new(1),
            revision: 1,
            disposition: WorktreeDisposition::CleanRemovable,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: 1,
            updated_at_ms: 2,
        },
        source_worktree_path: None,
        task_ref,
        input: None,
        worktree_admin_identity: Some("agent-admin".to_owned()),
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        resume_session_id: None,
        ended_at_ms: Some(2),
    }
}

fn identity() -> AgentWorktreeIdentity {
    AgentWorktreeIdentity {
        repository_id: REPOSITORY.to_owned(),
        worktree_id: WorktreeId::from_bytes([2; 16]),
        canonical_path: WORKTREE.into(),
        admin_identity: "agent-admin".to_owned(),
    }
}

#[test]
fn an_author_run_names_the_pull_request_it_wrote() {
    let new = record(format!("author:{BASE}:Title"), RunState::Completed);
    let revision =
        record(format!("{REVISION_AUTHOR_PREFIX}{ID}:{REVISION}:{BASE}"), RunState::Running);

    assert_eq!(
        authored_pull_request(&new).expect("new task"),
        Some(format!("local-{}", new.run.run_id))
    );
    assert_eq!(authored_pull_request(&revision).expect("revision task"), Some(ID.to_owned()));
}

#[test]
fn multiplan_author_artifact_keeps_the_bound_identity_before_publication() {
    let git = FakeGit::new();
    let task_ref = format!("{MULTIPLAN_AUTHOR_PREFIX}{ID}:{BASE}:Review");
    prepare_author_worktree(REPOSITORY, &identity(), &task_ref, &git).expect("position");
    assert_eq!(git.positioned.borrow().as_deref(), Some(BASE));
    let artifact = author_artifact(REPOSITORY, &record(task_ref, RunState::Completed), &git)
        .expect("bound artifact");
    assert!(matches!(artifact, AuthorArtifact::New { id, base_oid, head_oid, .. }
        if id == ID && base_oid == BASE && head_oid == NEXT_REVISION));
    assert!(
        author_artifact(
            REPOSITORY,
            &record(
                format!("{MULTIPLAN_AUTHOR_PREFIX}../outside:{BASE}:Review"),
                RunState::Completed
            ),
            &git
        )
        .is_err()
    );
    assert_eq!(git.head_reads.get(), 1);
}

#[test]
fn revision_run_starts_at_review_head_and_rejects_stale_feedback() {
    let mut git = FakeGit::new();
    let task_ref = format!("local-pr:{ID}:{REVISION}:{HEAD}");
    prepare_author_worktree(REPOSITORY, &identity(), &task_ref, &git).expect("position succeeds");
    assert_eq!(git.positioned.borrow().as_deref(), Some(HEAD));
    let artifact =
        author_artifact(REPOSITORY, &record(task_ref.clone(), RunState::Completed), &git)
            .expect("revision yields artifact");
    assert!(matches!(artifact, AuthorArtifact::Revision { id, expected_revision_oid, head_oid }
        if id == ID && expected_revision_oid == REVISION && head_oid == NEXT_REVISION));
    git.pull_request.revision_oid = NEXT_REVISION.to_owned();
    git.pull_request.head_oid = NEXT_REVISION.to_owned();
    assert!(author_artifact(REPOSITORY, &record(task_ref, RunState::Completed), &git).is_ok());
    assert_eq!(git.head_base.borrow().as_deref(), Some(HEAD));
    let stale = format!("local-pr:{ID}:{BASE}:{HEAD}");
    assert!(matches!(
        prepare_author_worktree(REPOSITORY, &identity(), &stale, &git),
        Err(Error::AgentRun { .. })
    ));
    assert!(author_artifact(REPOSITORY, &record(stale, RunState::Completed), &git).is_ok());
}

#[test]
fn unfinished_or_malformed_author_run_never_exposes_an_artifact() {
    let git = FakeGit::new();
    assert!(
        author_artifact(
            REPOSITORY,
            &record(format!("author:{BASE}:Review"), RunState::Running),
            &git
        )
        .is_err()
    );
    assert!(
        author_artifact(
            REPOSITORY,
            &record("author:../../outside".to_owned(), RunState::Completed),
            &git
        )
        .is_err()
    );
    assert_eq!(git.head_reads.get(), 0);
    let mut run = record(format!("author:{BASE}:Review"), RunState::Completed);
    run.run.worktree_path = None;
    let artifact = author_artifact(REPOSITORY, &run, &git).expect("typed outcome");
    assert_eq!(
        artifact,
        AuthorArtifact::Unavailable { reason: AuthorArtifactUnavailableReason::WorktreeMissing }
    );
    assert_eq!(git.head_reads.get(), 0);
    git.head_unavailable.set(true);
    let run = record(format!("author:{BASE}:Review"), RunState::Completed);
    let artifact = author_artifact(REPOSITORY, &run, &git).expect("typed outcome");
    assert_eq!(
        artifact,
        AuthorArtifact::Unavailable { reason: AuthorArtifactUnavailableReason::WorktreeChanged }
    );
    assert_eq!(git.head_reads.get(), 1);
}

fn commit(repository: &Repository, parent: Option<Oid>, content: &str) -> Oid {
    commit_blobs(repository, Some("refs/heads/main"), parent, &[("author.txt", content)], content)
}

#[tokio::test]
async fn publishing_author_result_creates_once_advances_with_revision_and_projects() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("repository");
    let repository = Repository::init(&path).expect("repository");
    let base = commit(&repository, None, "base");
    let head = commit(&repository, Some(base), "head");
    let revised = commit(&repository, Some(head), "revised");
    let repository_path = path.to_str().expect("repository path");
    let sql = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    assert!(matches!(
        publish_author_run(
            repository_path,
            &record(format!("author:{base}:Review"), RunState::Completed),
            &sql,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    let new = AuthorArtifact::New {
        id: ID.to_owned(),
        title: "Review".to_owned(),
        base_oid: base.to_string(),
        head_oid: head.to_string(),
    };
    let created = publish_author_artifact(
        repository_path,
        new.clone(),
        &sql,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .expect("publish new");
    let AuthorPublishOutcome::Published { record } = created else {
        panic!("expected published result");
    };
    let revision = record.revision_oid.as_str().to_owned();
    let repeated = publish_author_artifact(
        repository_path,
        new.clone(),
        &sql,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .expect("repeat publish");
    assert!(matches!(repeated, AuthorPublishOutcome::Published { record: repeated }
        if repeated.revision_oid.as_str() == revision));
    let conflicting = AuthorArtifact::New {
        id: ID.to_owned(),
        title: "Review".to_owned(),
        base_oid: base.to_string(),
        head_oid: revised.to_string(),
    };
    assert_eq!(
        publish_author_artifact(
            repository_path,
            conflicting,
            &sql,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .expect("conflict outcome"),
        AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::AlreadyExists },
    );
    let revision_artifact = AuthorArtifact::Revision {
        id: ID.to_owned(),
        expected_revision_oid: revision.clone(),
        head_oid: revised.to_string(),
    };
    let advanced = publish_author_artifact(
        repository_path,
        revision_artifact.clone(),
        &sql,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .expect("advance");
    let AuthorPublishOutcome::Published { record: advanced } = advanced else {
        panic!("expected advanced result");
    };
    assert_eq!(advanced.head_oid.as_str(), revised.to_string());
    assert_ne!(advanced.revision_oid.as_str(), revision);
    assert!(
        sql.delete_local_pull_request_projection(
            shared_types::LocalRepositoryIdentity::new(repository_path),
            shared_types::LocalPullRequestId::new(ID),
        )
        .await
        .expect("remove projection")
    );
    assert!(matches!(
        publish_author_artifact(
            repository_path,
            revision_artifact,
            &sql,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .expect("repeat revision"),
        AuthorPublishOutcome::Published { record: repeated }
            if repeated.revision_oid == advanced.revision_oid
    ));
    let projection = sql
        .get_local_pull_request_projection(
            shared_types::LocalRepositoryIdentity::new(repository_path),
            shared_types::LocalPullRequestId::new(ID),
        )
        .await
        .expect("projection")
        .expect("current projection");
    assert_eq!(projection.record.revision_oid, advanced.revision_oid);
    assert_eq!(
        publish_author_artifact(
            repository_path,
            AuthorArtifact::Revision {
                id: ID.to_owned(),
                expected_revision_oid: revision,
                head_oid: base.to_string(),
            },
            &sql,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .expect("stale revision"),
        AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Changed },
    );
}

#[tokio::test]
async fn pruned_author_runs_do_not_adopt_an_unrecorded_pull_request_head() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("repository");
    let repository = Repository::init(&path).expect("repository");
    let base = commit(&repository, None, "base");
    let head = commit(&repository, Some(base), "head");
    let revised = commit(&repository, Some(head), "revised");
    let repository_path = path.to_str().expect("repository path");
    let sql = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    let mut run = record(format!("author:{base}:Review"), RunState::Completed);
    run.run.repository_id = git_engine::repository_identity(repository_path)
        .expect("repository identity")
        .as_path()
        .to_str()
        .expect("identity path")
        .to_owned();
    run.run.disposition = WorktreeDisposition::Removed;
    run.run.worktree_path = None;
    let id = format!("local-{}", run.run.run_id);
    let created = git_engine::create_local_pull_request(
        repository_path,
        &git_engine::CreateLocalPullRequestRequest {
            id: LocalPullRequestId::parse(&id).expect("id"),
            title: "Review".to_owned(),
            base: base.to_string(),
            head: head.to_string(),
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create matching pull request");
    let CreateLocalPullRequestOutcome::Created(created) = created else {
        panic!("expected created pull request");
    };
    assert_eq!(
        publish_author_run(repository_path, &run, &sql, GitEnvironmentPolicy::ScrubInherited)
            .await
            .expect("removed new run"),
        AuthorPublishOutcome::Unavailable {
            reason: AuthorArtifactUnavailableReason::WorktreeMissing,
        },
    );
    let advanced = git_engine::advance_local_pull_request_head(
        repository_path,
        &git_engine::AdvanceLocalPullRequestHeadRequest {
            id: LocalPullRequestId::parse(&id).expect("id"),
            expected_revision_oid: created.revision_oid.clone(),
            head: revised.to_string(),
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("advance matching pull request");
    assert!(matches!(advanced, AdvanceLocalPullRequestHeadOutcome::Advanced(_)));
    run.task_ref = format!("local-pr:{id}:{}:{head}", created.revision_oid);
    assert_eq!(
        publish_author_run(repository_path, &run, &sql, GitEnvironmentPolicy::ScrubInherited)
            .await
            .expect("removed revision run"),
        AuthorPublishOutcome::Unavailable {
            reason: AuthorArtifactUnavailableReason::WorktreeMissing,
        },
    );
    assert!(
        sql.get_local_pull_request_projection(
            shared_types::LocalRepositoryIdentity::new(repository_path),
            shared_types::LocalPullRequestId::new(id),
        )
        .await
        .expect("unrecorded projection")
        .is_none()
    );
}
