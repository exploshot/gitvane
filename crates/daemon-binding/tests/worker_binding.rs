#![cfg(unix)]
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, Instant};

use agents::microvm::task_protocol::{GuestTaskProtocol, MIN_GUEST_OUTPUT_UPDATES, write_request};
use agents::{
    AdvisoryPublicationStep, ContainedFuture, ContainedWorkerBackend, ContainedWorkerSession,
    GuestTask, LeaseClock, LeaseService, LeaseStatus, SystemLeaseClock, WorkerProcessLimits,
    WorkerProcessProfile,
};
use daemon_binding::{DaemonReadBinding, RepositoryOperation, RepositoryResult, WorkerHost};
use providers_remote::{
    AuthSecret, Cancellation, ClientWorkerOutput, MAX_PENDING_WORKER_FRAMES, ReadHandler,
    RemoteClient, RemoteServer, TransportLimits, WORKER_OUTPUT_STREAM_CLOSED,
};
use shared_errors::{
    Error, ErrorClass, MicroVmRefusal, MicroVmSessionId, MicroVmStage, WorkerError, WorkerResult,
};
use shared_types::microvm::{EventBytes, SessionEvent, TeardownReport};
use shared_types::remote_leases::{LeaseControlOperation, LeaseControlResult, RemoteLeaseId};
use shared_types::remote_protocol::*;
use shared_types::remote_workers::*;
use shared_types::{AgentLeaseStatus, AgentWorktreeLease};
use tempfile::TempDir;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::MutationAdmission;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::ReadServices;
use workspace_runtime::repository_lease_admin::{
    RepositoryLeaseState, break_repository_lease, hold_repository_lease, inspect_repository_lease,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type BackendHandles = (Arc<TestBackend>, Arc<AtomicBool>, Arc<AtomicBool>, Arc<Notify>);
type Client = RemoteClient<RepositoryOperation, RepositoryResult>;

const WAIT: Duration = Duration::from_secs(10);
const TTL: Duration = Duration::from_secs(20);
const HEARTBEAT: Duration = Duration::from_secs(3);
const OUTPUT_QUEUE_FILL: Duration = Duration::from_millis(500);
const PUBLICATION_LOCK_RETRY: Duration = Duration::from_millis(10);
const PUBLICATION_RELEASE_DELAY: Duration = Duration::from_millis(50);
const ABORT_CONTENTION_WAIT: Duration = Duration::from_millis(1500);
const FENCE_WAIT: Duration = Duration::from_secs(2);
const LEASE_CAPACITY: usize = 8;
const SHELL: &str = "/bin/sh";
const SEARCH_PATH: &str = "/usr/bin:/bin";
const SECRET: [u8; 32] = [9; 32];
const MAIN: &str = "main";
const AGENT: &str = "agent";
const AGENT_WORKTREES: usize = MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION + 1;
const FAST: &str = "fast-echo";
const SLEEPER: &str = "sleeper";
const MISSING: &str = "missing";
const RELEASE: &str = "release";
const STREAM: &str = "stream";
const GATED_STREAM: &str = "gated-stream";
const SLOW_STOP: &str = "slow-stop";
const RELEASE_MARKER: &str = "release-now";
const STREAM_MARKER: &str = "stream-now";
const FRAME: &str = "frame\n";
const ADVISORY_FILE: &str = "gitvane-lease.json";
const ADVISORY_LOCK_FILE: &str = "gitvane-lease.lock";
const ADVISORY_OWNER_LOCK_FILE: &str = "gitvane-lease.owner.lock";
const RELEASE_EXIT_CODE: u8 = 0;
const FAST_TEXT: &str = "fast\n";
const READY: &str = "ready\n";
const UNKNOWN_LEASE: &str = "0123456789abcdef0123456789abcdef";
const WORKER_CAPACITY: &str = "remote worker capacity reached; launch was not started";
const SUPERVISOR_NAME: &str = "gitvane-worker-owner";
const STOP_REQUEST: &str = "gitvane-lease-stop";
const STOP_CONTROL_UNAVAILABLE: &str = "remote worker control is unavailable";
const REVOKED_PENDING_MARKER: &str = "revoked-pending";
const REVOKED_AFTER_CHECK_MARKER: &str = "revoked-after-check";
const CANCELLED_PRE_SPAWN_MARKER: &str = "cancelled-before-spawn";
const CLOSED_PENDING_MARKER: &str = "closed-pending";
const FAKE_VM_ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const GUEST_ACK: &[u8] = b"ACK1";

fn guest_ack_channel() -> Cursor<Vec<u8>> {
    let mut bytes = u32::try_from(GUEST_ACK.len()).expect("ack length").to_be_bytes().to_vec();
    bytes.extend_from_slice(GUEST_ACK);
    Cursor::new(bytes)
}

fn fake_vm_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from(FAKE_VM_ID.to_owned()).expect("session id")
}

fn clean_vm_report() -> TeardownReport {
    TeardownReport {
        session_id: fake_vm_id(),
        scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed: true,
        residue: Vec::new(),
    }
}

struct DelayedVmBackend {
    gate: Arc<Notify>,
    starts: Arc<AtomicUsize>,
    started: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
}

struct DelayedVmSession {
    gate: Arc<Notify>,
    started: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    protocol: GuestTaskProtocol,
    channel: Cursor<Vec<u8>>,
    request: Vec<u8>,
}

