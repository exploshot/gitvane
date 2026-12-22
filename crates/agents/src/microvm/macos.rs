#[cfg(feature = "test-support")]
use std::cell::RefCell;
use std::{
    collections::HashMap,
    ffi::CStr,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    os::fd::AsRawFd,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
#[cfg(feature = "test-support")]
use objc2::runtime::AnyObject;
use objc2::{
    AnyThread, ClassType, DefinedClass, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
#[cfg(feature = "test-support")]
use objc2_foundation::NSDictionary;
use objc2_foundation::{
    NSArray, NSData, NSDebugDescriptionErrorKey, NSError, NSFileHandle, NSObject, NSObjectProtocol,
    NSString, NSURL,
};
use objc2_virtualization::{
    VZDirectorySharingDeviceConfiguration, VZDiskImageStorageDeviceAttachment,
    VZEntropyDeviceConfiguration, VZFileHandleSerialPortAttachment, VZGenericMachineIdentifier,
    VZGenericPlatformConfiguration, VZLinuxBootLoader, VZNetworkDeviceConfiguration,
    VZSerialPortConfiguration, VZSharedDirectory, VZSingleDirectoryShare,
    VZSocketDeviceConfiguration, VZStorageDeviceConfiguration, VZVirtioBlockDeviceConfiguration,
    VZVirtioConsoleDeviceSerialPortConfiguration, VZVirtioEntropyDeviceConfiguration,
    VZVirtioFileSystemDevice, VZVirtioFileSystemDeviceConfiguration, VZVirtioSocketDevice,
    VZVirtioSocketDeviceConfiguration, VZVirtualMachine, VZVirtualMachineConfiguration,
    VZVirtualMachineDelegate, VZVirtualMachineState,
};
use rustix::fs::{FlockOperation, RenameFlags, flock, renameat_with};
use sha2::{Digest, Sha256};
use shared_errors::microvm::{ResidueKind, TeardownResidue};
use shared_errors::{
    Error, GuestBootEvent, GuestBootStage, MicroVmFailureCause, MicroVmRefusal, MicroVmSessionId,
    MicroVmStage, Result, VzErrorDomain, VzOperation,
};
use shared_types::microvm::GuestExit;
use tempfile::TempDir;

use super::backend::{
    ArtifactIdentity, BackendDriver, BackendHandle, BootPhase, BootTraceEvent, BootTraceKind,
    BootTraceSnapshot, ConsoleTail, Device, DevicePlan, EGRESS_PORT, GuestExitFuture,
    KERNEL_COMMAND_LINE, RELAY_PORT, RestoreFailureReason, RuntimeBootStage, SHA256_BYTES,
    ShareBinding, SnapshotFallbackReason, TemplateCaptureIssue, VmStartKind, VmStartTiming,
    VmStream, copy_sparse, copy_sparse_preallocated, disk_digest, restore_scratch_source,
    verify_digest,
};
use super::overlay::{STAGED_SCRATCH_FILE_NAME, StagedScratch};

const VM_EVENT_CAPACITY: usize = 1;
const QUEUE_LABEL: &str = "com.gitvane.microvm";
const BOOT_TIMEOUT: Duration = Duration::from_secs(30);
const VM_STOP_EXIT_TIMEOUT: Duration = Duration::from_secs(10);
const VSOCK_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const VSOCK_READ_TIMEOUT: Duration = Duration::from_secs(2);
const CONSOLE_READER_NAME: &str = "gitvane-vm-console";
const KERNEL_NAME: &str = "kernel";
const BASE_DISK_NAME: &str = "base-disk";
pub const SNAPSHOT_DIRECTORY: &str = "vm-snapshots";
const SNAPSHOT_DIRECTORY_MODE: u32 = 0o700;
const SNAPSHOT_FILE_MODE: u32 = 0o600;
const SNAPSHOT_FILE_LINKS: u64 = 1;
const TEMPLATE_SHARE: &str = "empty-share";
const TEMPLATE_SCRATCH: &str = "scratch.raw";
const TEMPLATE_STATE: &str = "state.vzvmsave";
const TEMPLATE_MACHINE_ID: &str = "machine-id";
const MACHINE_ID_MAX_BYTES: u64 = 4096;
const TEMPLATE_PUBLICATION_LOCK_EXTENSION: &str = "lock";
const TEMPLATE_SHARE_EXTENSION: &str = "share";
const CONSOLE_READ_BYTES: usize = 4096;
const GUEST_READY_MARKER: &[u8] = b"gitvane-service: task listening";
const BOOT_EVENT_LIMIT: usize = 12;
const BOOT_TRACE_EVENT_LIMIT: usize = 2048;
const BOOT_TRACE_LINE_LIMIT: usize = 128;
const VZ_DETAIL_LIMIT: usize = 256;
const MIN_SAVE_RESTORE_DARWIN_MAJOR: u32 = 23;
const SNAPSHOT_MACOS_CONFIG_DOMAIN: &[u8] = b"gitvane-virtualization-framework-layout-v5\0";
const STAGED_ARTIFACT_CACHE_LIMIT: usize = 4;
const VIRTUALIZATION_ENTITLEMENT_NAME: &str = "com.apple.security.virtualization";
pub(crate) fn check_virtualization_entitlement() -> Result<()> {
    use objc2_core_foundation::{CFBoolean, CFError, CFRetained, CFString};
    use objc2_security::{SecCSFlags, SecCode, SecTask, errSecSuccess};

    if !super::host::hypervisor_supported()? {
        return Err(refusal(MicroVmStage::Preflight, MicroVmRefusal::HypervisorUnavailable));
    }
    let task = unsafe { SecTask::from_self(None) }.ok_or_else(|| {
        refusal(MicroVmStage::Preflight, MicroVmRefusal::SecurityQueryFailed { code: None })
    })?;
    let mut code: *mut SecCode = std::ptr::null_mut();
    let status = unsafe { SecCode::copy_self(SecCSFlags::empty(), (&mut code).into()) };
    let code = std::ptr::NonNull::new(code).map(|code| unsafe { CFRetained::from_raw(code) });
    if status != errSecSuccess {
        return Err(refusal(
            MicroVmStage::Preflight,
            MicroVmRefusal::SecurityQueryFailed { code: Some(i64::from(status)) },
        ));
    }
    let code = code.ok_or_else(|| {
        refusal(MicroVmStage::Preflight, MicroVmRefusal::SecurityQueryFailed { code: None })
    })?;
    let status = unsafe { code.check_validity(SecCSFlags::empty(), None) };
    let valid = if status == errSecSuccess { Ok(()) } else { Err(i64::from(status)) };
    let mut error: *mut CFError = std::ptr::null_mut();
    let value = unsafe {
        task.value_for_entitlement(&CFString::from_str(VIRTUALIZATION_ENTITLEMENT_NAME), &mut error)
    };
    let query = match std::ptr::NonNull::new(error) {
        Some(error) => Err(unsafe { CFRetained::from_raw(error) }.code() as i64),
        None => Ok(value
            .as_ref()
            .and_then(|value| value.downcast_ref::<CFBoolean>())
            .map(CFBoolean::as_bool)),
    };
    super::host::validate_entitlement(valid, query)
}

#[derive(Clone, Copy)]
enum VmOperation {
    Start,
    Pause,
    Resume,
}

impl VmOperation {
    fn diagnostic(self) -> VzOperation {
        match self {
            Self::Start => VzOperation::Start,
            Self::Pause => VzOperation::Pause,
            Self::Resume => VzOperation::Resume,
        }
    }
}

fn guest_init_stage(value: &str) -> Option<GuestBootStage> {
    match value {
        "devtmpfs" => Some(GuestBootStage::Devtmpfs),
        "proc" => Some(GuestBootStage::Proc),
        "root-read-only" => Some(GuestBootStage::RootReadOnly),
        "sysfs" => Some(GuestBootStage::Sysfs),
        "cgroup" => Some(GuestBootStage::Cgroup),
        "loopback" => Some(GuestBootStage::Loopback),
        "run-tmpfs" => Some(GuestBootStage::RunTmpfs),
        "tmp-tmpfs" => Some(GuestBootStage::TmpTmpfs),
        "runtime-directory" => Some(GuestBootStage::RuntimeDirectory),
        "egress-certificate" => Some(GuestBootStage::EgressCertificate),
        "worktree-virtiofs" => Some(GuestBootStage::WorktreeVirtiofs),
        "services" => Some(GuestBootStage::Services),
        _ => None,
    }
}

fn guest_boot_events(tail: &[u8]) -> Vec<GuestBootEvent> {
    let mut events = Vec::new();
    for line in tail.split(|byte| *byte == b'\n') {
        let Ok(line) = std::str::from_utf8(line) else { continue };
        if let Some(event) = guest_boot_event(line.trim_end_matches('\r')) {
            if events.len() == BOOT_EVENT_LIMIT {
                events.remove(0);
            }
            events.push(event);
        }
    }
    events
}

fn guest_boot_event(line: &str) -> Option<GuestBootEvent> {
    if let Some(stage) = line.strip_prefix("gitvane-init: ") {
        if let Some(stage) = guest_init_stage(stage) {
            return Some(GuestBootEvent::Init(stage));
        }
        if let Some(failure) = stage.strip_prefix("failed at ")
            && let Some((stage, status)) =
                failure.strip_suffix(')').and_then(|failure| failure.split_once(" (exit "))
            && let Some(stage) = guest_init_stage(stage)
            && let Ok(exit_code) = status.parse::<u32>()
        {
            return Some(GuestBootEvent::InitFailed { stage, exit_code });
        }
        return Some(GuestBootEvent::InitUnrecognised);
    }
    match line {
        "gitvane-service: task start" => Some(GuestBootEvent::TaskStarted),
        "gitvane-service: task listening" => Some(GuestBootEvent::TaskListening),
        _ if line.starts_with("gitvane-service: task failure ") => Some(GuestBootEvent::TaskFailed),
        _ if line.starts_with("Kernel panic -") => Some(GuestBootEvent::KernelPanic),
        _ => None,
    }
}

fn runtime_boot_stage(line: &str) -> Option<RuntimeBootStage> {
    match line {
        "gitvane-runtime: scratch-restore" => Some(RuntimeBootStage::ScratchRestore),
        "gitvane-runtime: scratch-format" => Some(RuntimeBootStage::ScratchFormat),
        "gitvane-runtime: scratch-mount" => Some(RuntimeBootStage::ScratchMount),
        "gitvane-runtime: scratch-permissions" => Some(RuntimeBootStage::ScratchPermissions),
        "gitvane-runtime: store-overlay" => Some(RuntimeBootStage::StoreOverlay),
        "gitvane-runtime: optional-layers" => Some(RuntimeBootStage::OptionalLayers),
        "gitvane-runtime: user-layer" => Some(RuntimeBootStage::UserLayer),
        _ => None,
    }
}

struct BootTraceState {
    events: Vec<BootTraceEvent>,
    truncated: bool,
    vsock_attempted: bool,
    retry_pending: bool,
    handshake_accepted: bool,
}

struct BootTrace {
    origin: Instant,
    state: Mutex<BootTraceState>,
    session_id: MicroVmSessionId,
}

impl BootTrace {
    fn new(origin: Instant, session_id: MicroVmSessionId) -> Self {
        Self {
            origin,
            state: Mutex::new(BootTraceState {
                events: Vec::new(),
                truncated: false,
                vsock_attempted: false,
                retry_pending: false,
                handshake_accepted: false,
            }),
            session_id,
        }
    }

    fn failed(&self) -> Error {
        failure(MicroVmStage::Boot, &self.session_id)
    }

    fn record(&self, kind: BootTraceKind) -> Result<()> {
        self.record_at(kind, Instant::now())
    }

    fn record_at(&self, kind: BootTraceKind, now: Instant) -> Result<()> {
        let elapsed = now.checked_duration_since(self.origin).ok_or_else(|| self.failed())?;
        let elapsed_ns = u64::try_from(elapsed.as_nanos()).map_err(|_| self.failed())?;
        let mut state = self.state.lock().map_err(|_| self.failed())?;
        let handshake_accepted = kind == BootTraceKind::HandshakeAccepted;
        if state.events.len() == BOOT_TRACE_EVENT_LIMIT {
            state.truncated = true;
        } else {
            state.events.push(BootTraceEvent { elapsed_ns, kind });
        }
        if handshake_accepted {
            state.handshake_accepted = true;
        }
        Ok(())
    }

    fn begin_connect(&self) -> Result<bool> {
        let mut state = self.state.lock().map_err(|_| self.failed())?;
        if state.handshake_accepted {
            return Ok(false);
        }
        let kind = if !state.vsock_attempted {
            BootTraceKind::FirstVsockConnectAttempt
        } else if state.retry_pending {
            BootTraceKind::VsockConnectRetry
        } else {
            BootTraceKind::VsockConnectAdditional
        };
        state.vsock_attempted = true;
        state.retry_pending = false;
        drop(state);
        self.record(kind)?;
        Ok(true)
    }

    fn end_connect(&self, failed: bool) -> Result<()> {
        if failed {
            self.record(BootTraceKind::VsockConnectFailed)?;
        }
        let mut state = self.state.lock().map_err(|_| self.failed())?;
        state.retry_pending = failed;
        Ok(())
    }

    fn snapshot(&self) -> Result<BootTraceSnapshot> {
        let state = self.state.lock().map_err(|_| self.failed())?;
        let mut events = state.events.clone();
        events.sort_by_key(|event| event.elapsed_ns);
        Ok(BootTraceSnapshot { events, truncated: state.truncated })
    }
}

struct ConsoleBootParser {
    line: Vec<u8>,
    discarded: bool,
    first_byte: bool,
}

impl ConsoleBootParser {
    fn new() -> Self {
        Self { line: Vec::new(), discarded: false, first_byte: false }
    }

    fn record(&mut self, trace: &BootTrace, phase: BootPhase, bytes: &[u8]) -> Result<()> {
        if !self.first_byte && !bytes.is_empty() {
            self.first_byte = true;
            trace.record(BootTraceKind::KernelFirstConsoleByte { phase })?;
        }
        for byte in bytes {
            if *byte == b'\n' {
                if !self.discarded
                    && let Ok(line) = std::str::from_utf8(&self.line)
                {
                    let line = line.trim_end_matches('\r');
                    if let Some(event) = guest_boot_event(line) {
                        trace.record(BootTraceKind::Guest { phase, event })?;
                    }
                    if let Some(stage) = runtime_boot_stage(line) {
                        trace.record(BootTraceKind::Runtime { phase, stage })?;
                    }
                }
                self.line.clear();
                self.discarded = false;
            } else if !self.discarded {
                if self.line.len() == BOOT_TRACE_LINE_LIMIT {
                    self.line.clear();
                    self.discarded = true;
                } else {
                    self.line.push(*byte);
                }
            }
        }
        Ok(())
    }
}

fn guest_ready_failure(
    tail: &[u8],
    stopped: bool,
    state_error: bool,
    timed_out: bool,
) -> Option<MicroVmFailureCause> {
    if state_error {
        return Some(MicroVmFailureCause::VmStateError { console_tail: guest_boot_events(tail) });
    }
    if stopped {
        return Some(MicroVmFailureCause::VmStopped { console_tail: guest_boot_events(tail) });
    }
    if tail.windows(GUEST_READY_MARKER.len()).any(|part| part == GUEST_READY_MARKER) {
        return None;
    }
    if timed_out {
        return Some(MicroVmFailureCause::GuestReadyTimeout {
            console_tail: guest_boot_events(tail),
        });
    }
    None
}

#[cfg(feature = "test-support")]
pub(crate) fn guest_ready_failure_for_test(
    tail: &[u8],
    stopped: bool,
    state_error: bool,
    timed_out: bool,
) -> Option<MicroVmFailureCause> {
    guest_ready_failure(tail, stopped, state_error, timed_out)
}

fn vz_error_domain(value: &str) -> VzErrorDomain {
    match value {
        "VZErrorDomain" => VzErrorDomain::Virtualization,
        "NSCocoaErrorDomain" => VzErrorDomain::Cocoa,
        "NSPOSIXErrorDomain" => VzErrorDomain::Posix,
        _ => VzErrorDomain::Other,
    }
}

fn save_restore_supported<F>(
    supported: bool,
    restore_candidate: bool,
    validate: F,
    phase: BootPhase,
    trace: &BootTrace,
) -> Result<bool>
where
    F: FnOnce() -> std::result::Result<(), Retained<NSError>>,
{
    if !supported {
        return Ok(false);
    }
    match validate() {
        Ok(()) => Ok(true),
        Err(error) => {
            if phase == BootPhase::Session && restore_candidate {
                trace.record(BootTraceKind::VzRestoreCompleted {
                    failure: Some(RestoreFailureReason::ConfigurationValidation {
                        domain: vz_error_domain(&error.domain().to_string()),
                        code: error.code() as i64,
                    }),
                })?;
            }
            Ok(false)
        }
    }
}

#[cfg(feature = "test-support")]
pub(crate) fn save_restore_validation_failure_for_test(
    session_id: &MicroVmSessionId,
) -> Result<(bool, BootTraceSnapshot)> {
    let trace = BootTrace::new(Instant::now(), session_id.clone());
    let supported = save_restore_supported(
        true,
        true,
        || {
            Err(unsafe {
                NSError::errorWithDomain_code_userInfo(
                    &NSString::from_str("VZErrorDomain"),
                    2,
                    None,
                )
            })
        },
        BootPhase::Session,
        &trace,
    )?;
    Ok((supported, trace.snapshot()?))
}

fn bounded_vz_detail(value: &str) -> Option<String> {
    let detail: String =
        value.chars().filter(|character| !character.is_control()).take(VZ_DETAIL_LIMIT).collect();
    let detail = detail.trim();
    if detail.is_empty() { None } else { Some(detail.to_owned()) }
}

fn vz_error_detail(error: &NSError) -> Option<String> {
    let description = error.userInfo().objectForKey(unsafe { NSDebugDescriptionErrorKey })?;
    let description = description.downcast::<NSString>().ok()?;
    bounded_vz_detail(&description.to_string())
}

#[cfg(feature = "test-support")]
pub(crate) fn vz_error_detail_for_test(value: &str) -> Option<String> {
    let description = NSString::from_str(value);
    let object: &AnyObject = description.as_super().as_super();
    let info = NSDictionary::<NSString, AnyObject>::from_slices(
        &[unsafe { NSDebugDescriptionErrorKey }],
        &[object],
    );
    let domain = NSString::from_str("VZErrorDomain");
    let error = unsafe { NSError::errorWithDomain_code_userInfo(&domain, 2, Some(&info)) };
    vz_error_detail(&error)
}

#[cfg(feature = "test-support")]
pub(crate) fn guest_boot_events_for_test(tail: &[u8]) -> Vec<GuestBootEvent> {
    guest_boot_events(tail)
}

#[cfg(feature = "test-support")]
pub(crate) fn boot_trace_for_test(
    session_id: &MicroVmSessionId,
    chunks: &[&[u8]],
) -> Result<BootTraceSnapshot> {
    let trace = BootTrace::new(Instant::now(), session_id.clone());
    let mut parser = ConsoleBootParser::new();
    for chunk in chunks {
        parser.record(&trace, BootPhase::Session, chunk)?;
    }
    trace.snapshot()
}

#[derive(Clone)]
enum TemplateState {
    Ready { built_now: bool },
    Fallback(SnapshotFallbackReason),
}

enum SessionIdentity {
    Ready { bytes: Vec<u8>, lock: File },
    Busy,
    Invalid,
}

struct TemplateFailureCache {
    entries: Mutex<HashMap<String, Arc<Mutex<Option<SnapshotFallbackReason>>>>>,
}

impl TemplateFailureCache {
    fn new() -> Self {
        Self { entries: Mutex::new(HashMap::new()) }
    }

    fn entry(
        &self,
        key: &str,
        session_id: &MicroVmSessionId,
    ) -> Result<Arc<Mutex<Option<SnapshotFallbackReason>>>> {
        let mut entries =
            self.entries.lock().map_err(|_| failure(MicroVmStage::Boot, session_id))?;
        Ok(Arc::clone(entries.entry(key.to_owned()).or_insert_with(|| Arc::new(Mutex::new(None)))))
    }
}

static TEMPLATE_FAILURES: OnceLock<TemplateFailureCache> = OnceLock::new();
static FAILED_BOOT_ACTORS: OnceLock<Mutex<HashMap<MicroVmSessionId, Vec<VzActor>>>> =
    OnceLock::new();
#[cfg(feature = "test-support")]
thread_local! {
    static FAILED_BOOT_TRACE: RefCell<Option<BootTraceSnapshot>> = const { RefCell::new(None) };
}

#[cfg(feature = "test-support")]
pub(crate) fn take_failed_boot_trace_for_test() -> io::Result<Option<BootTraceSnapshot>> {
    FAILED_BOOT_TRACE.with(|slot| {
        slot.try_borrow_mut()
            .map(|mut trace| trace.take())
            .map_err(|_| io::Error::other("failed boot trace busy"))
    })
}

#[cfg(feature = "test-support")]
fn record_failed_boot_trace(trace: &BootTrace) -> Result<()> {
    let snapshot = trace.snapshot()?;
    FAILED_BOOT_TRACE.with(|slot| -> Result<()> {
        *slot.try_borrow_mut().map_err(|_| failure(MicroVmStage::Boot, &trace.session_id))? =
            Some(snapshot);
        Ok(())
    })
}

#[cfg(feature = "test-support")]
pub(crate) fn failed_boot_trace_round_trip_for_test(
    session_id: &MicroVmSessionId,
    reason: RestoreFailureReason,
) -> Result<BootTraceSnapshot> {
    let trace = BootTrace::new(Instant::now(), session_id.clone());
    trace.record(BootTraceKind::VzRestoreCompleted { failure: Some(reason) })?;
    record_failed_boot_trace(&trace)?;
    take_failed_boot_trace_for_test()
        .map_err(|_| failure(MicroVmStage::Boot, session_id))?
        .ok_or_else(|| failure(MicroVmStage::Boot, session_id))
}

enum SessionStartMode {
    Normal,
    #[cfg(feature = "test-support")]
    RetainFailedActor,
    #[cfg(feature = "test-support")]
    FailBeforeActor,
    #[cfg(feature = "test-support")]
    InspectConfiguredIdentity(Arc<Mutex<Option<Vec<u8>>>>),
}

impl SessionStartMode {
    fn retain_failed_actor(&self) -> bool {
        match self {
            Self::Normal => false,
            #[cfg(feature = "test-support")]
            Self::RetainFailedActor => true,
            #[cfg(feature = "test-support")]
            Self::FailBeforeActor => false,
            #[cfg(feature = "test-support")]
            Self::InspectConfiguredIdentity(_) => false,
        }
    }
}

fn retain_failed_actor(actor: VzActor) {
    let actors = FAILED_BOOT_ACTORS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut actors = match actors.lock() {
        Ok(actors) => actors,
        Err(poisoned) => poisoned.into_inner(),
    };
    actors.entry(actor.session_id.clone()).or_default().push(actor);
}

fn template_failures() -> &'static TemplateFailureCache {
    TEMPLATE_FAILURES.get_or_init(TemplateFailureCache::new)
}

pub(crate) fn stop_failed_boot(session_id: &MicroVmSessionId) -> Result<bool> {
    let Some(actors) = FAILED_BOOT_ACTORS.get() else {
        return Ok(false);
    };
    let mut actors = actors.lock().map_err(|_| failure(MicroVmStage::Stop, session_id))?;
    let stopped = if let Some(registered) = actors.get(session_id) {
        for actor in registered {
            actor.stop(Duration::ZERO)?;
        }
        actors.remove(session_id)
    } else {
        None
    };
    drop(actors);
    let found = stopped.is_some();
    drop(stopped);
    Ok(found)
}

#[cfg(feature = "test-support")]
pub(crate) fn failed_boot_actor_active_for_test(session_id: &MicroVmSessionId) -> Result<bool> {
    let actors = FAILED_BOOT_ACTORS.get().ok_or_else(|| failure(MicroVmStage::Boot, session_id))?;
    let actors = actors.lock().map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    let registered =
        actors.get(session_id).ok_or_else(|| failure(MicroVmStage::Boot, session_id))?;
    if registered.len() != 1 || registered[0].boot_phase != BootPhase::Session {
        return Err(failure(MicroVmStage::Boot, session_id));
    }
    registered[0].in_process_vm_active()
}

fn template_failure_key(plan: &DevicePlan) -> String {
    let mut digest = Sha256::new();
    digest.update(SNAPSHOT_MACOS_CONFIG_DOMAIN);
    digest.update(plan.snapshot_key().as_bytes());
    digest.update(plan.scratch_digest());
    format!("{:x}", digest.finalize())
}

fn template_with_cache<F>(
    cache: &TemplateFailureCache,
    key: &str,
    snapshot: &Path,
    session_id: &MicroVmSessionId,
    build: F,
) -> Result<TemplateState>
where
    F: FnOnce() -> Result<TemplateState>,
{
    let entry = cache.entry(key, session_id)?;
    let mut cached = entry.lock().map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    let lock = open_template_lock(snapshot)?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(rustix::io::Errno::WOULDBLOCK) => {
            return Ok(TemplateState::Fallback(SnapshotFallbackReason::IdentityBusy));
        }
        Err(_) => return Err(failure(MicroVmStage::Boot, session_id)),
    }
    if let Some(reason) = cached.clone()
        && !snapshot_present(snapshot)?
    {
        return Ok(TemplateState::Fallback(reason));
    }
    let template = build()?;
    *cached = if let TemplateState::Fallback(
        reason @ (SnapshotFallbackReason::Unsupported | SnapshotFallbackReason::CaptureFailed),
    ) = &template
    {
        Some(reason.clone())
    } else {
        None
    };
    Ok(template)
}

