use super::flow_local_tasks::{
    ActiveWorktreeRun, CLEANUP_DIRTY_FILE, CLEANUP_SESSION, apply_transition, seed_queued_run,
    seed_worktree, unheld_lease,
};
use super::*;
use agents::microvm::overlay::ScratchRoot;
use agents::microvm::protocol::{HOST_NONCE_BYTES, MANIFEST_DIGEST_HEX_BYTES};
use agents::microvm::session::{
    GatewayEgressRequest, GatewayFuture, MicroVmRunner, NativeGuestTransport, NativeSessionBackend,
    SessionArtifactFiles, SessionArtifacts, SessionGateway, SessionServices, SqlSessionRecords,
    SystemSessionClock,
};
use agents::{
    AccountPool, AccountPreference, ModelAccount, PoolAdmission, PoolPackage, RepositoryLeaseFence,
    RepositoryLeasePermit, RunTransition, SystemAccountPoolClock,
};
use shared_errors::{InvalidRequestSite, MicroVmRefusal, MicroVmSessionId, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::agent_runtime::{RunFailure, RunState, WorktreeDisposition, WorktreeId};
use shared_types::agent_tooling::CliSessionId;
use shared_types::microvm::GuestArchitecture;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use workspace_runtime::agent_run_microvm::configured_resource_limits;
use workspace_runtime::agent_runs::AgentRunCleanup;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_leases::RepositoryLocalLeasePermit;

const OWNER: &str = "guard-run-owner";
const LEASE_CHILD_TEST: &str =
    "agent_runs::run_guards::stale_active_frame_does_not_prove_owner_liveness";
const LEASE_CHILD_PATH: &str = "GITVANE_GUARD_LEASE_PATH";
const LEASE_CHILD_RUN: &str = "GITVANE_GUARD_LEASE_RUN";
const LEASE_CHILD_MARKER: &str = "guard-lease-held ";
const WAITING_RESET_MS: i64 = i64::MAX;
const MODEL_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000095";
const MODEL_FAMILY: &str = "codex";
const ACCOUNT_CAP: usize = 1;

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
    let root = fixture._scratch.path().canonicalize().expect("scratch root");
    let artifacts = SessionArtifacts::new(
        SessionArtifactFiles {
            manifest: root.join("manifest"),
            manifest_bytes: 1,
            kernel: root.join("kernel"),
            kernel_sha256: [0; 32],
            kernel_bytes: 1,
            base_disk: root.join("base"),
            base_disk_sha256: [0; 32],
            base_disk_bytes: 1,
        },
        None,
        root.clone(),
    )
    .expect("session artifacts");
    let sessions = SessionServices::new(
        Arc::new(NativeSessionBackend),
        Arc::new(SqlSessionRecords::new(Arc::clone(&fixture.store))),
        Arc::new(RefusingGateway),
        Arc::new(NativeGuestTransport::new()),
        Arc::new(SystemSessionClock),
    );
    let runner = MicroVmRunner::new(
        GuestArchitecture::X86_64,
        "0".repeat(MANIFEST_DIGEST_HEX_BYTES),
        artifacts,
        ScratchRoot::new(root).expect("scratch root"),
        configured_resource_limits().expect("resource limits"),
        1,
        sessions,
    )
    .expect("micro VM runner");
    fixture.services.clone().with_micro_vm_runner(Arc::new(runner))
}