impl ContainedWorkerSession for DelayedVmSession {
    fn session_id(&self) -> MicroVmSessionId {
        fake_vm_id()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        self.started.store(true, Ordering::Release);
        let written = write_request(&mut self.request, task);
        Box::pin(async move {
            written?;
            self.protocol.acknowledge(&mut self.channel)
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        Box::pin(async { std::future::pending().await })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        self.stopping.store(true, Ordering::Release);
        let gate = Arc::clone(&self.gate);
        let stopped = Arc::clone(&self.stopped);
        Box::pin(async move {
            gate.notified().await;
            stopped.store(true, Ordering::Release);
            Ok(clean_vm_report())
        })
    }
}

impl ContainedWorkerBackend for DelayedVmBackend {
    fn preflight(&self, _task: &GuestTask) -> WorkerResult<()> {
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId, Error> {
        Ok(fake_vm_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        self.starts.fetch_add(1, Ordering::AcqRel);
        let session = DelayedVmSession {
            gate: Arc::clone(&self.gate),
            started: Arc::clone(&self.started),
            stopping: Arc::clone(&self.stopping),
            stopped: Arc::clone(&self.stopped),
            protocol: GuestTaskProtocol::new(),
            channel: guest_ack_channel(),
            request: Vec::new(),
        };
        Box::pin(async move { Ok(Box::new(session) as Box<dyn ContainedWorkerSession>) })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { Ok(clean_vm_report()) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<(), Error> {
        Ok(())
    }
}

struct RefusingStartBackend {
    starts: AtomicUsize,
}

impl ContainedWorkerBackend for RefusingStartBackend {
    fn preflight(&self, _task: &GuestTask) -> WorkerResult<()> {
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId, Error> {
        Ok(fake_vm_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        self.starts.fetch_add(1, Ordering::AcqRel);
        Box::pin(async {
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Boot,
                reason: MicroVmRefusal::InsufficientIsolation,
            })
        })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { Ok(clean_vm_report()) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<(), Error> {
        Ok(())
    }
}

#[derive(Default)]
struct ExpireBeforeAdmissionClock {
    expired: AtomicBool,
}

impl LeaseClock for ExpireBeforeAdmissionClock {
    fn now(&self) -> agents::LeaseResult<Duration> {
        if std::thread::current().name() == Some(SUPERVISOR_NAME) {
            self.expired.store(true, Ordering::Release);
        }
        Ok(if self.expired.load(Ordering::Acquire) { TTL } else { Duration::ZERO })
    }
}

struct Repository {
    _root: TempDir,
    main: PathBuf,
    agents: Vec<PathBuf>,
    scope: Arc<RepositoryScope>,
}

struct Daemon {
    binding: DaemonReadBinding,
    leases: Arc<LeaseService>,
    client: Client,
    output: ClientWorkerOutput,
    serving: JoinHandle<shared_errors::Result<()>>,
    markers: TempDir,
    repository: Repository,
}

fn repository() -> TestResult<Repository> {
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path())?;
    std::fs::write(root.path().join("file.txt"), "fixture\n")?;
    let mut index = repo.index()?;
    index.add_path(Path::new("file.txt"))?;
    index.write()?;
    let tree = repo.find_tree(index.write_tree()?)?;
    let signature = git2::Signature::now("Fixture", "fixture@example.test")?;
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])?;
    let main = root.path().canonicalize()?;
    let mut agents = Vec::with_capacity(AGENT_WORKTREES);
    for index in 0..AGENT_WORKTREES {
        let name = agent_label(index);
        git_engine::add_worktree(
            main.to_str().ok_or("path")?,
            &name,
            &name,
            &name,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )?;
        agents.push(main.join(&name));
    }
    let scope = Arc::new(RepositoryScope::default());
    for enrolled in std::iter::once(&main).chain(&agents) {
        scope.grant_repository_identity(
            repository_identity_from_directory(enrolled)?,
            enrolled,
            GrantSource::UserDialog,
        )?;
    }
    Ok(Repository { _root: root, main, agents, scope })
}

fn agent_label(index: usize) -> String {
    format!("{AGENT}-{index}")
}

fn shell(script: &str) -> TestResult<WorkerProcessProfile> {
    Ok(WorkerProcessProfile::new(
        PathBuf::from(SHELL),
        vec![OsString::from("-c"), OsString::from(script)],
        vec![(OsString::from("PATH"), OsString::from(SEARCH_PATH))],
    )?)
}

fn profile(id: &str) -> TestResult<WorkerProfile> {
    Ok(WorkerProfile {
        profile_id: WorkerProfileId::try_from(id.to_owned())?,
        label: WorkerProfileLabel::try_from(id.to_owned())?,
    })
}

fn host(markers: &Path) -> TestResult<WorkerHost> {
    let fast = shell("cat >/dev/null; echo fast")?;
    let sleeper = shell(&format!(
        "name=$(cat); : > '{}'/\"$name\"; echo ready; exec sleep 30",
        markers.display()
    ))?;
    let release = shell(&format!(
        "cat >/dev/null; echo ready; while [ ! -e '{}/{}' ]; do sleep 0.01; done; echo fast; exit {RELEASE_EXIT_CODE}",
        markers.display(),
        RELEASE_MARKER
    ))?;
    let stream = shell("cat >/dev/null; echo ready; while :; do echo frame; sleep 0.01; done")?;
    let gated_stream = shell(&format!(
        "cat >/dev/null; echo ready; while [ ! -e '{}/{}' ]; do sleep 0.01; done; \
         while :; do echo frame; sleep 0.01; done",
        markers.display(),
        STREAM_MARKER
    ))?;
    let slow_stop = shell(
        "trap 'sleep 0.3; exit 0' TERM; cat >/dev/null; echo ready; while :; do sleep 0.01; done",
    )?;
    let limits = WorkerProcessLimits {
        max_runtime: Duration::from_secs(60),
        termination_grace: Duration::from_millis(400),
        drain_deadline: WAIT,
        output_updates: MIN_GUEST_OUTPUT_UPDATES,
    };
    Ok(WorkerHost::new(
        vec![
            (profile(FAST)?, fast),
            (profile(SLEEPER)?, sleeper),
            (profile(RELEASE)?, release),
            (profile(STREAM)?, stream),
            (profile(GATED_STREAM)?, gated_stream),
            (profile(SLOW_STOP)?, slow_stop),
        ],
        limits,
        TTL,
        HEARTBEAT,
    )?)
}

fn binding(
    repository: &Repository,
    markers: &Path,
) -> TestResult<(DaemonReadBinding, Arc<LeaseService>)> {
    binding_with_clock(repository, markers, Arc::new(SystemLeaseClock))
}

fn binding_with_clock(
    repository: &Repository,
    markers: &Path,
    clock: Arc<dyn LeaseClock>,
) -> TestResult<(DaemonReadBinding, Arc<LeaseService>)> {
    binding_with_clock_and_backend(repository, markers, clock, None)
}

fn binding_with_clock_and_backend(
    repository: &Repository,
    markers: &Path,
    clock: Arc<dyn LeaseClock>,
    backend: Option<Arc<dyn ContainedWorkerBackend>>,
) -> TestResult<(DaemonReadBinding, Arc<LeaseService>)> {
    binding_with_observers(repository, markers, clock, backend, None, None, None)
}

fn binding_with_observers(
    repository: &Repository,
    markers: &Path,
    clock: Arc<dyn LeaseClock>,
    backend: Option<Arc<dyn ContainedWorkerBackend>>,
    before_start: Option<Arc<dyn Fn() + Send + Sync>>,
    before_registration: Option<Arc<dyn Fn() + Send + Sync>>,
    after_launch: Option<Arc<dyn Fn() + Send + Sync>>,
) -> TestResult<(DaemonReadBinding, Arc<LeaseService>)> {
    let leases = Arc::new(LeaseService::new(LEASE_CAPACITY, clock)?);
    let mut repositories = vec![(text(MAIN)?, Arc::new(repository.scope.admit(&repository.main)?))];
    for (index, path) in repository.agents.iter().enumerate() {
        repositories.push((text(&agent_label(index))?, Arc::new(repository.scope.admit(path)?)));
    }
    let worker_host =
        host(markers)?.with_launch_observers(before_start, before_registration, after_launch);
    let worker_host = match backend {
        Some(backend) => worker_host.with_contained_backend(backend),
        None => worker_host,
    };
    let binding = DaemonReadBinding::with_repositories(
        Arc::clone(&repository.scope),
        GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        Arc::clone(&leases),
        repository._root.path().join(".git/data"),
        repositories,
    )?
    .with_worker_host(worker_host);
    Ok((binding, leases))
}

fn text(value: &str) -> TestResult<ProtocolText> {
    Ok(ProtocolText::try_from(value.to_owned())?)
}

fn launch(profile: &str, task: &str, input: &str) -> TestResult<RepositoryOperation> {
    Ok(RepositoryOperation::WorkerControl(WorkerControlOperation::Launch {
        profile_id: WorkerProfileId::try_from(profile.to_owned())?,
        task_id: WorkerTaskId::try_from(task.to_owned())?,
        input: WorkerTaskInput::try_from(input.to_owned())?,
    }))
}

fn markers(path: &Path) -> TestResult<BTreeSet<OsString>> {
    Ok(std::fs::read_dir(path)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<std::io::Result<_>>()?)
}

fn failure(response: RpcResponse<RepositoryResult>) -> TestResult<RpcFailure> {
    match response {
        RpcResponse::Failure(failure) => Ok(failure.error),
        other => Err(format!("expected a refusal, got {other:?}").into()),
    }
}

async fn daemon() -> TestResult<Daemon> {
    daemon_with_backend(None).await
}

async fn daemon_with_backend(
    backend: Option<Arc<dyn ContainedWorkerBackend>>,
) -> TestResult<Daemon> {
    daemon_with_observers(backend, None, None, None).await
}

async fn daemon_with_observers(
    backend: Option<Arc<dyn ContainedWorkerBackend>>,
    before_start: Option<Arc<dyn Fn() + Send + Sync>>,
    before_registration: Option<Arc<dyn Fn() + Send + Sync>>,
    after_launch: Option<Arc<dyn Fn() + Send + Sync>>,
) -> TestResult<Daemon> {
    let repository = repository()?;
    let markers = tempfile::tempdir()?;
    let (binding, leases) = binding_with_observers(
        &repository,
        markers.path(),
        Arc::new(SystemLeaseClock),
        backend,
        before_start,
        before_registration,
        after_launch,
    )?;
    let server = RemoteServer::new(
        binding.clone(),
        AuthSecret::from_bytes(SECRET),
        RemoteIncarnationId::try_from("daemon-worker-fixture".to_owned())?,
        text("fixture")?,
        TransportLimits::default(),
    )?;
    let (left, right) = tokio::net::UnixStream::pair()?;
    let serving = tokio::spawn(async move { server.serve_private_stream(left).await });
    let hello = ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("nonce-worker-fixture".to_owned())?,
        client_version: text("fixture")?,
    };
    let mut client = Client::connect_private_stream(
        right,
        &AuthSecret::from_bytes(SECRET),
        hello,
        TransportLimits::default(),
    )
    .await?;
    let output = client.take_worker_output().ok_or("missing worker output")?;
    Ok(Daemon { binding, leases, client, output, serving, markers, repository })
}

impl Daemon {
    fn grant(&self, label: &str) -> TestResult<RemoteGrantId> {
        let granted = &self.client.repository_grants().repositories;
        assert_eq!(granted.len(), 1 + AGENT_WORKTREES);
        let found = granted.iter().find(|entry| entry.label.as_str() == label);
        Ok(found.ok_or("missing grant")?.grant_id.clone())
    }

    fn agent(&self, index: usize) -> TestResult<RemoteGrantId> {
        self.grant(&agent_label(index))
    }

    fn session(&self) -> RemoteSessionId {
        self.client.welcome().session_id.clone()
    }

    async fn request(
        &self,
        grant: &RemoteGrantId,
        operation: RepositoryOperation,
    ) -> TestResult<RpcResponse<RepositoryResult>> {
        Ok(self.client.request(grant.clone(), operation).await?)
    }

    async fn launched(
        &self,
        grant: &RemoteGrantId,
        profile: &str,
        task: &str,
        input: &str,
    ) -> TestResult<RemoteLeaseId> {
        match self.request(grant, launch(profile, task, input)?).await? {
            RpcResponse::Success(RpcSuccess {
                result:
                    RepositoryResult::WorkerControl(WorkerControlResult::Launched {
                        lease_id,
                        task_id,
                        ..
                    }),
                ..
            }) if task_id.as_str() == task => Ok(lease_id),
            other => Err(format!("unexpected launch response {other:?}").into()),
        }
    }

    async fn listed(&self, grant: &RemoteGrantId) -> TestResult<Vec<AgentWorktreeLease>> {
        let list = RepositoryOperation::LeaseControl(LeaseControlOperation::List {});
        match self.request(grant, list).await? {
            RpcResponse::Success(RpcSuccess {
                result: RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }),
                ..
            }) => Ok(leases.leases().to_vec()),
            other => Err(format!("unexpected list response {other:?}").into()),
        }
    }

    async fn break_lease(
        &self,
        grant: &RemoteGrantId,
        lease: &RemoteLeaseId,
    ) -> TestResult<RpcResponse<RepositoryResult>> {
        let operation = LeaseControlOperation::Break { lease_id: lease.clone() };
        self.request(grant, RepositoryOperation::LeaseControl(operation)).await
    }

    async fn remove_agent_worktree(&self) -> TestResult<RpcResponse<RepositoryResult>> {
        let worktree_path = self.repository.agents[0].to_str().ok_or("path")?.to_owned();
        let operation = MutationOperation::RemoveWorktree { worktree_path, force: 0 };
        self.request(&self.grant(MAIN)?, RepositoryOperation::Mutation(operation)).await
    }

    async fn frame(&mut self) -> TestResult<WorkerOutputFrame> {
        Ok(timeout(WAIT, self.output.next()).await??)
    }

    async fn ready(&mut self) -> TestResult<RemoteLeaseId> {
        let frame = self.frame().await?;
        match frame.update() {
            WorkerOutputUpdate::Chunk { stream: WorkerStream::Stdout, text }
                if text.as_str() == READY =>
            {
                Ok(frame.lease_id().clone())
            }
            other => Err(format!("expected readiness, got {other:?}").into()),
        }
    }

    async fn until_terminal(
        &mut self,
        lease: &RemoteLeaseId,
    ) -> TestResult<Vec<WorkerOutputFrame>> {
        let mut frames = Vec::new();
        loop {
            let frame = self.frame().await?;
            assert_eq!(frame.lease_id(), lease);
            let terminal = frame.update().is_terminal();
            frames.push(frame);
            if terminal {
                return Ok(frames);
            }
        }
    }

    async fn disconnect_and_drain(mut self) -> TestResult {
        self.client.close().await?;
        timeout(WAIT, self.serving).await???;
        assert!(matches!(timeout(WAIT, self.output.next()).await?, Err(Error::RemotePeerClosed)));
        timeout(WAIT, self.binding.shutdown_and_drain()).await??;
        assert!(self.leases.snapshot()?.is_empty());
        Ok(())
    }
}

fn outcome(frames: &[WorkerOutputFrame]) -> TestResult<WorkerOutcome> {
    match frames.last().map(WorkerOutputFrame::update) {
        Some(WorkerOutputUpdate::Finished { outcome }) => Ok(*outcome),
        other => Err(format!("expected a terminal frame, got {other:?}").into()),
    }
}

fn stdout(frames: &[WorkerOutputFrame]) -> String {
    frames
        .iter()
        .filter_map(|frame| match frame.update() {
            WorkerOutputUpdate::Chunk { stream: WorkerStream::Stdout, text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn observe_owner_lock_attempt(leases: &LeaseService) -> TestResult<Arc<Notify>> {
    let attempted = Arc::new(Notify::new());
    let signal = Arc::clone(&attempted);
    leases.observe_advisory_attempt(Arc::new(move || signal.notify_one()))?;
    Ok(attempted)
}

#[tokio::test]
async fn fast_output_follows_the_acknowledgement_and_terminal_follows_lease_release() -> TestResult
{
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let fast = daemon.launched(&agent, FAST, "task-fast", "input").await?;
    let frames = daemon.until_terminal(&fast).await?;
    assert!(frames.len() >= 2);
    let sequences: Vec<u64> = frames.iter().map(|frame| frame.sequence().value()).collect();
    assert_eq!(sequences, (1..=frames.len() as u64).collect::<Vec<_>>());
    assert_eq!(frames.iter().filter(|frame| frame.update().is_terminal()).count(), 1);
    assert_eq!(stdout(&frames), FAST_TEXT);
    assert_eq!(outcome(&frames)?, WorkerOutcome::Exited { code: 0 });
    assert!(frames.iter().all(|frame| frame.grant_id() == &agent));
    let sleeper = daemon.launched(&agent, SLEEPER, "task-sleeper", "after-fast").await?;
    assert_eq!(daemon.ready().await?, sleeper);
    let listed = daemon.listed(&agent).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].lease_id, sleeper.as_str());
    assert_ne!(listed[0].lease_id, fast.as_str());
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 1);
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn launch_waits_for_advisory_owner_lock_then_publishes_worker() -> TestResult {
    let mut daemon = daemon().await?;
    let attempted = observe_owner_lock_attempt(&daemon.leases)?;
    let agent = daemon.agent(0)?;
    let worktree = daemon.repository.agents[0].to_str().ok_or("worktree path")?;
    let metadata = git_engine::worktree_metadata_directory(worktree)?;
    let owner = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(metadata.join(ADVISORY_OWNER_LOCK_FILE))?;
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    let lease = {
        let launch = daemon.launched(&agent, FAST, "task-owner-wait", "input");
        tokio::pin!(launch);
        tokio::select! {
            result = timeout(WAIT, attempted.notified()) => { result?; },
            result = &mut launch => return Err(format!("launch finished before contention: {result:?}").into()),
        }
        assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
        drop(owner);
        timeout(WAIT, &mut launch).await??
    };
    let frames = daemon.until_terminal(&lease).await?;
    assert_eq!(stdout(&frames), FAST_TEXT);
    assert_eq!(outcome(&frames)?, WorkerOutcome::Exited { code: 0 });
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn revocation_cancels_pending_advisory_launch_before_worker_start() -> TestResult {
    let daemon = daemon().await?;
    let attempted = observe_owner_lock_attempt(&daemon.leases)?;
    let agent = daemon.agent(0)?;
    let worktree = daemon.repository.agents[0].to_str().ok_or("worktree path")?;
    let metadata = git_engine::worktree_metadata_directory(worktree)?;
    let owner = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(metadata.join(ADVISORY_OWNER_LOCK_FILE))?;
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    let launching = request(
        daemon.client.welcome(),
        agent.clone(),
        1,
        launch(SLEEPER, "task-revoked-during-contention", REVOKED_PENDING_MARKER)?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, attempted.notified()).await?;
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 1);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    let binding = daemon.binding.clone();
    let session = daemon.session();
    let grant = agent.clone();
    let revocation = tokio::spawn(async move { binding.revoke_grant(&session, &grant).await });
    timeout(WAIT, async {
        while daemon
            .binding
            .capture_grant(&daemon.session(), &daemon.client.welcome().incarnation, &agent)
            .is_ok()
        {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    assert!(!revocation.is_finished());
    drop(owner);
    assert!(matches!(timeout(WAIT, task).await??, Err(Error::RemoteGrantRevoked)));
    assert!(timeout(WAIT, revocation).await???);
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 0);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert!(daemon.leases.snapshot()?.is_empty());
    assert!(!daemon.markers.path().join(REVOKED_PENDING_MARKER).exists());
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn revocation_between_start_check_and_worker_thread_never_spawns_child() -> TestResult {
    let daemon = daemon().await?;
    let entered = Arc::new(Barrier::new(2));
    let released = Arc::new(Barrier::new(2));
    let observe_entered = Arc::clone(&entered);
    let observe_released = Arc::clone(&released);
    daemon.leases.observe_worker_thread_start(Arc::new(move || {
        observe_entered.wait();
        observe_released.wait();
    }))?;
    let agent = daemon.agent(0)?;
    let launching = request(
        daemon.client.welcome(),
        agent.clone(),
        1,
        launch(SLEEPER, "task-revoked-after-check", REVOKED_AFTER_CHECK_MARKER)?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, tokio::task::spawn_blocking(move || entered.wait())).await??;
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 1);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert_eq!(daemon.leases.snapshot()?.len(), 1);
    let binding = daemon.binding.clone();
    let session = daemon.session();
    let grant = agent.clone();
    let revocation = tokio::spawn(async move { binding.revoke_grant(&session, &grant).await });
    timeout(WAIT, async {
        while daemon.binding.cancelled_pending_workers(&daemon.session())? != 1 {
            tokio::task::yield_now().await;
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    })
    .await??;
    timeout(WAIT, tokio::task::spawn_blocking(move || released.wait())).await??;
    assert!(matches!(timeout(WAIT, task).await??, Err(Error::RemoteGrantRevoked)));
    assert!(timeout(WAIT, revocation).await???);
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 0);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert!(daemon.leases.snapshot()?.is_empty());
    assert!(!daemon.markers.path().join(REVOKED_AFTER_CHECK_MARKER).exists());
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn revocation_immediately_before_backend_start_never_starts_vm() -> TestResult {
    let backend = Arc::new(RefusingStartBackend { starts: AtomicUsize::new(0) });
    let daemon = daemon_with_backend(Some(backend.clone())).await?;
    let entered = Arc::new(Barrier::new(2));
    let released = Arc::new(Barrier::new(2));
    let observe_entered = Arc::clone(&entered);
    let observe_released = Arc::clone(&released);
    daemon.leases.observe_contained_before_start(Arc::new(move || {
        observe_entered.wait();
        observe_released.wait();
    }))?;
    let agent = daemon.agent(0)?;
    let launching = request(
        daemon.client.welcome(),
        agent.clone(),
        1,
        launch(SLEEPER, "task-revoked-before-vm-start", REVOKED_AFTER_CHECK_MARKER)?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, tokio::task::spawn_blocking(move || entered.wait())).await??;
    assert_eq!(
        daemon.binding.pending_workers(&daemon.session())?
            + daemon.binding.active_workers(&daemon.session())?,
        1
    );
    assert_eq!(daemon.leases.snapshot()?.len(), 1);
    let binding = daemon.binding.clone();
    let session = daemon.session();
    let grant = agent.clone();
    let revocation = tokio::spawn(async move { binding.revoke_grant(&session, &grant).await });
    timeout(WAIT, async {
        while daemon
            .binding
            .capture_grant(&daemon.session(), &daemon.client.welcome().incarnation, &agent)
            .is_ok()
        {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    timeout(WAIT, tokio::task::spawn_blocking(move || released.wait())).await??;
    assert!(matches!(timeout(WAIT, task).await??, Err(Error::RemoteGrantRevoked)));
    assert!(timeout(WAIT, revocation).await???);
    assert_eq!(backend.starts.load(Ordering::Acquire), 0);
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 0);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert!(daemon.leases.snapshot()?.is_empty());
    assert!(!daemon.markers.path().join(REVOKED_AFTER_CHECK_MARKER).exists());
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn revocation_after_final_start_check_stops_vm_before_revoke_returns() -> TestResult {
    let gate = Arc::new(Notify::new());
    let backend = Arc::new(DelayedVmBackend {
        gate: Arc::clone(&gate),
        starts: Arc::new(AtomicUsize::new(0)),
        started: Arc::new(AtomicBool::new(false)),
        stopping: Arc::new(AtomicBool::new(false)),
        stopped: Arc::new(AtomicBool::new(false)),
    });
    let daemon = daemon_with_backend(Some(backend.clone())).await?;
    let entered = Arc::new(Barrier::new(2));
    let released = Arc::new(Barrier::new(2));
    let observe_entered = Arc::clone(&entered);
    let observe_released = Arc::clone(&released);
    daemon.leases.observe_contained_after_start_check(Arc::new(move || {
        observe_entered.wait();
        observe_released.wait();
    }))?;
    let agent = daemon.agent(0)?;
    let launching = request(
        daemon.client.welcome(),
        agent.clone(),
        1,
        launch(SLEEPER, "task-revoked-after-final-check", REVOKED_AFTER_CHECK_MARKER)?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, tokio::task::spawn_blocking(move || entered.wait())).await??;
    assert_eq!(daemon.leases.snapshot()?.len(), 1);
    let binding = daemon.binding.clone();
    let session = daemon.session();
    let grant = agent.clone();
    let revocation = tokio::spawn(async move { binding.revoke_grant(&session, &grant).await });
    timeout(WAIT, async {
        while daemon
            .binding
            .capture_grant(&daemon.session(), &daemon.client.welcome().incarnation, &agent)
            .is_ok()
        {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    assert!(!revocation.is_finished());
    timeout(WAIT, tokio::task::spawn_blocking(move || released.wait())).await??;
    timeout(WAIT, async {
        while !backend.stopping.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    assert_eq!(backend.starts.load(Ordering::Acquire), 1);
    assert!(!backend.started.load(Ordering::Acquire));
    assert!(!backend.stopped.load(Ordering::Acquire));
    assert!(!revocation.is_finished());
    gate.notify_one();
    assert!(matches!(timeout(WAIT, task).await??, Err(Error::RemoteGrantRevoked)));
    assert!(timeout(WAIT, revocation).await???);
    assert!(backend.stopped.load(Ordering::Acquire));
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 0);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert!(daemon.leases.snapshot()?.is_empty());
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn revocation_waits_for_worker_promoted_after_pending_cancellation() -> TestResult {
    let gate = Arc::new(Notify::new());
    let started = Arc::new(AtomicBool::new(false));
    let stopping = Arc::new(AtomicBool::new(false));
    let backend: Arc<dyn ContainedWorkerBackend> = Arc::new(DelayedVmBackend {
        gate: Arc::clone(&gate),
        starts: Arc::new(AtomicUsize::new(0)),
        started: Arc::clone(&started),
        stopping: Arc::clone(&stopping),
        stopped: Arc::new(AtomicBool::new(false)),
    });
    let entered = Arc::new(Notify::new());
    let signal = Arc::clone(&entered);
    let (release, released) = std::sync::mpsc::channel();
    let released = Arc::new(Mutex::new(released));
    let daemon = daemon_with_observers(
        Some(backend),
        None,
        Some(Arc::new(move || {
            signal.notify_one();
            released.lock().unwrap().recv().unwrap();
        })),
        None,
    )
    .await?;
    let agent = daemon.agent(0)?;
    let launching = request(
        daemon.client.welcome(),
        agent.clone(),
        1,
        launch(SLEEPER, "task-revoked-before-registration", "pending-promotion")?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, entered.notified()).await?;
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 1);
    timeout(WAIT, async {
        while !started.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    let binding = daemon.binding.clone();
    let session = daemon.session();
    let grant = agent.clone();
    let revocation = tokio::spawn(async move { binding.revoke_grant(&session, &grant).await });
    timeout(WAIT, async {
        while daemon
            .binding
            .capture_grant(&daemon.session(), &daemon.client.welcome().incarnation, &agent)
            .is_ok()
        {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    assert!(!revocation.is_finished());
    release.send(())?;
    assert!(matches!(timeout(WAIT, task).await??, Err(Error::RemoteGrantRevoked)));
    timeout(WAIT, async {
        while !stopping.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    assert!(!revocation.is_finished());
    gate.notify_one();
    assert!(timeout(WAIT, revocation).await???);
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 0);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert!(daemon.leases.snapshot()?.is_empty());
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn request_cancellation_at_pre_spawn_check_is_typed_and_starts_no_worker() -> TestResult {
    let daemon = daemon().await?;
    let cancellation = Cancellation::default();
    let cancel_at_pre_spawn = cancellation.clone();
    let reached = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&reached);
    daemon.leases.observe_advisory_publication(Arc::new(move |step| {
        if step == AdvisoryPublicationStep::DirectorySync {
            observed.store(true, Ordering::Release);
            cancel_at_pre_spawn.request();
        }
        Ok(())
    }))?;
    let agent = daemon.agent(0)?;
    let launching = request(
        daemon.client.welcome(),
        agent,
        1,
        launch(SLEEPER, "task-cancelled-before-spawn", CANCELLED_PRE_SPAWN_MARKER)?,
    )?;
    let result = daemon.binding.execute(launching, cancellation).await;
    assert!(reached.load(Ordering::Acquire));
    assert!(is_cancelled(&result), "{result:?}");
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 0);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert!(daemon.leases.snapshot()?.is_empty());
    assert!(!daemon.markers.path().join(CANCELLED_PRE_SPAWN_MARKER).exists());
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn cancelled_launch_waiting_for_advisory_owner_never_starts_worker() -> TestResult {
    let started = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&started);
    let daemon = daemon().await?;
    daemon.leases.observe_worker_thread_start(Arc::new(move || {
        observed.store(true, Ordering::Release);
    }))?;
    let attempted = observe_owner_lock_attempt(&daemon.leases)?;
    let agent = daemon.agent(0)?;
    let worktree = daemon.repository.agents[0].to_str().ok_or("worktree path")?;
    let metadata = git_engine::worktree_metadata_directory(worktree)?;
    let owner = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(metadata.join(ADVISORY_OWNER_LOCK_FILE))?;
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    let launching = request(
        daemon.client.welcome(),
        agent,
        1,
        launch(SLEEPER, "task-cancelled-during-contention", "cancelled")?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, attempted.notified()).await?;
    assert_eq!(daemon.leases.snapshot()?.len(), 1);
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 1);
    task.abort();
    assert!(timeout(WAIT, task).await?.is_err_and(|error| error.is_cancelled()));
    drop(owner);
    timeout(WAIT, async {
        loop {
            if daemon.leases.snapshot()?.is_empty()
                && daemon.binding.pending_workers(&daemon.session())? == 0
                && daemon.binding.active_workers(&daemon.session())? == 0
            {
                return Ok::<(), Box<dyn std::error::Error>>(());
            }
            tokio::time::sleep(PUBLICATION_LOCK_RETRY).await;
        }
    })
    .await??;
    assert!(!started.load(Ordering::Acquire));
    assert!(markers(daemon.markers.path())?.is_empty());
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn session_close_cancels_pending_advisory_launch() -> TestResult {
    let mut daemon = daemon().await?;
    let attempted = observe_owner_lock_attempt(&daemon.leases)?;
    let agent = daemon.agent(0)?;
    let worktree = daemon.repository.agents[0].to_str().ok_or("worktree path")?;
    let metadata = git_engine::worktree_metadata_directory(worktree)?;
    let owner = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(metadata.join(ADVISORY_OWNER_LOCK_FILE))?;
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    let launching = request(
        daemon.client.welcome(),
        agent,
        1,
        launch(SLEEPER, "task-session-closed-during-contention", CLOSED_PENDING_MARKER)?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, attempted.notified()).await?;
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 1);
    daemon.binding.close_session(&daemon.session())?;
    drop(owner);
    assert!(matches!(timeout(WAIT, task).await??, Err(Error::JobCancelled { .. })));
    assert!(daemon.leases.snapshot()?.is_empty());
    assert!(!daemon.markers.path().join(CLOSED_PENDING_MARKER).exists());
    let closed = timeout(WAIT, &mut daemon.serving).await??;
    assert!(matches!(&closed, Err(Error::RemoteTransport { .. })), "{closed:?}");
    let refused = daemon
        .client
        .request(
            daemon.agent(0)?,
            RepositoryOperation::LeaseControl(LeaseControlOperation::List {}),
        )
        .await;
    assert!(matches!(&refused, Err(Error::RemotePeerClosed)), "{refused:?}");
    assert!(matches!(daemon.client.shutdown().await, Err(Error::RemotePeerClosed)));
    timeout(WAIT, daemon.binding.shutdown_and_drain()).await??;
    assert!(daemon.leases.snapshot()?.is_empty());
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn aborted_launch_releases_owner_lock_on_same_runtime_before_deadline() -> TestResult {
    let daemon = daemon().await?;
    let attempted = observe_owner_lock_attempt(&daemon.leases)?;
    let agent = daemon.agent(0)?;
    let worktree = daemon.repository.agents[0].to_str().ok_or("worktree path")?;
    let metadata = git_engine::worktree_metadata_directory(worktree)?;
    let owner = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(metadata.join(ADVISORY_OWNER_LOCK_FILE))?;
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    let launching = request(
        daemon.client.welcome(),
        agent,
        1,
        launch(SLEEPER, "task-abort-releases-lock", "input")?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, attempted.notified()).await?;
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 1);
    let started = Instant::now();
    task.abort();
    assert!(timeout(ABORT_CONTENTION_WAIT, task).await?.is_err_and(|error| error.is_cancelled()));
    assert!(started.elapsed() < ABORT_CONTENTION_WAIT);
    let release = tokio::spawn(async move { drop(owner) });
    timeout(ABORT_CONTENTION_WAIT, release).await??;
    timeout(WAIT, async {
        loop {
            if daemon.binding.pending_workers(&daemon.session())? == 0
                && daemon.binding.active_workers(&daemon.session())? == 0
                && daemon.leases.snapshot()?.is_empty()
            {
                return Ok::<(), Box<dyn std::error::Error>>(());
            }
            tokio::time::sleep(PUBLICATION_LOCK_RETRY).await;
        }
    })
    .await??;
    assert!(markers(daemon.markers.path())?.is_empty());
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn aborted_request_at_before_start_never_enters_worker_start() -> TestResult {
    let entered = Arc::new(Notify::new());
    let signal = Arc::clone(&entered);
    let (release, released) = std::sync::mpsc::channel();
    let released = Arc::new(Mutex::new(released));
    let daemon = daemon_with_observers(
        None,
        Some(Arc::new(move || {
            signal.notify_one();
            released.lock().unwrap().recv().unwrap();
        })),
        None,
        None,
    )
    .await?;
    let entered_start = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&entered_start);
    daemon.leases.observe_advisory_publication(Arc::new(move |step| {
        if step == AdvisoryPublicationStep::OwnerWrite {
            observed.store(true, Ordering::Release);
        }
        Ok(())
    }))?;
    let agent = daemon.agent(0)?;
    let launching = request(
        daemon.client.welcome(),
        agent,
        1,
        launch(SLEEPER, "task-aborted-before-start", "cancellation-window")?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, entered.notified()).await?;
    assert_eq!(daemon.binding.pending_workers(&daemon.session())?, 1);
    task.abort();
    assert!(timeout(WAIT, task).await?.is_err_and(|error| error.is_cancelled()));
    release.send(())?;
    timeout(WAIT, async {
        loop {
            if daemon.binding.pending_workers(&daemon.session())? == 0 {
                return Ok::<(), Box<dyn std::error::Error>>(());
            }
            tokio::time::sleep(PUBLICATION_LOCK_RETRY).await;
        }
    })
    .await??;
    assert!(!entered_start.load(Ordering::Acquire));
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert!(daemon.leases.snapshot()?.is_empty());
    assert!(markers(daemon.markers.path())?.is_empty());
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn aborted_request_after_launch_completion_releases_pending_activation() -> TestResult {
    let entered = Arc::new(Notify::new());
    let signal = Arc::clone(&entered);
    let (release, released) = std::sync::mpsc::channel();
    let released = Arc::new(Mutex::new(released));
    let daemon = daemon_with_observers(
        None,
        None,
        None,
        Some(Arc::new(move || {
            signal.notify_one();
            released.lock().unwrap().recv().unwrap();
        })),
    )
    .await?;
    let agent = daemon.agent(0)?;
    let launching = request(
        daemon.client.welcome(),
        agent,
        1,
        launch(SLEEPER, "task-aborted-after-launch", "completion-race")?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, entered.notified()).await?;
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 1);
    assert_eq!(daemon.leases.snapshot()?.len(), 1);
    task.abort();
    release.send(())?;
    assert!(timeout(WAIT, task).await?.is_err_and(|error| error.is_cancelled()));
    timeout(WAIT, async {
        loop {
            if daemon.binding.active_workers(&daemon.session())? == 0
                && daemon.leases.snapshot()?.is_empty()
            {
                return Ok::<(), Box<dyn std::error::Error>>(());
            }
            tokio::time::sleep(PUBLICATION_LOCK_RETRY).await;
        }
    })
    .await??;
    daemon.disconnect_and_drain().await
}

#[tokio::test(flavor = "current_thread")]
async fn removed_advisory_directory_during_contention_is_repository_unavailable() -> TestResult {
    let daemon = daemon().await?;
    let attempted = observe_owner_lock_attempt(&daemon.leases)?;
    let agent = daemon.agent(0)?;
    let worktree = daemon.repository.agents[0].to_str().ok_or("worktree path")?;
    let metadata = git_engine::worktree_metadata_directory(worktree)?;
    let owner = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(metadata.join(ADVISORY_OWNER_LOCK_FILE))?;
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    let launch = daemon.request(&agent, launch(FAST, "task-missing-advisory", "input")?);
    tokio::pin!(launch);
    tokio::select! {
        result = timeout(WAIT, attempted.notified()) => { result?; },
        result = &mut launch => return Err(format!("launch finished before contention: {result:?}").into()),
    }
    assert_eq!(daemon.leases.snapshot()?.len(), 1);
    std::fs::remove_dir_all(&metadata)?;
    drop(owner);
    let refused = failure(timeout(WAIT, &mut launch).await??)?;
    let typed = refused.typed.as_ref().ok_or("missing typed failure")?;
    assert_eq!(
        typed.code()?,
        Error::RepositoryPathUnavailable { path: daemon.repository.agents[0].clone() }.code()
    );
    assert_eq!(typed.class()?, ErrorClass::NotFound);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert!(daemon.leases.snapshot()?.is_empty());
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn vanished_worktree_before_worker_start_is_repository_unavailable() -> TestResult {
    let entered = Arc::new(Notify::new());
    let signal = Arc::clone(&entered);
    let (release, released) = std::sync::mpsc::channel();
    let released = Arc::new(Mutex::new(released));
    let daemon = daemon_with_observers(
        None,
        Some(Arc::new(move || {
            signal.notify_one();
            released.lock().expect("release lock").recv().expect("release startup");
        })),
        None,
        None,
    )
    .await?;
    let agent = daemon.agent(0)?;
    let worktree = daemon.repository.agents[0].clone();
    let launching = request(
        daemon.client.welcome(),
        agent,
        1,
        launch(SLEEPER, "task-vanished-worktree", "input")?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, entered.notified()).await?;
    std::fs::remove_dir_all(&worktree)?;
    release.send(())?;
    let Err(refused) = timeout(WAIT, task).await?? else {
        return Err("expected a refusal".into());
    };
    assert!(shared_errors::is_repository_unavailable_code(refused.code()));
    assert_eq!(refused.class(), ErrorClass::NotFound);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert!(daemon.leases.snapshot()?.is_empty());
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn worktree_without_git_metadata_before_worker_start_is_repository_unavailable() -> TestResult
{
    let entered = Arc::new(Notify::new());
    let signal = Arc::clone(&entered);
    let (release, released) = std::sync::mpsc::channel();
    let released = Arc::new(Mutex::new(released));
    let daemon = daemon_with_observers(
        None,
        Some(Arc::new(move || {
            signal.notify_one();
            released.lock().expect("release lock").recv().expect("release startup");
        })),
        None,
        None,
    )
    .await?;
    let agent = daemon.agent(0)?;
    let worktree = daemon.repository.agents[0].clone();
    let launching = request(
        daemon.client.welcome(),
        agent,
        1,
        launch(SLEEPER, "task-worktree-without-git-metadata", "input")?,
    )?;
    let binding = daemon.binding.clone();
    let task =
        tokio::spawn(async move { binding.execute(launching, Cancellation::default()).await });
    timeout(WAIT, entered.notified()).await?;
    std::fs::remove_file(worktree.join(".git"))?;
    assert!(worktree.is_dir());
    release.send(())?;
    let Err(refused) = timeout(WAIT, task).await?? else {
        return Err("expected a refusal".into());
    };
    assert_eq!(refused.code(), Error::RepositoryPathUnavailable { path: worktree }.code());
    assert_eq!(refused.class(), ErrorClass::NotFound);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert!(daemon.leases.snapshot()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn launch_refuses_fifo_advisory_with_a_typed_error() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let worktree = daemon.repository.agents[0].to_str().ok_or("worktree path")?;
    let metadata = git_engine::worktree_metadata_directory(worktree)?;
    let directory = std::fs::File::open(&metadata)?;
    let fifo = std::process::Command::new("mkfifo")
        .args(["-m", "600"])
        .arg(metadata.join(ADVISORY_FILE))
        .status()?;
    assert!(fifo.success());
    let writer = rustix::fs::openat(
        &directory,
        ADVISORY_FILE,
        rustix::fs::OFlags::RDWR | rustix::fs::OFlags::NONBLOCK,
        rustix::fs::Mode::empty(),
    )?;
    let response =
        timeout(WAIT, daemon.request(&agent, launch(FAST, "task-fifo", "input")?)).await??;
    let refused = failure(response)?;
    let typed = refused.typed.as_ref().ok_or("missing typed failure")?;
    assert_eq!(typed.code()?, Error::AgentLeaseAdvisoryInvalidFile.code());
    assert_eq!(typed.class()?, ErrorClass::Refused);
    drop(writer);
    std::fs::remove_file(metadata.join(ADVISORY_FILE))?;
    let lease = daemon.launched(&agent, FAST, "task-fifo-retry", "input").await?;
    let frames = daemon.until_terminal(&lease).await?;
    assert_eq!(outcome(&frames)?, WorkerOutcome::Exited { code: 0 });
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn advisory_owner_lock_timeout_is_a_typed_busy_refusal() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let worktree = daemon.repository.agents[0].to_str().ok_or("worktree path")?;
    let metadata = git_engine::worktree_metadata_directory(worktree)?;
    let owner = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(metadata.join(ADVISORY_OWNER_LOCK_FILE))?;
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    let response =
        timeout(WAIT, daemon.request(&agent, launch(FAST, "task-owner-timeout", "input")?))
            .await??;
    let refused = failure(response)?;
    let typed = refused.typed.as_ref().ok_or("missing typed failure")?;
    assert_eq!(typed.code()?, Error::AgentLeaseAdvisoryBusy.code());
    assert_eq!(typed.class()?, ErrorClass::Busy);
    drop(owner);
    let lease = daemon.launched(&agent, FAST, "task-owner-retry", "input").await?;
    let frames = daemon.until_terminal(&lease).await?;
    assert_eq!(outcome(&frames)?, WorkerOutcome::Exited { code: 0 });
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn worker_blocks_an_independent_desktop_mutation_until_process_exit() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let lease = daemon.launched(&agent, RELEASE, "task-shared", "input").await?;
    assert_eq!(daemon.ready().await?, lease);
    let listed = daemon.listed(&agent).await?;
    assert_eq!(listed.len(), 1);
    let worker_owner = listed[0].owner.clone();
    assert!(worker_owner.starts_with("remote:"));
    let desktop_leases = Arc::new(LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock))?);
    let gate = LeaseMutationAdmission::new(Arc::clone(&daemon.repository.scope), desktop_leases);
    let admission = Arc::new(daemon.repository.scope.admit(&daemon.repository.main)?);
    let refused = gate.acquire(Arc::clone(&admission));
    assert!(
        matches!(
            &refused,
            Err(Error::WorktreeOccupiedByAgent { owner, task_id, .. })
                if *owner == worker_owner && task_id == "task-shared"
        ),
        "desktop mutation admission: {:?}",
        refused.as_ref().err()
    );
    std::fs::write(daemon.markers.path().join(RELEASE_MARKER), b"")?;
    let frames = daemon.until_terminal(&lease).await?;
    assert_eq!(outcome(&frames)?, WorkerOutcome::Exited { code: RELEASE_EXIT_CODE });
    let guard = gate.acquire(admission)?;
    guard.release()?;
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn lease_list_waits_for_publication_without_blocking_the_runtime() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let lease = daemon.launched(&agent, SLEEPER, "task-publication", "publication").await?;
    assert_eq!(daemon.ready().await?, lease);
    let (other, _) = binding(&daemon.repository, daemon.markers.path())?;
    let welcome = welcome("session-publication-wait")?;
    other.session_opened(&welcome)?;
    let grant = agent_grant(&other, &welcome)?;
    let worktree = daemon.repository.agents[0].to_str().ok_or("worktree path")?;
    let metadata = git_engine::worktree_metadata_directory(worktree)?;
    let publication =
        std::fs::File::options().read(true).write(true).open(metadata.join(ADVISORY_LOCK_FILE))?;
    timeout(WAIT, async {
        loop {
            match rustix::fs::flock(
                &publication,
                rustix::fs::FlockOperation::NonBlockingLockExclusive,
            ) {
                Ok(()) => return Ok(()),
                Err(rustix::io::Errno::WOULDBLOCK) => {
                    tokio::time::sleep(PUBLICATION_LOCK_RETRY).await;
                }
                Err(error) => return Err(error),
            }
        }
    })
    .await??;
    let release = tokio::spawn(async move {
        tokio::time::sleep(PUBLICATION_RELEASE_DELAY).await;
        drop(publication);
    });
    let listing = request(
        &welcome,
        grant,
        1,
        RepositoryOperation::LeaseControl(LeaseControlOperation::List {}),
    )?;
    let listed = match other.execute(listing, Cancellation::default()).await? {
        RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }) => {
            leases.leases().to_vec()
        }
        result => return Err(format!("unexpected list {result:?}").into()),
    };
    release.await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].lease_id, lease.as_str());
    other.close_session(&welcome.session_id)?;
    timeout(WAIT, other.shutdown_and_drain()).await??;
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn independent_connection_lists_and_breaks_another_connections_worker() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let lease = daemon.launched(&agent, SLEEPER, "task-shared-control", "shared-control").await?;
    assert_eq!(daemon.ready().await?, lease);
    let (other, other_leases) = binding(&daemon.repository, daemon.markers.path())?;
    let welcome = welcome("session-independent-control")?;
    other.session_opened(&welcome)?;
    let other_grant = agent_grant(&other, &welcome)?;
    let other_main = other
        .repository_grants(&welcome)?
        .ok_or("missing independent grants")?
        .repositories
        .into_iter()
        .find(|grant| grant.label.as_str() == MAIN)
        .ok_or("missing independent main grant")?
        .grant_id;
    let list = request(
        &welcome,
        other_grant.clone(),
        1,
        RepositoryOperation::LeaseControl(LeaseControlOperation::List {}),
    )?;
    let listed = match other.execute(list, Cancellation::default()).await? {
        RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }) => {
            leases.leases().to_vec()
        }
        result => return Err(format!("unexpected independent list {result:?}").into()),
    };
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].worktree_path, daemon.repository.agents[0].display().to_string());
    assert_eq!(listed[0].task_id, "task-shared-control");
    assert_eq!(listed[0].status, AgentLeaseStatus::Active);
    assert!(other_leases.snapshot()?.is_empty());
    let shared_id = RemoteLeaseId::try_from(listed[0].lease_id.clone())?;
    let main_list = request(
        &welcome,
        other_main.clone(),
        2,
        RepositoryOperation::LeaseControl(LeaseControlOperation::List {}),
    )?;
    assert!(matches!(
        other.execute(main_list, Cancellation::default()).await?,
        RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases })
            if leases.leases().is_empty()
    ));
    let breaking = request(
        &welcome,
        other_grant.clone(),
        3,
        RepositoryOperation::LeaseControl(LeaseControlOperation::Break {
            lease_id: shared_id.clone(),
        }),
    )?;
    assert!(matches!(
        other.execute(breaking, Cancellation::default()).await?,
        RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested { lease_id })
            if lease_id == shared_id
    ));
    let frames = daemon.until_terminal(&lease).await?;
    assert_eq!(outcome(&frames)?, WorkerOutcome::Fenced {});
    let after = request(
        &welcome,
        other_grant,
        4,
        RepositoryOperation::LeaseControl(LeaseControlOperation::List {}),
    )?;
    assert!(matches!(
        other.execute(after, Cancellation::default()).await?,
        RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases })
            if leases.leases().is_empty()
    ));
    other.close_session(&welcome.session_id).unwrap();
    timeout(WAIT, other.shutdown_and_drain()).await??;
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn independent_connection_controls_workers_on_distinct_worktrees() -> TestResult {
    let mut daemon = daemon().await?;
    let first = daemon.agent(0)?;
    let second = daemon.agent(1)?;
    let first_id = daemon.launched(&first, SLEEPER, "task-first", "first").await?;
    assert_eq!(daemon.ready().await?, first_id);
    let second_id = daemon.launched(&second, SLEEPER, "task-second", "second").await?;
    assert_eq!(daemon.ready().await?, second_id);
    let (other, _) = binding(&daemon.repository, daemon.markers.path())?;
    let welcome = welcome("session-multiple-worktrees")?;
    other.session_opened(&welcome)?;
    for (sequence, index, expected) in [(1, 0, &first_id), (2, 1, &second_id)] {
        let grant = agent_grants(&other, &welcome)?[index].clone();
        let listing = request(
            &welcome,
            grant.clone(),
            sequence,
            RepositoryOperation::LeaseControl(LeaseControlOperation::List {}),
        )?;
        let listed = match other.execute(listing, Cancellation::default()).await? {
            RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }) => {
                leases.leases().to_vec()
            }
            result => return Err(format!("unexpected list {result:?}").into()),
        };
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].lease_id, expected.as_str());
        assert_eq!(listed[0].worktree_path, daemon.repository.agents[index].display().to_string());
        let breaking = request(
            &welcome,
            grant,
            sequence + 2,
            RepositoryOperation::LeaseControl(LeaseControlOperation::Break {
                lease_id: expected.clone(),
            }),
        )?;
        assert!(matches!(
            other.execute(breaking, Cancellation::default()).await?,
            RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested { .. })
        ));
    }
    let mut terminals = BTreeSet::new();
    while terminals.len() < 2 {
        let frame = daemon.frame().await?;
        if let WorkerOutputUpdate::Finished { outcome } = frame.update() {
            assert_eq!(*outcome, WorkerOutcome::Fenced {});
            terminals.insert(frame.lease_id().clone());
        }
    }
    assert_eq!(terminals, BTreeSet::from([first_id, second_id]));
    other.close_session(&welcome.session_id).unwrap();
    timeout(WAIT, other.shutdown_and_drain()).await??;
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn independent_break_keeps_mutations_blocked_until_worker_exit() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let lease = daemon.launched(&agent, SLOW_STOP, "task-slow-stop", "input").await?;
    assert_eq!(daemon.ready().await?, lease);
    let (other, _) = binding(&daemon.repository, daemon.markers.path())?;
    let welcome = welcome("session-break-barrier")?;
    other.session_opened(&welcome)?;
    let grant = agent_grant(&other, &welcome)?;
    let listing = request(
        &welcome,
        grant.clone(),
        1,
        RepositoryOperation::LeaseControl(LeaseControlOperation::List {}),
    )?;
    let shared_id = match other.execute(listing, Cancellation::default()).await? {
        RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases })
            if leases.leases().len() == 1 =>
        {
            RemoteLeaseId::try_from(leases.leases()[0].lease_id.clone())?
        }
        result => return Err(format!("unexpected list {result:?}").into()),
    };
    let breaking = request(
        &welcome,
        grant,
        2,
        RepositoryOperation::LeaseControl(LeaseControlOperation::Break { lease_id: shared_id }),
    )?;
    assert!(matches!(
        other.execute(breaking, Cancellation::default()).await?,
        RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested { .. })
    ));
    let desktop_leases = Arc::new(LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock))?);
    let gate = LeaseMutationAdmission::new(Arc::clone(&daemon.repository.scope), desktop_leases);
    let admission = Arc::new(daemon.repository.scope.admit(&daemon.repository.main)?);
    assert!(matches!(
        gate.acquire(Arc::clone(&admission)),
        Err(Error::WorktreeOccupiedByAgent { .. })
    ));
    assert_eq!(outcome(&daemon.until_terminal(&lease).await?)?, WorkerOutcome::Fenced {});
    let guard = gate.acquire(admission)?;
    guard.release()?;
    other.close_session(&welcome.session_id).unwrap();
    timeout(WAIT, other.shutdown_and_drain()).await??;
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn another_worktree_does_not_inherit_the_shared_worker_lease() -> TestResult {
    let mut daemon = daemon().await?;
    let first = daemon.agent(0)?;
    let other = daemon.agent(1)?;
    let lease = daemon.launched(&first, SLEEPER, "task-first", "first").await?;
    assert_eq!(daemon.ready().await?, lease);
    assert!(daemon.listed(&other).await?.is_empty());
    assert!(daemon.listed(&daemon.grant(MAIN)?).await?.is_empty());
    let admission = Arc::new(daemon.repository.scope.admit(&daemon.repository.main)?);
    let shared = inspect_repository_lease(Arc::clone(&daemon.repository.scope), admission)?
        .ok_or("shared worker lease missing")?;
    let shared_id = RemoteLeaseId::try_from(shared.lease_id)?;
    let refused = failure(daemon.break_lease(&other, &shared_id).await?)?;
    assert_eq!(refused.code, RpcFailureCode::ExecutionFailed);
    assert_eq!(
        refused.typed.as_ref().ok_or("missing typed failure")?.code()?,
        Error::AgentLeaseNotFound { lease_id: shared_id.as_str().to_owned() }.code()
    );
    assert_eq!(daemon.listed(&first).await?.len(), 1);
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn unrelated_worktree_publication_lock_does_not_block_worker_list() -> TestResult {
    let mut daemon = daemon().await?;
    let first = daemon.agent(0)?;
    let other = daemon.agent(1)?;
    let lease = daemon.launched(&first, SLEEPER, "task-scoped-control", "scoped").await?;
    assert_eq!(daemon.ready().await?, lease);
    let metadata = git_engine::worktree_metadata_directory(
        daemon.repository.agents[1].to_str().ok_or("worktree path")?,
    )?;
    let lock_path = metadata.join(ADVISORY_LOCK_FILE);
    std::fs::write(&lock_path, b"")?;
    let publication = std::fs::File::options().read(true).write(true).open(lock_path)?;
    rustix::fs::flock(&publication, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;

    assert!(daemon.listed(&other).await?.is_empty());
    assert_eq!(daemon.listed(&first).await?.len(), 1);
    let refused = failure(daemon.break_lease(&other, &lease).await?)?;
    assert_eq!(
        refused.typed.as_ref().ok_or("missing typed failure")?.code()?,
        Error::AgentLeaseNotFound { lease_id: lease.as_str().to_owned() }.code()
    );

    drop(publication);
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn remote_break_refuses_a_normal_repository_mutation_lease() -> TestResult {
    let daemon = daemon().await?;
    let admission = Arc::new(daemon.repository.scope.admit(&daemon.repository.main)?);
    let held = hold_repository_lease(
        Arc::clone(&daemon.repository.scope),
        Arc::clone(&admission),
        "runtime",
        "mutation",
    )?;
    let lease = RemoteLeaseId::try_from(held.view().lease_id.clone())?;
    let main = daemon.grant(MAIN)?;
    assert!(daemon.listed(&main).await?.is_empty());
    let refused = failure(daemon.break_lease(&main, &lease).await?)?;
    assert_eq!(refused.code, RpcFailureCode::ExecutionFailed);
    let current = inspect_repository_lease(Arc::clone(&daemon.repository.scope), admission)?
        .ok_or("mutation lease vanished")?;
    assert_eq!(current.lease_id, held.view().lease_id);
    assert_eq!(current.state, RepositoryLeaseState::Active);
    held.release()?;
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn shared_break_fences_worker_despite_continuous_output() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let lease = daemon.launched(&agent, GATED_STREAM, "task-stream", "input").await?;
    assert_eq!(daemon.ready().await?, lease);
    std::fs::write(daemon.markers.path().join(STREAM_MARKER), b"")?;
    let streaming = daemon.frame().await?;
    assert_eq!(streaming.lease_id(), &lease);
    assert!(matches!(
        streaming.update(),
        WorkerOutputUpdate::Chunk { stream: WorkerStream::Stdout, text }
            if text.as_str().starts_with(FRAME)
    ));
    let (other, _) = binding(&daemon.repository, daemon.markers.path())?;
    let welcome = welcome("session-stream-control")?;
    other.session_opened(&welcome)?;
    let grant = agent_grant(&other, &welcome)?;
    let listing = request(
        &welcome,
        grant.clone(),
        1,
        RepositoryOperation::LeaseControl(LeaseControlOperation::List {}),
    )?;
    let shared_id = match other.execute(listing, Cancellation::default()).await? {
        RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases })
            if leases.leases().len() == 1 =>
        {
            RemoteLeaseId::try_from(leases.leases()[0].lease_id.clone())?
        }
        result => return Err(format!("unexpected stream lease list {result:?}").into()),
    };
    let breaking = request(
        &welcome,
        grant,
        2,
        RepositoryOperation::LeaseControl(LeaseControlOperation::Break { lease_id: shared_id }),
    )?;
    assert!(matches!(
        other.execute(breaking, Cancellation::default()).await?,
        RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested { .. })
    ));
    let frames = timeout(Duration::from_secs(2), daemon.until_terminal(&lease)).await??;
    assert_eq!(outcome(&frames)?, WorkerOutcome::Fenced {});
    other.close_session(&welcome.session_id).unwrap();
    timeout(WAIT, other.shutdown_and_drain()).await??;
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn stop_marker_read_error_fences_worker_and_surfaces_failure() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let lease = daemon.launched(&agent, SLEEPER, "task-stop-marker-error", "stop-marker").await?;
    assert_eq!(daemon.ready().await?, lease);
    let metadata = git_engine::worktree_metadata_directory(
        daemon.repository.agents[0].to_str().ok_or("worktree path")?,
    )?;
    let marker = metadata.join(STOP_REQUEST);
    std::os::unix::fs::symlink(daemon.markers.path(), &marker)?;
    let frames = timeout(FENCE_WAIT, daemon.until_terminal(&lease)).await??;
    assert_eq!(outcome(&frames)?, WorkerOutcome::Fenced {});
    std::fs::remove_file(&marker)?;
    daemon.client.close().await?;
    timeout(WAIT, daemon.serving).await???;
    let failure = timeout(WAIT, daemon.binding.shutdown_and_drain()).await?;
    assert!(matches!(
        failure,
        Err(Error::Validation { reason }) if reason == STOP_CONTROL_UNAVAILABLE
    ));
    Ok(())
}

