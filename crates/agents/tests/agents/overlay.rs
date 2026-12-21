use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::FileExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use super::live_guest;
#[cfg(target_os = "macos")]
use agents::microvm::backend::{BootTraceKind, TemplateCaptureIssue};

use agents::microvm::overlay::{
    BaseImage, STAGED_SCRATCH_DIRECTORY_NAME, STAGED_SCRATCH_FILE_NAME, STAGED_SCRATCH_LINK_COUNT,
    ScratchLayer, ScratchQuota, ScratchRoot, StagedScratch,
    allocate_scratch_with_reservation_for_test, ensure_scratch_allocation_for_test,
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, microvm::ResidueKind};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use shared_types::agent_runtime::{AgentRunId, IsolationClass, RunAttempt};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use shared_types::microvm::{GuestArchitecture, MicroVmState, SessionDescription};
#[cfg(target_os = "macos")]
use shared_types::preview::GuestLiveness;
use store::AgentEnvironmentCache;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use store::MicroVmRecord;
use store::guest_layer_cache::{
    BaseViewInstall, GUEST_DISK_FILE_MODE, GuestLayerCache, InstalledGuestLayer,
};

const SESSION_A: &str = "0123456789abcdef0123456789abcdef";
const SESSION_B: &str = "fedcba9876543210fedcba9876543210";
const SESSION_C: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SCRATCH_BYTES: u64 = 4096;
const MATERIALIZED_SCRATCH_BYTES: u64 = 4 * 1024 * 1024 + 1;
const TEMPLATE_COPY_BYTES: u64 = 4 * 1024 * 1024;
const EXT4_SUPERBLOCK_OFFSET: u64 = 1024;
const OVER_CEILING_BYTES: u64 = agents::microvm::backend::MAX_GUEST_DISK_BYTES + 1;
const BASE_BYTES: &[u8] = b"small fake ext4 rootfs";
const STAT_BLOCK_BYTES: u64 = 512;
const LIVE_SCRATCH_BYTES: u64 = 512 * 1024 * 1024;
const CACHE_KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CACHE_STAGE_CHILD: &str = "GITVANE_CACHE_STAGE_CHILD";

fn session(value: &str) -> MicroVmSessionId {
    MicroVmSessionId::try_from(value.to_owned()).expect("session ID")
}

fn base(path: &Path) -> BaseImage {
    fs::write(path, BASE_BYTES).expect("base image");
    fs::set_permissions(path, fs::Permissions::from_mode(0o444)).expect("read-only base");
    BaseImage::new(path.to_path_buf(), Sha256::digest(BASE_BYTES).into())
}

fn root(path: &Path) -> ScratchRoot {
    fs::create_dir(path).expect("scratch root");
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("private root");
    ScratchRoot::new(path.to_path_buf()).expect("root")
}

fn quota() -> ScratchQuota {
    ScratchQuota::new(SCRATCH_BYTES).expect("quota")
}

fn temp() -> tempfile::TempDir {
    let parent = std::env::temp_dir().canonicalize().expect("canonical temp parent");
    tempfile::tempdir_in(parent).expect("temp")
}

fn root_entries(path: &Path) -> BTreeSet<PathBuf> {
    fn visit(root: &Path, path: &Path, entries: &mut BTreeSet<PathBuf>) {
        for entry in fs::read_dir(path).expect("scratch root inventory") {
            let entry = entry.expect("scratch root entry");
            let entry_path = entry.path();
            let relative = entry_path.strip_prefix(root).expect("root-relative entry");
            assert!(entries.insert(relative.to_path_buf()));
            if entry.file_type().expect("scratch entry type").is_dir() {
                visit(root, &entry_path, entries);
            }
        }
    }

    let mut entries = BTreeSet::new();
    visit(path, path, &mut entries);
    entries
}

#[test]
fn stale_fixed_session_is_recovered_and_fresh_session_does_not_collide() {
    let temp = temp();
    let root_path = temp.path().join("scratch");
    let root = root(&root_path);
    let base = base(&temp.path().join("base.img"));
    let stale_id = session(SESSION_A);
    let stale = ScratchLayer::create(&stale_id, &root, &base, quota()).expect("stale layer");
    let stale_path = stale.scratch_path();
    drop(stale);
    assert!(matches!(
        ScratchLayer::create(&stale_id, &root, &base, quota()),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::UnsafeWorktree, .. })
    ));
    let fresh_id = session(&live_guest::fresh_session_id());
    let fresh = ScratchLayer::create(&fresh_id, &root, &base, quota()).expect("fresh layer");
    assert!(fresh.scratch_path().is_file());
    assert!(
        ScratchLayer::reclaim_recorded(&stale_id, &stale_path)
            .expect("reclaim stale layer")
            .is_empty()
    );
    assert!(!stale_path.exists());
    assert!(fresh.discard().expect("discard fresh layer").is_empty());
    assert!(root_entries(&root_path).is_empty());
}

#[test]
fn missing_recorded_overlay_root_clears_residue() {
    let temp = temp();
    let root_path = temp.path().join("scratch");
    let root = root(&root_path);
    let base = base(&temp.path().join("base.img"));
    let id = session(SESSION_A);
    let layer = ScratchLayer::create(&id, &root, &base, quota()).expect("scratch layer");
    let recorded = layer.scratch_path();
    assert!(recorded.is_file());
    assert!(layer.discard().expect("discard layer").is_empty());
    drop(root);
    fs::remove_dir(&root_path).expect("remove scratch root");
    assert!(
        ScratchLayer::reclaim_recorded(&id, &recorded).expect("reclaim absent root").is_empty()
    );
}

#[test]
fn verified_base_device_retains_hashed_bytes_after_source_changes() {
    let temp = temp();
    let root = root(&temp.path().join("scratch"));
    let base_path = temp.path().join("base.img");
    let base = base(&base_path);
    let layer =
        ScratchLayer::create(&session(SESSION_B), &root, &base, quota()).expect("verified layer");
    fs::set_permissions(&base_path, fs::Permissions::from_mode(0o600)).expect("writable base");
    fs::write(&base_path, vec![b'x'; BASE_BYTES.len()]).expect("changed base");
    fs::set_permissions(&base_path, fs::Permissions::from_mode(0o444)).expect("read-only base");
    let mut pinned = layer.base_device().file().try_clone().expect("pinned base");
    let mut bytes = Vec::new();
    pinned.read_to_end(&mut bytes).expect("pinned bytes");
    assert_eq!(bytes, BASE_BYTES);
    assert!(ScratchLayer::create(&session(SESSION_C), &root, &base, quota()).is_err());
    assert!(layer.discard().expect("discard verified layer").is_empty());
}

#[test]
fn scratch_root_inventory_detects_new_residue_without_requiring_empty_root() {
    let temp = temp();
    let root_path = temp.path().join("scratch");
    let _root = root(&root_path);
    let existing = root_path.join("existing");
    fs::write(&existing, b"existing").expect("existing entry");
    let before = root_entries(&root_path);
    assert_eq!(before.len(), 1);
    let added = root_path.join("new-residue");
    fs::write(&added, b"new").expect("new entry");
    let during = root_entries(&root_path);
    assert_eq!(during.difference(&before).count(), 1);
    fs::remove_file(&added).expect("remove new entry");
    let after = root_entries(&root_path);
    assert_eq!(after, before);
}

