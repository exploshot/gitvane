use std::collections::VecDeque;
use std::fs;
use std::future::Future;
use std::io::Cursor;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents::microvm::backend::{BackendDriver, BackendHandle, GuestExitFuture, VmStream};
use agents::microvm::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use agents::microvm::protocol::{GuestFrame, GuestHandshake, HOST_NONCE_BYTES, PROTOCOL_VERSION};
use agents::microvm::session::{
    GuestTransport, MicroVmRunner, MicroVmSession, NativeSessionBackend, ResourceLimits,
    SessionArtifacts, SessionBackend, SessionCapacity, SessionClock, SessionFuture, SessionGateway,
    SessionRecords, SessionServices, SessionSpec,
};
use agents::{AgentRunner, RepositoryLeaseFence};
use git_engine::AgentWorktreeIdentity;
use git2::{Repository, Signature};
use sha2::Digest;
use shared_errors::microvm::ResidueKind;
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::agent_runtime::{AgentRunId, IsolationClass, RunAttempt, WorktreeId};
use shared_types::microvm::{
    GuestArchitecture, GuestExit, MicroVmState, SessionDescription, SessionEvent, TeardownReport,
    TeardownResidue,
};
use store::{MicroVmRecord, NewMicroVmRecord};
use tempfile::TempDir;

const RUN_BYTES: [u8; 16] = [31; 16];
const WORKTREE_BYTES: [u8; 16] = [41; 16];
const FENCE: u64 = 17;
const VCPUS: u8 = 2;
const MEMORY_BYTES: u64 = 512 * 1024 * 1024;
const SCRATCH_BYTES: u64 = 4096;
const OUTPUT_BYTES: u64 = 64 * 1024;
const STREAM_FRAME_BYTES: usize = 512;
const STREAM_FRAME_COUNT: usize = 16;
const RUNTIME: Duration = Duration::from_secs(60);
const REVISION: u64 = 1;
const MANIFEST_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE_BYTES: &[u8] = b"fake immutable guest base";
const INITIAL_COMMIT: &str = "initial";
const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const STOP_GRACE: Duration = Duration::from_millis(10);
const DIGEST_BYTES: usize = 32;
const SESSION_ID_HEX_BYTES: usize = 32;

type Log = Arc<Mutex<Vec<&'static str>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Failure {
    Artifact,
    Host,
    Sandbox,
    Preparing,
    WorktreeMovedBeforeLaunch,
    Launch,
    HandshakeNonce,
    HandshakeSession,
}

struct FakeBackend {
    log: Log,
    failure: Option<Failure>,
    stop_fails: Arc<AtomicBool>,
    early_exit: Arc<AtomicBool>,
}

impl SessionBackend for FakeBackend {
    fn verify_artifacts(&self, _spec: &SessionSpec) -> Result<()> {
        self.log.lock().expect("log").push("artifact");
        self.refuse(Failure::Artifact, MicroVmStage::Artifact)
    }

    fn verify_host(&self, _spec: &SessionSpec) -> Result<()> {
        self.log.lock().expect("log").push("host");
        self.refuse(Failure::Host, MicroVmStage::Preflight)
    }

    fn verify_sandbox(&self, _spec: &SessionSpec) -> Result<()> {
        self.log.lock().expect("log").push("sandbox");
        self.refuse(Failure::Sandbox, MicroVmStage::Preflight)
    }

    fn launch(
        &self,
        _spec: &SessionSpec,
        _share: &agents::microvm::share::WorktreeShare,
        _scratch: &agents::microvm::overlay::ScratchLayer,
    ) -> Result<BackendHandle> {
        self.log.lock().expect("log").push("launch");
        self.refuse(Failure::Launch, MicroVmStage::Boot)?;
        Ok(BackendHandle::from_driver(Box::new(FakeDriver {
            log: Arc::clone(&self.log),
            stop_fails: Arc::clone(&self.stop_fails),
            early_exit: Arc::clone(&self.early_exit),
        })))
    }

