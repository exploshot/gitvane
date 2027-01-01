use super::flow_local_tasks::{
    ActiveWorktreeRun, CLEANUP_DIRTY_FILE, CLEANUP_SESSION, apply_transition, queued_record,
    seed_queued_run, seed_queued_run_with_input, seed_worktree, unheld_lease,
};
use super::guest_binding::{PINNED_ACCOUNT, seed_accounts, startable_guest};
use super::*;
use agents::microvm::overlay::ScratchRoot;
use agents::microvm::protocol::{HOST_NONCE_BYTES, MANIFEST_DIGEST_HEX_BYTES};
use agents::microvm::session::{
    GatewayEgressRequest, GatewayFuture, MicroVmRunner, NativeGuestTransport, NativeSessionBackend,
    ResourceLimits, SessionArtifactFiles, SessionArtifacts, SessionGateway, SessionServices,
    SqlSessionRecords, SystemSessionClock,
};
use agents::{RepositoryLeaseFence, RepositoryLeasePermit, RunTransition};
use shared_errors::{MicroVmSessionId, Result, TerminalError};
use shared_types::AgentCli;
use shared_types::account_registry::{AccountId, AccountToolKind};
use shared_types::agent_bus::{BusPrincipalId, MailboxMode};
use shared_types::agent_history::AgentRunQueueWait;
use shared_types::agent_runtime::{
    AgentRun, RunFailure, RunState, WorktreeDisposition, WorktreeId,
};
use shared_types::agent_tooling::CliSessionId;
use shared_types::automatic_review::{AutomaticReviewTask, ReviewPass};
use shared_types::microvm::GuestArchitecture;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdout, Stdio};
use std::time::Duration;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_history::AgentHistoryService;
use workspace_runtime::agent_run_microvm::configured_resource_limits;
use workspace_runtime::agent_runs::{
    MAX_RETAINED_RUN_OUTPUTS, PERSON_LEASE_OWNER, RUN_OUTPUT_ARTIFACT_KIND,
};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_leases::RepositoryLocalLeasePermit;

const OWNER: &str = "guard-run-owner";
const LEASE_CHILD_TEST: &str = "stale_active_frame_does_not_prove_owner_liveness";
const LEASE_CHILD_PATH: &str = "GITVANE_GUARD_LEASE_PATH";
const LEASE_CHILD_RUN: &str = "GITVANE_GUARD_LEASE_RUN";
const LEASE_CHILD_OWNER: &str = "GITVANE_GUARD_LEASE_OWNER";
const LEASE_CHILD_MARKER: &str = "guard-lease-held ";
const WAITING_RESET_MS: i64 = i64::MAX;
const RESTART_GAP: Duration = Duration::from_millis(20);
const UNREAD_RESULT: &str = "result nobody opened";
const ADMISSION_LIMIT: usize = 1;
const ADMISSION_POLLS: usize = 200;
const ADMISSION_POLL_INTERVAL: Duration = Duration::from_millis(50);
const LEASE_HELD_ELSEWHERE_FOR: Duration = Duration::from_millis(2500);
const BACKOFF_STILL_RUNNING: Duration = Duration::from_millis(400);

struct RefusingGateway;

impl SessionGateway for RefusingGateway {
    fn issue(
        &self,
        _session: &MicroVmSessionId,
        _nonce: &[u8],
        _revision: u64,
        _account_id: Option<&AccountId>,
    ) -> Result<Vec<u8>> {
        Err(Error::AgentRun { reason: AgentRunError::Persistence })
    }

    fn revoke(&self, _session: &MicroVmSessionId) -> Result<()> {
        Err(Error::AgentRun { reason: AgentRunError::Persistence })
    }

    fn request(
        &self,
        _session: MicroVmSessionId,
        _nonce: [u8; HOST_NONCE_BYTES],
        _revision: u64,
        _request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        Box::pin(async { Err(Error::AgentRun { reason: AgentRunError::Persistence }) })
    }
}

fn with_guest_runner(fixture: &Fixture) -> RunServices {
    let runner = guest_runner(
        fixture,
        [0; 32],
        configured_resource_limits().expect("resource limits"),
        SessionServices::new(
            Arc::new(NativeSessionBackend),
            Arc::new(SqlSessionRecords::new(Arc::clone(&fixture.store))),
            Arc::new(RefusingGateway),
            Arc::new(NativeGuestTransport::new()),
            Arc::new(SystemSessionClock),
        ),
    );
    fixture.services.clone().with_micro_vm_runner(Arc::new(runner))
}

pub(super) fn guest_runner(
    fixture: &Fixture,
    base_disk_sha256: [u8; 32],
    limits: ResourceLimits,
    sessions: SessionServices,
) -> MicroVmRunner {
    let root = fixture._scratch.path().canonicalize().expect("scratch root");
    let artifacts = SessionArtifacts::new(
        SessionArtifactFiles {
            manifest: root.join("manifest"),
            manifest_bytes: 1,
            kernel: root.join("kernel"),
            kernel_sha256: [0; 32],
            kernel_bytes: 1,
            base_disk: root.join("base"),
            base_disk_sha256,
            base_disk_bytes: 1,
        },
        None,
        root.clone(),
    )
    .expect("session artifacts");
    MicroVmRunner::new(
        GuestArchitecture::X86_64,
        "0".repeat(MANIFEST_DIGEST_HEX_BYTES),
        artifacts,
        ScratchRoot::new(root).expect("scratch root"),
        limits,
        1,
        sessions,
    )
    .expect("micro VM runner")
}