#[cfg(target_os = "macos")]
#[test]
fn fresh_scratch_pin_keeps_blank_isolated_and_detects_races() {
    use agents::microvm::backend::{
        pin_fresh_scratch_source_for_test, sparse_digest_for_test,
        take_scratch_pin_digest_calls_for_test,
    };

    let temporary = temp();
    let scratch_root = root(&temporary.path().join("scratch"));
    let image = base(&temporary.path().join("base.img"));
    let session_id = session(SESSION_A);
    let layer =
        ScratchLayer::create(&session_id, &scratch_root, &image, quota()).expect("fresh layer");
    let path = layer.scratch_path();
    let device = layer.scratch_device();
    let write_only = fs::OpenOptions::new().write(true).open(&path).expect("write-only scratch");
    take_scratch_pin_digest_calls_for_test();
    let (pinned, blank_digest, pristine) =
        pin_fresh_scratch_source_for_test(&write_only, &path, &session_id, &layer, || Ok(()))
            .expect("fresh pin");
    assert!(pristine);
    assert_eq!(take_scratch_pin_digest_calls_for_test(), 0);
    assert_eq!(
        sparse_digest_for_test(&pinned, &session_id).expect("pinned digest").0,
        blank_digest
    );
    let repeated_session = session(SESSION_B);
    let repeated_layer = ScratchLayer::create(&repeated_session, &scratch_root, &image, quota())
        .expect("repeat scratch layer");
    let (repeated, repeated_digest, repeated_pristine) = pin_fresh_scratch_source_for_test(
        repeated_layer.scratch_device().file(),
        &repeated_layer.scratch_path(),
        &repeated_session,
        &repeated_layer,
        || Ok(()),
    )
    .expect("repeat fresh pin");
    assert!(repeated_pristine);
    assert_eq!(repeated_digest, blank_digest);
    assert_eq!(take_scratch_pin_digest_calls_for_test(), 0);
    drop(repeated);
    assert!(repeated_layer.discard().expect("discard repeat layer").is_empty());

    let raced = pin_fresh_scratch_source_for_test(&write_only, &path, &session_id, &layer, || {
        device.file().write_at(b"x", 0).expect("mutate fresh scratch");
        device.file().sync_all().expect("sync mutation");
        Ok(())
    });
    assert!(matches!(raced, Err(Error::MicroVmFailed { .. })));

    let (changed, changed_digest, changed_pristine) =
        pin_fresh_scratch_source_for_test(device.file(), &path, &session_id, &layer, || Ok(()))
            .expect("changed pin");
    assert!(!changed_pristine);
    assert_ne!(changed_digest, blank_digest);
    assert_eq!(
        sparse_digest_for_test(&changed, &session_id).expect("changed digest").0,
        changed_digest
    );
    assert_eq!(
        sparse_digest_for_test(&pinned, &session_id).expect("isolated digest").0,
        blank_digest
    );
    assert!(layer.discard().expect("discard layer").is_empty());
}

