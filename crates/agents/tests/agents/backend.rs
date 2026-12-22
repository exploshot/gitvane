use std::{
    io::{Cursor, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use agents::microvm::backend::GuestLayerDisk;
use agents::microvm::backend::{
    BackendDriver, BackendHandle, BackendSpec, Device, DevicePlan, EGRESS_PORT, GuestArtifacts,
    GuestExitFuture, GuestResources, MAX_GUEST_DISK_BYTES, MAX_MEMORY_BYTES, MAX_SCRATCH_BYTES,
    MAX_VCPUS, MIN_MEMORY_BYTES, MIN_VCPUS, PREVIEW_PORT, RELAY_PORT, SHARE_TAG, VmStartKind,
    VmStartTiming, VmStream,
};
use agents::microvm::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use agents::microvm::preview::{
    PreviewForwarder, PreviewVmOwnership, preview_resources, recover_preview_vm,
};
use agents::microvm::session::{DevicePlanRequest, SessionArtifactFiles, SessionArtifacts};
use agents::microvm::task_protocol::MAX_PROCESS_CAP;
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};
#[cfg(target_os = "macos")]
use shared_errors::{GuestBootEvent, GuestBootStage, MicroVmFailureCause};
use shared_types::microvm::{GuestArchitecture, GuestExit};
use shared_types::preview::{GuestLiveness, PreviewGuestLimits};
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileExt, MetadataExt, PermissionsExt, symlink};
use store::guest_layer_cache::{GuestLayerCache, InstalledGuestLayer};
use tempfile::TempDir;

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const OTHER_SESSION_ID: &str = "fedcba9876543210fedcba9876543210";
const KERNEL_BYTES: &[u8] = b"kernel image";
const BASE_BYTES: &[u8] = b"base";
const LAYER_BYTES: &[u8] = b"cached layer";
const SCRATCH_BYTES: &[u8] = b"scratch";
const CHANGED_SCRATCH_BYTES: &[u8] = b"scratcx";
#[cfg(target_os = "macos")]
const MODIFIED_SCRATCH_BYTE: u8 = 1;
const CHANGED_LAYER_BYTES: &[u8] = b"changed cached layer";
const TIMING_SAMPLE: Duration = Duration::from_millis(17);
const PREALLOCATED_SCRATCH_BYTES: u64 = 4 * 1024 * 1024;
const STAT_BLOCK_BYTES: u64 = 512;
const LARGE_SPARSE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_SPARSE_DIGEST_READS: u64 = 4;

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
fn template_scratch_copy_preserves_preallocation_and_sparse_control_grows() {
    let system = tempfile::tempdir().expect("system scratch root");
    assert_eq!(
        system.path().metadata().expect("system volume").dev(),
        std::path::Path::new("/").metadata().expect("root volume").dev()
    );
    assert_template_scratch_launch_preallocates(system.path());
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
fn sparse_scratch_digest_reads_only_written_extents_and_detects_mutation() {
    use agents::microvm::backend::sparse_digest_for_test;

    let root = tempfile::tempdir().expect("root");
    let path = root.path().join("scratch.raw");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
        .expect("sparse scratch");
    file.set_len(LARGE_SPARSE_BYTES).expect("sparse length");
    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    let (blank, blank_reads) = sparse_digest_for_test(&file, &session_id).expect("blank digest");
    assert_eq!(blank_reads, 0);
    assert_eq!(file.write_at(&[1], 0).expect("first extent"), 1);
    assert_eq!(file.write_at(&[2], LARGE_SPARSE_BYTES - 1).expect("last extent"), 1);
    let (changed, changed_reads) =
        sparse_digest_for_test(&file, &session_id).expect("changed digest");
    assert_ne!(changed, blank);
    assert!(changed_reads > blank_reads);
    assert!(changed_reads <= MAX_SPARSE_DIGEST_READS);

    let zero_path = root.path().join("allocated-zero.raw");
    let zero_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(zero_path)
        .expect("allocated zero file");
    zero_file.set_len(LARGE_SPARSE_BYTES).expect("zero length");
    assert_eq!(zero_file.write_at(&[0], 0).expect("allocated zero"), 1);
    let (allocated_zero, _) = sparse_digest_for_test(&zero_file, &session_id).expect("zero digest");
    assert_eq!(allocated_zero, blank);

    let first_path = root.path().join("first-position.raw");
    let first_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(first_path)
        .expect("first file");
    first_file.set_len(LARGE_SPARSE_BYTES).expect("first length");
    assert_eq!(first_file.write_at(&[1], 0).expect("first byte"), 1);
    let (first, _) = sparse_digest_for_test(&first_file, &session_id).expect("first digest");

    let other_path = root.path().join("other-position.raw");
    let other_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(other_path)
        .expect("other file");
    other_file.set_len(LARGE_SPARSE_BYTES).expect("other length");
    assert_eq!(other_file.write_at(&[1], 1).expect("shifted byte"), 1);
    let (shifted, _) = sparse_digest_for_test(&other_file, &session_id).expect("shifted digest");
    assert_ne!(shifted, blank);
    assert_ne!(shifted, first);

    let short_path = root.path().join("shorter.raw");
    let short_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(short_path)
        .expect("short file");
    short_file.set_len(LARGE_SPARSE_BYTES - 1).expect("short length");
    assert_eq!(short_file.write_at(&[1], 0).expect("matching byte"), 1);
    let (short, _) = sparse_digest_for_test(&short_file, &session_id).expect("short digest");
    assert_ne!(short, first);
    assert_ne!(short, shifted);
}

#[test]
fn repository_contents_do_not_enter_device_plan_fingerprint() {
    let (root, spec) = fixture();
    let first = DevicePlan::from_spec(&spec).expect("first plan").snapshot_key();
    let large =
        fs::File::create(root.path().join("share").join("large-output")).expect("repository file");
    large.set_len(LARGE_SPARSE_BYTES).expect("large repository fixture");
    let unchanged = DevicePlan::from_spec(&spec).expect("unchanged plan").snapshot_key();
    assert_eq!(first, unchanged);
    fs::write(root.path().join("scratch"), CHANGED_SCRATCH_BYTES).expect("scratch mutation");
    let changed = DevicePlan::from_spec(&spec).expect("changed plan").snapshot_key();
    assert_ne!(first, changed);
}

#[test]
fn user_layer_occupies_single_slot_after_optional_builder() {
    let (root, spec) = fixture();
    let user_path = root.path().join("user-layer");
    fs::write(&user_path, LAYER_BYTES).expect("user layer");
    let plan = DevicePlan::from_spec(
        &spec
            .with_layers(vec![GuestLayerDisk::new(
                "user".to_owned(),
                user_path.clone(),
                Sha256::digest(LAYER_BYTES).into(),
                LAYER_BYTES.len() as u64,
            )])
            .expect("user slot"),
    )
    .expect("device plan");
    let disks: Vec<_> = plan
        .devices()
        .iter()
        .filter_map(|device| match device {
            Device::LayerDisk { path, read_only } => Some((path, *read_only)),
            _ => None,
        })
        .collect();
    assert_eq!(disks.len(), 5);
    assert_eq!(disks.iter().filter(|(path, _)| *path == &user_path).count(), 1);
    assert_eq!(disks.last(), Some(&(&user_path, true)));
    assert!(disks.iter().all(|(_, read_only)| *read_only));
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
fn snapshot_key_includes_scratch_source_digest() {
    let (root, spec) = fixture();
    let first = DevicePlan::from_spec(&spec).expect("first plan").snapshot_key();
    fs::write(root.path().join("scratch"), CHANGED_SCRATCH_BYTES).expect("change scratch source");
    let changed = DevicePlan::from_spec(&spec).expect("changed plan").snapshot_key();
    assert_ne!(first, changed);
}

#[test]
fn preallocated_blank_scratch_pins_without_a_second_quota() {
    let (root, _) = fixture();
    let fixture_path = root.path().canonicalize().expect("canonical fixture");
    let base_path = fixture_path.join("base");
    fs::set_permissions(&base_path, fs::Permissions::from_mode(0o444)).expect("read-only base");
    let scratch_root_path = fixture_path.join("scratch-root");
    fs::create_dir(&scratch_root_path).expect("scratch root");
    fs::set_permissions(&scratch_root_path, fs::Permissions::from_mode(0o700))
        .expect("private scratch root");
    let scratch_root = ScratchRoot::new(scratch_root_path).expect("scratch root");
    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session");
    let scratch = ScratchLayer::create(
        &session_id,
        &scratch_root,
        &BaseImage::new(base_path.clone(), Sha256::digest(BASE_BYTES).into()),
        ScratchQuota::new(PREALLOCATED_SCRATCH_BYTES).expect("quota"),
    )
    .expect("preallocated scratch");
    let zeroes = vec![0_u8; PREALLOCATED_SCRATCH_BYTES as usize];
    let spec = BackendSpec::new(
        session_id,
        arch(),
        GuestArtifacts {
            kernel: fixture_path.join("kernel"),
            kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
            kernel_bytes: KERNEL_BYTES.len() as u64,
            base_disk: base_path,
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            base_disk_bytes: BASE_BYTES.len() as u64,
            scratch_disk: scratch.scratch_path(),
        },
        fixture_path.join("share"),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: PREALLOCATED_SCRATCH_BYTES,
        },
    )
    .expect("spec");
    let allocated = fs::metadata(scratch.scratch_path()).expect("scratch allocation").blocks()
        * STAT_BLOCK_BYTES;
    assert!(allocated >= PREALLOCATED_SCRATCH_BYTES);

    let share = fs::File::open(fixture_path.join("share")).expect("held share");
    let artifacts = SessionArtifacts::new(
        SessionArtifactFiles {
            manifest: fixture_path.join("manifest"),
            manifest_bytes: KERNEL_BYTES.len() as u64,
            kernel: fixture_path.join("kernel"),
            kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
            kernel_bytes: KERNEL_BYTES.len() as u64,
            base_disk: fixture_path.join("base"),
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            base_disk_bytes: BASE_BYTES.len() as u64,
        },
        None,
        fixture_path.join("runtime"),
    )
    .expect("session artifacts");
    let launch_source = include_str!("../../src/microvm/session/worker.rs");
    let worker = launch_source
        .split_once("fn launch_worker_vm(")
        .expect("worker launch")
        .1
        .split_once("\npub fn validate_worker_mount(")
        .expect("worker launch end")
        .0;
    assert_eq!(worker.matches("let plan = config.artifacts.fresh_device_plan(").count(), 1);
    assert_eq!(worker.matches("&scratch_for_plan,\n    )?;").count(), 1);
    agents::microvm::backend::take_scratch_pin_digest_calls_for_test();
    let launch_plan = artifacts
        .fresh_device_plan(
            DevicePlanRequest {
                session_id: scratch.session_id().clone(),
                architecture: arch(),
                scratch_disk: scratch.scratch_path(),
                share: fixture_path.join("share"),
                resources: GuestResources {
                    vcpus: MIN_VCPUS,
                    memory_bytes: MIN_MEMORY_BYTES,
                    scratch_bytes: PREALLOCATED_SCRATCH_BYTES,
                },
                held_share: Some(&share),
                restored_source: None,
                fresh_scratch: None,
                read_only_share: false,
            },
            &scratch,
        )
        .expect("worker launch plan");
    let other_session =
        MicroVmSessionId::try_from(OTHER_SESSION_ID.to_owned()).expect("other session");
    let cross_session_spec = BackendSpec::new(
        other_session.clone(),
        arch(),
        GuestArtifacts {
            kernel: fixture_path.join("kernel"),
            kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
            kernel_bytes: KERNEL_BYTES.len() as u64,
            base_disk: fixture_path.join("base"),
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            base_disk_bytes: BASE_BYTES.len() as u64,
            scratch_disk: scratch.scratch_path(),
        },
        fixture_path.join("share"),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: PREALLOCATED_SCRATCH_BYTES,
        },
    )
    .expect("cross-session spec");
    assert!(matches!(
        DevicePlan::from_spec_with_fresh_scratch(&cross_session_spec, &share, &scratch),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree,
        })
    ));
    assert!(matches!(
        artifacts.fresh_device_plan(
            DevicePlanRequest {
                session_id: other_session,
                architecture: arch(),
                scratch_disk: scratch.scratch_path(),
                share: fixture_path.join("share"),
                resources: GuestResources {
                    vcpus: MIN_VCPUS,
                    memory_bytes: MIN_MEMORY_BYTES,
                    scratch_bytes: PREALLOCATED_SCRATCH_BYTES,
                },
                held_share: Some(&share),
                restored_source: None,
                fresh_scratch: None,
                read_only_share: false,
            },
            &scratch,
        ),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree,
        })
    ));
    assert_eq!(agents::microvm::backend::take_scratch_pin_digest_calls_for_test(), 0);
    let scanned = DevicePlan::from_spec_with_share(&spec, &share).expect("scanned control plan");
    assert_eq!(agents::microvm::backend::take_scratch_pin_digest_calls_for_test(), 1);
    assert_eq!(scanned.scratch_digest(), launch_plan.scratch_digest());
    drop(scanned);
    assert_eq!(
        launch_plan.scratch_source().metadata().expect("worker pin").len(),
        PREALLOCATED_SCRATCH_BYTES
    );
    let first =
        DevicePlan::from_spec_with_fresh_scratch(&spec, &share, &scratch).expect("cold plan");
    assert_eq!(first.scratch_source().metadata().expect("pin").len(), PREALLOCATED_SCRATCH_BYTES);
    assert!(
        first.scratch_source().metadata().expect("pin allocation").blocks() * STAT_BLOCK_BYTES
            < PREALLOCATED_SCRATCH_BYTES
    );

    fs::OpenOptions::new()
        .write(true)
        .open(scratch.scratch_path())
        .expect("scratch")
        .write_all(b"dirty")
        .expect("dirty scratch");
    scratch.reset_environment().expect("restore fallback reset");
    let reset = fs::metadata(scratch.scratch_path()).expect("reset allocation");
    assert_eq!(reset.len(), PREALLOCATED_SCRATCH_BYTES);
    assert!(reset.blocks() * STAT_BLOCK_BYTES >= PREALLOCATED_SCRATCH_BYTES);
    assert_eq!(fs::read(scratch.scratch_path()).expect("reset contents"), zeroes);
    fs::OpenOptions::new()
        .write(true)
        .open(scratch.scratch_path())
        .expect("reset scratch")
        .write_all(&zeroes)
        .expect("reset allocated zeroes");
    let fallback = DevicePlan::from_spec_with_fresh_scratch(&spec, &share, &scratch)
        .expect("cold fallback plan");
    assert_eq!(first.scratch_digest(), fallback.scratch_digest());
    assert!(
        fallback.scratch_source().metadata().expect("fallback pin allocation").blocks()
            * STAT_BLOCK_BYTES
            < PREALLOCATED_SCRATCH_BYTES
    );
    assert!(scratch.discard().expect("discard").is_empty());
}