    fn recover(&self, record: &MicroVmRecord, _attempt: RunAttempt) -> Result<TeardownReport> {
        self.log.lock().expect("log").push("recover");
        Err(Error::MicroVmTeardown {
            session_id: record.session.session_id.clone(),
            residue: vec![TeardownResidue {
                kind: ResidueKind::VmProcess,
                identifier: record.session.session_id.as_str().to_owned(),
            }],
        })
    }
}

impl FakeBackend {
    fn refuse(&self, failure: Failure, stage: MicroVmStage) -> Result<()> {
        if self.failure == Some(failure) {
            Err(Error::MicroVmRefused { stage, reason: MicroVmRefusal::InsufficientIsolation })
        } else {
            Ok(())
        }
    }
}

struct FakeDriver {
    log: Log,
    stop_fails: Arc<AtomicBool>,
    early_exit: Arc<AtomicBool>,
}

impl BackendDriver for FakeDriver {
    fn stop(&self, _grace: Duration) -> Result<GuestExit> {
        self.log.lock().expect("log").push("backend_stop");
        if self.stop_fails.load(Ordering::Acquire) {
            Err(Error::MicroVmFailed { stage: MicroVmStage::Stop, session_id: session_id() })
        } else {
            Ok(GuestExit::Code { code: 0 })
        }
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async move {
            if self.early_exit.load(Ordering::Acquire) {
                Ok(GuestExit::Code { code: 0 })
            } else {
                std::future::pending().await
            }
        })
    }

    fn connect_vsock(&self, _port: u32) -> Result<Box<dyn VmStream>> {
        Ok(Box::new(Cursor::new(Vec::new())))
    }
}

struct FakeRecords {
    log: Log,
    failure: Option<Failure>,
    records: Arc<Mutex<Vec<MicroVmRecord>>>,
    worktree_path: PathBuf,
}

impl SessionRecords for FakeRecords {
    fn preparing(&self, record: NewMicroVmRecord) -> SessionFuture<()> {
        let log = Arc::clone(&self.log);
        let records = Arc::clone(&self.records);
        let failure = self.failure;
        let worktree_path = self.worktree_path.clone();
        Box::pin(async move {
            log.lock().expect("log").push("preparing");
            assert!(Path::new(&record.scratch_path).is_file());
            if failure == Some(Failure::Preparing) {
                return Err(Error::MicroVmFailed {
                    stage: MicroVmStage::Preflight,
                    session_id: record.session.session_id,
                });
            }
            records.lock().expect("records").push(MicroVmRecord {
                session: record.session,
                run_fence: record.run_fence,
                sidecar_digest: record.sidecar_digest,
                process_identity: record.process_identity,
                scratch_path: record.scratch_path,
                worktree_identity: record.worktree_identity,
                created_at_ms: 0,
                updated_at_ms: 0,
                residue: Vec::new(),
            });
            if failure == Some(Failure::WorktreeMovedBeforeLaunch) {
                fs::rename(&worktree_path, worktree_path.with_extension("moved"))
                    .expect("move worktree");
                fs::create_dir(&worktree_path).expect("replacement worktree");
            }
            Ok(())
        })
    }

    fn transition(
        &self,
        id: MicroVmSessionId,
        expected: MicroVmState,
        next: MicroVmState,
    ) -> SessionFuture<()> {
        let records = Arc::clone(&self.records);
        let log = Arc::clone(&self.log);
        Box::pin(async move {
            if next == MicroVmState::Booting {
                log.lock().expect("log").push("booting");
            }
            if next == MicroVmState::Ready {
                log.lock().expect("log").push("ready");
            }
            let mut records = records.lock().expect("records");
            let row = records
                .iter_mut()
                .find(|row| row.session.session_id == id)
                .expect("session record");
            assert_eq!(row.session.state, expected);
            row.session.state = next;
            Ok(())
        })
    }