#[test]
fn scratch_preallocation_prevents_host_block_growth() {
    use agents::microvm::backend::copy_sparse_preallocated_for_test;

    let temporary = temp();
    let scratch_root = root(&temporary.path().join("scratch"));
    let image = base(&temporary.path().join("base.img"));
    let session_id = session(SESSION_A);
    let copy_quota = ScratchQuota::new(TEMPLATE_COPY_BYTES).expect("template copy quota");
    let layer = ScratchLayer::create(&session_id, &scratch_root, &image, copy_quota)
        .expect("preallocated scratch");
    let scratch = layer.scratch_device();
    let initial = scratch.file().metadata().expect("initial allocation");
    assert_eq!(initial.len(), TEMPLATE_COPY_BYTES);
    assert!(initial.blocks() * STAT_BLOCK_BYTES >= TEMPLATE_COPY_BYTES);
    let mut zeroes = vec![0_u8; TEMPLATE_COPY_BYTES as usize];
    scratch.file().read_exact_at(&mut zeroes, 0).expect("blank allocated disk");
    assert_eq!(zeroes.len() as u64, initial.len());
    assert!(zeroes.iter().all(|byte| *byte == 0));
    let source = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(temporary.path().join("template-scratch.raw"))
        .expect("template scratch");
    source.set_len(TEMPLATE_COPY_BYTES).expect("template length");
    source.write_at(b"t", TEMPLATE_COPY_BYTES - 1).expect("template extent");
    copy_sparse_preallocated_for_test(&source, scratch.file(), &session_id)
        .expect("template scratch copy");
    let before = scratch.file().metadata().expect("copied allocation");
    assert_eq!(before.len(), TEMPLATE_COPY_BYTES);
    assert!(before.blocks() * STAT_BLOCK_BYTES >= TEMPLATE_COPY_BYTES);
    let mut copied = [0_u8];
    scratch.file().read_at(&mut copied, TEMPLATE_COPY_BYTES - 1).expect("copied extent");
    assert_eq!(copied, *b"t");
    let interior = TEMPLATE_COPY_BYTES / 2;
    assert_eq!(scratch.file().write_at(b"x", interior).expect("write allocated extent"), 1);
    scratch.file().sync_all().expect("sync scratch");
    let after = scratch.file().metadata().expect("written allocation");
    assert!(scratch_allocation_is_bounded(
        before.len(),
        before.blocks(),
        after.len(),
        after.blocks()
    ));
    assert!(layer.discard().expect("discard scratch").is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn zero_scratch_pinning_checks_contents_before_sparing_copy() {
    use agents::microvm::backend::{
        pin_scratch_source_after_digest_for_test, pin_scratch_source_for_test,
        sparse_digest_for_test,
    };

    let temporary = temp();
    let scratch_root = root(&temporary.path().join("scratch"));
    let image = base(&temporary.path().join("base.img"));
    let session_id = session(SESSION_A);
    let layer =
        ScratchLayer::create(&session_id, &scratch_root, &image, quota()).expect("fresh layer");
    let path = layer.scratch_path();
    let device = layer.scratch_device();
    let (pinned, digest, pristine) =
        pin_scratch_source_for_test(device.file(), &path, &session_id).expect("pristine pin");
    assert!(pristine);
    assert_eq!(sparse_digest_for_test(&pinned, &session_id).expect("pinned digest").0, digest);
    let raced_zero =
        pin_scratch_source_after_digest_for_test(device.file(), &path, &session_id, || {
            device.file().write_at(b"x", 0).expect("mutate zero after digest");
            device.file().sync_all().expect("sync zero race");
            Ok(())
        });
    assert!(matches!(raced_zero, Err(Error::MicroVmFailed { .. })));
    device.file().write_at(b"x", 0).expect("mutate session scratch");
    device.file().sync_all().expect("sync mutation");
    let (changed, changed_digest, changed_pristine) =
        pin_scratch_source_for_test(device.file(), &path, &session_id).expect("changed pin");
    assert!(!changed_pristine);
    assert_ne!(changed_digest, digest);
    assert_eq!(
        sparse_digest_for_test(&changed, &session_id).expect("changed digest").0,
        changed_digest
    );
    assert_eq!(sparse_digest_for_test(&pinned, &session_id).expect("isolated digest").0, digest);
    let raced = pin_scratch_source_after_digest_for_test(device.file(), &path, &session_id, || {
        device.file().write_at(b"y", 0).expect("mutate after digest");
        device.file().sync_all().expect("sync raced mutation");
        Ok(())
    });
    assert!(matches!(raced, Err(Error::MicroVmFailed { .. })));
    assert!(layer.discard().expect("discard layer").is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn scratch_root_inventory_detects_new_snapshot_residue() {
    let temp = temp();
    let root_path = temp.path().join("scratch");
    let _root = root(&root_path);
    let snapshot = root_path.join(agents::microvm::MACOS_SNAPSHOT_DIRECTORY);
    fs::create_dir(&snapshot).expect("snapshot root");
    let before = root_entries(&root_path);
    assert_eq!(before.len(), 1);
    let template = snapshot.join("stranded-template");
    fs::create_dir_all(&template).expect("stranded template");
    fs::write(template.join("state.vzvmsave"), b"stranded").expect("stranded state");
    let after = root_entries(&root_path);
    assert_eq!(after.len(), 3);
    assert_eq!(after.difference(&before).count(), 2);
}

#[test]
fn scratch_root_reports_pinned_device() {
    let temp = temp();
    let path = temp.path().join("scratch");
    let root = root(&path);
    let device = fs::metadata(&path).expect("scratch metadata").dev();
    assert_eq!(root.device().expect("pinned device"), device);
    fs::rename(&path, temp.path().join("moved")).expect("move scratch root");
    assert_eq!(root.device().expect("pinned device after move"), device);
}

#[cfg(target_os = "macos")]
#[test]
fn scratch_root_reports_pinned_mount_after_path_move() {
    let temp = temp();
    let path = temp.path().join("scratch");
    let root = root(&path);
    let mounted_device = root.mounted_device().expect("pinned mount");
    assert!(mounted_device.starts_with("/dev/disk"));
    fs::rename(&path, temp.path().join("moved")).expect("move scratch root");
    assert!(!path.exists());
    assert_eq!(root.mounted_device().expect("pinned mount after move"), mounted_device);
}

#[test]
fn successful_sparse_reservation_materializes_the_entire_scratch_quota() {
    let directory = temp();
    let scratch = tempfile::tempfile_in(directory.path()).expect("scratch");
    let original = scratch.metadata().expect("original identity");
    let mut reservations = 0;
    allocate_scratch_with_reservation_for_test(
        &scratch,
        MATERIALIZED_SCRATCH_BYTES,
        MicroVmStage::Preflight,
        |file, bytes, _| {
            reservations += 1;
            file.set_len(bytes).expect("successful sparse reservation");
            file.sync_all().expect("sync sparse reservation");
            let allocated = file.metadata().expect("sparse metadata").blocks() * STAT_BLOCK_BYTES;
            assert!(allocated < bytes);
            Ok(())
        },
    )
    .expect("materialized reservation");
    assert_eq!(reservations, 1);
    let allocated = scratch.metadata().expect("materialized metadata");
    assert_eq!(allocated.len(), MATERIALIZED_SCRATCH_BYTES);
    assert!(allocated.blocks() * STAT_BLOCK_BYTES >= MATERIALIZED_SCRATCH_BYTES);
    assert_eq!(allocated.dev(), original.dev());
    assert_eq!(allocated.ino(), original.ino());
    let mut contents = vec![1_u8; MATERIALIZED_SCRATCH_BYTES as usize];
    scratch.read_exact_at(&mut contents, 0).expect("read materialized scratch");
    assert_eq!(contents.len() as u64, allocated.len());
    assert!(!contents.is_empty());
    assert!(contents.iter().all(|byte| *byte == 0));
}

#[test]
fn scratch_allocation_admits_bundle_capacity_through_the_guest_disk_ceiling() {
    use agents::conflict_delivery::conflict_bundle_scratch_bytes;
    use agents::microvm::backend::{MAX_GUEST_DISK_BYTES, MAX_SCRATCH_BYTES};
    use shared_types::conflict_agent::MAX_CONFLICT_AGENT_CONTENT_BYTES;

    let bundle_capacity =
        conflict_bundle_scratch_bytes(MAX_SCRATCH_BYTES, MAX_CONFLICT_AGENT_CONTENT_BYTES)
            .expect("bundle capacity");
    assert!(bundle_capacity > MAX_SCRATCH_BYTES);
    assert!(bundle_capacity < MAX_GUEST_DISK_BYTES);
    let directory = temp();
    let scratch = tempfile::tempfile_in(directory.path()).expect("scratch");
    let mut reservations = 0;
    for bytes in [bundle_capacity, MAX_GUEST_DISK_BYTES] {
        assert_eq!(ScratchQuota::new(bytes).expect("guest disk quota").bytes(), bytes);
        for stage in [MicroVmStage::Preflight, MicroVmStage::Boot] {
            let result = allocate_scratch_with_reservation_for_test(
                &scratch,
                bytes,
                stage,
                |_, requested, reservation_stage| {
                    reservations += 1;
                    assert_eq!(requested, bytes);
                    assert_eq!(reservation_stage, stage);
                    Err(Error::MicroVmRefused {
                        stage: reservation_stage,
                        reason: MicroVmRefusal::UnsafeWorktree,
                    })
                },
            );
            assert!(matches!(
                result,
                Err(Error::MicroVmRefused { stage: actual, reason: MicroVmRefusal::UnsafeWorktree })
                    if actual == stage
            ));
        }
    }
    assert_eq!(reservations, 4);
    assert_eq!(scratch.metadata().expect("unallocated scratch").len(), 0);
}

#[test]
fn scratch_allocation_rejects_invalid_capacity_before_reserving() {
    let directory = temp();
    let scratch = tempfile::tempfile_in(directory.path()).expect("scratch");
    let mut refused = 0;
    for bytes in [0, OVER_CEILING_BYTES] {
        for stage in [MicroVmStage::Preflight, MicroVmStage::Boot] {
            assert!(matches!(
                ScratchQuota::new(bytes),
                Err(Error::MicroVmRefused { reason: MicroVmRefusal::DiskLimit, .. })
            ));
            let result =
                allocate_scratch_with_reservation_for_test(&scratch, bytes, stage, |_, _, _| {
                    panic!("invalid capacity must not be reserved")
                });
            assert!(matches!(
                result,
                Err(Error::MicroVmRefused { stage: actual, reason: MicroVmRefusal::DiskLimit })
                    if actual == stage
            ));
            refused += 1;
        }
    }
    assert_eq!(refused, 4);
    assert_eq!(scratch.metadata().expect("unallocated scratch").len(), 0);
}

#[test]
fn scratch_reservation_error_is_not_replaced_by_zero_filling() {
    let directory = temp();
    let scratch = tempfile::tempfile_in(directory.path()).expect("scratch");
    let result = allocate_scratch_with_reservation_for_test(
        &scratch,
        SCRATCH_BYTES,
        MicroVmStage::Boot,
        |_, _, stage| Err(Error::MicroVmRefused { stage, reason: MicroVmRefusal::DiskLimit }),
    );
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused { stage: MicroVmStage::Boot, reason: MicroVmRefusal::DiskLimit })
    ));
    assert_eq!(scratch.metadata().expect("failed allocation metadata").len(), 0);
}

#[test]
fn scratch_materialization_failure_preserves_the_refusal_stage() {
    let directory = temp();
    let writable = tempfile::NamedTempFile::new_in(directory.path()).expect("scratch");
    let readonly = fs::File::open(writable.path()).expect("read-only scratch");
    let result = allocate_scratch_with_reservation_for_test(
        &readonly,
        SCRATCH_BYTES,
        MicroVmStage::Boot,
        |_, bytes, _| {
            writable.as_file().set_len(bytes).expect("successful sparse reservation");
            Ok(())
        },
    );
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused { stage: MicroVmStage::Boot, reason: MicroVmRefusal::DiskLimit })
    ));
    let allocated = readonly.metadata().expect("failed allocation metadata");
    assert_eq!(allocated.len(), SCRATCH_BYTES);
    assert!(allocated.blocks() * STAT_BLOCK_BYTES < SCRATCH_BYTES);
}

#[test]
fn scratch_allocation_rejects_existing_contents_before_reserving() {
    let directory = temp();
    let scratch = tempfile::tempfile_in(directory.path()).expect("scratch");
    scratch.write_all_at(BASE_BYTES, 0).expect("existing data");
    let result = allocate_scratch_with_reservation_for_test(
        &scratch,
        SCRATCH_BYTES,
        MicroVmStage::Preflight,
        |_, _, _| panic!("existing scratch must not be reserved"),
    );
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::DiskLimit
        })
    ));
    let mut contents = vec![0_u8; BASE_BYTES.len()];
    scratch.read_exact_at(&mut contents, 0).expect("original scratch contents");
    assert_eq!(contents, BASE_BYTES);
}

#[test]
fn create_discard_round_trip() {
    let temp = temp();
    let root = root(&temp.path().join("scratch"));
    let base = base(&temp.path().join("base.img"));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    assert!(layer.base_device().read_only());
    assert!(!layer.scratch_device().read_only());
    let mut base_file = layer.base_device().file().try_clone().expect("clone base");
    assert!(base_file.write_all(b"blocked").is_err());
    assert_eq!(
        fs::metadata(temp.path().join("scratch").join(SESSION_A).join("scratch.raw"))
            .expect("scratch")
            .len(),
        SCRATCH_BYTES
    );
    let scratch = fs::metadata(temp.path().join("scratch").join(SESSION_A).join("scratch.raw"))
        .expect("scratch allocation");
    assert!(scratch.blocks() * STAT_BLOCK_BYTES >= SCRATCH_BYTES);
    let second = layer.clone();
    assert!(layer.discard().expect("discard").is_empty());
    assert!(!temp.path().join("scratch").join(SESSION_A).exists());
    assert!(second.discard().expect("second discard").is_empty());
}

