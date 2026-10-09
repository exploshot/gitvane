use std::fmt;
#[cfg(target_os = "linux")]
use std::fs::File;
use std::future::Future;
use std::pin::Pin;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents::microvm::backend::{
    BackendDriver, BackendHandle, GuestExitFuture, ShareBinding, VmStream,
};
use agents::microvm::overlay::ScratchLayer;
use agents::microvm::protocol::{GuestFrame, GuestHandshake, HOST_NONCE_BYTES};
use agents::microvm::session::{
    GuestTransport, MicroVmSession, SessionBackend, SessionClock, SessionGateway, SessionRecords,
    SessionServices, SessionSpec,
};
use agents::microvm::share::WorktreeShare;
use serde::Serialize;
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, TeardownResidue,
};
use shared_types::agent_runtime::RunAttempt;
use shared_types::microvm::{GuestExit, SessionDescription, SessionEvent, TeardownReport};
use store::MicroVmRecord;

const SHA256_HEX_LENGTH: usize = 64;
const PERCENTILE_DENOMINATOR: usize = 100;
const P50: usize = 50;
const P95: usize = 95;
const P99: usize = 99;
const MAX_HOST_FIELD_LENGTH: usize = 128;
const FIRST_OUTPUT_DEADLINE: Duration = Duration::from_secs(30);
const STOP_GRACE: Duration = Duration::from_secs(5);
const OUTPUT_WAIT_FAILED: &str = "first output deadline or stream closed";
const INVALID_CLOCK: &str = "measurement clock went backwards or overflowed";
const INVALID_DIGEST: &str = "invalid artifact digest";
const INVALID_HOST_FACTS: &str = "invalid host facts";
const MISSING_MILESTONE: &str = "session service did not reach measurement milestone";

#[derive(Debug)]
pub enum MeasurementError {
    Refused(MicroVmRefusal),
    Session(Error),
    Invalid(&'static str),
    Residue(Vec<TeardownResidue>),
}

impl fmt::Display for MeasurementError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(reason) => write!(formatter, "microVM measurement refused: {reason}"),
            Self::Session(error) => {
                write!(formatter, "microVM measurement session failed: {error}")
            }
            Self::Invalid(reason) => write!(formatter, "invalid microVM measurement: {reason}"),
            Self::Residue(items) => write!(formatter, "microVM teardown left residue: {items:?}"),
        }
    }
}

impl From<Error> for MeasurementError {
    fn from(error: Error) -> Self {
        match error {
            Error::MicroVmRefused { reason: MicroVmRefusal::MissingKvm, .. } => {
                Self::Refused(MicroVmRefusal::MissingKvm)
            }
            Error::MicroVmRefused { reason: MicroVmRefusal::MissingEntitlement, .. } => {
                Self::Refused(MicroVmRefusal::MissingEntitlement)
            }
            Error::MicroVmTeardown { residue, .. } => Self::Residue(residue),
            other => Self::Session(other),
        }
    }
}

pub type MeasurementResult<T> = std::result::Result<T, MeasurementError>;
pub type MeasurementFuture<'a, T> = Pin<Box<dyn Future<Output = MeasurementResult<T>> + Send + 'a>>;

pub trait MeasurementClock: Send + Sync {
    fn now(&self) -> Instant;
}

pub struct MonotonicClock;

impl MeasurementClock for MonotonicClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct HostFacts {
    pub os: String,
    pub architecture: String,
    pub cpu_model: String,
    pub kernel_version: String,
}

pub trait HostProbe: Send + Sync {
    fn inspect(&self) -> MeasurementResult<HostFacts>;
}

pub struct NativeHostProbe;