fn hold_run_lease(
    scope: &Arc<RepositoryScope>,
    path: &std::path::Path,
    run_id: AgentRunId,
) -> RepositoryLocalLeasePermit {
    hold_run_lease_as(scope, path, run_id, OWNER)
}

pub(super) fn hold_run_lease_as(
    scope: &Arc<RepositoryScope>,
    path: &std::path::Path,
    run_id: AgentRunId,
    owner: &str,
) -> RepositoryLocalLeasePermit {
    let admission = Arc::new(scope.admit(path).expect("admission"));
    let worktree = engine_git::agent_worktree_path(path.to_str().expect("UTF-8 path"), run_id)
        .expect("run worktree path");
    let leases = Arc::new(
        LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("lease service"),
    );
    LeaseMutationAdmission::new(Arc::clone(scope), leases)
        .acquire_run_lease(admission, owner, TASK_REF, &worktree)
        .expect("run lease")
}

fn prepare(lease_id: &str, fence: u64) -> RunTransition {
    RunTransition::Prepare {
        lease_id: lease_id.to_owned(),
        fence: RepositoryLeaseFence::new(fence).expect("lease fence"),
        owner_instance_id: OWNER.to_owned(),
    }
}

fn prepare_under(permit: &RepositoryLocalLeasePermit) -> RunTransition {
    let record = permit.grant().record();
    prepare(&record.holder().lease_id().to_hex(), record.fence().get())
}

fn released_lease(fixture: &Fixture, run_id: AgentRunId) -> RunTransition {
    let permit = hold_run_lease(&fixture.scope, &fixture.path, run_id);
    let transition = prepare_under(&permit);
    permit.release().expect("released run lease");
    transition
}

fn hold_lease_until_killed(path: PathBuf) {
    let run_id = AgentRunId::try_from(std::env::var(LEASE_CHILD_RUN).expect("child run ID"))
        .expect("run ID");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let owner = std::env::var(LEASE_CHILD_OWNER).expect("child lease owner");
    let permit = hold_run_lease_as(&scope, &path, run_id, &owner);
    let record = permit.grant().record();
    println!(
        "\n{LEASE_CHILD_MARKER}{} {}",
        record.holder().lease_id().to_hex(),
        record.fence().get()
    );
    std::io::stdout().flush().expect("published lease");
    std::io::stdin().read_line(&mut String::new()).expect("parent pipe");
}

fn spawn_lease_holder(fixture: &Fixture, run_id: AgentRunId) -> (Child, RunTransition) {
    spawn_lease_holder_as(fixture, run_id, OWNER)
}

fn spawn_lease_holder_as(
    fixture: &Fixture,
    run_id: AgentRunId,
    owner: &str,
) -> (Child, RunTransition) {
    let mut child = git_fixtures::test_process(&git_fixtures::sibling_test(LEASE_CHILD_TEST))
        .arg("--nocapture")
        .env(LEASE_CHILD_PATH, &fixture.path)
        .env(LEASE_CHILD_RUN, run_id.to_hex())
        .env(LEASE_CHILD_OWNER, owner)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("lease holder");
    let output = child.stdout.take().expect("child output");
    (child, published_lease(output))
}

fn published_lease(output: ChildStdout) -> RunTransition {
    let mut output = BufReader::new(output);
    let mut line = String::new();
    loop {
        line.clear();
        assert_ne!(output.read_line(&mut line).expect("child line"), 0, "child held no lease");
        if let Some(identity) = line.trim().strip_prefix(LEASE_CHILD_MARKER) {
            let (lease_id, fence) = identity.split_once(' ').expect("lease identity");
            return prepare(lease_id, fence.parse().expect("fence"));
        }
    }
}

fn kill(mut child: Child) {
    child.kill().expect("killed lease holder");
    assert!(!child.wait().expect("reaped lease holder").success());
}

fn repository_path(fixture: &Fixture) -> &str {
    fixture.path.to_str().expect("UTF-8 repository")
}

async fn queued_run(fixture: &Fixture) -> store::AgentRunRecord {
    seed_queued_run(fixture, repository_path(fixture), RunKind::LocalTask, TASK_REF).await
}

async fn started_run(fixture: &Fixture) -> ActiveWorktreeRun {
    let queued = queued_run(fixture).await;
    start(fixture, &queued, &unheld_lease()).await
}

async fn start(
    fixture: &Fixture,
    queued: &store::AgentRunRecord,
    lease: &RunTransition,
) -> ActiveWorktreeRun {
    let ActiveWorktreeRun { record, checkout } =
        seed_worktree(fixture, repository_path(fixture), queued, lease).await;
    let started = RunTransition::Started(IsolationClass::MicroVm);
    let record = apply_transition(&fixture.store, &record, &started).await;
    ActiveWorktreeRun { record, checkout }
}

async fn waiting_run(fixture: &Fixture) -> store::AgentRunRecord {
    let running = started_run(fixture).await.record;
    let wait = RunTransition::WaitForAccount {
        reset_at_ms: WAITING_RESET_MS,
        session_id: CliSessionId::new(CLEANUP_SESSION.to_owned()).expect("session ID"),
    };
    apply_transition(&fixture.store, &running, &wait).await
}

pub(super) async fn stored(fixture: &Fixture, run_id: AgentRunId) -> store::AgentRunRecord {
    fixture.store.get_agent_run(run_id).await.expect("stored run")
}