#[test]
fn sparse_scratch_allocation_preserves_contents_and_refuses_read_only_files() {
    use std::io::{Seek, SeekFrom};

    let temporary = temp();
    let path = temporary.path().join("scratch.raw");
    let mut scratch = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("scratch file");
    scratch.set_len(MATERIALIZED_SCRATCH_BYTES).expect("sparse length");
    scratch.write_all_at(BASE_BYTES, 0).expect("first extent");
    scratch
        .write_all_at(BASE_BYTES, MATERIALIZED_SCRATCH_BYTES - BASE_BYTES.len() as u64)
        .expect("last extent");
    scratch.sync_all().expect("sync sparse file");
    let before = fs::read(&path).expect("contents before allocation");
    assert_eq!(before.len() as u64, MATERIALIZED_SCRATCH_BYTES);
    assert!(
        scratch.metadata().expect("sparse metadata").blocks() * STAT_BLOCK_BYTES
            < MATERIALIZED_SCRATCH_BYTES
    );
    let cursor = scratch.seek(SeekFrom::Start(BASE_BYTES.len() as u64)).expect("set cursor");
    ensure_scratch_allocation_for_test(&scratch, MATERIALIZED_SCRATCH_BYTES, MicroVmStage::Boot)
        .expect("materialize allocation");
    let after = scratch.metadata().expect("allocated metadata");
    assert_eq!(after.len(), MATERIALIZED_SCRATCH_BYTES);
    assert!(after.blocks() * STAT_BLOCK_BYTES >= MATERIALIZED_SCRATCH_BYTES);
    assert_eq!(fs::read(&path).expect("contents after allocation"), before);
    assert_eq!(scratch.stream_position().expect("cursor after allocation"), cursor);

    scratch.set_len(0).expect("release blocks");
    scratch.set_len(MATERIALIZED_SCRATCH_BYTES).expect("reset sparse length");
    scratch.sync_all().expect("sync sparse reset");
    let unallocated = scratch.metadata().expect("reset allocation");
    assert!(unallocated.blocks() * STAT_BLOCK_BYTES < MATERIALIZED_SCRATCH_BYTES);
    let read_only = fs::File::open(&path).expect("read-only sparse file");
    assert!(matches!(
        ensure_scratch_allocation_for_test(
            &read_only,
            MATERIALIZED_SCRATCH_BYTES,
            MicroVmStage::Boot
        ),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Boot, reason: MicroVmRefusal::DiskLimit })
    ));
    let rejected = read_only.metadata().expect("rejected allocation");
    assert_eq!(rejected.len(), unallocated.len());
    assert_eq!(rejected.blocks(), unallocated.blocks());
}

#[test]
fn environment_publish_stages_inside_cache_root() {
    if let Some(path) = std::env::var_os(CACHE_STAGE_CHILD) {
        let path = PathBuf::from(path);
        let system_temp = path.join("system-temp");
        let data = path.join("data");
        let cache = AgentEnvironmentCache::open(&data).expect("cache");
        let cache_root = data.join("agent-environment-cache");
        let stage = cache.stage_image().expect("stage image");
        assert_eq!(stage.path().parent(), Some(cache_root.as_path()));
        assert_eq!(
            fs::metadata(stage.path()).expect("stage metadata").dev(),
            fs::metadata(&cache_root).expect("cache metadata").dev()
        );
        assert_eq!(fs::read_dir(&system_temp).expect("system temp").count(), 0);
        drop(stage);
        let scratch_root = root(&path.join("scratch"));
        let base_image = base(&path.join("base.img"));
        let layer = ScratchLayer::create(&session(SESSION_A), &scratch_root, &base_image, quota())
            .expect("scratch layer");
        layer.publish_environment(&cache, CACHE_KEY).expect("publish environment");
        assert!(cache.contains(CACHE_KEY).expect("published image"));
        assert_eq!(fs::read_dir(&system_temp).expect("system temp").count(), 0);
        assert!(layer.discard().expect("discard").is_empty());
        return;
    }
    let temp = temp();
    let system_temp = temp.path().join("system-temp");
    fs::create_dir(&system_temp).expect("system temp");
    fs::set_permissions(&system_temp, fs::Permissions::from_mode(0o500)).expect("deny temp writes");
    let status = Command::new(std::env::current_exe().expect("test executable"))
        .arg("environment_publish_stages_inside_cache_root")
        .arg("--nocapture")
        .env(CACHE_STAGE_CHILD, temp.path())
        .env("TMPDIR", &system_temp)
        .status()
        .expect("child status");
    assert!(status.success());
    assert_eq!(fs::read_dir(&system_temp).expect("system temp").count(), 0);
}

#[test]
fn invalid_base_images_are_refused() {
    let temp = temp();
    let root = root(&temp.path().join("scratch"));
    let path = temp.path().join("base.img");
    let good = base(&path);
    let bad_digest = BaseImage::new(path.clone(), [0; 32]);
    assert!(matches!(
        ScratchLayer::create(&session(SESSION_A), &root, &bad_digest, quota()),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestDigest, .. })
    ));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("writable base");
    assert!(matches!(
        ScratchLayer::create(&session(SESSION_A), &root, &good, quota()),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestDigest, .. })
    ));
    let link = temp.path().join("linked.img");
    symlink(&path, &link).expect("symlink");
    let linked = BaseImage::new(link, Sha256::digest(BASE_BYTES).into());
    assert!(matches!(
        ScratchLayer::create(&session(SESSION_A), &root, &linked, quota()),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestDigest, .. })
    ));
}

#[test]
fn installed_base_and_layer_disks_are_read_only_and_survive_reinstall() {
    let temporary = temp();
    let cache = GuestLayerCache::new(temporary.path()).expect("cache");
    let manifest_bytes = b"manifest";
    let kernel_bytes = b"kernel";
    let disk_bytes = BASE_BYTES;
    let manifest_digest = format!("{:x}", Sha256::digest(manifest_bytes));
    let kernel_digest = format!("{:x}", Sha256::digest(kernel_bytes));
    let disk_digest = format!("{:x}", Sha256::digest(disk_bytes));
    let staged = cache.staging(&disk_digest).expect("staging").path().to_path_buf();
    fs::write(staged.join("manifest.json"), manifest_bytes).expect("manifest");
    fs::write(staged.join("kernel"), kernel_bytes).expect("kernel");
    fs::write(staged.join("rootfs.squashfs"), disk_bytes).expect("disk");
    let install = || {
        cache.install_base_view(BaseViewInstall {
            data_dir: temporary.path(),
            staged: &staged,
            manifest_digest: &manifest_digest,
            manifest_bytes: manifest_bytes.len() as u64,
            kernel_digest: &kernel_digest,
            kernel_bytes: kernel_bytes.len() as u64,
            disk_digest: &disk_digest,
            disk_bytes: disk_bytes.len() as u64,
        })
    };
    install().expect("initial base installation");
    let view = temporary.path().join("guest-image/rootfs.squashfs");
    let object = cache.object_path(&disk_digest).expect("base object");
    assert_eq!(fs::metadata(&view).expect("base view mode").mode() & 0o777, GUEST_DISK_FILE_MODE);
    assert_eq!(
        fs::metadata(&object).expect("base object mode").mode() & 0o777,
        GUEST_DISK_FILE_MODE
    );
    let scratch_root = root(&temporary.path().join("scratch"));
    let image = BaseImage::new(view.clone(), Sha256::digest(disk_bytes).into());
    let first = ScratchLayer::create(&session(SESSION_A), &scratch_root, &image, quota())
        .expect("scratch from installed base");
    assert!(first.discard().expect("discard first scratch").is_empty());
    cache
        .install_base_from_view(&disk_digest, disk_bytes.len() as u64)
        .expect("base object from view");
    install().expect("reinstall read-only base view");
    let second = ScratchLayer::create(&session(SESSION_B), &scratch_root, &image, quota())
        .expect("scratch from reinstalled base");
    assert!(second.discard().expect("discard second scratch").is_empty());
    assert_eq!(
        fs::metadata(&view).expect("reinstalled view mode").mode() & 0o777,
        GUEST_DISK_FILE_MODE
    );
    assert_eq!(
        fs::metadata(&object).expect("reinstalled object mode").mode() & 0o777,
        GUEST_DISK_FILE_MODE
    );
    let layer = cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: kernel_digest,
                bytes: kernel_bytes.len() as u64,
                nixpkgs_revision: None,
            },
            &staged.join("kernel"),
        )
        .expect("layer object");
    assert_eq!(
        fs::metadata(layer).expect("layer object mode").mode() & 0o777,
        GUEST_DISK_FILE_MODE
    );
}