fn open_template_lock(snapshot: &Path) -> Result<File> {
    let lock_path = snapshot.with_extension(TEMPLATE_PUBLICATION_LOCK_EXTENSION);
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(SNAPSHOT_FILE_MODE)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&lock_path)
        .map_err(|_| refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))?;
    let metadata = lock
        .metadata()
        .map_err(|_| refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != SNAPSHOT_FILE_MODE
        || metadata.nlink() != SNAPSHOT_FILE_LINKS
    {
        return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation));
    }
    Ok(lock)
}

fn template_capture_state(
    capture: Result<bool>,
    issue: &Option<TemplateCaptureIssue>,
) -> Result<TemplateState> {
    let saved = match capture {
        Ok(saved) => saved,
        Err(Error::MicroVmFailed {
            cause:
                Some(
                    MicroVmFailureCause::VzError { operation: VzOperation::Save, .. }
                    | MicroVmFailureCause::VzCallbackTimeout { operation: VzOperation::Save, .. }
                    | MicroVmFailureCause::VzCallbackDisconnected {
                        operation: VzOperation::Save,
                        ..
                    },
                ),
            ..
        }) => false,
        Err(error) => return Err(error),
    };
    if saved && issue.is_none() {
        Ok(TemplateState::Ready { built_now: true })
    } else {
        Ok(TemplateState::Fallback(SnapshotFallbackReason::CaptureFailed))
    }
}

fn finish_template_capture(
    capture: Result<bool>,
    issue: Option<TemplateCaptureIssue>,
    pending: &Path,
    snapshot: &Path,
    session_id: &MicroVmSessionId,
    boot_trace: &BootTrace,
) -> Result<TemplateState> {
    let issue = if issue.is_none() && !template_share_valid(snapshot)? {
        Some(TemplateCaptureIssue::Directory)
    } else {
        issue
    };
    let state = template_capture_state(capture, &issue)?;
    let valid = matches!(&state, TemplateState::Ready { .. });
    boot_trace.record(BootTraceKind::TemplateCaptureValidated { valid })?;
    if let Some(issue) = issue {
        boot_trace.record(BootTraceKind::TemplateCaptureRejected { issue })?;
    }
    if !valid {
        return Ok(state);
    }
    publish_template(pending, snapshot, session_id)
}

fn capture_cleanup_failure(
    error: Error,
    expected_stage: MicroVmStage,
    boot_trace: &BootTrace,
) -> Result<TemplateState> {
    let capture_failure = match &error {
        Error::MicroVmFailed { stage, .. } => *stage == expected_stage,
        Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree,
        } => expected_stage == MicroVmStage::Mount,
        _ => false,
    };
    if !capture_failure {
        return Err(error);
    }
    boot_trace.record(BootTraceKind::TemplateCaptureValidated { valid: false })?;
    Ok(TemplateState::Fallback(SnapshotFallbackReason::CaptureFailed))
}

fn with_unpublished_share_cleanup<F>(snapshot: &Path, build: F) -> Result<TemplateState>
where
    F: FnOnce() -> Result<TemplateState>,
{
    let result = build();
    if !snapshot_present(snapshot)? {
        match std::fs::remove_dir(snapshot.with_extension(TEMPLATE_SHARE_EXTENSION)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation));
            }
        }
    }
    result
}

#[cfg(feature = "test-support")]
pub fn unpublished_share_cleanup_for_test(
    snapshot: &Path,
    capture_failed: bool,
) -> Result<VmStartKind> {
    let state = with_unpublished_share_cleanup(snapshot, || {
        if capture_failed {
            Ok(TemplateState::Fallback(SnapshotFallbackReason::CaptureFailed))
        } else {
            Ok(TemplateState::Ready { built_now: true })
        }
    })?;
    Ok(match state {
        TemplateState::Ready { built_now: true } => VmStartKind::ColdBoot,
        TemplateState::Ready { built_now: false } => VmStartKind::Restore,
        TemplateState::Fallback(reason) => VmStartKind::ColdBootFallback(reason),
    })
}

fn receive_restore_completion(
    call_rx: mpsc::Receiver<Result<()>>,
    rx: mpsc::Receiver<(Option<RestoreFailureReason>, Instant)>,
    started: Instant,
    timeout: Duration,
    boot_trace: &BootTrace,
    session_id: &MicroVmSessionId,
) -> Result<Option<RestoreFailureReason>> {
    let (reason, completed_at) = match call_rx.recv_timeout(timeout) {
        Ok(Ok(())) => match rx.recv_timeout(timeout.saturating_sub(started.elapsed())) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                (Some(RestoreFailureReason::CallbackTimeout), Instant::now())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                (Some(RestoreFailureReason::CallbackDisconnected), Instant::now())
            }
        },
        Ok(Err(error)) => return Err(error),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            (Some(RestoreFailureReason::DispatchTimeout), Instant::now())
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            (Some(RestoreFailureReason::DispatchDisconnected), Instant::now())
        }
    };
    boot_trace
        .record_at(BootTraceKind::VzRestoreCompleted { failure: reason.clone() }, completed_at)?;
    if matches!(
        &reason,
        Some(
            RestoreFailureReason::DispatchTimeout
                | RestoreFailureReason::DispatchDisconnected
                | RestoreFailureReason::CallbackTimeout
                | RestoreFailureReason::CallbackDisconnected
        )
    ) {
        return Err(failure(MicroVmStage::Boot, session_id));
    }
    Ok(reason)
}