#[tokio::test]
async fn shared_break_fences_worker_while_output_queue_is_full() -> TestResult {
    let repository = repository()?;
    let marker_dir = tempfile::tempdir()?;
    let (first, leases) = binding(&repository, marker_dir.path())?;
    let first_welcome = welcome("session-stalled-output")?;
    first.session_opened(&first_welcome)?;
    let grant = agent_grant(&first, &first_welcome)?;
    let frames = first.take_worker_output(&first_welcome)?.ok_or("missing worker output")?;
    let launching =
        request(&first_welcome, grant, 1, launch(STREAM, "task-stalled-output", "input")?)?;
    let lease = match first.execute(launching, Cancellation::default()).await? {
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { lease_id, .. }) => lease_id,
        other => return Err(format!("unexpected launch result {other:?}").into()),
    };
    first.response_delivered(&first_welcome.session_id, RequestId::new(1)?, true)?;
    tokio::time::sleep(OUTPUT_QUEUE_FILL).await;
    assert_eq!(leases.snapshot()?.len(), 1);
    let (other, _) = binding(&repository, marker_dir.path())?;
    let other_welcome = welcome("session-stalled-output-control")?;
    other.session_opened(&other_welcome)?;
    let other_grant = agent_grant(&other, &other_welcome)?;
    let breaking = request(
        &other_welcome,
        other_grant,
        1,
        RepositoryOperation::LeaseControl(LeaseControlOperation::Break { lease_id: lease.clone() }),
    )?;
    assert!(matches!(
        other.execute(breaking, Cancellation::default()).await?,
        RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested { lease_id })
            if lease_id == lease
    ));
    timeout(FENCE_WAIT, lease_drained(&leases)).await??;
    drop(frames);
    first.close_session(&first_welcome.session_id).unwrap();
    other.close_session(&other_welcome.session_id).unwrap();
    timeout(WAIT, first.shutdown_and_drain()).await??;
    timeout(WAIT, other.shutdown_and_drain()).await??;
    Ok(())
}

