use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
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
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, microvm::ResidueKind};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use shared_types::agent_runtime::{AgentRunId, IsolationClass, RunAttempt};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use shared_types::microvm::{GuestArchitecture, MicroVmState, SessionDescription};
#[cfg(target_os = "macos")]
use shared_types::preview::GuestLiveness;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use store::MicroVmRecord;
use store::guest_layer_cache::{
    BaseViewInstall, GUEST_DISK_FILE_MODE, GuestLayerCache, InstalledGuestLayer,
};

const SESSION_A: &str = "0123456789abcdef0123456789abcdef";
const SESSION_B: &str = "fedcba9876543210fedcba9876543210";
const SESSION_C: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SCRATCH_BYTES: u64 = 4096;
const TEMPLATE_COPY_BYTES: u64 = 4 * 1024 * 1024;
const OVER_CEILING_BYTES: u64 = agents::microvm::backend::MAX_GUEST_DISK_BYTES + 1;
const BASE_BYTES: &[u8] = b"small fake ext4 rootfs";
const STAT_BLOCK_BYTES: u64 = 512;
const LIVE_SCRATCH_BYTES: u64 = 512 * 1024 * 1024;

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
    for path in [first_scratch, second_scratch] {
        assert!(!path.parent().expect("layer directory").exists());
    }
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
