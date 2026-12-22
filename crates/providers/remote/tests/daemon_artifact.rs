#![cfg(unix)]

use providers_remote::{
    load_daemon_artifact_catalog_for_targets, select_daemon_artifact, verify_daemon_artifact_bundle,
};
use sha2::{Digest, Sha256};
use shared_errors::{
    DaemonArtifactError, DaemonArtifactProtocolMismatch, Error, RemoteConnectError,
    ResourceDirectorySource,
};
use shared_types::daemon_artifact::{
    DAEMON_ARTIFACT_FILENAME, DaemonArtifactTarget, MAX_DAEMON_ARTIFACT_BYTES,
    MAX_DAEMON_ARTIFACT_MANIFEST_BYTES,
};
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const VERSION: &str = "1.2.3";
const SOURCE: ResourceDirectorySource = ResourceDirectorySource::Argument;
const TARGET: DaemonArtifactTarget = DaemonArtifactTarget::Aarch64UnknownLinuxMusl;
const CONTENT: &[u8] = b"immutable fixture bytes; actual executable tested by artifact pipeline";

struct Fixture {
    _root: tempfile::TempDir,
    path: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let fixture = Self { _root: root, path };
        fs::write(fixture.path.join(DAEMON_ARTIFACT_FILENAME), CONTENT).unwrap();
        fixture.manifest(CONTENT.len() as u64);
        fixture
    }

    fn manifest(&self, length: u64) {
        let manifest = serde_json::json!({
            "schemaVersion": 1,
            "product": "gitvane-daemon",
            "binaryVersion": VERSION,
            "protocolVersion": REMOTE_PROTOCOL_VERSION,
            "target": TARGET,
            "byteLength": length,
            "sha256": format!("{:x}", Sha256::digest(CONTENT)),
        });
        fs::write(self.path.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    }
}

#[test]
fn verified_artifact_retains_exact_snapshot_after_source_replacement_and_mutation() {
    let fixture = Fixture::new();
    let verified = verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION).unwrap();
    assert_eq!(verified.bytes(), CONTENT);
    assert_eq!(verified.manifest().byte_length(), CONTENT.len() as u64);
    assert_eq!(verified.manifest().target(), TARGET);
    assert_eq!(verified.manifest().binary_version(), VERSION);
    let binary = fixture.path.join(DAEMON_ARTIFACT_FILENAME);
    fs::write(&binary, b"in-place source mutation").unwrap();
    assert_eq!(verified.bytes(), CONTENT);
    fs::remove_file(&binary).unwrap();
    fs::write(&binary, b"replacement inode").unwrap();
    fs::remove_file(fixture.path.join("manifest.json")).unwrap();
    assert_eq!(verified.bytes(), CONTENT);
}

#[test]
fn artifact_verification_rejects_corruption_length_target_and_version_mismatches() {
    let fixture = Fixture::new();
    let wrong_target = DaemonArtifactTarget::X86_64UnknownLinuxMusl;
    assert!(matches!(
        verify_daemon_artifact_bundle(&fixture.path, wrong_target, VERSION),
        Err(DaemonArtifactError::TargetMismatch)
    ));
    assert!(matches!(
        verify_daemon_artifact_bundle(&fixture.path, TARGET, "9.9.9"),
        Err(DaemonArtifactError::VersionMismatch)
    ));
    fs::write(fixture.path.join(DAEMON_ARTIFACT_FILENAME), vec![b'x'; CONTENT.len()]).unwrap();
    assert!(matches!(
        verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION),
        Err(DaemonArtifactError::DigestMismatch)
    ));
    fs::write(fixture.path.join(DAEMON_ARTIFACT_FILENAME), b"short").unwrap();
    assert!(matches!(
        verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION),
        Err(DaemonArtifactError::InvalidLength)
    ));
    fixture.manifest(MAX_DAEMON_ARTIFACT_BYTES + 1);
    assert!(matches!(
        verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION),
        Err(DaemonArtifactError::InvalidLength)
    ));
    fs::write(
        fixture.path.join("manifest.json"),
        vec![b' '; MAX_DAEMON_ARTIFACT_MANIFEST_BYTES + 1],
    )
    .unwrap();
    assert!(matches!(
        verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION),
        Err(DaemonArtifactError::ManifestTooLarge)
    ));
}