#[tokio::test]
async fn advisory_release_failure_preserves_remote_exit_and_output() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let lease = daemon.launched(&agent, RELEASE, "task-release", "input").await?;
    assert_eq!(daemon.ready().await?, lease);
    let advisory = git_engine::worktree_metadata_directory(
        daemon.repository.agents[0].to_str().ok_or("agent path")?,
    )?
    .join(ADVISORY_FILE);
    assert!(advisory.is_file());
    std::fs::write(&advisory, b"{malformed")?;
    std::fs::write(daemon.markers.path().join(RELEASE_MARKER), b"")?;
    let frames = daemon.until_terminal(&lease).await?;
    assert!(frames.len() >= 2, "remote process output population");
    assert_eq!(stdout(&frames), FAST_TEXT);
    assert_eq!(outcome(&frames)?, WorkerOutcome::Exited { code: RELEASE_EXIT_CODE });
    assert!(!advisory.exists());
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn fifth_launch_is_refused_before_spawn_and_disconnect_drains_all_four() -> TestResult {
    let mut daemon = daemon().await?;
    let mut launched = BTreeSet::new();
    for index in 0..MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION {
        let grant = daemon.agent(index)?;
        let task = format!("task-{index}");
        launched.insert(daemon.launched(&grant, SLEEPER, &task, &format!("w{index}")).await?);
    }
    let fifth = daemon.agent(MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION)?;
    let mut ready = BTreeSet::new();
    for _ in 0..MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION {
        ready.insert(daemon.ready().await?);
    }
    assert_eq!(launched.len(), MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION);
    assert_eq!(ready, launched);
    let before = markers(daemon.markers.path())?;
    assert_eq!(before.len(), launched.len());
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, launched.len());
    let attempt = daemon.request(&fifth, launch(SLEEPER, "task-fifth", "w-fifth")?).await?;
    let refused = failure(attempt)?;
    assert_eq!(refused.code, RpcFailureCode::ExecutionFailed);
    assert!(refused.data.is_none());
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, launched.len());
    assert_eq!(daemon.leases.snapshot()?.len(), launched.len());
    assert!(daemon.listed(&fifth).await?.is_empty());
    assert_eq!(daemon.listed(&daemon.agent(0)?).await?.len(), 1);
    assert_eq!(markers(daemon.markers.path())?, before);
    assert!(!daemon.markers.path().join("w-fifth").exists());
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn foreign_leases_unknown_profiles_and_unknown_ids_are_refused() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let main = daemon.grant(MAIN)?;
    let missing = failure(daemon.request(&agent, launch(MISSING, "task-missing", "x")?).await?)?;
    assert_eq!(missing.code, RpcFailureCode::ExecutionFailed);
    assert!(daemon.leases.snapshot()?.is_empty());
    let lease = daemon.launched(&agent, SLEEPER, "task-scoped", "scoped").await?;
    assert_eq!(daemon.ready().await?, lease);
    assert_eq!(daemon.listed(&agent).await?.len(), 1);
    assert!(daemon.listed(&main).await?.is_empty());
    assert!(daemon.listed(&daemon.agent(1)?).await?.is_empty());
    let second = daemon.request(&agent, launch(SLEEPER, "task-second", "second")?).await?;
    let occupied = failure(second)?;
    assert_eq!(occupied.code, RpcFailureCode::WorktreeOccupiedByAgent);
    assert_eq!(occupied.data.ok_or("missing occupied payload")?.task_id, "task-scoped");
    assert!(!daemon.markers.path().join("second").exists());
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 1);
    let foreign = failure(daemon.break_lease(&main, &lease).await?)?;
    assert_eq!(foreign.code, RpcFailureCode::ExecutionFailed);
    let unknown = RemoteLeaseId::try_from(UNKNOWN_LEASE.to_owned())?;
    let absent = failure(daemon.break_lease(&agent, &unknown).await?)?;
    assert_eq!(absent.code, RpcFailureCode::ExecutionFailed);
    let snapshot = daemon.leases.snapshot()?;
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].lease_id.to_hex(), lease.as_str());
    assert_eq!(daemon.listed(&agent).await?[0].status, AgentLeaseStatus::Active);
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn revoked_grant_cancels_its_worker_and_still_delivers_one_terminal() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let lease = daemon.launched(&agent, SLEEPER, "task-revoked", "revoked").await?;
    assert_eq!(daemon.ready().await?, lease);
    assert_eq!(daemon.leases.snapshot()?.len(), 1);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 1);
    assert!(timeout(WAIT, daemon.binding.revoke_grant(&daemon.session(), &agent)).await??);
    let frames = daemon.until_terminal(&lease).await?;
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].sequence().value(), 2);
    let outcome = outcome(&frames)?;
    assert_ne!(outcome, WorkerOutcome::Exited { code: 0 });
    assert_ne!(outcome, WorkerOutcome::LaunchFailed {});
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 0);
    assert!(daemon.leases.snapshot()?.is_empty());
    let other = daemon.agent(1)?;
    let lease = daemon.launched(&other, SLEEPER, "task-unrevoked", "unrevoked").await?;
    assert_eq!(daemon.ready().await?, lease);
    assert_eq!(daemon.binding.active_workers(&daemon.session())?, 1);
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn remote_worker_revocation_retains_lease_until_clean_vm_stop() -> TestResult {
    let gate = Arc::new(Notify::new());
    let stopping = Arc::new(AtomicBool::new(false));
    let backend: Arc<dyn ContainedWorkerBackend> = Arc::new(DelayedVmBackend {
        gate: Arc::clone(&gate),
        starts: Arc::new(AtomicUsize::new(0)),
        started: Arc::new(AtomicBool::new(false)),
        stopping: Arc::clone(&stopping),
        stopped: Arc::new(AtomicBool::new(false)),
    });
    let mut daemon = daemon_with_backend(Some(backend)).await?;
    let grant = daemon.agent(0)?;
    let lease = daemon.launched(&grant, SLEEPER, "task-contained", "input").await?;
    let binding = daemon.binding.clone();
    let session = daemon.session();
    let revocation = tokio::spawn(async move { binding.revoke_grant(&session, &grant).await });
    timeout(WAIT, async {
        while !stopping.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    let held = daemon.leases.snapshot()?;
    assert_eq!(held.len(), 1);
    assert!(!revocation.is_finished());
    gate.notify_one();
    assert!(timeout(WAIT, revocation).await???);
    let frames = daemon.until_terminal(&lease).await?;
    assert_eq!(frames.len(), 1);
    assert!(daemon.leases.snapshot()?.is_empty());
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn occupied_worktree_removal_stays_typed_until_the_broken_worker_drains() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let lease = daemon.launched(&agent, SLEEPER, "task-occupier", "occupier").await?;
    assert_eq!(daemon.ready().await?, lease);
    assert_eq!(daemon.listed(&agent).await?.len(), 1);
    for broken in [false, true] {
        if broken {
            match daemon.break_lease(&agent, &lease).await? {
                RpcResponse::Success(RpcSuccess {
                    result:
                        RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested { lease_id }),
                    ..
                }) => assert_eq!(lease_id, lease),
                other => return Err(format!("unexpected break response {other:?}").into()),
            }
        }
        let refused = failure(daemon.remove_agent_worktree().await?)?;
        assert_eq!(refused.code, RpcFailureCode::WorktreeOccupiedByAgent);
        let occupied = refused.data.ok_or("missing occupied payload")?;
        assert_eq!(occupied.task_id, "task-occupier");
        assert!(occupied.owner.starts_with("remote:"));
        assert!(daemon.repository.agents[0].join("file.txt").is_file());
    }
    let frames = daemon.until_terminal(&lease).await?;
    assert_eq!(outcome(&frames)?, WorkerOutcome::Fenced {});
    assert!(daemon.listed(&agent).await?.is_empty());
    assert!(matches!(
        daemon.remove_agent_worktree().await?,
        RpcResponse::Success(RpcSuccess {
            result: RepositoryResult::Mutation(MutationResult::RemoveWorktree(_)),
            ..
        })
    ));
    assert!(!daemon.repository.agents[0].exists());
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn remote_worker_holds_repository_lease_until_it_drains() -> TestResult {
    let mut daemon = daemon().await?;
    let agent = daemon.agent(0)?;
    let lease = daemon.launched(&agent, SLEEPER, "lease-holder", "lease-holder").await?;
    assert_eq!(daemon.ready().await?, lease);
    let admission = Arc::new(daemon.repository.scope.admit(&daemon.repository.main)?);
    let occupied = hold_repository_lease(
        Arc::clone(&daemon.repository.scope),
        Arc::clone(&admission),
        "local",
        "mutation",
    );
    assert!(matches!(occupied, Err(Error::WorktreeOccupiedByAgent { .. })));
    assert!(daemon.binding.revoke_grant(&daemon.session(), &agent).await?);
    daemon.until_terminal(&lease).await?;
    let hold = hold_repository_lease(
        Arc::clone(&daemon.repository.scope),
        admission,
        "local",
        "mutation",
    )?;
    hold.release()?;
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn broken_cached_repository_lease_refuses_another_worktree_worker() -> TestResult {
    let mut daemon = daemon().await?;
    let first = daemon.agent(0)?;
    let second = daemon.agent(1)?;
    let lease = daemon.launched(&first, SLEEPER, "first-task", "first-worker").await?;
    assert_eq!(daemon.ready().await?, lease);
    let admission = Arc::new(daemon.repository.scope.admit(&daemon.repository.main)?);
    let held =
        inspect_repository_lease(Arc::clone(&daemon.repository.scope), Arc::clone(&admission))?
            .ok_or("missing repository lease")?;
    assert_eq!(held.state, RepositoryLeaseState::Active);
    let broken =
        break_repository_lease(Arc::clone(&daemon.repository.scope), admission, &held.lease_id)?;
    assert_eq!(broken.state, RepositoryLeaseState::Broken);
    let refused =
        failure(daemon.request(&second, launch(SLEEPER, "second-task", "second-worker")?).await?)?;
    assert_eq!(refused.code, RpcFailureCode::ExecutionFailed);
    assert!(!daemon.markers.path().join("second-worker").exists());
    daemon.disconnect_and_drain().await
}

#[tokio::test]
async fn reused_slot_acknowledgement_never_overtakes_an_unwritten_terminal() -> TestResult {
    let mut daemon = daemon().await?;
    let full = MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION;
    let mut launched = BTreeSet::new();
    for index in 0..full {
        let grant = daemon.agent(index)?;
        launched.insert(daemon.launched(&grant, FAST, &format!("task-{index}"), "x").await?);
    }
    assert_eq!(launched.len(), full);
    let initial = launched.clone();
    let fifth = daemon.agent(full)?;
    let attempts = timeout(WAIT, async {
        loop {
            match daemon.request(&fifth, launch(FAST, "task-reused", "x")?).await? {
                RpcResponse::Success(RpcSuccess {
                    result:
                        RepositoryResult::WorkerControl(WorkerControlResult::Launched {
                            lease_id, ..
                        }),
                    ..
                }) => return TestResult::Ok(lease_id),
                RpcResponse::Failure(refused) => {
                    assert_eq!(refused.error.code, RpcFailureCode::ExecutionFailed);
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                other => return Err(format!("unexpected launch response {other:?}").into()),
            }
        }
    });
    launched.insert(attempts.await??);
    assert_eq!(launched.len(), full + 1);
    let mut terminals = BTreeSet::new();
    while terminals.len() < launched.len() {
        let frame = daemon.frame().await?;
        if frame.update().is_terminal() {
            if terminals.is_empty() {
                assert!(initial.contains(frame.lease_id()));
            }
            assert!(terminals.insert(frame.lease_id().clone()), "one terminal per lease");
        }
    }
    assert_eq!(terminals, launched);
    daemon.disconnect_and_drain().await
}

fn welcome(session: &str) -> TestResult<ServerWelcome> {
    Ok(ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("nonce-1234567890123456".to_owned())?,
        session_id: RemoteSessionId::try_from(session.to_owned())?,
        incarnation: RemoteIncarnationId::try_from("daemon-1234567890123456".to_owned())?,
        daemon_version: text("test")?,
        request_bytes: 4096,
        response_bytes: 4096,
    })
}

fn request(
    welcome: &ServerWelcome,
    grant_id: RemoteGrantId,
    number: u64,
    params: RepositoryOperation,
) -> TestResult<RpcRequest<RepositoryOperation>> {
    Ok(RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        id: RequestId::new(number)?,
        grant_id,
        method: params.method(),
        params,
    })
}

fn agent_grant(binding: &DaemonReadBinding, welcome: &ServerWelcome) -> TestResult<RemoteGrantId> {
    Ok(agent_grants(binding, welcome)?.remove(0))
}

fn agent_grants(
    binding: &DaemonReadBinding,
    welcome: &ServerWelcome,
) -> TestResult<Vec<RemoteGrantId>> {
    let grants = binding.repository_grants(welcome)?.ok_or("missing grants")?;
    assert_eq!(grants.repositories.len(), 1 + AGENT_WORKTREES);
    let mut agents = Vec::with_capacity(AGENT_WORKTREES);
    for index in 0..AGENT_WORKTREES {
        let label = agent_label(index);
        let found = grants.repositories.iter().find(|entry| entry.label.as_str() == label);
        agents.push(found.ok_or("missing grant")?.grant_id.clone());
    }
    assert_eq!(agents.len(), AGENT_WORKTREES);
    Ok(agents)
}

fn cancelled() -> Cancellation {
    let cancellation = Cancellation::default();
    cancellation.request();
    cancellation
}

fn is_cancelled<T>(result: &shared_errors::Result<T>) -> bool {
    matches!(result, Err(Error::JobCancelled { .. }))
}

async fn lease_drained(leases: &LeaseService) -> TestResult {
    timeout(WAIT, async {
        while !leases.snapshot().is_ok_and(|snapshot| snapshot.is_empty()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn pre_cancelled_launch_and_break_have_no_effect() -> TestResult {
    let repository = repository()?;
    let marker_dir = tempfile::tempdir()?;
    let (binding, leases) = binding(&repository, marker_dir.path())?;
    let welcome = welcome("session-cancelled-worker")?;
    binding.session_opened(&welcome)?;
    let grant = agent_grant(&binding, &welcome)?;
    let _frames = binding.take_worker_output(&welcome)?.ok_or("missing worker output")?;
    let early = request(&welcome, grant.clone(), 1, launch(SLEEPER, "task-early", "early")?)?;
    let refused = binding.execute(early, cancelled()).await;
    assert!(is_cancelled(&refused), "a cancelled launch must not spawn: {refused:?}");
    assert_eq!(binding.active_workers(&welcome.session_id)?, 0);
    assert!(leases.snapshot()?.is_empty());
    assert!(markers(marker_dir.path())?.is_empty());
    let launching = request(&welcome, grant.clone(), 2, launch(SLEEPER, "task-held", "held")?)?;
    let lease = match binding.execute(launching, Cancellation::default()).await? {
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { lease_id, .. }) => lease_id,
        other => return Err(format!("unexpected launch result {other:?}").into()),
    };
    binding.response_delivered(&welcome.session_id, RequestId::new(2)?, true)?;
    let before = leases.snapshot()?;
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].lease_id.to_hex(), lease.as_str());
    assert_eq!(before[0].status, LeaseStatus::Active);
    let operation = LeaseControlOperation::Break { lease_id: lease.clone() };
    let breaking =
        request(&welcome, grant.clone(), 3, RepositoryOperation::LeaseControl(operation))?;
    let refused = binding.execute(breaking, cancelled()).await;
    assert!(is_cancelled(&refused), "a cancelled break must not fence: {refused:?}");
    let after = leases.snapshot()?;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].lease_id, before[0].lease_id);
    assert_eq!(after[0].fence, before[0].fence);
    assert_eq!(after[0].status, LeaseStatus::Active);
    let listing = LeaseControlOperation::List {};
    let list = request(&welcome, grant, 4, RepositoryOperation::LeaseControl(listing))?;
    let refused = binding.execute(list, cancelled()).await;
    assert!(is_cancelled(&refused), "a cancelled list must not run: {refused:?}");
    assert_eq!(binding.active_workers(&welcome.session_id)?, 1);
    binding.close_session(&welcome.session_id).unwrap();
    timeout(WAIT, binding.shutdown_and_drain()).await??;
    assert!(leases.snapshot()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn capacity_stays_held_until_the_terminal_is_written() -> TestResult {
    let repository = repository()?;
    let marker_dir = tempfile::tempdir()?;
    let (binding, leases) = binding(&repository, marker_dir.path())?;
    let welcome = welcome("session-delayed-terminal")?;
    binding.session_opened(&welcome)?;
    let grants = agent_grants(&binding, &welcome)?;
    let mut frames = binding.take_worker_output(&welcome)?.ok_or("missing worker output")?;
    let mut number = 0;
    for grant in grants.iter().take(MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION) {
        number += 1;
        let task = format!("task-{number}");
        let launching = request(&welcome, grant.clone(), number, launch(FAST, &task, "x")?)?;
        binding.execute(launching, Cancellation::default()).await?;
        binding.response_delivered(&welcome.session_id, RequestId::new(number)?, true)?;
    }
    let full = MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION;
    assert_eq!(binding.active_workers(&welcome.session_id)?, full);
    lease_drained(&leases).await?;
    assert_eq!(binding.active_workers(&welcome.session_id)?, full, "terminals are unwritten");
    let fifth = grants.get(full).ok_or("missing fifth grant")?.clone();
    number += 1;
    let early = request(&welcome, fifth.clone(), number, launch(FAST, "task-early", "x")?)?;
    let refused = binding.execute(early, Cancellation::default()).await;
    assert!(
        matches!(&refused, Err(Error::Validation { reason }) if reason == WORKER_CAPACITY),
        "a slot must not free before its terminal: {refused:?}"
    );
    assert!(leases.snapshot()?.is_empty());
    let mut written = Vec::new();
    while written.is_empty() {
        let frame = timeout(WAIT, frames.next()).await??;
        if frame.update().is_terminal() {
            written.push(frame);
        }
    }
    assert_eq!(written.len(), 1);
    assert_eq!(binding.active_workers(&welcome.session_id)?, full - 1);
    number += 1;
    let reused = request(&welcome, fifth, number, launch(FAST, "task-reused", "x")?)?;
    let result = binding.execute(reused, Cancellation::default()).await?;
    assert!(
        matches!(result, RepositoryResult::WorkerControl(WorkerControlResult::Launched { .. })),
        "the written terminal must free one slot"
    );
    assert_eq!(binding.active_workers(&welcome.session_id)?, full);
    binding.close_session(&welcome.session_id).unwrap();
    timeout(WAIT, binding.shutdown_and_drain()).await??;
    assert!(leases.snapshot()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn undelivered_acknowledgement_cancels_and_drains_without_output() -> TestResult {
    let repository = repository()?;
    let marker_dir = tempfile::tempdir()?;
    let (binding, leases) = binding(&repository, marker_dir.path())?;
    let welcome = welcome("session-undelivered-123")?;
    binding.session_opened(&welcome)?;
    let grant = agent_grant(&binding, &welcome)?;
    let mut frames = binding.take_worker_output(&welcome)?.ok_or("missing worker output")?;
    let launching =
        request(&welcome, grant, 1, launch(SLEEPER, "task-undelivered", "undelivered")?)?;
    let lease = match binding.execute(launching, Cancellation::default()).await? {
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { lease_id, .. }) => lease_id,
        other => return Err(format!("unexpected launch result {other:?}").into()),
    };
    let snapshot = leases.snapshot()?;
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].lease_id.to_hex(), lease.as_str());
    assert_eq!(binding.active_workers(&welcome.session_id)?, 1);
    binding.response_delivered(&welcome.session_id, RequestId::new(1)?, false)?;
    binding.close_session(&welcome.session_id).unwrap();
    timeout(WAIT, binding.shutdown_and_drain()).await??;
    assert!(leases.snapshot()?.is_empty());
    assert!(matches!(
        timeout(WAIT, frames.next()).await?,
        Err(Error::RemoteTransport { reason }) if reason == WORKER_OUTPUT_STREAM_CLOSED
    ));
    Ok(())
}

#[tokio::test]
async fn revoking_grant_before_launch_response_drains_worker() -> TestResult {
    let repository = repository()?;
    let marker_dir = tempfile::tempdir()?;
    let (binding, leases) = binding(&repository, marker_dir.path())?;
    let welcome = welcome("session-revoke-before-response")?;
    binding.session_opened(&welcome)?;
    let grant = agent_grant(&binding, &welcome)?;
    let launching =
        request(&welcome, grant.clone(), 1, launch(SLEEPER, "task-revoked", "revoked")?)?;
    let result = binding.execute(launching, Cancellation::default()).await?;
    assert!(matches!(
        result,
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { .. })
    ));
    let active_before_revoke = binding.active_workers(&welcome.session_id)?;
    assert!(active_before_revoke >= 1);
    let leases_before_revoke = leases.snapshot()?;
    assert!(!leases_before_revoke.is_empty());

    assert!(binding.revoke_grant(&welcome.session_id, &grant).await?);

    timeout(WAIT, async {
        while binding.active_workers(&welcome.session_id)? > 0 {
            tokio::task::yield_now().await;
        }
        Ok::<(), Error>(())
    })
    .await??;
    assert!(leases.snapshot()?.is_empty());
    binding.close_session(&welcome.session_id).unwrap();
    timeout(WAIT, binding.shutdown_and_drain()).await??;
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn acknowledged_launch_revoked_before_forwarder_poll_delivers_terminal() -> TestResult {
    let repository = repository()?;
    let marker_dir = tempfile::tempdir()?;
    let (binding, leases) = binding(&repository, marker_dir.path())?;
    let welcome = welcome("session-acknowledged-revoke")?;
    binding.session_opened(&welcome)?;
    let grant = agent_grant(&binding, &welcome)?;
    let mut frames = binding.take_worker_output(&welcome)?.ok_or("missing worker output")?;
    let launching = request(
        &welcome,
        grant.clone(),
        1,
        launch(SLEEPER, "task-acknowledged-revoke", "acknowledged")?,
    )?;
    let lease = match binding.execute(launching, Cancellation::default()).await? {
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { lease_id, .. }) => lease_id,
        other => return Err(format!("unexpected launch result {other:?}").into()),
    };
    assert_eq!(leases.snapshot()?.len(), 1);
    binding.response_delivered(&welcome.session_id, RequestId::new(1)?, true)?;
    assert!(binding.revoke_grant(&welcome.session_id, &grant).await?);
    let terminal = timeout(WAIT, frames.next()).await??;
    assert_eq!(terminal.lease_id(), &lease);
    assert_eq!(terminal.sequence().value(), 1);
    assert!(terminal.update().is_terminal());
    assert!(leases.snapshot()?.is_empty());
    binding.close_session(&welcome.session_id).unwrap();
    timeout(WAIT, binding.shutdown_and_drain()).await??;
    Ok(())
}

#[tokio::test]
async fn lease_fenced_before_admission_sends_launch_failed_and_drains_cleanly() -> TestResult {
    let repository = repository()?;
    let marker_dir = tempfile::tempdir()?;
    let (binding, _) = binding_with_clock(
        &repository,
        marker_dir.path(),
        Arc::new(ExpireBeforeAdmissionClock::default()),
    )?;
    let welcome = welcome("session-fenced-before-admission")?;
    binding.session_opened(&welcome)?;
    let grant = agent_grant(&binding, &welcome)?;
    let mut frames = binding.take_worker_output(&welcome)?.ok_or("missing worker output")?;
    let launching = request(&welcome, grant, 1, launch(FAST, "task-fenced", "input")?)?;
    let launched = binding.execute(launching, Cancellation::default()).await?;
    assert!(matches!(
        launched,
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { .. })
    ));
    assert_eq!(binding.active_workers(&welcome.session_id)?, 1);
    binding.response_delivered(&welcome.session_id, RequestId::new(1)?, true)?;
    let frame = timeout(WAIT, frames.next()).await??;
    assert!(matches!(
        frame.update(),
        WorkerOutputUpdate::Finished { outcome: WorkerOutcome::LaunchFailed {} }
    ));
    assert_eq!(binding.active_workers(&welcome.session_id)?, 0);
    binding.close_session(&welcome.session_id).unwrap();
    timeout(WAIT, binding.shutdown_and_drain()).await??;
    Ok(())
}

