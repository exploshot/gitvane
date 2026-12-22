use std::{
    io::{Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

#[cfg(target_os = "macos")]
use agents::microvm::backend::VmStartKind;
use agents::microvm::backend::{
    BackendDriver, BackendHandle, BackendSpec, Device, DevicePlan, GuestArtifacts, GuestExitFuture,
    GuestLayerDisk, GuestResources, MAX_MEMORY_BYTES, MAX_SCRATCH_BYTES, MAX_VCPUS,
    MIN_MEMORY_BYTES, MIN_VCPUS, PREVIEW_PORT, VmStream,
};
use agents::microvm::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use agents::microvm::preview::{
    PreviewForwarder, PreviewVmOwnership, preview_resources, recover_preview_vm,
};
use agents::microvm::task_protocol::MAX_PROCESS_CAP;
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};
#[cfg(target_os = "macos")]
use shared_errors::{GuestBootEvent, GuestBootStage};
use shared_types::microvm::{GuestArchitecture, GuestExit};
use shared_types::preview::{GuestLiveness, PreviewGuestLimits};
use std::fs;
#[cfg(target_os = "macos")]
use std::os::unix::fs::FileExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use tempfile::TempDir;

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const KERNEL_BYTES: &[u8] = b"kernel image";
const BASE_BYTES: &[u8] = b"base";
const LAYER_BYTES: &[u8] = b"cached layer";
const SCRATCH_BYTES: &[u8] = b"scratch";
const CHANGED_SCRATCH_BYTES: &[u8] = b"scratcx";
const CHANGED_LAYER_BYTES: &[u8] = b"changed cached layer";
#[cfg(target_os = "macos")]
const PREALLOCATED_SCRATCH_BYTES: u64 = 4 * 1024 * 1024;
#[cfg(target_os = "macos")]
const STAT_BLOCK_BYTES: u64 = 512;

#[cfg(target_os = "macos")]
fn assert_template_scratch_launch_preallocates(root: &std::path::Path) {
    use agents::microvm::backend::prepare_macos_session_artifacts_for_test;

    let startup = include_str!("../../src/microvm/macos.rs");
    assert_eq!(
        startup
            .matches("prepare_session_artifacts(plan, snapshot.as_deref(), template, &boot_trace)?")
            .count(),
        1
    );
    assert_eq!(startup.matches("prepare_launch_scratch(plan, snapshot, state)?").count(), 1);

    let root = tempfile::tempdir_in(root).expect("scratch root");
    fs::write(root.path().join("kernel"), KERNEL_BYTES).expect("kernel");
    fs::write(root.path().join("base"), BASE_BYTES).expect("base");
    fs::create_dir(root.path().join("share")).expect("share");
    let scratch = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(root.path().join("scratch"))
        .expect("session scratch");
    scratch.set_len(PREALLOCATED_SCRATCH_BYTES).expect("scratch length");
    scratch.write_at(b"t", PREALLOCATED_SCRATCH_BYTES - 1).expect("scratch data");
    let spec = fixture_spec(&root, PREALLOCATED_SCRATCH_BYTES);
    let plan = DevicePlan::from_spec(&spec).expect("plan");
    let template = root.path().join("template");
    fs::create_dir(&template).expect("template directory");
    let template_share = template.with_extension("share");
    fs::create_dir(&template_share).expect("template share");
    fs::set_permissions(&template_share, fs::Permissions::from_mode(0o700))
        .expect("template share mode");
    let source = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(template.join("scratch.raw"))
        .expect("template scratch");
    source.set_len(PREALLOCATED_SCRATCH_BYTES).expect("template length");
    source.write_at(b"t", PREALLOCATED_SCRATCH_BYTES - 1).expect("template data");
    fs::set_permissions(template.join("scratch.raw"), fs::Permissions::from_mode(0o600))
        .expect("template mode");
    assert_eq!(
        prepare_macos_session_artifacts_for_test(&plan, &template)
            .expect("production restore setup")
            .0,
        VmStartKind::Restore
    );
    let before = scratch.metadata().expect("bounded allocation");
    assert_eq!(before.len(), PREALLOCATED_SCRATCH_BYTES);
    assert_eq!(before.blocks() * STAT_BLOCK_BYTES, PREALLOCATED_SCRATCH_BYTES);
    let interior = PREALLOCATED_SCRATCH_BYTES / 2;
    let mut byte = [0_u8];
    scratch.read_at(&mut byte, PREALLOCATED_SCRATCH_BYTES - 1).expect("copied end extent");
    assert_eq!(byte, *b"t");
    scratch.read_at(&mut byte, interior).expect("interior before guest write");
    assert_eq!(byte, [0]);
    scratch.write_at(b"x", interior).expect("fill bounded disk interior");
    scratch.sync_all().expect("sync bounded disk");
    let after = scratch.metadata().expect("allocation after write");
    assert_eq!(after.len(), before.len());
    assert_eq!(after.blocks(), before.blocks());

    let sparse = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(root.path().join("sparse-control.raw"))
        .expect("sparse control");
    sparse.set_len(PREALLOCATED_SCRATCH_BYTES).expect("sparse length");
    let sparse_before = sparse.metadata().expect("sparse initial allocation");
    sparse.write_at(b"x", interior).expect("grow sparse control");
    sparse.sync_all().expect("sync sparse control");
    assert!(sparse.metadata().expect("sparse allocation").blocks() > sparse_before.blocks());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn live_template_scratch_launch_preallocation_matches_system_and_external_volumes() {
    let system = tempfile::tempdir().expect("system scratch root");
    let external = std::path::PathBuf::from(
        std::env::var("GITVANE_MICROVM_SCRATCH_ROOT").expect("external scratch root"),
    );
    let system_device = system.path().metadata().expect("system volume").dev();
    let external_device = external.metadata().expect("external volume").dev();
    assert_eq!(system_device, std::path::Path::new("/").metadata().expect("root volume").dev());
    assert_ne!(system_device, external_device);
    assert_template_scratch_launch_preallocates(system.path());
    assert_template_scratch_launch_preallocates(&external);
}

#[test]
fn snapshot_key_changes_with_layer_digest_and_ignores_task_paths() {
    let (root, spec) = fixture();
    let original = DevicePlan::from_spec(&spec).expect("base plan").snapshot_key();
    let (_other_root, other_spec) = fixture();
    assert_eq!(
        original,
        DevicePlan::from_spec(&other_spec).expect("other task plan").snapshot_key()
    );
    let layer_path = root.path().join("layer");
    fs::write(&layer_path, LAYER_BYTES).expect("layer");
    let layered = spec
        .with_layers(vec![GuestLayerDisk::new(
            "codex".to_owned(),
            layer_path.clone(),
            Sha256::digest(LAYER_BYTES).into(),
            LAYER_BYTES.len() as u64,
        )])
        .expect("layered spec");
    let first = DevicePlan::from_spec(&layered).expect("first layer plan").snapshot_key();
    assert_ne!(first, original);
    fs::write(&layer_path, CHANGED_LAYER_BYTES).expect("changed layer");
    let changed = layered
        .with_layers(vec![GuestLayerDisk::new(
            "codex".to_owned(),
            layer_path,
            Sha256::digest(CHANGED_LAYER_BYTES).into(),
            CHANGED_LAYER_BYTES.len() as u64,
        )])
        .expect("changed spec");
    let second = DevicePlan::from_spec(&changed).expect("changed layer plan").snapshot_key();
    assert_ne!(second, first);
    let read_only = DevicePlan::from_spec(&changed.read_only_share())
        .expect("read-only share plan")
        .snapshot_key();
    assert_ne!(read_only, second);
}

#[test]
fn changed_published_source_after_scratch_copy_is_unavailable_for_restore() {
    let (root, spec) = fixture();
    let published = root.path().join("published.img");
    fs::write(&published, SCRATCH_BYTES).expect("published image");
    let source = fs::File::open(&published).expect("open published image");
    let share = fs::File::open(root.path().join("share")).expect("open share");
    fs::write(&published, CHANGED_SCRATCH_BYTES).expect("change published image after copy");
    let error = DevicePlan::from_spec_with_restored_source(&spec, &share, &source)
        .err()
        .expect("changed source must refuse restore");
    assert!(matches!(
        error,
        Error::AgentRun { reason: AgentRunError::EnvironmentRestoreUnavailable }
    ));
    assert_eq!(fs::read(root.path().join("scratch")).expect("copied image"), SCRATCH_BYTES);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_artifact_stage_reuses_verified_files_and_invalidates_changed_source() {
    use agents::microvm::backend::stage_macos_artifacts_for_test;

    let (root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("plan");
    let (first, first_scratch, _) = stage_macos_artifacts_for_test(&plan).expect("first stage");
    let first_path = first.path().to_path_buf();
    drop(first_scratch);
    let (again, again_scratch, _) = stage_macos_artifacts_for_test(&plan).expect("cached stage");
    assert_eq!(again.path(), first_path);
    drop(again_scratch);
    fs::set_permissions(first_path.join("kernel"), fs::Permissions::from_mode(0o600))
        .expect("tamper staged mode");
    assert!(stage_macos_artifacts_for_test(&plan).is_err());
    fs::set_permissions(first_path.join("kernel"), fs::Permissions::from_mode(0o444))
        .expect("restore staged mode");
    let (cached, cached_scratch, _) =
        stage_macos_artifacts_for_test(&plan).expect("restored cached stage");
    assert_eq!(cached.path(), first_path);
    drop(cached_scratch);
    let base_path = root.path().join("base");
    let original_bytes = fs::read(&base_path).expect("original base");
    let altered_bytes = vec![b'x'; original_bytes.len()];
    assert_ne!(altered_bytes, original_bytes);
    fs::write(&base_path, altered_bytes).expect("same-length changed base");
    assert_eq!(
        fs::metadata(&base_path).expect("changed base metadata").len(),
        original_bytes.len() as u64
    );
    assert!(DevicePlan::from_spec(&spec).is_err());
    assert!(stage_macos_artifacts_for_test(&plan).is_err());
    let (_other_root, other_spec) = fixture();
    let other_plan = DevicePlan::from_spec(&other_spec).expect("other plan");
    let (other, other_scratch, _) =
        stage_macos_artifacts_for_test(&other_plan).expect("other stage");
    assert_ne!(other.path(), first_path);
    drop(other_scratch);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_template_storage_excludes_task_material_and_publishes_once() {
    use agents::microvm::backend::{
        macos_machine_identifier_for_test, prepare_macos_template_storage_for_test,
        publish_macos_template_for_test, stage_macos_template_artifacts_for_test,
    };
    use std::sync::Barrier;

    const TASK_SECRET: &[u8] = b"secret!";
    const TASK_NONCE: &[u8] = b"task nonce";
    const TEMPLATE_STATE: &str = "state.vzvmsave";
    const TEMPLATE_SCRATCH: &str = "scratch.raw";
    let (root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("plan");
    fs::write(root.path().join("scratch"), TASK_SECRET).expect("task scratch material");
    fs::write(root.path().join("share").join("nonce"), TASK_NONCE).expect("task share material");
    let snapshot = root.path().join("template-cache");
    let (first, _first_scratch) =
        prepare_macos_template_storage_for_test(&plan, root.path(), &snapshot)
            .expect("first template");
    let (second, _second_scratch) =
        prepare_macos_template_storage_for_test(&plan, root.path(), &snapshot)
            .expect("second template");
    let first_identifier =
        macos_machine_identifier_for_test(&first.path().join("machine-id"), plan.session_id())
            .expect("first identifier");
    let second_identifier =
        macos_machine_identifier_for_test(&second.path().join("machine-id"), plan.session_id())
            .expect("second identifier");
    assert_ne!(first_identifier, second_identifier);
    let (staged_artifacts, staged_scratch, devices) =
        stage_macos_template_artifacts_for_test(&plan, first.path(), &snapshot, &_first_scratch)
            .expect("pristine template devices");
    let scratch_paths: Vec<_> = devices
        .iter()
        .filter_map(|device| match device {
            Device::ScratchDisk { path, .. } => Some(path),
            _ => None,
        })
        .collect();
    assert_eq!(scratch_paths.len(), 1);
    let attached = fs::read(scratch_paths[0]).expect("attached pristine scratch");
    assert_eq!(attached.len(), TASK_SECRET.len());
    assert_eq!(attached.as_slice(), SCRATCH_BYTES);
    assert!(!attached.windows(TASK_SECRET.len()).any(|part| part == TASK_SECRET));
    drop(staged_scratch);
    drop(staged_artifacts);
    for pending in [&first, &second] {
        let path = pending.path().join(TEMPLATE_STATE);
        fs::write(&path, b"pristine state").expect("template state");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("state mode");
        let scratch = fs::read(pending.path().join(TEMPLATE_SCRATCH)).expect("pristine scratch");
        assert_eq!(scratch.len(), TASK_SECRET.len());
        assert_eq!(scratch.as_slice(), SCRATCH_BYTES);
        assert!(!scratch.windows(TASK_SECRET.len()).any(|part| part == TASK_SECRET));
        let state = fs::read(path).expect("pristine state");
        assert!(state.len() >= TASK_NONCE.len());
        assert!(!state.windows(TASK_NONCE.len()).any(|part| part == TASK_NONCE));
    }
    let barrier = Barrier::new(2);
    let (first_kind, second_kind) = std::thread::scope(|scope| {
        let first_publish = scope.spawn(|| {
            barrier.wait();
            publish_macos_template_for_test(first.path(), &snapshot, plan.session_id())
                .expect("first publication")
        });
        let second_publish = scope.spawn(|| {
            barrier.wait();
            publish_macos_template_for_test(second.path(), &snapshot, plan.session_id())
                .expect("second publication")
        });
        (first_publish.join().expect("first thread"), second_publish.join().expect("second thread"))
    });
    assert!(matches!(
        (first_kind, second_kind),
        (VmStartKind::ColdBoot, VmStartKind::Restore)
            | (VmStartKind::Restore, VmStartKind::ColdBoot)
    ));
    let published_identifier =
        macos_machine_identifier_for_test(&snapshot.join("machine-id"), plan.session_id())
            .expect("published identifier");
    assert!(published_identifier == first_identifier || published_identifier == second_identifier);
    let published = fs::read(snapshot.join(TEMPLATE_SCRATCH)).expect("published scratch");
    assert!(published.len() >= TASK_SECRET.len());
    assert_eq!(published.as_slice(), SCRATCH_BYTES);
    assert!(!published.windows(TASK_SECRET.len()).any(|part| part == TASK_SECRET));
    let state = fs::read(snapshot.join(TEMPLATE_STATE)).expect("published state");
    assert!(state.len() >= TASK_NONCE.len());
    assert!(!state.windows(TASK_NONCE.len()).any(|part| part == TASK_NONCE));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_staging_rejects_layer_growth_after_verification() {
    let (root, spec) = fixture();
    let path = root.path().join("layer");
    fs::write(&path, LAYER_BYTES).expect("layer");
    let spec = spec
        .with_layers(vec![GuestLayerDisk::new(
            "codex".to_owned(),
            path.clone(),
            Sha256::digest(LAYER_BYTES).into(),
            LAYER_BYTES.len() as u64,
        )])
        .expect("layer spec");
    let plan = DevicePlan::from_spec(&spec).expect("verified plan");
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("opened layer")
        .write_all(b"extra")
        .expect("grown layer");
    refusal(
        agents::microvm::backend::stage_macos_artifacts_for_test(&plan)
            .err()
            .expect("grown layer refused"),
        MicroVmStage::Artifact,
        MicroVmRefusal::InvalidGuestDigest,
    );
}
#[cfg(target_os = "macos")]
const SINGLE_SCRATCH_LINK: u64 = 1;
const PREVIEW_TEST_SCRATCH_BYTES: u64 = 4096;
const OVERSIZED_PROCESS_IDENTITY_BYTES: usize = 1024;

#[test]
fn preview_owner_identity_proves_live_process_and_rejects_stale_boot() {
    let current = agents::current_process_identity_json().expect("current identity");
    assert!(agents::process_identity_live_json(&current).expect("live owner"));
    let mut stale: serde_json::Value = serde_json::from_str(&current).expect("identity JSON");
    stale["boot_id"] = serde_json::json!("previous-boot");
    let stale = serde_json::to_string(&stale).expect("stale identity");
    assert!(!agents::process_identity_live_json(&stale).expect("stale owner"));
    assert!(agents::process_identity_live_json("invalid").is_err());
    assert!(
        agents::process_identity_live_json(&"x".repeat(OVERSIZED_PROCESS_IDENTITY_BYTES)).is_err()
    );
}

const PREVIEW_TEST_EXCESS_BYTES: usize = 1024;
const PREVIEW_TEST_MAX_CONNECTIONS: usize = 16;
const PREVIEW_TEST_RESPONSE_HEAD_BYTES: usize = 4096;
const PREVIEW_TEST_STOP_TIMEOUT: Duration = Duration::from_secs(1);
const PREVIEW_TEST_WRITE_CHUNK: usize = 16 * 1024;
const PREVIEW_TEST_OVERSIZED_HEAD_STATUS: u16 = 431;
const PREVIEW_TEST_OVERSIZED_HEAD_BYTES: usize = 64 * 1024;
const PREVIEW_TEST_REQUEST_HEAD_BYTES: usize = 1024;
const PREVIEW_TEST_INTERIM_STATUS: u16 = 100;
const PREVIEW_TEST_EARLY_HINTS_STATUS: u16 = 103;
const PREVIEW_TEST_CHUNKED_BODY: &[u8] = b"4\r\nWiki\r\n0\r\nX-Preview: yes\r\n\r\n";
const PREVIEW_TEST_DELAYED_BODY: Duration = Duration::from_millis(300);
const PREVIEW_TEST_GUEST_PORT: u16 = 3000;
const PREVIEW_TEST_OK_STATUS: u16 = 200;

fn arch() -> GuestArchitecture {
    #[cfg(target_arch = "aarch64")]
    {
        GuestArchitecture::Aarch64
    }
    #[cfg(target_arch = "x86_64")]
    {
        GuestArchitecture::X86_64
    }
}

fn fixture() -> (TempDir, BackendSpec) {
    let root = tempfile::tempdir().expect("fixture");
    let kernel = root.path().join("kernel");
    let base = root.path().join("base");
    let scratch = root.path().join("scratch");
    let share = root.path().join("share");
    std::fs::write(&kernel, KERNEL_BYTES).expect("kernel");
    std::fs::write(&base, BASE_BYTES).expect("base");
    std::fs::write(&scratch, SCRATCH_BYTES).expect("scratch");
    std::fs::create_dir(&share).expect("share");
    let spec = fixture_spec(&root, SCRATCH_BYTES.len() as u64);
    (root, spec)
}

fn fixture_spec(root: &TempDir, scratch_bytes: u64) -> BackendSpec {
    let digest: [u8; 32] = Sha256::digest(KERNEL_BYTES).into();
    BackendSpec::new(
        MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
        arch(),
        GuestArtifacts {
            kernel: root.path().join("kernel"),
            kernel_sha256: digest,
            kernel_bytes: KERNEL_BYTES.len() as u64,
            base_disk: root.path().join("base"),
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            base_disk_bytes: BASE_BYTES.len() as u64,
            scratch_disk: root.path().join("scratch"),
        },
        root.path().join("share"),
        GuestResources { vcpus: MIN_VCPUS, memory_bytes: MIN_MEMORY_BYTES, scratch_bytes },
    )
    .expect("spec")
}

#[test]
fn preview_share_is_read_only_in_device_plan() {
    let (_root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec.read_only_share()).expect("preview plan");
    let shares: Vec<_> = plan
        .devices()
        .iter()
        .filter_map(|device| match device {
            Device::Share { read_only, .. } => Some(*read_only),
            _ => None,
        })
        .collect();
    assert_eq!(shares.len(), 1);
    assert_eq!(shares, vec![true]);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_staged_scratch_rejects_path_replacement_after_validation() {
    let (_root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("validated plan");
    let scratch = plan
        .devices()
        .iter()
        .find_map(|device| match device {
            Device::ScratchDisk { path, .. } => Some(path.clone()),
            _ => None,
        })
        .expect("scratch device");
    let held = scratch.with_extension("held");
    fs::rename(&scratch, &held).expect("move validated scratch");
    fs::write(&scratch, b"replaced").expect("replacement scratch");
    assert!(matches!(
        agents::microvm::backend::stage_macos_artifacts_for_test(&plan),
        Err(Error::MicroVmFailed { stage: MicroVmStage::Mount, .. })
    ));
    assert_eq!(fs::read(&scratch).expect("replacement remains"), b"replaced");
    assert_eq!(fs::read(&held).expect("validated scratch remains"), SCRATCH_BYTES);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_staged_scratch_keeps_validated_inode_after_path_replacement() {
    let (_root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("validated plan");
    let original = plan
        .devices()
        .iter()
        .find_map(|device| match device {
            Device::ScratchDisk { path, .. } => Some(path.clone()),
            _ => None,
        })
        .expect("scratch device");
    let (_artifacts, stage, devices) =
        agents::microvm::backend::stage_macos_artifacts_for_test(&plan).expect("staged plan");
    let staged = devices
        .iter()
        .find_map(|device| match device {
            Device::ScratchDisk { path, .. } => Some(path.clone()),
            _ => None,
        })
        .expect("staged scratch device");
    assert_ne!(staged, original);
    let validated = plan.artifact_files().2.metadata().expect("validated metadata");
    let staged_metadata = fs::metadata(&staged).expect("staged metadata");
    assert_eq!((validated.dev(), validated.ino()), (staged_metadata.dev(), staged_metadata.ino()));
    let held = original.with_extension("held");
    fs::rename(&original, &held).expect("move scratch path");
    fs::write(&original, b"replaced").expect("replacement scratch");
    fs::write(&staged, b"updated").expect("write staged scratch");
    assert_eq!(fs::read(&held).expect("validated scratch"), b"updated");
    assert_eq!(fs::read(&original).expect("replacement scratch"), b"replaced");
    agents::microvm::backend::release_macos_staged_scratch_for_test(&stage)
        .expect("release staged path");
    assert!(!staged.exists());
    assert_eq!(fs::metadata(&held).expect("validated metadata").nlink(), SINGLE_SCRATCH_LINK);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_boot_trace_timestamps_split_events_and_excludes_console_secrets() {
    use agents::microvm::backend::{
        BootPhase, BootTraceKind, RuntimeBootStage, macos_boot_trace_for_test,
    };

    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    let secret = "token=/private/secret";
    let last = format!(
        "{secret}\ngitvane-init: unknown\ngitvane-service: task start\n\
         gitvane-service: task listening\n"
    );
    let chunks: [&[u8]; 3] = [
        b"kernel boot\ngitvane-init: worktree-",
        b"virtiofs\ngitvane-runtime: scratch-format\n",
        last.as_bytes(),
    ];
    let trace = macos_boot_trace_for_test(&session_id, &chunks).expect("boot trace");
    assert_eq!(trace.events.len(), 6);
    assert!(!trace.truncated);
    assert_eq!(
        trace.events.iter().map(|event| event.kind.clone()).collect::<Vec<_>>(),
        vec![
            BootTraceKind::KernelFirstConsoleByte { phase: BootPhase::Session },
            BootTraceKind::Guest {
                phase: BootPhase::Session,
                event: GuestBootEvent::Init(GuestBootStage::WorktreeVirtiofs),
            },
            BootTraceKind::Runtime {
                phase: BootPhase::Session,
                stage: RuntimeBootStage::ScratchFormat,
            },
            BootTraceKind::Guest {
                phase: BootPhase::Session,
                event: GuestBootEvent::InitUnrecognised,
            },
            BootTraceKind::Guest { phase: BootPhase::Session, event: GuestBootEvent::TaskStarted },
            BootTraceKind::Guest {
                phase: BootPhase::Session,
                event: GuestBootEvent::TaskListening,
            },
        ]
    );
    assert!(trace.events.windows(2).all(|pair| pair[0].elapsed_ns <= pair[1].elapsed_ns));
    let json = serde_json::to_string(&trace).expect("typed trace json");
    assert!(json.contains("elapsed_ns"));
    assert!(!json.contains(secret));
    assert!(!json.contains("unknown"));
}

#[test]
fn guest_kernel_supports_the_agent_cli_sandbox() {
    let image = include_str!("../../../../nix/agent-guest-image.nix");
    let lines: Vec<&str> = image.lines().map(str::trim).collect();
    let required = [
        "CONFIG_USER_NS=y",
        "CONFIG_PID_NS=y",
        "CONFIG_UTS_NS=y",
        "CONFIG_NET_NS=y",
        "CONFIG_SYSVIPC=y",
        "CONFIG_POSIX_MQUEUE=y",
        "CONFIG_IPC_NS=y",
        "CONFIG_SECCOMP=y",
        "CONFIG_SECCOMP_FILTER=y",
    ];
    assert_eq!(required.len(), 9);
    for option in required {
        assert!(lines.contains(&option), "{option}");
    }
}

#[test]
fn preview_recovery_requires_proven_exit_before_removing_share() {
    let root = tempfile::tempdir().expect("scratch root");
    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    let scratch_root_path = root.path().join("scratch");
    std::fs::create_dir(&scratch_root_path).expect("scratch directory");
    std::fs::set_permissions(&scratch_root_path, std::fs::Permissions::from_mode(0o700))
        .expect("scratch permissions");
    let scratch_root = ScratchRoot::new(scratch_root_path.clone()).expect("scratch root");
    let base_path = root.path().join("base.img");
    std::fs::write(&base_path, BASE_BYTES).expect("base image");
    std::fs::set_permissions(&base_path, std::fs::Permissions::from_mode(0o444))
        .expect("base permissions");
    let base = BaseImage::new(base_path, Sha256::digest(BASE_BYTES).into());
    let layer = ScratchLayer::create(
        &session_id,
        &scratch_root,
        &base,
        ScratchQuota::new(PREVIEW_TEST_SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch layer");
    let scratch_path = layer.scratch_path();
    let share_path = scratch_root_path.join(format!("gitvane-preview-{SESSION_ID}"));
    std::fs::create_dir(&share_path).expect("share");
    std::fs::set_permissions(&share_path, std::fs::Permissions::from_mode(0o700))
        .expect("share permissions");
    std::fs::write(share_path.join("index.html"), b"snapshot").expect("share file");
    let ownership = PreviewVmOwnership {
        session_id,
        share_path: share_path.clone(),
        scratch_path: scratch_path.clone(),
        liveness: GuestLiveness::Unknown,
        launched: true,
    };
    drop(layer);
    #[cfg(target_os = "linux")]
    let ownership = {
        assert!(matches!(
            recover_preview_vm(&ownership),
            Err(Error::MicroVmTeardown { ref residue, .. })
                if residue.iter().any(|item| item.kind == shared_errors::microvm::ResidueKind::VmProcess)
        ));
        assert!(share_path.exists());
        assert!(scratch_path.exists());
        PreviewVmOwnership { launched: false, ..ownership }
    };
    recover_preview_vm(&ownership).expect("recover share");
    assert!(!share_path.exists());
    assert!(!scratch_path.exists());
}

#[test]
fn preview_recovery_refuses_an_unowned_share_path() {
    let root = tempfile::tempdir().expect("scratch root");
    let unrelated = tempfile::tempdir().expect("unrelated directory");
    let sentinel = unrelated.path().join("keep");
    std::fs::write(&sentinel, b"keep").expect("sentinel");
    let ownership = PreviewVmOwnership {
        session_id: MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id"),
        share_path: unrelated.path().to_path_buf(),
        scratch_path: root.path().join(SESSION_ID).join("scratch.raw"),
        liveness: GuestLiveness::Unknown,
        launched: true,
    };
    assert!(recover_preview_vm(&ownership).is_err());
    assert_eq!(std::fs::read(&sentinel).expect("sentinel remains"), b"keep");
}

#[test]
fn preview_recovery_refuses_a_replaced_share_symlink() {
    let root = tempfile::tempdir().expect("scratch root");
    let unrelated = tempfile::tempdir().expect("unrelated directory");
    let sentinel = unrelated.path().join("keep");
    std::fs::write(&sentinel, b"keep").expect("sentinel");
    let share_path = root.path().join(format!("gitvane-preview-{SESSION_ID}"));
    symlink(unrelated.path(), &share_path).expect("replacement symlink");
    let ownership = PreviewVmOwnership {
        session_id: MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id"),
        share_path,
        scratch_path: root.path().join(SESSION_ID).join("scratch.raw"),
        liveness: GuestLiveness::Unknown,
        launched: true,
    };
    assert!(recover_preview_vm(&ownership).is_err());
    assert_eq!(std::fs::read(&sentinel).expect("sentinel remains"), b"keep");
}

fn refusal(error: Error, stage: MicroVmStage, reason: MicroVmRefusal) {
    assert!(
        matches!(error, Error::MicroVmRefused { stage: found_stage, reason: found_reason } if found_stage == stage && found_reason == reason)
    );
}

#[test]
fn device_plan_has_one_vsock_no_network_and_correct_disk_access() {
    let limits = PreviewGuestLimits {
        vcpus: MAX_VCPUS,
        memory_bytes: MAX_MEMORY_BYTES,
        disk_bytes: MAX_SCRATCH_BYTES,
        max_processes: u32::from(MAX_PROCESS_CAP),
    };
    let (resources, cap) = preview_resources(limits).expect("mapped limits");
    assert_eq!(resources.vcpus, limits.vcpus);
    assert_eq!(resources.memory_bytes, limits.memory_bytes);
    assert_eq!(resources.scratch_bytes, limits.disk_bytes);
    assert_eq!(cap, MAX_PROCESS_CAP);
    assert!(matches!(
        preview_resources(PreviewGuestLimits { max_processes: 0, ..limits }),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
    assert!(matches!(
        preview_resources(PreviewGuestLimits {
            max_processes: u32::from(MAX_PROCESS_CAP) + 1,
            ..limits
        }),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
    let (_root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("plan");
    let devices = plan.devices();
    assert!(!devices.is_empty());
    assert_eq!(devices.iter().filter(|device| matches!(device, Device::Vsock { .. })).count(), 1);
    assert_eq!(devices.iter().filter(|device| matches!(device, Device::Share { .. })).count(), 1);
    assert_eq!(
        devices
            .iter()
            .filter(|device| matches!(device, Device::BaseDisk { read_only: true, .. }))
            .count(),
        1
    );
    assert_eq!(
        devices
            .iter()
            .filter(|device| matches!(device, Device::ScratchDisk { read_only: false, .. }))
            .count(),
        1
    );
    assert_eq!(devices.iter().filter(|device| matches!(device, Device::Kernel { .. })).count(), 1);
    assert_eq!(devices.iter().filter(|device| matches!(device, Device::Console)).count(), 1);
    let known_device_count = devices
        .iter()
        .filter(|device| {
            matches!(
                device,
                Device::Kernel { .. }
                    | Device::BaseDisk { .. }
                    | Device::ScratchDisk { .. }
                    | Device::Share { .. }
                    | Device::Vsock { .. }
                    | Device::Console
            )
        })
        .count();
    let network_device_count = devices.len() - known_device_count;
    assert_eq!(network_device_count, 0);
    assert_eq!(devices.len(), 6);
}

#[test]
fn held_share_descriptor_rejects_replacement_root() {
    let (root, spec) = fixture();
    let share = root.path().join("share");
    let held = fs::File::open(&share).expect("held share");
    let identity = held.metadata().expect("held identity");
    let moved = root.path().join("moved-share");
    fs::rename(&share, &moved).expect("move share");
    fs::create_dir(&share).expect("replacement share");
    refusal(
        DevicePlan::from_spec_with_share(&spec, &held).err().expect("replacement refused"),
        MicroVmStage::Mount,
        MicroVmRefusal::ShareMountMismatch,
    );
    fs::remove_dir(&share).expect("remove replacement");
    fs::rename(&moved, &share).expect("restore share");
    let plan = DevicePlan::from_spec_with_share(&spec, &held).expect("held share accepted");
    let selected = plan.share_file().metadata().expect("selected identity");
    assert_eq!((selected.dev(), selected.ino()), (identity.dev(), identity.ino()));
}

#[test]
fn digest_mismatch_and_symlinked_artifacts_are_refused() {
    let (root, spec) = fixture();
    let wrong_digest = BackendSpec::new(
        spec.session_id().clone(),
        arch(),
        GuestArtifacts {
            kernel: root.path().join("kernel"),
            kernel_sha256: [0; 32],
            kernel_bytes: KERNEL_BYTES.len() as u64,
            base_disk: root.path().join("base"),
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            base_disk_bytes: BASE_BYTES.len() as u64,
            scratch_disk: root.path().join("scratch"),
        },
        root.path().join("share"),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH_BYTES.len() as u64,
        },
    )
    .expect("spec");
    refusal(
        DevicePlan::from_spec(&wrong_digest).err().expect("digest"),
        MicroVmStage::Artifact,
        MicroVmRefusal::InvalidGuestDigest,
    );
    let targets = ["kernel", "base", "scratch"];
    let mut tested = 0;
    for target in targets {
        tested += 1;
        let link = root.path().join(format!("{target}-link"));
        std::os::unix::fs::symlink(root.path().join(target), &link).expect("symlink");
        let changed = BackendSpec::new(
            spec.session_id().clone(),
            arch(),
            GuestArtifacts {
                kernel: if target == "kernel" { link.clone() } else { root.path().join("kernel") },
                kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
                kernel_bytes: KERNEL_BYTES.len() as u64,
                base_disk: if target == "base" { link.clone() } else { root.path().join("base") },
                base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
                base_disk_bytes: BASE_BYTES.len() as u64,
                scratch_disk: if target == "scratch" { link } else { root.path().join("scratch") },
            },
            root.path().join("share"),
            GuestResources {
                vcpus: MIN_VCPUS,
                memory_bytes: MIN_MEMORY_BYTES,
                scratch_bytes: SCRATCH_BYTES.len() as u64,
            },
        )
        .expect("spec");
        assert!(DevicePlan::from_spec(&changed).is_err());
    }
    assert!(tested >= 1);
    let share_link = root.path().join("share-link");
    std::os::unix::fs::symlink(root.path().join("share"), &share_link).expect("share symlink");
    let changed = BackendSpec::new(
        spec.session_id().clone(),
        arch(),
        GuestArtifacts {
            kernel: root.path().join("kernel"),
            kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
            kernel_bytes: KERNEL_BYTES.len() as u64,
            base_disk: root.path().join("base"),
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            base_disk_bytes: BASE_BYTES.len() as u64,
            scratch_disk: root.path().join("scratch"),
        },
        share_link,
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH_BYTES.len() as u64,
        },
    )
    .expect("spec");
    refusal(
        DevicePlan::from_spec(&changed).err().expect("share symlink"),
        MicroVmStage::Mount,
        MicroVmRefusal::UnsafeWorktree,
    );
    let parent_link = root.path().join("parent-link");
    std::os::unix::fs::symlink(root.path(), &parent_link).expect("parent symlink");
    let changed = BackendSpec::new(
        spec.session_id().clone(),
        arch(),
        GuestArtifacts {
            kernel: root.path().join("kernel"),
            kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
            kernel_bytes: KERNEL_BYTES.len() as u64,
            base_disk: root.path().join("base"),
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            base_disk_bytes: BASE_BYTES.len() as u64,
            scratch_disk: root.path().join("scratch"),
        },
        parent_link.join("share"),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH_BYTES.len() as u64,
        },
    )
    .expect("spec");
    let plan = DevicePlan::from_spec(&changed).expect("resolved ancestor");
    let canonical = root.path().join("share").canonicalize().expect("canonical share");
    assert!(plan.devices().iter().any(
        |device| matches!(device, Device::Share { host_path, .. } if host_path == &canonical)
    ));
}

struct PreviewProxyDriver {
    seen: Arc<Mutex<Vec<(u32, u16, String)>>>,
    status: u16,
    response_bytes: usize,
    body_delay: Duration,
    idle_response: bool,
}

impl BackendDriver for PreviewProxyDriver {
    fn probe_liveness(&self) -> shared_errors::Result<bool> {
        Ok(true)
    }

    fn stop(&self, _grace: Duration) -> shared_errors::Result<GuestExit> {
        Ok(GuestExit::Code { code: 0 })
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async { Ok(GuestExit::Code { code: 0 }) })
    }

    fn connect_vsock(&self, port: u32) -> shared_errors::Result<Box<dyn VmStream>> {
        let (host, mut guest) =
            std::os::unix::net::UnixStream::pair().map_err(|_| Error::MicroVmRefused {
                stage: MicroVmStage::Stream,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            })?;
        let seen = Arc::clone(&self.seen);
        let status = self.status;
        let response_bytes = self.response_bytes;
        let body_delay = self.body_delay;
        let idle_response = self.idle_response;
        std::thread::spawn(move || {
            let mut declared = [0; 2];
            guest.read_exact(&mut declared).expect("declared guest port");
            let mut request = Vec::new();
            loop {
                let mut byte = [0_u8];
                guest.read_exact(&mut byte).expect("request");
                request.push(byte[0]);
                assert!(request.len() <= PREVIEW_TEST_REQUEST_HEAD_BYTES);
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let route = String::from_utf8(request).expect("request head");
            seen.lock().expect("observations").push((port, u16::from_be_bytes(declared), route));
            if status == PREVIEW_TEST_OVERSIZED_HEAD_STATUS {
                guest.write_all(b"HTTP/1.1 200 OK\r\nX-Oversized: ").expect("response head");
                guest
                    .write_all(&vec![b'x'; PREVIEW_TEST_OVERSIZED_HEAD_BYTES])
                    .expect("oversized response head");
                guest.write_all(b"\r\n\r\n").expect("response head end");
                return;
            }
            if status == PREVIEW_TEST_EARLY_HINTS_STATUS {
                guest.write_all(b"HTTP/1.1 103 Early Hints\r\nLink: <https://external.invalid>; rel=preload\r\n\r\n")
                    .expect("early hints");
                return;
            }
            if status == PREVIEW_TEST_INTERIM_STATUS {
                guest.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").expect("interim response");
            }
            let final_status = if status == PREVIEW_TEST_INTERIM_STATUS { 200 } else { status };
            write!(guest, "HTTP/1.1 {final_status} Test\r\nContent-Security-Policy: default-src 'none'\r\nContent-Length: {response_bytes}\r\n\r\n").expect("response");
            if idle_response {
                let mut byte = [0; 1];
                while guest.read(&mut byte).is_ok_and(|read| read > 0) {}
                return;
            }
            std::thread::sleep(body_delay);
            let chunk = [b'x'; PREVIEW_TEST_WRITE_CHUNK];
            let mut remaining = response_bytes;
            while remaining > 0 {
                let count = remaining.min(chunk.len());
                if guest.write_all(&chunk[..count]).is_err() {
                    break;
                }
                remaining -= count;
            }
        });
        Ok(Box::new(host))
    }
}

fn preview_guest_head(guest: &mut std::os::unix::net::UnixStream) -> String {
    let mut declared = [0; 2];
    guest.read_exact(&mut declared).expect("declared guest port");
    let mut request = Vec::new();
    loop {
        let mut byte = [0];
        guest.read_exact(&mut byte).expect("request head byte");
        request.push(byte[0]);
        assert!(request.len() <= PREVIEW_TEST_REQUEST_HEAD_BYTES);
        if request.ends_with(b"\r\n\r\n") {
            return String::from_utf8(request).expect("request head");
        }
    }
}

struct PreviewChunkedDriver {
    body: Arc<Mutex<Vec<u8>>>,
}

impl BackendDriver for PreviewChunkedDriver {
    fn probe_liveness(&self) -> shared_errors::Result<bool> {
        Ok(true)
    }

    fn stop(&self, _grace: Duration) -> shared_errors::Result<GuestExit> {
        Ok(GuestExit::Code { code: 0 })
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async { Ok(GuestExit::Code { code: 0 }) })
    }

    fn connect_vsock(&self, _port: u32) -> shared_errors::Result<Box<dyn VmStream>> {
        let (host, mut guest) = std::os::unix::net::UnixStream::pair().expect("guest pair");
        let body = Arc::clone(&self.body);
        std::thread::spawn(move || {
            let head = preview_guest_head(&mut guest);
            if head.starts_with("POST /chunked ") {
                let mut received = vec![0; PREVIEW_TEST_CHUNKED_BODY.len()];
                guest.read_exact(&mut received).expect("chunked body");
                *body.lock().expect("body") = received;
            }
            guest
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .expect("guest response");
        });
        Ok(Box::new(host))
    }
}

struct PreviewActivityDriver {
    active_guest: Arc<Mutex<Option<std::os::unix::net::UnixStream>>>,
    idle_closed: Arc<AtomicUsize>,
}

struct PreviewUnavailableDriver {
    attempts: Arc<AtomicUsize>,
}

impl BackendDriver for PreviewUnavailableDriver {
    fn probe_liveness(&self) -> shared_errors::Result<bool> {
        Ok(true)
    }

    fn stop(&self, _grace: Duration) -> shared_errors::Result<GuestExit> {
        Ok(GuestExit::Code { code: 0 })
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async { Ok(GuestExit::Code { code: 0 }) })
    }

    fn connect_vsock(&self, _port: u32) -> shared_errors::Result<Box<dyn VmStream>> {
        self.attempts.fetch_add(1, Ordering::AcqRel);
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    }
}

impl BackendDriver for PreviewActivityDriver {
    fn probe_liveness(&self) -> shared_errors::Result<bool> {
        Ok(true)
    }

    fn stop(&self, _grace: Duration) -> shared_errors::Result<GuestExit> {
        Ok(GuestExit::Code { code: 0 })
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async { Ok(GuestExit::Code { code: 0 }) })
    }

    fn connect_vsock(&self, _port: u32) -> shared_errors::Result<Box<dyn VmStream>> {
        let (host, mut guest) = std::os::unix::net::UnixStream::pair().expect("guest pair");
        let active_guest = Arc::clone(&self.active_guest);
        let idle_closed = Arc::clone(&self.idle_closed);
        std::thread::spawn(move || {
            let head = preview_guest_head(&mut guest);
            if head.starts_with("GET /active ") {
                *active_guest.lock().expect("active guest") =
                    Some(guest.try_clone().expect("active guest clone"));
                guest
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                    .expect("active response head");
            } else if head.starts_with("GET /idle ") {
                guest
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                    .expect("idle response head");
                let mut byte = [0];
                while guest.read(&mut byte).is_ok_and(|read| read > 0) {}
                idle_closed.fetch_add(1, Ordering::AcqRel);
            } else {
                guest
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .expect("fresh response");
            }
        });
        Ok(Box::new(host))
    }
}

fn preview_request(address: SocketAddr, route: &str, headers: &str) -> Vec<u8> {
    let mut client = TcpStream::connect(address).expect("connect preview");
    write!(client, "GET {route} HTTP/1.1\r\nHost: 127.0.0.1\r\n{headers}\r\n")
        .expect("write preview request");
    let mut response = Vec::new();
    client.read_to_end(&mut response).expect("read preview response");
    response
}

fn preview_cookie(response: &[u8]) -> String {
    let response = String::from_utf8(response.to_vec()).expect("bootstrap response");
    assert!(response.contains("HttpOnly; SameSite=Strict; Path=/"));
    assert!(response.contains("Location: /\r\n"));
    let cookies: Vec<_> =
        response.lines().filter_map(|line| line.strip_prefix("Set-Cookie: ")).collect();
    assert_eq!(cookies.len(), 1);
    let cookie = cookies[0].split(';').next().expect("capability cookie");
    assert!(cookie.starts_with("__gitvane_preview_capability="));
    format!("Cookie: {cookie}\r\n")
}

fn preview_open_stream(address: SocketAddr, cookie: &str, route: &str) -> (TcpStream, Vec<u8>) {
    let mut client = TcpStream::connect(address).expect("connect idle preview");
    client.set_read_timeout(Some(PREVIEW_TEST_STOP_TIMEOUT)).expect("idle response timeout");
    write!(client, "GET {route} HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}\r\n")
        .expect("write idle preview request");
    let response = preview_read_response_head(&mut client);
    (client, response)
}

fn preview_read_response_head(client: &mut TcpStream) -> Vec<u8> {
    let mut response = Vec::new();
    loop {
        let mut byte = [0; 1];
        client.read_exact(&mut byte).expect("idle response head");
        response.push(byte[0]);
        assert!(response.len() <= PREVIEW_TEST_RESPONSE_HEAD_BYTES);
        if response.ends_with(b"\r\n\r\n") {
            return response;
        }
    }
}

fn preview_open_idle_response(address: SocketAddr, cookie: &str) -> (TcpStream, Vec<u8>) {
    preview_open_stream(address, cookie, "/idle")
}

#[test]
fn preview_forwarding_binds_loopback_routes_declared_port_and_tears_down() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen: Arc::clone(&seen),
        status: 200,
        response_bytes: 0,
        body_delay: Duration::ZERO,
        idle_response: false,
    })));
    let mut forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let endpoint = forwarder.endpoint();
    let address: SocketAddr =
        endpoint.strip_prefix("http://").expect("scheme").parse().expect("address");
    assert_eq!(address.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_ne!(address.port(), 0);
    forwarder.probe_once("/ready").expect("host probe");
    let observed = seen.lock().expect("observations");
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].0, PREVIEW_PORT);
    assert_eq!(observed[0].1, 3000);
    assert!(observed[0].2.starts_with("GET /ready HTTP/1.1"));
    drop(observed);
    let unauthorized = preview_request(address, "/private", "");
    assert!(unauthorized.starts_with(b"HTTP/1.1 403"));
    assert_eq!(seen.lock().expect("observations").len(), 1);
    let bootstrap = forwarder.bootstrap_url().expect("bootstrap URL");
    let route = bootstrap.strip_prefix(&endpoint).expect("bootstrap route");
    let bootstrap_response = preview_request(address, route, "");
    assert!(bootstrap_response.starts_with(b"HTTP/1.1 302"));
    let cookie = preview_cookie(&bootstrap_response);
    assert!(preview_request(address, route, "").starts_with(b"HTTP/1.1 403"));
    assert!(
        preview_request(address, "/private", "Cookie: __gitvane_preview_capability=wrong\r\n")
            .starts_with(b"HTTP/1.1 403")
    );
    assert!(preview_request(address, "/private", "Bad Header\r\n").starts_with(b"HTTP/1.1 403"));
    let response = preview_request(address, "/app", &cookie);
    let response = String::from_utf8(response).expect("forwarded response");
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(!response.contains("Content-Security-Policy: default-src 'none'"));
    assert_eq!(response.matches("Content-Security-Policy:").count(), 1);
    assert!(response.contains(&format!("connect-src 'self' {endpoint} ws://{address}")));
    assert!(response.contains("form-action 'self'"));
    let observed = seen.lock().expect("observations");
    assert_eq!(observed.len(), 2);
    assert!(observed[1].2.starts_with("GET /app HTTP/1.1"));
    assert!(!observed[1].2.contains("__gitvane_preview_capability"));
    drop(observed);
    let next_bootstrap = forwarder.bootstrap_url().expect("next bootstrap URL");
    assert_ne!(bootstrap, next_bootstrap);
    assert!(preview_request(address, route, "").starts_with(b"HTTP/1.1 403"));
    let next_route = next_bootstrap.strip_prefix(&endpoint).expect("next bootstrap route");
    let next_response = preview_request(address, next_route, "");
    assert!(next_response.starts_with(b"HTTP/1.1 302"));
    assert_eq!(preview_cookie(&next_response), cookie);
    forwarder.stop().expect("stop forwarder");
    assert!(!forwarder.is_available());
    assert!(TcpStream::connect(address).is_err());
}

#[test]
fn preview_forwarding_rejects_invalid_port_and_guest_readiness_claim() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen: Arc::clone(&seen),
        status: 503,
        response_bytes: 0,
        body_delay: Duration::ZERO,
        idle_response: false,
    })));
    assert!(PreviewForwarder::start(Arc::clone(&backend), 0).is_err());
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    assert!(forwarder.probe_once("/ready").is_err());
    let observed = seen.lock().expect("observations");
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].1, 3000);
    drop(observed);
    preview_forwarding_keeps_idle_response_open_after_head();
    preview_forwarding_refuses_malformed_guest_status_head();
    preview_forwarding_handles_interim_heads();
    preview_forwarding_finishes_chunked_request_without_client_eof();
    preview_forwarding_relays_delayed_body_after_client_write_half_close();
    preview_forwarding_rejects_unsupported_request_framing();
}

