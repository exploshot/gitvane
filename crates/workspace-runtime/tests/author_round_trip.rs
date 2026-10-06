#![cfg(unix)]

use agents::{
    AgentRunFuture, AgentRunner, LeaseService, MicroVmBackendHandle, RunContext, RunHandle,
    RunnerExitEvidence, RunnerLiveness, RunnerStopReport, RunnerStopVerdict, SystemLeaseClock,
};
use git_engine::{
    CreateLocalReviewThreadRequest, GitEnvironmentPolicy, ListLocalReviewThreadsOutcome,
    LocalPullRequestState, LocalReviewAuthor, LocalReviewThreadMutationOutcome,
    OpenLocalPullRequestOutcome, create_local_review_thread, list_local_review_threads,
    open_local_pull_request,
};
use git2::{Repository, Signature};
use shared_errors::{AgentRunError, Error, MicroVmSessionId, Result};
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunAttempt, RunKind,
    RunState, WorktreeDisposition,
};
use shared_types::local_agent_review::{
    LocalAgentReviewOutcome, LocalAgentSuggestionOutcome, StartLocalAgentReviewRequest,
};
use shared_types::microvm::{GuestExit, SessionEvent, TeardownReport};
use shared_types::{
    DiffSide, LocalPullRequestId as SharedLocalPullRequestId, LocalPullRequestRevisionOid,
};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use workspace_runtime::agent_author::{
    GitAuthor, NEW_AUTHOR_PREFIX, REVISION_AUTHOR_PREFIX, publish_author,
};
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::local_agent_review::{
    accept_local_agent_suggestion, start_local_agent_review,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const FILE: &str = "fixture.txt";
const BASE_CONTENT: &str = "keep\nold\nbase-tail\n";
const AUTHOR_CONTENT: &str = "keep\nnew\nhead-tail\n";
const REVISION_CONTENT: &str = "keep\nrevised\nhead-tail\n";
const REVISION_MARKER: &str = "revised";
const REVIEW_TASK_PREFIX: &str = "review:";
const REVIEW_OUTPUT: &str = r#"{"dependencyAudit":"No dependency changes.","apiAudit":"Review the revised line.","suggestions":[{"filePath":"fixture.txt","side":"new","line":2,"body":"Check the revised behavior.","replacement":"final"}]}"#;
const HOST_PROGRAM: &str = "/bin/true";
const GUEST_PROGRAM: &str = "fixture-guest";
const TITLE: &str = "Fixture change";
const FEEDBACK_THREAD: &str = "human-feedback";
const FEEDBACK_COMMENT: &str = "human-feedback-comment";
const FEEDBACK_BODY: &str = "Please revise this line.";
const INSTRUCTIONS: &str = "Implement the fixture change.";
const AGENT_WORKERS: usize = 1;
const EVENT_CAPACITY: usize = 2;
const EXIT_SEQUENCE: u64 = 1;
const REVIEW_EXIT_SEQUENCE: u64 = 2;
const SUCCESS_CODE: i32 = 0;
const FEEDBACK_LINE: u32 = 2;
const FEEDBACK_TIME: i64 = 1;
const STATE_POLL: Duration = Duration::from_millis(20);
const STATE_DEADLINE: Duration = Duration::from_secs(10);

struct CommittingRunner {
    review_inputs: Arc<Mutex<Vec<String>>>,
}

struct CompletedGuest {
    session_id: MicroVmSessionId,
    status: watch::Sender<RunnerLiveness>,
    events: Mutex<Option<mpsc::Receiver<SessionEvent>>>,
}

impl MicroVmBackendHandle for CompletedGuest {
    fn session_id(&self) -> MicroVmSessionId {
        self.session_id.clone()
    }

    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.status.subscribe()
    }

    fn take_events(&self) -> Result<mpsc::Receiver<SessionEvent>> {
        self.events
            .lock()
            .expect("events")
            .take()
            .ok_or_else(|| Error::AgentRun { reason: AgentRunError::InvalidRequest })
    }

    fn cancel(&self) {}

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        let session_id = self.session_id.clone();
        self.status.send_replace(RunnerLiveness::Fenced);
        Box::pin(async move {
            Ok(TeardownReport {
                session_id,
                guest_stopped: true,
                sidecars_reaped: true,
                mounts_released: true,
                overlay_removed: true,
                residue: Vec::new(),
            })
        })
    }
}

