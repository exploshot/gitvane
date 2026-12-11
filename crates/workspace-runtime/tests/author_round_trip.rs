#![cfg(unix)]

use agents::{
    AgentRunFuture, AgentRunner, LeaseService, MicroVmBackendHandle, RunContext, RunHandle,
    RunnerExitEvidence, RunnerLiveness, RunnerStopReport, SystemLeaseClock,
};
use git_engine::{
    AdvanceLocalPullRequestHeadOutcome, AdvanceLocalPullRequestHeadRequest,
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, CreateLocalReviewThreadRequest,
    GitEnvironmentPolicy, ListLocalReviewThreadsOutcome, LocalPullRequest, LocalPullRequestId,
    LocalPullRequestState, LocalReviewAuthor, LocalReviewThread, LocalReviewThreadMutationOutcome,
    OpenLocalPullRequestOutcome, advance_local_pull_request_head, create_local_pull_request,
    create_local_review_thread, list_local_review_threads, open_local_pull_request,
};
use git2::{Repository, RepositoryInitOptions, Signature};
use shared_errors::{
    AgentRunError, Error, FlowRejection, MicroVmSessionId, MultiplanRejection, Result,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunAttempt,
    RunFailure, RunKind, RunState, WorktreeDisposition,
};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowExecution, FlowExecutionState, FlowNode, FlowNodeRun,
    FlowNodeRunRole, FlowNodeState, FlowNodeType, FlowPackage, MultiplanFlowApproval,
};
use shared_types::local_agent_review::{
    LocalAgentReviewListOutcome, LocalAgentReviewOutcome, LocalAgentReviewReport,
    LocalAgentSuggestionOutcome, LocalAgentSuggestionState, SettleLocalAgentSuggestionRequest,
    StartLocalAgentReviewRequest,
};
use shared_types::microvm::{GuestExit, SessionEvent, TeardownReport};
use shared_types::multiplan::{
    Multiplan, MultiplanCiStatus, MultiplanGroup, MultiplanPr, MultiplanPrSource,
    MultiplanPrStatus, MultiplanRepository, MultiplanRepositoryState, MultiplanSize,
    MultiplanSnapshot,
};
use shared_types::{
    DiffSide, LocalCheckDefinition, LocalCheckResult, LocalCheckRun, LocalCheckStatus,
    LocalCheckVerdict, LocalCommitOid, LocalPullRequestId as SharedLocalPullRequestId,
    LocalPullRequestRevisionOid, LocalRepositoryIdentity,
};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Barrier, Notify, mpsc, watch};
use workspace_runtime::agent_author::{
    AuthorArtifact, AuthorPublishOutcome, AuthorTask, NEW_AUTHOR_PREFIX, REVISION_AUTHOR_PREFIX,
    parse_author_task, publish_author_run,
};
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunGate, RunServices};
use workspace_runtime::flow_execution::{self, FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_live::LiveFlowRunner;
use workspace_runtime::flow_service::{FlowCheckpointBarrier, FlowService};
use workspace_runtime::flows::{self, built_in_definition, ensure_builtin};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::local_agent_review::{
    list_admitted_local_agent_reviews, settle_admitted_local_agent_suggestion,
    start_local_agent_review,
};
use workspace_runtime::local_checks::LocalCheckGuest;
use workspace_runtime::multiplan;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const FILE: &str = "fixture.txt";
const DIRTY_WORKTREE_FILE: &str = "untracked.txt";
const ROUND_TRIP_AUTHOR_RUN_COUNT: usize = 2;
const BASE_CONTENT: &str = "keep\nold\nbase-tail\n";
const AUTHOR_CONTENT: &str = "keep\nnew\nhead-tail\n";
const REVISION_CONTENT: &str = "keep\nrevised\nhead-tail\n";
const REVISION_MARKER: &str = "revised";
const REVIEW_TASK_PREFIX: &str = "review:";
const REVIEW_OUTPUT: &str = r#"{"dependencyAudit":"No dependency changes.","apiAudit":"Review the revised line.","suggestions":[{"filePath":"fixture.txt","side":"new","line":2,"body":"Check the revised behavior.","replacement":"final"}]}"#;
const HOST_PROGRAM: &str = "/bin/true";
const GUEST_PROGRAM: &str = "codex";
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
const FLOW_REVIEW_OUTPUT: &str = r#"{"dependencyAudit":"No dependencies changed.","apiAudit":"Independent files.","suggestions":[]}"#;
const FLOW_RETRY_TASK: &str = "revise fixture";
const FLOW_RETRY_REVIEW_COUNT: usize = 2;
const FLOW_RETRY_AUTHOR_COUNT: usize = 2;
const FLOW_TASKS: [&str; 3] = ["first", "second", "third"];
const FLOW_DEADLINE: Duration = Duration::from_secs(30);
const FLOW_CHECK_NAME: &str = "fixture-check";
const FLOW_CHECK_PROGRAM: &str = "sh";
const FLOW_CHECK_TIMEOUT_SECS: u64 = 30;
const FLOW_TEST_TARGET_BRANCH: &str = "HEAD";
const FLOW_AGENT_WORKERS: usize = 3;
const FLOW_FAILURE_CODE: i32 = 1;
const FLOW_FAILURE_AUTHOR_COUNT: usize = 3;
const FIRST_FLOW_AUTHOR_ORDINAL: usize = 1;
const SECOND_FLOW_AUTHOR_ORDINAL: usize = 2;
const FLOW_EXPECTED_FAILED_AUTHORS: usize = 1;
const FLOW_AUTHOR_ATTEMPT: u32 = 1;
const FLOW_DEFINITION_VERSION: u32 = 1;
const FAILED_PLAN_TASK: &str = "- plan-from-a-failed-run";
const AGENT_RUN_FAILED_CODE: &str = "agent_run_failed";
const FLOW_FAILURE_TAG: &str = "runnerExitCode";
const FLOW_FAILURE_STEP: &str = "guestExit";
const MULTIPLAN_FLOW_ID: &str = "approved-with-supplied-plan";
const MULTIPLAN_ID: &str = "multiplan-author-round-trip";
const MULTIPLAN_PR_ID: &str = "approved-pr";
const MULTIPLAN_GROUP_ID: &str = "approved-group";
const MULTIPLAN_REPOSITORY_ID: &str = "11111111111111111111111111111111";
const MULTIPLAN_INITIAL_HASH: &str =
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MULTIPLAN_PLAN_TASK_COUNT: usize = 1;
const MULTIPLAN_RECOVERY_TARGET: &str = "refs/heads/main";
const MULTIPLAN_RECOVERY_ACTIVE: &str = "refs/heads/recovery-active";
const MULTIPLAN_RECOVERY_NODE_FLOOR: usize = 8;
const MULTIPLAN_DELIVERY_EVENT_FLOOR: usize = 3;
const MULTIPLAN_RECOVERY_TARGET_MESSAGE: &str = "Advance multiplan recovery target";
const MULTIPLAN_SUCCESSIVE_FLOW_ID: &str = "approved-successive-authors";
const MULTIPLAN_SECOND_AUTHOR: &str = "refine";
const MULTIPLAN_AUTHOR_NODE_COUNT: usize = 2;
const MULTIPLAN_AUTHOR_COMPLETED: &str = "completed";

async fn flow_run_diagnostics(store: &store::SqlStore, repository_path: &str) -> String {
    let repository_id = match git_engine::repository_identity(repository_path) {
        Ok(path) => match path.to_str() {
            Some(id) => id.to_owned(),
            None => return format!("repository identity is not UTF-8: {path:?}"),
        },
        Err(error) => return format!("repository identity unavailable: {error:?}"),
    };
    match store.list_agent_runs(repository_id, None, store::AGENT_RUN_PAGE_LIMIT).await {
        Ok(page) => {
            let failed_run_errors = page
                .rows()
                .iter()
                .filter(|run| run.state == RunState::Failed)
                .map(|run| format!("{}: {:?}", run.run_id, run.failure))
                .collect::<Vec<_>>();
            format!("failed run errors: {failed_run_errors:?}; runs: {page:?}")
        }
        Err(error) => format!("run diagnostics unavailable: {error:?}"),
    }
}

async fn assert_waiting_review(review: &FlowExecution, store: &store::SqlStore) {
    let runs = if review.state == FlowExecutionState::WaitingReview {
        String::new()
    } else {
        flow_run_diagnostics(store, &review.package.repository_path).await
    };
    let failed_node_reason = review
        .events
        .iter()
        .rev()
        .find(|event| {
            event.node_id == review.current_node_id
                && event.state == shared_types::flow::FlowNodeState::Failed
        })
        .and_then(|event| event.outcome.as_deref());
    assert_eq!(
        review.state,
        FlowExecutionState::WaitingReview,
        "current node: {}; failed node reason: {failed_node_reason:?}; nodes: {:#?}; events: {:#?}; {runs}",
        review.current_node_id,
        review.nodes,
        review.events,
    );
}

fn assert_agent_run_failed(error: &Error, run: &AgentRun) {
    assert_eq!(error.code(), AGENT_RUN_FAILED_CODE);
    assert_eq!(run.failure, Some(RunFailure::RunnerExitCode { code: FLOW_FAILURE_CODE }));
    let expected =
        format!("{FLOW_FAILURE_TAG}: {FLOW_FAILURE_CODE}; failedStep={FLOW_FAILURE_STEP}");
    match error {
        Error::AgentRun { reason: AgentRunError::RunFailed { run_id, failure } } => {
            assert_eq!(run_id, &run.run_id.to_hex());
            assert_eq!(failure, &expected);
        }
        other => panic!("expected a failed agent run, got {other:?}"),
    }
    assert_eq!(
        shared_types::ipc_refusal::refusal(error),
        Some(shared_types::ipc_refusal::IpcRefusal::AgentRun {
            reason: shared_types::ipc_refusal::IpcAgentRunRefusal::RunFailed,
            micro_vm_refusal: None,
        })
    );
    assert!(error.to_string().contains(&expected));
}

struct UncancelledFlowProgress;

impl FlowProgress for UncancelledFlowProgress {
    fn persist<'a>(
        &'a self,
        _execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

struct FailingConcurrentAuthorRunner {
    all_started: watch::Sender<bool>,
    release_failure: Arc<Notify>,
    cancellation_gate: Arc<RunGate>,
    release_third_start: Arc<Notify>,
    complete_second: bool,
    run_ids: Arc<Mutex<Vec<AgentRunId>>>,
    stops: Arc<AtomicUsize>,
}

impl AgentRunner for FailingConcurrentAuthorRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let all_started = self.all_started.clone();
        let release_failure = Arc::clone(&self.release_failure);
        let cancellation_gate = Arc::clone(&self.cancellation_gate);
        let release_third_start = Arc::clone(&self.release_third_start);
        let complete_second = self.complete_second;
        let run_ids = Arc::clone(&self.run_ids);
        let stops = Arc::clone(&self.stops);
        Box::pin(async move {
            assert!(context.task.starts_with(NEW_AUTHOR_PREFIX));
            let ordinal = {
                let mut ids = run_ids.lock().expect("run IDs");
                ids.push(context.run_id);
                ids.len()
            };
            let session_id = MicroVmSessionId::try_from(context.run_id.to_hex())?;
            let (status, _) = watch::channel(RunnerLiveness::Alive);
            let (sender, receiver) = mpsc::channel(EVENT_CAPACITY);
            if ordinal == FLOW_FAILURE_AUTHOR_COUNT {
                all_started.send_replace(true);
                release_third_start.notified().await;
            }
            if ordinal == FIRST_FLOW_AUTHOR_ORDINAL {
                let failed_status = status.clone();
                tokio::spawn(async move {
                    let mut started = all_started.subscribe();
                    while !*started.borrow_and_update() {
                        started.changed().await.expect("all authors started");
                    }
                    if complete_second {
                        release_failure.notified().await;
                    }
                    sender
                        .send(SessionEvent::Exited {
                            sequence: EXIT_SEQUENCE,
                            outcome: GuestExit::Code { code: FLOW_FAILURE_CODE },
                        })
                        .await
                        .expect("failed author exit");
                    failed_status.send_replace(RunnerLiveness::Exited(
                        RunnerExitEvidence::MicroVm(GuestExit::Code { code: FLOW_FAILURE_CODE }),
                    ));
                });
                RunHandle::micro_vm(
                    context.run_id,
                    context.attempt,
                    Box::new(CompletedGuest {
                        session_id,
                        status,
                        events: Mutex::new(Some(receiver)),
                    }),
                )
            } else if complete_second && ordinal == SECOND_FLOW_AUTHOR_ORDINAL {
                commit_in_worktree(&context.worktree.canonical_path, AUTHOR_CONTENT);
                let completed_status = status.clone();
                tokio::spawn(async move {
                    let mut started = all_started.subscribe();
                    while !*started.borrow_and_update() {
                        started.changed().await.expect("all authors started");
                    }
                    sender
                        .send(SessionEvent::Exited {
                            sequence: EXIT_SEQUENCE,
                            outcome: GuestExit::Code { code: SUCCESS_CODE },
                        })
                        .await
                        .expect("completed author exit");
                    completed_status.send_replace(RunnerLiveness::Exited(
                        RunnerExitEvidence::MicroVm(GuestExit::Code { code: SUCCESS_CODE }),
                    ));
                });
                RunHandle::micro_vm(
                    context.run_id,
                    context.attempt,
                    Box::new(CompletedGuest {
                        session_id,
                        status,
                        events: Mutex::new(Some(receiver)),
                    }),
                )
            } else {
                RunHandle::micro_vm(
                    context.run_id,
                    context.attempt,
                    Box::new(SuspendedGuest {
                        inner: CompletedGuest {
                            session_id,
                            status,
                            events: Mutex::new(Some(receiver)),
                        },
                        _sender: sender,
                        entered: Arc::new(Notify::new()),
                        stops,
                        stop_gate: (ordinal == FLOW_FAILURE_AUTHOR_COUNT)
                            .then_some(cancellation_gate),
                    }),
                )
            }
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
        _fence: agents::RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

struct CommittingRunner {
    revision_inputs: Arc<Mutex<Vec<String>>>,
    review_inputs: Arc<Mutex<Vec<String>>>,
    stop_failure_run: Arc<Mutex<Option<AgentRunId>>>,
}

struct CompletedGuest {
    session_id: MicroVmSessionId,
    status: watch::Sender<RunnerLiveness>,
    events: Mutex<Option<mpsc::Receiver<SessionEvent>>>,
}

impl CompletedGuest {
    fn stop_after(&self, gate: Option<Arc<RunGate>>) -> AgentRunFuture<TeardownReport> {
        let session_id = self.session_id.clone();
        let status = self.status.clone();
        if gate.is_none() {
            self.status.send_replace(RunnerLiveness::Fenced);
        }
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.reached.notify_one();
                gate.release.notified().await;
                status.send_replace(RunnerLiveness::Fenced);
            }
            Ok(TeardownReport {
                session_id,
                scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
                guest_stopped: true,
                sidecars_reaped: true,
                mounts_released: true,
                overlay_removed: true,
                residue: Vec::new(),
            })
        })
    }
}

impl MicroVmBackendHandle for CompletedGuest {
    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        Box::pin(async { Ok(true) })
    }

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
        self.events.lock().expect("events").take().ok_or(Error::invalid_agent_run(
            shared_errors::InvalidRequestSite::DirectOutputUnavailable,
        ))
    }

    fn cancel(&self) {}

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        self.stop_after(None)
    }
}