fn recoverable_restore_failure(
    boot_trace: &BootTrace,
    reason: RestoreFailureReason,
) -> Result<Option<RestoreFailureReason>> {
    boot_trace.record(BootTraceKind::VzRestoreCompleted { failure: Some(reason.clone()) })?;
    Ok(Some(reason))
}

fn vm_terminal(state: VZVirtualMachineState) -> bool {
    matches!(state, VZVirtualMachineState::Stopped | VZVirtualMachineState::Error)
}

pub(crate) fn stop_virtual_machine(
    session_id: &MicroVmSessionId,
    grace: Duration,
    exit_timeout: Duration,
    mut state: impl FnMut() -> Result<VZVirtualMachineState>,
    request_stop: impl FnOnce() -> Result<bool>,
    force_stop: impl FnOnce(Instant) -> Result<()>,
    mut wait_terminal: impl FnMut(Instant) -> Result<bool>,
) -> Result<GuestExit> {
    if vm_terminal(state()?) {
        return Ok(GuestExit::Lost);
    }
    if request_stop()? && wait_terminal(Instant::now() + grace)? {
        return Ok(GuestExit::Lost);
    }
    let deadline = Instant::now() + exit_timeout;
    match state()? {
        VZVirtualMachineState::Stopped | VZVirtualMachineState::Error => {
            return Ok(GuestExit::Lost);
        }
        VZVirtualMachineState::Running | VZVirtualMachineState::Paused => force_stop(deadline)?,
        VZVirtualMachineState::Stopping => {}
        _ => return Err(failure(MicroVmStage::Stop, session_id)),
    }
    if wait_terminal(deadline)? {
        Ok(GuestExit::Lost)
    } else {
        Err(Error::MicroVmTeardown {
            session_id: session_id.clone(),
            residue: vec![TeardownResidue {
                kind: ResidueKind::VmProcess,
                identifier: session_id.as_str().to_owned(),
            }],
        })
    }
}

#[cfg(feature = "test-support")]
pub(crate) fn vm_terminal_for_test(state: VZVirtualMachineState) -> bool {
    vm_terminal(state)
}

fn send_restore_callback_result(
    error: *mut NSError,
    tx: &mpsc::SyncSender<(Option<RestoreFailureReason>, Instant)>,
) {
    let failure = if error.is_null() {
        None
    } else {
        let error = unsafe { &*error };
        Some(RestoreFailureReason::Framework {
            domain: vz_error_domain(&error.domain().to_string()),
            code: error.code() as i64,
        })
    };
    let _ = tx.send((failure, Instant::now()));
}

#[cfg(feature = "test-support")]
pub(crate) fn restore_completion_for_test(
    session_id: &MicroVmSessionId,
    scenario: Option<RestoreFailureReason>,
) -> Result<(Result<Option<RestoreFailureReason>>, BootTraceSnapshot)> {
    let trace = BootTrace::new(Instant::now(), session_id.clone());
    let (call_tx, call_rx) = mpsc::sync_channel(1);
    let (callback_tx, callback_rx) = mpsc::sync_channel(1);
    let mut call_tx = Some(call_tx);
    let mut callback_tx = Some(callback_tx);
    match scenario {
        Some(RestoreFailureReason::DispatchTimeout) => {}
        Some(RestoreFailureReason::DispatchDisconnected) => call_tx = None,
        Some(RestoreFailureReason::CallbackTimeout) => {
            call_tx
                .as_ref()
                .ok_or_else(|| failure(MicroVmStage::Boot, session_id))?
                .send(Ok(()))
                .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
        }
        Some(RestoreFailureReason::CallbackDisconnected) => {
            call_tx
                .as_ref()
                .ok_or_else(|| failure(MicroVmStage::Boot, session_id))?
                .send(Ok(()))
                .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
            callback_tx = None;
        }
        Some(RestoreFailureReason::Framework { domain, code }) => {
            call_tx
                .as_ref()
                .ok_or_else(|| failure(MicroVmStage::Boot, session_id))?
                .send(Ok(()))
                .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
            let name = match domain {
                VzErrorDomain::Virtualization => "VZErrorDomain",
                VzErrorDomain::Cocoa => "NSCocoaErrorDomain",
                VzErrorDomain::Posix => "NSPOSIXErrorDomain",
                VzErrorDomain::Other => "OtherErrorDomain",
            };
            let error = unsafe {
                NSError::errorWithDomain_code_userInfo(
                    &NSString::from_str(name),
                    code as isize,
                    None,
                )
            };
            send_restore_callback_result(
                &*error as *const NSError as *mut NSError,
                callback_tx.as_ref().ok_or_else(|| failure(MicroVmStage::Boot, session_id))?,
            );
        }
        None => {
            call_tx
                .as_ref()
                .ok_or_else(|| failure(MicroVmStage::Boot, session_id))?
                .send(Ok(()))
                .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
            send_restore_callback_result(
                std::ptr::null_mut(),
                callback_tx.as_ref().ok_or_else(|| failure(MicroVmStage::Boot, session_id))?,
            );
        }
        Some(
            RestoreFailureReason::InvalidStateFile
            | RestoreFailureReason::LinuxApiRejected { .. }
            | RestoreFailureReason::LinuxApiStatusIncomplete { .. }
            | RestoreFailureReason::LinuxApiTransportFailed { .. }
            | RestoreFailureReason::LinuxVmExited { .. }
            | RestoreFailureReason::LinuxLaunchFailed { .. },
        ) => {
            return Err(failure(MicroVmStage::Boot, session_id));
        }
        Some(RestoreFailureReason::ConfigurationValidation { .. }) => {
            return Err(failure(MicroVmStage::Boot, session_id));
        }
        Some(RestoreFailureReason::ShareBindingFailed) => {
            trace.record(BootTraceKind::VzRestoreCompleted { failure: None })?;
            trace.record(BootTraceKind::VzRestoreCompleted {
                failure: Some(RestoreFailureReason::ShareBindingFailed),
            })?;
            return Ok((Err(failure(MicroVmStage::Mount, session_id)), trace.snapshot()?));
        }
        Some(reason @ (RestoreFailureReason::StateFileIo | RestoreFailureReason::ResumeFailed)) => {
            let result = recoverable_restore_failure(&trace, reason);
            return Ok((result, trace.snapshot()?));
        }
    }
    let result = receive_restore_completion(
        call_rx,
        callback_rx,
        Instant::now(),
        Duration::ZERO,
        &trace,
        session_id,
    );
    drop(call_tx);
    drop(callback_tx);
    Ok((result, trace.snapshot()?))
}

#[cfg(feature = "test-support")]
pub(crate) fn template_cleanup_failure_for_test(
    session_id: &MicroVmSessionId,
    error: Error,
    expected_stage: MicroVmStage,
) -> Result<VmStartKind> {
    let trace = BootTrace::new(Instant::now(), session_id.clone());
    let state = capture_cleanup_failure(error, expected_stage, &trace)?;
    Ok(match state {
        TemplateState::Ready { .. } => VmStartKind::ColdBoot,
        TemplateState::Fallback(reason) => VmStartKind::ColdBootFallback(reason),
    })
}

#[cfg(feature = "test-support")]
pub(crate) fn template_published_after_failure_for_test(
    session_id: &MicroVmSessionId,
) -> Result<(usize, VmStartKind, VmStartKind)> {
    let cache = TemplateFailureCache::new();
    let root = tempfile::tempdir().map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    let snapshot = root.path().join("snapshot");
    let mut builds = 0;
    let first = template_with_cache(&cache, "shared-key", &snapshot, session_id, || {
        builds += 1;
        Ok(TemplateState::Fallback(SnapshotFallbackReason::CaptureFailed))
    })?;
    std::fs::DirBuilder::new()
        .mode(SNAPSHOT_DIRECTORY_MODE)
        .create(&snapshot)
        .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    for name in [TEMPLATE_STATE, TEMPLATE_SCRATCH] {
        let path = snapshot.join(name);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(SNAPSHOT_FILE_MODE)
            .open(path)
            .and_then(|mut file| file.write_all(b"valid"))
            .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    }
    create_machine_identifier(&snapshot.join(TEMPLATE_MACHINE_ID), session_id)?;
    std::fs::DirBuilder::new()
        .mode(SNAPSHOT_DIRECTORY_MODE)
        .create(snapshot.join(TEMPLATE_SHARE))
        .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    std::fs::DirBuilder::new()
        .mode(SNAPSHOT_DIRECTORY_MODE)
        .create(snapshot.with_extension(TEMPLATE_SHARE_EXTENSION))
        .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    let second = template_with_cache(&cache, "shared-key", &snapshot, session_id, || {
        builds += 1;
        if template_valid(&snapshot)? {
            Ok(TemplateState::Ready { built_now: false })
        } else {
            Ok(TemplateState::Fallback(SnapshotFallbackReason::Invalid))
        }
    })?;
    let kind = |state| match state {
        TemplateState::Ready { built_now: false } => VmStartKind::Restore,
        TemplateState::Ready { built_now: true } => VmStartKind::ColdBoot,
        TemplateState::Fallback(reason) => VmStartKind::ColdBootFallback(reason),
    };
    Ok((builds, kind(first), kind(second)))
}

#[cfg(feature = "test-support")]
pub(crate) fn template_publication_lock_for_test(session_id: &MicroVmSessionId) -> Result<bool> {
    let cache = TemplateFailureCache::new();
    let root = tempfile::tempdir().map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    let snapshot = root.path().join("snapshot");
    let mut locked = false;
    template_with_cache(&cache, "shared-key", &snapshot, session_id, || {
        let competing = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(snapshot.with_extension(TEMPLATE_PUBLICATION_LOCK_EXTENSION))
            .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
        locked = flock(&competing, FlockOperation::NonBlockingLockExclusive).is_err();
        Ok(TemplateState::Fallback(SnapshotFallbackReason::CaptureFailed))
    })?;
    Ok(locked)
}

#[cfg(feature = "test-support")]
pub(crate) fn template_failure_cache_for_test(
    session_id: &MicroVmSessionId,
    failed_key: &str,
    other_key: &str,
) -> Result<(usize, VmStartKind, VmStartKind, VmStartKind)> {
    let cache = TemplateFailureCache::new();
    let root = tempfile::tempdir().map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    let snapshot = root.path().join("snapshot");
    let mut builds = 0;
    let first = template_with_cache(&cache, failed_key, &snapshot, session_id, || {
        builds += 1;
        let capture = Err(Error::MicroVmFailed {
            stage: MicroVmStage::Boot,
            session_id: session_id.clone(),
            cause: Some(MicroVmFailureCause::VzError {
                operation: VzOperation::Save,
                domain: VzErrorDomain::Virtualization,
                code: 2,
                detail: None,
                console_tail: Vec::new(),
            }),
        });
        template_capture_state(capture.map(|()| true), &None)
    })?;
    let repeated = template_with_cache(&cache, failed_key, &snapshot, session_id, || {
        builds += 1;
        Ok(TemplateState::Ready { built_now: true })
    })?;
    let other = template_with_cache(&cache, other_key, &snapshot, session_id, || {
        builds += 1;
        Ok(TemplateState::Ready { built_now: true })
    })?;
    let kind = |state| match state {
        TemplateState::Ready { .. } => VmStartKind::ColdBoot,
        TemplateState::Fallback(reason) => VmStartKind::ColdBootFallback(reason),
    };
    Ok((builds, kind(first), kind(repeated), kind(other)))
}

#[cfg(feature = "test-support")]
pub(crate) fn template_saved_state_cache_for_test(
    session_id: &MicroVmSessionId,
    failed_key: &str,
    other_key: &str,
    invalid_file: bool,
) -> Result<(usize, VmStartKind, VmStartKind, VmStartKind, bool)> {
    let cache = TemplateFailureCache::new();
    let root = tempfile::tempdir().map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    let pending = root.path().join("pending");
    std::fs::create_dir(&pending).map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    std::fs::set_permissions(&pending, std::fs::Permissions::from_mode(SNAPSHOT_DIRECTORY_MODE))
        .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    let state_path = pending.join(TEMPLATE_STATE);
    if invalid_file {
        File::create(&state_path).map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    }
    let snapshot = root.path().join("snapshot");
    let trace = BootTrace::new(Instant::now(), session_id.clone());
    let mut builds = 0;
    let first = template_with_cache(&cache, failed_key, &snapshot, session_id, || {
        builds += 1;
        let capture = validate_saved_state(&state_path, session_id);
        let issue = template_capture_issue(&pending)?;
        finish_template_capture(capture, issue, &pending, &snapshot, session_id, &trace)
    })?;
    let repeated = template_with_cache(&cache, failed_key, &snapshot, session_id, || {
        builds += 1;
        Ok(TemplateState::Ready { built_now: true })
    })?;
    let other = template_with_cache(&cache, other_key, &snapshot, session_id, || {
        builds += 1;
        Ok(TemplateState::Ready { built_now: true })
    })?;
    let kind = |state| match state {
        TemplateState::Ready { .. } => VmStartKind::ColdBoot,
        TemplateState::Fallback(reason) => VmStartKind::ColdBootFallback(reason),
    };
    Ok((builds, kind(first), kind(repeated), kind(other), snapshot.exists()))
}

#[cfg(feature = "test-support")]
pub(crate) fn template_capture_concurrency_for_test(
    session_id: &MicroVmSessionId,
) -> Result<usize> {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let cache = Arc::new(TemplateFailureCache::new());
    let barrier = Arc::new(Barrier::new(3));
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let root = tempfile::tempdir().map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    let snapshot = root.path().join("snapshot");
    std::thread::scope(|scope| -> Result<usize> {
        let mut workers = Vec::new();
        for _ in 0..2 {
            let cache = Arc::clone(&cache);
            let barrier = Arc::clone(&barrier);
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak);
            let snapshot = snapshot.clone();
            workers.push(scope.spawn(move || {
                barrier.wait();
                template_with_cache(&cache, "shared-key", &snapshot, session_id, || {
                    let count = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(count, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(50));
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(TemplateState::Fallback(SnapshotFallbackReason::CaptureFailed))
                })
            }));
        }
        barrier.wait();
        for worker in workers {
            worker.join().map_err(|_| failure(MicroVmStage::Boot, session_id))??;
        }
        Ok(peak.load(Ordering::SeqCst))
    })
}

fn release_staged_scratch_for_restage(
    staged: &mut Option<StagedScratch>,
    session_id: &MicroVmSessionId,
) -> Result<()> {
    let scratch = staged.take().ok_or_else(|| failure(MicroVmStage::Mount, session_id))?;
    scratch.release()?;
    drop(scratch);
    Ok(())
}

fn restage_after_failed_restore(
    plan: &DevicePlan,
    staged: &mut Option<StagedScratch>,
) -> Result<(Arc<TempDir>, StagedScratch, Vec<Device>)> {
    release_staged_scratch_for_restage(staged, plan.session_id())?;
    restore_scratch_source(plan)?;
    stage_artifacts(plan)
}

#[cfg(feature = "test-support")]
pub(crate) fn restage_after_failed_restore_for_test(
    plan: &DevicePlan,
    staged: &mut Option<StagedScratch>,
) -> Result<(Arc<TempDir>, StagedScratch, Vec<Device>)> {
    restage_after_failed_restore(plan, staged)
}