#[tokio::test]
async fn launch_under_another_sessions_grant_is_refused_before_spawn() -> TestResult {
    let repository = repository()?;
    let marker_dir = tempfile::tempdir()?;
    let (binding, leases) = binding(&repository, marker_dir.path())?;
    let first = welcome("session-first-worker-12")?;
    let second = welcome("session-second-worker-1")?;
    binding.session_opened(&first)?;
    binding.session_opened(&second)?;
    let own = agent_grant(&binding, &first)?;
    let foreign = agent_grant(&binding, &second)?;
    assert_ne!(own, foreign);
    let refused = request(&first, foreign, 1, launch(SLEEPER, "task-foreign", "foreign")?)?;
    assert!(binding.execute(refused, Cancellation::default()).await.is_err());
    assert_eq!(binding.active_workers(&first.session_id)?, 0);
    assert_eq!(binding.active_workers(&second.session_id)?, 0);
    assert!(leases.snapshot()?.is_empty());
    assert!(markers(marker_dir.path())?.is_empty());
    let accepted = request(&first, own, 2, launch(SLEEPER, "task-own", "own")?)?;
    assert!(binding.execute(accepted, Cancellation::default()).await.is_ok());
    assert_eq!(binding.active_workers(&first.session_id)?, 1);
    assert_eq!(leases.snapshot()?.len(), 1);
    binding.close_session(&first.session_id).unwrap();
    binding.close_session(&second.session_id).unwrap();
    timeout(WAIT, binding.shutdown_and_drain()).await??;
    assert!(leases.snapshot()?.is_empty());
    Ok(())
}