#[test]
fn quota_and_existing_session_are_refused() {
    let temp = temp();
    let root = root(&temp.path().join("scratch"));
    let base = base(&temp.path().join("base.img"));
    assert!(matches!(
        ScratchQuota::new(0),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::DiskLimit, .. })
    ));
    assert!(matches!(
        ScratchQuota::new(OVER_CEILING_BYTES),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::DiskLimit, .. })
    ));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    assert!(ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).is_err());
    assert!(layer.discard().expect("discard").is_empty());
}

#[test]
fn undeletable_layer_reports_residue() {
    let temp = temp();
    let root_path = temp.path().join("scratch");
    let root = root(&root_path);
    let base = base(&temp.path().join("base.img"));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    let retry = layer.clone();
    let session_path = root_path.join(SESSION_A);
    fs::write(session_path.join("unexpected"), b"retain").expect("unexpected file");
    fs::set_permissions(&session_path, fs::Permissions::from_mode(0o500))
        .expect("freeze directory");
    let residue = layer.discard().expect("residue report");
    assert!(!residue.is_empty());
    assert!(residue.iter().all(|item| item.kind == ResidueKind::Overlay));
    fs::set_permissions(&session_path, fs::Permissions::from_mode(0o700))
        .expect("restore directory");
    fs::remove_file(session_path.join("unexpected")).expect("remove unexpected file");
    assert!(retry.discard().expect("retry").is_empty());
    assert!(!session_path.exists());
}

#[test]
fn reclaim_only_proven_owned_orphans() {
    let temp = temp();
    let root_path = temp.path().join("scratch");
    let root = root(&root_path);
    let base = base(&temp.path().join("base.img"));
    let live = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("live");
    let _orphan = ScratchLayer::create(&session(SESSION_B), &root, &base, quota()).expect("orphan");
    fs::create_dir(root_path.join(SESSION_C)).expect("unowned");
    let copied_marker = fs::read_to_string(root_path.join(SESSION_B).join(".owner"))
        .expect("read owned marker")
        .replace(SESSION_B, SESSION_C);
    fs::write(root_path.join(SESSION_C).join(".owner"), copied_marker)
        .expect("copy marker for unowned directory");
    fs::write(root_path.join(SESSION_C).join("scratch.raw"), b"unowned").expect("unowned scratch");
    let residues = ScratchLayer::reclaim_orphans(&root, &[session(SESSION_A)]).expect("reclaim");
    assert!(!residues.is_empty());
    assert!(residues.iter().all(|item| item.kind == ResidueKind::Overlay));
    assert!(root_path.join(SESSION_A).exists());
    assert!(!root_path.join(SESSION_B).exists());
    assert!(root_path.join(SESSION_C).exists());
    assert!(live.discard().expect("discard live").is_empty());
}

#[test]
fn reclaim_orphan_after_scratch_staging_crash() {
    let temp = temp();
    let root_path = temp.path().join("scratch");
    let root = root(&root_path);
    let base = base(&temp.path().join("base.img"));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    let scratch_path = layer.scratch_path();
    let device = layer.scratch_device();
    let staged = StagedScratch::create(&scratch_path, device.file()).expect("stage scratch");
    let stage_path = root_path.join(SESSION_A).join(STAGED_SCRATCH_DIRECTORY_NAME);
    let staged_link = stage_path.join(STAGED_SCRATCH_FILE_NAME);
    assert_eq!(staged.path(), stage_path.as_path());
    assert!(staged_link.is_file());
    assert_eq!(
        fs::metadata(&scratch_path).expect("scratch metadata").nlink(),
        STAGED_SCRATCH_LINK_COUNT
    );
    assert_eq!(fs::read_dir(&root_path).expect("session population").count(), 1);
    std::mem::forget(staged);
    let residue = ScratchLayer::reclaim_orphans(&root, &[]).expect("reclaim crashed stage");
    assert!(residue.is_empty());
    assert!(!root_path.join(SESSION_A).exists());
    assert!(!staged_link.exists());
}

#[test]
fn reclaim_orphan_after_empty_scratch_stage_crash() {
    let temp = temp();
    let root_path = temp.path().join("scratch");
    let root = root(&root_path);
    let base = base(&temp.path().join("base.img"));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    let stage_path = root_path.join(SESSION_A).join(STAGED_SCRATCH_DIRECTORY_NAME);
    fs::create_dir(&stage_path).expect("stage directory");
    fs::set_permissions(&stage_path, fs::Permissions::from_mode(0o700))
        .expect("private stage directory");
    assert_eq!(fs::read_dir(&root_path).expect("session population").count(), 1);
    assert_eq!(fs::read_dir(&stage_path).expect("empty stage").count(), 0);
    let residue = ScratchLayer::reclaim_orphans(&root, &[]).expect("reclaim empty stage");
    assert!(residue.is_empty());
    assert!(!root_path.join(SESSION_A).exists());
    assert!(!stage_path.exists());
    assert!(!layer.scratch_path().exists());
}

#[test]
fn reclaim_preserves_unexpected_staging_entry() {
    let temp = temp();
    let root_path = temp.path().join("scratch");
    let root = root(&root_path);
    let base = base(&temp.path().join("base.img"));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    let scratch_path = layer.scratch_path();
    let device = layer.scratch_device();
    let staged = StagedScratch::create(&scratch_path, device.file()).expect("stage scratch");
    let stage_path = staged.path().to_path_buf();
    let unexpected = stage_path.join("unexpected");
    fs::write(&unexpected, b"retain").expect("unexpected stage entry");
    assert_eq!(fs::read_dir(&root_path).expect("session population").count(), 1);
    assert_eq!(fs::read_dir(&stage_path).expect("stage population").count(), 2);
    std::mem::forget(staged);
    let residue = ScratchLayer::reclaim_orphans(&root, &[]).expect("reclaim refused stage");
    assert_eq!(residue.len(), 1);
    assert!(residue.iter().all(|item| item.kind == ResidueKind::Overlay));
    assert!(unexpected.is_file());
    assert!(stage_path.join(STAGED_SCRATCH_FILE_NAME).is_file());
    assert!(scratch_path.is_file());
    fs::remove_file(unexpected).expect("remove unexpected entry");
    assert_eq!(fs::read_dir(&stage_path).expect("retry stage population").count(), 1);
    assert!(ScratchLayer::reclaim_orphans(&root, &[]).expect("retry reclaim").is_empty());
    assert!(!root_path.join(SESSION_A).exists());
}

#[test]
fn swapped_root_is_refused_without_touching_replacement() {
    let temp = temp();
    let root_path = temp.path().join("scratch");
    let root = root(&root_path);
    let base = base(&temp.path().join("base.img"));
    let _orphan = ScratchLayer::create(&session(SESSION_B), &root, &base, quota())
        .expect("orphan before root swap");
    let moved = temp.path().join("moved-scratch");
    fs::rename(&root_path, &moved).expect("move root");
    let replacement = temp.path().join("replacement");
    fs::create_dir(&replacement).expect("replacement");
    symlink(&replacement, &root_path).expect("replace root with symlink");
    assert!(matches!(
        ScratchLayer::create(&session(SESSION_A), &root, &base, quota()),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::UnsafeWorktree, .. })
    ));
    assert!(!replacement.join(SESSION_A).exists());
    assert!(!moved.join(SESSION_A).exists());
    assert!(matches!(
        ScratchLayer::recorded_used_bytes(
            &session(SESSION_B),
            &ScratchLayer::planned_path(&root, &session(SESSION_B))
        ),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::UnsafeWorktree, .. })
    ));
    ScratchLayer::reclaim_orphans(&root, &[]).expect("reclaim pinned root");
    assert!(!moved.join(SESSION_B).exists());
    assert!(!replacement.join(SESSION_B).exists());
}