#[test]
fn artifact_verification_rejects_missing_links_directories_and_fifos_without_blocking() {
    let fixture = Fixture::new();
    let resources: Vec<_> =
        fs::read_dir(&fixture.path).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(resources.len(), 2);
    for resource in resources {
        let path = fixture.path.join(&resource);
        let backup = fixture.path.join("backup");
        fs::rename(&path, &backup).unwrap();
        let missing = verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION);
        let Err(error) = missing else { panic!("a removed resource cannot verify") };
        let DaemonArtifactError::Io { operation, source } = &error else {
            panic!("expected an io refusal, got {error:?}")
        };
        assert_eq!(*operation, "open_resource");
        assert_eq!(source.kind(), std::io::ErrorKind::NotFound, "{source:?}");
        symlink(&backup, &path).unwrap();
        let linked_resource = verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION);
        let Err(error) = linked_resource else { panic!("a symlinked resource cannot verify") };
        let DaemonArtifactError::Io { operation, source } = &error else {
            panic!("expected an io refusal, got {error:?}")
        };
        assert_eq!(*operation, "open_resource");
        assert_eq!(
            source.raw_os_error(),
            Some(rustix::io::Errno::LOOP.raw_os_error()),
            "a symlinked resource must be refused unfollowed: {source:?}"
        );
        fs::remove_file(&path).unwrap();
        fs::hard_link(&backup, &path).unwrap();
        let hard_linked = verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION);
        if rustix::process::geteuid().is_root() {
            let refusal = hard_linked.err();
            assert!(refusal.is_none(), "root-owned hard links are trusted: {refusal:?}");
        } else {
            assert!(matches!(hard_linked, Err(DaemonArtifactError::UnsafeResource)));
        }
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(matches!(
            verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION),
            Err(DaemonArtifactError::UnsafeResource)
        ));
        fs::remove_dir(&path).unwrap();
        make_fifo(&path);
        let started = Instant::now();
        assert!(matches!(
            verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION),
            Err(DaemonArtifactError::UnsafeResource)
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        fs::remove_file(&path).unwrap();
        fs::rename(&backup, &path).unwrap();
    }
    assert_eq!(
        verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION).unwrap().bytes(),
        CONTENT
    );
}

#[test]
fn artifact_verification_refuses_relative_parent_and_symlink_directory_components() {
    let fixture = Fixture::new();
    assert!(matches!(
        verify_daemon_artifact_bundle(std::path::Path::new("relative"), TARGET, VERSION),
        Err(DaemonArtifactError::UnsafeResource)
    ));
    let parent_component = verify_daemon_artifact_bundle(&fixture.path.join(".."), TARGET, VERSION);
    let Err(error) = parent_component else { panic!("a parent-dir component cannot verify") };
    assert!(
        matches!(error, DaemonArtifactError::UnsafeResource),
        "expected UnsafeResource, got {error:?}"
    );
    let parent = tempfile::tempdir().unwrap();
    let parent = parent.path().canonicalize().unwrap();
    symlink(&fixture.path, parent.join("linked")).unwrap();
    let linked = verify_daemon_artifact_bundle(&parent.join("linked"), TARGET, VERSION);
    let error = match linked {
        Err(error) => error,
        Ok(_) => panic!("a symlinked bundle directory cannot verify"),
    };
    let DaemonArtifactError::Io { operation, source } = &error else {
        panic!("expected an io refusal, got {error:?}")
    };
    assert_eq!(*operation, "open_directory");
    assert_eq!(
        source.raw_os_error(),
        Some(rustix::io::Errno::NOTDIR.raw_os_error()),
        "a symlinked directory component must be refused unfollowed: {source:?}"
    );
    let linked_child = verify_daemon_artifact_bundle(&parent.join("linked/child"), TARGET, VERSION);
    let Err(error) = linked_child else {
        panic!("a symlinked intermediate component cannot verify")
    };
    let DaemonArtifactError::Io { operation, source } = &error else {
        panic!("expected an io refusal, got {error:?}")
    };
    assert_eq!(*operation, "open_directory");
    assert_eq!(
        source.raw_os_error(),
        Some(rustix::io::Errno::NOTDIR.raw_os_error()),
        "an unfollowed symlink directory component must yield ENOTDIR: {source:?}"
    );
}

#[test]
fn missing_bundle_root_is_typed_absent() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let missing = base.join("daemon-bundles").join(TARGET.as_str());
    assert!(!missing.exists());
    assert!(matches!(
        verify_daemon_artifact_bundle(&missing, TARGET, VERSION),
        Err(DaemonArtifactError::Absent { path }) if path == missing
    ));
}