const DRAINED_READY_FRAME: usize = 1;
const GUEST_PROTOCOL_RESERVED_UPDATES: usize = 2;
const PENDING_FRAME_IN_FLIGHT: usize = 1;
const STREAM_EVENT_BUDGET: usize = MAX_PENDING_WORKER_FRAMES
    + DRAINED_READY_FRAME
    + GUEST_PROTOCOL_RESERVED_UPDATES
    + PENDING_FRAME_IN_FLIGHT;
const OUTPUT_UPDATES: usize = MIN_GUEST_OUTPUT_UPDATES + STREAM_EVENT_BUDGET;
const GUEST_LEASE_CAPACITY: usize = 2;
const GRANT_COUNT: usize = 2;
const PROTOCOL_LIMIT: usize = 4096;
const POLL: Duration = Duration::from_millis(10);
const ROOT_LABEL: &str = "main";
const WORKTREE_LABEL: &str = "agent";
const GUEST_EXECUTABLE: &str = "/bin/sh";
const PROFILE: &str = "guest-profile";
const TASK: &str = "guest-task";
const INPUT: &str = "task-input";
const SESSION: &str = "0123456789abcdef0123456789abcdef";
const GUEST_READY: &str = "guest ready\n";
const REQUEST: u64 = 1;
const PROFILE_REQUEST: u64 = 2;
const BLOCKED_MUTATION_FILE: &str = "ignored.txt";
const SINGLE_WORKER_COUNT: usize = 1;
const STAGED_REQUEST: u64 = PROFILE_REQUEST + 1;
const STAGED_MANIFEST: &[u8] = b"staged guest manifest";
const APP_DATA_DIRECTORY: &str = "gitvane-data";