impl AgentRunner for CommittingRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let revision_inputs = Arc::clone(&self.revision_inputs);
        let review_inputs = Arc::clone(&self.review_inputs);
        Box::pin(async move {
            assert_eq!(context.required_isolation, IsolationClass::MicroVm);
            if context.task.starts_with(NEW_AUTHOR_PREFIX) {
                commit_in_worktree(&context.worktree.canonical_path, AUTHOR_CONTENT);
            } else if context.task.starts_with(REVISION_AUTHOR_PREFIX) {
                let instructions = context.input.instructions().as_str();
                revision_inputs.lock().expect("revision inputs").push(instructions.to_owned());
                assert!(instructions.contains(FEEDBACK_BODY));
                assert!(instructions.contains(FILE));
                assert!(instructions.contains(&FEEDBACK_LINE.to_string()));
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
        let fail = {
            let mut selected = self.stop_failure_run.lock().expect("stop failure run");
            if selected.as_ref() == Some(&handle.run_id()) {
                selected.take().is_some()
            } else {
                false
            }
        };
        if fail {
            return Box::pin(async { Err(Error::AgentRun { reason: AgentRunError::Persistence }) });
        }
        handle.stop_micro_vm()
    }

    fn recover_lost(
        &self,
        _run_id: AgentRunId,
        _attempt: RunAttempt,
        _fence: agents::RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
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

struct FlowAuthorRunner {
    active: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    authors_started: Option<Arc<Barrier>>,
    retry_review: bool,
    reviews: Arc<AtomicUsize>,
}

impl AgentRunner for FlowAuthorRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let active = Arc::clone(&self.active);
        let peak = Arc::clone(&self.peak);
        let authors_started = self.authors_started.clone();
        let retry_review = self.retry_review;
        let reviews = Arc::clone(&self.reviews);
        Box::pin(async move {
            let reviewer = context.task.starts_with(REVIEW_TASK_PREFIX);
            if !reviewer {
                let count = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(count, Ordering::SeqCst);
                if retry_review {
                    if context.task.starts_with(REVISION_AUTHOR_PREFIX) {
                        assert!(
                            context
                                .input
                                .instructions()
                                .as_str()
                                .contains("Check the revised behavior.")
                        );
                        commit_in_worktree(&context.worktree.canonical_path, REVISION_CONTENT);
                    } else {
                        assert!(matches!(
                            parse_author_task(&context.task).expect("new author task"),
                            Some(AuthorTask::New { .. })
                        ));
                        commit_in_worktree(&context.worktree.canonical_path, AUTHOR_CONTENT);
                    }
                } else {
                    let task = parse_author_task(&context.task)
                        .expect("flow author task")
                        .expect("author task");
                    let file_name = format!("task-{}.txt", context.run_id.to_hex());
                    let repository = Repository::open(&context.worktree.canonical_path)
                        .expect("flow author worktree");
                    std::fs::write(
                        context.worktree.canonical_path.join(&file_name),
                        file_name.as_bytes(),
                    )
                    .expect("write independent task");
                    let mut index = repository.index().expect("flow author index");
                    index.add_path(Path::new(&file_name)).expect("stage independent task");
                    index.write().expect("write author index");
                    let tree = repository
                        .find_tree(index.write_tree().expect("author tree ID"))
                        .expect("author tree");
                    let parent = repository
                        .head()
                        .expect("author HEAD")
                        .peel_to_commit()
                        .expect("author parent");
                    let base_oid = match task {
                        AuthorTask::New { base_oid, .. }
                        | AuthorTask::Revision { base_oid, .. } => base_oid,
                    };
                    assert_eq!(parent.id().to_string(), base_oid);
                    let signature = Signature::now("Flow fixture", "flow@example.test")
                        .expect("flow signature");
                    repository
                        .commit(Some("HEAD"), &signature, &signature, &file_name, &tree, &[&parent])
                        .expect("commit independent task");
                }
            }
            let session_id = MicroVmSessionId::try_from(context.run_id.to_hex())?;
            let (status, _) = watch::channel(RunnerLiveness::Alive);
            let (sender, receiver) = mpsc::channel(EVENT_CAPACITY);
            let guest = CompletedGuest {
                session_id,
                status: status.clone(),
                events: Mutex::new(Some(receiver)),
            };
            tokio::spawn(async move {
                if !reviewer {
                    if let Some(authors_started) = authors_started {
                        authors_started.wait().await;
                    }
                    active.fetch_sub(1, Ordering::SeqCst);
                }
                if reviewer {
                    let output = if retry_review && reviews.fetch_add(1, Ordering::SeqCst) == 0 {
                        REVIEW_OUTPUT
                    } else {
                        FLOW_REVIEW_OUTPUT
                    };
                    sender
                        .send(SessionEvent::Stdout {
                            sequence: EXIT_SEQUENCE,
                            bytes: output
                                .as_bytes()
                                .to_vec()
                                .try_into()
                                .expect("flow review output"),
                        })
                        .await
                        .expect("flow review event");
                }
                sender
                    .send(SessionEvent::Exited {
                        sequence: if reviewer { REVIEW_EXIT_SEQUENCE } else { EXIT_SEQUENCE },
                        outcome: GuestExit::Code { code: SUCCESS_CODE },
                    })
                    .await
                    .expect("flow exit event");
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
        _fence: agents::RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

struct FailedPlanRunner {
    run_ids: Arc<Mutex<Vec<AgentRunId>>>,
}

impl AgentRunner for FailedPlanRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let run_ids = Arc::clone(&self.run_ids);
        Box::pin(async move {
            run_ids.lock().expect("plan run IDs").push(context.run_id);
            let session_id = MicroVmSessionId::try_from(context.run_id.to_hex())?;
            let (status, _) = watch::channel(RunnerLiveness::Alive);
            let (sender, receiver) = mpsc::channel(EVENT_CAPACITY);
            let exited = status.clone();
            tokio::spawn(async move {
                sender
                    .send(SessionEvent::Stdout {
                        sequence: EXIT_SEQUENCE,
                        bytes: FAILED_PLAN_TASK
                            .as_bytes()
                            .to_vec()
                            .try_into()
                            .expect("failed plan output"),
                    })
                    .await
                    .expect("failed plan output event");
                sender
                    .send(SessionEvent::Exited {
                        sequence: REVIEW_EXIT_SEQUENCE,
                        outcome: GuestExit::Code { code: FLOW_FAILURE_CODE },
                    })
                    .await
                    .expect("failed plan exit event");
                exited.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
                    GuestExit::Code { code: FLOW_FAILURE_CODE },
                )));
            });
            RunHandle::micro_vm(
                context.run_id,
                context.attempt,
                Box::new(CompletedGuest { session_id, status, events: Mutex::new(Some(receiver)) }),
            )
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
        _fence: agents::RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

struct SuspendedGuest {
    inner: CompletedGuest,
    _sender: mpsc::Sender<SessionEvent>,
    entered: Arc<Notify>,
    stops: Arc<AtomicUsize>,
    stop_gate: Option<Arc<RunGate>>,
}

impl MicroVmBackendHandle for SuspendedGuest {
    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        self.inner.probe_liveness()
    }

    fn session_id(&self) -> MicroVmSessionId {
        self.inner.session_id()
    }

    fn isolation(&self) -> IsolationClass {
        self.inner.isolation()
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.inner.terminal_status()
    }

    fn take_events(&self) -> Result<mpsc::Receiver<SessionEvent>> {
        let events = self.inner.take_events()?;
        self.entered.notify_one();
        Ok(events)
    }

    fn cancel(&self) {
        self.inner.cancel();
    }

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.inner.stop_after(self.stop_gate.clone())
    }
}

struct SuspendedAgentRunner {
    entered: Arc<Notify>,
    stops: Arc<AtomicUsize>,
}

impl AgentRunner for SuspendedAgentRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let entered = Arc::clone(&self.entered);
        let stops = Arc::clone(&self.stops);
        Box::pin(async move {
            let session_id = MicroVmSessionId::try_from(context.run_id.to_hex())?;
            let (status, _) = watch::channel(RunnerLiveness::Alive);
            let (sender, receiver) = mpsc::channel(EVENT_CAPACITY);
            let guest = SuspendedGuest {
                inner: CompletedGuest { session_id, status, events: Mutex::new(Some(receiver)) },
                _sender: sender,
                entered,
                stops,
                stop_gate: None,
            };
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
        _fence: agents::RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

struct PhaseLiveRunner {
    live: Arc<LiveFlowRunner>,
    phase: FlowNodeType,
    pull_request_id: String,
    author_run_id: String,
}

impl FlowNodeRunner for PhaseLiveRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        if node.kind == self.phase {
            return self.live.execute(node, execution, progress);
        }
        Box::pin(async move {
            let mut result = FlowNodeResult::new(match node.kind {
                FlowNodeType::AgentsReview => "accepted",
                FlowNodeType::DeliveryIntegrate => "passed",
                _ => "completed",
            });
            if node.kind == FlowNodeType::AgentsPlan {
                result.plan = execution.package.plan.clone();
            }
            if node.kind == FlowNodeType::AgentsRun {
                progress
                    .record_run(execution, self.author_run_id.clone(), FlowNodeRunRole::Author)
                    .await?;
                progress
                    .record_task(
                        execution,
                        self.author_run_id.clone(),
                        self.pull_request_id.clone(),
                    )
                    .await?;
            }
            Ok(result)
        })
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        self.live.integrate(execution, progress)
    }

    fn cleanup_stopped<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        self.live.cleanup_stopped(execution)
    }
}

struct DeliveryHarnessRunner {
    live: Arc<LiveFlowRunner>,
}

impl FlowNodeRunner for DeliveryHarnessRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        if node.kind == FlowNodeType::DeliveryIntegrate {
            Box::pin(async { Ok(FlowNodeResult::new("passed")) })
        } else {
            self.live.execute(node, execution, progress)
        }
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        self.live.integrate(execution, progress)
    }
}

async fn completed_author(
    services: &RunServices,
    store: &store::SqlStore,
    path: &Path,
    task_ref: String,
    instructions: &str,
) -> store::AgentRunRecord {
    let request = AgentRunRequest::new(
        AgentRunId::generate().expect("run ID"),
        path.to_str().expect("repository path").to_owned(),
        RunKind::Author,
        task_ref,
        IsolationClass::MicroVm,
        AgentRunInput::new(
            BoundedText::new(instructions.to_owned()).expect("instructions"),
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

struct RoundTrip {
    repository_path: String,
    store: Arc<store::SqlStore>,
    services: RunServices,
    author_run_ids: Vec<AgentRunId>,
    staged: LocalPullRequest,
    with_feedback: LocalPullRequest,
    feedback_thread: LocalReviewThread,
    revised: LocalPullRequest,
    report: LocalAgentReviewReport,
    revision_inputs: Arc<Mutex<Vec<String>>>,
    stop_failure_run: Arc<Mutex<Option<AgentRunId>>>,
    _scratch: tempfile::TempDir,
}

async fn reviewed_round_trip() -> RoundTrip {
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
    let leases =
        Arc::new(LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("leases"));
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
    let revision_inputs = Arc::new(Mutex::new(Vec::new()));
    let review_inputs = Arc::new(Mutex::new(Vec::new()));
    let stop_failure_run = Arc::new(Mutex::new(None));
    let services = RunServices::new(
        scope,
        Arc::clone(&store),
        GitScheduler::new(Default::default()).unwrap(),
        leases,
        DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("run services")
    .with_history_root(scratch.path().to_path_buf())
    .with_runner_for_test(Arc::new(CommittingRunner {
        revision_inputs: Arc::clone(&revision_inputs),
        review_inputs: Arc::clone(&review_inputs),
        stop_failure_run: Arc::clone(&stop_failure_run),
    }));
    services.reconcile().await.expect("startup reconciliation");

    let author =
        completed_author(&services, &store, &path, format!("author:{base}:{TITLE}"), INSTRUCTIONS)
            .await;
    let first_worktree = author.run.worktree_path.as_ref().expect("author worktree");
    assert_ne!(first_worktree, repository_path);
    assert!(Path::new(first_worktree).is_dir());
    let artifact = services.get_author_artifact(author.run.run_id).await.expect("author artifact");
    let AuthorArtifact::New { id, title, base_oid, head_oid } = artifact else {
        panic!("new author artifact");
    };
    let id = LocalPullRequestId::parse(&id).expect("local pull request ID");
    assert!(matches!(
        open_local_pull_request(repository_path, &id).expect("review before publish"),
        OpenLocalPullRequestOutcome::Missing
    ));
    assert_eq!(repository.head().expect("HEAD").target(), Some(base));
    let created = create_local_pull_request(
        repository_path,
        &CreateLocalPullRequestRequest { id, title, base: base_oid, head: head_oid },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("publish local PR");
    let CreateLocalPullRequestOutcome::Created(staged) = created else {
        panic!("new local pull request");
    };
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
    let LocalReviewThreadMutationOutcome::Updated {
        pull_request: with_feedback,
        thread: feedback_thread,
    } = feedback
    else {
        panic!("inline feedback refused");
    };
    let feedback_comment = feedback_thread.comments.first().expect("feedback comment");
    let revision_instructions = format!(
        "{INSTRUCTIONS}\nReview thread {} at {}: {}",
        feedback_thread.id,
        serde_json::to_string(&feedback_thread.anchor).expect("feedback anchor"),
        feedback_comment.body
    );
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
        &revision_instructions,
    )
    .await;
    assert_ne!(revision.run.worktree_path, author.run.worktree_path);
    let artifact =
        services.get_author_artifact(revision.run.run_id).await.expect("revision artifact");
    let AuthorArtifact::Revision { id, expected_revision_oid, head_oid } = artifact else {
        panic!("revision author artifact");
    };
    let before_publish =
        open_local_pull_request(repository_path, &with_feedback.id).expect("review before publish");
    assert!(matches!(
        before_publish,
        OpenLocalPullRequestOutcome::Found(ref record)
            if record.revision_oid == with_feedback.revision_oid
                && record.head_oid == with_feedback.head_oid
    ));
    assert_eq!(repository.head().expect("HEAD").target(), Some(base));
    let advanced = advance_local_pull_request_head(
        repository_path,
        &AdvanceLocalPullRequestHeadRequest {
            id: LocalPullRequestId::parse(&id).expect("revision pull request ID"),
            expected_revision_oid,
            head: head_oid,
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("publish author revision");
    let AdvanceLocalPullRequestHeadOutcome::Advanced(revised) = advanced else {
        panic!("author revision not published");
    };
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
    RoundTrip {
        repository_path: repository_path.to_owned(),
        store,
        services,
        author_run_ids: vec![author.run.run_id, revision.run.run_id],
        staged,
        with_feedback,
        feedback_thread: *feedback_thread,
        revised,
        report,
        revision_inputs,
        stop_failure_run,
        _scratch: scratch,
    }
}

#[test]
fn completed_flow_authors_remove_only_their_clean_worktrees() {
    run_live_flow_test(completed_flow_authors_remove_only_their_clean_worktrees_inner);
}

async fn completed_flow_authors_remove_only_their_clean_worktrees_inner() {
    let round_trip = reviewed_round_trip().await;
    assert_eq!(round_trip.author_run_ids.len(), 2);
    for run_id in &round_trip.author_run_ids {
        let before = round_trip.store.get_agent_run(*run_id).await.expect("author before cleanup");
        assert_eq!(before.run.disposition, WorktreeDisposition::CleanRemovable);
        let path = before.run.worktree_path.as_ref().expect("author path");
        assert!(Path::new(path).is_dir());
        let after = round_trip
            .services
            .remove_completed_author_worktree(*run_id)
            .await
            .expect("remove completed author worktree");
        assert_eq!(after.disposition, WorktreeDisposition::Removed);
        assert!(!Path::new(path).exists());
    }
    let rejected =
        round_trip.services.remove_completed_author_worktree(round_trip.report.run_id).await;
    assert!(rejected.is_err());
}

#[test]
fn revision_runner_receives_created_human_feedback_and_anchor() {
    run_live_flow_test(revision_runner_receives_created_human_feedback_and_anchor_inner);
}

async fn revision_runner_receives_created_human_feedback_and_anchor_inner() {
    let round_trip = reviewed_round_trip().await;
    let revision_inputs = round_trip.revision_inputs.lock().expect("revision inputs");
    assert_eq!(revision_inputs.len(), 1);
    let comment = round_trip.feedback_thread.comments.first().expect("feedback comment");
    assert_eq!(round_trip.feedback_thread.id, FEEDBACK_THREAD);
    assert_eq!(comment.body, FEEDBACK_BODY);
    assert_eq!(round_trip.feedback_thread.anchor.file_path, FILE);
    assert_eq!(round_trip.feedback_thread.anchor.side, DiffSide::New);
    assert_eq!(round_trip.feedback_thread.anchor.line_start, FEEDBACK_LINE);
    assert_eq!(round_trip.feedback_thread.anchor.line_end, FEEDBACK_LINE);
    assert_eq!(
        revision_inputs[0],
        format!(
            "{INSTRUCTIONS}\nReview thread {} at {}: {}",
            round_trip.feedback_thread.id,
            serde_json::to_string(&round_trip.feedback_thread.anchor).expect("feedback anchor"),
            comment.body
        )
    );
    assert_ne!(round_trip.revised.revision_oid, round_trip.with_feedback.revision_oid);
}

#[test]
fn accepted_round_trip_suggestion_is_persisted_after_reload() {
    run_live_flow_test(accepted_round_trip_suggestion_is_persisted_after_reload_inner);
}

async fn accepted_round_trip_suggestion_is_persisted_after_reload_inner() {
    let round_trip = reviewed_round_trip().await;
    let repository_path = &round_trip.repository_path;
    let staged = &round_trip.staged;
    let revised = &round_trip.revised;
    let report = &round_trip.report;
    assert!(matches!(report.suggestions[0].state, LocalAgentSuggestionState::Pending));
    let request = SettleLocalAgentSuggestionRequest {
        repository_path: round_trip.repository_path.clone(),
        local_pull_request_id: SharedLocalPullRequestId::new(revised.id.as_str()),
        expected_revision_oid: LocalPullRequestRevisionOid::new(revised.revision_oid.clone()),
        suggestion_id: report.suggestions[0].id.clone(),
        accept: true,
    };
    assert!(matches!(
        settle_admitted_local_agent_suggestion(&round_trip.store, repository_path, &request)
            .await
            .expect("accept suggestion"),
        LocalAgentSuggestionOutcome::Accepted
    ));
    let reports =
        list_admitted_local_agent_reviews(&round_trip.store, repository_path, staged.id.as_str())
            .await
            .expect("reload reviews");
    let LocalAgentReviewListOutcome::Available { reports } = reports else {
        panic!("saved review unavailable");
    };
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].suggestions.len(), 1);
    assert_eq!(reports[0].suggestions[0].id, report.suggestions[0].id);
    assert!(matches!(reports[0].suggestions[0].state, LocalAgentSuggestionState::Accepted));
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

#[test]
fn stopping_live_flow_cancels_planning_author_review_and_checks() {
    run_live_flow_test(stopping_live_flow_cancels_planning_author_review_and_checks_inner);
}

async fn stopping_live_flow_cancels_planning_author_review_and_checks_inner() {
    let phases = [
        (FlowNodeType::AgentsPlan, false, false, false),
        (FlowNodeType::AgentsRun, false, false, false),
        (FlowNodeType::AgentsReview, false, false, false),
        (FlowNodeType::DeliveryIntegrate, false, false, false),
        (FlowNodeType::DeliveryIntegrate, true, false, false),
        #[cfg(unix)]
        (FlowNodeType::DeliveryIntegrate, false, true, false),
        #[cfg(unix)]
        (FlowNodeType::DeliveryIntegrate, false, true, true),
    ];
    let definition = built_in_definition();
    let populated = phases
        .iter()
        .filter(|(phase, _, _, _)| definition.nodes.iter().any(|node| node.kind == *phase))
        .count();
    assert!(populated > 0);
    assert_eq!(populated, phases.len());
    for (phase, contend_review_driver, inherit_review_driver, preacquire_review_driver) in phases {
        let round_trip = reviewed_round_trip().await;
        let RoundTrip {
            repository_path, store, services, revised, author_run_ids, _scratch, ..
        } = round_trip;
        assert!(author_run_ids.len() > 1);
        let suspended = Arc::new(SuspendedAgentRunner {
            entered: Arc::new(Notify::new()),
            stops: Arc::new(AtomicUsize::new(0)),
        });
        let services = Arc::new(services.with_runner_for_test(suspended.clone()));
        let check_guest = Arc::new(super::local_checks::FakeGuest::hanging());
        if phase == FlowNodeType::DeliveryIntegrate {
            let common = git_engine::repository_identity(&repository_path)
                .expect("check repository identity");
            store
                .put_local_check_definition(
                    LocalRepositoryIdentity::new(common.to_str().expect("check identity path")),
                    LocalCheckDefinition {
                        name: FLOW_CHECK_NAME.to_owned(),
                        program: FLOW_CHECK_PROGRAM.to_owned(),
                        args: Vec::new(),
                        timeout_secs: FLOW_CHECK_TIMEOUT_SECS,
                    },
                )
                .await
                .expect("check definition");
        }
        let guest: Option<Arc<dyn LocalCheckGuest>> =
            if phase == FlowNodeType::DeliveryIntegrate { Some(check_guest.clone()) } else { None };
        let live = Arc::new(LiveFlowRunner::new(services, Arc::clone(&store), guest));
        let runner = Arc::new(PhaseLiveRunner {
            live,
            phase,
            pull_request_id: revised.id.as_str().to_owned(),
            author_run_id: author_run_ids[1].to_hex(),
        });
        let barrier = Arc::new(FlowCheckpointBarrier {
            published: Notify::new(),
            release: Notify::new(),
            decision_waiting: Notify::new(),
            pause_published: AtomicBool::new(contend_review_driver || inherit_review_driver),
            decision_registered: Notify::new(),
            release_decision: Notify::new(),
            pause_registered_decision: AtomicBool::new(phase == FlowNodeType::DeliveryIntegrate),
            decision_blocked: Notify::new(),
        });
        let service = Arc::new(
            FlowService::new(Arc::clone(&store), runner)
                .with_checkpoint_barrier_for_test(Arc::clone(&barrier)),
        );
        let package = FlowPackage {
            repository_path,
            title: TITLE.to_owned(),
            brief: INSTRUCTIONS.to_owned(),
            target_branch: FLOW_TEST_TARGET_BRANCH.to_owned(),
            plan: (phase != FlowNodeType::AgentsPlan).then(|| vec![INSTRUCTIONS.to_owned()]),
            multiplan_approval: None,
        };
        let id = definition.id.clone();
        #[cfg(unix)]
        let mut inherited_driver_descriptor = None;
        let mut driver = if phase == FlowNodeType::DeliveryIntegrate {
            let (review, approval) = if contend_review_driver {
                let starting_service = Arc::clone(&service);
                let starting_id = id.clone();
                let mut starting =
                    tokio::spawn(
                        async move { starting_service.start(starting_id, 1, package).await },
                    );
                tokio::select! {
                    () = barrier.published.notified() => {}
                    result = &mut starting => panic!("driver exited before review publication: {result:?}"),
                }
                let rows = store.list_flow_executions(id.clone()).await.expect("published review");
                assert_eq!(rows.len(), 1);
                let review = rows[0].clone();
                assert_eq!(review.state, FlowExecutionState::WaitingReview);
                assert!(
                    store
                        .try_lock_flow_execution_driver(&review.id)
                        .expect("published driver lock")
                        .is_none()
                );
                let approval_service = Arc::clone(&service);
                let approval_id = review.id.clone();
                let approval_revision = review.revision;
                let mut approval = tokio::spawn(async move {
                    approval_service.approve(approval_id, approval_revision).await
                });
                tokio::select! {
                    () = barrier.decision_waiting.notified() => {}
                    result = &mut approval => panic!("approval exited before driver handoff: {result:?}"),
                }
                assert!(!approval.is_finished());
                assert_eq!(
                    store.get_flow_execution(review.id.clone()).await.expect("held review"),
                    review
                );
                barrier.release.notify_one();
                let returned = starting
                    .await
                    .expect("publishing driver task")
                    .expect("publishing driver result");
                assert_eq!(returned, review);
                tokio::select! {
                    () = barrier.decision_registered.notified() => {}
                    result = &mut approval => panic!("approval exited before post-lock validation: {result:?}"),
                }
                assert_eq!(
                    store.get_flow_execution(review.id.clone()).await.expect("post-lock review"),
                    review
                );
                assert!(!approval.is_finished());
                barrier.release_decision.notify_one();
                (review, approval)
            } else {
                #[cfg(unix)]
                let review = if inherit_review_driver {
                    let starting_service = Arc::clone(&service);
                    let starting_id = id.clone();
                    let mut starting = tokio::spawn(async move {
                        starting_service.start(starting_id, 1, package).await
                    });
                    tokio::select! {
                        () = barrier.published.notified() => {}
                        result = &mut starting => panic!("driver exited before review publication: {result:?}"),
                    }
                    let rows =
                        store.list_flow_executions(id.clone()).await.expect("published review");
                    assert_eq!(rows.len(), 1);
                    let review = rows[0].clone();
                    assert_eq!(review.state, FlowExecutionState::WaitingReview);
                    inherited_driver_descriptor = Some(
                        FlowService::duplicate_active_driver_descriptor_for_test(&review.id)
                            .expect("duplicate active review driver descriptor"),
                    );
                    barrier.release.notify_one();
                    let returned = starting
                        .await
                        .expect("publishing driver task")
                        .expect("publishing driver result");
                    assert_eq!(returned, review);
                    returned
                } else {
                    service.start(id.clone(), 1, package).await.expect("review checkpoint")
                };
                #[cfg(not(unix))]
                let review =
                    service.start(id.clone(), 1, package).await.expect("review checkpoint");
                assert_waiting_review(&review, store.as_ref()).await;
                assert_eq!(
                    store.get_flow_execution(review.id.clone()).await.expect("stored review"),
                    review
                );
                let previous_driver = store
                    .try_lock_flow_execution_driver(&review.id)
                    .expect("review driver lock")
                    .expect("review driver released after start");
                drop(previous_driver);
                let approval_service = Arc::clone(&service);
                let approval_id = review.id.clone();
                let approval_revision = review.revision;
                let mut approval = if preacquire_review_driver {
                    let lock = store
                        .try_lock_flow_execution_driver(&review.id)
                        .expect("pre-acquired review driver lock")
                        .expect("review driver available after start");
                    tokio::spawn(async move {
                        approval_service
                            .approve_with_driver_lock_for_test(approval_id, approval_revision, lock)
                            .await
                    })
                } else {
                    tokio::spawn(async move {
                        approval_service.approve(approval_id, approval_revision).await
                    })
                };
                tokio::select! {
                    () = barrier.decision_registered.notified() => {}
                    result = &mut approval => panic!("approval exited before post-lock validation: {result:?}"),
                }
                assert_eq!(
                    store.get_flow_execution(review.id.clone()).await.expect("post-lock review"),
                    review
                );
                #[cfg(unix)]
                if preacquire_review_driver {
                    rustix::fs::fstat(
                        inherited_driver_descriptor
                            .as_ref()
                            .expect("inherited review driver descriptor"),
                    )
                    .expect("inherited review driver descriptor remains open");
                }
                assert!(!approval.is_finished());
                barrier.release_decision.notify_one();
                (review, approval)
            };
            assert_waiting_review(&review, store.as_ref()).await;
            approval
        } else {
            let service = Arc::clone(&service);
            let flow_id = id.clone();
            tokio::spawn(async move { service.start(flow_id, 1, package).await })
        };
        if phase == FlowNodeType::DeliveryIntegrate {
            tokio::select! {
                biased;
                _ = check_guest.attempted_signal.notified() => {}
                result = &mut driver => {
                    let stored = store.list_flow_executions(id.clone()).await;
                    panic!("flow finished before live check: {result:?}; stored: {stored:#?}");
                }
            }
            #[cfg(unix)]
            if let Some(descriptor) = &inherited_driver_descriptor {
                rustix::fs::fstat(descriptor).expect("inherited driver descriptor remains open");
            }
        } else {
            tokio::select! {
                () = suspended.entered.notified() => {}
                result = &mut driver => panic!("flow finished before live agent: {result:?}"),
            }
        }
        assert!(!driver.is_finished());
        let rows = store.list_flow_executions(id).await.expect("running flow");
        assert_eq!(rows.len(), 1);
        let active = &rows[0];
        if phase == FlowNodeType::DeliveryIntegrate {
            assert!(matches!(
                service.approve(active.id.clone(), active.revision).await,
                Err(Error::Flow { reason: shared_errors::FlowRejection::Checkpoint })
            ));
            assert_eq!(
                store
                    .get_flow_execution(active.id.clone())
                    .await
                    .expect("execution after refused approval"),
                *active
            );
        }
        let stop_service = Arc::clone(&service);
        let execution_id = active.id.clone();
        let revision = active.revision;
        let mut stop = tokio::spawn(async move { stop_service.stop(execution_id, revision).await });
        if phase == FlowNodeType::DeliveryIntegrate {
            tokio::select! {
                biased;
                _ = check_guest.stopping_signal.notified() => {}
                result = &mut driver => panic!("flow finished before check teardown: {result:?}"),
                result = &mut stop => panic!("stop finished before check teardown: {result:?}"),
            }
            assert!(!stop.is_finished());
            check_guest.stop_gate.notify_one();
        }
        let stopped = stop.await.expect("stop join").expect("stop live phase");
        assert_eq!(stopped.state, FlowExecutionState::Stopped);
        assert!(matches!(
            driver.await.expect("driver join"),
            Err(Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged })
        ));
        if phase != FlowNodeType::DeliveryIntegrate {
            assert!(suspended.stops.load(Ordering::SeqCst) > 0);
        }
        assert_eq!(
            store.get_flow_execution(stopped.id).await.expect("stored stop").state,
            FlowExecutionState::Stopped
        );
    }
}

#[test]
fn stopping_flow_removes_its_completed_author_worktree() {
    run_live_flow_test(stopping_flow_removes_its_completed_author_worktree_inner);
}

async fn stopping_flow_removes_its_completed_author_worktree_inner() {
    let round_trip = reviewed_round_trip().await;
    let RoundTrip { repository_path, store, services, author_run_ids, staged, _scratch, .. } =
        round_trip;
    assert!(!author_run_ids.is_empty());
    let run_id = author_run_ids[0];
    let run = services.get(run_id).await.expect("completed author");
    assert_eq!(run.disposition, WorktreeDisposition::CleanRemovable);
    let worktree_path = run.worktree_path.as_ref().expect("author worktree").clone();
    assert!(Path::new(&worktree_path).is_dir());
    ensure_builtin(store.as_ref()).await.expect("seed flow");
    let id = AgentRunId::generate().expect("flow execution ID").to_hex();
    let mut execution = flow_execution::start(
        id.clone(),
        1,
        built_in_definition(),
        FlowPackage {
            repository_path,
            title: "Stop author".to_owned(),
            brief: "Stop and clean the authored worktree".to_owned(),
            target_branch: "refs/heads/main".to_owned(),
            plan: Some(vec!["author task".to_owned()]),
            multiplan_approval: None,
        },
        FEEDBACK_TIME,
    )
    .expect("running flow");
    let author_node =
        execution.nodes.iter_mut().find(|entry| entry.node_id == "implement").expect("author node");
    author_node.runs.push(FlowNodeRun {
        run_id: run_id.to_hex(),
        role: FlowNodeRunRole::Author,
        local_pull_request_id: Some(staged.id.as_str().to_owned()),
    });
    store.create_flow_execution(execution).await.expect("store running flow");
    let services = Arc::new(services);
    let runner = Arc::new(LiveFlowRunner::new(Arc::clone(&services), Arc::clone(&store), None));
    let service = FlowService::new(Arc::clone(&store), runner);
    let stopped = service.stop(id, 0).await.expect("stop and clean worktree");
    assert_eq!(stopped.state, FlowExecutionState::Stopped);
    assert!(!Path::new(&worktree_path).exists());
    assert_eq!(
        services.get(run_id).await.expect("cleaned author").disposition,
        WorktreeDisposition::Removed
    );
}

const LIVE_FLOW_STACK_BYTES: usize = 32 * 1024 * 1024;

fn run_live_flow_test<F>(body: impl FnOnce() -> F + Send + 'static)
where
    F: Future<Output = ()>,
{
    let outcome = std::thread::Builder::new()
        .stack_size(LIVE_FLOW_STACK_BYTES)
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .thread_stack_size(LIVE_FLOW_STACK_BYTES)
                .build()
                .expect("live flow runtime")
                .block_on(Box::pin(body()));
        })
        .expect("live flow thread")
        .join();
    if let Err(failure) = outcome {
        std::panic::resume_unwind(failure);
    }
}

#[test]
fn live_flow_runs_authors_concurrently_and_delivers_three_pull_requests() {
    run_live_flow_test(deliver_three_independent_author_pull_requests);
}

#[test]
fn live_flow_retries_review_feedback_before_approved_delivery_and_cleanup() {
    run_live_flow_test(retry_review_feedback_and_deliver);
}

#[test]
fn live_multiplan_flow_uses_supplied_plan_and_binds_standalone_publication() {
    run_live_flow_test(
        live_multiplan_flow_uses_supplied_plan_and_binds_standalone_publication_inner,
    );
}

async fn prepare_multiplan_package(
    store: &store::SqlStore,
    repository_path: &str,
    target_branch: &str,
    provider: bool,
) -> (FlowPackage, String) {
    let repository = Repository::open(repository_path).expect("multiplan repository");
    store
        .upsert_repository(store::RepositoryRecord {
            id: store::RecordId::parse(MULTIPLAN_REPOSITORY_ID).expect("repository ID"),
            canonical_git_dir: store::LocalDirectoryPath::parse(
                repository
                    .path()
                    .canonicalize()
                    .expect("canonical Git directory")
                    .to_str()
                    .expect("Git directory path"),
            )
            .expect("repository directory"),
            display_name: TITLE.to_owned(),
            last_opened_at: FEEDBACK_TIME,
            pinned_rank: None,
        })
        .await
        .expect("multiplan repository record");
    let mut snapshot = MultiplanSnapshot {
        multiplan: Multiplan {
            id: MULTIPLAN_ID.to_owned(),
            title: TITLE.to_owned(),
            revision: 1,
            content_hash: MULTIPLAN_INITIAL_HASH.to_owned(),
            repository_ids: vec![MULTIPLAN_REPOSITORY_ID.to_owned()],
            agent_questions_enabled: false,
            goal: None,
            created_at_ms: FEEDBACK_TIME,
            updated_at_ms: FEEDBACK_TIME,
        },
        groups: vec![MultiplanGroup {
            id: MULTIPLAN_GROUP_ID.to_owned(),
            multiplan_id: MULTIPLAN_ID.to_owned(),
            label: TITLE.to_owned(),
            order: 0,
        }],
        prs: vec![MultiplanPr {
            id: MULTIPLAN_PR_ID.to_owned(),
            multiplan_id: MULTIPLAN_ID.to_owned(),
            key: MULTIPLAN_PR_ID.to_owned(),
            source: if provider {
                recovery_provider_source(store, repository_path).await
            } else {
                MultiplanPrSource::Local { branch_ref: target_branch.to_owned() }
            },
            repository_id: MULTIPLAN_REPOSITORY_ID.to_owned(),
            repository: MultiplanRepository::unresolved(MULTIPLAN_REPOSITORY_ID),
            repository_state: MultiplanRepositoryState::Available,
            group_id: MULTIPLAN_GROUP_ID.to_owned(),
            title: TITLE.to_owned(),
            stack_id: None,
            stack_position: None,
            status: MultiplanPrStatus::NotStarted,
            ci: MultiplanCiStatus::Unknown,
            live_state: None,
            content_hash: MULTIPLAN_INITIAL_HASH.to_owned(),
            steps: Vec::new(),
            verify_checks: Vec::new(),
            size: MultiplanSize::S,
            estimated_minutes: None,
            updated_at_ms: FEEDBACK_TIME,
        }],
        dependencies: Vec::new(),
        questions: Vec::new(),
        decisions: Vec::new(),
        approvals: Vec::new(),
        read_marks: Vec::new(),
        build_window: None,
    };
    store::refresh_multiplan_content_hashes(&mut snapshot).expect("multiplan hashes");
    let hash = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == MULTIPLAN_PR_ID)
        .expect("approved PR")
        .content_hash
        .clone();
    let revision = snapshot.multiplan.revision;
    store::save_multiplan_at_revision(store, snapshot, None).expect("seed multiplan");
    multiplan::approve(store, MULTIPLAN_ID, MULTIPLAN_PR_ID, revision, &hash)
        .expect("approve multiplan PR");
    let gate = MultiplanFlowApproval {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: MULTIPLAN_PR_ID.to_owned(),
        approved_content_hash: hash,
    };
    let package = multiplan::ready_build_package(store, &gate, repository_path.to_owned())
        .await
        .expect("approved package");
    let mut definition = built_in_definition();
    definition.id = MULTIPLAN_FLOW_ID.to_owned();
    let original_node_count = definition.nodes.len();
    assert!(original_node_count > MULTIPLAN_PLAN_TASK_COUNT);
    let node_id = |kind| {
        definition.nodes.iter().find(|node| node.kind == kind).expect("flow node").id.clone()
    };
    let planner = node_id(FlowNodeType::AgentsPlan);
    let trigger = node_id(FlowNodeType::PackageReceived);
    let implement = node_id(FlowNodeType::AgentsRun);
    definition.nodes.retain(|node| node.id != planner);
    definition.edges.retain(|edge| edge.from != planner && edge.to != planner);
    definition.edges.push(FlowEdge {
        from: trigger,
        outcome: "received".to_owned(),
        to: implement.clone(),
    });
    assert_eq!(definition.nodes.len(), original_node_count - MULTIPLAN_PLAN_TASK_COUNT);
    assert!(definition.nodes.iter().all(|node| node.kind != FlowNodeType::AgentsPlan));
    store.create_flow(definition).await.expect("configured flow");
    store
        .save_flow_version(MULTIPLAN_FLOW_ID.to_owned(), flows::validate)
        .await
        .expect("publish configured flow");
    (package, implement)
}

async fn live_multiplan_flow_uses_supplied_plan_and_binds_standalone_publication_inner() {
    let RoundTrip { repository_path, store, services, _scratch, .. } = reviewed_round_trip().await;
    let repository = Repository::open(&repository_path).expect("multiplan repository");
    let target_branch =
        repository.head().expect("multiplan HEAD").name().expect("target branch").to_owned();
    let (package, implement) =
        prepare_multiplan_package(&store, &repository_path, &target_branch, false).await;
    let supplied_plan = package.plan.clone().expect("supplied multiplan plan");
    assert_eq!(supplied_plan.len(), MULTIPLAN_PLAN_TASK_COUNT);
    let services = Arc::new(services.with_runner_for_test(Arc::new(FlowAuthorRunner {
        active: Arc::new(AtomicUsize::new(0)),
        peak: Arc::new(AtomicUsize::new(0)),
        authors_started: None,
        retry_review: false,
        reviews: Arc::new(AtomicUsize::new(0)),
    })));
    let live = Arc::new(LiveFlowRunner::new(Arc::clone(&services), Arc::clone(&store), None));
    let service = FlowService::new(Arc::clone(&store), live);
    let execution = tokio::time::timeout(
        FLOW_DEADLINE,
        service.start(MULTIPLAN_FLOW_ID.to_owned(), FLOW_DEFINITION_VERSION, package),
    )
    .await
    .expect("configured flow deadline")
    .expect("configured multiplan flow");
    assert_waiting_review(&execution, &store).await;
    assert_eq!(execution.plan, supplied_plan);
    let authored =
        execution.nodes.iter().find(|node| node.node_id == implement).expect("author node");
    assert_eq!(authored.run_ids().count(), MULTIPLAN_PLAN_TASK_COUNT);
    assert_eq!(authored.local_pull_request_ids().count(), authored.run_ids().count());
    let canonical_id = multiplan::multiplan_build_local_pr_id(&execution).expect("bound ID");
    assert_eq!(
        authored.local_pull_request_ids().next().cloned().expect("pull request ID"),
        canonical_id
    );
    let run_id = AgentRunId::try_from(authored.run_ids().next().cloned().expect("run ID"))
        .expect("multiplan author run ID");
    let record = store.get_agent_run(run_id).await.expect("multiplan author record");
    assert_eq!(record.run.kind, RunKind::Author);
    assert_eq!(record.run.state, RunState::Completed);
    let AuthorArtifact::New { id, .. } =
        services.get_author_artifact(run_id).await.expect("standalone author artifact")
    else {
        panic!("new multiplan author artifact");
    };
    assert_eq!(id, canonical_id);
    let AuthorPublishOutcome::Published { record: published } =
        publish_author_run(&repository_path, &record, &store, GitEnvironmentPolicy::ScrubInherited)
            .await
            .expect("standalone publication")
    else {
        panic!("multiplan author publication");
    };
    assert_eq!(published.id.as_str(), canonical_id);
    let alternate_id = LocalPullRequestId::parse(&format!("local-{run_id}"))
        .expect("alternate publication identity");
    assert!(matches!(
        open_local_pull_request(&repository_path, &alternate_id).expect("alternate artifact"),
        OpenLocalPullRequestOutcome::Missing
    ));
    assert!(
        multiplan::merge_guard(&store, &repository_path, &canonical_id, &target_branch)
            .await
            .expect("current approval")
            .is_some()
    );
    let mut snapshot =
        store::load_multiplan(&store, MULTIPLAN_ID).expect("load multiplan").expect("multiplan");
    assert_eq!(snapshot.prs.len(), MULTIPLAN_PLAN_TASK_COUNT);
    let revision = snapshot.multiplan.revision;
    snapshot.prs[0].title = INSTRUCTIONS.to_owned();
    snapshot.multiplan.revision += 1;
    store::refresh_multiplan_content_hashes(&mut snapshot).expect("changed multiplan hashes");
    store::save_multiplan_at_revision(&store, snapshot, revision)
        .expect("stale multiplan approval");
    assert!(matches!(
        multiplan::merge_guard(&store, &repository_path, &canonical_id, &target_branch).await,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
    assert!(matches!(
        multiplan::merge_guard(&store, &repository_path, alternate_id.as_str(), &target_branch)
            .await,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
}

async fn successive_multiplan_definition(
    store: &store::SqlStore,
    implement: &str,
) -> FlowDefinition {
    let mut definition = store
        .get_flow(MULTIPLAN_FLOW_ID.to_owned())
        .await
        .expect("configured multiplan flow")
        .draft;
    assert!(definition.nodes.len() >= MULTIPLAN_RECOVERY_NODE_FLOOR);
    assert!(definition.edges.len() >= definition.nodes.len());
    let mut second = definition
        .nodes
        .iter()
        .find(|node| node.id == implement)
        .expect("first author definition")
        .clone();
    second.id = MULTIPLAN_SECOND_AUTHOR.to_owned();
    let first_edges =
        definition.edges.iter().filter(|edge| edge.from == implement).cloned().collect::<Vec<_>>();
    assert_eq!(first_edges.len(), flows::outcomes(FlowNodeType::AgentsRun).len());
    for mut edge in first_edges {
        edge.from = second.id.clone();
        definition.edges.push(edge);
    }
    definition
        .edges
        .iter_mut()
        .find(|edge| edge.from == implement && edge.outcome == MULTIPLAN_AUTHOR_COMPLETED)
        .expect("first author completion")
        .to = second.id.clone();
    definition.nodes.push(second);
    definition.id = MULTIPLAN_SUCCESSIVE_FLOW_ID.to_owned();
    assert_eq!(
        definition.nodes.iter().filter(|node| node.kind == FlowNodeType::AgentsRun).count(),
        MULTIPLAN_AUTHOR_NODE_COUNT
    );
    store.create_flow(definition.clone()).await.expect("successive author flow");
    store
        .save_flow_version(definition.id.clone(), flows::validate)
        .await
        .expect("published successive author flow");
    definition
}

#[test]
fn live_multiplan_successive_authors_revise_one_artifact_and_deliver_both_changes() {
    run_live_flow_test(|| async {
        let RoundTrip { repository_path, store, services, _scratch, .. } =
            reviewed_round_trip().await;
        let repository = Repository::open(&repository_path).expect("multiplan repository");
        let base = repository.head().expect("HEAD").target().expect("base commit");
        repository
            .reference(MULTIPLAN_RECOVERY_TARGET, base, true, TITLE)
            .expect("delivery branch");
        repository.reference(MULTIPLAN_RECOVERY_ACTIVE, base, true, TITLE).expect("active branch");
        repository.set_head(MULTIPLAN_RECOVERY_ACTIVE).expect("active HEAD");
        let mut config = repository.config().expect("Git configuration");
        config.set_str("user.name", "Fixture").expect("merge author");
        config.set_str("user.email", "fixture@example.test").expect("merge email");
        let (package, implement) =
            prepare_multiplan_package(&store, &repository_path, MULTIPLAN_RECOVERY_TARGET, false)
                .await;
        let definition = successive_multiplan_definition(&store, &implement).await;
        let services = Arc::new(services.with_runner_for_test(Arc::new(FlowAuthorRunner {
            active: Arc::new(AtomicUsize::new(0)),
            peak: Arc::new(AtomicUsize::new(0)),
            authors_started: None,
            retry_review: false,
            reviews: Arc::new(AtomicUsize::new(0)),
        })));
        let common =
            git_engine::repository_identity(&repository_path).expect("repository identity");
        store
            .put_local_check_definition(
                LocalRepositoryIdentity::new(common.to_str().expect("repository identity path")),
                LocalCheckDefinition {
                    name: FLOW_CHECK_NAME.to_owned(),
                    program: FLOW_CHECK_PROGRAM.to_owned(),
                    args: Vec::new(),
                    timeout_secs: FLOW_CHECK_TIMEOUT_SECS,
                },
            )
            .await
            .expect("delivery check definition");
        let guest: Arc<dyn LocalCheckGuest> = Arc::new(super::local_checks::FakeGuest::passing());
        let live =
            Arc::new(LiveFlowRunner::new(Arc::clone(&services), Arc::clone(&store), Some(guest)));
        let service = FlowService::new(Arc::clone(&store), live);
        let review = tokio::time::timeout(
            FLOW_DEADLINE,
            service.start(definition.id, FLOW_DEFINITION_VERSION, package),
        )
        .await
        .expect("successive authors deadline")
        .expect("successive author execution");
        assert_waiting_review(&review, &store).await;
        assert!(review.nodes.len() >= MULTIPLAN_RECOVERY_NODE_FLOOR);
        let authors =
            review
                .nodes
                .iter()
                .filter(|entry| {
                    review.definition.nodes.iter().any(|node| {
                        node.id == entry.node_id && node.kind == FlowNodeType::AgentsRun
                    })
                })
                .collect::<Vec<_>>();
        assert_eq!(authors.len(), MULTIPLAN_AUTHOR_NODE_COUNT);
        let canonical_id =
            multiplan::multiplan_build_local_pr_id(&review).expect("bound artifact ID");
        let mut runs = Vec::new();
        for author in &authors {
            assert_eq!(author.state, FlowNodeState::Completed);
            assert_eq!(author.attempts, FLOW_AUTHOR_ATTEMPT);
            assert_eq!(author.run_ids().count(), MULTIPLAN_PLAN_TASK_COUNT);
            assert_eq!(author.local_pull_request_ids().count(), author.run_ids().count());
            assert_eq!(
                author.local_pull_request_ids().next().cloned().expect("pull request ID"),
                canonical_id
            );
            let id = AgentRunId::try_from(author.run_ids().next().cloned().expect("run ID"))
                .expect("author run ID");
            let run = services.get(id).await.expect("completed author");
            assert_eq!(run.state, RunState::Completed);
            runs.push(run);
        }
        assert_eq!(runs.len(), MULTIPLAN_AUTHOR_NODE_COUNT);
        assert_ne!(runs[0].run_id, runs[1].run_id);
        let AuthorArtifact::New { head_oid: first_head, id: first_id, .. } =
            services.get_author_artifact(runs[0].run_id).await.expect("first author artifact")
        else {
            panic!("first author must create the artifact")
        };
        let AuthorArtifact::Revision { id, expected_revision_oid, head_oid } =
            services.get_author_artifact(runs[1].run_id).await.expect("second author artifact")
        else {
            panic!("second author must revise the artifact")
        };
        assert_eq!(first_id, canonical_id);
        assert_eq!(id, canonical_id);
        assert_ne!(head_oid, first_head);
        let id = LocalPullRequestId::parse(&id).expect("artifact ID");
        let OpenLocalPullRequestOutcome::Found(first) =
            git_engine::open_local_pull_request_revision(
                &repository_path,
                &id,
                &expected_revision_oid,
            )
            .expect("first published revision")
        else {
            panic!("first revision missing")
        };
        assert_eq!(first.head_oid, first_head);
        let OpenLocalPullRequestOutcome::Found(revised) =
            open_local_pull_request(&repository_path, &id).expect("revised artifact")
        else {
            panic!("revised artifact missing")
        };
        assert_eq!(revised.head_oid, head_oid);
        assert_eq!(revised.base_oid, first.base_oid);
        assert!(revised.revision > first.revision);
        let head = repository
            .find_commit(git2::Oid::from_str(&head_oid).expect("second head"))
            .expect("second commit");
        assert_eq!(head.parent_id(0).expect("revision parent").to_string(), first_head);
        assert_eq!(
            git_engine::resolve_revision(&repository_path, MULTIPLAN_RECOVERY_TARGET)
                .expect("unmerged target"),
            base.to_string()
        );
        let delivery = tokio::time::timeout(
            FLOW_DEADLINE,
            service.approve(review.id.clone(), review.revision),
        )
        .await
        .expect("delivery checkpoint deadline")
        .expect("review approval");
        assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
        let completed = tokio::time::timeout(
            FLOW_DEADLINE,
            service.approve(delivery.id.clone(), delivery.revision),
        )
        .await
        .expect("delivery deadline")
        .expect("delivery approval");
        assert_eq!(completed.state, FlowExecutionState::Completed);
        let OpenLocalPullRequestOutcome::Found(merged) =
            open_local_pull_request(&repository_path, &id).expect("delivered artifact")
        else {
            panic!("delivered artifact missing")
        };
        assert_eq!(merged.state, LocalPullRequestState::Merged);
        let target = repository
            .find_reference(MULTIPLAN_RECOVERY_TARGET)
            .expect("delivered target")
            .peel_to_tree()
            .expect("delivered tree");
        assert!(target.len() >= runs.len());
        for run in &runs {
            let file = format!("task-{}.txt", run.run_id.to_hex());
            let entry = target.get_name(&file).expect("delivered author change");
            assert_eq!(
                repository.find_blob(entry.id()).expect("author content").content(),
                file.as_bytes()
            );
            assert_eq!(
                services.get(run.run_id).await.expect("cleaned author").disposition,
                WorktreeDisposition::Removed
            );
            assert!(!Path::new(run.worktree_path.as_deref().expect("author worktree")).exists());
        }
        let snapshot = store::load_multiplan(&store, MULTIPLAN_ID)
            .expect("multiplan")
            .expect("saved multiplan");
        assert_eq!(snapshot.prs.len(), MULTIPLAN_PLAN_TASK_COUNT);
        assert_eq!(snapshot.prs[0].status, MultiplanPrStatus::Merged);
        assert_eq!(
            store.get_flow_execution(completed.id.clone()).await.expect("persisted execution"),
            completed
        );
    });
}

async fn refuse_inherited_multiplan_artifact(foreign: bool) {
    let RoundTrip { repository_path, store, services, revised, author_run_ids, _scratch, .. } =
        reviewed_round_trip().await;
    let repository = Repository::open(&repository_path).expect("multiplan repository");
    let target = repository.head().expect("HEAD").name().expect("target branch").to_owned();
    let (package, implement) =
        prepare_multiplan_package(&store, &repository_path, &target, false).await;
    let definition = successive_multiplan_definition(&store, &implement).await;
    let second = definition
        .nodes
        .iter()
        .find(|node| node.id == MULTIPLAN_SECOND_AUTHOR)
        .expect("second author")
        .clone();
    let mut execution = flow_execution::start(
        AgentRunId::generate().expect("execution ID").to_hex(),
        FLOW_DEFINITION_VERSION,
        definition,
        package,
        FEEDBACK_TIME,
    )
    .expect("successive author execution");
    let id = multiplan::multiplan_build_local_pr_id(&execution).expect("bound ID");
    let expected = if foreign { revised.id.as_str().to_owned() } else { id.clone() };
    assert_ne!(revised.id.as_str(), id);
    assert!(author_run_ids.len() >= ROUND_TRIP_AUTHOR_RUN_COUNT);
    let first =
        execution.nodes.iter_mut().find(|entry| entry.node_id == implement).expect("first author");
    first.state = FlowNodeState::Completed;
    first.attempts = FLOW_AUTHOR_ATTEMPT;
    first.runs.push(FlowNodeRun {
        run_id: author_run_ids.last().expect("prior author").to_hex(),
        role: FlowNodeRunRole::Author,
        local_pull_request_id: Some(expected),
    });
    execution.current_node_id = second.id.clone();
    let current = execution
        .nodes
        .iter_mut()
        .find(|entry| entry.node_id == second.id)
        .expect("current author");
    current.state = FlowNodeState::Running;
    current.attempts = FLOW_AUTHOR_ATTEMPT;
    let services = Arc::new(services.with_runner_for_test(Arc::new(FlowAuthorRunner {
        active: Arc::new(AtomicUsize::new(0)),
        peak: Arc::new(AtomicUsize::new(0)),
        authors_started: None,
        retry_review: false,
        reviews: Arc::new(AtomicUsize::new(0)),
    })));
    let live = LiveFlowRunner::new(services, Arc::clone(&store), None);
    let common = git_engine::repository_identity(&repository_path).expect("repository identity");
    let repository_id = common.to_str().expect("repository identity path").to_owned();
    let before = store
        .list_agent_runs(repository_id.clone(), None, store::AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("prior agent runs");
    assert!(before.rows().len() >= ROUND_TRIP_AUTHOR_RUN_COUNT);
    let error = tokio::time::timeout(
        FLOW_DEADLINE,
        live.execute(&second, &mut execution, &UncancelledFlowProgress),
    )
    .await
    .expect("artifact refusal deadline")
    .err()
    .expect("refused inherited artifact");
    if foreign {
        assert!(matches!(error, Error::Multiplan { reason: MultiplanRejection::ApprovalRequired }));
    } else {
        assert!(matches!(error, Error::Flow { reason: FlowRejection::ExecutionUnavailable }));
    }
    let after = store
        .list_agent_runs(repository_id, None, store::AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("runs after refusal");
    assert_eq!(after.rows(), before.rows());
    let id = LocalPullRequestId::parse(&id).expect("bound artifact ID");
    assert!(matches!(
        open_local_pull_request(&repository_path, &id).expect("bound artifact"),
        OpenLocalPullRequestOutcome::Missing
    ));
    assert!(
        matches!(open_local_pull_request(&repository_path, &revised.id).expect("foreign artifact"),
        OpenLocalPullRequestOutcome::Found(record) if record == revised)
    );
}

#[test]
fn live_multiplan_author_refuses_foreign_artifacts_from_another_node() {
    run_live_flow_test(|| refuse_inherited_multiplan_artifact(true));
}

#[test]
fn live_multiplan_author_refuses_missing_artifacts_from_another_node() {
    run_live_flow_test(|| refuse_inherited_multiplan_artifact(false));
}

async fn recovery_provider_source(store: &store::SqlStore, path: &str) -> MultiplanPrSource {
    let account = store::RecordId::generate().expect("provider account ID");
    store
        .upsert_provider_account(store::ProviderAccountRecord {
            id: account.clone(),
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").expect("provider host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "recovery-account".to_owned(),
            credential_reference: store::CredentialReference::parse("keychain:recovery-fixture")
                .expect("fixture reference"),
            login: None,
        })
        .await
        .expect("provider account");
    let provider_repository = store::ProviderRepositoryRecord {
        id: store::RecordId::generate().expect("provider repository ID"),
        provider_account_id: account.clone(),
        remote_repository_id: "recovery-repository".to_owned(),
        display_name: TITLE.to_owned(),
        full_path: "fixture/recovery".to_owned(),
    };
    let repository = store
        .find_repository(store::RecordId::parse(MULTIPLAN_REPOSITORY_ID).expect("repository ID"))
        .await
        .expect("repository lookup")
        .expect("repository record");
    store
        .persist_repository_provider_link(repository, provider_repository.clone(), FEEDBACK_TIME)
        .await
        .expect("provider link");
    let head =
        git_engine::resolve_revision(path, MULTIPLAN_RECOVERY_TARGET).expect("provider head");
    store
        .upsert_pull_request(store::PullRequestRecord {
            id: store::RecordId::generate().expect("provider PR ID"),
            provider_repository_id: provider_repository.id,
            remote_pull_request_id: "recovery-pr".to_owned(),
            number: 1,
            title: TITLE.to_owned(),
            state: store::PullRequestState::Open,
            head_oid: store::CommitOid::parse(&head).expect("provider head OID"),
            fetched_at: FEEDBACK_TIME,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: store::PullRequestFacts {
                head_ref_name: Some("main".to_owned()),
                ..Default::default()
            },
            display: Default::default(),
        })
        .await
        .expect("provider PR");
    MultiplanPrSource::Provider {
        identity: shared_types::multiplan::ProviderPrIdentity {
            provider_account_id: account.as_str().to_owned(),
            repository_remote_id: "recovery-repository".to_owned(),
            remote_pull_request_id: "recovery-pr".to_owned(),
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MultiplanInterruption {
    AfterMerge,
    BeforeCleanup,
    AfterCleanup,
}

impl MultiplanInterruption {
    fn node_kind(self) -> FlowNodeType {
        match self {
            Self::AfterMerge => FlowNodeType::DeliveryIntegrate,
            Self::BeforeCleanup | Self::AfterCleanup => FlowNodeType::DeliveryCleanup,
        }
    }
}

struct InterruptedMultiplanRunner {
    live: Arc<LiveFlowRunner>,
    point: MultiplanInterruption,
    reached: Notify,
}

impl FlowNodeRunner for InterruptedMultiplanRunner {
    fn admit_repository(&self, path: &str) -> Result<()> {
        self.live.admit_repository(path)
    }

    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            if node.kind == FlowNodeType::DeliveryCleanup
                && self.point == MultiplanInterruption::BeforeCleanup
            {
                self.reached.notify_one();
                std::future::pending::<()>().await;
            }
            let result = self.live.execute(node, execution, progress).await?;
            if node.kind == FlowNodeType::DeliveryCleanup
                && self.point == MultiplanInterruption::AfterCleanup
            {
                self.reached.notify_one();
                std::future::pending::<()>().await;
            }
            Ok(result)
        })
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.live.integrate(execution, progress).await?;
            if self.point == MultiplanInterruption::AfterMerge {
                self.reached.notify_one();
                std::future::pending::<()>().await;
            }
            Ok(())
        })
    }
}

struct InterruptedMultiplan {
    _scratch: tempfile::TempDir,
    repository_path: String,
    store: Arc<store::SqlStore>,
    service: FlowService,
    interrupted: FlowExecution,
    artifact: LocalPullRequest,
    open_revision: String,
    foreign_revision: String,
    author: AgentRunId,
    author_path: String,
}

async fn interrupted_multiplan(
    point: MultiplanInterruption,
    provider: bool,
) -> InterruptedMultiplan {
    let RoundTrip { repository_path, store, services, revised, _scratch, .. } =
        reviewed_round_trip().await;
    {
        let repository = Repository::open(&repository_path).expect("recovery repository");
        let base = repository.head().expect("HEAD").target().expect("HEAD OID");
        repository.reference(MULTIPLAN_RECOVERY_ACTIVE, base, true, TITLE).expect("active branch");
        repository.set_head(MULTIPLAN_RECOVERY_ACTIVE).expect("active HEAD");
        repository.reference(MULTIPLAN_RECOVERY_TARGET, base, true, TITLE).expect("merge branch");
        let mut config = repository.config().expect("Git configuration");
        config.set_str("user.name", "Recovery fixture").expect("merge author");
        config.set_str("user.email", "recovery@example.test").expect("merge email");
    }
    let (package, implement) =
        prepare_multiplan_package(&store, &repository_path, MULTIPLAN_RECOVERY_TARGET, provider)
            .await;
    let services = Arc::new(services.with_runner_for_test(Arc::new(FlowAuthorRunner {
        active: Arc::new(AtomicUsize::new(0)),
        peak: Arc::new(AtomicUsize::new(0)),
        authors_started: None,
        retry_review: false,
        reviews: Arc::new(AtomicUsize::new(0)),
    })));
    let common = git_engine::repository_identity(&repository_path).expect("repository identity");
    store
        .put_local_check_definition(
            LocalRepositoryIdentity::new(common.to_str().expect("repository identity path")),
            LocalCheckDefinition {
                name: FLOW_CHECK_NAME.to_owned(),
                program: FLOW_CHECK_PROGRAM.to_owned(),
                args: Vec::new(),
                timeout_secs: FLOW_CHECK_TIMEOUT_SECS,
            },
        )
        .await
        .expect("recovery check definition");
    let guest: Arc<dyn LocalCheckGuest> = Arc::new(super::local_checks::FakeGuest::passing());
    let live = Arc::new(LiveFlowRunner::new(services, Arc::clone(&store), Some(guest)));
    let paused = Arc::new(InterruptedMultiplanRunner {
        live: Arc::clone(&live),
        point,
        reached: Notify::new(),
    });
    let service = FlowService::new(Arc::clone(&store), paused.clone());
    let review = tokio::time::timeout(
        FLOW_DEADLINE,
        service.start(MULTIPLAN_FLOW_ID.to_owned(), FLOW_DEFINITION_VERSION, package),
    )
    .await
    .expect("multiplan build deadline")
    .expect("multiplan build");
    assert_waiting_review(&review, &store).await;
    assert!(review.nodes.len() >= MULTIPLAN_RECOVERY_NODE_FLOOR);
    let author_node = review.nodes.iter().find(|node| node.node_id == implement).expect("author");
    assert_eq!(author_node.run_ids().count(), MULTIPLAN_PLAN_TASK_COUNT);
    assert_eq!(author_node.local_pull_request_ids().count(), MULTIPLAN_PLAN_TASK_COUNT);
    let author = AgentRunId::try_from(author_node.run_ids().next().cloned().expect("run ID"))
        .expect("author ID");
    let record = store.get_agent_run(author).await.expect("author record");
    let author_path = record.run.worktree_path.expect("author worktree path");
    assert!(Path::new(&author_path).is_dir());
    let id = multiplan::multiplan_build_local_pr_id(&review).expect("canonical artifact ID");
    assert_eq!(author_node.local_pull_request_ids().next().cloned().expect("pull request ID"), id);
    let id = LocalPullRequestId::parse(&id).expect("artifact ID");
    let OpenLocalPullRequestOutcome::Found(open) =
        open_local_pull_request(&repository_path, &id).expect("open artifact")
    else {
        panic!("published artifact missing");
    };
    assert_eq!(open.state, LocalPullRequestState::Open);
    let delivery = tokio::time::timeout(FLOW_DEADLINE, service.approve(review.id, review.revision))
        .await
        .expect("delivery checkpoint deadline")
        .expect("review approval");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
    let execution_id = delivery.id.clone();
    let mut task =
        tokio::spawn(async move { service.approve(delivery.id, delivery.revision).await });
    tokio::time::timeout(FLOW_DEADLINE, async {
        tokio::select! {
            () = paused.reached.notified() => {},
            outcome = &mut task => panic!("delivery finished before interruption: {outcome:?}"),
        }
    })
    .await
    .expect("post-merge interruption reached");
    task.abort();
    assert!(task.await.expect_err("aborted delivery").is_cancelled());
    let snapshot = store::load_multiplan(&store, MULTIPLAN_ID).expect("multiplan").expect("saved");
    assert_eq!(snapshot.prs.len(), MULTIPLAN_PLAN_TASK_COUNT);
    assert_eq!(
        snapshot.prs[0].status,
        if matches!(snapshot.prs[0].source, MultiplanPrSource::Provider { .. }) {
            MultiplanPrStatus::ReadyMerge
        } else {
            MultiplanPrStatus::Merged
        }
    );
    let service = FlowService::new(Arc::clone(&store), live);
    let interrupted = service.get(execution_id).await.expect("restart reconciliation");
    assert_eq!(interrupted.state, FlowExecutionState::Interrupted);
    assert!(interrupted.nodes.len() >= MULTIPLAN_RECOVERY_NODE_FLOOR);
    assert!(!interrupted.events.is_empty());
    assert_eq!(
        interrupted
            .definition
            .nodes
            .iter()
            .find(|node| node.id == interrupted.current_node_id)
            .expect("interrupted node")
            .kind,
        point.node_kind()
    );
    let attempts = store
        .list_multiplan_flow_executions(MULTIPLAN_ID.to_owned(), MULTIPLAN_PR_ID.to_owned())
        .await
        .expect("persisted attempts");
    assert_eq!(attempts.len(), MULTIPLAN_PLAN_TASK_COUNT);
    assert_eq!(attempts[0], interrupted);
    let OpenLocalPullRequestOutcome::Found(artifact) =
        open_local_pull_request(&repository_path, &id).expect("merged artifact")
    else {
        panic!("merged artifact missing");
    };
    assert_eq!(artifact.state, LocalPullRequestState::Merged);
    assert_eq!(
        artifact.merge_oid.as_deref(),
        Some(
            git_engine::resolve_revision(&repository_path, MULTIPLAN_RECOVERY_TARGET)
                .expect("merged target")
                .as_str()
        )
    );
    InterruptedMultiplan {
        _scratch,
        repository_path,
        store,
        service,
        interrupted,
        artifact,
        open_revision: open.revision_oid,
        foreign_revision: revised.revision_oid,
        author,
        author_path,
    }
}

async fn resume_merged_multiplan(fixture: &InterruptedMultiplan) {
    resume_merged_multiplan_at_target(
        fixture,
        fixture.artifact.merge_oid.as_deref().expect("merge OID"),
    )
    .await;
}

async fn resume_merged_multiplan_at_target(
    fixture: &InterruptedMultiplan,
    expected_target: &str,
) -> FlowExecution {
    let completed = tokio::time::timeout(
        FLOW_DEADLINE,
        fixture.service.resume(fixture.interrupted.id.clone(), fixture.interrupted.revision),
    )
    .await
    .expect("recovery deadline")
    .expect("resume same merged artifact");
    assert_eq!(completed.state, FlowExecutionState::Completed);
    assert_eq!(
        fixture.store.get_flow_execution(completed.id.clone()).await.expect("persisted"),
        completed
    );
    assert!(completed.nodes.len() >= MULTIPLAN_RECOVERY_NODE_FLOOR);
    let cleanup = completed
        .definition
        .nodes
        .iter()
        .find(|node| node.kind == FlowNodeType::DeliveryCleanup)
        .expect("cleanup definition");
    assert_eq!(
        completed
            .nodes
            .iter()
            .find(|node| node.node_id == cleanup.id)
            .expect("cleanup execution")
            .state,
        FlowNodeState::Completed
    );
    assert!(completed.events.len() > fixture.interrupted.events.len());
    let record = fixture.store.get_agent_run(fixture.author).await.expect("cleaned author");
    assert_eq!(record.run.disposition, WorktreeDisposition::Removed);
    assert!(!Path::new(&fixture.author_path).exists());
    let OpenLocalPullRequestOutcome::Found(artifact) =
        open_local_pull_request(&fixture.repository_path, &fixture.artifact.id).expect("artifact")
    else {
        panic!("artifact missing after resume");
    };
    assert_eq!(artifact, fixture.artifact);
    assert_eq!(
        git_engine::resolve_revision(&fixture.repository_path, MULTIPLAN_RECOVERY_TARGET)
            .expect("target after resume"),
        expected_target
    );
    let repository = Repository::open(&fixture.repository_path).expect("repository");
    assert_eq!(
        repository.head().expect("active HEAD").name().expect("active reference name"),
        MULTIPLAN_RECOVERY_ACTIVE
    );
    assert_eq!(
        repository.head().expect("active HEAD").target().expect("active OID").to_string(),
        artifact.base_oid
    );
    let snapshot =
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("multiplan").expect("saved");
    assert_eq!(snapshot.prs.len(), MULTIPLAN_PLAN_TASK_COUNT);
    assert_eq!(
        snapshot.prs[0].status,
        if matches!(snapshot.prs[0].source, MultiplanPrSource::Provider { .. }) {
            MultiplanPrStatus::ReadyMerge
        } else {
            MultiplanPrStatus::Merged
        }
    );
    let expected_rejection = if matches!(snapshot.prs[0].source, MultiplanPrSource::Provider { .. })
    {
        MultiplanRejection::BuildUnavailable
    } else {
        MultiplanRejection::AlreadyMerged
    };
    assert!(matches!(
        multiplan::ready_build_package(
            &fixture.store,
            completed.package.multiplan_approval.as_ref().expect("approval"),
            fixture.repository_path.clone()
        )
        .await,
        Err(Error::Multiplan { reason }) if reason == expected_rejection
    ));
    completed
}

fn move_multiplan_recovery_target(fixture: &InterruptedMultiplan, oid: &str) {
    Repository::open(&fixture.repository_path)
        .expect("recovery repository")
        .reference(
            MULTIPLAN_RECOVERY_TARGET,
            git2::Oid::from_str(oid).expect("target OID"),
            true,
            MULTIPLAN_RECOVERY_TARGET_MESSAGE,
        )
        .expect("move recovery target");
}

fn multiplan_recovery_commit(fixture: &InterruptedMultiplan, parent: Option<&str>) -> String {
    let repository = Repository::open(&fixture.repository_path).expect("recovery repository");
    let merged = repository
        .find_commit(
            git2::Oid::from_str(fixture.artifact.merge_oid.as_deref().expect("merged OID"))
                .expect("merged commit OID"),
        )
        .expect("merged commit");
    let tree = merged.tree().expect("merged tree");
    let parents: Vec<_> = parent
        .into_iter()
        .map(|oid| {
            repository
                .find_commit(git2::Oid::from_str(oid).expect("parent OID"))
                .expect("parent commit")
        })
        .collect();
    let parents: Vec<_> = parents.iter().collect();
    let signature = repository.signature().expect("recovery signature");
    repository
        .commit(None, &signature, &signature, MULTIPLAN_RECOVERY_TARGET_MESSAGE, &tree, &parents)
        .expect("recovery target commit")
        .to_string()
}

async fn assert_multiplan_target_recovery_refused(fixture: &InterruptedMultiplan) -> Error {
    let target = git_engine::resolve_revision(&fixture.repository_path, MULTIPLAN_RECOVERY_TARGET)
        .expect("target before refusal");
    let multiplan = store::load_multiplan(&fixture.store, MULTIPLAN_ID)
        .expect("multiplan before refusal")
        .expect("saved multiplan");
    assert_eq!(multiplan.prs.len(), MULTIPLAN_PLAN_TASK_COUNT);
    let author = fixture.store.get_agent_run(fixture.author).await.expect("author before refusal");
    assert!(Path::new(&fixture.author_path).is_dir());
    let error = tokio::time::timeout(
        FLOW_DEADLINE,
        fixture.service.resume(fixture.interrupted.id.clone(), fixture.interrupted.revision),
    )
    .await
    .expect("refusal deadline")
    .expect_err("refuse target outside recovery proof");
    assert_eq!(
        fixture.store.get_flow_execution(fixture.interrupted.id.clone()).await.expect("execution"),
        fixture.interrupted
    );
    assert_eq!(
        fixture.store.get_agent_run(fixture.author).await.expect("unchanged author"),
        author
    );
    assert!(Path::new(&fixture.author_path).is_dir());
    assert_eq!(
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("unchanged multiplan"),
        Some(multiplan)
    );
    assert_eq!(
        git_engine::resolve_revision(&fixture.repository_path, MULTIPLAN_RECOVERY_TARGET)
            .expect("target after refusal"),
        target
    );
    let OpenLocalPullRequestOutcome::Found(artifact) =
        open_local_pull_request(&fixture.repository_path, &fixture.artifact.id).expect("artifact")
    else {
        panic!("merged artifact missing after refusal");
    };
    assert_eq!(artifact, fixture.artifact);
    error
}

async fn resume_multiplan_cleanup_after_target_advance(fixture: &InterruptedMultiplan) {
    assert!(Path::new(&fixture.author_path).is_dir());
    let integration = fixture
        .interrupted
        .definition
        .nodes
        .iter()
        .find(|node| node.kind == FlowNodeType::DeliveryIntegrate)
        .expect("integration definition");
    let before = fixture
        .interrupted
        .nodes
        .iter()
        .find(|node| node.node_id == integration.id)
        .expect("completed integration");
    assert_eq!(before.state, FlowNodeState::Completed);
    let events: Vec<_> =
        fixture.interrupted.events.iter().filter(|event| event.node_id == integration.id).collect();
    assert!(events.len() >= MULTIPLAN_DELIVERY_EVENT_FLOOR);
    let last = events.last().expect("integration completion event");
    assert_eq!(last.state, FlowNodeState::Completed);
    let passed = flows::outcomes(FlowNodeType::DeliveryIntegrate)
        .first()
        .copied()
        .expect("integration success outcome");
    assert_eq!(last.outcome.as_deref(), Some(passed));
    let merged = fixture.artifact.merge_oid.as_deref().expect("merged OID");
    assert_eq!(
        git_engine::resolve_revision(&fixture.repository_path, MULTIPLAN_RECOVERY_TARGET)
            .expect("target before advancement"),
        merged
    );
    let advanced = multiplan_recovery_commit(fixture, Some(merged));
    assert_ne!(advanced, merged);
    assert_eq!(
        git_engine::resolve_merge_base(&fixture.repository_path, merged, &advanced)
            .expect("advanced target ancestry"),
        merged
    );
    move_multiplan_recovery_target(fixture, &advanced);
    let completed = resume_merged_multiplan_at_target(fixture, &advanced).await;
    assert_eq!(
        completed.nodes.iter().find(|node| node.node_id == integration.id).expect("integration"),
        before
    );
    let after: Vec<_> =
        completed.events.iter().filter(|event| event.node_id == integration.id).collect();
    assert!(after.len() >= MULTIPLAN_DELIVERY_EVENT_FLOOR);
    assert_eq!(after, events);
}

#[test]
fn live_multiplan_cleanup_requires_merge_ancestry_and_resumes_after_target_advance() {
    run_live_flow_test(|| async {
        let fixture = interrupted_multiplan(MultiplanInterruption::BeforeCleanup, false).await;
        move_multiplan_recovery_target(&fixture, &fixture.artifact.base_oid);
        assert!(matches!(
            assert_multiplan_target_recovery_refused(&fixture).await,
            Error::Multiplan { reason: MultiplanRejection::BuildUnavailable }
        ));
        let diverged = multiplan_recovery_commit(&fixture, Some(&fixture.artifact.base_oid));
        move_multiplan_recovery_target(&fixture, &diverged);
        assert!(matches!(
            assert_multiplan_target_recovery_refused(&fixture).await,
            Error::Multiplan { reason: MultiplanRejection::BuildUnavailable }
        ));
        let unrelated = multiplan_recovery_commit(&fixture, None);
        move_multiplan_recovery_target(&fixture, &unrelated);
        assert!(matches!(
            assert_multiplan_target_recovery_refused(&fixture).await,
            Error::Git { .. }
        ));
        move_multiplan_recovery_target(
            &fixture,
            fixture.artifact.merge_oid.as_deref().expect("merged OID"),
        );
        resume_multiplan_cleanup_after_target_advance(&fixture).await;
    });
}

#[test]
fn live_provider_multiplan_cleanup_resumes_after_target_advance() {
    run_live_flow_test(|| async {
        let fixture = interrupted_multiplan(MultiplanInterruption::BeforeCleanup, true).await;
        resume_multiplan_cleanup_after_target_advance(&fixture).await;
    });
}

#[test]
fn live_multiplan_resumes_after_merge_before_flow_completion() {
    run_live_flow_test(|| async {
        let fixture = interrupted_multiplan(MultiplanInterruption::AfterMerge, false).await;
        resume_merged_multiplan(&fixture).await;
    });
}

#[test]
fn live_multiplan_resumes_after_cleanup_before_flow_completion() {
    run_live_flow_test(|| async {
        let fixture = interrupted_multiplan(MultiplanInterruption::AfterCleanup, false).await;
        resume_merged_multiplan(&fixture).await;
    });
}

#[test]
fn live_provider_multiplan_resumes_after_merge_with_premerge_cached_head() {
    run_live_flow_test(|| async {
        let fixture = interrupted_multiplan(MultiplanInterruption::AfterMerge, true).await;
        resume_merged_multiplan(&fixture).await;
    });
}

#[test]
fn live_provider_multiplan_recovers_merge_before_multiplan_status_write() {
    run_live_flow_test(|| async {
        let fixture = interrupted_multiplan(MultiplanInterruption::AfterMerge, true).await;
        let mut snapshot =
            store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("multiplan").expect("saved");
        assert_eq!(snapshot.prs.len(), MULTIPLAN_PLAN_TASK_COUNT);
        let revision = snapshot.multiplan.revision;
        snapshot.prs[0].status = MultiplanPrStatus::ReadyMerge;
        snapshot.multiplan.revision += 1;
        store::save_multiplan_at_revision(&fixture.store, snapshot, revision)
            .expect("premerge multiplan checkpoint");
        resume_merged_multiplan(&fixture).await;
    });
}

#[test]
fn live_multiplan_recovery_rejects_unproven_artifacts_and_stale_approval() {
    run_live_flow_test(|| async {
        let fixture = interrupted_multiplan(MultiplanInterruption::AfterMerge, false).await;
        let merged = fixture.artifact.merge_oid.as_deref().expect("merged OID");
        let advanced = multiplan_recovery_commit(&fixture, Some(merged));
        assert_ne!(advanced, merged);
        assert_eq!(
            git_engine::resolve_merge_base(&fixture.repository_path, merged, &advanced)
                .expect("advanced target ancestry"),
            merged
        );
        move_multiplan_recovery_target(&fixture, &advanced);
        assert!(matches!(
            assert_multiplan_target_recovery_refused(&fixture).await,
            Error::Multiplan { reason: MultiplanRejection::BuildUnavailable }
        ));
        move_multiplan_recovery_target(&fixture, merged);
        let repository = Repository::open(&fixture.repository_path).expect("repository");
        let reference = format!(
            "{}{}",
            git_engine::LOCAL_PULL_REQUEST_REF_PREFIX,
            fixture.artifact.id.as_str()
        );
        let merged_revision =
            git2::Oid::from_str(&fixture.artifact.revision_oid).expect("merged metadata");
        let mut refused = 0;
        for replacement in [None, Some(&fixture.open_revision), Some(&fixture.foreign_revision)] {
            repository
                .find_reference(&reference)
                .expect("artifact ref")
                .delete()
                .expect("remove artifact ref");
            if let Some(replacement) = replacement {
                repository
                    .reference(
                        &reference,
                        git2::Oid::from_str(replacement).expect("metadata OID"),
                        false,
                        TITLE,
                    )
                    .expect("replace artifact metadata");
            }
            assert!(
                fixture
                    .service
                    .resume(fixture.interrupted.id.clone(), fixture.interrupted.revision)
                    .await
                    .is_err()
            );
            assert_eq!(
                fixture
                    .store
                    .get_flow_execution(fixture.interrupted.id.clone())
                    .await
                    .expect("unchanged execution"),
                fixture.interrupted
            );
            repository
                .reference(&reference, merged_revision, true, TITLE)
                .expect("restore merged artifact");
            refused += 1;
        }
        assert_eq!(refused, 3);
        repository
            .reference(
                MULTIPLAN_RECOVERY_TARGET,
                git2::Oid::from_str(&fixture.artifact.base_oid).expect("base OID"),
                true,
                TITLE,
            )
            .expect("move target");
        assert!(
            fixture
                .service
                .resume(fixture.interrupted.id.clone(), fixture.interrupted.revision)
                .await
                .is_err()
        );
        assert_eq!(
            fixture
                .store
                .get_flow_execution(fixture.interrupted.id.clone())
                .await
                .expect("unchanged execution"),
            fixture.interrupted
        );
        repository
            .reference(
                MULTIPLAN_RECOVERY_TARGET,
                git2::Oid::from_str(fixture.artifact.merge_oid.as_deref().expect("merge OID"))
                    .expect("merge OID"),
                true,
                TITLE,
            )
            .expect("restore target");
        let mut original = store::load_multiplan(&fixture.store, MULTIPLAN_ID)
            .expect("multiplan before edit")
            .expect("saved multiplan");
        assert_eq!(original.prs.len(), MULTIPLAN_PLAN_TASK_COUNT);
        assert_eq!(original.approvals.len(), MULTIPLAN_PLAN_TASK_COUNT);
        let mut changed = original.clone();
        let revision = changed.multiplan.revision;
        changed.prs[0].title.push_str(" changed");
        changed.multiplan.revision += 1;
        store::refresh_multiplan_content_hashes(&mut changed).expect("changed material hashes");
        assert_ne!(changed.prs[0].content_hash, original.prs[0].content_hash);
        store::save_multiplan_at_revision(&fixture.store, changed, revision)
            .expect("changed multiplan material");
        assert!(matches!(
            fixture
                .service
                .resume(fixture.interrupted.id.clone(), fixture.interrupted.revision)
                .await,
            Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
        ));
        assert_eq!(
            fixture
                .store
                .get_flow_execution(fixture.interrupted.id.clone())
                .await
                .expect("unchanged execution after stale approval"),
            fixture.interrupted
        );
        original.multiplan.revision = revision + 2;
        store::save_multiplan_at_revision(&fixture.store, original, revision + 1)
            .expect("restore approved material");
        resume_merged_multiplan(&fixture).await;
    });
}

async fn retry_review_feedback_and_deliver() {
    let scratch = tempfile::tempdir().expect("flow scratch");
    let path = scratch.path().join("repository");
    let mut options = RepositoryInitOptions::new();
    options.initial_head("workspace");
    let repository = Repository::init_opts(&path, &options).expect("flow repository");
    std::fs::write(path.join(FILE), BASE_CONTENT).expect("base file");
    let mut index = repository.index().expect("base index");
    index.add_path(Path::new(FILE)).expect("stage base");
    index.write().expect("write base index");
    let tree = repository.find_tree(index.write_tree().expect("base tree ID")).expect("base tree");
    let signature = Signature::now("Flow fixture", "flow@example.test").expect("flow signature");
    let base = repository
        .commit(Some("HEAD"), &signature, &signature, "base", &tree, &[])
        .expect("base commit");
    let base_commit = repository.find_commit(base).expect("base branch commit");
    repository.branch("main", &base_commit, false).expect("target branch");
    let path = path.canonicalize().expect("canonical repository");
    let repository_path = path.to_str().expect("repository path").to_owned();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("flow store"));
    let leases = Arc::new(
        LeaseService::new(FLOW_AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("flow leases"),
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
    let reviews = Arc::new(AtomicUsize::new(0));
    let author_cleanup_gate = Arc::new(RunGate { reached: Notify::new(), release: Notify::new() });
    let services = Arc::new(
        RunServices::new(
            scope,
            Arc::clone(&store),
            GitScheduler::new(Default::default()).unwrap(),
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )
        .expect("flow run services")
        .with_history_root(scratch.path().to_path_buf())
        .with_after_author_transition_for_test(
            FLOW_RETRY_AUTHOR_COUNT,
            Arc::clone(&author_cleanup_gate),
        )
        .with_runner_for_test(Arc::new(FlowAuthorRunner {
            active: Arc::new(AtomicUsize::new(0)),
            peak: Arc::new(AtomicUsize::new(0)),
            authors_started: None,
            retry_review: true,
            reviews: Arc::clone(&reviews),
        })),
    );
    services.reconcile().await.expect("flow startup reconciliation");
    let common =
        git_engine::repository_identity(&repository_path).expect("check repository identity");
    store
        .put_local_check_definition(
            LocalRepositoryIdentity::new(common.to_str().expect("check identity path")),
            LocalCheckDefinition {
                name: FLOW_CHECK_NAME.to_owned(),
                program: FLOW_CHECK_PROGRAM.to_owned(),
                args: Vec::new(),
                timeout_secs: FLOW_CHECK_TIMEOUT_SECS,
            },
        )
        .await
        .expect("check definition");
    let guest: Arc<dyn LocalCheckGuest> = Arc::new(super::local_checks::FakeGuest::passing());
    let runner =
        Arc::new(LiveFlowRunner::new(Arc::clone(&services), Arc::clone(&store), Some(guest)));
    let service = FlowService::new(Arc::clone(&store), runner);
    let package = FlowPackage {
        repository_path: repository_path.clone(),
        title: TITLE.to_owned(),
        brief: INSTRUCTIONS.to_owned(),
        target_branch: "refs/heads/main".to_owned(),
        plan: Some(vec![FLOW_RETRY_TASK.to_owned()]),
        multiplan_approval: None,
    };
    let mut settlement_waits = services.author_settlement_waits_for_test();
    let (review, ()) = tokio::time::timeout(FLOW_DEADLINE, async {
        tokio::join!(
            service.start(built_in_definition().id, FLOW_DEFINITION_VERSION, package),
            async {
                author_cleanup_gate.reached.notified().await;
                while settlement_waits.borrow_and_update().len() < FLOW_RETRY_AUTHOR_COUNT {
                    settlement_waits.changed().await.expect("author settlement wait");
                }
                let waits = settlement_waits.borrow().clone();
                assert_eq!(waits.len(), FLOW_RETRY_AUTHOR_COUNT);
                let revision_run_id = waits.last().copied().expect("revision author wait");
                let revision = services.get(revision_run_id).await.expect("revision author state");
                assert_eq!(revision.state, RunState::Completed);
                assert_eq!(revision.disposition, WorktreeDisposition::CleanRemovable);
                assert!(Path::new(&revision.worktree_path.expect("revision author path")).exists());
                author_cleanup_gate.release.notify_one();
            }
        )
    })
    .await
    .expect("review deadline");
    let review = review.expect("start retry flow");
    assert_waiting_review(&review, store.as_ref()).await;
    assert_eq!(reviews.load(Ordering::SeqCst), FLOW_RETRY_REVIEW_COUNT);
    let authors = review.nodes.iter().find(|entry| entry.node_id == "implement").expect("authors");
    assert_eq!(authors.attempts as usize, FLOW_RETRY_AUTHOR_COUNT);
    assert_eq!(authors.run_ids().count(), FLOW_RETRY_AUTHOR_COUNT);
    assert_eq!(authors.local_pull_request_ids().count(), FLOW_RETRY_AUTHOR_COUNT);
    assert_eq!(
        authors.local_pull_request_ids().next().cloned().expect("pull request ID"),
        authors.local_pull_request_ids().nth(1).cloned().expect("pull request ID")
    );
    let review_node =
        review.nodes.iter().find(|entry| entry.node_id == "review").expect("review node");
    assert_eq!(review_node.review_verdicts.len(), FLOW_RETRY_REVIEW_COUNT);
    assert!(review_node.review_verdicts[0].starts_with("changes_needed:"));
    assert!(review_node.review_verdicts[1].starts_with("accepted:"));
    assert!(review.events.iter().any(|event| {
        event.node_id == "review" && event.outcome.as_deref() == Some("changes_needed")
    }));
    let target_before = repository.find_reference("refs/heads/main").expect("target before");
    assert_eq!(target_before.target(), Some(base));
    let delivery =
        tokio::time::timeout(FLOW_DEADLINE, service.approve(review.id.clone(), review.revision))
            .await
            .expect("review approval deadline")
            .expect("approve review");
    let gate = delivery.nodes.iter().find(|entry| entry.node_id == "integrate").expect("gate");
    let check_id = LocalPullRequestId::parse(
        &authors.local_pull_request_ids().nth(1).cloned().expect("pull request ID"),
    )
    .expect("pull request ID");
    let OpenLocalPullRequestOutcome::Found(check_pull_request) =
        open_local_pull_request(&repository_path, &check_id).expect("check pull request")
    else {
        panic!("check pull request missing");
    };
    let check = store
        .latest_local_check_run(
            LocalRepositoryIdentity::new(common.to_str().expect("check identity path")),
            SharedLocalPullRequestId::new(check_id.as_str()),
            LocalCommitOid::new(check_pull_request.head_oid),
        )
        .await
        .expect("check result");
    assert_eq!(
        delivery.state,
        FlowExecutionState::WaitingDelivery,
        "gate results: {:?}; stored check: {check:?}",
        gate.gate_results
    );
    assert_eq!(
        delivery.nodes.iter().find(|entry| entry.node_id == "harvest").expect("harvest").state,
        shared_types::flow::FlowNodeState::Completed
    );
    assert_eq!(gate.gate_results.len(), 1);
    assert_eq!(gate.gate_results[0], "green");
    assert_eq!(
        repository.find_reference("refs/heads/main").expect("unmerged target").target(),
        Some(base)
    );
    let completed = tokio::time::timeout(
        FLOW_DEADLINE,
        service.approve(delivery.id.clone(), delivery.revision),
    )
    .await
    .expect("delivery approval deadline")
    .expect("approve delivery");
    assert_eq!(completed.state, FlowExecutionState::Completed);
    assert_eq!(
        completed.nodes.iter().find(|entry| entry.node_id == "cleanup").expect("cleanup").state,
        shared_types::flow::FlowNodeState::Completed
    );
    let id = LocalPullRequestId::parse(
        &authors.local_pull_request_ids().nth(1).cloned().expect("pull request ID"),
    )
    .expect("pull request ID");
    let OpenLocalPullRequestOutcome::Found(pull_request) =
        open_local_pull_request(&repository_path, &id).expect("delivered pull request")
    else {
        panic!("delivered pull request missing");
    };
    assert_eq!(pull_request.state, LocalPullRequestState::Merged);
    let target = repository.find_reference("refs/heads/main").expect("target after");
    assert_ne!(target.target(), Some(base));
    let target_tree = target.peel_to_tree().expect("delivered tree");
    let blob = target_tree.get_name(FILE).expect("delivered file");
    let content = repository.find_blob(blob.id()).expect("delivered blob");
    assert_eq!(content.content(), REVISION_CONTENT.as_bytes());
    for run_id in authors.run_ids() {
        let run_id = AgentRunId::try_from(run_id.clone()).expect("author ID");
        let run = services.get(run_id).await.expect("cleaned author");
        assert_eq!(run.disposition, WorktreeDisposition::Removed);
        assert!(!Path::new(run.worktree_path.as_deref().expect("author path")).exists());
    }
    assert_eq!(
        store.get_flow_execution(completed.id.clone()).await.expect("persisted flow"),
        completed
    );
}

#[test]
fn failed_author_cancels_concurrent_authors_and_preserves_flow_failure() {
    run_live_flow_test(|| failed_author_cancels_concurrent_authors_inner(false, false));
}

#[test]
fn failed_plan_run_fails_the_plan_node_with_its_failure_code() {
    run_live_flow_test(failed_plan_run_fails_the_plan_node_inner);
}

async fn failed_plan_run_fails_the_plan_node_inner() {
    let scratch = tempfile::tempdir().expect("plan scratch");
    let path = scratch.path().join("repository");
    let repository = Repository::init(&path).expect("plan repository");
    std::fs::write(path.join(FILE), BASE_CONTENT).expect("base file");
    let mut index = repository.index().expect("base index");
    index.add_path(Path::new(FILE)).expect("stage base");
    index.write().expect("write base index");
    let tree = repository.find_tree(index.write_tree().expect("base tree ID")).expect("base tree");
    let signature = Signature::now("Flow fixture", "flow@example.test").expect("signature");
    repository.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).expect("base");
    let path = path.canonicalize().expect("canonical repository");
    let repository_path = path.to_str().expect("repository path").to_owned();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("plan store"));
    let leases = Arc::new(
        LeaseService::new(FLOW_AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("plan leases"),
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
    let run_ids = Arc::new(Mutex::new(Vec::new()));
    let services = Arc::new(
        RunServices::new(
            scope,
            Arc::clone(&store),
            GitScheduler::new(Default::default()).unwrap(),
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )
        .expect("plan run services")
        .with_history_root(scratch.path().to_path_buf())
        .with_runner_for_test(Arc::new(FailedPlanRunner { run_ids: Arc::clone(&run_ids) })),
    );
    services.reconcile().await.expect("plan startup reconciliation");
    let runner = LiveFlowRunner::new(Arc::clone(&services), store, None);
    let mut execution = flow_execution::start(
        AgentRunId::generate().expect("flow ID").to_hex(),
        FLOW_DEFINITION_VERSION,
        built_in_definition(),
        FlowPackage {
            repository_path,
            title: TITLE.to_owned(),
            brief: INSTRUCTIONS.to_owned(),
            target_branch: FLOW_TEST_TARGET_BRANCH.to_owned(),
            plan: None,
            multiplan_approval: None,
        },
        FEEDBACK_TIME,
    )
    .expect("flow execution");
    let node = execution
        .definition
        .nodes
        .iter()
        .find(|node| node.kind == FlowNodeType::AgentsPlan)
        .expect("plan node")
        .clone();
    execution.current_node_id = node.id.clone();
    execution
        .nodes
        .iter_mut()
        .find(|entry| entry.node_id == node.id)
        .expect("plan execution")
        .state = FlowNodeState::Running;
    let outcome = tokio::time::timeout(
        FLOW_DEADLINE,
        runner.execute(&node, &mut execution, &UncancelledFlowProgress),
    )
    .await
    .expect("plan deadline");
    let ids = run_ids.lock().expect("plan run IDs").clone();
    assert_eq!(ids.len(), 1);
    let plan_run = services.get(ids[0]).await.expect("plan run state");
    assert_eq!(plan_run.kind, RunKind::LocalTask);
    assert_eq!(plan_run.state, RunState::Failed);
    assert!(execution.plan.is_empty());
    let error = match outcome {
        Ok(result) => panic!("failed plan run completed the node with {:?}", result.plan),
        Err(error) => error,
    };
    assert_agent_run_failed(&error, &plan_run);
    assert!(!error.to_string().contains(FAILED_PLAN_TASK));
    let mut unrecorded = plan_run;
    unrecorded.failure = None;
    assert!(matches!(
        workspace_runtime::local_agent_review::agent_run_failed(&unrecorded),
        Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
    ));
}

#[test]
fn failed_author_cleans_author_completed_before_cancellation() {
    run_live_flow_test(|| async {
        failed_author_cancels_concurrent_authors_inner(true, false).await;
        failed_author_cancels_concurrent_authors_inner(true, true).await;
    });
}

#[test]
fn abandoned_author_completion_removes_its_clean_worktree() {
    run_live_flow_test(|| async {
        let round_trip = reviewed_round_trip().await;
        let run_id = AgentRunId::generate().expect("late author ID");
        round_trip
            .services
            .abandon_author_worktrees(&[run_id])
            .await
            .expect("mark failed flow author");
        let request = AgentRunRequest::new(
            run_id,
            round_trip.repository_path.clone(),
            RunKind::Author,
            format!("author:{}:{TITLE}", round_trip.staged.base_oid),
            IsolationClass::MicroVm,
            AgentRunInput::new(
                BoundedText::new(INSTRUCTIONS.to_owned()).expect("author instructions"),
                vec![],
            )
            .expect("author input"),
        )
        .expect("author request");
        round_trip.services.submit(request).await.expect("late author submission");
        tokio::time::timeout(STATE_DEADLINE, async {
            loop {
                let run = round_trip.services.get(run_id).await.expect("late author state");
                if run.state == RunState::Completed
                    && run.disposition == WorktreeDisposition::Removed
                {
                    assert!(
                        !Path::new(run.worktree_path.as_deref().expect("worktree path")).exists()
                    );
                    break;
                }
                tokio::time::sleep(STATE_POLL).await;
            }
        })
        .await
        .expect("late author cleanup deadline");
    });
}

#[test]
fn terminal_recovery_removes_abandoned_author_worktree() {
    run_live_flow_test(|| async {
        let round_trip = reviewed_round_trip().await;
        let run_id = AgentRunId::generate().expect("late author ID");
        *round_trip.stop_failure_run.lock().expect("stop failure run") = Some(run_id);
        round_trip
            .services
            .abandon_author_worktrees(&[run_id])
            .await
            .expect("mark abandoned author");
        let request = AgentRunRequest::new(
            run_id,
            round_trip.repository_path.clone(),
            RunKind::Author,
            format!("author:{}:{TITLE}", round_trip.staged.base_oid),
            IsolationClass::MicroVm,
            AgentRunInput::new(
                BoundedText::new(INSTRUCTIONS.to_owned()).expect("author instructions"),
                vec![],
            )
            .expect("author input"),
        )
        .expect("author request");
        round_trip.services.submit(request).await.expect("author submission");
        tokio::time::timeout(STATE_DEADLINE, async {
            loop {
                let run = round_trip.services.get(run_id).await.expect("author state");
                if run.state == RunState::Completed
                    && run.disposition == WorktreeDisposition::Removed
                {
                    assert_eq!(
                        *round_trip.stop_failure_run.lock().expect("stop failure run"),
                        None
                    );
                    assert!(
                        !Path::new(run.worktree_path.as_deref().expect("worktree path")).exists()
                    );
                    break;
                }
                tokio::time::sleep(STATE_POLL).await;
            }
        })
        .await
        .expect("terminal recovery cleanup deadline");
    });
}

#[test]
fn abandoned_author_cleanup_attempts_later_runs_after_failure() {
    run_live_flow_test(|| async {
        let round_trip = reviewed_round_trip().await;
        assert_eq!(round_trip.author_run_ids.len(), ROUND_TRIP_AUTHOR_RUN_COUNT);
        let first = round_trip.author_run_ids[0];
        let second = round_trip.author_run_ids[1];
        let first_run = round_trip.services.get(first).await.expect("first author");
        let second_run = round_trip.services.get(second).await.expect("second author");
        let first_path = first_run.worktree_path.expect("first worktree");
        let second_path = second_run.worktree_path.expect("second worktree");
        std::fs::write(Path::new(&first_path).join(DIRTY_WORKTREE_FILE), "dirty")
            .expect("dirty first worktree");

        let error = round_trip
            .services
            .abandon_author_worktrees(&[first, second])
            .await
            .expect_err("first worktree removal fails");
        assert!(matches!(error, Error::WorktreeRemoveDirty { .. }));
        assert!(Path::new(&first_path).is_dir());
        assert!(!Path::new(&second_path).exists());
        assert_eq!(
            round_trip.services.get(second).await.expect("removed author").disposition,
            WorktreeDisposition::Removed
        );
    });
}

async fn failed_author_cancels_concurrent_authors_inner(
    complete_second: bool,
    dirty_completed: bool,
) {
    let scratch = tempfile::tempdir().expect("flow scratch");
    let path = scratch.path().join("repository");
    let repository = Repository::init(&path).expect("flow repository");
    std::fs::write(path.join(FILE), BASE_CONTENT).expect("base file");
    let mut index = repository.index().expect("base index");
    index.add_path(Path::new(FILE)).expect("stage base");
    index.write().expect("write base index");
    let tree = repository.find_tree(index.write_tree().expect("base tree ID")).expect("base tree");
    let signature = Signature::now("Flow fixture", "flow@example.test").expect("signature");
    repository.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).expect("base");
    let path = path.canonicalize().expect("canonical repository");
    let repository_path = path.to_str().expect("repository path").to_owned();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("flow store"));
    let leases = Arc::new(
        LeaseService::new(FLOW_AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("flow leases"),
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
    let run_ids = Arc::new(Mutex::new(Vec::new()));
    let stops = Arc::new(AtomicUsize::new(0));
    let release_failure = Arc::new(Notify::new());
    let cancellation_gate = Arc::new(RunGate { reached: Notify::new(), release: Notify::new() });
    let release_third_start = Arc::new(Notify::new());
    let (all_started, mut started) = watch::channel(false);
    let test_runner = Arc::new(FailingConcurrentAuthorRunner {
        all_started,
        release_failure: Arc::clone(&release_failure),
        cancellation_gate: Arc::clone(&cancellation_gate),
        release_third_start: Arc::clone(&release_third_start),
        complete_second,
        run_ids: Arc::clone(&run_ids),
        stops: Arc::clone(&stops),
    });
    let services = Arc::new(
        RunServices::new(
            scope,
            Arc::clone(&store),
            GitScheduler::new(Default::default()).unwrap(),
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )
        .expect("flow run services")
        .with_history_root(scratch.path().to_path_buf())
        .with_runner_for_test(test_runner),
    );
    services.reconcile().await.expect("flow startup reconciliation");
    let mut control_requests = services.control_requests_for_test();
    let runner = LiveFlowRunner::new(Arc::clone(&services), store, None);
    let mut execution = flow_execution::start(
        AgentRunId::generate().expect("flow ID").to_hex(),
        FLOW_DEFINITION_VERSION,
        built_in_definition(),
        FlowPackage {
            repository_path,
            title: TITLE.to_owned(),
            brief: INSTRUCTIONS.to_owned(),
            target_branch: "HEAD".to_owned(),
            plan: Some(FLOW_TASKS.into_iter().map(str::to_owned).collect()),
            multiplan_approval: None,
        },
        FEEDBACK_TIME,
    )
    .expect("flow execution");
    execution.plan = FLOW_TASKS.into_iter().map(str::to_owned).collect();
    let node = execution
        .definition
        .nodes
        .iter()
        .find(|node| node.kind == FlowNodeType::AgentsRun)
        .expect("author node")
        .clone();
    execution.current_node_id = node.id.clone();
    let entry = execution
        .nodes
        .iter_mut()
        .find(|entry| entry.node_id == node.id)
        .expect("author execution");
    entry.attempts = FLOW_AUTHOR_ATTEMPT;
    entry.state = FlowNodeState::Running;
    let (outcome, completed_path) = tokio::time::timeout(FLOW_DEADLINE, async {
        let flow = runner.execute(&node, &mut execution, &UncancelledFlowProgress);
        tokio::pin!(flow);
        let coordinate = async {
            while !*started.borrow_and_update() {
                started.changed().await.expect("all authors started");
            }
            let ids = run_ids.lock().expect("run IDs").clone();
            assert_eq!(ids.len(), FLOW_FAILURE_AUTHOR_COUNT);
            let cancelling_id = ids[FLOW_FAILURE_AUTHOR_COUNT - FIRST_FLOW_AUTHOR_ORDINAL];
            let pending = services.get(cancelling_id).await.expect("starting author state");
            assert_eq!(pending.state, RunState::Preparing);
            let completed_path = if complete_second {
                let completed_id = ids[SECOND_FLOW_AUTHOR_ORDINAL - FIRST_FLOW_AUTHOR_ORDINAL];
                let changes = services.state_notifications_for_test();
                let completed_path = loop {
                    let notified = changes.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    let run = services.get(completed_id).await.expect("completed author state");
                    if run.state == RunState::Completed
                        && run.disposition != WorktreeDisposition::Active
                    {
                        assert_eq!(run.disposition, WorktreeDisposition::CleanRemovable);
                        break run.worktree_path.expect("completed author worktree");
                    }
                    notified.await;
                };
                if dirty_completed {
                    std::fs::write(Path::new(&completed_path).join(DIRTY_WORKTREE_FILE), "dirty")
                        .expect("dirty completed author worktree");
                }
                release_failure.notify_one();
                Some(completed_path)
            } else {
                None
            };
            control_requests
                .wait_for(|requests| requests.contains(&cancelling_id))
                .await
                .expect("stale author cancellation");
            let pending = services.get(cancelling_id).await.expect("blocked author state");
            assert_eq!(pending.state, RunState::Preparing);
            release_third_start.notify_one();
            cancellation_gate.reached.notified().await;
            let cancelling = services.get(cancelling_id).await.expect("cancelling author state");
            assert_eq!(cancelling.state, RunState::Cancelling);
            cancellation_gate.release.notify_one();
            completed_path
        };
        tokio::pin!(coordinate);
        let completed_path = tokio::select! {
            biased;
            _ = &mut flow => panic!("flow returned before concurrent author cancellation"),
            completed_path = &mut coordinate => completed_path,
        };
        (flow.await, completed_path)
    })
    .await
    .expect("flow author deadline");
    let ids = run_ids.lock().expect("run IDs").clone();
    assert_eq!(ids.len(), FLOW_FAILURE_AUTHOR_COUNT);
    let failed_author_id = *ids.first().expect("failed author ID");
    let failed_author = services.get(failed_author_id).await.expect("failed author state");
    assert_eq!(failed_author.state, RunState::Failed);
    match &outcome {
        Ok(result) => panic!("failed author completed the node: {}", result.outcome),
        Err(error) => assert_agent_run_failed(error, &failed_author),
    }
    let completed_run_id = ids[SECOND_FLOW_AUTHOR_ORDINAL - FIRST_FLOW_AUTHOR_ORDINAL];
    let mut failed = 0;
    let mut cancelled = 0;
    let mut completed = 0;
    for id in ids {
        let run = services.get(id).await.expect("author state");
        match run.state {
            RunState::Failed => failed += 1,
            RunState::Cancelled => cancelled += 1,
            RunState::Completed => {
                completed += 1;
                assert_eq!(
                    run.disposition,
                    if dirty_completed {
                        WorktreeDisposition::CleanRemovable
                    } else {
                        WorktreeDisposition::Removed
                    }
                );
            }
            state => panic!("unexpected author state: {state:?}"),
        }
    }
    assert_eq!(failed, FLOW_EXPECTED_FAILED_AUTHORS);
    assert_eq!(completed, usize::from(complete_second));
    assert_eq!(cancelled, FLOW_FAILURE_AUTHOR_COUNT - failed - completed);
    assert_eq!(stops.load(Ordering::SeqCst), cancelled);
    if let Some(completed_path) = completed_path {
        if dirty_completed {
            assert!(Path::new(&completed_path).exists());
            std::fs::remove_file(Path::new(&completed_path).join(DIRTY_WORKTREE_FILE))
                .expect("remove dirty file");
            services
                .abandon_author_worktrees(&[completed_run_id])
                .await
                .expect("remove completed author after failure");
            assert_eq!(
                services.get(completed_run_id).await.expect("removed author").disposition,
                WorktreeDisposition::Removed
            );
        }
        assert!(!Path::new(&completed_path).exists());
    }
}

async fn deliver_three_independent_author_pull_requests() {
    let scratch = tempfile::tempdir().expect("flow scratch");
    let path = scratch.path().join("repository");
    let mut options = RepositoryInitOptions::new();
    options.initial_head("workspace");
    let repository = Repository::init_opts(&path, &options).expect("flow repository");
    std::fs::write(path.join(FILE), BASE_CONTENT).expect("base file");
    let mut index = repository.index().expect("base index");
    index.add_path(Path::new(FILE)).expect("stage base");
    index.write().expect("write base index");
    let tree = repository.find_tree(index.write_tree().expect("base tree ID")).expect("base tree");
    let signature = Signature::now("Flow fixture", "flow@example.test").expect("flow signature");
    let base_oid = repository
        .commit(Some("HEAD"), &signature, &signature, "base", &tree, &[])
        .expect("base commit");
    let base = repository.find_commit(base_oid).expect("base branch commit");
    repository.branch("main", &base, false).expect("target branch");
    let path = path.canonicalize().expect("canonical repository");
    let repository_path = path.to_str().expect("repository path").to_owned();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("flow store"));
    let leases = Arc::new(
        LeaseService::new(FLOW_AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("flow leases"),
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
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let services = Arc::new(
        RunServices::new(
            scope,
            Arc::clone(&store),
            GitScheduler::new(Default::default()).unwrap(),
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )
        .expect("flow run services")
        .with_history_root(scratch.path().to_path_buf())
        .with_runner_for_test(Arc::new(FlowAuthorRunner {
            active,
            peak: Arc::clone(&peak),
            authors_started: Some(Arc::new(Barrier::new(FLOW_TASKS.len()))),
            retry_review: false,
            reviews: Arc::new(AtomicUsize::new(0)),
        })),
    );
    services.reconcile().await.expect("flow startup reconciliation");
    let runner = Arc::new(LiveFlowRunner::new(services, Arc::clone(&store), None));
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    let package = FlowPackage {
        repository_path: repository_path.clone(),
        title: "Three independent changes".to_owned(),
        brief: "Implement and review three independent changes".to_owned(),
        target_branch: "refs/heads/main".to_owned(),
        plan: Some(FLOW_TASKS.into_iter().map(str::to_owned).collect()),
        multiplan_approval: None,
    };
    let review =
        tokio::time::timeout(FLOW_DEADLINE, service.start(built_in_definition().id, 1, package))
            .await
            .expect("flow start deadline")
            .expect("start live flow");
    assert_waiting_review(&review, store.as_ref()).await;
    let authors =
        review.nodes.iter().find(|entry| entry.node_id == "implement").expect("author node");
    assert_eq!(review.plan.len(), FLOW_TASKS.len());
    assert!(!review.plan.is_empty());
    assert_eq!(authors.run_ids().count(), review.plan.len());
    assert_eq!(authors.local_pull_request_ids().count(), review.plan.len());
    assert_eq!(peak.load(Ordering::SeqCst), FLOW_TASKS.len());
    let unique = authors.local_pull_request_ids().collect::<BTreeSet<_>>();
    assert_eq!(unique.len(), authors.local_pull_request_ids().count());
    let common = git_engine::repository_identity(&repository_path).expect("repository identity");
    let common = common.to_str().expect("identity path").to_owned();
    for id in authors.local_pull_request_ids() {
        let id = LocalPullRequestId::parse(id).expect("local pull request ID");
        let OpenLocalPullRequestOutcome::Found(pull_request) =
            open_local_pull_request(&repository_path, &id).expect("open authored pull request")
        else {
            panic!("authored pull request missing");
        };
        assert_eq!(pull_request.state, LocalPullRequestState::Open);
        store
            .record_local_check_run(
                LocalRepositoryIdentity::new(common.clone()),
                SharedLocalPullRequestId::new(id.as_str()),
                LocalCheckRun {
                    head_oid: LocalCommitOid::new(pull_request.head_oid),
                    started_at: FEEDBACK_TIME,
                    finished_at: FEEDBACK_TIME,
                    checks: vec![LocalCheckResult {
                        name: FLOW_CHECK_NAME.to_owned(),
                        status: LocalCheckStatus::Passed,
                        output_excerpt: String::new(),
                    }],
                    verdict: LocalCheckVerdict::Green,
                },
            )
            .await
            .expect("green fixture check");
    }
    let delivery_service =
        FlowService::new(Arc::clone(&store), Arc::new(DeliveryHarnessRunner { live: runner }));
    let delivery = tokio::time::timeout(
        FLOW_DEADLINE,
        delivery_service.approve(review.id.clone(), review.revision),
    )
    .await
    .expect("review approval deadline")
    .expect("approve live review");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
    let completed = tokio::time::timeout(
        FLOW_DEADLINE,
        delivery_service.approve(delivery.id.clone(), delivery.revision),
    )
    .await
    .expect("delivery approval deadline")
    .expect("deliver live flow");
    assert_eq!(completed.state, FlowExecutionState::Completed);
    let delivered = completed
        .nodes
        .iter()
        .find(|entry| entry.node_id == "implement")
        .expect("delivered author node");
    assert_eq!(completed.plan.len(), review.plan.len());
    assert_eq!(delivered.local_pull_request_ids().count(), completed.plan.len());
    assert_eq!(delivered.run_ids().count(), delivered.local_pull_request_ids().count());
    let target = Repository::open(&path).expect("delivered repository");
    let target_tree = target
        .find_reference("refs/heads/main")
        .expect("delivered target")
        .peel_to_tree()
        .expect("delivered tree");
    for (run_id, id) in delivered.run_ids().zip(delivered.local_pull_request_ids()) {
        let file_name = format!("task-{run_id}.txt");
        assert!(target_tree.get_name(&file_name).is_some());
        let id = LocalPullRequestId::parse(id).expect("delivered pull request ID");
        let OpenLocalPullRequestOutcome::Found(pull_request) =
            open_local_pull_request(&repository_path, &id).expect("open delivered pull request")
        else {
            panic!("delivered pull request missing");
        };
        assert_eq!(pull_request.state, LocalPullRequestState::Merged);
    }
}