#[test]
fn base_device_keeps_the_verified_file_after_path_replacement() {
    let temp = temp();
    let root = root(&temp.path().join("scratch"));
    let base_path = temp.path().join("base.img");
    let base = base(&base_path);
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    fs::rename(&base_path, temp.path().join("verified.img")).expect("move verified image");
    fs::write(&base_path, b"unverified replacement").expect("replacement image");
    let mut verified = layer.base_device().file().try_clone().expect("clone verified file");
    let mut bytes = Vec::new();
    verified.read_to_end(&mut bytes).expect("read verified image");
    assert_eq!(bytes, BASE_BYTES);
    assert!(layer.discard().expect("discard").is_empty());
}

#[test]
fn discard_retains_a_replaced_session_directory() {
    let temp = temp();
    let root_path = temp.path().join("scratch");
    let root = root(&root_path);
    let base = base(&temp.path().join("base.img"));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    let retry = layer.clone();
    let original = root_path.join(SESSION_A);
    let moved = root_path.join("moved-session");
    fs::rename(&original, &moved).expect("move session");
    let missing_residue = layer.clone().discard().expect("discard moved session");
    assert_eq!(missing_residue.len(), 1);
    assert!(moved.join("scratch.raw").exists());
    fs::create_dir(&original).expect("replacement session");
    fs::copy(moved.join(".owner"), original.join(".owner")).expect("copy marker");
    fs::write(original.join("scratch.raw"), b"unowned").expect("replacement scratch");
    let residue = layer.discard().expect("discard replacement");
    assert_eq!(residue.len(), 1);
    assert!(original.join("scratch.raw").exists());
    assert!(moved.join("scratch.raw").exists());
    fs::remove_dir_all(&original).expect("remove replacement");
    fs::rename(&moved, &original).expect("restore session");
    assert!(retry.discard().expect("discard restored session").is_empty());
}

#[test]
#[ignore]
fn live_guest_installed_package_is_absent_after_restart_and_layers_are_discarded() {
    let base = PathBuf::from(std::env::var("NGG_MICROVM_BENCH_ROOTFS").expect("guest base"));
    let base_digest = guest_base_digest(&base);
    let worktree = temp();
    live_guest::install_fixture(worktree.path());
    let root = live_guest::external_scratch_root();
    let first =
        live_guest::LiveGuest::start(worktree.path(), &root, &live_guest::fresh_session_id())
            .expect("first native guest");
    let installed = first.command("install").expect("guest install");
    assert_eq!(installed, b"gitvane_guest_fixture:installed\n");
    let first_scratch = first.scratch_path();
    assert!(first_scratch.is_file());
    assert!(first.scratch_used_bytes().expect("scratch usage") > 0);
    let first_scratch = first.stop();
    assert_eq!(guest_base_digest(&base), base_digest);
    assert!(!first_scratch.exists());
    let second =
        live_guest::LiveGuest::start(worktree.path(), &root, &live_guest::fresh_session_id())
            .expect("second native guest");
    assert_eq!(
        second.command("check-absent").expect("guest package check"),
        b"gitvane_guest_fixture:absent\n"
    );
    let second_scratch = second.stop();
    assert_eq!(guest_base_digest(&base), base_digest);
    assert!(!second_scratch.exists());
    let mut checked = 0;
    for path in [first_scratch, second_scratch] {
        checked += 1;
        assert!(!path.parent().expect("layer directory").exists());
    }
    assert!(checked > 0);
}

fn guest_base_digest(path: &Path) -> Vec<u8> {
    let mut image = fs::File::open(path).expect("base image");
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = image.read(&mut buffer).expect("base image bytes");
        if count == 0 {
            return hash.finalize().to_vec();
        }
        hash.update(&buffer[..count]);
    }
}