#[test]
fn preview_forwarding_releases_idle_stream_slots_and_stops_promptly() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen: Arc::clone(&seen),
        status: 200,
        response_bytes: 0,
        body_delay: Duration::ZERO,
        idle_response: true,
    })));
    let mut forwarder = PreviewForwarder::start(backend, 3000).expect("idle forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let cookie = preview_cookie(&preview_request(
        address,
        forwarder
            .bootstrap_url()
            .expect("bootstrap URL")
            .strip_prefix(&forwarder.endpoint())
            .expect("bootstrap route"),
        "",
    ));
    let mut clients = Vec::with_capacity(PREVIEW_TEST_MAX_CONNECTIONS);
    for _ in 0..PREVIEW_TEST_MAX_CONNECTIONS {
        let (client, response) = preview_open_idle_response(address, &cookie);
        assert!(response.starts_with(b"HTTP/1.1 200"));
        clients.push(client);
    }
    let observed_population = seen
        .lock()
        .expect("observations")
        .iter()
        .filter(|entry| entry.2.starts_with("GET /idle HTTP/1.1"))
        .count();
    assert!(observed_population > 0);
    assert_eq!(clients.len(), observed_population);
    assert!(preview_request(address, "/unauthorized", "").starts_with(b"HTTP/1.1 403"));
    let mut byte = [0];
    clients[0].set_nonblocking(true).expect("oldest client nonblocking");
    assert!(matches!(
        clients[0].peek(&mut byte),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
    ));
    clients[0].set_nonblocking(false).expect("oldest client blocking");
    let (replacement, response) = preview_open_idle_response(address, &cookie);
    assert!(response.starts_with(b"HTTP/1.1 200"));
    assert_eq!(clients[0].read(&mut byte).expect("oldest idle client closed"), 0);
    drop(replacement);
    clients.clear();
    let deadline = std::time::Instant::now() + PREVIEW_TEST_STOP_TIMEOUT;
    let mut served = false;
    while !served && std::time::Instant::now() < deadline {
        let (client, response) = preview_open_idle_response(address, &cookie);
        if response.starts_with(b"HTTP/1.1 200") {
            served = true;
            drop(client);
        } else {
            assert!(response.starts_with(b"HTTP/1.1 502"));
            drop(client);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(served);
    forwarder.stop().expect("stop first forwarder");

    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen,
        status: 200,
        response_bytes: 0,
        body_delay: Duration::ZERO,
        idle_response: true,
    })));
    let mut forwarder = PreviewForwarder::start(backend, 3000).expect("stop forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let route = forwarder.bootstrap_url().expect("bootstrap URL");
    let cookie = preview_cookie(&preview_request(
        address,
        route.strip_prefix(&forwarder.endpoint()).expect("bootstrap route"),
        "",
    ));
    let (client, response) = preview_open_idle_response(address, &cookie);
    assert!(response.starts_with(b"HTTP/1.1 200"));
    let started = std::time::Instant::now();
    forwarder.stop().expect("stop with idle response");
    assert!(started.elapsed() < PREVIEW_TEST_STOP_TIMEOUT);
    drop(client);
    preview_forwarding_keeps_active_stream_when_evicting_idle_slot();
}