#[cfg(feature = "test-support")]
pub(crate) fn release_staged_scratch_for_restage_for_test(
    staged: &mut Option<StagedScratch>,
    session_id: &MicroVmSessionId,
) -> Result<()> {
    release_staged_scratch_for_restage(staged, session_id)
}

struct StopSignal {
    terminal: tokio::sync::watch::Sender<Option<bool>>,
    wake: mpsc::SyncSender<()>,
}

impl StopSignal {
    fn signal(&self, error: bool) {
        self.terminal.send_replace(Some(error));
        match self.wake.try_send(()) {
            Ok(()) | Err(mpsc::TrySendError::Full(())) => {}
            Err(mpsc::TrySendError::Disconnected(())) => {}
        }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "GitVaneVmDelegate"]
    #[ivars = Arc<StopSignal>]
    struct VmDelegate;

    unsafe impl NSObjectProtocol for VmDelegate {}

    unsafe impl VZVirtualMachineDelegate for VmDelegate {
        #[unsafe(method(guestDidStopVirtualMachine:))]
        fn guest_did_stop(&self, _vm: &VZVirtualMachine) {
            self.ivars().signal(false);
        }

        #[unsafe(method(virtualMachine:didStopWithError:))]
        fn did_stop_with_error(&self, _vm: &VZVirtualMachine, _error: &NSError) {
            self.ivars().signal(true);
        }
    }
);

struct Machine {
    vm: Retained<VZVirtualMachine>,
    _delegate: Retained<VmDelegate>,
    signal: Arc<StopSignal>,
}

pub struct VzActor {
    queue: DispatchRetained<DispatchQueue>,
    machine: usize,
    terminal: tokio::sync::watch::Receiver<Option<bool>>,
    terminal_events: Mutex<mpsc::Receiver<()>>,
    session_id: MicroVmSessionId,
    console_output: UnixStream,
    console_tail: Arc<ConsoleTail>,
    boot_trace: Arc<BootTrace>,
    boot_phase: BootPhase,
    staged_artifacts: Option<Arc<TempDir>>,
    staged_scratch: Option<StagedScratch>,
    template_storage: Option<TempDir>,
    identity_lock: Option<File>,
    #[cfg(feature = "test-support")]
    test_state_override: Mutex<Option<VZVirtualMachineState>>,
}

struct SaveRestoreConfig {
    machine_identifier: Option<Vec<u8>>,
    identity_lock: Option<File>,
    supported: bool,
    #[cfg(feature = "test-support")]
    identity_observer: Option<Arc<Mutex<Option<Vec<u8>>>>>,
}

impl SaveRestoreConfig {
    fn unsupported() -> Self {
        Self {
            machine_identifier: None,
            identity_lock: None,
            supported: false,
            #[cfg(feature = "test-support")]
            identity_observer: None,
        }
    }
}