    fn residue(&self, id: MicroVmSessionId, items: Vec<TeardownResidue>) -> SessionFuture<()> {
        let records = Arc::clone(&self.records);
        Box::pin(async move {
            let mut records = records.lock().expect("records");
            let row = records
                .iter_mut()
                .find(|row| row.session.session_id == id)
                .expect("session record");
            row.residue = items;
            Ok(())
        })
    }

    fn unsettled(&self) -> SessionFuture<Vec<MicroVmRecord>> {
        let records = Arc::clone(&self.records);
        Box::pin(async move { Ok(records.lock().expect("records").clone()) })
    }
}

struct FakeGateway {
    log: Log,
}

impl SessionGateway for FakeGateway {
    fn issue(&self, _session: &MicroVmSessionId, _nonce: &[u8], _revision: u64) -> Result<Vec<u8>> {
        self.log.lock().expect("log").push("issue");
        Ok(b"fake capability".to_vec())
    }

    fn revoke(&self, _session: &MicroVmSessionId) -> Result<()> {
        self.log.lock().expect("log").push("revoke");
        Ok(())
    }
}

struct FakeTransport {
    log: Log,
    failure: Option<Failure>,
    stream_frames: usize,
    frames: Arc<Mutex<VecDeque<GuestFrame>>>,
}

impl GuestTransport for FakeTransport {
    fn handshake(
        &self,
        _backend: &BackendHandle,
        description: &SessionDescription,
        nonce: &[u8; HOST_NONCE_BYTES],
    ) -> Result<GuestHandshake> {
        self.log.lock().expect("log").push("handshake");
        let mut accepted = GuestHandshake {
            version: PROTOCOL_VERSION,
            session_id: description.session_id.clone(),
            nonce: nonce.to_vec(),
            manifest_digest: MANIFEST_DIGEST.to_owned(),
        };
        if self.failure == Some(Failure::HandshakeNonce) {
            accepted.nonce[0] ^= 1;
        }
        if self.failure == Some(Failure::HandshakeSession) {
            accepted.session_id = MicroVmSessionId::try_from("b".repeat(SESSION_ID_HEX_BYTES))
                .expect("other session");
        }
        for index in 0..self.stream_frames {
            let frame = GuestFrame::new(
                agents::microvm::protocol::GuestChannel::Stdio(
                    agents::microvm::protocol::StdioChannel::Stdout,
                ),
                description.session_id.clone(),
                *nonce,
                (index + 1) as u64,
                vec![index as u8; STREAM_FRAME_BYTES],
                agents::microvm::protocol::FrameLimits::default(),
            )
            .expect("output frame");
            self.frames.lock().expect("frames").push_back(frame);
        }
        Ok(accepted)
    }

    fn send(&self, _frame: GuestFrame) -> Result<()> {
        Ok(())
    }

    fn next(&self) -> Pin<Box<dyn Future<Output = Result<GuestFrame>> + Send + '_>> {
        Box::pin(async move {
            tokio::task::yield_now().await;
            let frame = self.frames.lock().expect("frames").pop_front();
            match frame {
                Some(frame) => Ok(frame),
                None => std::future::pending().await,
            }
        })
    }

    fn close_stdin(&self, _sequence: u64) -> Result<()> {
        self.log.lock().expect("log").push("close_stdin");
        Ok(())
    }

    fn open_mcp(&self, _backend: &BackendHandle) -> Result<Box<dyn VmStream>> {
        Ok(Box::new(Cursor::new(Vec::new())))
    }
}

struct FakeClock;
impl SessionClock for FakeClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

struct Fixture {
    _root: TempDir,
    spec: SessionSpec,
    log: Log,
    records: Arc<Mutex<Vec<MicroVmRecord>>>,
    stop_fails: Arc<AtomicBool>,
    early_exit: Arc<AtomicBool>,
    services: SessionServices,
    worktree: AgentWorktreeIdentity,
    artifacts: SessionArtifacts,
    base_path: PathBuf,
    scratch_root: ScratchRoot,
    limits: ResourceLimits,
}

impl Fixture {
    fn new(failure: Option<Failure>) -> Self {
        Self::new_with_output_limit(failure, 0, OUTPUT_BYTES)
    }