fn preview_forwarding_finishes_chunked_request_without_client_eof() {
    let body = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewChunkedDriver {
        body: Arc::clone(&body),
    })));
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let route = forwarder.bootstrap_url().expect("bootstrap URL");
    let cookie = preview_cookie(&preview_request(
        address,
        route.strip_prefix(&forwarder.endpoint()).expect("bootstrap route"),
        "",
    ));
    let mut client = TcpStream::connect(address).expect("chunked client");
    client.set_read_timeout(Some(PREVIEW_TEST_STOP_TIMEOUT)).expect("chunked response timeout");
    write!(
        client,
        "POST /chunked HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}Transfer-Encoding: chunked\r\n\r\n"
    )
    .expect("chunked request head");
    client.write_all(PREVIEW_TEST_CHUNKED_BODY).expect("chunked request body");
    let mut response = Vec::new();
    client.read_to_end(&mut response).expect("response without client EOF");
    assert!(response.starts_with(b"HTTP/1.1 200"));
    assert!(response.ends_with(b"\r\n\r\nok"));
    let received = body.lock().expect("forwarded body");
    assert!(!received.is_empty());
    assert_eq!(&*received, PREVIEW_TEST_CHUNKED_BODY);
    drop(received);
    assert!(preview_request(address, "/after", &cookie).starts_with(b"HTTP/1.1 200"));
}