struct Fixture {
    _root: TempDir,
    worktree: PathBuf,
    scope: Arc<RepositoryScope>,
    binding: DaemonReadBinding,
    scheduler: GitScheduler,
    leases: Arc<LeaseService>,
    welcome: ServerWelcome,
}

fn fixture_text(value: &str) -> TestResult<ProtocolText> {
    Ok(ProtocolText::try_from(value.to_owned())?)
}

fn session_id() -> shared_errors::Result<MicroVmSessionId> {
    MicroVmSessionId::try_from(SESSION.to_owned())
}

fn report(clean: bool) -> shared_errors::Result<TeardownReport> {
    Ok(TeardownReport {
        session_id: session_id()?,
        scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
        guest_stopped: clean,
        sidecars_reaped: clean,
        mounts_released: clean,
        overlay_removed: clean,
        residue: Vec::new(),
    })
}

fn fixture(backend: Arc<dyn ContainedWorkerBackend>) -> TestResult<Fixture> {
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path())?;
    std::fs::write(root.path().join("file.txt"), GUEST_READY)?;
    let mut index = repo.index()?;
    index.add_path(Path::new("file.txt"))?;
    index.write()?;
    let tree = repo.find_tree(index.write_tree()?)?;
    let signature = git2::Signature::now("Fixture", "fixture@example.test")?;
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])?;
    let main = root.path().canonicalize()?;
    git_engine::add_worktree(
        main.to_str().ok_or("main path")?,
        WORKTREE_LABEL,
        WORKTREE_LABEL,
        WORKTREE_LABEL,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )?;
    let worktree = main.join(WORKTREE_LABEL);
    let scope = Arc::new(RepositoryScope::default());
    for path in [&main, &worktree] {
        scope.grant_repository_identity(
            repository_identity_from_directory(path)?,
            path,
            GrantSource::UserDialog,
        )?;
    }
    let leases = Arc::new(LeaseService::new(GUEST_LEASE_CAPACITY, Arc::new(SystemLeaseClock))?);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let binding = DaemonReadBinding::with_repositories(
        Arc::clone(&scope),
        scheduler.clone(),
        ReadServices::default(),
        Arc::clone(&leases),
        root.path().join(".git/data"),
        vec![
            (fixture_text(ROOT_LABEL)?, Arc::new(scope.admit(&main)?)),
            (fixture_text(WORKTREE_LABEL)?, Arc::new(scope.admit(&worktree)?)),
        ],
    )?;
    let profile = WorkerProfile {
        profile_id: WorkerProfileId::try_from(PROFILE.to_owned())?,
        label: WorkerProfileLabel::try_from(PROFILE.to_owned())?,
    };
    let process =
        WorkerProcessProfile::new(PathBuf::from(GUEST_EXECUTABLE), Vec::new(), Vec::new())?;
    let limits = WorkerProcessLimits {
        max_runtime: TTL,
        termination_grace: HEARTBEAT,
        drain_deadline: WAIT,
        output_updates: OUTPUT_UPDATES,
    };
    let host = WorkerHost::new(vec![(profile, process)], limits, TTL, HEARTBEAT)?
        .with_contained_backend(backend);
    let binding = binding.with_worker_host(host);
    let welcome = ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("nonce-1234567890123456".to_owned())?,
        session_id: RemoteSessionId::try_from("session-worker-containment".to_owned())?,
        incarnation: RemoteIncarnationId::try_from("daemon-1234567890123456".to_owned())?,
        daemon_version: fixture_text("test")?,
        request_bytes: PROTOCOL_LIMIT,
        response_bytes: PROTOCOL_LIMIT,
    };
    binding.session_opened(&welcome)?;
    Ok(Fixture { _root: root, worktree, scope, binding, scheduler, leases, welcome })
}

impl Fixture {
    fn grant(&self) -> TestResult<shared_types::remote_protocol::RemoteGrantId> {
        let catalog = self.binding.repository_grants(&self.welcome)?.ok_or("missing grants")?;
        assert_eq!(catalog.repositories.len(), GRANT_COUNT);
        let grant = catalog
            .repositories
            .iter()
            .find(|entry| entry.label.as_str() == WORKTREE_LABEL)
            .ok_or("missing worktree grant")?;
        Ok(grant.grant_id.clone())
    }

    fn request(
        &self,
        operation: WorkerControlOperation,
        id: u64,
    ) -> TestResult<RpcRequest<RepositoryOperation>> {
        let params = RepositoryOperation::WorkerControl(operation);
        Ok(RpcRequest {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: self.welcome.session_id.clone(),
            incarnation: self.welcome.incarnation.clone(),
            id: RequestId::new(id)?,
            grant_id: self.grant()?,
            method: params.method(),
            params,
        })
    }

    fn launch(&self) -> TestResult<RpcRequest<RepositoryOperation>> {
        self.launch_with_id(REQUEST)
    }

    fn launch_with_id(&self, id: u64) -> TestResult<RpcRequest<RepositoryOperation>> {
        self.request(
            WorkerControlOperation::Launch {
                profile_id: WorkerProfileId::try_from(PROFILE.to_owned())?,
                task_id: WorkerTaskId::try_from(TASK.to_owned())?,
                input: WorkerTaskInput::try_from(INPUT.to_owned())?,
            },
            id,
        )
    }

    fn repository_lease(
        &self,
    ) -> TestResult<workspace_runtime::repository_lease_admin::RepositoryLeaseView> {
        let admission = Arc::new(self.scope.admit(&self.worktree)?);
        Ok(inspect_repository_lease(Arc::clone(&self.scope), admission)?
            .ok_or("missing repository lease")?)
    }
}

struct TestBackend {
    session: Mutex<Option<TestSession>>,
    started: Arc<AtomicBool>,
    staged_manifest: Option<PathBuf>,
}

struct TestSession {
    id: MicroVmSessionId,
    stopping: Arc<AtomicBool>,
    stop_gate: Arc<Notify>,
    clean: bool,
    ready: bool,
    stream: bool,
    sequence: u64,
    protocol: GuestTaskProtocol,
    channel: Cursor<Vec<u8>>,
    request: Vec<u8>,
}

impl TestBackend {
    fn new(clean: bool) -> TestResult<BackendHandles> {
        Self::with_stream(clean, false)
    }

    fn with_stream(clean: bool, stream: bool) -> TestResult<BackendHandles> {
        Self::with_stream_and_manifest(clean, stream, None)
    }

    fn with_staged_manifest(path: PathBuf) -> TestResult<BackendHandles> {
        Self::with_stream_and_manifest(true, false, Some(path))
    }

    fn with_stream_and_manifest(
        clean: bool,
        stream: bool,
        staged_manifest: Option<PathBuf>,
    ) -> TestResult<BackendHandles> {
        let started = Arc::new(AtomicBool::new(false));
        let stopping = Arc::new(AtomicBool::new(false));
        let stop_gate = Arc::new(Notify::new());
        let backend = Arc::new(Self {
            session: Mutex::new(Some(TestSession {
                id: session_id()?,
                stopping: Arc::clone(&stopping),
                stop_gate: Arc::clone(&stop_gate),
                clean,
                ready: false,
                stream,
                sequence: REQUEST,
                protocol: GuestTaskProtocol::new(),
                channel: guest_ack_channel(),
                request: Vec::new(),
            })),
            started: Arc::clone(&started),
            staged_manifest,
        });
        Ok((backend, started, stopping, stop_gate))
    }
}