impl HostProbe for NativeHostProbe {
    fn inspect(&self) -> MeasurementResult<HostFacts> {
        #[cfg(target_os = "linux")]
        {
            File::open("/dev/kvm")
                .map_err(|_| MeasurementError::Refused(MicroVmRefusal::MissingKvm))?;
            let cpu_model = std::fs::read_to_string("/proc/cpuinfo")
                .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))?
                .lines()
                .find_map(|line| line.strip_prefix("model name\t: "))
                .ok_or(MeasurementError::Invalid(INVALID_HOST_FACTS))?
                .to_owned();
            let facts = HostFacts {
                os: "Linux".to_owned(),
                architecture: command_output("uname", &["-m"])?,
                cpu_model,
                kernel_version: command_output("uname", &["-r"])?,
            };
            facts.validate()?;
            Ok(facts)
        }
        #[cfg(target_os = "macos")]
        {
            let hypervisor = Command::new("sysctl")
                .args(["-n", "kern.hv_support"])
                .output()
                .map_err(|_| MeasurementError::Refused(MicroVmRefusal::MissingEntitlement))?;
            if !hypervisor.status.success() || hypervisor.stdout != b"1\n" {
                return Err(MeasurementError::Refused(MicroVmRefusal::MissingEntitlement));
            }
            let executable = std::env::current_exe()
                .map_err(|_| MeasurementError::Refused(MicroVmRefusal::MissingEntitlement))?;
            let output = Command::new("codesign")
                .args(["-d", "--entitlements", "-"])
                .arg(executable)
                .output()
                .map_err(|_| MeasurementError::Refused(MicroVmRefusal::MissingEntitlement))?;
            if !output.status.success()
                || !String::from_utf8_lossy(&output.stdout)
                    .contains("com.apple.security.virtualization")
            {
                return Err(MeasurementError::Refused(MicroVmRefusal::MissingEntitlement));
            }
            let facts = HostFacts {
                os: command_output("sw_vers", &["-productVersion"])?,
                architecture: command_output("uname", &["-m"])?,
                cpu_model: mac_cpu_model()?,
                kernel_version: command_output("uname", &["-r"])?,
            };
            facts.validate()?;
            Ok(facts)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            Err(MeasurementError::Refused(MicroVmRefusal::InsufficientIsolation))
        }
    }
}

#[cfg(target_os = "macos")]
fn mac_cpu_model() -> MeasurementResult<String> {
    let report = command_output("system_profiler", &["SPHardwareDataType"])?;
    report
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("Chip:")
                .or_else(|| line.trim().strip_prefix("Processor Name:"))
        })
        .map(|value| value.trim().to_owned())
        .ok_or(MeasurementError::Invalid(INVALID_HOST_FACTS))
}

fn command_output(program: &str, args: &[&str]) -> MeasurementResult<String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))?;
    if !output.status.success() {
        return Err(MeasurementError::Invalid(INVALID_HOST_FACTS));
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_owned())
        .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))
}