async fn assert_blocked_as_changed(fixture: &Fixture, run_id: AgentRunId) {
    let report = with_guest_runner(fixture).reconcile().await.expect("reconciliation");
    assert_eq!((report.examined, report.blocked), (1, 1));
    let blocked = stored(fixture, run_id).await.run;
    assert_eq!(blocked.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.failure, Some(RunFailure::WorktreeChanged));
}

async fn assert_ended(
    fixture: &Fixture,
    run_id: AgentRunId,
    failure: RunFailure,
) -> store::AgentRunRecord {
    let settled = stored(fixture, run_id).await;
    assert_eq!(settled.run.state, RunState::Failed);
    assert_eq!(settled.run.failure, Some(failure));
    assert_eq!(settled.run.disposition, WorktreeDisposition::RetainedUnknown);
    settled
}

#[tokio::test]
async fn exact_orphan_identity_is_recovered_and_dirty_worktree_retained() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    apply_transition(&fixture.store, &queued, &released_lease(&fixture, run_id)).await;
    let worktree_id = WorktreeId::generate().expect("worktree ID");
    let orphan = engine_git::create_agent_worktree(repository_path(&fixture), run_id, worktree_id)
        .expect("orphan worktree");
    let artifact = orphan.canonical_path.join(CLEANUP_DIRTY_FILE);
    std::fs::write(&artifact, CLEANUP_DIRTY_FILE).expect("dirty artifact");
    let report = with_guest_runner(&fixture).reconcile().await.expect("recovered orphan");
    assert_eq!((report.examined, report.settled), (1, 3));
    let settled = assert_ended(&fixture, run_id, RunFailure::AppClosed).await;
    assert_eq!(settled.run.worktree_id, Some(worktree_id));
    assert_eq!(settled.worktree_admin_identity, Some(orphan.admin_identity));
    assert!(artifact.exists());
}

#[tokio::test]
async fn an_orphan_that_is_no_longer_a_repository_does_not_stop_reconciliation() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    apply_transition(&fixture.store, &queued, &released_lease(&fixture, run_id)).await;
    let worktree_id = WorktreeId::generate().expect("worktree ID");
    let orphan = engine_git::create_agent_worktree(repository_path(&fixture), run_id, worktree_id)
        .expect("orphan worktree");
    let elsewhere = tempfile::tempdir().expect("plain folder");
    let pointer = format!("gitdir: {}\n", elsewhere.path().display());
    std::fs::write(orphan.canonical_path.join(".git"), pointer).expect("broken pointer");

    assert_blocked_as_changed(&fixture, run_id).await;
}

#[tokio::test]
async fn a_run_cancelled_before_its_worktree_was_adopted_keeps_it_listed() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    let lease = released_lease(&fixture, run_id);
    let prepared = apply_transition(&fixture.store, &queued, &lease).await;
    let worktree_id = WorktreeId::generate().expect("worktree ID");
    engine_git::create_agent_worktree(repository_path(&fixture), run_id, worktree_id)
        .expect("orphan worktree");
    let cancelling =
        apply_transition(&fixture.store, &prepared, &RunTransition::CancelRequested).await;
    let cancelled = RunTransition::confirmed_cancellation(&cancelling.run);
    apply_transition(&fixture.store, &cancelling, &cancelled).await;

    let kept = fixture
        .services
        .kept_worktrees(repository_path(&fixture).to_owned())
        .await
        .expect("kept worktrees");

    assert!(kept.iter().any(|row| row.run_id == run_id), "{kept:?}");
}

#[tokio::test]
async fn the_clean_worktree_of_a_lost_automatic_review_is_removed() {
    let fixture = fixture().await;
    let task = AutomaticReviewTask {
        pass: ReviewPass::Find,
        base_oid: "1".repeat(40),
        head_oid: "2".repeat(40),
    };
    let path = repository_path(&fixture);
    let queued = seed_queued_run(&fixture, path, RunKind::Reviewer, &task.task_ref()).await;
    let run_id = queued.run.run_id;
    apply_transition(&fixture.store, &queued, &released_lease(&fixture, run_id)).await;
    let worktree_id = WorktreeId::generate().expect("worktree ID");
    let orphan =
        engine_git::create_agent_worktree(path, run_id, worktree_id).expect("orphan worktree");
    assert!(orphan.canonical_path.exists());
    with_guest_runner(&fixture).reconcile().await.expect("recovered orphan");
    let settled = stored(&fixture, run_id).await;
    assert_eq!(settled.run.state, RunState::Failed);
    assert_eq!(settled.run.disposition, WorktreeDisposition::Removed);
    assert!(!orphan.canonical_path.exists());
}

#[tokio::test]
async fn reused_worktree_path_never_reattaches_old_run() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    let lease = released_lease(&fixture, run_id);
    let ActiveWorktreeRun { record, checkout } = start(&fixture, &queued, &lease).await;
    std::fs::remove_dir_all(&checkout).expect("old checkout removed");
    let repository = git2::Repository::open(&fixture.path).expect("repository");
    let admin = record.worktree_admin_identity.as_deref().expect("admin identity");
    repository.find_worktree(admin).expect("worktree").prune(None).expect("pruned registration");
    std::fs::remove_dir_all(checkout.parent().expect("run directory")).expect("run directory");
    let worktree_id = WorktreeId::generate().expect("worktree ID");
    let replacement =
        engine_git::create_agent_worktree(repository_path(&fixture), run_id, worktree_id)
            .expect("replacement worktree");
    assert_eq!(replacement.canonical_path, checkout);
    assert_ne!(record.run.worktree_id, Some(worktree_id));
    assert_blocked_as_changed(&fixture, run_id).await;
    assert_eq!(stored(&fixture, run_id).await.run.worktree_id, record.run.worktree_id);
    assert!(checkout.exists());
}