impl AgentRunner for CommittingRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let review_inputs = Arc::clone(&self.review_inputs);
        Box::pin(async move {
            assert_eq!(context.required_isolation, IsolationClass::MicroVm);
            if context.task.starts_with(NEW_AUTHOR_PREFIX) {
                commit_in_worktree(&context.worktree.canonical_path, AUTHOR_CONTENT);
            } else if context.task.starts_with(REVISION_AUTHOR_PREFIX) {
                commit_in_worktree(&context.worktree.canonical_path, REVISION_CONTENT);
            } else {
                review_inputs
                    .lock()
                    .expect("review inputs")
                    .push(context.input.instructions().as_str().to_owned());
            }
            let reviewer = context.task.starts_with(REVIEW_TASK_PREFIX);
            let session_id = MicroVmSessionId::try_from(context.run_id.to_hex())?;
            let (status, _) = watch::channel(RunnerLiveness::Alive);
            let (sender, receiver) = mpsc::channel(EVENT_CAPACITY);
            let guest = CompletedGuest {
                session_id,
                status: status.clone(),
                events: Mutex::new(Some(receiver)),
            };
            tokio::spawn(async move {
                if reviewer {
                    sender
                        .send(SessionEvent::Stdout {
                            sequence: EXIT_SEQUENCE,
                            bytes: REVIEW_OUTPUT
                                .as_bytes()
                                .to_vec()
                                .try_into()
                                .expect("review output"),
                        })
                        .await
                        .expect("review output event");
                }
                sender
                    .send(SessionEvent::Exited {
                        sequence: if reviewer { REVIEW_EXIT_SEQUENCE } else { EXIT_SEQUENCE },
                        outcome: GuestExit::Code { code: SUCCESS_CODE },
                    })
                    .await
                    .expect("guest exit event");
                status.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
                    GuestExit::Code { code: SUCCESS_CODE },
                )));
            });
            RunHandle::micro_vm(context.run_id, context.attempt, Box::new(guest))
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        handle.inspect_micro_vm()
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        handle.stop_micro_vm()
    }

    fn recover_lost(
        &self,
        _run_id: AgentRunId,
        _attempt: RunAttempt,
    ) -> AgentRunFuture<RunnerStopVerdict> {
        Box::pin(async { Ok(RunnerStopVerdict::Unknown) })
    }
}

