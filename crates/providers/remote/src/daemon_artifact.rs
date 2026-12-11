use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use rustix::fs::{Mode, OFlags, open, openat};
use sha2::{Digest, Sha256};
use shared_errors::{
    DaemonArtifactError, DaemonArtifactProtocolMismatch, DaemonArtifactSearch, Error,
    RemoteConnectError, ResourceDirectorySource, ResourceLocation, SearchedDirectory,
};
use shared_types::daemon_artifact::{
    DAEMON_ARTIFACT_FILENAME, DaemonArtifactManifest, DaemonArtifactTarget,
    MAX_DAEMON_ARTIFACT_MANIFEST_BYTES, decode_daemon_artifact_manifest,
};
use shared_types::resource_trust::unwritable_by_others_file;

const MANIFEST_FILENAME: &str = "manifest.json";
const REJECTED_TARGET_SEPARATOR: &str = ", ";

/// Every daemon target this workspace's manifest schema can express.
/// Only a subset may have a bundle directory on disk for a given build
/// (see NGG-269): a missing target directory is normal, not an error.
pub const DAEMON_ARTIFACT_TARGETS: [DaemonArtifactTarget; 3] = [
    DaemonArtifactTarget::X86_64UnknownLinuxMusl,
    DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
    DaemonArtifactTarget::Aarch64AppleDarwin,
];

pub struct VerifiedDaemonArtifact {
    manifest: DaemonArtifactManifest,
    bytes: Vec<u8>,
}