fn manifest_json(target: DaemonArtifactTarget, byte_length: u64, sha256: String) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 1,
        "product": "gitvane-daemon",
        "binaryVersion": VERSION,
        "protocolVersion": REMOTE_PROTOCOL_VERSION,
        "target": target,
        "byteLength": byte_length,
        "sha256": sha256,
    }))
    .unwrap()
}

fn stale_protocol_manifest(target: DaemonArtifactTarget, protocol: u16) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 1,
        "product": "gitvane-daemon",
        "binaryVersion": VERSION,
        "protocolVersion": protocol,
        "target": target,
        "byteLength": CONTENT.len(),
        "sha256": format!("{:x}", Sha256::digest(CONTENT)),
    }))
    .unwrap()
}

#[test]
fn a_stale_protocol_bundle_is_rejected_not_absent_and_maps_to_incompatible() {
    let stale_protocol = REMOTE_PROTOCOL_VERSION + 1;
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let target = DaemonArtifactTarget::X86_64UnknownLinuxMusl;
    let target_dir = base.join(target.as_str());
    fs::create_dir(&target_dir).unwrap();
    fs::write(target_dir.join(DAEMON_ARTIFACT_FILENAME), CONTENT).unwrap();
    fs::write(target_dir.join("manifest.json"), stale_protocol_manifest(target, stale_protocol))
        .unwrap();
    let catalog = load_daemon_artifact_catalog_for_targets(&base, SOURCE, VERSION, &[target]);
    assert!(catalog.artifacts.is_empty());
    assert_eq!(catalog.rejected.len(), 1);
    assert_eq!(catalog.rejected[0].target(), target);
    let expected_mismatch =
        DaemonArtifactProtocolMismatch { found: stale_protocol, expected: REMOTE_PROTOCOL_VERSION };
    assert_eq!(catalog.rejected[0].protocol_mismatch(), Some(expected_mismatch));
    assert!(matches!(
        catalog.require_artifacts(),
        Err(Error::RemoteDaemonArtifactIncompatible { target: reported, protocol_mismatch })
            if reported == target.as_str() && protocol_mismatch == Some(expected_mismatch)
    ));
}

fn partial_catalog(
    base: &Path,
) -> (DaemonArtifactTarget, DaemonArtifactTarget, providers_remote::DaemonArtifactCatalog) {
    let verified = TARGET;
    let stale = DaemonArtifactTarget::X86_64UnknownLinuxMusl;
    let verified_dir = base.join(verified.as_str());
    fs::create_dir(&verified_dir).unwrap();
    fs::write(verified_dir.join(DAEMON_ARTIFACT_FILENAME), CONTENT).unwrap();
    fs::write(
        verified_dir.join("manifest.json"),
        manifest_json(verified, CONTENT.len() as u64, format!("{:x}", Sha256::digest(CONTENT))),
    )
    .unwrap();
    let stale_dir = base.join(stale.as_str());
    fs::create_dir(&stale_dir).unwrap();
    fs::write(stale_dir.join(DAEMON_ARTIFACT_FILENAME), CONTENT).unwrap();
    fs::write(
        stale_dir.join("manifest.json"),
        stale_protocol_manifest(stale, REMOTE_PROTOCOL_VERSION + 1),
    )
    .unwrap();
    let catalog =
        load_daemon_artifact_catalog_for_targets(base, SOURCE, VERSION, &[verified, stale]);
    (verified, stale, catalog)
}

#[test]
fn a_host_on_a_rejected_target_is_incompatible_even_when_another_target_verifies() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let (verified, stale, catalog) = partial_catalog(&base);
    assert_eq!(catalog.artifacts.len(), 1);
    assert_eq!(catalog.rejected.len(), 1);
    let expected_mismatch = DaemonArtifactProtocolMismatch {
        found: REMOTE_PROTOCOL_VERSION + 1,
        expected: REMOTE_PROTOCOL_VERSION,
    };
    assert!(matches!(
        select_daemon_artifact(&catalog.artifacts, &catalog.rejected, stale),
        Err(RemoteConnectError::Protocol(Error::RemoteDaemonArtifactIncompatible {
            target,
            protocol_mismatch,
        })) if target == stale.as_str() && protocol_mismatch == Some(expected_mismatch)
    ));
    let selected = select_daemon_artifact(&catalog.artifacts, &catalog.rejected, verified).unwrap();
    assert_eq!(selected.manifest().target(), verified);
}

const FIFO_PERMISSIONS: libc::mode_t = 0o600;

fn make_fifo(path: &std::path::Path) {
    let path = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()))
        .expect("fifo path");
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), FIFO_PERMISSIONS) }, 0);
}