fn commit_in_worktree(path: &Path, content: &str) {
    let repository = Repository::open(path).expect("agent worktree");
    std::fs::write(path.join(FILE), content).expect("write agent change");
    let mut index = repository.index().expect("agent index");
    index.add_path(Path::new(FILE)).expect("stage agent change");
    index.write().expect("write agent index");
    let tree =
        repository.find_tree(index.write_tree().expect("agent tree ID")).expect("agent tree");
    let parent = repository.head().expect("agent HEAD").peel_to_commit().expect("agent parent");
    let signature = Signature::now("Fixture", "fixture@example.test").expect("signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "agent change", &tree, &[&parent])
        .expect("agent commit");
}

async fn completed_author(
    services: &RunServices,
    store: &store::SqlStore,
    path: &Path,
    task_ref: String,
) -> store::AgentRunRecord {
    let request = AgentRunRequest::new(
        AgentRunId::generate().expect("run ID"),
        path.to_str().expect("repository path").to_owned(),
        RunKind::Author,
        task_ref,
        IsolationClass::MicroVm,
        AgentRunInput::new(
            BoundedText::new(INSTRUCTIONS.to_owned()).expect("instructions"),
            vec![],
        )
        .expect("run input"),
    )
    .expect("author request");
    let started = services.submit(request).await.expect("submit author");
    assert_eq!(started.actual_isolation, Some(IsolationClass::MicroVm));
    tokio::time::timeout(STATE_DEADLINE, async {
        loop {
            let record = store.get_agent_run(started.run_id).await.expect("author record");
            if record.run.state == RunState::Completed
                && record.run.disposition == WorktreeDisposition::CleanRemovable
            {
                break record;
            }
            tokio::time::sleep(STATE_POLL).await;
        }
    })
    .await
    .expect("author completion deadline")
}

#[tokio::test]
async fn author_feedback_revision_and_staged_agent_review_complete_round_trip() {
    let scratch = tempfile::tempdir().expect("scratch");
    let path = scratch.path().join("repository");
    let repository = Repository::init(&path).expect("repository");
    std::fs::write(path.join(FILE), BASE_CONTENT).expect("base file");
    let mut index = repository.index().expect("base index");
    index.add_path(Path::new(FILE)).expect("stage base");
    index.write().expect("write base index");
    let tree = repository.find_tree(index.write_tree().expect("base tree ID")).expect("base tree");
    let signature = Signature::now("Fixture", "fixture@example.test").expect("signature");
    let base = repository
        .commit(Some("HEAD"), &signature, &signature, "base", &tree, &[])
        .expect("base commit");
    let path = path.canonicalize().expect("canonical path");
    let repository_path = path.to_str().expect("repository path");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let leases = Arc::new(
        LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock::default())).expect("leases"),
    );
    let mut launch = RunLaunchConfig::default();
    launch
        .insert(
            LOCAL_TASK_PROFILE.to_owned(),
            PathBuf::from(HOST_PROGRAM),
            Vec::<OsString>::new(),
            Vec::new(),
        )
        .expect("host profile");
    launch
        .insert_guest(
            LOCAL_TASK_PROFILE.to_owned(),
            GUEST_PROGRAM.to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("guest profile");
    let review_inputs = Arc::new(Mutex::new(Vec::new()));
    let services = RunServices::new(
        scope,
        Arc::clone(&store),
        GitScheduler::default(),
        leases,
        DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("run services")
    .with_runner_for_test(Arc::new(CommittingRunner { review_inputs: Arc::clone(&review_inputs) }));
    services.reconcile().await.expect("startup reconciliation");

    let author = completed_author(&services, &store, &path, format!("author:{base}:{TITLE}")).await;
    let first_worktree = author.run.worktree_path.as_ref().expect("author worktree");
    assert_ne!(first_worktree, repository_path);
    assert!(Path::new(first_worktree).is_dir());
    let staged = publish_author(repository_path, &author, &GitAuthor).expect("publish local PR");
    assert_eq!(staged.state, LocalPullRequestState::Open);
    assert_eq!(staged.base_oid, base.to_string());
    assert_ne!(staged.head_oid, staged.base_oid);

    let feedback = create_local_review_thread(
        repository_path,
        &CreateLocalReviewThreadRequest {
            id: staged.id.clone(),
            expected_revision_oid: staged.revision_oid.clone(),
            thread_id: FEEDBACK_THREAD.to_owned(),
            comment_id: FEEDBACK_COMMENT.to_owned(),
            author: LocalReviewAuthor::Human,
            body: FEEDBACK_BODY.to_owned(),
            created_at: FEEDBACK_TIME,
            file_path: FILE.to_owned(),
            side: DiffSide::New,
            line: FEEDBACK_LINE,
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("inline feedback");
    let LocalReviewThreadMutationOutcome::Updated { pull_request: with_feedback, .. } = feedback
    else {
        panic!("inline feedback refused");
    };
    let revision = completed_author(
        &services,
        &store,
        &path,
        format!(
            "local-pr:{}:{}:{}",
            with_feedback.id.as_str(),
            with_feedback.revision_oid,
            with_feedback.head_oid
        ),
    )
    .await;
    assert_ne!(revision.run.worktree_path, author.run.worktree_path);
    let revised =
        publish_author(repository_path, &revision, &GitAuthor).expect("publish author revision");
    assert_eq!(revised.id, staged.id);
    assert_ne!(revised.head_oid, staged.head_oid);
    assert_ne!(revised.revision_oid, with_feedback.revision_oid);

    let reviewed = start_local_agent_review(
        &services,
        &store,
        StartLocalAgentReviewRequest {
            repository_path: repository_path.to_owned(),
            local_pull_request_id: SharedLocalPullRequestId::new(revised.id.as_str()),
            expected_revision_oid: LocalPullRequestRevisionOid::new(revised.revision_oid.clone()),
        },
    )
    .await
    .expect("staged agent review");
    let LocalAgentReviewOutcome::Available(report) = reviewed else {
        panic!("agent review unavailable");
    };
    let reviewer_run = tokio::time::timeout(STATE_DEADLINE, async {
        loop {
            let record = store.get_agent_run(report.run_id).await.expect("reviewer run");
            if record.run.state == RunState::Completed
                && record.run.disposition == WorktreeDisposition::Removed
            {
                break record;
            }
            tokio::time::sleep(STATE_POLL).await;
        }
    })
    .await
    .expect("reviewer completion deadline");
    assert_eq!(reviewer_run.run.kind, RunKind::Reviewer);
    assert_eq!(reviewer_run.run.required_isolation, IsolationClass::MicroVm);
    assert_eq!(reviewer_run.run.actual_isolation, Some(IsolationClass::MicroVm));
    assert_ne!(reviewer_run.run.worktree_path.as_deref(), Some(repository_path));
    let inputs = review_inputs.lock().expect("review inputs");
    assert_eq!(inputs.len(), 1);
    assert!(inputs[0].contains(REVISION_MARKER));
    drop(inputs);
    assert_eq!(report.suggestions.len(), 1);
    assert_eq!(report.suggestions[0].source_revision_oid.as_str(), revised.revision_oid);
    assert!(matches!(
        accept_local_agent_suggestion(
            repository_path,
            revised.id.as_str(),
            &revised.revision_oid,
            &report.suggestions[0],
        )
        .expect("accept suggestion"),
        LocalAgentSuggestionOutcome::Accepted
    ));
    let reopened = open_local_pull_request(repository_path, &staged.id).expect("reopen local PR");
    let OpenLocalPullRequestOutcome::Found(reopened) = reopened else {
        panic!("local PR missing");
    };
    let listed = list_local_review_threads(repository_path, &staged.id, &reopened.revision_oid)
        .expect("review threads");
    let ListLocalReviewThreadsOutcome::Listed { threads, .. } = listed else {
        panic!("review threads unavailable");
    };
    assert_eq!(threads.len(), 2);
    assert!(threads.iter().any(|thread| {
        thread.id == FEEDBACK_THREAD
            && thread.comments[0].body == FEEDBACK_BODY
            && matches!(&thread.comments[0].author, LocalReviewAuthor::Human)
    }));
    assert!(threads.iter().any(|thread| {
        thread.id == report.suggestions[0].id
            && thread.anchor.file_path == FILE
            && matches!(&thread.comments[0].author, LocalReviewAuthor::Agent { .. })
    }));
}