#[tokio::test]
async fn startup_reconciliation_retains_vanished_worktree_as_typed_unavailable() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    let lease = released_lease(&fixture, run_id);
    let ActiveWorktreeRun { checkout, .. } = start(&fixture, &queued, &lease).await;
    std::fs::remove_dir_all(checkout).expect("vanished worktree");
    assert_blocked_as_changed(&fixture, run_id).await;
}

#[tokio::test]
async fn missing_repository_blocks_recovery_with_typed_unavailable_state() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    apply_transition(&fixture.store, &queued, &released_lease(&fixture, run_id)).await;
    std::fs::remove_dir_all(&fixture.path).expect("removed repository");
    assert_blocked_as_changed(&fixture, run_id).await;
}

#[tokio::test]
async fn queued_retry_cancel_retains_existing_worktree() {
    let fixture = fixture().await;
    let ActiveWorktreeRun { record, checkout } = started_run(&fixture).await;
    let retry = RunTransition::RetryAfterLimit { session_id: None };
    let queued = apply_transition(&fixture.store, &record, &retry).await.run;
    assert_eq!(queued.state, RunState::Queued);
    let cancelled =
        fixture.services.cancel(queued.run_id, queued.revision).await.expect("cancelled retry");
    assert_eq!(cancelled.state, RunState::Cancelled);
    assert_eq!(cancelled.disposition, WorktreeDisposition::RetainedUnknown);
    assert!(checkout.join(CLEANUP_DIRTY_FILE).exists());
}

#[tokio::test]
async fn queued_cancel_refuses_revoked_repository_without_transition() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run = &queued.run;
    let identity = repository_identity_from_directory(&fixture.path).expect("repository identity");
    assert!(fixture.scope.remove_repository_grant(identity.as_str()).expect("revoked grant"));
    assert!(matches!(
        fixture.services.cancel(run.run_id, run.revision).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert_eq!(stored(&fixture, run.run_id).await.run, queued.run);
}

#[tokio::test]
async fn a_run_waiting_in_another_app_can_be_cancelled() {
    let fixture = fixture().await;
    let waiting = waiting_run(&fixture).await.run;
    let owner = format!("agent-queued-{}", waiting.run_id);
    let held = hold_run_lease_as(&fixture.scope, &fixture.path, waiting.run_id, &owner);

    let cancelled = fixture.services.cancel(waiting.run_id, waiting.revision).await;

    let cancelled = cancelled.expect("cancelled run");
    assert_eq!(cancelled.state, RunState::Cancelled);
    assert_eq!(cancelled.disposition, WorktreeDisposition::RetainedUnknown);
    held.release().expect("released worktree lease");
}

#[tokio::test]
async fn waiting_run_cancellation_respects_its_worktree_lease() {
    let fixture = fixture().await;
    let waiting = waiting_run(&fixture).await.run;
    let held = hold_run_lease(&fixture.scope, &fixture.path, waiting.run_id);
    assert!(matches!(
        fixture.services.cancel(waiting.run_id, waiting.revision).await,
        Err(Error::AgentRun { reason: AgentRunError::LeaseOccupied { .. } })
    ));
    assert_eq!(stored(&fixture, waiting.run_id).await.run, waiting);
    held.release().expect("released worktree lease");
    let cancelled = fixture.services.cancel(waiting.run_id, waiting.revision).await;
    assert_eq!(cancelled.expect("cancelled run").state, RunState::Cancelled);
}

#[tokio::test]
async fn cancel_while_waiting_releases_the_worktree_lease_and_owner() {
    let fixture = fixture().await;
    let waiting = waiting_run(&fixture).await.run;
    let cancelled = fixture
        .services
        .cancel(waiting.run_id, waiting.revision)
        .await
        .expect("cancelled waiting run");
    assert_eq!(cancelled.state, RunState::Cancelled);
    assert_eq!(cancelled.waiting_reset_at_ms, None);
    let record = stored(&fixture, waiting.run_id).await;
    assert!(record.resume_session_id.is_none() && record.owner_instance_id.is_none());
    hold_run_lease(&fixture.scope, &fixture.path, waiting.run_id)
        .release()
        .expect("free worktree lease");
}

#[tokio::test]
async fn active_control_refuses_unverified_owner_fence_without_mutation() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let prepared = apply_transition(&fixture.store, &queued, &unheld_lease()).await.run;
    assert!(matches!(
        fixture.services.cancel(prepared.run_id, prepared.revision).await,
        Err(Error::AgentRun { reason: AgentRunError::LeaseFenced { .. } })
    ));
    assert_eq!(stored(&fixture, prepared.run_id).await.run, prepared);
}

#[tokio::test]
async fn stale_active_frame_does_not_prove_owner_liveness() {
    if let Some(path) = std::env::var_os(LEASE_CHILD_PATH) {
        return hold_lease_until_killed(PathBuf::from(path));
    }
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    let (holder, lease) = spawn_lease_holder(&fixture, run_id);
    apply_transition(&fixture.store, &queued, &lease).await;
    let live = fixture.services.reconcile().await.expect("reconciled live owner");
    assert_eq!((live.examined, live.settled, live.blocked), (1, 0, 0));
    kill(holder);
    let stale = fixture.services.reconcile().await.expect("reconciled stale frame");
    assert_eq!((stale.examined, stale.blocked), (1, 1));
    assert_eq!(stored(&fixture, run_id).await.run.state, RunState::RecoveryBlocked);
}