impl ContainedWorkerBackend for TestBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        if task.profile().executable() != Path::new(GUEST_EXECUTABLE) {
            return Err(WorkerError::Operation(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            }));
        }
        if let Some(path) = &self.staged_manifest {
            match std::fs::read(path) {
                Ok(bytes) if bytes == STAGED_MANIFEST => {}
                Ok(_) => {
                    return Err(WorkerError::Operation(Error::MicroVmRefused {
                        stage: MicroVmStage::Artifact,
                        reason: MicroVmRefusal::InvalidGuestDigest,
                    }));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Err(WorkerError::Operation(Error::MicroVmRefused {
                        stage: MicroVmStage::Artifact,
                        reason: MicroVmRefusal::GuestLayerUnavailable,
                    }));
                }
                Err(_) => {
                    return Err(WorkerError::Operation(Error::MicroVmRefused {
                        stage: MicroVmStage::Artifact,
                        reason: MicroVmRefusal::InvalidGuestDigest,
                    }));
                }
            }
        }
        Ok(())
    }

    fn session_id(&self) -> shared_errors::Result<MicroVmSessionId> {
        session_id()
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        self.started.store(true, Ordering::Release);
        Box::pin(async {
            let session = self
                .session
                .lock()
                .map_err(|_| Error::MicroVmRefused {
                    stage: MicroVmStage::Boot,
                    reason: MicroVmRefusal::InvalidGuestProtocol,
                })?
                .take()
                .ok_or(Error::MicroVmRefused {
                    stage: MicroVmStage::Boot,
                    reason: MicroVmRefusal::InvalidGuestProtocol,
                })?;
            Ok(Box::new(session) as Box<dyn ContainedWorkerSession>)
        })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { report(true) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> shared_errors::Result<()> {
        Ok(())
    }
}

impl ContainedWorkerSession for TestSession {
    fn session_id(&self) -> MicroVmSessionId {
        self.id.clone()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let written = write_request(&mut self.request, task);
        let missing_input = task.input().is_none();
        Box::pin(async move {
            written?;
            if missing_input {
                return Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Handshake,
                    reason: MicroVmRefusal::InvalidGuestProtocol,
                });
            }
            self.protocol.acknowledge(&mut self.channel)
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        Box::pin(async move {
            if self.ready {
                if !self.stream {
                    std::future::pending().await
                }
                if self.sequence >= (STREAM_EVENT_BUDGET - GUEST_PROTOCOL_RESERVED_UPDATES) as u64 {
                    std::future::pending().await
                }
                self.sequence += 1;
            } else {
                self.ready = true;
            }
            Ok(Some(SessionEvent::Stdout {
                sequence: self.sequence,
                bytes: EventBytes::try_from(GUEST_READY.as_bytes().to_vec())?,
            }))
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        self.stopping.store(true, Ordering::Release);
        let gate = Arc::clone(&self.stop_gate);
        let clean = self.clean;
        Box::pin(async move {
            gate.notified().await;
            report(clean)
        })
    }
}

async fn stopped(stopping: &AtomicBool) -> TestResult {
    timeout(WAIT, async {
        while !stopping.load(Ordering::Acquire) {
            tokio::time::sleep(POLL).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn missing_vm_refuses_without_worker_lease() -> TestResult {
    let fixture = fixture(Arc::new(agents::microvm::session::MicroVmWorkerBackend::unavailable(
        Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation,
        },
    )))?;
    let request = fixture.request(WorkerControlOperation::ListProfiles {}, PROFILE_REQUEST)?;
    let listed = fixture.binding.execute(request, Cancellation::default()).await?;
    assert!(
        matches!(listed, RepositoryResult::WorkerControl(WorkerControlResult::ProfilesListed { profiles }) if profiles.profiles().len() == 1)
    );
    let result = fixture.binding.execute(fixture.launch()?, Cancellation::default()).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation
        })
    ));
    assert_eq!(fixture.binding.active_workers(&fixture.welcome.session_id)?, 0);
    assert!(fixture.leases.snapshot()?.is_empty());
    assert!(
        inspect_repository_lease(
            Arc::clone(&fixture.scope),
            Arc::new(fixture.scope.admit(&fixture.worktree)?)
        )?
        .is_none()
    );
    fixture.binding.close_session(&fixture.welcome.session_id)?;
    timeout(WAIT, fixture.binding.shutdown_and_drain()).await??;
    Ok(())
}

#[tokio::test]
async fn contained_worker_launches_after_guest_manifest_is_staged_late() -> TestResult {
    let staged = tempfile::tempdir()?;
    let guest = staged.path().join(APP_DATA_DIRECTORY).join("guest-image");
    let manifest = guest.join("manifest.json");
    let (backend, started, stopping, stop_gate) =
        TestBackend::with_staged_manifest(manifest.clone())?;
    let fixture = fixture(backend)?;
    let missing = fixture.binding.execute(fixture.launch()?, Cancellation::default()).await;
    assert!(matches!(
        missing,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
    assert!(!started.load(Ordering::Acquire));
    assert!(fixture.leases.snapshot()?.is_empty());

    std::fs::create_dir_all(&guest)?;
    std::fs::write(&manifest, STAGED_MANIFEST)?;
    let mut frames =
        fixture.binding.take_worker_output(&fixture.welcome)?.ok_or("missing output")?;
    let launched = fixture
        .binding
        .execute(fixture.launch_with_id(STAGED_REQUEST)?, Cancellation::default())
        .await?;
    assert!(matches!(
        launched,
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { .. })
    ));
    fixture.binding.response_delivered(
        &fixture.welcome.session_id,
        RequestId::new(STAGED_REQUEST)?,
        true,
    )?;
    let ready = timeout(WAIT, frames.next()).await??;
    assert!(
        matches!(ready.update(), WorkerOutputUpdate::Chunk { text, .. } if text.as_str() == GUEST_READY)
    );
    assert!(started.load(Ordering::Acquire));
    fixture.binding.close_session(&fixture.welcome.session_id)?;
    stopped(&stopping).await?;
    stop_gate.notify_one();
    timeout(WAIT, fixture.binding.shutdown_and_drain()).await??;
    assert!(fixture.leases.snapshot()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn revocation_waits_for_clean_teardown() -> TestResult {
    let (backend, started, stopping, stop_gate) = TestBackend::new(true)?;
    let fixture = fixture(backend)?;
    let grant = fixture.grant()?;
    let mut frames =
        fixture.binding.take_worker_output(&fixture.welcome)?.ok_or("missing output")?;
    let launched = fixture.binding.execute(fixture.launch()?, Cancellation::default()).await?;
    assert!(matches!(
        launched,
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { .. })
    ));
    fixture.binding.response_delivered(
        &fixture.welcome.session_id,
        RequestId::new(REQUEST)?,
        true,
    )?;
    let ready = timeout(WAIT, frames.next()).await??;
    assert!(
        matches!(ready.update(), WorkerOutputUpdate::Chunk { text, .. } if text.as_str() == GUEST_READY)
    );
    assert!(started.load(Ordering::Acquire));
    let binding = fixture.binding.clone();
    let session = fixture.welcome.session_id.clone();
    let revocation = tokio::spawn(async move { binding.revoke_grant(&session, &grant).await });
    stopped(&stopping).await?;
    assert!(!revocation.is_finished());
    assert_eq!(fixture.leases.snapshot()?.len(), 1);
    assert_eq!(fixture.repository_lease()?.state, RepositoryLeaseState::Active);
    stop_gate.notify_one();
    assert!(timeout(WAIT, revocation).await???);
    let terminal = timeout(WAIT, frames.next()).await??;
    assert!(matches!(
        terminal.update(),
        WorkerOutputUpdate::Finished { outcome: WorkerOutcome::Fenced {} }
    ));
    assert!(fixture.leases.snapshot()?.is_empty());
    fixture.binding.close_session(&fixture.welcome.session_id)?;
    timeout(WAIT, fixture.binding.shutdown_and_drain()).await??;
    Ok(())
}

#[tokio::test]
async fn revocation_drains_contained_worker_while_output_queue_is_full() -> TestResult {
    let (backend, _, stopping, stop_gate) = TestBackend::with_stream(true, true)?;
    let fixture = fixture(backend)?;
    let mut frames =
        fixture.binding.take_worker_output(&fixture.welcome)?.ok_or("missing output")?;
    let grant = fixture.grant()?;
    let launched = fixture.binding.execute(fixture.launch()?, Cancellation::default()).await?;
    assert!(matches!(
        launched,
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { .. })
    ));
    fixture.binding.response_delivered(
        &fixture.welcome.session_id,
        RequestId::new(REQUEST)?,
        true,
    )?;
    let ready = timeout(WAIT, frames.next()).await??;
    assert!(matches!(ready.update(), WorkerOutputUpdate::Chunk { .. }));
    tokio::time::sleep(OUTPUT_QUEUE_FILL).await;
    assert_eq!(fixture.leases.snapshot()?.len(), 1);
    let binding = fixture.binding.clone();
    let session = fixture.welcome.session_id.clone();
    let revocation = tokio::spawn(async move { binding.revoke_grant(&session, &grant).await });
    stopped(&stopping).await?;
    assert!(!revocation.is_finished());
    stop_gate.notify_one();
    assert!(timeout(FENCE_WAIT, revocation).await???);
    assert!(fixture.leases.snapshot()?.is_empty());
    let mut sequence = ready.sequence().value();
    let mut queued = 0;
    let terminal = timeout(WAIT, async {
        loop {
            let frame = frames.next().await?;
            sequence += 1;
            assert_eq!(frame.sequence().value(), sequence);
            if frame.update().is_terminal() {
                break Ok::<_, Error>(frame);
            }
            queued += 1;
        }
    })
    .await??;
    assert_eq!(queued, MAX_PENDING_WORKER_FRAMES);
    assert_eq!(
        terminal.update(),
        &WorkerOutputUpdate::Finished { outcome: WorkerOutcome::Fenced {} }
    );
    drop(frames);
    fixture.binding.close_session(&fixture.welcome.session_id)?;
    timeout(WAIT, fixture.binding.shutdown_and_drain()).await??;
    Ok(())
}

#[tokio::test]
async fn revocation_reports_teardown_failure_after_worker_leaves_during_grant_drain() -> TestResult
{
    let (backend, _, stopping, stop_gate) = TestBackend::new(false)?;
    let fixture = fixture(backend)?;
    let grant = fixture.grant()?;
    let mut frames =
        fixture.binding.take_worker_output(&fixture.welcome)?.ok_or("missing output")?;
    let launched = fixture.binding.execute(fixture.launch()?, Cancellation::default()).await?;
    assert!(matches!(
        launched,
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { .. })
    ));
    fixture.binding.response_delivered(
        &fixture.welcome.session_id,
        RequestId::new(REQUEST)?,
        true,
    )?;
    assert!(matches!(
        timeout(WAIT, frames.next()).await??.update(),
        WorkerOutputUpdate::Chunk { .. }
    ));
    assert_eq!(fixture.binding.active_workers(&fixture.welcome.session_id)?, SINGLE_WORKER_COUNT);

    let common = fixture.scope.admit(&fixture.worktree)?.common().to_path_buf();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let scheduler = fixture.scheduler.clone();
    let held = tokio::spawn(async move {
        scheduler
            .run(
                GitOperationKind::Mutation,
                Some(common),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).map_err(|_| Error::RemoteCleanupLockPoisoned)?;
                    wait.recv_timeout(WAIT).map_err(|_| Error::RemoteCleanupLockPoisoned)?;
                    Ok(())
                },
            )
            .await
    });
    timeout(WAIT, started).await??;
    let registered = fixture.scheduler.submitted_job_count();
    let params = RepositoryOperation::Mutation(MutationOperation::IgnoreFile {
        file: BLOCKED_MUTATION_FILE.to_owned(),
    });
    let pending_request = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: fixture.welcome.session_id.clone(),
        incarnation: fixture.welcome.incarnation.clone(),
        id: RequestId::new(PROFILE_REQUEST)?,
        grant_id: grant.clone(),
        method: params.method(),
        params,
    };
    let binding = fixture.binding.clone();
    let pending =
        tokio::spawn(
            async move { binding.execute(pending_request, Cancellation::default()).await },
        );
    timeout(WAIT, async {
        while fixture.scheduler.submitted_job_count() <= registered {
            tokio::time::sleep(POLL).await;
        }
        TestResult::Ok(())
    })
    .await??;
    assert!(!pending.is_finished());

    let binding = fixture.binding.clone();
    let session = fixture.welcome.session_id.clone();
    let revocation = tokio::spawn(async move { binding.revoke_grant(&session, &grant).await });
    stopped(&stopping).await?;
    stop_gate.notify_one();
    let terminal = timeout(WAIT, frames.next()).await??;
    assert!(matches!(
        terminal.update(),
        WorkerOutputUpdate::Finished { outcome: WorkerOutcome::LaunchFailed {} }
    ));
    timeout(WAIT, async {
        while fixture.binding.active_workers(&fixture.welcome.session_id)? != 0 {
            tokio::time::sleep(POLL).await;
        }
        TestResult::Ok(())
    })
    .await??;
    assert!(!revocation.is_finished());
    release.send(())?;
    timeout(WAIT, held).await???;
    assert!(timeout(WAIT, pending).await??.is_err());
    let expected_session = session_id()?;
    assert!(matches!(
        timeout(WAIT, revocation).await??,
        Err(Error::MicroVmTeardown { session_id, .. }) if session_id == expected_session
    ));
    fixture.binding.close_session(&fixture.welcome.session_id)?;
    assert!(timeout(WAIT, fixture.binding.shutdown_and_drain()).await?.is_err());
    Ok(())
}

#[tokio::test]
async fn uncertain_stop_keeps_worktree_occupied() -> TestResult {
    let (backend, started, stopping, stop_gate) = TestBackend::new(false)?;
    let fixture = fixture(backend)?;
    let grant = fixture.grant()?;
    let mut frames =
        fixture.binding.take_worker_output(&fixture.welcome)?.ok_or("missing output")?;
    let launched = fixture.binding.execute(fixture.launch()?, Cancellation::default()).await?;
    assert!(matches!(
        launched,
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { .. })
    ));
    fixture.binding.response_delivered(
        &fixture.welcome.session_id,
        RequestId::new(REQUEST)?,
        true,
    )?;
    let ready = timeout(WAIT, frames.next()).await??;
    assert!(
        matches!(ready.update(), WorkerOutputUpdate::Chunk { text, .. } if text.as_str() == GUEST_READY)
    );
    assert!(started.load(Ordering::Acquire));
    let binding = fixture.binding.clone();
    let session = fixture.welcome.session_id.clone();
    let revocation = tokio::spawn(async move { binding.revoke_grant(&session, &grant).await });
    stopped(&stopping).await?;
    assert!(!revocation.is_finished());
    stop_gate.notify_one();
    let expected_session = session_id()?;
    assert!(matches!(
        timeout(WAIT, revocation).await??,
        Err(Error::MicroVmTeardown { session_id, .. }) if session_id == expected_session
    ));
    let terminal = timeout(WAIT, frames.next()).await??;
    assert!(matches!(
        terminal.update(),
        WorkerOutputUpdate::Finished { outcome: WorkerOutcome::LaunchFailed {} }
    ));
    let snapshots = fixture.leases.snapshot()?;
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].status, LeaseStatus::Quarantined);
    assert_eq!(fixture.repository_lease()?.state, RepositoryLeaseState::Broken);
    let gate = LeaseMutationAdmission::new(Arc::clone(&fixture.scope), Arc::clone(&fixture.leases));
    let occupied = gate.acquire(Arc::new(fixture.scope.admit(&fixture.worktree)?));
    assert!(matches!(occupied, Err(Error::WorktreeOccupiedByAgent { .. })));
    fixture.binding.close_session(&fixture.welcome.session_id)?;
    assert!(timeout(WAIT, fixture.binding.shutdown_and_drain()).await?.is_err());
    Ok(())
}