impl VzActor {
    pub fn start(plan: &DevicePlan, started: Instant) -> Result<BackendHandle> {
        Self::start_with_mode(plan, started, SessionStartMode::Normal)
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn fail_after_session_start_for_test(
        plan: &DevicePlan,
        started: Instant,
    ) -> Result<BackendHandle> {
        Self::start_with_mode(plan, started, SessionStartMode::RetainFailedActor)
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn fail_before_actor_for_test(plan: &DevicePlan, started: Instant) -> Result<()> {
        Self::start_with_mode(plan, started, SessionStartMode::FailBeforeActor).map(|_| ())
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn configured_session_identity_for_test(plan: &DevicePlan) -> Result<Vec<u8>> {
        let observer = Arc::new(Mutex::new(None));
        let started = Instant::now();
        let trace = Arc::new(BootTrace::new(started, plan.session_id().clone()));
        let handle = Self::start_traced(
            plan,
            started,
            SessionStartMode::InspectConfiguredIdentity(Arc::clone(&observer)),
            trace,
        )?;
        drop(handle);
        let identifier =
            observer.lock().map_err(|_| failure(MicroVmStage::Boot, plan.session_id()))?.take();
        identifier.ok_or_else(|| failure(MicroVmStage::Boot, plan.session_id()))
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn error_state_lifecycle_for_test(
        plan: &DevicePlan,
    ) -> Result<(GuestExit, bool, bool, bool)> {
        let (artifacts, scratch, devices) = stage_artifacts(plan)?;
        let trace = Arc::new(BootTrace::new(Instant::now(), plan.session_id().clone()));
        let (actor, _) = Self::build(
            plan,
            artifacts,
            scratch,
            devices,
            SaveRestoreConfig::unsupported(),
            trace,
            BootPhase::Session,
        )?;
        let scratch_path = actor
            .staged_scratch
            .as_ref()
            .ok_or_else(|| failure(MicroVmStage::Mount, plan.session_id()))?
            .path()
            .to_path_buf();
        *actor
            .test_state_override
            .lock()
            .map_err(|_| failure(MicroVmStage::Stop, plan.session_id()))? =
            Some(VZVirtualMachineState::Error);
        let stopped = actor.stop(Duration::ZERO)?;
        let active = actor.in_process_vm_active()?;
        drop(actor);
        let scratch_released = !scratch_path.exists();
        let (artifacts, scratch, devices) = stage_artifacts(plan)?;
        let trace = Arc::new(BootTrace::new(Instant::now(), plan.session_id().clone()));
        let (mut actor, _) = Self::build(
            plan,
            artifacts,
            scratch,
            devices,
            SaveRestoreConfig::unsupported(),
            trace,
            BootPhase::Session,
        )?;
        *actor
            .test_state_override
            .lock()
            .map_err(|_| failure(MicroVmStage::Stop, plan.session_id()))? =
            Some(VZVirtualMachineState::Error);
        actor.destroy_stopped_machine()?;
        let destroyed = actor.machine == 0;
        let (_, scratch, _) = restage_after_failed_restore(plan, &mut actor.staged_scratch)?;
        drop(scratch);
        drop(actor);
        Ok((stopped, active, scratch_released, destroyed))
    }

    fn start_with_mode(
        plan: &DevicePlan,
        started: Instant,
        mode: SessionStartMode,
    ) -> Result<BackendHandle> {
        let boot_trace = Arc::new(BootTrace::new(started, plan.session_id().clone()));
        let result = Self::start_traced(plan, started, mode, Arc::clone(&boot_trace));
        #[cfg(feature = "test-support")]
        if result.is_err() {
            record_failed_boot_trace(&boot_trace)?;
        }
        result
    }

    fn start_traced(
        plan: &DevicePlan,
        started: Instant,
        mode: SessionStartMode,
        boot_trace: Arc<BootTrace>,
    ) -> Result<BackendHandle> {
        boot_trace.record_at(BootTraceKind::DevicePlanStarted, started)?;
        for (kind, at) in plan.plan_events() {
            boot_trace.record_at(kind.clone(), *at)?;
        }
        boot_trace.record(BootTraceKind::DevicePlanReady)?;
        #[cfg(feature = "test-support")]
        if matches!(&mode, SessionStartMode::FailBeforeActor) {
            return Err(failure(MicroVmStage::Boot, plan.session_id()));
        }
        let snapshot = snapshot_for_plan(plan)?;
        let snapshot_supported = snapshot.is_some() && supports_save_restore(plan.session_id())?;
        let template = match snapshot.as_deref() {
            Some(snapshot) if snapshot_supported => {
                let key = template_failure_key(plan);
                let template = template_with_cache(
                    template_failures(),
                    &key,
                    snapshot,
                    plan.session_id(),
                    || Self::ensure_template(plan, snapshot, Arc::clone(&boot_trace)),
                )?;
                checked_template_setup(plan, snapshot, template)?
            }
            None => TemplateState::Fallback(SnapshotFallbackReason::RestoredSetup),
            Some(_) => TemplateState::Fallback(SnapshotFallbackReason::Unsupported),
        };
        let (template, machine_identifier, identity_lock) =
            select_session_identity(template, snapshot.as_deref(), plan.session_id())?;
        let (template, staged_artifacts, staged_scratch, devices) =
            prepare_session_artifacts(plan, snapshot.as_deref(), template, &boot_trace)?;
        let (machine_identifier, identity_lock) = match &template {
            TemplateState::Ready { .. } => (machine_identifier, identity_lock),
            TemplateState::Fallback(_) => (None, None),
        };
        let (mut actor, save_supported) = Self::build(
            plan,
            staged_artifacts,
            staged_scratch,
            devices,
            SaveRestoreConfig {
                machine_identifier,
                identity_lock,
                supported: snapshot_supported,
                #[cfg(feature = "test-support")]
                identity_observer: match &mode {
                    SessionStartMode::InspectConfiguredIdentity(observer) => {
                        Some(Arc::clone(observer))
                    }
                    _ => None,
                },
            },
            Arc::clone(&boot_trace),
            BootPhase::Session,
        )?;
        #[cfg(feature = "test-support")]
        if matches!(&mode, SessionStartMode::InspectConfiguredIdentity(_)) {
            return Ok(BackendHandle::from_driver(Box::new(actor)));
        }
        let startup = (|| -> Result<VmStartKind> {
            actor.boot_trace.record(BootTraceKind::SessionVmBuilt)?;
            let kind = match template {
                TemplateState::Ready { built_now } if save_supported => {
                    let snapshot = snapshot
                        .as_deref()
                        .ok_or_else(|| failure(MicroVmStage::Boot, plan.session_id()))?;
                    match actor.restore(&snapshot.join(TEMPLATE_STATE), plan)? {
                        None if built_now => VmStartKind::ColdBoot,
                        None => VmStartKind::Restore,
                        Some(reason) => {
                            actor.stop(Duration::ZERO)?;
                            actor.destroy_stopped_machine()?;
                            let (artifacts, scratch, devices) =
                                restage_after_failed_restore(plan, &mut actor.staged_scratch)?;
                            let (replacement, _) = Self::build(
                                plan,
                                artifacts,
                                scratch,
                                devices,
                                SaveRestoreConfig::unsupported(),
                                Arc::clone(&actor.boot_trace),
                                BootPhase::Session,
                            )?;
                            let stopped = std::mem::replace(&mut actor, replacement);
                            drop(stopped);
                            actor.boot_trace.record(BootTraceKind::SessionVmBuilt)?;
                            actor.operate(VmOperation::Start)?;
                            VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
                                reason,
                            ))
                        }
                    }
                }
                TemplateState::Ready { .. } => {
                    actor.set_session_share(plan)?;
                    actor.operate(VmOperation::Start)?;
                    VmStartKind::ColdBootFallback(SnapshotFallbackReason::Unsupported)
                }
                TemplateState::Fallback(reason) => {
                    actor.operate(VmOperation::Start)?;
                    VmStartKind::ColdBootFallback(reason)
                }
            };
            if mode.retain_failed_actor() {
                return Err(failure(MicroVmStage::Boot, plan.session_id()));
            }
            let staged = actor
                .staged_scratch
                .as_ref()
                .ok_or_else(|| failure(MicroVmStage::Mount, plan.session_id()))?;
            staged.release()?;
            actor.staged_scratch = None;
            Ok(kind)
        })();
        match startup {
            Ok(kind) => Ok(BackendHandle::from_timed_driver(
                Box::new(actor),
                VmStartTiming { kind, elapsed: started.elapsed() },
            )),
            Err(error) => {
                if mode.retain_failed_actor() || actor.stop(Duration::ZERO).is_err() {
                    retain_failed_actor(actor);
                }
                Err(error)
            }
        }
    }

    fn build(
        plan: &DevicePlan,
        staged_artifacts: Arc<TempDir>,
        staged_scratch: StagedScratch,
        devices: Vec<Device>,
        save_restore: SaveRestoreConfig,
        boot_trace: Arc<BootTrace>,
        boot_phase: BootPhase,
    ) -> Result<(Self, bool)> {
        let queue = DispatchQueue::new(QUEUE_LABEL, None);
        let vcpus = plan.vcpus();
        let memory_bytes = plan.memory_bytes();
        let session_id = plan.session_id().clone();
        let (build_tx, build_rx) = mpsc::sync_channel(1);
        let vm_queue = queue.clone();
        let failure_id = session_id.clone();
        let validation_trace = Arc::clone(&boot_trace);
        let identity_lock = save_restore.identity_lock;
        let (terminal_tx, terminal) = tokio::sync::watch::channel(None);
        let (wake, terminal_events) = mpsc::sync_channel(VM_EVENT_CAPACITY);
        let reader_wake = wake.clone();
        let signal = Arc::new(StopSignal { terminal: terminal_tx, wake });
        queue.exec_sync(move || {
            let built = configure(
                &devices,
                vcpus,
                memory_bytes,
                save_restore.machine_identifier.as_deref(),
                &failure_id,
            )
            .and_then(|(config, console_input, console_output)| {
                let save_supported = save_restore_supported(
                    save_restore.supported,
                    save_restore.machine_identifier.is_some(),
                    || unsafe { config.validateSaveRestoreSupportWithError() },
                    boot_phase,
                    &validation_trace,
                )?;
                let vm = unsafe {
                    VZVirtualMachine::initWithConfiguration_queue(
                        VZVirtualMachine::alloc(),
                        &config,
                        &vm_queue,
                    )
                };
                #[cfg(feature = "test-support")]
                if let Some(observer) = save_restore.identity_observer.as_ref() {
                    *observer.lock().map_err(|_| failure(MicroVmStage::Boot, &failure_id))? =
                        Some(configured_identifier(&config, &failure_id)?);
                }
                let this = VmDelegate::alloc().set_ivars(Arc::clone(&signal));
                let delegate: Retained<VmDelegate> = unsafe { msg_send![super(this), init] };
                unsafe { vm.setDelegate(Some(ProtocolObject::from_ref(&*delegate))) };
                let machine = Machine { vm, _delegate: delegate, signal };
                let state = unsafe { machine.vm.state() };
                if vm_terminal(state) {
                    machine.signal.signal(state == VZVirtualMachineState::Error);
                }
                let pointer = Box::into_raw(Box::new(machine)) as usize;
                Ok((pointer, console_input, console_output, save_supported))
            });
            let _ = build_tx.send(built);
        });
        let (pointer, mut console_input, console_output, save_supported) =
            build_rx.recv().map_err(|_| failure(MicroVmStage::Boot, &session_id))??;
        let console_tail = Arc::new(ConsoleTail::new(session_id.clone()));
        let reader_tail = Arc::clone(&console_tail);
        let reader_trace = Arc::clone(&boot_trace);
        let actor = Self {
            queue,
            machine: pointer,
            terminal,
            terminal_events: Mutex::new(terminal_events),
            session_id: session_id.clone(),
            console_output,
            console_tail,
            boot_trace,
            boot_phase,
            staged_artifacts: Some(staged_artifacts),
            staged_scratch: Some(staged_scratch),
            template_storage: None,
            identity_lock,
            #[cfg(feature = "test-support")]
            test_state_override: Mutex::new(None),
        };
        let reader =
            std::thread::Builder::new().name(CONSOLE_READER_NAME.to_owned()).spawn(move || {
                let mut bytes = [0_u8; CONSOLE_READ_BYTES];
                let mut parser = ConsoleBootParser::new();
                loop {
                    match console_input.read(&mut bytes) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => {
                            if reader_tail.record(&bytes[..count]).is_err()
                                || parser
                                    .record(&reader_trace, boot_phase, &bytes[..count])
                                    .is_err()
                            {
                                break;
                            }
                            match reader_wake.try_send(()) {
                                Ok(()) | Err(mpsc::TrySendError::Full(())) => {}
                                Err(mpsc::TrySendError::Disconnected(())) => return,
                            }
                        }
                    }
                }
                match reader_wake.try_send(()) {
                    Ok(()) | Err(mpsc::TrySendError::Full(())) => {}
                    Err(mpsc::TrySendError::Disconnected(())) => {}
                }
            });
        if reader.is_err() {
            if actor.stop(Duration::ZERO).is_err() {
                retain_failed_actor(actor);
            }
            return Err(failure(MicroVmStage::Boot, &session_id));
        }
        Ok((actor, save_supported))
    }

    fn ensure_template(
        plan: &DevicePlan,
        snapshot: &Path,
        boot_trace: Arc<BootTrace>,
    ) -> Result<TemplateState> {
        with_unpublished_share_cleanup(snapshot, || {
            Self::ensure_template_capture(plan, snapshot, boot_trace)
        })
    }

    fn ensure_template_capture(
        plan: &DevicePlan,
        snapshot: &Path,
        boot_trace: Arc<BootTrace>,
    ) -> Result<TemplateState> {
        if snapshot_present(snapshot)? {
            return if template_valid(snapshot)? {
                Ok(TemplateState::Ready { built_now: false })
            } else {
                Ok(TemplateState::Fallback(SnapshotFallbackReason::Invalid))
            };
        }
        let root =
            snapshot.parent().ok_or_else(|| failure(MicroVmStage::Boot, plan.session_id()))?;
        boot_trace.record(BootTraceKind::TemplateStorageStarted)?;
        let (pending, destination) = prepare_template_storage(plan, root, snapshot)?;
        boot_trace.record(BootTraceKind::TemplateStoragePrepared)?;
        boot_trace.record(BootTraceKind::TemplateScratchVerifyStarted)?;
        if disk_digest(&destination, plan.session_id())? != plan.scratch_digest() {
            return Ok(TemplateState::Fallback(plan.scratch_mismatch_reason()));
        }
        boot_trace.record(BootTraceKind::TemplateScratchVerified)?;
        let scratch = pending.path().join(TEMPLATE_SCRATCH);
        boot_trace.record(BootTraceKind::TemplateArtifactsStarted)?;
        let (staged_artifacts, staged_scratch, mut devices) =
            stage_artifacts_with_scratch(plan, &scratch, &destination)?;
        boot_trace.record(BootTraceKind::TemplateArtifactsStaged)?;
        use_template_share(&mut devices, snapshot, plan.session_id())?;
        let (mut actor, save_supported) = Self::build(
            plan,
            staged_artifacts,
            staged_scratch,
            devices,
            SaveRestoreConfig {
                machine_identifier: Some(read_machine_identifier(
                    &pending.path().join(TEMPLATE_MACHINE_ID),
                    plan.session_id(),
                )?),
                identity_lock: None,
                supported: true,
                #[cfg(feature = "test-support")]
                identity_observer: None,
            },
            Arc::clone(&boot_trace),
            BootPhase::Template,
        )?;
        if let Err(error) = boot_trace.record(BootTraceKind::TemplateVmBuilt) {
            if actor.stop(Duration::ZERO).is_err() {
                actor.template_storage = Some(pending);
                retain_failed_actor(actor);
            }
            return Err(error);
        }
        if !save_supported {
            drop(actor);
            boot_trace.record(BootTraceKind::TemplateActorReleased)?;
            return Ok(TemplateState::Fallback(SnapshotFallbackReason::Unsupported));
        }
        let capture = (|| -> Result<bool> {
            actor.operate(VmOperation::Start)?;
            actor.await_guest_ready()?;
            boot_trace.record(BootTraceKind::TemplateGuestReady)?;
            actor.operate(VmOperation::Pause)?;
            boot_trace.record(BootTraceKind::TemplatePaused)?;
            actor.save_template(&pending.path().join(TEMPLATE_STATE))
        })();
        if let Err(error) = actor.stop(Duration::ZERO).and_then(|_| actor.destroy_stopped_machine())
        {
            actor.template_storage = Some(pending);
            retain_failed_actor(actor);
            return capture_cleanup_failure(error, MicroVmStage::Stop, &boot_trace);
        }
        boot_trace.record(BootTraceKind::TemplateStopped)?;
        let finalized =
            finalize_template_capture(&mut actor.staged_scratch, pending.path(), plan.session_id());
        drop(actor);
        boot_trace.record(BootTraceKind::TemplateActorReleased)?;
        let issue = match finalized {
            Ok(issue) => issue,
            Err(error) => {
                return capture_cleanup_failure(error, MicroVmStage::Mount, &boot_trace);
            }
        };
        finish_template_capture(
            capture,
            issue,
            pending.path(),
            snapshot,
            plan.session_id(),
            &boot_trace,
        )
    }

    fn operate(&self, operation: VmOperation) -> Result<()> {
        let started = Instant::now();
        let (tx, rx) = mpsc::sync_channel(1);
        let (call_tx, call_rx) = mpsc::sync_channel(1);
        let pointer = self.machine;
        let trace = Arc::clone(&self.boot_trace);
        let phase = self.boot_phase;
        self.queue.exec_async(move || {
            let vm = unsafe { &*(pointer as *const Machine) };
            let block = RcBlock::new(move |error: *mut NSError| {
                let completed_at = Instant::now();
                let result = if error.is_null() {
                    Ok(())
                } else {
                    let error = unsafe { &*error };
                    let domain = vz_error_domain(&error.domain().to_string());
                    Err((domain, error.code() as i64, None))
                };
                let _ = tx.send((result, completed_at));
            });
            let called = if matches!(operation, VmOperation::Start) {
                trace.record(BootTraceKind::VzStartCalled { phase })
            } else {
                Ok(())
            };
            if called.is_err() {
                let _ = call_tx.send(called);
                return;
            }
            unsafe {
                match operation {
                    VmOperation::Start => {
                        vm.signal.terminal.send_replace(None);
                        vm.vm.startWithCompletionHandler(&block);
                    }
                    VmOperation::Pause => vm.vm.pauseWithCompletionHandler(&block),
                    VmOperation::Resume => vm.vm.resumeWithCompletionHandler(&block),
                }
            }
            let _ = call_tx.send(Ok(()));
        });
        match call_rx.recv_timeout(BOOT_TIMEOUT) {
            Ok(result) => result?,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(self.boot_failure(MicroVmFailureCause::VzCallbackTimeout {
                    operation: operation.diagnostic(),
                    console_tail: self.console_events()?,
                }));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(self.boot_failure(MicroVmFailureCause::VzCallbackDisconnected {
                    operation: operation.diagnostic(),
                    console_tail: self.console_events()?,
                }));
            }
        }
        match rx.recv_timeout(BOOT_TIMEOUT.saturating_sub(started.elapsed())) {
            Ok((result, completed_at)) => {
                if matches!(operation, VmOperation::Start) {
                    self.boot_trace
                        .record_at(BootTraceKind::VzStartCompleted { phase }, completed_at)?;
                }
                match result {
                    Ok(()) => Ok(()),
                    Err((domain, code, detail)) => {
                        Err(self.boot_failure(MicroVmFailureCause::VzError {
                            operation: operation.diagnostic(),
                            domain,
                            code,
                            detail,
                            console_tail: self.console_events()?,
                        }))
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                Err(self.boot_failure(MicroVmFailureCause::VzCallbackTimeout {
                    operation: operation.diagnostic(),
                    console_tail: self.console_events()?,
                }))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(self.boot_failure(MicroVmFailureCause::VzCallbackDisconnected {
                    operation: operation.diagnostic(),
                    console_tail: self.console_events()?,
                }))
            }
        }
    }

    fn await_guest_ready(&self) -> Result<()> {
        let deadline = Instant::now() + BOOT_TIMEOUT;
        let events = self
            .terminal_events
            .lock()
            .map_err(|_| failure(MicroVmStage::Boot, &self.session_id))?;
        super::backend::wait_until(
            &events,
            deadline,
            BOOT_TIMEOUT,
            || {
                let tail = self.console_tail.snapshot()?;
                let terminal = *self.terminal.borrow();
                if let Some(cause) = guest_ready_failure(
                    &tail,
                    terminal == Some(false),
                    terminal == Some(true),
                    Instant::now() >= deadline,
                ) {
                    return Err(self.boot_failure(cause));
                }
                Ok(tail
                    .windows(GUEST_READY_MARKER.len())
                    .any(|part| part == GUEST_READY_MARKER)
                    .then_some(()))
            },
            || failure(MicroVmStage::Boot, &self.session_id),
        )
    }

    fn console_events(&self) -> Result<Vec<GuestBootEvent>> {
        self.console_tail.snapshot().map(|tail| guest_boot_events(&tail))
    }

    fn boot_failure(&self, cause: MicroVmFailureCause) -> Error {
        Error::MicroVmFailed {
            stage: MicroVmStage::Boot,
            session_id: self.session_id.clone(),
            cause: Some(cause),
        }
    }

    fn set_session_share(&self, plan: &DevicePlan) -> Result<()> {
        let mut shares = plan.devices().iter().filter_map(|device| match device {
            Device::Share { host_path, read_only, .. } => Some((host_path, *read_only)),
            _ => None,
        });
        let (path, read_only) =
            shares.next().ok_or_else(|| failure(MicroVmStage::Mount, &self.session_id))?;
        if shares.next().is_some() {
            return Err(failure(MicroVmStage::Mount, &self.session_id));
        }
        let held = plan
            .share_file()
            .metadata()
            .map_err(|_| refusal(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch))?;
        let current = std::fs::symlink_metadata(path)
            .map_err(|_| refusal(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch))?;
        if !current.is_dir() || held.dev() != current.dev() || held.ino() != current.ino() {
            return Err(refusal(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch));
        }
        let url = file_url(path, &self.session_id)?;
        let pointer = self.machine;
        let session_id = self.session_id.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        self.queue.exec_sync(move || {
            let vm = unsafe { &*(pointer as *const Machine) };
            let device = unsafe { vm.vm.directorySharingDevices() }
                .firstObject()
                .and_then(|value| value.downcast::<VZVirtioFileSystemDevice>().ok());
            let result =
                device.ok_or_else(|| failure(MicroVmStage::Mount, &session_id)).map(|device| {
                    let directory = unsafe {
                        VZSharedDirectory::initWithURL_readOnly(
                            VZSharedDirectory::alloc(),
                            &url,
                            read_only,
                        )
                    };
                    let share = unsafe {
                        VZSingleDirectoryShare::initWithDirectory(
                            VZSingleDirectoryShare::alloc(),
                            &directory,
                        )
                    };
                    unsafe { device.setShare(Some(&share)) };
                });
            let _ = tx.send(result);
        });
        rx.recv().map_err(|_| failure(MicroVmStage::Mount, &self.session_id))?
    }

    fn restore(&self, path: &Path, plan: &DevicePlan) -> Result<Option<RestoreFailureReason>> {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(_) => {
                return recoverable_restore_failure(
                    &self.boot_trace,
                    RestoreFailureReason::StateFileIo,
                );
            }
        };
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o777 != SNAPSHOT_FILE_MODE
            || metadata.len() == 0
        {
            let failure = RestoreFailureReason::InvalidStateFile;
            self.boot_trace
                .record(BootTraceKind::VzRestoreCompleted { failure: Some(failure.clone()) })?;
            return Ok(Some(failure));
        }
        let url = match file_url(path, &self.session_id) {
            Ok(url) => url,
            Err(_) => {
                return recoverable_restore_failure(
                    &self.boot_trace,
                    RestoreFailureReason::StateFileIo,
                );
            }
        };
        let started = Instant::now();
        let (tx, rx) = mpsc::sync_channel(1);
        let (call_tx, call_rx) = mpsc::sync_channel(1);
        let pointer = self.machine;
        let trace = Arc::clone(&self.boot_trace);
        self.queue.exec_async(move || {
            let vm = unsafe { &*(pointer as *const Machine) };
            let block = RcBlock::new(move |error: *mut NSError| {
                send_restore_callback_result(error, &tx);
            });
            if let Err(error) = trace.record(BootTraceKind::VzRestoreCalled) {
                let _ = call_tx.send(Err(error));
                return;
            }
            vm.signal.terminal.send_replace(None);
            unsafe { vm.vm.restoreMachineStateFromURL_completionHandler(&url, &block) };
            let _ = call_tx.send(Ok(()));
        });
        let failure = receive_restore_completion(
            call_rx,
            rx,
            started,
            BOOT_TIMEOUT,
            &self.boot_trace,
            &self.session_id,
        )?;
        if failure.is_some() {
            return Ok(failure);
        }
        if let Err(error) = self.set_session_share(plan) {
            self.boot_trace.record(BootTraceKind::VzRestoreCompleted {
                failure: Some(RestoreFailureReason::ShareBindingFailed),
            })?;
            return Err(error);
        }
        if let Err(error) = self.operate(VmOperation::Resume) {
            self.boot_trace.record(BootTraceKind::VzRestoreCompleted {
                failure: Some(RestoreFailureReason::ResumeFailed),
            })?;
            if matches!(
                error,
                Error::MicroVmFailed {
                    cause: Some(
                        MicroVmFailureCause::VzCallbackTimeout { .. }
                            | MicroVmFailureCause::VzCallbackDisconnected { .. }
                    ),
                    ..
                }
            ) {
                return Err(error);
            }
            return Ok(Some(RestoreFailureReason::ResumeFailed));
        }
        Ok(None)
    }

    fn save_template(&self, path: &Path) -> Result<bool> {
        self.save(path)?;
        validate_saved_state(path, &self.session_id)
    }

    fn save(&self, path: &Path) -> Result<()> {
        let url = file_url(path, &self.session_id)?;
        let (tx, rx) = mpsc::sync_channel(1);
        let (call_tx, call_rx) = mpsc::sync_channel(1);
        let pointer = self.machine;
        let trace = Arc::clone(&self.boot_trace);
        self.queue.exec_async(move || {
            let vm = unsafe { &*(pointer as *const Machine) };
            let block = RcBlock::new(move |error: *mut NSError| {
                let completed_at = Instant::now();
                let result = if error.is_null() {
                    None
                } else {
                    let error = unsafe { &*error };
                    Some((vz_error_domain(&error.domain().to_string()), error.code() as i64, None))
                };
                let _ = tx.send((result, completed_at));
            });
            if let Err(error) = trace.record(BootTraceKind::TemplateSaveCalled) {
                let _ = call_tx.send(Err(error));
                return;
            }
            unsafe { vm.vm.saveMachineStateToURL_completionHandler(&url, &block) };
            let _ = call_tx.send(Ok(()));
        });
        call_rx
            .recv_timeout(BOOT_TIMEOUT)
            .map_err(|_| failure(MicroVmStage::Boot, &self.session_id))??;
        match rx.recv_timeout(BOOT_TIMEOUT) {
            Ok((result, completed_at)) => {
                let (domain, code) = match &result {
                    Some((domain, code, _)) => (Some(*domain), Some(*code)),
                    None => (None, None),
                };
                self.boot_trace.record_at(
                    BootTraceKind::TemplateSaveCompleted { domain, code },
                    completed_at,
                )?;
                match result {
                    None => Ok(()),
                    Some((domain, code, detail)) => {
                        Err(self.boot_failure(MicroVmFailureCause::VzError {
                            operation: VzOperation::Save,
                            domain,
                            code,
                            detail,
                            console_tail: self.console_events()?,
                        }))
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                Err(self.boot_failure(MicroVmFailureCause::VzCallbackTimeout {
                    operation: VzOperation::Save,
                    console_tail: self.console_events()?,
                }))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(self.boot_failure(MicroVmFailureCause::VzCallbackDisconnected {
                    operation: VzOperation::Save,
                    console_tail: self.console_events()?,
                }))
            }
        }
    }

    fn state(&self) -> Result<VZVirtualMachineState> {
        if self.machine == 0 {
            return Err(failure(MicroVmStage::Stop, &self.session_id));
        }
        #[cfg(feature = "test-support")]
        if let Some(state) = *self
            .test_state_override
            .lock()
            .map_err(|_| failure(MicroVmStage::Stop, &self.session_id))?
        {
            return Ok(state);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let pointer = self.machine;
        self.queue.exec_sync(move || {
            let vm = unsafe { &*(pointer as *const Machine) };
            let state = unsafe { vm.vm.state() };
            let _ = tx.send(state);
        });
        rx.recv().map_err(|_| failure(MicroVmStage::Stop, &self.session_id))
    }

    fn destroy_stopped_machine(&mut self) -> Result<()> {
        if !vm_terminal(self.state()?) {
            return Err(failure(MicroVmStage::Stop, &self.session_id));
        }
        let pointer = std::mem::replace(&mut self.machine, 0);
        self.queue.exec_sync(move || {
            drop(unsafe { Box::from_raw(pointer as *mut Machine) });
        });
        Ok(())
    }
}

fn snapshot_for_plan(plan: &DevicePlan) -> Result<Option<PathBuf>> {
    if plan.restored_setup() {
        return Ok(None);
    }
    snapshot_path(plan).map(Some)
}

#[cfg(feature = "test-support")]
pub(crate) fn snapshot_for_plan_for_test(plan: &DevicePlan) -> Result<Option<PathBuf>> {
    snapshot_for_plan(plan)
}

fn snapshot_path(plan: &DevicePlan) -> Result<PathBuf> {
    let scratch = plan
        .devices()
        .iter()
        .find_map(|device| match device {
            Device::ScratchDisk { path, .. } => Some(path.as_path()),
            _ => None,
        })
        .ok_or_else(|| failure(MicroVmStage::Boot, plan.session_id()))?;
    let root = scratch
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| failure(MicroVmStage::Boot, plan.session_id()))?;
    let directory = root.join(SNAPSHOT_DIRECTORY);
    match std::fs::DirBuilder::new().mode(SNAPSHOT_DIRECTORY_MODE).create(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(failure(MicroVmStage::Boot, plan.session_id())),
    }
    let metadata = std::fs::symlink_metadata(&directory)
        .map_err(|_| failure(MicroVmStage::Boot, plan.session_id()))?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != SNAPSHOT_DIRECTORY_MODE
    {
        return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation));
    }
    let mut digest = Sha256::new();
    digest.update(SNAPSHOT_MACOS_CONFIG_DOMAIN);
    digest.update(plan.snapshot_key().as_bytes());
    Ok(directory.join(format!("{:x}", digest.finalize())))
}

fn supports_save_restore(session_id: &MicroVmSessionId) -> Result<bool> {
    let mut system = std::mem::MaybeUninit::<libc::utsname>::uninit();
    if unsafe { libc::uname(system.as_mut_ptr()) } != 0 {
        return Err(failure(MicroVmStage::Preflight, session_id));
    }
    let system = unsafe { system.assume_init() };
    let release = unsafe { CStr::from_ptr(system.release.as_ptr()) }
        .to_str()
        .map_err(|_| failure(MicroVmStage::Preflight, session_id))?;
    let major = release
        .split('.')
        .next()
        .ok_or_else(|| failure(MicroVmStage::Preflight, session_id))?
        .parse::<u32>()
        .map_err(|_| failure(MicroVmStage::Preflight, session_id))?;
    Ok(major >= MIN_SAVE_RESTORE_DARWIN_MAJOR)
}

fn snapshot_file_valid(path: &Path) -> Result<bool> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)),
    };
    Ok(snapshot_metadata_trusted(&metadata) && metadata.len() > 0)
}