#[tokio::test]
async fn a_run_whose_lease_holder_was_killed_settles_after_restart() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    let (holder, lease) = spawn_lease_holder(&fixture, run_id);
    let ActiveWorktreeRun { checkout, .. } = start(&fixture, &queued, &lease).await;
    kill(holder);
    let last_sign = stored(&fixture, run_id).await.run.updated_at_ms;
    std::thread::sleep(RESTART_GAP);
    let report = with_guest_runner(&fixture).reconcile().await.expect("restart reconciliation");
    assert_eq!((report.examined, report.settled), (1, 2));
    let ended = assert_ended(&fixture, run_id, RunFailure::AppClosed).await;
    assert_eq!((ended.run.updated_at_ms, ended.ended_at_ms), (last_sign, Some(last_sign)));
    assert!(checkout.join(CLEANUP_DIRTY_FILE).exists());
}

#[tokio::test]
async fn a_run_left_preparing_by_a_closed_app_is_ended_when_the_next_app_lists_it() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    let lease = released_lease(&fixture, run_id);
    let ActiveWorktreeRun { checkout, .. } =
        seed_worktree(&fixture, repository_path(&fixture), &queued, &lease).await;
    let staged = checkout.join(".gitvane-microvm-stage-left");
    let nonce = checkout.join(engine_git::MICROVM_MOUNT_NONCE_FILE);
    std::fs::create_dir(&staged).expect("staged directory");
    std::fs::write(&nonce, b"nonce").expect("mount nonce");
    let unreadable = queued_run(&fixture).await;
    let lease = released_lease(&fixture, unreadable.run.run_id);
    let unreadable =
        seed_worktree(&fixture, repository_path(&fixture), &unreadable, &lease).await.record;
    let control = format!("gitvane-lease-run-{}-control", unreadable.run.run_id.to_hex());
    std::fs::write(fixture.path.join(".git").join(control), b"damaged").expect("damaged control");

    let restarted = with_guest_runner(&fixture).with_owned_command_runs();
    let overview = restarted.overview(None).await.expect("listed runs");

    assert_eq!(overview.runs.len(), 2);
    assert_eq!(stored(&fixture, unreadable.run.run_id).await.run, unreadable.run);
    assert_ended(&fixture, run_id, RunFailure::AppClosed).await;
    assert!(!staged.exists() && !nonce.exists());
    assert!(checkout.join(CLEANUP_DIRTY_FILE).exists());
}

#[tokio::test]
async fn a_cancelled_run_without_an_owner_ends_as_cancelled() {
    for pausing in [false, true] {
        let fixture = fixture().await;
        let queued = queued_run(&fixture).await;
        let lease = released_lease(&fixture, queued.run.run_id);
        let ActiveWorktreeRun { mut record, .. } =
            seed_worktree(&fixture, repository_path(&fixture), &queued, &lease).await;
        if pausing {
            let started = RunTransition::Started(IsolationClass::MicroVm);
            record = apply_transition(&fixture.store, &record, &started).await;
            let pause = RunTransition::PauseRequested;
            record = apply_transition(&fixture.store, &record, &pause).await;
        }

        let restarted = with_guest_runner(&fixture).with_owned_command_runs();
        let cancelled =
            restarted.cancel(record.run.run_id, record.run.revision).await.expect("cancelled run");

        assert_eq!(cancelled.state, RunState::Cancelled);
        assert_eq!(cancelled.failure, None);
    }
}

#[tokio::test]
async fn lost_handle_with_dead_runner_settles_after_fence() {
    let fixture = fixture().await;
    let services = with_guest_runner(&fixture);
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    let held = hold_run_lease(&fixture.scope, &fixture.path, run_id);
    let fence = held.grant().record().fence().get();
    start(&fixture, &queued, &prepare_under(&held)).await;
    let report = services.reconcile().await.expect("reconciled lost handle");
    assert_eq!((report.examined, report.blocked), (1, 1));
    let blocked = stored(&fixture, run_id).await.run;
    assert_eq!(blocked.failure, Some(RunFailure::StopUnconfirmed));
    held.release().expect("released owner lease");
    services.reconcile().await.expect("reconciled released owner");
    assert_ended(&fixture, run_id, RunFailure::RunnerLost).await;
    let successor = hold_run_lease(&fixture.scope, &fixture.path, run_id);
    assert!(successor.grant().record().fence().get() > fence);
}

#[tokio::test]
async fn a_run_without_a_chosen_model_starts_for_claude_code_and_codex() {
    let fixture = live_fixture().await;
    let services = with_guest_runner(&fixture);
    let path = fixture.path.to_str().expect("UTF-8 repository");
    for cli in [AgentCli::ClaudeCode, AgentCli::Codex] {
        let instructions = BoundedText::new("task".to_owned()).expect("instructions");
        let input =
            AgentRunInput::new(instructions, Vec::new()).expect("input").with_selected_cli(cli);
        assert_eq!(
            services
                .effective_isolation_for(RunKind::LocalTask, Some(&input), path)
                .expect("admitted without a model"),
            IsolationClass::MicroVm
        );
    }
    let preflight = services
        .flow_isolation_preflight(&workspace_runtime::flows::built_in_definition(), path)
        .expect("isolation preflight");
    assert_eq!(preflight.refusal, None);
}