impl HostFacts {
    fn validate(&self) -> MeasurementResult<()> {
        for value in [&self.os, &self.architecture, &self.cpu_model, &self.kernel_version] {
            if value.is_empty()
                || value.len() > MAX_HOST_FIELD_LENGTH
                || value.chars().any(|ch| ch.is_control() || matches!(ch, '/' | '\\'))
            {
                return Err(MeasurementError::Invalid(INVALID_HOST_FACTS));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ArtifactDigests {
    pub kernel_sha256: String,
    pub rootfs_sha256: String,
    pub sidecar_sha256: Option<String>,
}

impl ArtifactDigests {
    fn validate(&self) -> MeasurementResult<()> {
        for digest in
            [Some(&self.kernel_sha256), Some(&self.rootfs_sha256), self.sidecar_sha256.as_ref()]
                .into_iter()
                .flatten()
        {
            if digest.len() != SHA256_HEX_LENGTH
                || !digest
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            {
                return Err(MeasurementError::Invalid(INVALID_DIGEST));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct CycleTimings {
    pub preflight_ns: u64,
    pub boot_to_handshake_ns: u64,
    pub first_output_ns: u64,
    pub stop_ns: u64,
    pub teardown_ns: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct BootPercentiles {
    pub samples: usize,
    pub p50_ns: u64,
    pub p95_ns: u64,
    pub p99_ns: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct MeasurementRecord {
    pub host: HostFacts,
    pub digests: ArtifactDigests,
    pub cycles: Vec<CycleTimings>,
    pub first_cycle_start_ns: u64,
    pub subsequent_start: Option<BootPercentiles>,
    pub residue: Vec<TeardownResidue>,
}

pub trait SessionCycle: Send {
    fn run(&mut self) -> MeasurementFuture<'_, CycleTimings>;
}

#[derive(Default)]
struct Milestones {
    preflight_end: Option<Instant>,
    handshake: Option<Instant>,
    backend_stopped: Option<Instant>,
}

type SharedMilestones = Arc<Mutex<Milestones>>;

enum Milestone {
    Preflight,
    Handshake,
    BackendStopped,
}

fn mark(kind: Milestone, marks: &SharedMilestones, clock: &dyn MeasurementClock) -> Result<()> {
    let mut marks = marks.lock().map_err(|_| Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InsufficientIsolation,
    })?;
    let slot = match kind {
        Milestone::Preflight => &mut marks.preflight_end,
        Milestone::Handshake => &mut marks.handshake,
        Milestone::BackendStopped => &mut marks.backend_stopped,
    };
    *slot = Some(clock.now());
    Ok(())
}

struct MeasuredBackend {
    inner: Arc<dyn SessionBackend>,
    marks: SharedMilestones,
    clock: Arc<dyn MeasurementClock>,
}

impl SessionBackend for MeasuredBackend {
    fn verify_artifacts(&self, spec: &SessionSpec) -> Result<()> {
        self.inner.verify_artifacts(spec)
    }
    fn verify_host(&self, spec: &SessionSpec) -> Result<()> {
        self.inner.verify_host(spec)
    }
    fn verify_sandbox(&self, spec: &SessionSpec) -> Result<()> {
        self.inner.verify_sandbox(spec)
    }
    fn launch(
        &self,
        spec: &SessionSpec,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
    ) -> Result<BackendHandle> {
        mark(Milestone::Preflight, &self.marks, self.clock.as_ref())?;
        let inner = self.inner.launch(spec, share, scratch)?;
        Ok(BackendHandle::from_driver(Box::new(MeasuredDriver {
            inner,
            marks: Arc::clone(&self.marks),
            clock: Arc::clone(&self.clock),
        })))
    }
    fn recover(&self, record: &MicroVmRecord, attempt: RunAttempt) -> Result<TeardownReport> {
        self.inner.recover(record, attempt)
    }
}

struct MeasuredDriver {
    inner: BackendHandle,
    marks: SharedMilestones,
    clock: Arc<dyn MeasurementClock>,
}

impl BackendDriver for MeasuredDriver {
    fn probe_liveness(&self) -> Result<bool> {
        self.inner.probe_liveness()
    }

    fn share_binding(&self) -> ShareBinding {
        self.inner.share_binding()
    }

    fn stop(&self, grace: Duration) -> Result<GuestExit> {
        let result = self.inner.stop(grace);
        mark(Milestone::BackendStopped, &self.marks, self.clock.as_ref())?;
        result
    }
    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(self.inner.wait())
    }
    fn connect_vsock(&self, port: u32) -> Result<Box<dyn VmStream>> {
        self.inner.connect_vsock(port)
    }
}

struct MeasuredTransport {
    inner: Arc<dyn GuestTransport>,
    marks: SharedMilestones,
    clock: Arc<dyn MeasurementClock>,
}

impl GuestTransport for MeasuredTransport {
    fn handshake(
        &self,
        backend: &BackendHandle,
        description: &SessionDescription,
        nonce: &[u8; HOST_NONCE_BYTES],
    ) -> Result<GuestHandshake> {
        let handshake = self.inner.handshake(backend, description, nonce)?;
        mark(Milestone::Handshake, &self.marks, self.clock.as_ref())?;
        Ok(handshake)
    }
    fn send(&self, frame: GuestFrame) -> Result<()> {
        self.inner.send(frame)
    }
    fn exchange(&self, frame: GuestFrame) -> Result<GuestFrame> {
        self.inner.exchange(frame)
    }
    fn exchange_bounded(&self, frame: GuestFrame, timeout: Duration) -> Result<GuestFrame> {
        self.inner.exchange_bounded(frame, timeout)
    }
    fn abort_exchange(&self) -> Result<()> {
        self.inner.abort_exchange()
    }
    fn next(&self) -> Pin<Box<dyn Future<Output = Result<GuestFrame>> + Send + '_>> {
        self.inner.next()
    }
    fn close_stdin(&self, sequence: u64) -> Result<()> {
        self.inner.close_stdin(sequence)
    }
    fn open_mcp(&self, backend: &BackendHandle) -> Result<Box<dyn VmStream>> {
        self.inner.open_mcp(backend)
    }
    fn start_egress(
        &self,
        backend: &BackendHandle,
        session: &MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        capability: &[u8],
    ) -> Result<()> {
        self.inner.start_egress(backend, session, nonce, capability)
    }
}

pub struct MicroVmCycle {
    spec: Option<SessionSpec>,
    services: SessionServices,
    clock: Arc<dyn MeasurementClock>,
    marks: SharedMilestones,
}

impl MicroVmCycle {
    pub fn new(
        spec: SessionSpec,
        backend: Arc<dyn SessionBackend>,
        records: Arc<dyn SessionRecords>,
        gateway: Arc<dyn SessionGateway>,
        transport: Arc<dyn GuestTransport>,
        session_clock: Arc<dyn SessionClock>,
        clock: Arc<dyn MeasurementClock>,
    ) -> Self {
        let marks = Arc::new(Mutex::new(Milestones::default()));
        let services = SessionServices::new(
            Arc::new(MeasuredBackend {
                inner: backend,
                marks: Arc::clone(&marks),
                clock: Arc::clone(&clock),
            }),
            records,
            gateway,
            Arc::new(MeasuredTransport {
                inner: transport,
                marks: Arc::clone(&marks),
                clock: Arc::clone(&clock),
            }),
            session_clock,
        );
        Self { spec: Some(spec), services, clock, marks }
    }
}

impl SessionCycle for MicroVmCycle {
    fn run(&mut self) -> MeasurementFuture<'_, CycleTimings> {
        Box::pin(async {
            let spec =
                self.spec.take().ok_or(MeasurementError::Invalid("cycle already measured"))?;
            let start = self.clock.now();
            let (session, mut events) = MicroVmSession::start(spec, self.services.clone()).await?;
            let observed = async {
                loop {
                    let event = tokio::time::timeout(FIRST_OUTPUT_DEADLINE, events.recv())
                        .await
                        .map_err(|_| MeasurementError::Invalid(OUTPUT_WAIT_FAILED))?
                        .ok_or(MeasurementError::Invalid(OUTPUT_WAIT_FAILED))?;
                    match event {
                        SessionEvent::Stdout { .. } | SessionEvent::Stderr { .. } => {
                            return Ok(self.clock.now());
                        }
                        SessionEvent::Exited { .. } => {
                            return Err(MeasurementError::Invalid(OUTPUT_WAIT_FAILED));
                        }
                        _ => {}
                    }
                }
            }
            .await;
            let first_output = match observed {
                Ok(time) => time,
                Err(error) => {
                    let report = session.stop(STOP_GRACE).await?;
                    if !report.residue.is_empty()
                        || !report.guest_stopped
                        || !report.sidecars_reaped
                        || !report.mounts_released
                        || !report.overlay_removed
                    {
                        return Err(MeasurementError::Residue(report.residue));
                    }
                    return Err(error);
                }
            };
            let stop_started = self.clock.now();
            let report = session.stop(STOP_GRACE).await?;
            let teardown_end = self.clock.now();
            if !report.residue.is_empty()
                || !report.guest_stopped
                || !report.sidecars_reaped
                || !report.mounts_released
                || !report.overlay_removed
            {
                return Err(MeasurementError::Residue(report.residue));
            }
            let marks =
                self.marks.lock().map_err(|_| MeasurementError::Invalid(MISSING_MILESTONE))?;
            let preflight_end =
                marks.preflight_end.ok_or(MeasurementError::Invalid(MISSING_MILESTONE))?;
            let handshake = marks.handshake.ok_or(MeasurementError::Invalid(MISSING_MILESTONE))?;
            let backend_stopped =
                marks.backend_stopped.ok_or(MeasurementError::Invalid(MISSING_MILESTONE))?;
            Ok(CycleTimings {
                preflight_ns: elapsed(start, preflight_end)?,
                boot_to_handshake_ns: elapsed(preflight_end, handshake)?,
                first_output_ns: elapsed(handshake, first_output)?,
                stop_ns: elapsed(stop_started, backend_stopped)?,
                teardown_ns: elapsed(backend_stopped, teardown_end)?,
            })
        })
    }
}

pub struct MeasurementSpec<'a> {
    pub cycles: usize,
    pub host: &'a dyn HostProbe,
    pub clock: Arc<dyn MeasurementClock>,
    pub digests: ArtifactDigests,
    pub cycle_factory:
        &'a dyn Fn(usize, Arc<dyn MeasurementClock>) -> MeasurementResult<Box<dyn SessionCycle>>,
}

pub async fn measure_microvm(spec: MeasurementSpec<'_>) -> MeasurementResult<MeasurementRecord> {
    if spec.cycles == 0 {
        return Err(MeasurementError::Invalid("cycle count must be positive"));
    }
    let host = spec.host.inspect()?;
    host.validate()?;
    spec.digests.validate()?;
    let mut cycles = Vec::with_capacity(spec.cycles);
    for index in 0..spec.cycles {
        let mut cycle = (spec.cycle_factory)(index, Arc::clone(&spec.clock))?;
        cycles.push(cycle.run().await?);
    }
    let first_cycle_start_ns =
        start_duration(cycles.first().ok_or(MeasurementError::Invalid("missing measured cycle"))?)?;
    let subsequent_start = if cycles.len() > 1 {
        let mut values: Vec<u64> =
            cycles.iter().skip(1).map(start_duration).collect::<MeasurementResult<_>>()?;
        values.sort_unstable();
        Some(BootPercentiles {
            samples: values.len(),
            p50_ns: percentile(&values, P50)?,
            p95_ns: percentile(&values, P95)?,
            p99_ns: percentile(&values, P99)?,
        })
    } else {
        None
    };
    Ok(MeasurementRecord {
        host,
        digests: spec.digests,
        cycles,
        first_cycle_start_ns,
        subsequent_start,
        residue: Vec::new(),
    })
}

fn start_duration(cycle: &CycleTimings) -> MeasurementResult<u64> {
    cycle
        .preflight_ns
        .checked_add(cycle.boot_to_handshake_ns)
        .ok_or(MeasurementError::Invalid(INVALID_CLOCK))
}

fn percentile(sorted: &[u64], numerator: usize) -> MeasurementResult<u64> {
    let rank = sorted
        .len()
        .checked_mul(numerator)
        .and_then(|value| value.checked_add(PERCENTILE_DENOMINATOR - 1))
        .map(|value| value / PERCENTILE_DENOMINATOR)
        .and_then(|value| value.checked_sub(1))
        .ok_or(MeasurementError::Invalid("invalid percentile population"))?;
    sorted.get(rank).copied().ok_or(MeasurementError::Invalid("missing percentile sample"))
}

fn elapsed(start: Instant, end: Instant) -> MeasurementResult<u64> {
    let nanos = end
        .checked_duration_since(start)
        .ok_or(MeasurementError::Invalid(INVALID_CLOCK))?
        .as_nanos();
    u64::try_from(nanos).map_err(|_| MeasurementError::Invalid(INVALID_CLOCK))
}
