use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal};
use std::fs;
use std::io::Write;
use store::guest_layer_cache::{GuestLayerCache, InstalledGuestLayer};

const PINNED: &[u8] = b"pinned";

#[test]
fn growing_source_is_rejected_before_install() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    let digest = format!("{:x}", Sha256::digest(PINNED));
    fs::write(&source, PINNED).expect("source");
    let layer = InstalledGuestLayer {
        name: "codex".to_owned(),
        sha256: digest,
        bytes: PINNED.len() as u64,
        nixpkgs_revision: None,
    };
    let object = cache.install(layer.clone(), &source).expect("initial install");
    fs::OpenOptions::new()
        .append(true)
        .open(&source)
        .expect("source")
        .write_all(b"extra")
        .expect("grow source");
    let result = cache.install(layer, &source);
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestDigest, .. })
    ));
    assert_eq!(fs::read(object).expect("installed object"), PINNED);
}