#[tokio::test]
async fn mailbox_mode_write_refuses_revoked_repository_without_change() {
    let fixture = fixture().await;
    let run_id = started_run(&fixture).await.record.run.run_id;
    let fence = stored(&fixture, run_id).await.lease_fence.expect("run fence");
    let bus = BusService::new(fixture.store.bus().expect("bus store"));
    bus.register_gui_human().await.expect("human principal");
    let bound = bus.bind_run(run_id, fence).await.expect("bound run");
    let principal = BusPrincipalId(bound.principal_id);
    fixture
        .services
        .set_run_bus_mailbox_mode(bus.clone(), run_id, principal.clone(), MailboxMode::Hold)
        .await
        .expect("granted mode write");
    let before = bus.run_mailboxes(run_id).await.expect("mailboxes");
    assert!(
        before.iter().any(|mailbox| {
            mailbox.principal_id == principal && mailbox.mode == MailboxMode::Hold
        })
    );
    let identity = repository_identity_from_directory(&fixture.path).expect("repository identity");
    assert!(fixture.scope.remove_repository_grant(identity.as_str()).expect("revoked grant"));
    assert!(matches!(
        fixture
            .services
            .set_run_bus_mailbox_mode(bus.clone(), run_id, principal, MailboxMode::Accept)
            .await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert_eq!(bus.run_mailboxes(run_id).await.expect("unchanged mailboxes"), before);
}

#[tokio::test]
async fn a_finished_run_without_its_folder_still_reads_its_messages() {
    let fixture = fixture().await;
    let ActiveWorktreeRun { record, checkout } = started_run(&fixture).await;
    let run_id = record.run.run_id;
    let bus = BusService::new(fixture.store.bus().expect("bus store"));
    bus.register_gui_human().await.expect("human principal");
    std::fs::remove_dir_all(checkout).expect("vanished worktree");
    assert!(matches!(
        fixture.services.get_run_bus_mailboxes(bus.clone(), run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } })
    ));
    let failed = RunTransition::Failed(RunFailure::AppClosed);
    apply_transition(&fixture.store, &record, &failed).await;
    fixture.services.get_run_bus_mailboxes(bus, run_id).await.expect("stored messages");
}

#[tokio::test]
async fn an_unreadable_kept_worktree_is_still_listed_with_its_reason() {
    let fixture = fixture().await;
    let ActiveWorktreeRun { record, checkout } = started_run(&fixture).await;
    let record = apply_transition(&fixture.store, &record, &RunTransition::Completed).await;
    let retain = RunTransition::Cleanup(WorktreeDisposition::RetainedDirty);
    apply_transition(&fixture.store, &record, &retain).await;
    let repository = git2::Repository::open(&checkout).expect("worktree repository");
    std::fs::write(repository.path().join("index"), "broken").expect("damaged index");

    let kept = fixture
        .services
        .kept_worktrees(repository_path(&fixture).to_owned())
        .await
        .expect("kept worktrees");

    assert_eq!(kept.len(), 1);
    assert!(kept.iter().all(|row| row.holds.is_err()), "{kept:?}");
}

#[tokio::test]
async fn a_kept_worktree_in_use_is_not_discarded() {
    let fixture = fixture().await;
    let ActiveWorktreeRun { record, checkout } = started_run(&fixture).await;

    let refused = fixture.services.discard_kept_worktree(record.run.run_id).await;

    assert!(matches!(refused, Err(Error::WorktreeRemoveLocked { .. })), "{refused:?}");
    assert!(checkout.exists());
}

#[tokio::test]
async fn only_a_worktree_with_nothing_of_its_own_is_discarded() {
    let fixture = fixture().await;
    let ActiveWorktreeRun { record, checkout } = started_run(&fixture).await;
    let record = apply_transition(&fixture.store, &record, &RunTransition::Completed).await;
    let retain = RunTransition::Cleanup(WorktreeDisposition::RetainedDirty);
    let record = apply_transition(&fixture.store, &record, &retain).await;
    let run_id = record.run.run_id;

    let refused = fixture.services.discard_kept_worktree(run_id).await;
    assert!(matches!(refused, Err(Error::WorktreeRemoveDirty { .. })), "{refused:?}");
    assert!(checkout.join(CLEANUP_DIRTY_FILE).exists());

    std::fs::remove_file(checkout.join(CLEANUP_DIRTY_FILE)).expect("clean worktree");
    let repository = git2::Repository::open(&checkout).expect("worktree repository");
    let base = repository.head().and_then(|head| head.peel_to_commit()).expect("base commit");
    let author = git2::Signature::now("Agent", "agent@example.invalid").expect("signature");
    let tree = base.tree().expect("base tree");
    let made = repository
        .commit(Some("HEAD"), &author, &author, "agent commit", &tree, &[&base])
        .expect("commit only in the worktree");
    let refused = fixture.services.discard_kept_worktree(run_id).await;
    assert!(matches!(refused, Err(Error::WorktreeRemoveDirty { .. })), "{refused:?}");

    let made = repository.find_commit(made).expect("agent commit");
    repository.branch("kept-by-a-person", &made, false).expect("holding branch");
    let run = fixture.services.discard_kept_worktree(run_id).await.expect("discarded");
    assert_eq!(run.disposition, WorktreeDisposition::Removed);
    assert!(!checkout.exists());
}