fn preview_forwarding_keeps_active_stream_when_evicting_idle_slot() {
    let active_guest = Arc::new(Mutex::new(None));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewActivityDriver {
        active_guest: Arc::clone(&active_guest),
        idle_closed: Arc::new(AtomicUsize::new(0)),
    })));
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let route = forwarder.bootstrap_url().expect("bootstrap URL");
    let cookie = preview_cookie(&preview_request(
        address,
        route.strip_prefix(&forwarder.endpoint()).expect("bootstrap route"),
        "",
    ));
    let (mut active, response) = preview_open_stream(address, &cookie, "/active");
    assert!(response.starts_with(b"HTTP/1.1 200"));
    let mut idle = Vec::new();
    for _ in 1..PREVIEW_TEST_MAX_CONNECTIONS {
        let (client, response) = preview_open_idle_response(address, &cookie);
        assert!(response.starts_with(b"HTTP/1.1 200"));
        idle.push(client);
    }
    assert_eq!(idle.len() + 1, PREVIEW_TEST_MAX_CONNECTIONS);
    active_guest
        .lock()
        .expect("active guest")
        .as_mut()
        .expect("active guest ready")
        .write_all(b"x")
        .expect("active event");
    let mut byte = [0];
    active.read_exact(&mut byte).expect("active event received");
    assert_eq!(byte, *b"x");
    assert!(preview_request(address, "/fresh", &cookie).starts_with(b"HTTP/1.1 200"));
    assert_eq!(idle[0].read(&mut byte).expect("oldest idle stream closed"), 0);
    active_guest
        .lock()
        .expect("active guest")
        .as_mut()
        .expect("active guest retained")
        .write_all(b"y")
        .expect("second active event");
    active.read_exact(&mut byte).expect("second active event received");
    assert_eq!(byte, *b"y");
}