fn snapshot_metadata_trusted(metadata: &std::fs::Metadata) -> bool {
    metadata.is_file()
        && metadata.uid() == unsafe { libc::geteuid() }
        && metadata.mode() & 0o777 == SNAPSHOT_FILE_MODE
        && metadata.nlink() == SNAPSHOT_FILE_LINKS
}

fn open_snapshot_file(path: &Path) -> Result<(File, std::fs::Metadata)> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))?;
    let metadata = file
        .metadata()
        .map_err(|_| refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))?;
    Ok((file, metadata))
}

fn machine_identifier_file_valid(path: &Path) -> Result<bool> {
    if !snapshot_file_valid(path)? {
        return Ok(false);
    }
    let (file, metadata) = open_snapshot_file(path)?;
    if !snapshot_metadata_trusted(&metadata)
        || metadata.len() == 0
        || metadata.len() > MACHINE_ID_MAX_BYTES
    {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    file.take(MACHINE_ID_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))?;
    if bytes.len() as u64 != metadata.len() {
        return Ok(false);
    }
    let data = NSData::with_bytes(&bytes);
    Ok(unsafe {
        VZGenericMachineIdentifier::initWithDataRepresentation(
            VZGenericMachineIdentifier::alloc(),
            &data,
        )
    }
    .is_some())
}

fn lease_session_identity(
    snapshot: &Path,
    session_id: &MicroVmSessionId,
) -> Result<SessionIdentity> {
    let lock = open_template_lock(snapshot)?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(rustix::io::Errno::WOULDBLOCK) => return Ok(SessionIdentity::Busy),
        Err(_) => return Err(failure(MicroVmStage::Boot, session_id)),
    }
    let path = snapshot.join(TEMPLATE_MACHINE_ID);
    let mut file =
        match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path) {
            Ok(file) => file,
            Err(_) => return Ok(SessionIdentity::Invalid),
        };
    let metadata = match file.metadata() {
        Ok(metadata) => metadata,
        Err(_) => return Ok(SessionIdentity::Invalid),
    };
    let current = match std::fs::symlink_metadata(&path) {
        Ok(current) => current,
        Err(_) => return Ok(SessionIdentity::Invalid),
    };
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != SNAPSHOT_FILE_MODE
        || metadata.nlink() != SNAPSHOT_FILE_LINKS
        || metadata.len() == 0
        || metadata.len() > MACHINE_ID_MAX_BYTES
        || metadata.dev() != current.dev()
        || metadata.ino() != current.ino()
    {
        return Ok(SessionIdentity::Invalid);
    }
    let mut bytes = Vec::new();
    if (&mut file).take(MACHINE_ID_MAX_BYTES + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() as u64 != metadata.len()
    {
        return Ok(SessionIdentity::Invalid);
    }
    let data = NSData::with_bytes(&bytes);
    if unsafe {
        VZGenericMachineIdentifier::initWithDataRepresentation(
            VZGenericMachineIdentifier::alloc(),
            &data,
        )
    }
    .is_none()
    {
        return Ok(SessionIdentity::Invalid);
    }
    Ok(SessionIdentity::Ready { bytes, lock })
}

fn select_session_identity(
    template: TemplateState,
    snapshot: Option<&Path>,
    session_id: &MicroVmSessionId,
) -> Result<(TemplateState, Option<Vec<u8>>, Option<File>)> {
    match (template, snapshot) {
        (state @ TemplateState::Ready { .. }, Some(snapshot)) => {
            match lease_session_identity(snapshot, session_id)? {
                SessionIdentity::Ready { bytes, lock } => Ok((state, Some(bytes), Some(lock))),
                SessionIdentity::Busy => {
                    Ok((TemplateState::Fallback(SnapshotFallbackReason::IdentityBusy), None, None))
                }
                SessionIdentity::Invalid => {
                    Ok((TemplateState::Fallback(SnapshotFallbackReason::Invalid), None, None))
                }
            }
        }
        (state, _) => Ok((state, None, None)),
    }
}

#[cfg(feature = "test-support")]
pub(crate) fn session_identity_for_test(
    snapshot: &Path,
    session_id: &MicroVmSessionId,
) -> Result<(VmStartKind, Option<Vec<u8>>, Option<File>)> {
    let (state, bytes, lock) = select_session_identity(
        TemplateState::Ready { built_now: false },
        Some(snapshot),
        session_id,
    )?;
    let kind = match state {
        TemplateState::Ready { .. } => VmStartKind::Restore,
        TemplateState::Fallback(reason) => VmStartKind::ColdBootFallback(reason),
    };
    Ok((kind, bytes, lock))
}

fn read_machine_identifier(path: &Path, session_id: &MicroVmSessionId) -> Result<Vec<u8>> {
    let (mut file, metadata) = open_snapshot_file(path)?;
    if !snapshot_metadata_trusted(&metadata)
        || metadata.len() == 0
        || metadata.len() > MACHINE_ID_MAX_BYTES
    {
        return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation));
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(MACHINE_ID_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    if bytes.len() as u64 != metadata.len() {
        return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation));
    }
    Ok(bytes)
}

#[cfg(feature = "test-support")]
fn load_machine_identifier(
    path: &Path,
    session_id: &MicroVmSessionId,
) -> Result<Retained<VZGenericMachineIdentifier>> {
    let bytes = read_machine_identifier(path, session_id)?;
    let data = NSData::with_bytes(&bytes);
    unsafe {
        VZGenericMachineIdentifier::initWithDataRepresentation(
            VZGenericMachineIdentifier::alloc(),
            &data,
        )
    }
    .ok_or_else(|| refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))
}

#[cfg(feature = "test-support")]
pub(crate) fn machine_identifier_for_test(
    path: &Path,
    session_id: &MicroVmSessionId,
) -> Result<Vec<u8>> {
    let identifier = load_machine_identifier(path, session_id)?;
    Ok(unsafe { identifier.dataRepresentation() }.to_vec())
}

fn create_machine_identifier(path: &Path, session_id: &MicroVmSessionId) -> Result<()> {
    let identifier =
        unsafe { VZGenericMachineIdentifier::init(VZGenericMachineIdentifier::alloc()) };
    let bytes = unsafe { identifier.dataRepresentation() }.to_vec();
    if bytes.is_empty() || bytes.len() as u64 > MACHINE_ID_MAX_BYTES {
        return Err(failure(MicroVmStage::Boot, session_id));
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(SNAPSHOT_FILE_MODE)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    file.write_all(&bytes).map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    file.sync_all().map_err(|_| failure(MicroVmStage::Boot, session_id))
}

fn validate_saved_state(path: &Path, session_id: &MicroVmSessionId) -> Result<bool> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)),
    };
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.nlink() != SNAPSHOT_FILE_LINKS
        || metadata.len() == 0
    {
        return Ok(false);
    }
    match std::fs::set_permissions(path, std::fs::Permissions::from_mode(SNAPSHOT_FILE_MODE)) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(failure(MicroVmStage::Boot, session_id)),
    }
    snapshot_file_valid(path)
}

fn snapshot_present(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)),
    }
}

fn template_share_valid(snapshot: &Path) -> Result<bool> {
    empty_share_valid(&snapshot.with_extension(TEMPLATE_SHARE_EXTENSION))
}

fn empty_share_valid(path: &Path) -> Result<bool> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)),
    };
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != SNAPSHOT_DIRECTORY_MODE
    {
        return Ok(false);
    }
    let mut entries = std::fs::read_dir(path)
        .map_err(|_| refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))?;
    match entries.next() {
        None => Ok(true),
        Some(Ok(_)) => Ok(false),
        Some(Err(_)) => Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)),
    }
}

fn use_template_share(
    devices: &mut [Device],
    snapshot: &Path,
    session_id: &MicroVmSessionId,
) -> Result<()> {
    if !template_share_valid(snapshot)? {
        return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation));
    }
    let mut shares = devices.iter_mut().filter_map(|device| match device {
        Device::Share { host_path, .. } => Some(host_path),
        _ => None,
    });
    let share = shares.next().ok_or_else(|| failure(MicroVmStage::Mount, session_id))?;
    if shares.next().is_some() {
        return Err(failure(MicroVmStage::Mount, session_id));
    }
    *share = snapshot.with_extension(TEMPLATE_SHARE_EXTENSION);
    Ok(())
}

fn prepare_template_storage(
    plan: &DevicePlan,
    root: &Path,
    snapshot: &Path,
) -> Result<(TempDir, File)> {
    let pending = tempfile::Builder::new()
        .prefix("template-")
        .permissions(std::fs::Permissions::from_mode(SNAPSHOT_DIRECTORY_MODE))
        .tempdir_in(root)
        .map_err(|_| failure(MicroVmStage::Boot, plan.session_id()))?;
    std::fs::DirBuilder::new()
        .mode(SNAPSHOT_DIRECTORY_MODE)
        .create(pending.path().join(TEMPLATE_SHARE))
        .map_err(|_| failure(MicroVmStage::Boot, plan.session_id()))?;
    let share = snapshot.with_extension(TEMPLATE_SHARE_EXTENSION);
    match std::fs::DirBuilder::new().mode(SNAPSHOT_DIRECTORY_MODE).create(&share) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(failure(MicroVmStage::Boot, plan.session_id())),
    }
    if !template_share_valid(snapshot)? {
        return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation));
    }
    create_machine_identifier(&pending.path().join(TEMPLATE_MACHINE_ID), plan.session_id())?;
    let scratch = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(SNAPSHOT_FILE_MODE)
        .open(pending.path().join(TEMPLATE_SCRATCH))
        .map_err(|_| failure(MicroVmStage::Boot, plan.session_id()))?;
    scratch
        .set_len(plan.scratch_bytes())
        .map_err(|_| failure(MicroVmStage::Boot, plan.session_id()))?;
    copy_sparse(plan.scratch_source(), &scratch, plan.session_id())?;
    Ok((pending, scratch))
}

fn publish_template(
    pending: &Path,
    snapshot: &Path,
    session_id: &MicroVmSessionId,
) -> Result<TemplateState> {
    let root = snapshot.parent().ok_or_else(|| failure(MicroVmStage::Boot, session_id))?;
    let pending_name =
        pending.file_name().ok_or_else(|| failure(MicroVmStage::Boot, session_id))?;
    let cache_name = snapshot.file_name().ok_or_else(|| failure(MicroVmStage::Boot, session_id))?;
    let root_file = File::open(root).map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    match renameat_with(&root_file, pending_name, &root_file, cache_name, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(TemplateState::Ready { built_now: true }),
        Err(_) if template_valid(snapshot)? => Ok(TemplateState::Ready { built_now: false }),
        Err(_) => Ok(TemplateState::Fallback(SnapshotFallbackReason::CaptureFailed)),
    }
}

#[cfg(feature = "test-support")]
pub fn prepare_template_storage_for_test(
    plan: &DevicePlan,
    root: &Path,
    snapshot: &Path,
) -> Result<(TempDir, File)> {
    prepare_template_storage(plan, root, snapshot)
}

#[cfg(feature = "test-support")]
pub fn stage_template_artifacts_for_test(
    plan: &DevicePlan,
    pending: &Path,
    snapshot: &Path,
    scratch: &File,
) -> Result<(Arc<TempDir>, StagedScratch, Vec<Device>)> {
    let (artifacts, staged_scratch, mut devices) =
        stage_artifacts_with_scratch(plan, &pending.join(TEMPLATE_SCRATCH), scratch)?;
    use_template_share(&mut devices, snapshot, plan.session_id())?;
    Ok((artifacts, staged_scratch, devices))
}