    fn new_with_stream(failure: Option<Failure>, stream_frames: usize) -> Self {
        Self::new_with_output_limit(failure, stream_frames, OUTPUT_BYTES)
    }

    fn new_with_output_limit(
        failure: Option<Failure>,
        stream_frames: usize,
        output_bytes: u64,
    ) -> Self {
        let root = tempfile::tempdir().expect("temporary root");
        let path = root.path().canonicalize().expect("canonical temp root");
        let checkout = path.join("checkout");
        let leased = path.join("leased");
        fs::create_dir(&leased).expect("leased root");
        let repo = Repository::init(&checkout).expect("repository");
        fs::write(checkout.join("README.md"), b"initial").expect("file");
        let mut index = repo.index().expect("index");
        index.add_path(Path::new("README.md")).expect("stage");
        index.write().expect("index write");
        let tree_id = index.write_tree().expect("tree id");
        let tree = repo.find_tree(tree_id).expect("tree");
        let author = Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("author");
        repo.commit(Some("HEAD"), &author, &author, INITIAL_COMMIT, &tree, &[]).expect("commit");
        let worktree = git_engine::create_agent_worktree(
            checkout.to_str().expect("checkout"),
            &leased,
            AgentRunId::from_bytes(RUN_BYTES),
            WorktreeId::from_bytes(WORKTREE_BYTES),
        )
        .expect("agent worktree");
        let scratch_path = path.join("scratch");
        fs::create_dir(&scratch_path).expect("scratch root");
        fs::set_permissions(&scratch_path, fs::Permissions::from_mode(0o700))
            .expect("private scratch root");
        let scratch_root = ScratchRoot::new(scratch_path).expect("scratch root");
        let base = path.join("base.img");
        fs::write(&base, BASE_BYTES).expect("base image");
        fs::set_permissions(&base, fs::Permissions::from_mode(0o444)).expect("read-only base");
        let artifacts = SessionArtifacts::new(
            path.join("manifest"),
            path.join("kernel"),
            [1; DIGEST_BYTES],
            base.clone(),
            sha2::Sha256::digest(BASE_BYTES).into(),
            None,
            path.join("runtime"),
        )
        .expect("artifacts");
        let limits = ResourceLimits::new(VCPUS, MEMORY_BYTES, SCRATCH_BYTES, output_bytes, RUNTIME)
            .expect("limits");
        let description = SessionDescription::new(
            AgentRunId::from_bytes(RUN_BYTES),
            IsolationClass::MicroVm,
            GuestArchitecture::X86_64,
            MANIFEST_DIGEST.to_owned(),
        )
        .expect("description");
        let spec = SessionSpec::new(
            description,
            RepositoryLeaseFence::new(FENCE).expect("fence"),
            worktree.clone(),
            checkout.clone(),
            artifacts.clone(),
            SessionCapacity::new(scratch_root.clone(), limits),
            REVISION,
        )
        .expect("spec");
        let log = Arc::new(Mutex::new(Vec::new()));
        let records = Arc::new(Mutex::new(Vec::new()));
        let stop_fails = Arc::new(AtomicBool::new(false));
        let early_exit = Arc::new(AtomicBool::new(false));
        let services = SessionServices::new(
            Arc::new(FakeBackend {
                log: Arc::clone(&log),
                failure,
                stop_fails: Arc::clone(&stop_fails),
                early_exit: Arc::clone(&early_exit),
            }),
            Arc::new(FakeRecords {
                log: Arc::clone(&log),
                failure,
                records: Arc::clone(&records),
                worktree_path: worktree.canonical_path.clone(),
            }),
            Arc::new(FakeGateway { log: Arc::clone(&log) }),
            Arc::new(FakeTransport {
                log: Arc::clone(&log),
                failure,
                stream_frames,
                frames: Arc::new(Mutex::new(VecDeque::new())),
            }),
            Arc::new(FakeClock),
        );
        Self {
            _root: root,
            spec,
            log,
            records,
            stop_fails,
            early_exit,
            services,
            worktree,
            artifacts,
            base_path: base,
            scratch_root,
            limits,
        }
    }
}