fn preview_forwarding_keeps_idle_response_open_after_head() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen,
        status: 200,
        response_bytes: PREVIEW_TEST_EXCESS_BYTES,
        body_delay: Duration::from_secs(6),
        idle_response: false,
    })));
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let bootstrap = forwarder.bootstrap_url().expect("bootstrap URL");
    let route = bootstrap.strip_prefix(&forwarder.endpoint()).expect("bootstrap route");
    let cookie = preview_cookie(&preview_request(address, route, ""));
    let response = preview_request(address, "/events", &cookie);
    assert_eq!(response.iter().filter(|byte| **byte == b'x').count(), PREVIEW_TEST_EXCESS_BYTES);
}

fn preview_forwarding_relays_delayed_body_after_client_write_half_close() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen,
        status: PREVIEW_TEST_OK_STATUS,
        response_bytes: PREVIEW_TEST_EXCESS_BYTES,
        body_delay: PREVIEW_TEST_DELAYED_BODY,
        idle_response: false,
    })));
    let forwarder = PreviewForwarder::start(backend, PREVIEW_TEST_GUEST_PORT).expect("forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let route = forwarder.bootstrap_url().expect("bootstrap URL");
    let cookie = preview_cookie(&preview_request(
        address,
        route.strip_prefix(&forwarder.endpoint()).expect("bootstrap route"),
        "",
    ));
    let mut client = TcpStream::connect(address).expect("half-closed client");
    client.set_read_timeout(Some(PREVIEW_TEST_STOP_TIMEOUT)).expect("response timeout");
    write!(client, "GET /delayed HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}\r\n")
        .expect("write request");
    client.shutdown(Shutdown::Write).expect("half-close request");
    let mut response = Vec::new();
    client.read_to_end(&mut response).expect("delayed response");
    assert!(response.starts_with(b"HTTP/1.1 200"));
    assert!(response.len() > PREVIEW_TEST_EXCESS_BYTES);
    assert_eq!(response.iter().filter(|byte| **byte == b'x').count(), PREVIEW_TEST_EXCESS_BYTES);
}

