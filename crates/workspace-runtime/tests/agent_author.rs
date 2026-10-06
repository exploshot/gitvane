use git_engine::{
    AdvanceLocalPullRequestHeadOutcome, AdvanceLocalPullRequestHeadRequest, AgentWorktreeIdentity,
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, LocalPullRequest,
    LocalPullRequestId, LocalPullRequestState,
};
use shared_errors::{Error, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition, WorktreeId,
};
use std::cell::{Cell, RefCell};
use store::AgentRunRecord;
use workspace_runtime::agent_author::{
    AuthorArtifact, AuthorArtifactUnavailableReason, AuthorGit, author_artifact,
    prepare_author_worktree, publish_author,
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
    creates: Cell<usize>,
    advances: Cell<usize>,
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
            creates: Cell::new(0),
            advances: Cell::new(0),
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

    fn create(
        &self,
        _repo_path: &str,
        request: &CreateLocalPullRequestRequest,
    ) -> Result<CreateLocalPullRequestOutcome> {
        self.creates.set(self.creates.get() + 1);
        let mut value = self.pull_request.clone();
        value.id = request.id.clone();
        value.title = request.title.clone();
        value.base_oid = request.base.clone();
        value.head_oid = request.head.clone();
        Ok(CreateLocalPullRequestOutcome::Created(value))
    }

    fn advance_author_pull_request(
        &self,
        _repo_path: &str,
        request: &AdvanceLocalPullRequestHeadRequest,
    ) -> Result<AdvanceLocalPullRequestHeadOutcome> {
        self.advances.set(self.advances.get() + 1);
        let mut value = self.pull_request.clone();
        value.head_oid = request.head.clone();
        Ok(AdvanceLocalPullRequestHeadOutcome::Advanced(value))
    }
}

fn record(task_ref: String, state: RunState) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([1; 16]),
            run_group_id: RunGroupId::new("group".to_owned()).expect("valid group"),
            repository_id: REPOSITORY.to_owned(),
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
fn new_author_run_positions_from_chosen_base_and_exposes_committed_head() {
    let git = FakeGit::new();
    let task_ref = format!("author:{BASE}:Review");
    prepare_author_worktree(REPOSITORY, &identity(), &task_ref, &git).expect("position succeeds");
    assert_eq!(git.positioned.borrow().as_deref(), Some(BASE));
    let artifact =
        author_artifact(REPOSITORY, &record(task_ref.clone(), RunState::Completed), &git)
            .expect("completed run yields artifact");
    assert!(matches!(artifact, AuthorArtifact::New { base_oid, head_oid, .. }
        if base_oid == BASE && head_oid == NEXT_REVISION));
    let published = publish_author(REPOSITORY, &record(task_ref, RunState::Completed), &git)
        .expect("new pull request publishes");
    assert_eq!(published.head_oid, NEXT_REVISION);
    assert_eq!(git.creates.get(), 1);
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
    publish_author(REPOSITORY, &record(task_ref.clone(), RunState::Completed), &git)
        .expect("revision publishes");
    assert_eq!(git.advances.get(), 1);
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