fn session_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from("a".repeat(SESSION_ID_HEX_BYTES)).expect("session")
}

fn assert_send_static<T: Send + 'static>() {}

#[test]
fn session_handle_is_send_and_static() {
    assert_send_static::<MicroVmSession>();
}

#[test]
fn resource_limits_refuse_zero_and_out_of_envelope_values() {
    let rejected = [
        ResourceLimits::new(0, MEMORY_BYTES, SCRATCH_BYTES, OUTPUT_BYTES, RUNTIME),
        ResourceLimits::new(VCPUS, MEMORY_BYTES - 1, SCRATCH_BYTES, OUTPUT_BYTES, RUNTIME),
        ResourceLimits::new(VCPUS, MEMORY_BYTES, 0, OUTPUT_BYTES, RUNTIME),
        ResourceLimits::new(VCPUS, MEMORY_BYTES, SCRATCH_BYTES, 0, RUNTIME),
        ResourceLimits::new(VCPUS, MEMORY_BYTES, SCRATCH_BYTES, OUTPUT_BYTES, Duration::ZERO),
    ];
    assert_eq!(rejected.len(), 5);
    for result in rejected {
        assert!(matches!(
            result,
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::DiskLimit,
            })
        ));
    }
}

#[tokio::test]
async fn preflight_order_and_refusal_population() {
    let failures = [
        (Failure::Artifact, MicroVmStage::Artifact, 1),
        (Failure::Host, MicroVmStage::Preflight, 2),
        (Failure::Sandbox, MicroVmStage::Preflight, 3),
        (Failure::Preparing, MicroVmStage::Preflight, 4),
        (Failure::Launch, MicroVmStage::Boot, 6),
    ];
    assert_eq!(failures.len(), 5);
    for (failure, stage, calls) in failures {
        let fixture = Fixture::new(Some(failure));
        let result = MicroVmSession::start(fixture.spec, fixture.services).await;
        assert!(
            matches!(&result, Err(Error::MicroVmRefused { stage: actual, .. }) if *actual == stage)
                || matches!(&result, Err(Error::MicroVmFailed { stage: actual, .. }) if *actual == stage)
        );
        assert!(fixture.log.lock().expect("log").len() >= calls);
    }
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let log = fixture.log.lock().expect("log").clone();
    assert_eq!(
        &log[..8],
        &["artifact", "host", "sandbox", "preparing", "booting", "launch", "handshake", "issue"]
    );
    assert_eq!(log[8], "ready");
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn handshake_mismatches_stop_before_ready() {
    let cases = [Failure::HandshakeNonce, Failure::HandshakeSession];
    assert_eq!(cases.len(), 2);
    for failure in cases {
        let fixture = Fixture::new(Some(failure));
        let result = MicroVmSession::start(fixture.spec, fixture.services).await;
        assert!(matches!(
            result,
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            })
        ));
        let log = fixture.log.lock().expect("log");
        assert!(log.contains(&"backend_stop"));
        assert!(!log.contains(&"ready"));
    }
}

#[tokio::test]
async fn changed_worktree_refuses_before_artifact_preflight() {
    let fixture = Fixture::new(None);
    let path = fixture.worktree.canonical_path.clone();
    fs::rename(&path, path.with_extension("moved")).expect("move worktree");
    fs::create_dir(&path).expect("replacement worktree");
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::UnsafeWorktree,
        })
    ));
    assert!(fixture.log.lock().expect("log").is_empty());
}

#[tokio::test]
async fn changed_worktree_refuses_immediately_before_launch() {
    let fixture = Fixture::new(Some(Failure::WorktreeMovedBeforeLaunch));
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::UnsafeWorktree, .. })
    ));
    let log = fixture.log.lock().expect("log");
    assert!(!log.contains(&"launch"));
    drop(log);
    let records = fixture.records.lock().expect("records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].session.state, MicroVmState::Stopped);
    assert!(!Path::new(&records[0].scratch_path).exists());
}