fn preview_forwarding_rejects_unsupported_request_framing() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewUnavailableDriver {
        attempts: Arc::clone(&attempts),
    })));
    let forwarder = PreviewForwarder::start(backend, PREVIEW_TEST_GUEST_PORT).expect("forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let route = forwarder.bootstrap_url().expect("bootstrap URL");
    let cookie = preview_cookie(&preview_request(
        address,
        route.strip_prefix(&forwarder.endpoint()).expect("bootstrap route"),
        "",
    ));
    let cases = [
        "Content-Length: 1\r\nTransfer-Encoding: chunked\r\n",
        "Transfer-Encoding: gzip\r\n",
        "Content-Length: 1\r\nContent-Length: 2\r\n",
    ];
    let responses: Vec<_> = cases
        .iter()
        .map(|framing| {
            let mut client = TcpStream::connect(address).expect("framing client");
            client.set_read_timeout(Some(PREVIEW_TEST_STOP_TIMEOUT)).expect("framing timeout");
            write!(client, "GET /framing HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}{framing}\r\n")
                .expect("framing request");
            client.shutdown(Shutdown::Write).expect("framing request complete");
            let mut response = Vec::new();
            client.read_to_end(&mut response).expect("framing response");
            response
        })
        .collect();
    assert_eq!(responses.len(), cases.len());
    assert!(!responses.is_empty());
    assert!(responses.iter().all(|response| response.starts_with(b"HTTP/1.1 400")));
    assert_eq!(attempts.load(Ordering::Acquire), 0);
}

