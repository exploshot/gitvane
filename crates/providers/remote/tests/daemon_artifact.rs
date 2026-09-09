#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use providers_remote::verify_daemon_artifact_bundle;
use sha2::{Digest, Sha256};
use shared_errors::DaemonArtifactError;
use shared_types::daemon_artifact::{
    DaemonArtifactTarget, DAEMON_ARTIFACT_FILENAME, MAX_DAEMON_ARTIFACT_BYTES,
    MAX_DAEMON_ARTIFACT_MANIFEST_BYTES,
};
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;

const VERSION: &str = "1.2.3";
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
        assert!(matches!(
            verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION),
            Err(DaemonArtifactError::UnsafeResource)
        ));
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(matches!(
            verify_daemon_artifact_bundle(&fixture.path, TARGET, VERSION),
            Err(DaemonArtifactError::UnsafeResource)
        ));
        fs::remove_dir(&path).unwrap();
        rustix::fs::mkfifoat(
            rustix::fs::CWD,
            &path,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        )
        .unwrap();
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