#[tokio::test]
async fn scratch_refusal_precedes_preparing_record() {
    let fixture = Fixture::new(None);
    fs::set_permissions(&fixture.base_path, fs::Permissions::from_mode(0o644))
        .expect("change base permissions");
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestDigest, .. })
    ));
    assert_eq!(fixture.log.lock().expect("log").as_slice(), &["artifact", "host", "sandbox"]);
    assert!(fixture.records.lock().expect("records").is_empty());
}

#[tokio::test]
async fn oversized_stdin_is_refused_before_copying() {
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let oversized =
        vec![0_u8; agents::microvm::protocol::FrameLimits::default().max_payload_bytes() + 1];
    let result = session.write_stdin(&oversized).await;
    assert!(matches!(result, Err(Error::MicroVmRefused { stage: MicroVmStage::Stream, .. })));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn stop_is_idempotent_and_emits_one_exit_after_revoke() {
    let fixture = Fixture::new(None);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let first = session.stop(STOP_GRACE).await.expect("first stop");
    let second = session.stop(STOP_GRACE).await.expect("second stop");
    assert_eq!(first, second);
    let event = events.recv().await.expect("terminal event");
    assert!(
        matches!(event, SessionEvent::Exited { sequence, outcome: GuestExit::Code { code: 0 } } if sequence > 0)
    );
    assert!(events.try_recv().is_err());
    let log = fixture.log.lock().expect("log");
    let revoke = log.iter().position(|entry| *entry == "revoke").expect("revoke");
    let backend = log.iter().position(|entry| *entry == "backend_stop").expect("backend stop");
    assert!(revoke < backend);
    assert_eq!(log.iter().filter(|entry| **entry == "backend_stop").count(), 1);
}

#[tokio::test]
async fn stdout_frames_remain_complete_and_exit_sequence_is_later() {
    let fixture = Fixture::new_with_stream(None, STREAM_FRAME_COUNT);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let mut last_sequence = 0;
    let mut bytes = Vec::new();
    for index in 0..STREAM_FRAME_COUNT {
        let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("output deadline")
            .expect("output event");
        match event {
            SessionEvent::Stdout { sequence, bytes: frame } => {
                assert!(sequence > last_sequence);
                last_sequence = sequence;
                assert_eq!(frame.as_slice().len(), STREAM_FRAME_BYTES);
                assert!(frame.as_slice().iter().all(|byte| *byte == index as u8));
                bytes.extend_from_slice(frame.as_slice());
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
    assert_eq!(bytes.len(), STREAM_FRAME_COUNT * STREAM_FRAME_BYTES);
    session.stop(STOP_GRACE).await.expect("stop");
    let terminal = events.recv().await.expect("terminal event");
    assert!(matches!(terminal, SessionEvent::Exited { sequence, .. } if sequence > last_sequence));
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn output_quota_emits_truncation_before_exit() {
    let fixture = Fixture::new_with_output_limit(None, 3, STREAM_FRAME_BYTES as u64);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let first = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("stdout deadline")
        .expect("stdout event");
    let truncated = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("truncation deadline")
        .expect("truncation event");
    let terminal = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("terminal deadline")
        .expect("terminal event");
    let SessionEvent::Stdout { sequence: first_sequence, .. } = first else {
        panic!("expected stdout");
    };
    let SessionEvent::OutputTruncated { sequence: truncation_sequence, dropped_bytes } = truncated
    else {
        panic!("expected truncation");
    };
    let SessionEvent::Exited { sequence: exit_sequence, outcome: GuestExit::Lost } = terminal
    else {
        panic!("expected lost exit");
    };
    assert_eq!(dropped_bytes, STREAM_FRAME_BYTES as u64);
    assert!(first_sequence < truncation_sequence && truncation_sequence < exit_sequence);
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn teardown_residue_is_durable_and_never_clean() {
    let fixture = Fixture::new(None);
    fixture.stop_fails.store(true, Ordering::Release);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let scratch_path = fixture.records.lock().expect("records")[0].scratch_path.clone();
    let result = session.stop(STOP_GRACE).await;
    assert!(
        matches!(result, Err(Error::MicroVmTeardown { ref residue, .. }) if !residue.is_empty())
    );
    {
        let records = fixture.records.lock().expect("records");
        assert_eq!(records.len(), 1);
        assert!(!records[0].residue.is_empty());
        assert_eq!(records[0].session.state, MicroVmState::Stopping);
    }
    assert!(Path::new(&scratch_path).is_file());
    assert!(matches!(session.stop(STOP_GRACE).await, Err(Error::MicroVmTeardown { .. })));
    assert!(Path::new(&scratch_path).is_file());
}

#[tokio::test]
async fn changed_worktree_identity_refuses_mcp() {
    let fixture = Fixture::new(None);
    let path = fixture.worktree.canonical_path.clone();
    let run_id = fixture.spec.description().run_id;
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    fs::rename(&path, path.with_extension("moved")).expect("move worktree");
    fs::create_dir(&path).expect("replacement worktree");
    let result = session
        .open_host_mcp_channel(
            run_id,
            RepositoryLeaseFence::new(FENCE).expect("fence"),
            agents::microvm::backend::RELAY_PORT,
        )
        .await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::UnsafeWorktree, .. })
    ));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn child_exit_without_guest_report_is_lost() {
    let fixture = Fixture::new(None);
    fixture.early_exit.store(true, Ordering::Release);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("terminal deadline")
        .expect("terminal event");
    assert!(matches!(event, SessionEvent::Exited { outcome: GuestExit::Lost, .. }));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn runner_recovery_retains_unproven_resources() {
    let fixture = Fixture::new(None);
    let run_id = fixture.spec.description().run_id;
    let description = fixture.spec.description().clone();
    fixture.records.lock().expect("records").push(MicroVmRecord {
        session: description,
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: "unproven".to_owned(),
        scratch_path: "unproven".to_owned(),
        worktree_identity: "unproven".to_owned(),
        created_at_ms: 0,
        updated_at_ms: 0,
        residue: Vec::new(),
    });
    let runner = MicroVmRunner::new(
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
        fixture.artifacts,
        fixture.scratch_root,
        fixture.limits,
        REVISION,
        fixture.services,
    )
    .expect("runner");
    assert_eq!(runner.isolation(), IsolationClass::MicroVm);
    let result = runner.recover_lost(run_id, RunAttempt::new(1)).await;
    assert!(
        matches!(result, Err(Error::MicroVmTeardown { ref residue, .. }) if !residue.is_empty())
    );
    let records = fixture.records.lock().expect("records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].session.state, MicroVmState::Preparing);
    assert_eq!(records[0].residue.len(), 1);
}

#[test]
fn native_recovery_reclaims_only_proven_preparing_scratch() {
    let fixture = Fixture::new(None);
    let id = fixture.spec.description().session_id.clone();
    let base_digest = sha2::Sha256::digest(BASE_BYTES).into();
    let scratch = ScratchLayer::create(
        &id,
        &fixture.scratch_root,
        &BaseImage::new(fixture.base_path.clone(), base_digest),
        ScratchQuota::new(SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch");
    let scratch_path = fixture._root.path().join("scratch").join(id.as_str()).join("scratch.raw");
    let record = MicroVmRecord {
        session: fixture.spec.description().clone(),
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: format!("session:{id}"),
        scratch_path: scratch_path.to_str().expect("scratch path").to_owned(),
        worktree_identity: fixture.worktree.admin_identity,
        created_at_ms: 0,
        updated_at_ms: 0,
        residue: Vec::new(),
    };
    assert!(scratch_path.is_file());
    let report = NativeSessionBackend.recover(&record, RunAttempt::new(1)).expect("recovery");
    assert!(report.residue.is_empty());
    assert!(report.overlay_removed);
    assert!(!scratch_path.exists());
    drop(scratch);
}