fn preview_forwarding_refuses_malformed_guest_status_head() {
    for status in [0, PREVIEW_TEST_OVERSIZED_HEAD_STATUS, PREVIEW_TEST_EARLY_HINTS_STATUS] {
        assert_bad_gateway_response(status);
    }
}

fn preview_forwarding_handles_interim_heads() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen,
        status: PREVIEW_TEST_INTERIM_STATUS,
        response_bytes: 0,
        body_delay: Duration::ZERO,
        idle_response: false,
    })));
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let bootstrap = forwarder.bootstrap_url().expect("bootstrap URL");
    let route = bootstrap.strip_prefix(&forwarder.endpoint()).expect("bootstrap route");
    let cookie = preview_cookie(&preview_request(address, route, ""));
    let response =
        String::from_utf8(preview_request(address, "/interim", &cookie)).expect("interim response");
    assert!(response.starts_with("HTTP/1.1 100"));
    assert!(response.contains("HTTP/1.1 200"));
    assert_eq!(response.matches("Content-Security-Policy:").count(), 2);
    assert!(!response.contains("Content-Security-Policy: default-src 'none'"));
}

fn assert_bad_gateway_response(status: u16) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen,
        status,
        response_bytes: 0,
        body_delay: Duration::ZERO,
        idle_response: false,
    })));
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let bootstrap = forwarder.bootstrap_url().expect("bootstrap URL");
    let route = bootstrap.strip_prefix(&forwarder.endpoint()).expect("bootstrap route");
    let cookie = preview_cookie(&preview_request(address, route, ""));
    assert!(preview_request(address, "/invalid", &cookie).starts_with(b"HTTP/1.1 502"));
}