#[tokio::test]
async fn a_resume_over_the_wire_is_answered_before_the_run_starts() {
    let launch = RunLaunchConfig::default().with_installed_guest_image();
    let fixture = fixture_with_launch(launch).await;
    let account = (PINNED_ACCOUNT, PINNED_ACCOUNT);
    seed_accounts(&fixture, AccountToolKind::ClaudeCode, &[account]);
    let services = with_guest_runner(&fixture);
    let instructions = BoundedText::new("task".to_owned()).expect("instructions");
    let input = AgentRunInput::new(instructions, Vec::new())
        .expect("input")
        .with_selected_cli(AgentCli::ClaudeCode);
    let path = repository_path(&fixture);
    let kind = RunKind::LocalTask;
    let queued = seed_queued_run_with_input(&fixture, path, kind, TASK_REF, Some(input)).await;
    let active = seed_worktree(&fixture, path, &queued, &unheld_lease()).await.record;
    let started = RunTransition::Started(IsolationClass::MicroVm);
    let running = apply_transition(&fixture.store, &active, &started).await;
    let session_id = CliSessionId::new(CLEANUP_SESSION.to_owned()).expect("session ID");
    let idle =
        apply_transition(&fixture.store, &running, &RunTransition::Idle { session_id }).await;

    let accepted = services
        .resume_external_admitted(idle.run.run_id, idle.run.revision)
        .await
        .expect("accepted resume");

    assert_eq!(accepted.state, RunState::Queued);
}

async fn dispatchable_run(fixture: &Fixture) -> store::AgentRunRecord {
    let instructions = BoundedText::new("task".to_owned()).expect("instructions");
    let input = AgentRunInput::new(instructions, Vec::new())
        .expect("input")
        .with_selected_cli(AgentCli::ClaudeCode);
    let path = repository_path(fixture);
    seed_queued_run_with_input(fixture, path, RunKind::LocalTask, TASK_REF, Some(input)).await
}

async fn was_admitted(fixture: &Fixture, run_id: AgentRunId) -> bool {
    for _ in 0..ADMISSION_POLLS {
        let detail = fixture
            .store
            .get_agent_run_detail(run_id, None, None, store::AGENT_RUN_PAGE_LIMIT)
            .await
            .expect("run detail");
        if detail.steps.iter().any(|step| step.run_state == RunState::Preparing) {
            return true;
        }
        tokio::time::sleep(ADMISSION_POLL_INTERVAL).await;
    }
    false
}

async fn idle_run_with_unread_result(fixture: &Fixture) -> AgentRunId {
    let queued = queued_run(fixture).await;
    let run_id = queued.run.run_id;
    let now = queued.run.updated_at_ms;
    let (preparing, step) =
        agents::apply_run_transition(&queued, &unheld_lease(), now).expect("admission");
    fixture
        .store
        .transition_agent_run_admitting(
            run_id,
            queued.run.revision,
            preparing.clone(),
            step,
            ADMISSION_LIMIT,
        )
        .await
        .expect("admitted run");
    let worktree_id = WorktreeId::generate().expect("worktree id");
    let identity = engine_git::create_agent_worktree(repository_path(fixture), run_id, worktree_id)
        .expect("agent worktree");
    let created = RunTransition::WorktreeCreated(identity);
    let active = apply_transition(&fixture.store, &preparing, &created).await;
    let started = RunTransition::Started(IsolationClass::MicroVm);
    let running = apply_transition(&fixture.store, &active, &started).await;
    let session_id = CliSessionId::new(CLEANUP_SESSION.to_owned()).expect("session ID");
    let idle =
        apply_transition(&fixture.store, &running, &RunTransition::Idle { session_id }).await;
    AgentHistoryService::new(Arc::clone(&fixture.store), fixture._scratch.path().to_path_buf())
        .record_artifact(
            run_id,
            None,
            format!("{RUN_OUTPUT_ARTIFACT_KIND}-{}", idle.run.attempt.value()),
            UNREAD_RESULT.as_bytes().to_vec(),
            now,
        )
        .await
        .expect("stored result");
    run_id
}

#[tokio::test]
async fn finishing_an_idle_run_completes_it() {
    let (fixture, services) = startable_guest().await;
    let run_id = idle_run_with_unread_result(&fixture).await;
    let idle = stored(&fixture, run_id).await.run;

    let finished = services.finish(run_id, idle.revision).await.expect("finished run");

    assert_eq!(finished.state, RunState::Completed);
    assert_eq!(stored(&fixture, run_id).await.run.state, RunState::Completed);
}

#[tokio::test]
async fn idle_runs_with_unread_results_never_keep_a_new_run_waiting() {
    let (fixture, services) = startable_guest().await;
    let mut idle = Vec::new();
    for _ in 0..=MAX_RETAINED_RUN_OUTPUTS {
        idle.push(idle_run_with_unread_result(&fixture).await);
    }
    assert!(idle.len() > MAX_RETAINED_RUN_OUTPUTS);
    let run_id = dispatchable_run(&fixture).await.run.run_id;
    services.reconcile().await.expect("queue started");
    assert!(was_admitted(&fixture, run_id).await);
    let first = services.read_validated_output(idle[0]).await.expect("first result");
    assert!(first.text().as_str().contains(UNREAD_RESULT));
}

#[tokio::test]
async fn a_run_another_process_is_starting_is_tried_again_only_after_a_growing_delay() {
    let (fixture, services) = startable_guest().await;
    let queued = dispatchable_run(&fixture).await;
    let run_id = queued.run.run_id;
    let owner = format!("agent-run-{run_id}");
    let held = hold_run_lease_as(&fixture.scope, &fixture.path, run_id, &owner);
    services.reconcile().await.expect("queue started");
    tokio::time::sleep(LEASE_HELD_ELSEWHERE_FOR).await;
    held.release().expect("released run lease");
    tokio::time::sleep(BACKOFF_STILL_RUNNING).await;
    assert_eq!(stored(&fixture, run_id).await.run, queued.run);
    assert!(was_admitted(&fixture, run_id).await);
}