#[test]
fn failed_live_boot_discards_the_owned_scratch_layer() {
    let temp = temp();
    let root = root(&temp.path().join("scratch"));
    let base = base(&temp.path().join("base.img"));
    let session_id = session(SESSION_A);
    let layer = ScratchLayer::create(&session_id, &root, &base, quota()).expect("scratch layer");
    let scratch = layer.scratch_path();
    assert!(scratch.is_file());
    let failed =
        Error::MicroVmFailed { stage: shared_errors::MicroVmStage::Boot, session_id, cause: None };
    assert!(matches!(
        live_guest::settle_boot::<()>(layer, Err(failed)),
        Err(Error::MicroVmFailed { .. })
    ));
    assert!(!scratch.exists());
    assert!(!scratch.parent().expect("layer directory").exists());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn live_failed_native_session_boot_reaps_the_retained_actor_before_discarding_scratch() {
    let worktree = temp();
    live_guest::install_fixture(worktree.path());
    let root = live_guest::external_scratch_root();
    let session = live_guest::fresh_session_id();
    let (layer, boot) = live_guest::failed_session_start(worktree.path(), &root, &session);
    let scratch = layer.scratch_path();
    assert!(matches!(
        &boot,
        Err(Error::MicroVmFailed { stage: shared_errors::MicroVmStage::Boot, .. })
    ));
    assert!(scratch.is_file());
    assert!(
        agents::microvm::backend::failed_macos_actor_active_for_test(layer.session_id())
            .expect("retained live native actor")
    );
    let session_id = layer.session_id().clone();
    assert!(matches!(
        live_guest::settle_boot(layer, boot),
        Err(Error::MicroVmFailed { stage: shared_errors::MicroVmStage::Boot, .. })
    ));
    assert!(!scratch.exists());
    assert!(!scratch.parent().expect("layer directory").exists());
    assert!(!agents::microvm::backend::stop_failed_macos_boot(&session_id).expect("actor removed"));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn live_failed_preview_launch_reaps_actor_before_discarding_scratch() {
    let worktree = temp();
    live_guest::install_fixture(worktree.path());
    let root = live_guest::external_scratch_root();
    let session = live_guest::fresh_session_id();
    let (layer, boot) = live_guest::failed_session_start(worktree.path(), &root, &session);
    assert!(boot.is_err());
    let scratch = layer.scratch_path();
    let session_id = layer.session_id().clone();
    assert!(
        agents::microvm::backend::failed_macos_actor_active_for_test(&session_id)
            .expect("retained preview actor")
    );
    agents::microvm::preview::discard_failed_preview_launch_for_test(layer)
        .expect("failed preview cleanup");
    assert!(!scratch.exists());
    assert!(!agents::microvm::backend::stop_failed_macos_boot(&session_id).expect("actor removed"));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn live_preview_recovery_reaps_retained_actor_before_reclaiming_layer() {
    use agents::microvm::preview::{PreviewVmOwnership, recover_preview_vm};

    let worktree = temp();
    live_guest::install_fixture(worktree.path());
    let root = live_guest::external_scratch_root();
    let session = live_guest::fresh_session_id();
    let (layer, boot) = live_guest::failed_session_start(worktree.path(), &root, &session);
    assert!(boot.is_err());
    let session_id = layer.session_id().clone();
    let scratch = layer.scratch_path();
    let share = scratch
        .parent()
        .and_then(Path::parent)
        .expect("scratch root")
        .join(format!("gitvane-preview-{}", session_id.as_str()));
    fs::create_dir(&share).expect("preview share");
    fs::set_permissions(&share, fs::Permissions::from_mode(0o700)).expect("share permissions");
    let ownership = PreviewVmOwnership {
        session_id: session_id.clone(),
        share_path: share.clone(),
        scratch_path: scratch.clone(),
        liveness: GuestLiveness::Unknown,
        launched: true,
    };
    assert!(
        agents::microvm::backend::failed_macos_actor_active_for_test(&session_id)
            .expect("retained preview actor")
    );
    drop(layer);
    recover_preview_vm(&ownership).expect("preview recovery");
    assert!(!scratch.exists());
    assert!(!share.exists());
    assert!(!agents::microvm::backend::stop_failed_macos_boot(&session_id).expect("actor removed"));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn live_failed_worker_launch_reaps_actor_before_discarding_scratch() {
    let worktree = temp();
    live_guest::install_fixture(worktree.path());
    let root = live_guest::external_scratch_root();
    let session = live_guest::fresh_session_id();
    let (layer, boot) = live_guest::failed_session_start(worktree.path(), &root, &session);
    assert!(boot.is_err());
    let scratch = layer.scratch_path();
    let session_id = layer.session_id().clone();
    assert!(
        agents::microvm::backend::failed_macos_actor_active_for_test(&session_id)
            .expect("retained worker actor")
    );
    let report = agents::microvm::session::stop_failed_worker_launch_for_test(layer)
        .expect("failed worker cleanup");
    assert!(report.residue.is_empty());
    assert!(!scratch.exists());
    assert!(!agents::microvm::backend::stop_failed_macos_boot(&session_id).expect("actor removed"));
}

#[test]
#[ignore]
fn live_guest_refuses_writes_beyond_scratch_quota_without_growing_host_file() {
    let worktree = temp();
    live_guest::install_fixture(worktree.path());
    let root = live_guest::external_scratch_root();
    let guest =
        live_guest::LiveGuest::start(worktree.path(), &root, &live_guest::fresh_session_id())
            .expect("native guest");
    let scratch = guest.scratch_path();
    let before = fs::metadata(&scratch).expect("scratch allocation");
    assert_eq!(before.len(), LIVE_SCRATCH_BYTES);
    assert_eq!(guest.command("fill-quota").expect("guest quota probe"), b"scratch-quota:refused\n");
    let used = guest.scratch_used_bytes().expect("quota usage");
    assert!(used > 0);
    assert!(used <= LIVE_SCRATCH_BYTES);
    let after = fs::metadata(&scratch).expect("bounded scratch allocation");
    assert!(scratch_allocation_is_bounded(
        before.len(),
        before.blocks(),
        after.len(),
        after.blocks()
    ));
    assert!(!guest.stop().parent().expect("layer directory").exists());
}

fn scratch_allocation_is_bounded(
    before_len: u64,
    before_blocks: u64,
    after_len: u64,
    after_blocks: u64,
) -> bool {
    after_len == before_len && after_blocks <= before_blocks
}

#[test]
fn scratch_allocation_allows_reclaimed_blocks_and_rejects_growth() {
    const CAPACITY_BYTES: u64 = 1024;
    const INITIAL_BLOCKS: u64 = 8;
    assert!(scratch_allocation_is_bounded(
        CAPACITY_BYTES,
        INITIAL_BLOCKS,
        CAPACITY_BYTES,
        INITIAL_BLOCKS - 1
    ));
    assert!(!scratch_allocation_is_bounded(
        CAPACITY_BYTES,
        INITIAL_BLOCKS,
        CAPACITY_BYTES,
        INITIAL_BLOCKS + 1
    ));
    assert!(!scratch_allocation_is_bounded(
        CAPACITY_BYTES,
        INITIAL_BLOCKS,
        CAPACITY_BYTES - 1,
        INITIAL_BLOCKS - 1
    ));
}

#[test]
#[ignore]
fn killed_native_guest_reconciles_layer_and_inventories_files() {
    const CHILD: &str = "GITVANE_GUEST_CRASH_CHILD";
    const WORKTREE: &str = "GITVANE_GUEST_CRASH_WORKTREE";
    const READY: &str = "GITVANE_GUEST_CRASH_READY";
    const ROOT: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
    const SESSION_ENV: &str = "GITVANE_GUEST_CRASH_SESSION";
    if std::env::var_os(CHILD).is_some() {
        let worktree = PathBuf::from(std::env::var_os(WORKTREE).expect("worktree"));
        let root = live_guest::external_scratch_root();
        let session_id = std::env::var(SESSION_ENV).expect("session ID");
        let guest = live_guest::LiveGuest::start(&worktree, &root, &session_id)
            .expect("native guest after preflight");
        guest.command("install").expect("guest install before crash");
        #[cfg(target_os = "linux")]
        let identity = guest.recovery_identity().expect("Linux recovery identity");
        #[cfg(target_os = "macos")]
        let identity = {
            assert!(guest.recovery_identity().is_none());
            String::new()
        };
        let ready = PathBuf::from(std::env::var_os(READY).expect("ready path"));
        fs::write(ready, identity).expect("ready identity");
        loop {
            thread::sleep(Duration::from_secs(1));
        }
    }
    let root_path = PathBuf::from(std::env::var_os(ROOT).expect("external root"));
    let root = ScratchRoot::new(root_path.clone()).expect("external root");
    let session = session(&live_guest::fresh_session_id());
    let worktree = temp();
    live_guest::install_fixture(worktree.path());
    #[cfg(target_os = "macos")]
    {
        let warmup =
            live_guest::LiveGuest::start(worktree.path(), &root, &live_guest::fresh_session_id())
                .expect("native warmup");
        let trace = warmup.boot_trace();
        assert!(!trace.events.is_empty());
        if trace.events.iter().any(|event| {
            matches!(&event.kind, BootTraceKind::TemplateSaveCompleted { domain: None, code: None })
        }) {
            assert!(
                trace
                    .events
                    .iter()
                    .any(|event| matches!(&event.kind, BootTraceKind::TemplateStopped))
            );
            assert!(
                trace
                    .events
                    .iter()
                    .any(|event| matches!(&event.kind, BootTraceKind::TemplateActorReleased))
            );
            assert!(trace.events.iter().any(|event| matches!(
                &event.kind,
                BootTraceKind::TemplateCaptureValidated { .. }
            )));
            assert!(!trace.events.iter().any(|event| {
                matches!(
                    &event.kind,
                    BootTraceKind::TemplateCaptureRejected { issue: TemplateCaptureIssue::Scratch }
                )
            }));
        }
        warmup.stop();
    }
    let root_before = root_entries(&root_path);
    let fixture_before = fs::read(worktree.path().join("guest_filesystem.py")).expect("fixture");
    let package_before =
        fs::read(worktree.path().join("gitvane_guest_fixture.py")).expect("package");
    let ready = worktree.path().join("ready");
    let mut child = Command::new(std::env::current_exe().expect("test executable"))
        .arg("killed_native_guest_reconciles_layer_and_inventories_files")
        .arg("--nocapture")
        .arg("--ignored")
        .env(CHILD, "1")
        .env(WORKTREE, worktree.path())
        .env(READY, &ready)
        .env(ROOT, &root_path)
        .env(SESSION_ENV, session.as_str())
        .spawn()
        .expect("native child");
    let deadline = Instant::now() + Duration::from_secs(120);
    while !ready.exists() {
        assert!(Instant::now() < deadline, "guest boot deadline");
        assert!(child.try_wait().expect("child status").is_none(), "guest child exited");
        thread::sleep(Duration::from_millis(100));
    }
    let identity = fs::read_to_string(&ready).expect("recovery identity");
    let scratch = ScratchLayer::planned_path(&root, &session);
    assert!(scratch.is_file());
    let before =
        fs::read_dir(scratch.parent().expect("layer directory")).expect("layer inventory").count();
    assert!(before > 0);
    let root_during = root_entries(&root_path);
    assert!(root_during.contains(Path::new(session.as_str())));
    assert!(root_during.len() > root_before.len());
    child.kill().expect("kill VMM owner");
    child.wait().expect("reap VMM owner");
    #[cfg(target_os = "macos")]
    assert!(identity.is_empty());
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let mut description = SessionDescription::new(
            AgentRunId::generate().expect("run id"),
            IsolationClass::MicroVm,
            if cfg!(target_arch = "aarch64") {
                GuestArchitecture::Aarch64
            } else {
                GuestArchitecture::X86_64
            },
            "a".repeat(64),
        )
        .expect("description");
        description.session_id = session.clone();
        description.state = MicroVmState::Booting;
        let record = MicroVmRecord {
            session: description,
            run_fence: 1,
            sidecar_digest: None,
            process_identity: serde_json::json!({
                "session_id": session.as_str(),
                "run_fence": 1,
                "backend": if cfg!(target_os = "macos") {
                    format!("pid:{}", child.id())
                } else {
                    identity
                },
            })
            .to_string(),
            scratch_path: scratch.to_str().expect("scratch path").to_owned(),
            worktree_identity: "guest-filesystem-fixture".to_owned(),
            created_at_ms: 0,
            updated_at_ms: 0,
            oauth_revoked_at_ms: None,
            residue: Vec::new(),
        };
        let report = agents::microvm::session::SessionBackend::recover(
            &agents::microvm::session::NativeSessionBackend,
            &record,
            RunAttempt::new(1),
        )
        .expect("native reconcile");
        assert!(report.guest_stopped && report.overlay_removed);
        assert!(report.residue.is_empty());
    }
    assert!(!scratch.exists());
    assert!(!scratch.parent().expect("layer directory").exists());
    let root_after = root_entries(&root_path);
    assert!(root_after.difference(&root_before).next().is_none());
    assert_eq!(root_after, root_before);
    assert_eq!(
        fs::read(worktree.path().join("guest_filesystem.py")).expect("fixture"),
        fixture_before
    );
    assert_eq!(
        fs::read(worktree.path().join("gitvane_guest_fixture.py")).expect("package"),
        package_before
    );
    assert!(!worktree.path().join("site-packages").exists());
}

#[test]
fn blank_scratch_has_zero_usage_before_first_guest_task() {
    let temp = temp();
    let root = root(&temp.path().join("scratch"));
    let base = base(&temp.path().join("base.img"));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    assert_eq!(layer.used_bytes().expect("blank usage"), 0);
    assert_eq!(
        ScratchLayer::recorded_used_bytes(&session(SESSION_A), &layer.scratch_path())
            .expect("recorded blank usage"),
        0
    );
    let mut disk =
        fs::OpenOptions::new().write(true).open(layer.scratch_path()).expect("scratch disk");
    use std::io::{Seek, SeekFrom};
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET)).expect("superblock");
    disk.write_all(&[1]).expect("partial superblock");
    assert!(layer.used_bytes().is_err());
    assert!(layer.discard().expect("discard").is_empty());
}

#[test]
fn zero_superblock_with_data_at_end_has_no_valid_usage() {
    let temp = temp();
    let root = root(&temp.path().join("scratch"));
    let base = base(&temp.path().join("base.img"));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    let mut disk = layer.scratch_device().file().try_clone().expect("disk");
    use std::io::{Seek, SeekFrom};
    disk.seek(SeekFrom::Start(SCRATCH_BYTES - 1)).expect("end of scratch");
    disk.write_all(&[1]).expect("write outside superblock");
    assert!(layer.used_bytes().is_err());
    assert!(ScratchLayer::recorded_used_bytes(&session(SESSION_A), &layer.scratch_path()).is_err());
    assert!(layer.discard().expect("discard").is_empty());
}

#[test]
fn scratch_usage_reads_ext4_blocks_and_rejects_invalid_counts() {
    let temp = temp();
    let root = root(&temp.path().join("scratch"));
    let base = base(&temp.path().join("base.img"));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    let mut disk = layer.scratch_device().file().try_clone().expect("disk");
    use std::io::{Seek, SeekFrom};
    const BLOCK_COUNT_OFFSET: u64 = 4;
    const FREE_COUNT_OFFSET: u64 = 12;
    const BLOCK_SIZE_OFFSET: u64 = 24;
    const MAGIC_OFFSET: u64 = 56;
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET + BLOCK_COUNT_OFFSET)).expect("blocks");
    disk.write_all(&4_u32.to_le_bytes()).expect("blocks");
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET + FREE_COUNT_OFFSET)).expect("free");
    disk.write_all(&3_u32.to_le_bytes()).expect("free");
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET + BLOCK_SIZE_OFFSET)).expect("block size");
    disk.write_all(&0_u32.to_le_bytes()).expect("block size");
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET + MAGIC_OFFSET)).expect("magic");
    disk.write_all(&[0x53, 0xef]).expect("magic");
    assert_eq!(layer.used_bytes().expect("initial usage"), 1024);
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET + FREE_COUNT_OFFSET)).expect("free");
    disk.write_all(&2_u32.to_le_bytes()).expect("free");
    assert_eq!(layer.used_bytes().expect("grown usage"), 2048);
    assert_eq!(
        ScratchLayer::recorded_used_bytes(&session(SESSION_A), &layer.scratch_path())
            .expect("recorded usage"),
        2048
    );
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET + FREE_COUNT_OFFSET)).expect("free");
    disk.write_all(&5_u32.to_le_bytes()).expect("invalid free");
    assert!(layer.used_bytes().is_err());
    assert!(layer.discard().expect("discard").is_empty());
}