fn hold_run_lease(
    scope: &Arc<RepositoryScope>,
    path: &std::path::Path,
    run_id: AgentRunId,
) -> RepositoryLocalLeasePermit {
    let admission = Arc::new(scope.admit(path).expect("admission"));
    let worktree = git_engine::agent_worktree_path(path.to_str().expect("UTF-8 path"), run_id)
        .expect("run worktree path");
    let leases = Arc::new(
        LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("lease service"),
    );
    LeaseMutationAdmission::new(Arc::clone(scope), leases)
        .acquire_run_lease(admission, OWNER, TASK_REF, &worktree)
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
    let permit = hold_run_lease(&scope, &path, run_id);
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
    let mut child = Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", LEASE_CHILD_TEST, "--nocapture"])
        .env(LEASE_CHILD_PATH, &fixture.path)
        .env(LEASE_CHILD_RUN, run_id.to_hex())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("lease holder");
    let mut output = BufReader::new(child.stdout.take().expect("child output"));
    let mut line = String::new();
    loop {
        line.clear();
        assert_ne!(output.read_line(&mut line).expect("child line"), 0, "child held no lease");
        if let Some(identity) = line.trim().strip_prefix(LEASE_CHILD_MARKER) {
            let (lease_id, fence) = identity.split_once(' ').expect("lease identity");
            return (child, prepare(lease_id, fence.parse().expect("fence")));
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

async fn stored(fixture: &Fixture, run_id: AgentRunId) -> store::AgentRunRecord {
    fixture.store.get_agent_run(run_id).await.expect("stored run")
}

async fn assert_blocked_as_changed(fixture: &Fixture, run_id: AgentRunId) {
    let report = with_guest_runner(fixture).reconcile().await.expect("reconciliation");
    assert_eq!((report.examined, report.blocked), (1, 1));
    let blocked = stored(fixture, run_id).await.run;
    assert_eq!(blocked.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.failure, Some(RunFailure::WorktreeChanged));
}

async fn assert_runner_lost(fixture: &Fixture, run_id: AgentRunId) -> store::AgentRunRecord {
    let settled = stored(fixture, run_id).await;
    assert_eq!(settled.run.state, RunState::Failed);
    assert_eq!(settled.run.failure, Some(RunFailure::RunnerLost));
    assert_eq!(settled.run.disposition, WorktreeDisposition::RetainedUnknown);
    settled
}

fn registered_worktrees(fixture: &Fixture) -> usize {
    git2::Repository::open(&fixture.path)
        .expect("repository")
        .worktrees()
        .expect("registered worktrees")
        .len()
}

async fn failed_run(fixture: &Fixture) -> ActiveWorktreeRun {
    let ActiveWorktreeRun { mut record, checkout } = started_run(fixture).await;
    for transition in [
        RunTransition::Failed(RunFailure::RunnerLost),
        RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
    ] {
        record = apply_transition(&fixture.store, &record, &transition).await;
    }
    ActiveWorktreeRun { record, checkout }
}

#[tokio::test]
async fn terminal_run_cleanup_removes_checkout_and_spares_active_run() {
    let fixture = fixture().await;
    let terminal = failed_run(&fixture).await;
    let active = started_run(&fixture).await;
    assert_eq!(registered_worktrees(&fixture), 2);
    let run = &active.record.run;
    assert!(matches!(
        fixture.services.cleanup_terminal_run(run.run_id, run.revision).await,
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest {
                site: InvalidRequestSite::TerminalRunCleanupRefused
            }
        })
    ));
    let run = &terminal.record.run;
    let outcome = fixture.services.cleanup_terminal_run(run.run_id, run.revision).await;
    let Ok(AgentRunCleanup::Removed(removed)) = outcome else {
        panic!("terminal checkout must be removed: {outcome:?}");
    };
    assert_eq!(removed.disposition, WorktreeDisposition::Removed);
    assert!(!terminal.checkout.exists());
    assert!(active.checkout.join(CLEANUP_DIRTY_FILE).exists());
    assert_eq!(registered_worktrees(&fixture), 1);
}

#[tokio::test]
async fn terminal_run_cleanup_with_missing_checkout_is_a_no_op_that_prunes_registration() {
    let fixture = fixture().await;
    let ActiveWorktreeRun { record, checkout } = failed_run(&fixture).await;
    assert_eq!(registered_worktrees(&fixture), 1);
    std::fs::remove_dir_all(checkout).expect("checkout removed out of band");
    let mut run = record.run;
    for _ in 0..2 {
        let outcome = fixture.services.cleanup_terminal_run(run.run_id, run.revision).await;
        let Ok(AgentRunCleanup::AlreadyAbsent(absent)) = outcome else {
            panic!("missing checkout must be a typed no-op: {outcome:?}");
        };
        assert_eq!(absent.disposition, WorktreeDisposition::Removed);
        assert_eq!(registered_worktrees(&fixture), 0);
        run = absent;
    }
}

#[tokio::test]
async fn exact_orphan_identity_is_recovered_and_dirty_worktree_retained() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    apply_transition(&fixture.store, &queued, &released_lease(&fixture, run_id)).await;
    let worktree_id = WorktreeId::generate().expect("worktree ID");
    let orphan = git_engine::create_agent_worktree(repository_path(&fixture), run_id, worktree_id)
        .expect("orphan worktree");
    let artifact = orphan.canonical_path.join(CLEANUP_DIRTY_FILE);
    std::fs::write(&artifact, CLEANUP_DIRTY_FILE).expect("dirty artifact");
    let report = with_guest_runner(&fixture).reconcile().await.expect("recovered orphan");
    assert_eq!((report.examined, report.settled), (1, 3));
    let settled = assert_runner_lost(&fixture, run_id).await;
    assert_eq!(settled.run.worktree_id, Some(worktree_id));
    assert_eq!(settled.worktree_admin_identity, Some(orphan.admin_identity));
    assert!(artifact.exists());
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
        git_engine::create_agent_worktree(repository_path(&fixture), run_id, worktree_id)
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

fn account_pool() -> Arc<AccountPool> {
    let id = AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("account ID");
    let profile = AccountProfile {
        id: id.clone(),
        tool: AccountToolKind::Codex,
        label: MODEL_FAMILY.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: ACCOUNT_CAP,
        automatic_use: false,
        run_limit: None,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    };
    let account = ModelAccount {
        id: id.clone(),
        credential_id: id,
        tool: AccountToolKind::Codex,
        enabled: true,
        concurrency_cap: ACCOUNT_CAP,
        preference: AccountPreference::Included,
        model_families: vec![MODEL_FAMILY.to_owned()],
    };
    let registry = AccountRegistry::new(vec![profile], Vec::new(), Vec::new()).expect("registry");
    let clock = Arc::new(SystemAccountPoolClock);
    Arc::new(AccountPool::new(&registry, vec![account], clock).expect("account pool"))
}

fn running_leases(pool: &AccountPool) -> Vec<usize> {
    pool.snapshot().expect("pool snapshot").iter().map(|account| account.running).collect()
}

#[tokio::test]
async fn cancel_while_waiting_releases_account_and_repository_ownership() {
    let fixture = fixture().await;
    let waiting = waiting_run(&fixture).await.run;
    let pool = account_pool();
    let package = PoolPackage::new(waiting.run_id, MODEL_FAMILY.to_owned(), None, true)
        .expect("pool package");
    assert!(matches!(pool.acquire(&package).expect("account"), PoolAdmission::Leased(_)));
    assert_eq!(running_leases(&pool), [1]);
    let services = fixture.services.clone().with_account_pool(Arc::clone(&pool));
    let cancelled =
        services.cancel(waiting.run_id, waiting.revision).await.expect("cancelled waiting run");
    assert_eq!(cancelled.state, RunState::Cancelled);
    assert_eq!(cancelled.waiting_reset_at_ms, None);
    let record = stored(&fixture, waiting.run_id).await;
    assert!(record.resume_session_id.is_none() && record.owner_instance_id.is_none());
    assert_eq!(running_leases(&pool), [0]);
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
async fn killed_runner_host_settles_after_restart() {
    let fixture = fixture().await;
    let queued = queued_run(&fixture).await;
    let run_id = queued.run.run_id;
    let (holder, lease) = spawn_lease_holder(&fixture, run_id);
    let ActiveWorktreeRun { checkout, .. } = start(&fixture, &queued, &lease).await;
    kill(holder);
    let report = with_guest_runner(&fixture).reconcile().await.expect("restart reconciliation");
    assert_eq!((report.examined, report.settled), (1, 2));
    assert_runner_lost(&fixture, run_id).await;
    assert!(checkout.join(CLEANUP_DIRTY_FILE).exists());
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
    assert_runner_lost(&fixture, run_id).await;
    let successor = hold_run_lease(&fixture.scope, &fixture.path, run_id);
    assert!(successor.grant().record().fence().get() > fence + 1);
}

#[tokio::test]
async fn a_refusing_microvm_runner_never_falls_back_to_the_host() {
    let fixture = live_fixture().await;
    let services = with_guest_runner(&fixture);
    assert!(matches!(
        services.effective_isolation_for(RunKind::LocalTask, None),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::MissingModel, .. })
    ));
    let preflight = services
        .flow_isolation_preflight(&workspace_runtime::flows::built_in_definition())
        .expect("isolation preflight");
    assert_eq!(preflight.backend, None);
    assert_eq!(preflight.refusal, Some(MicroVmRefusal::MissingModel));
}