#[cfg(feature = "test-support")]
pub(crate) fn template_restore_devices_for_test(
    mut devices: Vec<Device>,
    snapshot: &Path,
    session_id: &MicroVmSessionId,
) -> Result<Vec<Device>> {
    use_template_share(&mut devices, snapshot, session_id)?;
    Ok(devices)
}

#[cfg(feature = "test-support")]
pub fn publish_template_for_test(
    pending: &Path,
    snapshot: &Path,
    session_id: &MicroVmSessionId,
) -> Result<VmStartKind> {
    Ok(match publish_template(pending, snapshot, session_id)? {
        TemplateState::Ready { built_now: true } => VmStartKind::ColdBoot,
        TemplateState::Ready { built_now: false } => VmStartKind::Restore,
        TemplateState::Fallback(reason) => VmStartKind::ColdBootFallback(reason),
    })
}

fn template_valid(snapshot: &Path) -> Result<bool> {
    Ok(template_capture_issue(snapshot)?.is_none() && template_share_valid(snapshot)?)
}

fn template_capture_issue(snapshot: &Path) -> Result<Option<TemplateCaptureIssue>> {
    let metadata = match std::fs::symlink_metadata(snapshot) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Some(TemplateCaptureIssue::Directory));
        }
        Err(_) => return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)),
    };
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != SNAPSHOT_DIRECTORY_MODE
    {
        return Ok(Some(TemplateCaptureIssue::Directory));
    }
    if !snapshot_file_valid(&snapshot.join(TEMPLATE_STATE))? {
        return Ok(Some(TemplateCaptureIssue::State));
    }
    if !machine_identifier_file_valid(&snapshot.join(TEMPLATE_MACHINE_ID))? {
        return Ok(Some(TemplateCaptureIssue::State));
    }
    if !snapshot_file_valid(&snapshot.join(TEMPLATE_SCRATCH))? {
        return Ok(Some(TemplateCaptureIssue::Scratch));
    }
    if !empty_share_valid(&snapshot.join(TEMPLATE_SHARE))? {
        return Ok(Some(TemplateCaptureIssue::Directory));
    }
    Ok(None)
}

fn finalize_template_capture(
    scratch: &mut Option<StagedScratch>,
    pending: &Path,
    session_id: &MicroVmSessionId,
) -> Result<Option<TemplateCaptureIssue>> {
    let staged = scratch.as_ref().ok_or_else(|| failure(MicroVmStage::Mount, session_id))?;
    staged.release()?;
    *scratch = None;
    template_capture_issue(pending)
}

#[cfg(feature = "test-support")]
pub fn finalize_template_capture_for_test(
    scratch: StagedScratch,
    pending: &Path,
    session_id: &MicroVmSessionId,
) -> Result<Option<TemplateCaptureIssue>> {
    let mut scratch = Some(scratch);
    finalize_template_capture(&mut scratch, pending, session_id)
}

#[cfg(feature = "test-support")]
pub fn template_capture_issue_for_test(snapshot: &Path) -> Result<Option<TemplateCaptureIssue>> {
    template_capture_issue(snapshot)
}

fn template_setup_matches(plan: &DevicePlan, snapshot: &Path) -> Result<bool> {
    let image = File::open(snapshot.join(TEMPLATE_SCRATCH))
        .map_err(|_| failure(MicroVmStage::Boot, plan.session_id()))?;
    Ok(disk_digest(&image, plan.session_id())? == plan.scratch_digest())
}

fn checked_template_setup(
    plan: &DevicePlan,
    snapshot: &Path,
    template: TemplateState,
) -> Result<TemplateState> {
    match template {
        TemplateState::Ready { .. } if !template_setup_matches(plan, snapshot)? => {
            Ok(TemplateState::Fallback(plan.scratch_mismatch_reason()))
        }
        state => Ok(state),
    }
}

fn copy_template_scratch(plan: &DevicePlan, snapshot: &Path) -> Result<bool> {
    let path = snapshot.join(TEMPLATE_SCRATCH);
    if !snapshot_file_valid(&path)? {
        return Ok(false);
    }
    let source = match File::open(path) {
        Ok(source) => source,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(failure(MicroVmStage::Boot, plan.session_id())),
    };
    let (_, _, scratch) = plan.artifact_files();
    let expected =
        scratch.metadata().map_err(|_| failure(MicroVmStage::Boot, plan.session_id()))?.len();
    if source.metadata().map_err(|_| failure(MicroVmStage::Boot, plan.session_id()))?.len()
        != expected
    {
        return Ok(false);
    }
    if disk_digest(&source, plan.session_id())? != plan.scratch_digest() {
        return Ok(false);
    }
    if let Err(error) = copy_sparse_preallocated(&source, scratch, plan.session_id()) {
        if disk_digest(&source, plan.session_id())? == plan.scratch_digest() {
            return Err(error);
        }
        restore_scratch_source(plan)?;
        return Ok(false);
    }
    if disk_digest(scratch, plan.session_id())? != plan.scratch_digest() {
        restore_scratch_source(plan)?;
        return Ok(false);
    }
    Ok(true)
}

fn prepare_session_artifacts(
    plan: &DevicePlan,
    snapshot: Option<&Path>,
    template: TemplateState,
    boot_trace: &BootTrace,
) -> Result<(TemplateState, Arc<TempDir>, StagedScratch, Vec<Device>)> {
    let template = match (template, snapshot) {
        (state @ TemplateState::Ready { .. }, Some(snapshot)) => {
            prepare_launch_scratch(plan, snapshot, state)?
        }
        (state, _) => state,
    };
    match &template {
        TemplateState::Ready { built_now } => {
            boot_trace.record(BootTraceKind::TemplateReady { built_now: *built_now })?
        }
        TemplateState::Fallback(reason) => {
            boot_trace.record(BootTraceKind::TemplateFallback { reason: reason.clone() })?
        }
    }
    boot_trace.record(BootTraceKind::SessionArtifactsStarted)?;
    let (artifacts, scratch, mut devices) = stage_artifacts(plan)?;
    if let (TemplateState::Ready { .. }, Some(snapshot)) = (&template, snapshot) {
        use_template_share(&mut devices, snapshot, plan.session_id())?;
    }
    boot_trace.record(BootTraceKind::SessionArtifactsStaged)?;
    Ok((template, artifacts, scratch, devices))
}

#[cfg(feature = "test-support")]
pub(crate) fn prepare_session_artifacts_for_test(
    plan: &DevicePlan,
    snapshot: &Path,
) -> Result<(VmStartKind, Vec<Device>)> {
    let trace = BootTrace::new(Instant::now(), plan.session_id().clone());
    let (template, _artifacts, scratch, devices) = prepare_session_artifacts(
        plan,
        Some(snapshot),
        TemplateState::Ready { built_now: false },
        &trace,
    )?;
    scratch.release()?;
    let kind = match template {
        TemplateState::Ready { .. } => VmStartKind::Restore,
        TemplateState::Fallback(reason) => VmStartKind::ColdBootFallback(reason),
    };
    Ok((kind, devices))
}

fn prepare_launch_scratch(
    plan: &DevicePlan,
    snapshot: &Path,
    template: TemplateState,
) -> Result<TemplateState> {
    match template {
        TemplateState::Ready { .. } if !copy_template_scratch(plan, snapshot)? => {
            Ok(TemplateState::Fallback(plan.scratch_mismatch_reason()))
        }
        state => Ok(state),
    }
}

#[cfg(feature = "test-support")]
pub(crate) fn prepare_launch_scratch_for_test(
    plan: &DevicePlan,
    snapshot: &Path,
) -> Result<VmStartKind> {
    Ok(match prepare_launch_scratch(plan, snapshot, TemplateState::Ready { built_now: false })? {
        TemplateState::Ready { .. } => VmStartKind::Restore,
        TemplateState::Fallback(reason) => VmStartKind::ColdBootFallback(reason),
    })
}

#[cfg(feature = "test-support")]
pub(crate) fn template_setup_kind_for_test(
    plan: &DevicePlan,
    snapshot: &Path,
) -> Result<VmStartKind> {
    Ok(match checked_template_setup(plan, snapshot, TemplateState::Ready { built_now: false })? {
        TemplateState::Ready { .. } => VmStartKind::Restore,
        TemplateState::Fallback(reason) => VmStartKind::ColdBootFallback(reason),
    })
}

impl BackendDriver for VzActor {
    fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        self.console_tail.snapshot().map(Some)
    }
    fn boot_trace(&self) -> Result<Option<BootTraceSnapshot>> {
        self.boot_trace.snapshot().map(Some)
    }
    fn record_boot_event(&self, kind: BootTraceKind) -> Result<()> {
        self.boot_trace.record(kind)
    }
    fn share_binding(&self) -> ShareBinding {
        ShareBinding::GuestAttestation
    }

    fn in_process_vm_active(&self) -> Result<bool> {
        if self.machine == 0 {
            return Ok(false);
        }
        Ok(!vm_terminal(self.state()?))
    }

    fn stop(&self, grace: Duration) -> Result<GuestExit> {
        if self.machine == 0 {
            return Ok(GuestExit::Lost);
        }
        stop_virtual_machine(
            &self.session_id,
            grace,
            VM_STOP_EXIT_TIMEOUT,
            || self.state(),
            || {
                let (request_tx, request_rx) = mpsc::sync_channel(1);
                let pointer = self.machine;
                self.queue.exec_sync(move || {
                    let vm = unsafe { &*(pointer as *const Machine) };
                    let result = unsafe { vm.vm.requestStopWithError() }.is_ok();
                    let _ = request_tx.send(result);
                });
                request_rx.recv().map_err(|_| failure(MicroVmStage::Stop, &self.session_id))
            },
            |deadline| {
                let (tx, rx) = mpsc::sync_channel(1);
                let pointer = self.machine;
                self.queue.exec_async(move || {
                    let vm = unsafe { &*(pointer as *const Machine) };
                    let signal = Arc::clone(&vm.signal);
                    let block = RcBlock::new(move |error: *mut NSError| {
                        if error.is_null() {
                            signal.signal(false);
                        }
                        let _ = tx.send(error.is_null());
                    });
                    unsafe { vm.vm.stopWithCompletionHandler(&block) };
                });
                match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(true) => Ok(()),
                    Ok(false) | Err(_) => Err(failure(MicroVmStage::Stop, &self.session_id)),
                }
            },
            |deadline| {
                let events = self
                    .terminal_events
                    .lock()
                    .map_err(|_| failure(MicroVmStage::Stop, &self.session_id))?;
                super::backend::wait_until(
                    &events,
                    deadline,
                    VM_STOP_EXIT_TIMEOUT,
                    || {
                        if self.terminal.borrow().is_some() {
                            Ok(Some(true))
                        } else {
                            Ok((Instant::now() >= deadline).then_some(false))
                        }
                    },
                    || failure(MicroVmStage::Stop, &self.session_id),
                )
            },
        )
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async move {
            let mut terminal = self.terminal.clone();
            loop {
                if let Some(error) = *terminal.borrow_and_update() {
                    return if error {
                        Err(failure(MicroVmStage::Boot, &self.session_id))
                    } else {
                        Ok(GuestExit::Lost)
                    };
                }
                terminal
                    .changed()
                    .await
                    .map_err(|_| failure(MicroVmStage::Boot, &self.session_id))?;
            }
        })
    }

    fn probe_liveness(&self) -> Result<bool> {
        Ok(matches!(self.state()?, VZVirtualMachineState::Running | VZVirtualMachineState::Paused))
    }

    fn connect_vsock(&self, port: u32) -> Result<Box<dyn VmStream>> {
        let traced = if port == RELAY_PORT { self.boot_trace.begin_connect()? } else { false };
        let result = (|| -> Result<Box<dyn VmStream>> {
            if port != RELAY_PORT && port != EGRESS_PORT && port != super::backend::PREVIEW_PORT {
                return Err(refusal(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
            }
            let (tx, rx) = mpsc::sync_channel(1);
            let pointer = self.machine;
            let session_id = self.session_id.clone();
            self.queue.exec_sync(move || {
                let vm = unsafe { &*(pointer as *const Machine) };
                let sockets = unsafe { vm.vm.socketDevices() };
                let socket = sockets
                    .firstObject()
                    .and_then(|value| value.downcast::<VZVirtioSocketDevice>().ok());
                match socket {
                    Some(socket) => {
                        let callback_tx = tx.clone();
                        let callback_id = session_id.clone();
                        let block = RcBlock::new(
                        move |connection: *mut objc2_virtualization::VZVirtioSocketConnection,
                              error: *mut NSError| {
                            let result = if !error.is_null() {
                                let error = unsafe { &*error };
                                Err(stream_failure(
                                    &callback_id,
                                    MicroVmFailureCause::VzError {
                                        operation: VzOperation::Connect,
                                        domain: vz_error_domain(&error.domain().to_string()),
                                        code: error.code() as i64,
                                        detail: None,
                                        console_tail: Vec::new(),
                                    },
                                ))
                            } else if connection.is_null() {
                                Err(stream_failure(
                                    &callback_id,
                                    MicroVmFailureCause::VzCallbackDisconnected {
                                        operation: VzOperation::Connect,
                                        console_tail: Vec::new(),
                                    },
                                ))
                            } else {
                                let fd = unsafe { (&*connection).fileDescriptor() };
                                if fd < 0 {
                                    Err(stream_failure(
                                        &callback_id,
                                        MicroVmFailureCause::HostSocket,
                                    ))
                                } else {
                                    let borrowed =
                                        unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
                                    rustix::io::dup(borrowed).map(File::from).map_err(|_| {
                                        stream_failure(
                                            &callback_id,
                                            MicroVmFailureCause::HostSocket,
                                        )
                                    })
                                }
                            };
                            let _ = callback_tx.send(result);
                        },
                    );
                        unsafe { socket.connectToPort_completionHandler(port, &block) };
                    }
                    None => {
                        let _ = tx.send(Err(stream_failure(
                            &session_id,
                            MicroVmFailureCause::HostSocket,
                        )));
                    }
                }
            });
            let file = match rx.recv_timeout(VSOCK_CONNECT_TIMEOUT) {
                Ok(result) => result?,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let console_tail = self.console_events().map_err(|_| {
                        stream_failure(&self.session_id, MicroVmFailureCause::HostSocket)
                    })?;
                    return Err(stream_failure(
                        &self.session_id,
                        MicroVmFailureCause::VzCallbackTimeout {
                            operation: VzOperation::Connect,
                            console_tail,
                        },
                    ));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let console_tail = self.console_events().map_err(|_| {
                        stream_failure(&self.session_id, MicroVmFailureCause::HostSocket)
                    })?;
                    return Err(stream_failure(
                        &self.session_id,
                        MicroVmFailureCause::VzCallbackDisconnected {
                            operation: VzOperation::Connect,
                            console_tail,
                        },
                    ));
                }
            };
            let timeout =
                libc::timeval { tv_sec: VSOCK_READ_TIMEOUT.as_secs() as libc::time_t, tv_usec: 0 };
            let configured = unsafe {
                libc::setsockopt(
                    file.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_RCVTIMEO,
                    (&timeout as *const libc::timeval).cast(),
                    std::mem::size_of::<libc::timeval>() as libc::socklen_t,
                )
            };
            if configured != 0 {
                return Err(stream_failure(&self.session_id, MicroVmFailureCause::HostSocket));
            }
            Ok(Box::new(file))
        })();
        if traced {
            self.boot_trace.end_connect(result.is_err())?;
        }
        result
    }
}