#[test]
fn restored_setup_uses_the_published_image_without_a_new_scratch_copy() {
    let (root, spec) = fixture();
    let published = root.path().join("published.img");
    fs::write(&published, SCRATCH_BYTES).expect("published image");
    let source = fs::File::open(&published).expect("open published image");
    let share = fs::File::open(root.path().join("share")).expect("open share");
    let plan = DevicePlan::from_spec_with_restored_source(&spec, &share, &source)
        .expect("restored source plan");
    assert_eq!(
        plan.scratch_source().metadata().expect("source identity").ino(),
        source.metadata().expect("published identity").ino()
    );
    fs::remove_file(published).expect("evict published image");
    fs::write(root.path().join("scratch"), CHANGED_SCRATCH_BYTES).expect("change run scratch");
    let mut expected = Sha256::new();
    expected.update(b"gitvane-microvm-sparse-digest-v1\0");
    expected.update((SCRATCH_BYTES.len() as u64).to_be_bytes());
    expected.update(0_u64.to_be_bytes());
    expected.update((SCRATCH_BYTES.len() as u64).to_be_bytes());
    expected.update(SCRATCH_BYTES);
    let expected: [u8; 32] = expected.finalize().into();
    assert_eq!(plan.scratch_digest(), expected);
    assert_eq!(plan.scratch_source().metadata().expect("held source").nlink(), 0);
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

#[test]
fn unreadable_published_source_digest_is_unavailable_for_restore() {
    let (root, _) = fixture();
    let source = fs::File::open(root.path().join("share")).expect("unreadable source");
    let source_bytes = source.metadata().expect("source size").len();
    assert!(source_bytes > 0);
    fs::OpenOptions::new()
        .write(true)
        .open(root.path().join("scratch"))
        .expect("scratch")
        .set_len(source_bytes)
        .expect("scratch size");
    let spec = fixture_spec(&root, source_bytes);
    let share = fs::File::open(root.path().join("share")).expect("open share");
    let error = DevicePlan::from_spec_with_restored_source(&spec, &share, &source)
        .err()
        .expect("unreadable source must refuse restore");
    assert!(matches!(
        error,
        Error::AgentRun { reason: AgentRunError::EnvironmentRestoreUnavailable }
    ));
}

#[test]
fn snapshot_key_changes_with_cpu_memory_and_scratch_configuration() {
    let (root, spec) = fixture();
    let original = DevicePlan::from_spec(&spec).expect("original plan").snapshot_key();
    let kernel = root.path().join("kernel");
    let base_disk = root.path().join("base");
    let scratch_disk = root.path().join("scratch");
    let artifacts = || GuestArtifacts {
        kernel: kernel.clone(),
        kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
        kernel_bytes: KERNEL_BYTES.len() as u64,
        base_disk: base_disk.clone(),
        base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
        base_disk_bytes: BASE_BYTES.len() as u64,
        scratch_disk: scratch_disk.clone(),
    };
    let resources = [
        GuestResources {
            vcpus: MIN_VCPUS + 1,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH_BYTES.len() as u64,
        },
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES * 2,
            scratch_bytes: SCRATCH_BYTES.len() as u64,
        },
    ];
    let expected = resources.len();
    let mut checked = 0;
    for resource in resources {
        let changed = BackendSpec::new(
            MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
            arch(),
            artifacts(),
            root.path().join("share"),
            resource,
        )
        .expect("changed spec");
        assert_ne!(DevicePlan::from_spec(&changed).expect("changed plan").snapshot_key(), original);
        checked += 1;
    }
    assert_eq!(checked, expected);
    fs::write(&scratch_disk, [SCRATCH_BYTES, SCRATCH_BYTES].concat()).expect("larger scratch");
    let changed = BackendSpec::new(
        MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
        arch(),
        artifacts(),
        root.path().join("share"),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: (SCRATCH_BYTES.len() * 2) as u64,
        },
    )
    .expect("larger scratch spec");
    assert_ne!(
        DevicePlan::from_spec(&changed).expect("larger scratch plan").snapshot_key(),
        original
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_template_validation_requires_released_scratch_link() {
    use agents::microvm::backend::{
        SnapshotFallbackReason, TemplateCaptureIssue, VmStartKind,
        finalize_macos_template_capture_for_test, macos_template_capture_issue_for_test,
        macos_template_setup_kind_for_test, prepare_macos_template_storage_for_test,
        publish_macos_template_for_test, stage_macos_template_artifacts_for_test,
    };

    let (root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("plan");
    let snapshot = root.path().join("snapshot");
    let (pending, scratch) =
        prepare_macos_template_storage_for_test(&plan, root.path(), &snapshot).expect("template");
    assert_eq!(fs::metadata(pending.path()).expect("pending metadata").mode() & 0o777, 0o700);
    fs::set_permissions(pending.path(), fs::Permissions::from_mode(0o755))
        .expect("widen pending mode");
    assert_eq!(
        macos_template_capture_issue_for_test(pending.path()).expect("widened validation"),
        Some(TemplateCaptureIssue::Directory)
    );
    fs::set_permissions(pending.path(), fs::Permissions::from_mode(0o700))
        .expect("restore pending mode");
    let state = pending.path().join("state.vzvmsave");
    fs::write(&state, b"saved state").expect("state");
    fs::set_permissions(&state, fs::Permissions::from_mode(0o600)).expect("state mode");
    let (artifacts, staged, _) =
        stage_macos_template_artifacts_for_test(&plan, pending.path(), &snapshot, &scratch)
            .expect("staged scratch");
    assert_eq!(
        macos_template_capture_issue_for_test(pending.path()).expect("linked validation"),
        Some(TemplateCaptureIssue::Scratch)
    );
    let finalized =
        finalize_macos_template_capture_for_test(staged, pending.path(), plan.session_id())
            .expect("production capture finalization");
    assert_eq!(finalized, None);
    drop(artifacts);
    assert_eq!(
        macos_template_capture_issue_for_test(pending.path()).expect("released validation"),
        None
    );
    fs::set_permissions(&state, fs::Permissions::from_mode(0o644)).expect("insecure state mode");
    assert_eq!(
        macos_template_capture_issue_for_test(pending.path()).expect("unsafe validation"),
        Some(TemplateCaptureIssue::State)
    );
    fs::set_permissions(&state, fs::Permissions::from_mode(0o600)).expect("state mode");
    assert_eq!(
        publish_macos_template_for_test(pending.path(), &snapshot, plan.session_id())
            .expect("publish template"),
        VmStartKind::ColdBoot
    );
    assert_eq!(
        macos_template_setup_kind_for_test(&plan, &snapshot).expect("reusable template"),
        VmStartKind::Restore
    );
    fs::write(snapshot.join("empty-share").join("unexpected"), b"data")
        .expect("alter template share");
    assert_eq!(
        macos_template_capture_issue_for_test(&snapshot).expect("altered share validation"),
        Some(TemplateCaptureIssue::Directory)
    );
    fs::remove_file(snapshot.join("empty-share").join("unexpected")).expect("restore empty share");
    fs::write(snapshot.join("scratch.raw"), b"wrong").expect("corrupt scratch");
    assert_eq!(
        macos_template_setup_kind_for_test(&plan, &snapshot).expect("fallback template"),
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::BlankScratchDigestMismatch)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_template_restore_preserves_saved_configuration_until_session_binding() {
    use agents::microvm::backend::{
        SnapshotFallbackReason, TemplateCaptureIssue, macos_cached_template_start_for_test,
        macos_configured_machine_identifier_for_test, macos_machine_identifier_for_test,
        macos_template_capture_issue_for_test, macos_template_restore_devices_for_test,
        prepare_macos_session_artifacts_for_test, prepare_macos_template_storage_for_test,
        publish_macos_template_for_test, stage_macos_template_artifacts_for_test,
    };

    let startup = include_str!("../../src/microvm/macos.rs");
    assert_eq!(
        startup
            .matches("prepare_session_artifacts(plan, snapshot.as_deref(), template, &boot_trace)?")
            .count(),
        1
    );
    let (root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("plan");
    let snapshot = root.path().join("published");
    let (pending, scratch) = prepare_macos_template_storage_for_test(&plan, root.path(), &snapshot)
        .expect("template storage");
    let pending_path = pending.path().to_path_buf();
    let captured_identifier =
        macos_machine_identifier_for_test(&pending.path().join("machine-id"), plan.session_id())
            .expect("captured machine identifier");
    assert!(!captured_identifier.is_empty());
    let (_, template_stage, template_devices) =
        stage_macos_template_artifacts_for_test(&plan, pending.path(), &snapshot, &scratch)
            .expect("capture devices");
    let template_share = template_devices
        .iter()
        .find_map(|device| match device {
            Device::Share { host_path, .. } => Some(host_path.clone()),
            _ => None,
        })
        .expect("capture share");
    assert_eq!(template_share, snapshot.with_extension("share"));
    assert!(template_share.is_dir());
    fs::write(pending.path().join("state.vzvmsave"), b"saved state").expect("state");
    fs::set_permissions(pending.path().join("state.vzvmsave"), fs::Permissions::from_mode(0o600))
        .expect("state mode");
    template_stage.release().expect("release capture scratch");
    assert_eq!(
        publish_macos_template_for_test(pending.path(), &snapshot, plan.session_id())
            .expect("publish"),
        VmStartKind::ColdBoot
    );
    drop(pending);
    assert!(!pending_path.exists());
    assert!(snapshot.join("state.vzvmsave").is_file());
    assert_eq!(
        macos_machine_identifier_for_test(&snapshot.join("machine-id"), plan.session_id())
            .expect("restored machine identifier"),
        captured_identifier
    );
    assert_eq!(
        macos_configured_machine_identifier_for_test(&plan, &snapshot.join("machine-id"),)
            .expect("configured restore identifier"),
        captured_identifier
    );
    assert!(template_share.is_dir());
    let (kind, restore_devices) =
        prepare_macos_session_artifacts_for_test(&plan, &snapshot).expect("restore startup");
    assert_eq!(kind, VmStartKind::Restore);
    let restore_share = restore_devices
        .iter()
        .find_map(|device| match device {
            Device::Share { host_path, .. } => Some(host_path.clone()),
            _ => None,
        })
        .expect("restore share");
    assert_eq!(restore_share, template_share);
    assert_eq!(template_devices.len(), restore_devices.len());
    assert!(template_devices.len() >= 5);
    let mut scratch_pairs = 0;
    for (capture, restore) in template_devices.iter().zip(&restore_devices) {
        match (capture, restore) {
            (
                Device::ScratchDisk { read_only: capture_read_only, .. },
                Device::ScratchDisk { read_only: restore_read_only, .. },
            ) => {
                scratch_pairs += 1;
                assert_eq!(capture_read_only, restore_read_only);
            }
            _ => assert_eq!(capture, restore),
        }
    }
    assert_eq!(scratch_pairs, 1);
    assert_eq!(
        fs::read(snapshot.join("scratch.raw")).expect("published scratch"),
        fs::read(root.path().join("scratch")).expect("restore scratch")
    );
    fs::remove_file(snapshot.join("machine-id")).expect("remove saved machine identifier");
    assert_eq!(
        macos_template_capture_issue_for_test(&snapshot).expect("missing identifier validation"),
        Some(TemplateCaptureIssue::State)
    );
    fs::write(snapshot.join("machine-id"), b"malformed identifier")
        .expect("malformed saved machine identifier");
    fs::set_permissions(snapshot.join("machine-id"), fs::Permissions::from_mode(0o600))
        .expect("malformed identifier mode");
    assert_eq!(
        macos_template_capture_issue_for_test(&snapshot).expect("malformed identifier validation"),
        Some(TemplateCaptureIssue::State)
    );
    assert_eq!(
        macos_cached_template_start_for_test(&plan, &snapshot)
            .expect("malformed identifier cold fallback"),
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::Invalid)
    );
    fs::write(snapshot.join("machine-id"), &captured_identifier)
        .expect("restore saved machine identifier");
    fs::set_permissions(snapshot.join("machine-id"), fs::Permissions::from_mode(0o600))
        .expect("restore identifier mode");
    assert_eq!(
        macos_machine_identifier_for_test(&snapshot.join("machine-id"), plan.session_id())
            .expect("restored identifier after validation"),
        captured_identifier
    );
    fs::write(template_share.join("unexpected"), b"data").expect("alter empty share");
    assert!(matches!(
        macos_template_restore_devices_for_test(
            plan.devices().to_vec(),
            &snapshot,
            plan.session_id()
        ),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Boot, .. })
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_saved_machine_identity_is_exclusive_and_pinned_through_configuration() {
    use agents::microvm::backend::{
        SnapshotFallbackReason, VmStartKind, macos_configured_pinned_machine_identifier_for_test,
        macos_machine_identifier_for_test, macos_session_identity_for_test,
        prepare_macos_template_storage_for_test,
    };

    let (root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("plan");
    let snapshot = root.path().join("published");
    let (pending, _scratch) =
        prepare_macos_template_storage_for_test(&plan, root.path(), &snapshot)
            .expect("template storage");
    let snapshot = pending.path();
    let machine_id = snapshot.join("machine-id");
    let captured = macos_machine_identifier_for_test(&machine_id, plan.session_id())
        .expect("captured identifier");
    assert!(!captured.is_empty());
    let (first_kind, first_bytes, first_lock) =
        macos_session_identity_for_test(snapshot, plan.session_id()).expect("first session");
    assert_eq!(first_kind, VmStartKind::Restore);
    assert_eq!(first_bytes.as_deref(), Some(captured.as_slice()));
    let first_lock = first_lock.expect("first identity lock");
    let (second_kind, second_bytes, second_lock) =
        macos_session_identity_for_test(snapshot, plan.session_id()).expect("second session");
    assert_eq!(second_kind, VmStartKind::ColdBootFallback(SnapshotFallbackReason::IdentityBusy));
    assert!(second_bytes.is_none());
    assert!(second_lock.is_none());

    fs::remove_file(&machine_id).expect("remove accepted identifier");
    assert_eq!(
        macos_configured_pinned_machine_identifier_for_test(
            &plan,
            first_bytes.as_deref().expect("pinned identifier")
        )
        .expect("configure pinned identifier"),
        captured
    );
    drop(first_lock);
    let (missing_kind, missing_bytes, missing_lock) =
        macos_session_identity_for_test(snapshot, plan.session_id()).expect("missing identifier");
    assert_eq!(missing_kind, VmStartKind::ColdBootFallback(SnapshotFallbackReason::Invalid));
    assert!(missing_bytes.is_none());
    assert!(missing_lock.is_none());

    fs::write(&machine_id, b"malformed identifier").expect("replacement identifier");
    fs::set_permissions(&machine_id, fs::Permissions::from_mode(0o600)).expect("replacement mode");
    let (replaced_kind, replaced_bytes, replaced_lock) =
        macos_session_identity_for_test(snapshot, plan.session_id()).expect("replaced identifier");
    assert_eq!(replaced_kind, VmStartKind::ColdBootFallback(SnapshotFallbackReason::Invalid));
    assert!(replaced_bytes.is_none());
    assert!(replaced_lock.is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_session_vm_configuration_uses_published_machine_identifier() {
    use agents::microvm::backend::{
        macos_configured_session_identity_for_test, macos_machine_identifier_for_test,
        macos_snapshot_for_plan_for_test, prepare_macos_template_storage_for_test,
        publish_macos_template_for_test,
    };

    let (root, _) = fixture();
    let session_root = tempfile::tempdir_in(root.path()).expect("session root");
    fs::write(session_root.path().join("kernel"), KERNEL_BYTES).expect("kernel");
    fs::write(session_root.path().join("base"), BASE_BYTES).expect("base");
    fs::write(session_root.path().join("scratch"), SCRATCH_BYTES).expect("scratch");
    fs::create_dir(session_root.path().join("share")).expect("share");
    let spec = fixture_spec(&session_root, SCRATCH_BYTES.len() as u64);
    let plan = DevicePlan::from_spec(&spec).expect("plan");
    let snapshot = macos_snapshot_for_plan_for_test(&plan)
        .expect("snapshot selection")
        .expect("session snapshot");
    let cache = snapshot.parent().expect("snapshot cache");
    let (pending, _scratch) =
        prepare_macos_template_storage_for_test(&plan, cache, &snapshot).expect("template");
    let identifier =
        macos_machine_identifier_for_test(&pending.path().join("machine-id"), plan.session_id())
            .expect("saved identifier");
    let state = pending.path().join("state.vzvmsave");
    fs::write(&state, b"saved state").expect("state");
    fs::set_permissions(&state, fs::Permissions::from_mode(0o600)).expect("state mode");
    assert_eq!(
        publish_macos_template_for_test(pending.path(), &snapshot, plan.session_id())
            .expect("publish template"),
        VmStartKind::ColdBoot
    );
    assert_eq!(
        macos_configured_session_identity_for_test(&plan).expect("session VM configuration"),
        identifier
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_save_restore_validation_failure_is_recorded() {
    use agents::microvm::backend::{
        BootTraceKind, RestoreFailureReason, macos_save_restore_validation_failure_for_test,
    };
    use shared_errors::VzErrorDomain;

    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    let (supported, trace) =
        macos_save_restore_validation_failure_for_test(&session_id).expect("validation trace");
    assert!(!supported);
    assert!(!trace.events.is_empty());
    assert!(trace.events.iter().any(|event| {
        matches!(
            &event.kind,
            BootTraceKind::VzRestoreCompleted {
                failure: Some(RestoreFailureReason::ConfigurationValidation {
                    domain: VzErrorDomain::Virtualization,
                    code: 2
                })
            }
        )
    }));
    assert_eq!(
        super::measurement_harness::restore_failure_from_trace(&trace),
        Some(RestoreFailureReason::ConfigurationValidation {
            domain: VzErrorDomain::Virtualization,
            code: 2,
        })
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_pre_actor_failure_preserves_boot_trace() {
    use agents::microvm::backend::{
        BootTraceKind, macos_fail_before_actor_for_test, macos_take_failed_boot_trace_for_test,
    };

    let started = std::time::Instant::now();
    let (_root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("plan");
    macos_take_failed_boot_trace_for_test().expect("clear prior trace");
    assert!(matches!(
        macos_fail_before_actor_for_test(&plan, started),
        Err(Error::MicroVmFailed { stage: MicroVmStage::Boot, .. })
    ));
    let trace = macos_take_failed_boot_trace_for_test()
        .expect("failed trace slot")
        .expect("pre-actor failure trace");
    assert!(trace.events.len() >= 2);
    assert!(trace.events.iter().any(|event| event.kind == BootTraceKind::DevicePlanStarted));
    assert!(trace.events.iter().any(|event| event.kind == BootTraceKind::DevicePlanReady));
    assert!(macos_take_failed_boot_trace_for_test().expect("trace consumed").is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_verified_digest_cache_reuses_only_unchanged_path_identity() {
    use agents::microvm::backend::verify_digest_cache_for_test;

    let root = tempfile::tempdir().expect("cache root");
    let original = root.path().join("kernel");
    let alias = root.path().join("kernel-alias");
    let second = root.path().join("second-kernel");
    fs::write(&original, KERNEL_BYTES).expect("original artifact");
    fs::hard_link(&original, &alias).expect("artifact alias");
    fs::write(&second, KERNEL_BYTES).expect("second artifact");
    let digest: [u8; 32] = Sha256::digest(KERNEL_BYTES).into();
    let verify = |path: &std::path::Path| {
        let mut file = fs::File::open(path).expect("open artifact");
        verify_digest_cache_for_test(&mut file, path, digest, KERNEL_BYTES.len() as u64)
    };
    assert!(!verify(&original).expect("first digest"));
    assert!(verify(&original).expect("cached digest"));
    assert!(!verify(&alias).expect("distinct path digest"));
    assert!(!verify(&second).expect("distinct path digest"));
    let mut wrong_digest_file = fs::File::open(&original).expect("wrong digest artifact");
    assert!(matches!(
        verify_digest_cache_for_test(
            &mut wrong_digest_file,
            &original,
            [0; 32],
            KERNEL_BYTES.len() as u64
        ),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::InvalidGuestDigest
        })
    ));

    let before = fs::metadata(&original).expect("original metadata");
    std::thread::sleep(Duration::from_millis(2));
    fs::write(&original, b"kernel imagx").expect("same-size mutation");
    fs::File::open(&original)
        .expect("mutated artifact")
        .set_times(fs::FileTimes::new().set_modified(before.modified().expect("original mtime")))
        .expect("restore mtime");
    let after = fs::metadata(&original).expect("mutated metadata");
    assert_eq!((before.dev(), before.ino(), before.len()), (after.dev(), after.ino(), after.len()));
    assert_eq!((before.mtime(), before.mtime_nsec()), (after.mtime(), after.mtime_nsec()));
    assert_ne!((before.ctime(), before.ctime_nsec()), (after.ctime(), after.ctime_nsec()));
    assert!(matches!(
        verify(&original),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::InvalidGuestDigest
        })
    ));
    fs::remove_file(&original).expect("remove original");
    fs::write(&original, KERNEL_BYTES).expect("replacement artifact");
    assert!(!verify(&original).expect("replacement inode digest"));
    assert!(verify(&original).expect("replacement cached digest"));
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
fn failed_template_capture_removes_unpublished_share() {
    use agents::microvm::backend::{
        SnapshotFallbackReason, macos_unpublished_share_cleanup_for_test,
        prepare_macos_template_storage_for_test,
    };

    let (root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("plan");
    let snapshot = root.path().join("template-cache");
    let share = snapshot.with_extension("share");
    let (pending, scratch) = prepare_macos_template_storage_for_test(&plan, root.path(), &snapshot)
        .expect("template storage");
    assert!(share.is_dir());
    assert_eq!(
        macos_unpublished_share_cleanup_for_test(&snapshot, true).expect("capture fallback"),
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::CaptureFailed)
    );
    assert!(!share.exists());
    drop(scratch);
    drop(pending);

    let (pending, scratch) = prepare_macos_template_storage_for_test(&plan, root.path(), &snapshot)
        .expect("second template storage");
    fs::create_dir(&snapshot).expect("published template");
    assert_eq!(
        macos_unpublished_share_cleanup_for_test(&snapshot, false).expect("published capture"),
        VmStartKind::ColdBoot
    );
    assert!(share.is_dir());
    drop(scratch);
    drop(pending);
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
fn restored_setup_survives_macos_backend_launch_preparation() {
    use agents::microvm::backend::{
        macos_snapshot_for_plan_for_test, macos_template_setup_kind_for_test,
        prepare_macos_launch_scratch_for_test,
    };

    const TEMPLATE_SCRATCH: &str = "scratch.raw";
    let (root, spec) = fixture();
    let template = root.path().join("template");
    fs::create_dir(&template).expect("template directory");
    let restored: Vec<u8> = (0..SCRATCH_BYTES.len()).map(|index| index as u8).collect();
    fs::write(template.join(TEMPLATE_SCRATCH), &restored).expect("template setup image");
    fs::set_permissions(template.join(TEMPLATE_SCRATCH), fs::Permissions::from_mode(0o600))
        .expect("private template setup image");
    let scratch = root.path().join("scratch");
    fs::write(&scratch, &restored).expect("restored setup image");
    let source_path = root.path().join("published.img");
    fs::write(&source_path, &restored).expect("published setup image");
    let source = fs::File::open(source_path).expect("open published setup image");
    let share = fs::File::open(root.path().join("share")).expect("open share");
    let plan = DevicePlan::from_spec_with_restored_source(&spec, &share, &source)
        .expect("restored setup plan");
    assert!(macos_snapshot_for_plan_for_test(&plan).expect("snapshot selection").is_none());
    assert_eq!(
        macos_template_setup_kind_for_test(&plan, &template).expect("matching setup"),
        VmStartKind::Restore
    );
    fs::write(&scratch, SCRATCH_BYTES).expect("fresh run scratch");
    prepare_macos_launch_scratch_for_test(&plan, &template).expect("launch preparation");
    assert_eq!(fs::read(&scratch).expect("launch disk"), restored);
    fs::write(&scratch, SCRATCH_BYTES).expect("mutate run disk");
    assert_eq!(fs::read(template.join(TEMPLATE_SCRATCH)).expect("template disk"), restored);
    fs::write(template.join(TEMPLATE_SCRATCH), SCRATCH_BYTES).expect("changed template setup");
    assert_eq!(
        macos_template_setup_kind_for_test(&plan, &template).expect("mismatched setup"),
        VmStartKind::ColdBootFallback(
            agents::microvm::backend::SnapshotFallbackReason::SetupDiskMismatch
        )
    );
    fs::write(template.join(TEMPLATE_SCRATCH), &restored).expect("restore template setup");
    assert_eq!(
        macos_template_setup_kind_for_test(&plan, &template).expect("checked setup"),
        VmStartKind::Restore
    );
    fs::write(template.join(TEMPLATE_SCRATCH), SCRATCH_BYTES)
        .expect("change template after setup check");
    fs::write(&scratch, &restored).expect("original restored scratch");
    assert_eq!(
        prepare_macos_launch_scratch_for_test(&plan, &template).expect("late template fallback"),
        VmStartKind::ColdBootFallback(
            agents::microvm::backend::SnapshotFallbackReason::SetupDiskMismatch
        )
    );
    assert_eq!(fs::read(&scratch).expect("fallback scratch"), restored);
    fs::write(&scratch, SCRATCH_BYTES).expect("fresh scratch");
    let fresh_plan = DevicePlan::from_spec(&spec).expect("fresh plan");
    assert_ne!(plan.snapshot_key(), fresh_plan.snapshot_key());
    prepare_macos_launch_scratch_for_test(&fresh_plan, &template).expect("fresh preparation");
    assert_eq!(fs::read(&scratch).expect("fresh launch disk"), SCRATCH_BYTES.to_vec());
}

#[cfg(target_os = "macos")]
#[test]
fn blank_scratch_source_is_preserved_across_macos_snapshot_restore() {
    use agents::microvm::backend::{
        SnapshotFallbackReason, macos_template_setup_kind_for_test,
        prepare_macos_launch_scratch_for_test,
    };

    const TEMPLATE_SCRATCH: &str = "scratch.raw";
    let (root, spec) = fixture();
    let blank = vec![0_u8; SCRATCH_BYTES.len()];
    let scratch = root.path().join("scratch");
    fs::write(&scratch, &blank).expect("blank scratch source");
    let plan = DevicePlan::from_spec(&spec).expect("blank plan");
    let template = root.path().join("template");
    fs::create_dir(&template).expect("template directory");
    fs::write(template.join(TEMPLATE_SCRATCH), &blank).expect("template image");
    fs::set_permissions(template.join(TEMPLATE_SCRATCH), fs::Permissions::from_mode(0o600))
        .expect("private template image");
    assert_eq!(
        macos_template_setup_kind_for_test(&plan, &template).expect("matching blank image"),
        VmStartKind::Restore
    );
    prepare_macos_launch_scratch_for_test(&plan, &template).expect("restore preparation");
    assert_eq!(fs::read(&scratch).expect("attached scratch"), blank);
    let mut different = blank;
    different[0] = MODIFIED_SCRATCH_BYTE;
    fs::write(template.join(TEMPLATE_SCRATCH), different).expect("change template image");
    assert_eq!(
        macos_template_setup_kind_for_test(&plan, &template).expect("different digest"),
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::BlankScratchDigestMismatch)
    );
}

#[test]
fn every_vm_launch_path_attaches_installed_layer() {
    const EXPECTED_LAUNCH_PATHS: usize = 4;
    const SESSION_LAUNCH_PATHS: usize = 2;
    const PREVIEW_LAUNCH_PATHS: usize = 1;
    const PROBE_LAUNCH_PATHS: usize = 1;
    let root = tempfile::tempdir().expect("root");
    let kernel = root.path().join("kernel");
    let base = root.path().join("base");
    let scratch = root.path().join("scratch");
    let share = root.path().join("share");
    let source = root.path().join("layer");
    fs::write(&kernel, KERNEL_BYTES).expect("kernel");
    fs::write(&base, BASE_BYTES).expect("base");
    fs::write(&scratch, SCRATCH_BYTES).expect("scratch");
    fs::write(&source, LAYER_BYTES).expect("layer");
    fs::create_dir(&share).expect("share");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let layer = InstalledGuestLayer {
        name: "codex".to_owned(),
        sha256: format!("{:x}", Sha256::digest(LAYER_BYTES)),
        bytes: LAYER_BYTES.len() as u64,
        nixpkgs_revision: None,
    };
    cache.install(layer.clone(), &source).expect("installed layer");
    let installed = cache
        .verified_layer(&layer.name, &layer.sha256, layer.bytes)
        .expect("verified layer")
        .expect("installed layer path");
    let artifacts = SessionArtifacts::new(
        SessionArtifactFiles {
            manifest: root.path().join("manifest"),
            manifest_bytes: KERNEL_BYTES.len() as u64,
            kernel,
            kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
            kernel_bytes: KERNEL_BYTES.len() as u64,
            base_disk: base,
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            base_disk_bytes: BASE_BYTES.len() as u64,
        },
        None,
        root.path().join("runtime"),
    )
    .expect("artifacts")
    .with_layers(vec![
        GuestLayerDisk::new(
            layer.name.clone(),
            installed.clone(),
            Sha256::digest(LAYER_BYTES).into(),
            layer.bytes,
        )
        .with_lease(Arc::new(cache.lease_object(&layer.sha256).expect("layer lease"))),
    ]);
    let held_share = fs::File::open(&share).expect("held share");
    let launch_paths = [
        ("interactive", Some(&held_share), false),
        ("daemon_worker", Some(&held_share), false),
        ("preview", Some(&held_share), true),
        ("linux_probe", None, false),
    ];
    let session_source = concat!(
        include_str!("../../src/microvm/session/artifacts.rs"),
        include_str!("../../src/microvm/session/egress.rs"),
        include_str!("../../src/microvm/session/events.rs"),
        include_str!("../../src/microvm/session/handle.rs"),
        include_str!("../../src/microvm/session/helpers.rs"),
        include_str!("../../src/microvm/session/mcp.rs"),
        include_str!("../../src/microvm/session/mod.rs"),
        include_str!("../../src/microvm/session/monitor.rs"),
        include_str!("../../src/microvm/session/native.rs"),
        include_str!("../../src/microvm/session/profile.rs"),
        include_str!("../../src/microvm/session/runner.rs"),
        include_str!("../../src/microvm/session/spec.rs"),
        include_str!("../../src/microvm/session/startup.rs"),
        include_str!("../../src/microvm/session/stop.rs"),
        include_str!("../../src/microvm/session/transport.rs"),
        include_str!("../../src/microvm/session/verify.rs"),
        include_str!("../../src/microvm/session/worker.rs")
    );
    let preview_source = include_str!("../../src/microvm/preview.rs");
    let runtime_source = include_str!("../../../workspace-runtime/src/agent_run_microvm.rs");
    let source_paths = [
        (session_source, SESSION_LAUNCH_PATHS),
        (preview_source, PREVIEW_LAUNCH_PATHS),
        (runtime_source, PROBE_LAUNCH_PATHS),
    ];
    let production_paths = source_paths
        .iter()
        .map(|(source, expected)| {
            let standard = source.matches(".device_plan(DevicePlanRequest {").count();
            let fresh = source.matches(".fresh_device_plan(").count();
            let actual = standard + fresh;
            assert_eq!(actual, *expected);
            if *source == session_source {
                assert_eq!(fresh, 1);
            }
            actual
        })
        .sum::<usize>();
    assert!(production_paths > 0);
    assert_eq!(production_paths, EXPECTED_LAUNCH_PATHS);
    assert_eq!(launch_paths.len(), production_paths);
    for (path, held, read_only) in launch_paths {
        let plan = artifacts
            .device_plan(DevicePlanRequest {
                session_id: MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
                architecture: arch(),
                scratch_disk: scratch.clone(),
                share: share.clone(),
                resources: GuestResources {
                    vcpus: MIN_VCPUS,
                    memory_bytes: MIN_MEMORY_BYTES,
                    scratch_bytes: SCRATCH_BYTES.len() as u64,
                },
                held_share: held,
                restored_source: None,
                fresh_scratch: None,
                read_only_share: read_only,
            })
            .expect(path);
        assert_eq!(plan.layer_files().len(), 1, "{path}");
        assert_eq!(
            plan.layer_digests(),
            &[<[u8; 32]>::from(Sha256::digest(LAYER_BYTES))],
            "{path}"
        );
        assert_eq!(plan.layer_sizes(), &[layer.bytes], "{path}");
        let layers: Vec<_> = plan
            .devices()
            .iter()
            .filter_map(|device| match device {
                Device::LayerDisk { path, read_only } => Some((path, read_only)),
                _ => None,
            })
            .collect();
        assert_eq!(layers, vec![(&installed, &true)], "{path}");
    }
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
const PREVIEW_TEST_TRANSFER_LIMIT: usize = 8 * 1024 * 1024;
const PREVIEW_TEST_EXCESS_BYTES: usize = 1024;
const PREVIEW_TEST_MAX_CONNECTIONS: usize = 16;
const PREVIEW_TEST_RESET_ATTEMPTS: usize = 32;
const PREVIEW_TEST_HANGUP_BOUND: Duration = Duration::from_millis(150);
const PREVIEW_TEST_ADMISSION_SETTLE: Duration = Duration::from_millis(20);
const PREVIEW_TEST_ADMISSION_MARKER: u8 = b'a';
const PREVIEW_TEST_RESPONSE_HEAD_BYTES: usize = 4096;
const PREVIEW_TEST_STOP_TIMEOUT: Duration = Duration::from_secs(1);
const PREVIEW_TEST_WRITE_CHUNK: usize = 16 * 1024;
const PREVIEW_TEST_OVERSIZED_HEAD_STATUS: u16 = 431;
const PREVIEW_TEST_OVERSIZED_HEAD_BYTES: usize = 64 * 1024;
const PREVIEW_TEST_REQUEST_HEAD_BYTES: usize = 1024;
const PREVIEW_TEST_INTERIM_STATUS: u16 = 100;
const PREVIEW_TEST_EARLY_HINTS_STATUS: u16 = 103;
const PREVIEW_TEST_CHUNKED_BODY: &[u8] = b"4\r\nWiki\r\n0\r\nX-Preview: yes\r\n\r\n";
const PREVIEW_TEST_EXPECT_BODY: &[u8] = b"data";
const PREVIEW_TEST_DELAYED_BODY: Duration = Duration::from_millis(300);
const PREVIEW_TEST_IDLE_POLL_INTERVAL: Duration = Duration::from_millis(10);
const PREVIEW_TEST_IDLE_HANGUP_GRACE: Duration = Duration::from_millis(200);
const PREVIEW_TEST_DISCONNECT_BOUND: Duration = Duration::from_secs(2);
const PREVIEW_TEST_LIVE_EVENT_DELAY: Duration = Duration::from_millis(1500);
const PREVIEW_TEST_GUEST_PORT: u16 = 3000;
const PREVIEW_TEST_OK_STATUS: u16 = 200;
const PREVIEW_TEST_CAPACITY_RESPONSE: &[u8] =
    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
static PREVIEW_TEST_RESET_LINGER: libc::linger = libc::linger { l_onoff: 1, l_linger: 0 };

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
fn macos_stages_scratch_in_the_source_directory() {
    let (_root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("validated plan");
    let source_paths: Vec<_> = plan
        .devices()
        .iter()
        .filter_map(|device| match device {
            Device::ScratchDisk { path, .. } => Some(path.as_path()),
            _ => None,
        })
        .collect();
    assert_eq!(source_paths.len(), 1);
    let source = source_paths[0];
    let (artifacts, scratch_stage, devices) =
        agents::microvm::backend::stage_macos_artifacts_for_test(&plan).expect("staged plan");
    let staged_paths: Vec<_> = devices
        .iter()
        .filter_map(|device| match device {
            Device::ScratchDisk { path, .. } => Some(path.as_path()),
            _ => None,
        })
        .collect();
    assert_eq!(staged_paths.len(), 1);
    let staged = staged_paths[0];
    assert_eq!(scratch_stage.path().parent(), source.parent());
    assert_eq!(
        scratch_stage.path().file_name(),
        Some(std::ffi::OsStr::new(agents::microvm::overlay::STAGED_SCRATCH_DIRECTORY_NAME))
    );
    assert_eq!(staged.parent(), Some(scratch_stage.path()));
    assert_eq!(
        fs::metadata(staged).expect("staged metadata").dev(),
        fs::metadata(source).expect("source metadata").dev()
    );
    assert_ne!(artifacts.path(), scratch_stage.path());
    agents::microvm::backend::release_macos_staged_scratch_for_test(&scratch_stage)
        .expect("release staged scratch");
    let stage_path = scratch_stage.path().to_path_buf();
    drop(scratch_stage);
    assert!(!stage_path.exists());
    assert!(!staged.exists());
    assert!(source.is_file());
}

#[test]
fn guest_boot_contract_matches_native_device_plan() {
    let (_root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("device plan");
    let share_tags: Vec<_> = plan
        .devices()
        .iter()
        .filter_map(|device| match device {
            Device::Share { guest_tag, .. } => Some(*guest_tag),
            _ => None,
        })
        .collect();
    let relay_ports: Vec<_> = plan
        .devices()
        .iter()
        .filter_map(|device| match device {
            Device::Vsock { relay_port, .. } => Some(*relay_port),
            _ => None,
        })
        .collect();
    assert_eq!(share_tags, vec![SHARE_TAG]);
    assert_eq!(relay_ports, vec![RELAY_PORT]);

    let image = include_str!("../../../../nix/agent-guest-image.nix");
    let task_service = include_str!("../../../../nix/guest-task-service.c");
    assert!(image.contains(&format!("mount -t virtiofs {SHARE_TAG} /worktree")));
    assert!(image.contains("exec ${busybox}/sbin/init"));
    assert!(task_service.lines().any(|line| line == format!("#define TASK_PORT {RELAY_PORT}")));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_boot_console_keeps_only_typed_allowlisted_tail_events() {
    use agents::microvm::backend::macos_guest_boot_events_for_test;

    let secret = "token=/private/secret";
    let console = format!(
        "gitvane-init: proc\n{secret}\ngitvane-init: worktree-virtiofs\n\
         gitvane-service: task start\ngitvane-service: task failure 9 {secret}\n\
         gitvane-service: task listening\n"
    );
    let events = macos_guest_boot_events_for_test(console.as_bytes());
    assert_eq!(
        events,
        vec![
            GuestBootEvent::Init(GuestBootStage::Proc),
            GuestBootEvent::Init(GuestBootStage::WorktreeVirtiofs),
            GuestBootEvent::TaskStarted,
            GuestBootEvent::TaskFailed,
            GuestBootEvent::TaskListening,
        ]
    );
    assert!(!format!("{events:?}").contains(secret));
    assert!(macos_guest_boot_events_for_test(secret.as_bytes()).is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_boot_console_reports_egress_failure_and_unrecognised_stage() {
    use agents::microvm::backend::macos_guest_boot_events_for_test;

    let events = macos_guest_boot_events_for_test(
        b"gitvane-init: egress-certificate\ngitvane-init: failed at egress-certificate (exit 9)\ngitvane-init: new-stage\n",
    );
    assert_eq!(
        events,
        vec![
            GuestBootEvent::Init(GuestBootStage::EgressCertificate),
            GuestBootEvent::InitFailed { stage: GuestBootStage::EgressCertificate, exit_code: 9 },
            GuestBootEvent::InitUnrecognised,
        ]
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_boot_console_maps_every_guest_init_stage() {
    use agents::microvm::backend::macos_guest_boot_events_for_test;

    let image = include_str!("../../../../nix/agent-guest-image.nix");
    let init = image
        .split_once("init = pkgs.writeScript \"gitvane-guest-init\"")
        .expect("guest init definition")
        .1
        .split_once("  '';\n")
        .expect("guest init boundary")
        .0;
    let stages: Vec<_> =
        init.lines().filter_map(|line| line.trim().strip_prefix("step ")).collect();
    assert!(stages.len() >= 12);
    assert_eq!(stages.len(), stages.iter().collect::<std::collections::HashSet<_>>().len());
    for stage in stages {
        let console = format!("gitvane-init: {stage}\n");
        let events = macos_guest_boot_events_for_test(console.as_bytes());
        assert!(matches!(events.as_slice(), [GuestBootEvent::Init(_)]), "{stage}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_capture_failure_retries_per_snapshot_key() {
    use agents::microvm::backend::{
        SnapshotFallbackReason, VmStartKind, macos_template_failure_cache_for_test,
    };

    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    let (builds, first, repeated, other) =
        macos_template_failure_cache_for_test(&session_id, "failed-digest", "changed-digest")
            .expect("typed cache decisions");
    assert_eq!(builds, 2);
    assert_eq!(first, VmStartKind::ColdBootFallback(SnapshotFallbackReason::CaptureFailed));
    assert_eq!(repeated, VmStartKind::ColdBootFallback(SnapshotFallbackReason::CaptureFailed));
    assert_eq!(other, VmStartKind::ColdBoot);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_cached_capture_failure_observes_published_template() {
    use agents::microvm::backend::{
        SnapshotFallbackReason, macos_template_publication_lock_for_test,
        macos_template_published_after_failure_for_test,
    };

    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    let (builds, first, second) =
        macos_template_published_after_failure_for_test(&session_id).expect("published template");
    assert_eq!(builds, 2);
    assert_eq!(first, VmStartKind::ColdBootFallback(SnapshotFallbackReason::CaptureFailed));
    assert_eq!(second, VmStartKind::Restore);
    assert!(macos_template_publication_lock_for_test(&session_id).expect("publication lock"));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_error_state_can_be_released_before_cold_fallback() {
    use agents::microvm::backend::{
        macos_error_state_lifecycle_for_test, macos_vm_terminal_for_test,
    };
    use objc2_virtualization::VZVirtualMachineState;

    assert!(macos_vm_terminal_for_test(VZVirtualMachineState::Stopped));
    assert!(macos_vm_terminal_for_test(VZVirtualMachineState::Error));
    assert!(!macos_vm_terminal_for_test(VZVirtualMachineState::Running));
    assert!(!macos_vm_terminal_for_test(VZVirtualMachineState::Paused));
    let (_root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("device plan");
    let (stopped, active, scratch_released, destroyed) =
        macos_error_state_lifecycle_for_test(&plan).expect("Error state lifecycle");
    assert_eq!(stopped, GuestExit::Lost);
    assert!(!active);
    assert!(scratch_released);
    assert!(destroyed);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_restore_fallback_releases_scratch_before_restage() {
    use agents::microvm::backend::{
        release_macos_staged_scratch_for_restage_for_test,
        restage_macos_after_failed_restore_for_test, stage_macos_artifacts_for_test,
    };
    use agents::microvm::overlay::StagedScratch;

    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/microvm/macos.rs"));
    let fallback = source
        .split_once("match actor.restore(&snapshot.join(TEMPLATE_STATE), plan)? {")
        .expect("restore branch")
        .1
        .split_once("let (replacement, _)")
        .expect("replacement boundary")
        .0;
    let stopped = fallback.find("actor.stop(Duration::ZERO)?").expect("stopped actor");
    let destroyed = fallback.find("actor.destroy_stopped_machine()?").expect("destroyed actor");
    let restaged = fallback
        .find("restage_after_failed_restore(plan, &mut actor.staged_scratch)?")
        .expect("cold fallback restage");
    assert!(stopped < destroyed && destroyed < restaged);
    let root = TempDir::new().expect("scratch root");
    let scratch_path = root.path().join("scratch.raw");
    let scratch = fs::File::create(&scratch_path).expect("scratch file");
    let mut staged = Some(StagedScratch::create(&scratch_path, &scratch).expect("initial stage"));
    assert!(matches!(
        StagedScratch::create(&scratch_path, &scratch),
        Err(Error::MicroVmFailed { stage: MicroVmStage::Mount, .. })
    ));
    release_macos_staged_scratch_for_restage_for_test(&mut staged, &session_id)
        .expect("release for cold fallback");
    assert!(staged.is_none());
    let restaged = StagedScratch::create(&scratch_path, &scratch).expect("cold fallback stage");
    drop(restaged);
    assert!(!root.path().join(agents::microvm::overlay::STAGED_SCRATCH_DIRECTORY_NAME).exists());

    let (root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("pinned scratch plan");
    let (_, first_stage, _) = stage_macos_artifacts_for_test(&plan).expect("initial VM stage");
    let scratch_path = root.path().join("scratch");
    let source_bytes = fs::read(&scratch_path).expect("original scratch bytes");
    assert_eq!(source_bytes, SCRATCH_BYTES);
    fs::write(&scratch_path, CHANGED_SCRATCH_BYTES).expect("failed restore changed scratch");
    assert_ne!(fs::read(&scratch_path).expect("changed scratch bytes"), source_bytes);
    let mut staged = Some(first_stage);
    let (_, restaged, _) =
        restage_macos_after_failed_restore_for_test(&plan, &mut staged).expect("atomic restage");
    assert!(staged.is_none());
    assert_eq!(fs::read(&scratch_path).expect("cold boot scratch bytes"), source_bytes);
    drop(restaged);

    plan.scratch_source().write_at(CHANGED_SCRATCH_BYTES, 0).expect("corrupt pinned source");
    let (_, staged_scratch, _) = stage_macos_artifacts_for_test(&plan).expect("invalid pin stage");
    let mut staged = Some(staged_scratch);
    assert!(matches!(
        restage_macos_after_failed_restore_for_test(&plan, &mut staged),
        Err(Error::MicroVmFailed { stage: MicroVmStage::Boot, .. })
    ));
    assert!(staged.is_none());
    assert!(!root.path().join(agents::microvm::overlay::STAGED_SCRATCH_DIRECTORY_NAME).exists());
    fs::write(&scratch_path, CHANGED_SCRATCH_BYTES).expect("change scratch again");
    let (_, staged_scratch, _) = stage_macos_artifacts_for_test(&plan).expect("failure stage");
    let mut staged = Some(staged_scratch);
    assert!(matches!(
        restage_macos_after_failed_restore_for_test(&plan, &mut staged),
        Err(Error::MicroVmFailed { stage: MicroVmStage::Boot, .. })
    ));
    assert!(staged.is_none());
    assert!(!root.path().join(agents::microvm::overlay::STAGED_SCRATCH_DIRECTORY_NAME).exists());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_template_cleanup_failures_are_capture_fallbacks() {
    use agents::microvm::backend::{
        SnapshotFallbackReason, macos_template_cleanup_failure_for_test,
    };
    use agents::microvm::overlay::{STAGED_SCRATCH_FILE_NAME, StagedScratch};

    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/microvm/macos.rs"));
    let ensure = source
        .split_once("fn ensure_template(")
        .expect("template production path")
        .1
        .split_once("\n    fn operate(")
        .expect("template production boundary")
        .0;
    assert_eq!(ensure.matches("return capture_cleanup_failure(").count(), 2);
    let destroyed = ensure
        .find("actor.stop(Duration::ZERO).and_then(|_| actor.destroy_stopped_machine())")
        .expect("template VM destroyed after stop");
    let finalized = ensure.find("finalize_template_capture(").expect("capture finalized");
    assert!(destroyed < finalized);
    assert_eq!(
        macos_template_cleanup_failure_for_test(
            &session_id,
            Error::MicroVmFailed {
                stage: MicroVmStage::Stop,
                session_id: session_id.clone(),
                cause: None,
            },
            MicroVmStage::Stop,
        )
        .expect("stop fallback"),
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::CaptureFailed)
    );
    let root = TempDir::new().expect("scratch root");
    let scratch_path = root.path().join("scratch.raw");
    let scratch = fs::File::create(&scratch_path).expect("scratch file");
    let staged = StagedScratch::create(&scratch_path, &scratch).expect("staged scratch");
    fs::remove_file(staged.path().join(STAGED_SCRATCH_FILE_NAME)).expect("removed stage link");
    let release_error = staged.release().expect_err("release failure");
    assert!(matches!(
        &release_error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree,
        }
    ));
    assert_eq!(
        macos_template_cleanup_failure_for_test(&session_id, release_error, MicroVmStage::Mount)
            .expect("release fallback"),
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::CaptureFailed)
    );
    assert!(
        macos_template_cleanup_failure_for_test(
            &session_id,
            Error::MicroVmFailed {
                stage: MicroVmStage::Boot,
                session_id: session_id.clone(),
                cause: None,
            },
            MicroVmStage::Stop,
        )
        .is_err()
    );
    assert!(
        macos_template_cleanup_failure_for_test(
            &session_id,
            Error::MicroVmRefused {
                stage: MicroVmStage::Mount,
                reason: MicroVmRefusal::InsufficientIsolation,
            },
            MicroVmStage::Mount,
        )
        .is_err()
    );
    assert!(
        macos_template_cleanup_failure_for_test(
            &session_id,
            Error::MicroVmRefused {
                stage: MicroVmStage::Mount,
                reason: MicroVmRefusal::UnsafeWorktree,
            },
            MicroVmStage::Stop,
        )
        .is_err()
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_saved_state_absent_or_invalid_uses_keyed_cold_fallback() {
    use agents::microvm::backend::{
        SnapshotFallbackReason, VmStartKind, macos_template_saved_state_cache_for_test,
    };

    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    for invalid_file in [false, true] {
        let (builds, first, repeated, other, published) =
            macos_template_saved_state_cache_for_test(
                &session_id,
                "failed-state",
                "changed-state",
                invalid_file,
            )
            .expect("saved state fallback");
        assert_eq!(builds, 2);
        assert_eq!(first, VmStartKind::ColdBootFallback(SnapshotFallbackReason::CaptureFailed));
        assert_eq!(repeated, VmStartKind::ColdBootFallback(SnapshotFallbackReason::CaptureFailed));
        assert_eq!(other, VmStartKind::ColdBoot);
        assert!(!published);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_same_key_template_captures_are_serialized() {
    use agents::microvm::backend::macos_template_capture_concurrency_for_test;

    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    assert_eq!(
        macos_template_capture_concurrency_for_test(&session_id).expect("capture attempts"),
        1
    );
    let source = include_str!("../../src/microvm/macos.rs");
    let start = source
        .split_once("fn start_with_mode(")
        .expect("production start")
        .1
        .split_once("fn build(")
        .expect("production start boundary")
        .0;
    assert!(start.contains("let template = template_with_cache("));
    assert!(start.contains("template_failures(),"));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_entitlement_requires_true_value() {
    use agents::microvm::backend::{
        macos_signed_virtualization_entitlement_enabled_for_test,
        macos_virtualization_entitlement_enabled_for_test,
    };

    let xml_true = br#"<plist version="1.0"><dict><key>com.apple.security.virtualization</key><true/></dict></plist>"#;
    let xml_spaced_true = br#"<plist version="1.0"><dict><key>com.apple.security.virtualization</key><true /></dict></plist>"#;
    assert!(macos_virtualization_entitlement_enabled_for_test(xml_true));
    assert!(macos_virtualization_entitlement_enabled_for_test(xml_spaced_true));
    assert!(!macos_virtualization_entitlement_enabled_for_test(
        br#"<plist version="1.0"><dict><key>com.apple.security.virtualization</key><false/></dict></plist>"#
    ));
    assert!(!macos_virtualization_entitlement_enabled_for_test(
        br#"<plist version="1.0"><dict><key>other</key><true/></dict></plist>"#
    ));
    assert!(!macos_virtualization_entitlement_enabled_for_test(
        br#"<plist version="1.0"><dict><key>other</key><dict><key>com.apple.security.virtualization</key><true/></dict></dict></plist>"#
    ));
    assert!(!macos_virtualization_entitlement_enabled_for_test(
        br#"<plist version="1.0"><dict><!-- <key>com.apple.security.virtualization</key><true/> --><key>other</key><true/></dict></plist>"#
    ));
    assert!(macos_virtualization_entitlement_enabled_for_test(include_bytes!(
        "../../../../tools/benchmarks/microvm/records/macos-vz-2026-10-21-signed-entitlements.stdout"
    )));
    let signed_output = include_bytes!(
        "../../../../tools/benchmarks/microvm/records/macos-vz-2026-10-21-signed-entitlements.stdout"
    );
    assert!(macos_signed_virtualization_entitlement_enabled_for_test(true, true, signed_output));
    assert!(!macos_signed_virtualization_entitlement_enabled_for_test(false, true, signed_output));
    assert!(!macos_signed_virtualization_entitlement_enabled_for_test(true, false, signed_output));
    assert!(!macos_virtualization_entitlement_enabled_for_test(
        b"[Dict]\n[Key] com.apple.security.virtualization\n[Value]\n[Bool] false\n"
    ));
    assert!(!macos_virtualization_entitlement_enabled_for_test(
        b"[Dict]\n[Key] other\n[Value]\n[Bool] true\n"
    ));
    assert!(!macos_virtualization_entitlement_enabled_for_test(
        b"[Dict]\n\t[Key] other\n\t[Value]\n\t\t[Dict]\n\t\t\t[Key] com.apple.security.virtualization\n\t\t\t[Value]\n\t\t\t\t[Bool] true\n"
    ));
    assert!(!macos_virtualization_entitlement_enabled_for_test(
        b"[Dict]\n#\t[Key] com.apple.security.virtualization\n\t[Value]\n\t\t[Bool] true\n"
    ));
    assert!(!macos_virtualization_entitlement_enabled_for_test(
        b"[Dict]\n\t[Key] com.apple.security.virtualization\n\t[Value]\n\t\t[Bool] true\n\t[Key] com.apple.security.virtualization\n\t[Value]\n\t\t[Bool] false\n"
    ));
    let source = include_str!("../../src/microvm/macos.rs");
    assert!(source.contains("const SYSCTL_PATH: &str = \"/usr/sbin/sysctl\""));
    assert!(source.contains("const CODESIGN_PATH: &str = \"/usr/bin/codesign\""));
    assert!(source.contains("Command::new(SYSCTL_PATH)"));
    assert!(source.contains("Command::new(CODESIGN_PATH)"));
    assert!(source.contains(".args([\"--verify\", \"--strict\"])"));
    assert!(
        source.contains("verification.status.success(),\n        entitlement.status.success(),")
    );
    let live_guest = include_str!("../../../../tools/benchmarks/microvm/live_guest.rs");
    let preflight = live_guest.find("check_macos_virtualization_entitlement()").expect("preflight");
    let scratch = live_guest.find("ScratchLayer::create(").expect("scratch create");
    assert!(preflight < scratch);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_configuration_error_captures_bounded_debug_detail() {
    use agents::microvm::backend::macos_vz_error_detail_for_test;

    let source = include_str!("../../src/microvm/macos.rs");
    let configure = source
        .split_once("unsafe { config.validateWithError() }")
        .expect("configuration validation")
        .1
        .split_once("let (console_input, console_output)")
        .expect("configuration boundary")
        .0;
    assert!(configure.contains("detail: vz_error_detail(&error)"));
    assert_eq!(
        macos_vz_error_detail_for_test("invalid\n device\u{0} configuration"),
        Some("invalid device configuration".to_owned())
    );
    assert_eq!(macos_vz_error_detail_for_test("\n\u{0}"), None);
    assert_eq!(macos_vz_error_detail_for_test(&"x".repeat(300)).expect("bounded").len(), 256);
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

#[cfg(target_os = "macos")]
#[test]
fn macos_boot_trace_bounds_repeated_guest_events() {
    use agents::microvm::backend::macos_boot_trace_for_test;

    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    let chunks = vec![b"gitvane-service: task start\n".as_slice(); 2049];
    let trace = macos_boot_trace_for_test(&session_id, &chunks).expect("bounded trace");
    assert_eq!(trace.events.len(), 2048);
    assert!(trace.truncated);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_guest_ready_failure_distinguishes_stop_state_and_timeout() {
    use agents::microvm::backend::macos_guest_ready_failure_for_test;

    let ready = b"gitvane-service: task listening\n";
    let pending = b"gitvane-service: task start\n";
    assert_eq!(
        macos_guest_ready_failure_for_test(ready, true, false, false),
        Some(MicroVmFailureCause::VmStopped { console_tail: vec![GuestBootEvent::TaskListening] })
    );
    assert_eq!(
        macos_guest_ready_failure_for_test(ready, false, true, false),
        Some(MicroVmFailureCause::VmStateError {
            console_tail: vec![GuestBootEvent::TaskListening],
        })
    );
    assert_eq!(
        macos_guest_ready_failure_for_test(pending, false, false, true),
        Some(MicroVmFailureCause::GuestReadyTimeout {
            console_tail: vec![GuestBootEvent::TaskStarted],
        })
    );
    assert_eq!(macos_guest_ready_failure_for_test(ready, false, false, true), None);
    assert_eq!(macos_guest_ready_failure_for_test(pending, false, false, false), None);
    assert_ne!(
        macos_guest_ready_failure_for_test(ready, true, false, false),
        macos_guest_ready_failure_for_test(ready, false, false, false)
    );
}

#[test]
fn guest_image_installs_init_applet_and_reports_task_service_lifecycle() {
    let image = include_str!("../../../../nix/agent-guest-image.nix");
    assert!(image.contains("busybox = pkgs.busybox.override {"));
    assert!(image.contains("CONFIG_INIT y"));
    assert!(image.contains("CONFIG_FEATURE_USE_INITTAB y"));
    assert!(image.contains("test -x root${busybox}/sbin/init"));
    assert!(image.contains("cmp root/etc/inittab extracted-inittab"));
    assert!(image.contains("::once:/etc/gitvane/start-service task /bin/gitvane-task-service"));
    assert!(image.contains("gitvane-service: %s start"));
    assert!(image.contains("gitvane-service: %s failure %s"));
}

#[test]
fn guest_image_enables_mount_namespaces_for_setup_overlay() {
    let image = include_str!("../../../../nix/agent-guest-image.nix");
    let service = include_str!("../../../../nix/guest-task-service.c");
    assert!(service.contains("unshare(CLONE_NEWNS)"));
    assert!(image.lines().any(|line| line.trim() == "CONFIG_NAMESPACES=y"));
    assert!(image.contains("for fragment in ${kernelCommonConfig} ${kernelArchConfig}; do"));
    assert!(image.contains("grep -Fqx \"$option\" ${kernel.configfile}"));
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
fn wrong_architecture_is_refused() {
    let (root, spec) = fixture();
    let wrong = match arch() {
        GuestArchitecture::Aarch64 => GuestArchitecture::X86_64,
        GuestArchitecture::X86_64 => GuestArchitecture::Aarch64,
    };
    let kernel = root.path().join("kernel");
    let digest: [u8; 32] = Sha256::digest(KERNEL_BYTES).into();
    let changed = BackendSpec::new(
        spec.session_id().clone(),
        wrong,
        GuestArtifacts {
            kernel,
            kernel_sha256: digest,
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
        DevicePlan::from_spec(&changed).err().expect("wrong arch"),
        MicroVmStage::Preflight,
        MicroVmRefusal::WrongArchitecture,
    );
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

#[test]
fn missing_artifacts_and_share_are_typed_refusals() {
    let (root, spec) = fixture();
    let cases = [
        ("kernel", MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest),
        ("base", MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest),
        ("scratch", MicroVmStage::Mount, MicroVmRefusal::DiskLimit),
        ("share", MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree),
    ];
    let mut tested = 0;
    for (missing, stage, reason) in cases {
        let changed = BackendSpec::new(
            spec.session_id().clone(),
            arch(),
            GuestArtifacts {
                kernel: root.path().join(if missing == "kernel" { "missing" } else { "kernel" }),
                kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
                kernel_bytes: KERNEL_BYTES.len() as u64,
                base_disk: root.path().join(if missing == "base" { "missing" } else { "base" }),
                base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
                base_disk_bytes: BASE_BYTES.len() as u64,
                scratch_disk: root.path().join(if missing == "scratch" {
                    "missing"
                } else {
                    "scratch"
                }),
            },
            root.path().join(if missing == "share" { "missing" } else { "share" }),
            GuestResources {
                vcpus: MIN_VCPUS,
                memory_bytes: MIN_MEMORY_BYTES,
                scratch_bytes: SCRATCH_BYTES.len() as u64,
            },
        )
        .expect("spec");
        refusal(DevicePlan::from_spec(&changed).err().expect("missing"), stage, reason);
        tested += 1;
    }
    assert!(tested >= 1);
}

#[test]
fn base_digest_and_scratch_size_are_checked() {
    let (root, spec) = fixture();
    std::fs::write(root.path().join("base"), b"tampered").expect("tamper base");
    refusal(
        DevicePlan::from_spec(&spec).err().expect("base digest"),
        MicroVmStage::Artifact,
        MicroVmRefusal::InvalidGuestDigest,
    );
    std::fs::write(root.path().join("base"), BASE_BYTES).expect("restore base");
    std::fs::write(root.path().join("scratch"), b"oversized scratch").expect("resize scratch");
    refusal(
        DevicePlan::from_spec(&spec).err().expect("scratch size"),
        MicroVmStage::Mount,
        MicroVmRefusal::DiskLimit,
    );
    let over_limit = BackendSpec::new(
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
        root.path().join("share"),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: MAX_GUEST_DISK_BYTES + 1,
        },
    );
    refusal(
        over_limit.err().expect("scratch bound"),
        MicroVmStage::Preflight,
        MicroVmRefusal::DiskLimit,
    );
}

#[test]
fn cpu_and_memory_bounds_are_refused() {
    let (root, spec) = fixture();
    let cases = [
        (MIN_VCPUS - 1, MIN_MEMORY_BYTES),
        (MAX_VCPUS + 1, MIN_MEMORY_BYTES),
        (MIN_VCPUS, MIN_MEMORY_BYTES - 1),
        (MIN_VCPUS, MAX_MEMORY_BYTES + 1),
    ];
    let mut tested = 0;
    for (vcpus, memory) in cases {
        tested += 1;
        let result = BackendSpec::new(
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
            root.path().join("share"),
            GuestResources {
                vcpus,
                memory_bytes: memory,
                scratch_bytes: SCRATCH_BYTES.len() as u64,
            },
        );
        refusal(result.err().expect("bounds"), MicroVmStage::Preflight, MicroVmRefusal::DiskLimit);
    }
    assert!(tested >= 1);
}

struct FakeDriver {
    outcome: Mutex<Option<GuestExit>>,
}

#[test]
fn driver_start_timing_distinguishes_cold_boot_and_restore() {
    for kind in [VmStartKind::ColdBoot, VmStartKind::Restore] {
        let handle = BackendHandle::from_timed_driver(
            Box::new(FakeDriver { outcome: Mutex::new(None) }),
            VmStartTiming { kind: kind.clone(), elapsed: TIMING_SAMPLE },
        );
        assert_eq!(handle.start_timing(), Some(VmStartTiming { kind, elapsed: TIMING_SAMPLE }));
    }
}

impl BackendDriver for FakeDriver {
    fn probe_liveness(&self) -> shared_errors::Result<bool> {
        Ok(self.outcome.lock().expect("lock").is_none())
    }

    fn stop(&self, _grace: Duration) -> shared_errors::Result<GuestExit> {
        let mut outcome = self.outcome.lock().expect("lock");
        let exit = GuestExit::Code { code: 0 };
        *outcome = Some(exit.clone());
        Ok(exit)
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async move {
            let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned())?;
            let outcome = self.outcome.lock().expect("lock").clone();
            outcome.ok_or(Error::MicroVmFailed {
                stage: MicroVmStage::Stop,
                session_id,
                cause: None,
            })
        })
    }

    fn connect_vsock(&self, _port: u32) -> shared_errors::Result<Box<dyn VmStream>> {
        Ok(Box::new(Cursor::new(Vec::new())))
    }
}

#[tokio::test]
async fn handle_is_send_static_and_fake_stop_wait_round_trips() {
    fn assert_send_static<T: Send + 'static>() {}
    assert_send_static::<BackendHandle>();
    let handle = BackendHandle::from_driver(Box::new(FakeDriver { outcome: Mutex::new(None) }));
    assert_eq!(handle.stop(Duration::from_secs(1)).expect("stop"), GuestExit::Code { code: 0 });
    assert_eq!(handle.wait().await.expect("wait"), GuestExit::Code { code: 0 });
    let _: Box<dyn VmStream> = handle.connect_vsock(RELAY_PORT).expect("stream");
    let _: Box<dyn VmStream> = handle.connect_vsock(EGRESS_PORT).expect("egress stream");
    let _: Box<dyn VmStream> = handle.connect_vsock(PREVIEW_PORT).expect("preview stream");
    refusal(
        handle.connect_vsock(RELAY_PORT + 1).err().expect("unapproved port"),
        MicroVmStage::Stream,
        MicroVmRefusal::InvalidGuestProtocol,
    );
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

struct PreviewExpectContinueDriver {
    body: Arc<Mutex<Vec<u8>>>,
}

impl BackendDriver for PreviewExpectContinueDriver {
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
            assert!(head.starts_with("POST /expect HTTP/1.1\r\n"));
            assert!(head.contains("Expect: 100-continue\r\n"));
            guest.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").expect("continue response");
            let mut received = vec![0; PREVIEW_TEST_EXPECT_BODY.len()];
            guest.read_exact(&mut received).expect("upload body");
            *body.lock().expect("body") = received;
            guest
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .expect("final response");
        });
        Ok(Box::new(host))
    }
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
    unavailable: Arc<AtomicBool>,
    fail_write: Arc<AtomicBool>,
    fail_response: Arc<AtomicBool>,
    guests: Arc<Mutex<Vec<std::os::unix::net::UnixStream>>>,
    attempts: Arc<AtomicUsize>,
}

struct PreviewDelayedHeadDriver {
    guests: Arc<Mutex<Vec<std::os::unix::net::UnixStream>>>,
    replacement_ready: Arc<AtomicBool>,
    release_replacement: Arc<AtomicBool>,
    replacement_finished: Arc<AtomicBool>,
}

struct PreviewGate {
    open: Mutex<bool>,
    changed: std::sync::Condvar,
}

impl PreviewGate {
    fn new() -> Self {
        Self { open: Mutex::new(false), changed: std::sync::Condvar::new() }
    }

    fn release(&self) {
        *self.open.lock().expect("gate state") = true;
        self.changed.notify_all();
    }

    fn wait(&self) {
        let mut open = self.open.lock().expect("gate state");
        while !*open {
            open = self.changed.wait(open).expect("gate wait");
        }
    }
}

struct PreviewHeldReplacementDriver {
    guests: Arc<Mutex<Vec<std::os::unix::net::UnixStream>>>,
    held: Mutex<std::sync::mpsc::Sender<()>>,
    first_gate: Arc<PreviewGate>,
    second_gate: Arc<PreviewGate>,
}

impl BackendDriver for PreviewHeldReplacementDriver {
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
        let guests = Arc::clone(&self.guests);
        let held = self.held.lock().expect("held sender").clone();
        let first_gate = Arc::clone(&self.first_gate);
        let second_gate = Arc::clone(&self.second_gate);
        std::thread::spawn(move || {
            let head = preview_guest_head(&mut guest);
            let first_replacement = head.starts_with("GET /replacement-first ");
            if first_replacement {
                held.send(()).expect("first replacement held");
                first_gate.wait();
            } else if head.starts_with("GET /replacement-second ") {
                held.send(()).expect("second replacement held");
                second_gate.wait();
            } else {
                guests.lock().expect("guest streams").push(guest.try_clone().expect("guest clone"));
            }
            guest
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .expect("stream response head");
            if first_replacement {
                guest.write_all(&[PREVIEW_TEST_ADMISSION_MARKER]).expect("admission marker");
            }
            let mut byte = [0];
            while guest.read(&mut byte).is_ok_and(|read| read > 0) {}
        });
        Ok(Box::new(host))
    }
}

struct PreviewPendingHeadDriver {
    pending: Arc<AtomicUsize>,
    release: Arc<AtomicBool>,
}

impl BackendDriver for PreviewPendingHeadDriver {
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
        let pending = Arc::clone(&self.pending);
        let release = Arc::clone(&self.release);
        std::thread::spawn(move || {
            let head = preview_guest_head(&mut guest);
            if head.starts_with("GET /pending ") {
                pending.fetch_add(1, Ordering::AcqRel);
                let deadline = std::time::Instant::now() + PREVIEW_TEST_DISCONNECT_BOUND;
                while !release.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                    std::thread::sleep(PREVIEW_TEST_IDLE_POLL_INTERVAL);
                }
                return;
            }
            guest
                .write_all(
                    b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
                )
                .expect("guest response heads");
        });
        Ok(Box::new(host))
    }
}

impl BackendDriver for PreviewDelayedHeadDriver {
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
        let guests = Arc::clone(&self.guests);
        let replacement_ready = Arc::clone(&self.replacement_ready);
        let release_replacement = Arc::clone(&self.release_replacement);
        let replacement_finished = Arc::clone(&self.replacement_finished);
        std::thread::spawn(move || {
            let head = preview_guest_head(&mut guest);
            let replacement = head.starts_with("GET /replacement ");
            if replacement {
                replacement_ready.store(true, Ordering::Release);
                let deadline = std::time::Instant::now() + PREVIEW_TEST_DISCONNECT_BOUND;
                while !release_replacement.load(Ordering::Acquire)
                    && std::time::Instant::now() < deadline
                {
                    std::thread::sleep(PREVIEW_TEST_IDLE_POLL_INTERVAL);
                }
            } else {
                guests.lock().expect("guest streams").push(guest.try_clone().expect("guest clone"));
            }
            guest
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .expect("stream response head");
            let mut byte = [0];
            while guest.read(&mut byte).is_ok_and(|read| read > 0) {}
            if replacement {
                replacement_finished.store(true, Ordering::Release);
            }
        });
        Ok(Box::new(host))
    }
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
        if self.unavailable.load(Ordering::Acquire) {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Stream,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            });
        }
        let (host, mut guest) = std::os::unix::net::UnixStream::pair().expect("guest pair");
        if self.fail_write.load(Ordering::Acquire) {
            drop(guest);
            return Ok(Box::new(host));
        }
        let guests = Arc::clone(&self.guests);
        let fail_response = self.fail_response.load(Ordering::Acquire);
        std::thread::spawn(move || {
            let _head = preview_guest_head(&mut guest);
            if fail_response {
                return;
            }
            guests.lock().expect("guest streams").push(guest.try_clone().expect("guest clone"));
            guest
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .expect("stream response head");
            let mut byte = [0];
            while guest.read(&mut byte).is_ok_and(|read| read > 0) {}
        });
        Ok(Box::new(host))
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

fn preview_open_half_closed_stream(
    address: SocketAddr,
    cookie: &str,
    route: &str,
) -> (TcpStream, Vec<u8>) {
    let mut client = TcpStream::connect(address).expect("connect half-closed preview");
    client.set_read_timeout(Some(PREVIEW_TEST_STOP_TIMEOUT)).expect("response timeout");
    write!(client, "GET {route} HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}\r\n")
        .expect("write preview request");
    client.shutdown(Shutdown::Write).expect("half-close request");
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
fn preview_forwarding_serves_clients_after_resets_at_capacity() {
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewActivityDriver {
        active_guest: Arc::new(Mutex::new(None)),
        idle_closed: Arc::new(AtomicUsize::new(0)),
    })));
    let mut forwarder =
        PreviewForwarder::start(backend, PREVIEW_TEST_GUEST_PORT).expect("forwarder");
    let endpoint = forwarder.endpoint();
    let address: SocketAddr =
        endpoint.strip_prefix("http://").expect("scheme").parse().expect("address");
    let route = forwarder.bootstrap_url().expect("bootstrap URL");
    let cookie = preview_cookie(&preview_request(
        address,
        route.strip_prefix(&endpoint).expect("bootstrap route"),
        "",
    ));
    for _ in 0..PREVIEW_TEST_RESET_ATTEMPTS {
        preview_reset_client(TcpStream::connect(address).expect("reset client"));
        assert!(preview_request(address, "/fresh", &cookie).starts_with(b"HTTP/1.1 200"));
        assert!(forwarder.is_available());
    }
    let pending: Vec<_> = (0..=PREVIEW_TEST_MAX_CONNECTIONS)
        .map(|_| TcpStream::connect(address).expect("pending client"))
        .collect();
    assert_eq!(pending.len(), PREVIEW_TEST_MAX_CONNECTIONS + 1);
    assert!(preview_request(address, "/overflow", &cookie).starts_with(b"HTTP/1.1 502"));
    for _ in 0..PREVIEW_TEST_RESET_ATTEMPTS {
        preview_reset_client(TcpStream::connect(address).expect("overflow reset client"));
    }
    assert!(preview_request(address, "/following", &cookie).starts_with(b"HTTP/1.1 502"));
    assert!(forwarder.is_available());
    drop(pending);
    let deadline = std::time::Instant::now() + PREVIEW_TEST_DISCONNECT_BOUND;
    loop {
        let response = preview_request(address, "/fresh", &cookie);
        if response.starts_with(b"HTTP/1.1 200") {
            break;
        }
        assert!(response.starts_with(b"HTTP/1.1 502"));
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(PREVIEW_TEST_IDLE_POLL_INTERVAL);
    }
    forwarder.stop().expect("stop forwarder");
}

fn preview_reset_client(client: TcpStream) {
    let reset = unsafe {
        libc::setsockopt(
            client.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_LINGER,
            (&raw const PREVIEW_TEST_RESET_LINGER).cast(),
            std::mem::size_of::<libc::linger>() as libc::socklen_t,
        )
    };
    assert_eq!(reset, 0);
    drop(client);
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
fn preview_route_probe_reads_guest_status_without_browser_capability() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen: Arc::clone(&seen),
        status: 404,
        response_bytes: 0,
        body_delay: Duration::ZERO,
        idle_response: false,
    })));
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    assert_eq!(forwarder.probe_status("/missing").expect("guest status"), 404);
    assert!(forwarder.probe_once("/missing").is_err());
    let observed = seen.lock().expect("observations");
    assert_eq!(observed.len(), 2);
    assert!(observed.iter().all(|entry| entry.2.starts_with("GET /missing HTTP/1.1")));
    assert!(observed.iter().all(|entry| !entry.2.contains("__gitvane_preview_capability")));
}

#[test]
fn preview_forwarding_relays_responses_beyond_the_former_cap() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen,
        status: 200,
        response_bytes: PREVIEW_TEST_TRANSFER_LIMIT + PREVIEW_TEST_EXCESS_BYTES,
        body_delay: Duration::ZERO,
        idle_response: false,
    })));
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let bootstrap = forwarder.bootstrap_url().expect("bootstrap URL");
    let route = bootstrap.strip_prefix(&forwarder.endpoint()).expect("bootstrap route");
    let bootstrap_response = preview_request(address, route, "");
    let cookie = preview_cookie(&bootstrap_response);
    let response = preview_request(address, "/large", &cookie);
    assert!(response.len() > PREVIEW_TEST_TRANSFER_LIMIT);
    assert_eq!(
        response.iter().filter(|byte| **byte == b'x').count(),
        PREVIEW_TEST_TRANSFER_LIMIT + PREVIEW_TEST_EXCESS_BYTES
    );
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
    preview_forwarding_keeps_streams_when_replacement_guest_fails();
}

fn preview_forwarding_keeps_streams_when_replacement_guest_fails() {
    let unavailable = Arc::new(AtomicBool::new(false));
    let fail_write = Arc::new(AtomicBool::new(false));
    let fail_response = Arc::new(AtomicBool::new(false));
    let guests = Arc::new(Mutex::new(Vec::new()));
    let attempts = Arc::new(AtomicUsize::new(0));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewUnavailableDriver {
        unavailable: Arc::clone(&unavailable),
        fail_write: Arc::clone(&fail_write),
        fail_response: Arc::clone(&fail_response),
        guests: Arc::clone(&guests),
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
    let mut clients = Vec::new();
    for _ in 0..PREVIEW_TEST_MAX_CONNECTIONS {
        let (client, response) = preview_open_idle_response(address, &cookie);
        assert!(response.starts_with(b"HTTP/1.1 200"));
        clients.push(client);
    }
    assert!(!clients.is_empty());
    assert_eq!(clients.len(), PREVIEW_TEST_MAX_CONNECTIONS);
    assert_preview_existing_streams_alive(&mut clients, &guests);
    unavailable.store(true, Ordering::Release);
    let failed = preview_request(address, "/replacement", &cookie);
    assert_eq!(attempts.load(Ordering::Acquire), clients.len() + 1);
    assert!(failed.starts_with(b"HTTP/1.1 502"));
    assert_preview_existing_streams_alive(&mut clients, &guests);

    unavailable.store(false, Ordering::Release);
    fail_write.store(true, Ordering::Release);
    let attempts_before = attempts.load(Ordering::Acquire);
    let failed_write = preview_request(address, "/replacement", &cookie);
    assert!(failed_write.starts_with(b"HTTP/1.1 502"));
    assert!(attempts.load(Ordering::Acquire) > attempts_before);
    assert_preview_existing_streams_alive(&mut clients, &guests);

    fail_write.store(false, Ordering::Release);
    fail_response.store(true, Ordering::Release);
    let attempts_before = attempts.load(Ordering::Acquire);
    let failed_after_connect = preview_request(address, "/replacement", &cookie);
    assert!(failed_after_connect.starts_with(b"HTTP/1.1 502"));
    assert!(attempts.load(Ordering::Acquire) > attempts_before);
    assert_preview_existing_streams_alive(&mut clients, &guests);
}

fn assert_preview_existing_streams_alive(
    clients: &mut [TcpStream],
    guests: &Mutex<Vec<std::os::unix::net::UnixStream>>,
) {
    assert!(!clients.is_empty());
    let mut streams = guests.lock().expect("guest streams");
    assert!(!streams.is_empty());
    assert_eq!(streams.len(), clients.len());
    for guest in streams.iter_mut() {
        guest.write_all(b"x").expect("existing guest stream remains writable");
    }
    drop(streams);
    for client in clients.iter_mut() {
        let mut byte = [0];
        client.read_exact(&mut byte).expect("existing stream remains readable");
        assert_eq!(byte, *b"x");
    }
}

#[test]
fn preview_forwarding_reclaims_fully_closed_client_slot_at_capacity() {
    let idle_closed = Arc::new(AtomicUsize::new(0));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewActivityDriver {
        active_guest: Arc::new(Mutex::new(None)),
        idle_closed: Arc::clone(&idle_closed),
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
    let mut clients = Vec::new();
    for _ in 0..PREVIEW_TEST_MAX_CONNECTIONS {
        let (client, response) = preview_open_idle_response(address, &cookie);
        assert!(response.starts_with(b"HTTP/1.1 200"));
        clients.push(client);
    }
    assert!(!clients.is_empty());
    std::thread::sleep(PREVIEW_TEST_IDLE_HANGUP_GRACE);
    drop(clients.remove(0));
    let (replacement, response) = preview_open_idle_response(address, &cookie);
    assert!(response.starts_with(b"HTTP/1.1 200"));
    let deadline = std::time::Instant::now() + PREVIEW_TEST_DISCONNECT_BOUND;
    while idle_closed.load(Ordering::Acquire) == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(PREVIEW_TEST_IDLE_POLL_INTERVAL);
    }
    assert_eq!(idle_closed.load(Ordering::Acquire), 1);
    for client in &mut clients {
        client.set_nonblocking(true).expect("idle client nonblocking");
        let mut byte = [0];
        assert!(matches!(
            client.peek(&mut byte),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
        ));
    }
    assert_eq!(idle_closed.load(Ordering::Acquire), 1);
    drop(replacement);
}

#[test]
fn preview_forwarding_rejects_seventeenth_pending_client_before_guest_headers() {
    let pending = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewPendingHeadDriver {
        pending: Arc::clone(&pending),
        release: Arc::clone(&release),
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
    let mut clients = Vec::with_capacity(PREVIEW_TEST_MAX_CONNECTIONS);
    for _ in 0..PREVIEW_TEST_MAX_CONNECTIONS {
        let mut client = TcpStream::connect(address).expect("pending client");
        write!(client, "GET /pending HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}\r\n")
            .expect("pending request");
        clients.push(client);
    }
    assert_eq!(clients.len(), PREVIEW_TEST_MAX_CONNECTIONS);
    let deadline = std::time::Instant::now() + PREVIEW_TEST_DISCONNECT_BOUND;
    while pending.load(Ordering::Acquire) < PREVIEW_TEST_MAX_CONNECTIONS
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(PREVIEW_TEST_IDLE_POLL_INTERVAL);
    }
    assert_eq!(pending.load(Ordering::Acquire), PREVIEW_TEST_MAX_CONNECTIONS);
    let response = preview_request(address, "/replacement", &cookie);
    assert_eq!(response, PREVIEW_TEST_CAPACITY_RESPONSE);
    release.store(true, Ordering::Release);
    drop(clients);
}

#[test]
fn preview_forwarding_keeps_half_closed_idle_client_until_stop() {
    let idle_closed = Arc::new(AtomicUsize::new(0));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewActivityDriver {
        active_guest: Arc::new(Mutex::new(None)),
        idle_closed: Arc::clone(&idle_closed),
    })));
    let mut forwarder =
        PreviewForwarder::start(backend, PREVIEW_TEST_GUEST_PORT).expect("forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let route = forwarder.bootstrap_url().expect("bootstrap URL");
    let cookie = preview_cookie(&preview_request(
        address,
        route.strip_prefix(&forwarder.endpoint()).expect("bootstrap route"),
        "",
    ));
    let (_client, response) = preview_open_half_closed_stream(address, &cookie, "/idle");
    assert!(response.starts_with(b"HTTP/1.1 200"));
    std::thread::sleep(PREVIEW_TEST_LIVE_EVENT_DELAY);
    assert_eq!(idle_closed.load(Ordering::Acquire), 0);
    forwarder.stop().expect("stop forwarder");
    let deadline = std::time::Instant::now() + PREVIEW_TEST_DISCONNECT_BOUND;
    while idle_closed.load(Ordering::Acquire) == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(PREVIEW_TEST_IDLE_POLL_INTERVAL);
    }
    assert_eq!(idle_closed.load(Ordering::Acquire), 1);
    assert!(std::time::Instant::now() < deadline);
}

#[test]
fn preview_forwarding_releases_half_closed_client_after_later_reset() {
    let idle_closed = Arc::new(AtomicUsize::new(0));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewActivityDriver {
        active_guest: Arc::new(Mutex::new(None)),
        idle_closed: Arc::clone(&idle_closed),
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
    let (client, response) = preview_open_half_closed_stream(address, &cookie, "/idle");
    assert!(response.starts_with(b"HTTP/1.1 200"));
    std::thread::sleep(PREVIEW_TEST_LIVE_EVENT_DELAY);
    assert_eq!(idle_closed.load(Ordering::Acquire), 0);
    let reset = unsafe {
        libc::setsockopt(
            client.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_LINGER,
            (&raw const PREVIEW_TEST_RESET_LINGER).cast(),
            std::mem::size_of::<libc::linger>() as libc::socklen_t,
        )
    };
    assert_eq!(reset, 0);
    drop(client);
    let deadline = std::time::Instant::now() + PREVIEW_TEST_DISCONNECT_BOUND;
    while idle_closed.load(Ordering::Acquire) == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(PREVIEW_TEST_IDLE_POLL_INTERVAL);
    }
    assert_eq!(idle_closed.load(Ordering::Acquire), 1);
    assert!(std::time::Instant::now() < deadline);
    let mut clients = Vec::with_capacity(PREVIEW_TEST_MAX_CONNECTIONS);
    for _ in 0..PREVIEW_TEST_MAX_CONNECTIONS {
        let (client, response) = preview_open_idle_response(address, &cookie);
        assert!(response.starts_with(b"HTTP/1.1 200"));
        clients.push(client);
    }
    assert_eq!(clients.len(), PREVIEW_TEST_MAX_CONNECTIONS);
    clients[0].set_nonblocking(true).expect("first client nonblocking");
    let mut byte = [0];
    assert!(matches!(
        clients[0].peek(&mut byte),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
    ));
}

#[test]
fn preview_forwarding_delivers_live_events_after_client_half_close() {
    let active_guest = Arc::new(Mutex::new(None));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewActivityDriver {
        active_guest: Arc::clone(&active_guest),
        idle_closed: Arc::new(AtomicUsize::new(0)),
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
    let (mut client, response) = preview_open_half_closed_stream(address, &cookie, "/active");
    assert!(response.starts_with(b"HTTP/1.1 200"));
    client.set_read_timeout(Some(PREVIEW_TEST_DISCONNECT_BOUND)).expect("live event timeout");
    std::thread::sleep(PREVIEW_TEST_LIVE_EVENT_DELAY);
    active_guest
        .lock()
        .expect("active guest")
        .as_mut()
        .expect("guest ready")
        .write_all(b"x")
        .expect("live event");
    let mut byte = [0];
    client.read_exact(&mut byte).expect("half-closed client receives live event");
    assert_eq!(byte, *b"x");
}

#[test]
fn preview_forwarding_half_closed_replacement_evicts_oldest_stream() {
    let active_guest = Arc::new(Mutex::new(None));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewActivityDriver {
        active_guest: Arc::clone(&active_guest),
        idle_closed: Arc::new(AtomicUsize::new(0)),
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
    let mut clients = Vec::with_capacity(PREVIEW_TEST_MAX_CONNECTIONS);
    for _ in 0..PREVIEW_TEST_MAX_CONNECTIONS {
        let (client, response) = preview_open_idle_response(address, &cookie);
        assert!(response.starts_with(b"HTTP/1.1 200"));
        clients.push(client);
    }
    assert!(!clients.is_empty());
    assert_eq!(clients.len(), PREVIEW_TEST_MAX_CONNECTIONS);
    let (mut replacement, response) = preview_open_half_closed_stream(address, &cookie, "/active");
    assert!(response.starts_with(b"HTTP/1.1 200"));
    let mut byte = [0];
    assert_eq!(clients.remove(0).read(&mut byte).expect("oldest stream closed"), 0);
    active_guest
        .lock()
        .expect("active guest")
        .as_mut()
        .expect("guest ready")
        .write_all(b"x")
        .expect("replacement event");
    replacement.read_exact(&mut byte).expect("replacement event delivered");
    assert_eq!(byte, *b"x");
}

#[test]
fn preview_forwarding_reset_replacement_does_not_evict_established_streams() {
    preview_forwarding_closed_replacement_keeps_established_streams(true, false);
}

#[test]
fn preview_forwarding_gracefully_closed_replacement_does_not_evict_established_streams() {
    preview_forwarding_closed_replacement_keeps_established_streams(false, false);
}

#[test]
fn preview_forwarding_capacity_wait_ends_on_hangup_before_grace() {
    preview_forwarding_closed_replacement_keeps_established_streams(true, true);
}

#[test]
fn preview_forwarding_pending_replacements_below_cap_do_not_evict_established_streams() {
    let guests = Arc::new(Mutex::new(Vec::new()));
    let (held_sender, held_receiver) = std::sync::mpsc::channel();
    let first_gate = Arc::new(PreviewGate::new());
    let second_gate = Arc::new(PreviewGate::new());
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewHeldReplacementDriver {
        guests: Arc::clone(&guests),
        held: Mutex::new(held_sender),
        first_gate: Arc::clone(&first_gate),
        second_gate: Arc::clone(&second_gate),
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
    let established = PREVIEW_TEST_MAX_CONNECTIONS - 1;
    let mut clients = Vec::with_capacity(established);
    for _ in 0..established {
        let (client, response) = preview_open_idle_response(address, &cookie);
        assert!(response.starts_with(b"HTTP/1.1 200"));
        clients.push(client);
    }
    assert_eq!(clients.len(), established);
    assert_preview_existing_streams_alive(&mut clients, &guests);
    let mut first = TcpStream::connect(address).expect("first replacement client");
    write!(first, "GET /replacement-first HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}\r\n")
        .expect("first replacement request");
    let mut second = TcpStream::connect(address).expect("second replacement client");
    write!(second, "GET /replacement-second HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}\r\n")
        .expect("second replacement request");
    for _ in 0..2 {
        held_receiver.recv_timeout(PREVIEW_TEST_DISCONNECT_BOUND).expect("replacement held");
    }
    first_gate.release();
    first.set_read_timeout(Some(PREVIEW_TEST_DISCONNECT_BOUND)).expect("first response timeout");
    assert!(preview_read_response_head(&mut first).starts_with(b"HTTP/1.1 200"));
    let mut marker = [0];
    first.read_exact(&mut marker).expect("first replacement admitted");
    assert_eq!(marker, [PREVIEW_TEST_ADMISSION_MARKER]);
    assert_preview_existing_streams_alive(&mut clients, &guests);
    second_gate.release();
}

fn preview_forwarding_closed_replacement_keeps_established_streams(
    reset_connection: bool,
    disconnect_during_admission: bool,
) {
    let guests = Arc::new(Mutex::new(Vec::new()));
    let replacement_ready = Arc::new(AtomicBool::new(false));
    let release_replacement = Arc::new(AtomicBool::new(false));
    let replacement_finished = Arc::new(AtomicBool::new(false));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewDelayedHeadDriver {
        guests: Arc::clone(&guests),
        replacement_ready: Arc::clone(&replacement_ready),
        release_replacement: Arc::clone(&release_replacement),
        replacement_finished: Arc::clone(&replacement_finished),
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
    let mut clients = Vec::new();
    for _ in 0..PREVIEW_TEST_MAX_CONNECTIONS {
        let (client, response) = preview_open_idle_response(address, &cookie);
        assert!(response.starts_with(b"HTTP/1.1 200"));
        clients.push(client);
    }
    assert!(!clients.is_empty());
    assert_eq!(clients.len(), PREVIEW_TEST_MAX_CONNECTIONS);
    assert_preview_existing_streams_alive(&mut clients, &guests);
    let mut replacement = TcpStream::connect(address).expect("replacement client");
    write!(replacement, "GET /replacement HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}\r\n")
        .expect("replacement request");
    let deadline = std::time::Instant::now() + PREVIEW_TEST_DISCONNECT_BOUND;
    while !replacement_ready.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
        std::thread::sleep(PREVIEW_TEST_IDLE_POLL_INTERVAL);
    }
    assert!(replacement_ready.load(Ordering::Acquire));
    if disconnect_during_admission {
        release_replacement.store(true, Ordering::Release);
        replacement
            .set_read_timeout(Some(PREVIEW_TEST_DISCONNECT_BOUND))
            .expect("replacement response timeout");
        assert!(preview_read_response_head(&mut replacement).starts_with(b"HTTP/1.1 200"));
        std::thread::sleep(PREVIEW_TEST_ADMISSION_SETTLE);
        assert!(!replacement_finished.load(Ordering::Acquire));
    }
    let disconnected = std::time::Instant::now();
    if reset_connection {
        preview_reset_client(replacement);
    } else {
        drop(replacement);
    }
    release_replacement.store(true, Ordering::Release);
    let bound = if disconnect_during_admission {
        PREVIEW_TEST_HANGUP_BOUND
    } else {
        PREVIEW_TEST_DISCONNECT_BOUND
    };
    let deadline = disconnected + bound;
    while !replacement_finished.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
        std::thread::sleep(PREVIEW_TEST_IDLE_POLL_INTERVAL);
    }
    assert!(replacement_finished.load(Ordering::Acquire));
    assert!(std::time::Instant::now() < deadline);
    assert_preview_existing_streams_alive(&mut clients, &guests);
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
        unavailable: Arc::new(AtomicBool::new(true)),
        fail_write: Arc::new(AtomicBool::new(false)),
        fail_response: Arc::new(AtomicBool::new(false)),
        guests: Arc::new(Mutex::new(Vec::new())),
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

#[test]
fn preview_forwarding_sends_continue_before_upload_body() {
    let body = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewExpectContinueDriver {
        body: Arc::clone(&body),
    })));
    let forwarder = PreviewForwarder::start(backend, PREVIEW_TEST_GUEST_PORT).expect("forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let bootstrap = forwarder.bootstrap_url().expect("bootstrap URL");
    let route = bootstrap.strip_prefix(&forwarder.endpoint()).expect("bootstrap route");
    let cookie = preview_cookie(&preview_request(address, route, ""));
    let mut client = TcpStream::connect(address).expect("upload client");
    client.set_read_timeout(Some(PREVIEW_TEST_DISCONNECT_BOUND)).expect("continue timeout");
    write!(client, "POST /expect HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}Expect: 100-continue\r\nContent-Length: {}\r\n\r\n", PREVIEW_TEST_EXPECT_BODY.len())
        .expect("upload request head");
    let interim = preview_read_response_head(&mut client);
    assert!(interim.starts_with(b"HTTP/1.1 100 Continue\r\n"));
    client.write_all(PREVIEW_TEST_EXPECT_BODY).expect("upload body");
    let mut final_response = Vec::new();
    client.read_to_end(&mut final_response).expect("final response");
    assert!(final_response.starts_with(b"HTTP/1.1 200 OK\r\n"));
    assert_eq!(&*body.lock().expect("body"), PREVIEW_TEST_EXPECT_BODY);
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

#[cfg(target_os = "macos")]
#[test]
fn macos_backend_entry_retains_the_typed_send_handle_contract() {
    fn assert_entry(
        _: fn(&DevicePlan, std::time::Instant) -> shared_errors::Result<BackendHandle>,
    ) {
    }
    fn assert_send_static<T: Send + 'static>() {}
    assert_entry(agents::microvm::backend::start_macos);
    assert_send_static::<BackendHandle>();
}