static OUTSTANDING_COUNTER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn unreserved_admission_is_bounded_by_headroom_and_outstanding_bytes() {
    use agents::microvm::overlay::admitted_unreserved_total;
    assert_eq!(admitted_unreserved_total(0, 40, 100), Some(40));
    assert_eq!(admitted_unreserved_total(60, 40, 100), Some(100));
    assert_eq!(admitted_unreserved_total(61, 40, 100), None);
    assert_eq!(admitted_unreserved_total(u64::MAX, 1, u64::MAX), None);
    assert_eq!(admitted_unreserved_total(0, 101, 100), None);
}

#[test]
fn unreserved_guard_releases_outstanding_bytes_on_drop() {
    use agents::microvm::overlay::{
        outstanding_unreserved_bytes_for_test, unreserved_allocation_for_test,
    };
    let _serial = OUTSTANDING_COUNTER_LOCK.lock().expect("counter lock");
    let before = outstanding_unreserved_bytes_for_test();
    let allocation = unreserved_allocation_for_test(1, u64::MAX).expect("admitted");
    assert!(outstanding_unreserved_bytes_for_test() > before);
    drop(allocation);
    assert_eq!(outstanding_unreserved_bytes_for_test(), before);
}

#[test]
fn discard_releases_unreserved_bytes_while_clones_survive() {
    use agents::microvm::overlay::{
        outstanding_unreserved_bytes_for_test, unreserved_allocation_for_test,
    };
    let _serial = OUTSTANDING_COUNTER_LOCK.lock().expect("counter lock");
    let temp = temp();
    let root = root(&temp.path().join("scratch"));
    let base = base(&temp.path().join("base.img"));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("layer");
    let retained = layer.clone();
    let before = outstanding_unreserved_bytes_for_test();
    layer
        .hold_allocation_for_test(unreserved_allocation_for_test(1, u64::MAX).expect("admitted"))
        .expect("held");
    assert!(outstanding_unreserved_bytes_for_test() > before);
    layer.discard().expect("discard");
    assert_eq!(outstanding_unreserved_bytes_for_test(), before);
    drop(retained);
    assert_eq!(outstanding_unreserved_bytes_for_test(), before);
}

#[test]
fn layer_and_plan_copy_of_one_unreserved_file_count_its_bytes_once() {
    use agents::microvm::backend::copy_sparse_preallocated_for_test;
    use agents::microvm::overlay::{
        outstanding_unreserved_bytes_for_test, unreserved_allocation_for_test,
    };
    let _serial = OUTSTANDING_COUNTER_LOCK.lock().expect("counter lock");
    let temporary = temp();
    let scratch_root = root(&temporary.path().join("scratch"));
    let image = base(&temporary.path().join("base.img"));
    let session_id = session(SESSION_A);
    let quota = ScratchQuota::new(TEMPLATE_COPY_BYTES).expect("quota");
    let layer = ScratchLayer::create(&session_id, &scratch_root, &image, quota).expect("layer");
    let before = outstanding_unreserved_bytes_for_test();
    layer
        .hold_allocation_for_test(
            unreserved_allocation_for_test(TEMPLATE_COPY_BYTES, u64::MAX).expect("admitted"),
        )
        .expect("held");
    let source = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(temporary.path().join("template-scratch.raw"))
        .expect("template scratch");
    source.set_len(TEMPLATE_COPY_BYTES).expect("template length");
    copy_sparse_preallocated_for_test(&source, layer.scratch_device().file(), &session_id)
        .expect("template scratch copy");
    assert_eq!(outstanding_unreserved_bytes_for_test(), before + TEMPLATE_COPY_BYTES);
    layer.discard().expect("discard");
    assert_eq!(outstanding_unreserved_bytes_for_test(), before);
}