#[tokio::test]
async fn a_queued_run_says_that_another_run_holds_its_repository() {
    let fixture = fixture().await;
    let holder = queued_run(&fixture).await;
    let holder = apply_transition(&fixture.store, &holder, &unheld_lease()).await;
    let waiting = queued_run(&fixture).await;
    let detail = fixture
        .services
        .detail(waiting.run.run_id, None, None, store::AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("run detail");
    assert_eq!(detail.queue_wait, Some(AgentRunQueueWait::RepositoryBusy));
    assert_eq!(detail.repository_conflict_run_id, Some(holder.run.run_id));
}

fn second_services(fixture: &Fixture) -> RunServices {
    RunServices::new(
        Arc::clone(&fixture.scope),
        Arc::clone(&fixture.store),
        GitScheduler::new(Default::default()).expect("scheduler"),
        Arc::new(
            LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("lease service"),
        ),
        DEFAULT_RUN_CAPACITY,
        RunLaunchConfig::default(),
    )
    .expect("second run services")
}

async fn paused_host_run(fixture: &Fixture) -> store::AgentRunRecord {
    let mut queued =
        queued_record(fixture, repository_path(fixture), RunKind::LocalTask, TASK_REF, None);
    queued.run.required_isolation = IsolationClass::Host;
    fixture.store.insert_agent_run(queued.clone()).await.expect("queued host run");
    let ActiveWorktreeRun { mut record, .. } =
        seed_worktree(fixture, repository_path(fixture), &queued, &unheld_lease()).await;
    for transition in [
        RunTransition::Started(IsolationClass::Host),
        RunTransition::PauseRequested,
        RunTransition::Paused,
    ] {
        record = apply_transition(&fixture.store, &record, &transition).await;
    }
    record
}

async fn assert_resume_refused_for_a_person(services: &RunServices, run: &AgentRun) {
    let refused = services.resume(run.run_id, run.revision).await;
    assert!(
        matches!(refused, Err(Error::Terminal { reason: TerminalError::TakenOver })),
        "{refused:?}"
    );
}

async fn assert_resume_passes_the_hold(services: &RunServices, run: &AgentRun) {
    let passed = services.resume(run.run_id, run.revision).await;
    assert!(
        matches!(passed, Err(Error::AgentRun { reason: AgentRunError::InputUnavailable { .. } })),
        "{passed:?}"
    );
}

#[tokio::test]
async fn a_taken_over_run_is_not_resumed_until_it_is_given_back() {
    let fixture = fixture().await;
    let paused = paused_host_run(&fixture).await.run;
    let other = second_services(&fixture);

    let taken = fixture.services.take_over(paused.run_id, paused.revision).await.expect("taken");
    assert_eq!(taken.state, RunState::Paused);
    assert_resume_refused_for_a_person(&fixture.services, &taken).await;
    assert_resume_refused_for_a_person(&other, &taken).await;

    fixture.services.give_back(taken.run_id).expect("given back");
    assert_resume_passes_the_hold(&other, &taken).await;
}

#[tokio::test]
async fn the_hold_of_a_killed_process_does_not_keep_the_run() {
    let fixture = fixture().await;
    let paused = paused_host_run(&fixture).await.run;

    let (holder, _) = spawn_lease_holder_as(&fixture, paused.run_id, PERSON_LEASE_OWNER);
    assert_resume_refused_for_a_person(&fixture.services, &paused).await;

    kill(holder);
    assert_resume_passes_the_hold(&fixture.services, &paused).await;
}

fn without_history(fixture: &Fixture) -> RunServices {
    let file = fixture._scratch.path().join("not-a-folder");
    std::fs::write(&file, []).expect("plain file");
    fixture.services.clone().with_history_root(file)
}

#[tokio::test]
async fn a_cancel_refused_by_the_hold_leaves_the_hold() {
    let fixture = fixture().await;
    let paused = paused_host_run(&fixture).await.run;
    let other = second_services(&fixture);
    let taken = fixture.services.take_over(paused.run_id, paused.revision).await.expect("taken");

    for services in [&fixture.services, &other] {
        let refused = services.cancel(taken.run_id, taken.revision).await;
        assert!(
            matches!(refused, Err(Error::AgentRun { reason: AgentRunError::LeaseOccupied { .. } })),
            "{refused:?}"
        );
        assert_resume_refused_for_a_person(services, &taken).await;
    }

    fixture.services.give_back(taken.run_id).expect("given back");
    let cancelled = other.cancel(taken.run_id, taken.revision).await.expect("cancelled");
    assert_eq!(cancelled.state, RunState::Cancelled);
}

#[tokio::test]
async fn a_failed_take_over_gives_back_only_its_own_hold() {
    let fixture = fixture().await;
    let paused = paused_host_run(&fixture).await.run;
    let failing = without_history(&fixture);

    assert!(failing.take_over(paused.run_id, paused.revision).await.is_err());
    assert_resume_passes_the_hold(&second_services(&fixture), &paused).await;

    let paused = paused_host_run(&fixture).await.run;
    fixture.services.take_over(paused.run_id, paused.revision).await.expect("taken");
    assert!(failing.take_over(paused.run_id, paused.revision).await.is_err());
    assert_resume_refused_for_a_person(&second_services(&fixture), &paused).await;
}