impl Drop for VzActor {
    fn drop(&mut self) {
        if self.machine == 0 {
            let _ = self.console_output.shutdown(std::net::Shutdown::Both);
            return;
        }
        if !self.state().is_ok_and(vm_terminal) {
            let _ = self.stop(Duration::ZERO);
        }
        let pointer = self.machine;
        let _ = self.console_output.shutdown(std::net::Shutdown::Both);
        if !self.state().is_ok_and(vm_terminal) {
            std::mem::forget(self.queue.clone());
            if let Some(artifacts) = self.staged_artifacts.take() {
                std::mem::forget(artifacts);
            }
            if let Some(scratch) = self.staged_scratch.take() {
                std::mem::forget(scratch);
            }
            if let Some(storage) = self.template_storage.take() {
                std::mem::forget(storage);
            }
            if let Some(lock) = self.identity_lock.take() {
                std::mem::forget(lock);
            }
            return;
        }
        self.queue.exec_sync(move || {
            drop(unsafe { Box::from_raw(pointer as *mut Machine) });
        });
    }
}

pub(crate) fn stage_artifacts(
    plan: &DevicePlan,
) -> Result<(Arc<TempDir>, StagedScratch, Vec<Device>)> {
    let (_, _, scratch) = plan.artifact_files();
    let source_path = plan
        .devices()
        .iter()
        .find_map(|device| match device {
            Device::ScratchDisk { path, .. } => Some(path.as_path()),
            _ => None,
        })
        .ok_or_else(|| failure(MicroVmStage::Mount, plan.session_id()))?;
    stage_artifacts_with_scratch(plan, source_path, scratch)
}

fn stage_artifacts_with_scratch(
    plan: &DevicePlan,
    scratch_path: &Path,
    scratch: &File,
) -> Result<(Arc<TempDir>, StagedScratch, Vec<Device>)> {
    let stage = MicroVmStage::Artifact;
    let session_id = plan.session_id();
    let (kernel, base, _) = plan.artifact_files();
    let (kernel_digest, base_digest) = plan.artifact_digests();
    let (kernel_bytes, base_bytes) = plan.artifact_sizes();
    let mut files = vec![(kernel, kernel_digest, kernel_bytes), (base, base_digest, base_bytes)];
    for (index, file) in plan.layer_files().iter().enumerate() {
        let digest = *plan.layer_digests().get(index).ok_or_else(|| failure(stage, session_id))?;
        let bytes = *plan.layer_sizes().get(index).ok_or_else(|| failure(stage, session_id))?;
        files.push((file, digest, bytes));
    }
    let key = files
        .iter()
        .map(|(file, digest, bytes)| ArtifactIdentity::new(file, *digest, *bytes))
        .collect::<Result<Vec<_>>>()?;
    let cache = STAGED_ARTIFACTS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut stages = cache.lock().map_err(|_| failure(stage, session_id))?;
    let directory = if let Some((directory, staged)) = stages.get(&key) {
        if staged_artifact_identities(directory, &files)? != *staged {
            return Err(refusal(stage, MicroVmRefusal::InvalidGuestDigest));
        }
        Arc::clone(directory)
    } else {
        let directory = Arc::new(tempfile::tempdir().map_err(|_| failure(stage, session_id))?);
        for (index, (file, digest, bytes)) in files.iter().enumerate() {
            let name = staged_artifact_name(index);
            stage_file(file, &directory.path().join(name), *digest, *bytes, session_id)?;
        }
        let after = files
            .iter()
            .map(|(file, digest, bytes)| ArtifactIdentity::new(file, *digest, *bytes))
            .collect::<Result<Vec<_>>>()?;
        if after != key {
            return Err(refusal(stage, MicroVmRefusal::InvalidGuestDigest));
        }
        if stages.len() >= STAGED_ARTIFACT_CACHE_LIMIT {
            stages.clear();
        }
        let staged = staged_artifact_identities(&directory, &files)?;
        stages.insert(key, (Arc::clone(&directory), staged));
        directory
    };
    let kernel_path = directory.path().join(KERNEL_NAME);
    let base_path = directory.path().join(BASE_DISK_NAME);
    let scratch_directory = StagedScratch::create(scratch_path, scratch)?;
    let scratch_path = scratch_directory.path().join(STAGED_SCRATCH_FILE_NAME);
    let mut devices = plan.devices().to_vec();
    for device in &mut devices {
        match device {
            Device::Kernel { path } => *path = kernel_path.clone(),
            Device::BaseDisk { path, .. } => *path = base_path.clone(),
            Device::ScratchDisk { path, .. } => *path = scratch_path.clone(),
            _ => {}
        }
    }
    for (index, _) in plan.layer_files().iter().enumerate() {
        let target = directory.path().join(staged_artifact_name(index + 2));
        let layer = devices
            .iter_mut()
            .filter_map(|device| match device {
                Device::LayerDisk { path, .. } => Some(path),
                _ => None,
            })
            .nth(index)
            .ok_or_else(|| failure(MicroVmStage::Artifact, session_id))?;
        *layer = target;
    }
    Ok((directory, scratch_directory, devices))
}

type StagedArtifactCache = HashMap<Vec<ArtifactIdentity>, (Arc<TempDir>, Vec<ArtifactIdentity>)>;

static STAGED_ARTIFACTS: OnceLock<Mutex<StagedArtifactCache>> = OnceLock::new();

fn staged_artifact_identities(
    directory: &TempDir,
    files: &[(&File, [u8; SHA256_BYTES], u64)],
) -> Result<Vec<ArtifactIdentity>> {
    files
        .iter()
        .enumerate()
        .map(|(index, (_, digest, bytes))| {
            let path = directory.path().join(staged_artifact_name(index));
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(path)
                .map_err(|_| refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
            ArtifactIdentity::new(&file, *digest, *bytes)
        })
        .collect()
}

fn staged_artifact_name(index: usize) -> String {
    match index {
        0 => KERNEL_NAME.to_owned(),
        1 => BASE_DISK_NAME.to_owned(),
        layer => format!("layer-{}.squashfs", layer - 2),
    }
}

fn stage_file(
    original: &File,
    target: &Path,
    digest: [u8; SHA256_BYTES],
    bytes: u64,
    session_id: &MicroVmSessionId,
) -> Result<()> {
    let stage = MicroVmStage::Artifact;
    let mut source = original.try_clone().map_err(|_| failure(stage, session_id))?;
    source.seek(SeekFrom::Start(0)).map_err(|_| failure(stage, session_id))?;
    let mut output = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|_| failure(stage, session_id))?;
    let bound =
        bytes.checked_add(1).ok_or_else(|| refusal(stage, MicroVmRefusal::InvalidGuestDigest))?;
    let copied = std::io::copy(&mut source.take(bound), &mut output)
        .map_err(|_| failure(stage, session_id))?;
    if copied != bytes {
        return Err(refusal(stage, MicroVmRefusal::InvalidGuestDigest));
    }
    output.seek(SeekFrom::Start(0)).map_err(|_| failure(stage, session_id))?;
    verify_digest(&mut output, digest, bytes)?;
    output.flush().map_err(|_| failure(stage, session_id))?;
    std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o400))
        .map_err(|_| failure(stage, session_id))?;
    Ok(())
}

fn configure(
    devices: &[Device],
    vcpus: u8,
    memory_bytes: u64,
    machine_identifier: Option<&[u8]>,
    session_id: &MicroVmSessionId,
) -> Result<(Retained<VZVirtualMachineConfiguration>, UnixStream, UnixStream)> {
    let config = unsafe { VZVirtualMachineConfiguration::new() };
    let platform = configure_platform(machine_identifier)?;
    unsafe {
        config.setPlatform(&platform);
        config.setCPUCount(vcpus.into());
        config.setMemorySize(memory_bytes);
    }
    let mut blocks = Vec::new();
    let mut shares = Vec::new();
    let mut sockets = Vec::new();
    let mut serial = Vec::new();
    let mut console_pipe = None;
    for device in devices {
        match device {
            Device::Kernel { path } => {
                let url = file_url(path, session_id)?;
                let boot = unsafe {
                    VZLinuxBootLoader::initWithKernelURL(VZLinuxBootLoader::alloc(), &url)
                };
                unsafe {
                    boot.setCommandLine(&NSString::from_str(KERNEL_COMMAND_LINE));
                    config.setBootLoader(Some(&boot));
                }
            }
            Device::BaseDisk { path, read_only }
            | Device::ScratchDisk { path, read_only }
            | Device::LayerDisk { path, read_only } => {
                let url = file_url(path, session_id)?;
                let attachment = unsafe {
                    VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
                        VZDiskImageStorageDeviceAttachment::alloc(),
                        &url,
                        *read_only,
                    )
                }
                .map_err(|_| failure(MicroVmStage::Mount, session_id))?;
                let block = unsafe {
                    VZVirtioBlockDeviceConfiguration::initWithAttachment(
                        VZVirtioBlockDeviceConfiguration::alloc(),
                        &attachment,
                    )
                };
                blocks.push(block);
            }
            Device::Share { host_path, guest_tag, read_only } => {
                let url = file_url(host_path, session_id)?;
                let directory = unsafe {
                    VZSharedDirectory::initWithURL_readOnly(
                        VZSharedDirectory::alloc(),
                        &url,
                        *read_only,
                    )
                };
                let share = unsafe {
                    VZSingleDirectoryShare::initWithDirectory(
                        VZSingleDirectoryShare::alloc(),
                        &directory,
                    )
                };
                let fs = unsafe {
                    VZVirtioFileSystemDeviceConfiguration::initWithTag(
                        VZVirtioFileSystemDeviceConfiguration::alloc(),
                        &NSString::from_str(guest_tag),
                    )
                };
                unsafe {
                    fs.setShare(Some(&share));
                }
                shares.push(fs);
            }
            Device::Vsock { .. } => {
                sockets.push(unsafe { VZVirtioSocketDeviceConfiguration::new() })
            }
            Device::Console => {
                let (guest_input, guest_output) =
                    UnixStream::pair().map_err(|_| failure(MicroVmStage::Mount, session_id))?;
                let output_handle = NSFileHandle::initWithFileDescriptor_closeOnDealloc(
                    NSFileHandle::alloc(),
                    guest_output.as_raw_fd(),
                    false,
                );
                let attachment = unsafe {
                    VZFileHandleSerialPortAttachment::initWithFileHandleForReading_fileHandleForWriting(
                    VZFileHandleSerialPortAttachment::alloc(), None, Some(&output_handle),
                )
                };
                let port = unsafe { VZVirtioConsoleDeviceSerialPortConfiguration::new() };
                unsafe {
                    port.setAttachment(Some(&attachment));
                }
                serial.push(port);
                console_pipe = Some((guest_input, guest_output));
            }
        }
    }
    if !(2..=5).contains(&blocks.len())
        || shares.len() != 1
        || sockets.len() != 1
        || serial.len() != 1
    {
        return Err(failure(MicroVmStage::Mount, session_id));
    }
    unsafe {
        let block_refs: Vec<&VZStorageDeviceConfiguration> =
            blocks.iter().map(|block| block.as_super()).collect();
        config.setStorageDevices(&NSArray::<VZStorageDeviceConfiguration>::from_slice(&block_refs));
        config.setDirectorySharingDevices(
            &NSArray::<VZDirectorySharingDeviceConfiguration>::from_slice(&[&shares[0]]),
        );
        config
            .setSocketDevices(&NSArray::<VZSocketDeviceConfiguration>::from_slice(&[&sockets[0]]));
        config.setSerialPorts(&NSArray::<VZSerialPortConfiguration>::from_slice(&[&serial[0]]));
        let entropy = VZVirtioEntropyDeviceConfiguration::new();
        config.setEntropyDevices(&NSArray::<VZEntropyDeviceConfiguration>::from_slice(&[&entropy]));
        config.setNetworkDevices(&NSArray::<VZNetworkDeviceConfiguration>::from_slice(&[]));
    }
    unsafe { config.validateWithError() }.map_err(|error| Error::MicroVmFailed {
        stage: MicroVmStage::Boot,
        session_id: session_id.clone(),
        cause: Some(MicroVmFailureCause::VzError {
            operation: VzOperation::Configure,
            domain: vz_error_domain(&error.domain().to_string()),
            code: error.code() as i64,
            detail: vz_error_detail(&error),
            console_tail: Vec::new(),
        }),
    })?;
    let (console_input, console_output) =
        console_pipe.ok_or_else(|| failure(MicroVmStage::Mount, session_id))?;
    Ok((config, console_input, console_output))
}

fn configure_platform(
    machine_identifier: Option<&[u8]>,
) -> Result<Retained<VZGenericPlatformConfiguration>> {
    let platform =
        unsafe { VZGenericPlatformConfiguration::init(VZGenericPlatformConfiguration::alloc()) };
    if let Some(bytes) = machine_identifier {
        let data = NSData::with_bytes(bytes);
        let identifier = unsafe {
            VZGenericMachineIdentifier::initWithDataRepresentation(
                VZGenericMachineIdentifier::alloc(),
                &data,
            )
        }
        .ok_or_else(|| refusal(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))?;
        unsafe { platform.setMachineIdentifier(&identifier) };
    }
    Ok(platform)
}

#[cfg(feature = "test-support")]
pub(crate) fn configured_machine_identifier_for_test(
    plan: &DevicePlan,
    path: &Path,
) -> Result<Vec<u8>> {
    let bytes = read_machine_identifier(path, plan.session_id())?;
    configured_pinned_machine_identifier_for_test(plan, &bytes)
}

#[cfg(feature = "test-support")]
pub(crate) fn configured_pinned_machine_identifier_for_test(
    plan: &DevicePlan,
    bytes: &[u8],
) -> Result<Vec<u8>> {
    let (config, _, _) = configure(
        plan.devices(),
        plan.vcpus(),
        plan.memory_bytes(),
        Some(bytes),
        plan.session_id(),
    )?;
    configured_identifier(&config, plan.session_id())
}

#[cfg(feature = "test-support")]
fn configured_identifier(
    config: &VZVirtualMachineConfiguration,
    session_id: &MicroVmSessionId,
) -> Result<Vec<u8>> {
    let platform = unsafe { config.platform() }
        .downcast::<VZGenericPlatformConfiguration>()
        .map_err(|_| failure(MicroVmStage::Boot, session_id))?;
    Ok(unsafe { platform.machineIdentifier().dataRepresentation() }.to_vec())
}

#[cfg(feature = "test-support")]
pub(crate) fn cached_template_start_for_test(
    plan: &DevicePlan,
    snapshot: &Path,
) -> Result<VmStartKind> {
    let trace = Arc::new(BootTrace::new(Instant::now(), plan.session_id().clone()));
    let state = VzActor::ensure_template_capture(plan, snapshot, trace)?;
    Ok(match state {
        TemplateState::Ready { built_now: true } => VmStartKind::ColdBoot,
        TemplateState::Ready { built_now: false } => VmStartKind::Restore,
        TemplateState::Fallback(reason) => VmStartKind::ColdBootFallback(reason),
    })
}

fn file_url(path: &Path, session_id: &MicroVmSessionId) -> Result<Retained<NSURL>> {
    let value = path.to_str().ok_or_else(|| failure(MicroVmStage::Mount, session_id))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(value)))
}

fn failure(stage: MicroVmStage, session_id: &MicroVmSessionId) -> Error {
    Error::MicroVmFailed { stage, session_id: session_id.clone(), cause: None }
}

fn stream_failure(session_id: &MicroVmSessionId, cause: MicroVmFailureCause) -> Error {
    Error::MicroVmFailed {
        stage: MicroVmStage::Stream,
        session_id: session_id.clone(),
        cause: Some(cause),
    }
}

fn refusal(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}
