use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use agents::microvm::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, microvm::ResidueKind};

const SESSION_A: &str = "0123456789abcdef0123456789abcdef";
const SESSION_B: &str = "fedcba9876543210fedcba9876543210";
const SESSION_C: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SCRATCH_BYTES: u64 = 4096;
const OVER_CEILING_BYTES: u64 = 65 * 1024 * 1024 * 1024;
const BASE_BYTES: &[u8] = b"small fake ext4 rootfs";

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

#[test]
fn create_discard_round_trip() {
    let temp = temp();
    let root = root(&temp.path().join("scratch"));
    let base = base(&temp.path().join("base.img"));
    let layer = ScratchLayer::create(&session(SESSION_A), &root, &base, quota()).expect("create");
    assert!(layer.base_device().read_only());
    assert!(!layer.scratch_device().read_only());
    assert_eq!(
        fs::metadata(temp.path().join("scratch").join(SESSION_A).join("scratch.raw"))
            .expect("scratch")
            .len(),
        SCRATCH_BYTES
    );
    let second = layer.clone();
    assert!(layer.discard().expect("discard").is_empty());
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
    let residues = ScratchLayer::reclaim_orphans(&root, &[session(SESSION_A)]).expect("reclaim");
    assert!(!residues.is_empty());
    assert!(residues.iter().all(|item| item.kind == ResidueKind::Overlay));
    assert!(root_path.join(SESSION_A).exists());
    assert!(!root_path.join(SESSION_B).exists());
    assert!(root_path.join(SESSION_C).exists());
    assert!(live.discard().expect("discard live").is_empty());
}