impl VerifiedDaemonArtifact {
    pub fn manifest(&self) -> &DaemonArtifactManifest {
        &self.manifest
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

pub fn verify_daemon_artifact_bundle(
    path: &Path,
    target: DaemonArtifactTarget,
    expected_version: &str,
) -> Result<VerifiedDaemonArtifact, DaemonArtifactError> {
    let directory = directory(path)?;
    let manifest_file = regular_file(&directory, MANIFEST_FILENAME)?;
    let manifest_bytes = read_limited(manifest_file, MAX_DAEMON_ARTIFACT_MANIFEST_BYTES as u64)?;
    let manifest = decode_daemon_artifact_manifest(&manifest_bytes, expected_version)?;
    if manifest.target() != target {
        return Err(DaemonArtifactError::TargetMismatch);
    }
    let binary = regular_file(&directory, DAEMON_ARTIFACT_FILENAME)?;
    if binary.metadata().map_err(|source| io("inspect_binary", source))?.len()
        != manifest.byte_length()
    {
        return Err(DaemonArtifactError::InvalidLength);
    }
    let bytes = read_limited(binary, manifest.byte_length())?;
    if bytes.len() as u64 != manifest.byte_length() {
        return Err(DaemonArtifactError::InvalidLength);
    }
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if digest != manifest.sha256() {
        return Err(DaemonArtifactError::DigestMismatch);
    }
    Ok(VerifiedDaemonArtifact { manifest, bytes })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedDaemonArtifact {
    target: DaemonArtifactTarget,
    protocol_mismatch: Option<DaemonArtifactProtocolMismatch>,
}

impl RejectedDaemonArtifact {
    pub fn new(
        target: DaemonArtifactTarget,
        protocol_mismatch: Option<DaemonArtifactProtocolMismatch>,
    ) -> Self {
        Self { target, protocol_mismatch }
    }

    pub fn target(&self) -> DaemonArtifactTarget {
        self.target
    }

    pub fn protocol_mismatch(&self) -> Option<DaemonArtifactProtocolMismatch> {
        self.protocol_mismatch
    }
}

pub fn daemon_artifact_unavailability(
    rejected: &[RejectedDaemonArtifact],
    search: &DaemonArtifactSearch,
) -> Error {
    let Some(first) = rejected.first() else {
        return Error::RemoteDaemonArtifactUnavailable { search: search.clone() };
    };
    let protocol_mismatch = rejected
        .iter()
        .all(|rejection| rejection.protocol_mismatch == first.protocol_mismatch)
        .then_some(first.protocol_mismatch)
        .flatten();
    let target = rejected
        .iter()
        .map(|rejection| rejection.target.as_str())
        .collect::<Vec<_>>()
        .join(REJECTED_TARGET_SEPARATOR);
    Error::RemoteDaemonArtifactIncompatible { target, protocol_mismatch }
}

pub fn select_daemon_artifact(
    artifacts: &[Arc<VerifiedDaemonArtifact>],
    rejected: &[RejectedDaemonArtifact],
    host_target: DaemonArtifactTarget,
) -> Result<Arc<VerifiedDaemonArtifact>, RemoteConnectError> {
    if let Some(artifact) =
        artifacts.iter().find(|artifact| artifact.manifest().target() == host_target)
    {
        return Ok(Arc::clone(artifact));
    }
    match rejected.iter().find(|rejection| rejection.target == host_target) {
        Some(rejection) => Err(Error::RemoteDaemonArtifactIncompatible {
            target: rejection.target.as_str().to_owned(),
            protocol_mismatch: rejection.protocol_mismatch,
        }
        .into()),
        None => {
            Err(Error::RemoteDaemonArtifactMissing { target: host_target.as_str().to_owned() }
                .into())
        }
    }
}

#[derive(Default)]
pub struct DaemonArtifactCatalog {
    pub artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
    pub rejected: Vec<RejectedDaemonArtifact>,
    pub search: DaemonArtifactSearch,
}

impl DaemonArtifactCatalog {
    pub fn require_artifacts(self) -> Result<Vec<Arc<VerifiedDaemonArtifact>>, Error> {
        if self.artifacts.is_empty() {
            return Err(daemon_artifact_unavailability(&self.rejected, &self.search));
        }
        Ok(self.artifacts)
    }
}

/// Returns the verified targets under `base_dir`; a missing directory is
/// skipped (see NGG-269) and a failing one is logged and reported as
/// rejected, never trusted (see NGG-2210).
pub fn load_daemon_artifact_catalog(
    base_dir: &Path,
    source: ResourceDirectorySource,
    expected_version: &str,
) -> DaemonArtifactCatalog {
    load_daemon_artifact_catalog_for_targets(
        base_dir,
        source,
        expected_version,
        &DAEMON_ARTIFACT_TARGETS,
    )
}

pub fn load_daemon_artifact_catalog_for_targets(
    base_dir: &Path,
    source: ResourceDirectorySource,
    expected_version: &str,
    targets: &[DaemonArtifactTarget],
) -> DaemonArtifactCatalog {
    let mut catalog = DaemonArtifactCatalog::default();
    catalog.search.location =
        ResourceLocation::Searched(SearchedDirectory { path: base_dir.to_path_buf(), source });
    for &target in targets {
        let bundle_dir = base_dir.join(target.as_str());
        match verify_daemon_artifact_bundle(&bundle_dir, target, expected_version) {
            Ok(artifact) => catalog.artifacts.push(Arc::new(artifact)),
            Err(DaemonArtifactError::Absent { .. }) => {
                catalog.search.absent_targets.push(target.as_str());
            }
            Err(error) => {
                eprintln!(
                    "daemon artifact bundle rejected: target={} path={} error={error}",
                    target.as_str(),
                    bundle_dir.display()
                );
                let protocol_mismatch = match &error {
                    DaemonArtifactError::UnsupportedProtocol(mismatch) => Some(*mismatch),
                    _ => None,
                };
                catalog.rejected.push(RejectedDaemonArtifact::new(target, protocol_mismatch));
            }
        }
    }
    catalog
}

fn directory(path: &Path) -> Result<File, DaemonArtifactError> {
    if !path.is_absolute() {
        return Err(DaemonArtifactError::UnsafeResource);
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut parts = path.components();
    if !matches!(parts.next(), Some(Component::RootDir)) {
        return Err(DaemonArtifactError::UnsafeResource);
    }
    let Some(Component::Normal(first)) = parts.next() else {
        return Err(DaemonArtifactError::UnsafeResource);
    };
    let first_path = PathBuf::from("/").join(first);
    let mut directory = File::from(
        open(first_path.as_path(), flags, Mode::empty())
            .map_err(|error| directory_error(path, error.into()))?,
    );
    for part in parts {
        match part {
            Component::Normal(name) => {
                directory = File::from(
                    openat(&directory, name, flags, Mode::empty())
                        .map_err(|error| directory_error(path, error.into()))?,
                );
            }
            _ => return Err(DaemonArtifactError::UnsafeResource),
        }
    }
    Ok(directory)
}

fn directory_error(path: &Path, source: std::io::Error) -> DaemonArtifactError {
    match source.kind() {
        std::io::ErrorKind::NotFound => DaemonArtifactError::Absent { path: path.to_path_buf() },
        std::io::ErrorKind::PermissionDenied => {
            DaemonArtifactError::Denied { path: path.to_path_buf() }
        }
        _ => io("open_directory", source),
    }
}

fn regular_file(directory: &File, name: &str) -> Result<File, DaemonArtifactError> {
    let file = File::from(
        openat(
            directory,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|error| io("open_resource", error.into()))?,
    );
    let metadata = file.metadata().map_err(|source| io("inspect_resource", source))?;
    if !unwritable_by_others_file(&metadata, rustix::process::geteuid().as_raw()) {
        return Err(DaemonArtifactError::UnsafeResource);
    }
    Ok(file)
}

fn read_limited(file: File, maximum: u64) -> Result<Vec<u8>, DaemonArtifactError> {
    let mut bytes = Vec::new();
    file.take(maximum + 1).read_to_end(&mut bytes).map_err(|source| io("read_resource", source))?;
    Ok(bytes)
}

fn io(operation: &'static str, source: std::io::Error) -> DaemonArtifactError {
    DaemonArtifactError::Io { operation, source }
}
