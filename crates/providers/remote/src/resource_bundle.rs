use rustix::fs::{Mode, OFlags, open, openat};
use serde_json::Value;
use sha2::{Digest, Sha256};
use shared_errors::RemoteConnectError;
use shared_types::daemon_artifact::DaemonArtifactTarget;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};

const GUEST_DIRECTORY: &str = "guest-image";
const SIDECAR_DIRECTORY: &str = "sidecars";
const MANIFEST: &str = "manifest.json";
const KERNEL: &str = "kernel";
const ROOTFS: &str = "rootfs.img.gz";
const CLOUD_HYPERVISOR: &str = "cloud-hypervisor";
const VIRTIOFSD: &str = "virtiofsd";
const MAX_MANIFEST: u64 = 1024 * 1024;
const MAX_KERNEL: u64 = 1024 * 1024 * 1024;
const MAX_ROOTFS: u64 = 4 * 1024 * 1024 * 1024;
const MAX_SIDECAR: u64 = 1024 * 1024 * 1024;
const READ_CHUNK: usize = 64 * 1024;
const SINGLE_LINK: u64 = 1;

pub struct VerifiedResourceFile {
    pub(crate) name: &'static str,
    pub(crate) length: u64,
    pub(crate) digest: String,
    pub(crate) file: File,
}

pub struct VerifiedResourceBundle {
    files: Vec<VerifiedResourceFile>,
}

impl VerifiedResourceBundle {
    pub fn open(path: &Path, target: DaemonArtifactTarget) -> Result<Self, RemoteConnectError> {
        let root = directory(path)?;
        let guest = child_directory(&root, GUEST_DIRECTORY)?;
        let guest_manifest =
            verified_file(&guest, MANIFEST, "guest-image/manifest.json", MAX_MANIFEST)?;
        let manifest = parse_manifest(&guest_manifest)?;
        let architecture = match target.arch() {
            "aarch64" => "aarch64-linux",
            "x86_64" => "x86_64-linux",
            _ => return Err(unavailable()),
        };
        if manifest.get("arch").and_then(Value::as_str) != Some(architecture) {
            return Err(unavailable());
        }
        let kernel = verified_file(&guest, KERNEL, "guest-image/kernel", MAX_KERNEL)?;
        let rootfs = verified_file(&guest, ROOTFS, "guest-image/rootfs.img.gz", MAX_ROOTFS)?;
        ensure_digest(&manifest, "kernelSha256", &kernel)?;
        ensure_digest(&manifest, "rootfsSha256", &rootfs)?;
        let mut files = vec![kernel, rootfs, guest_manifest];
        if target.os() == "linux" {
            let sidecars = child_directory(&root, SIDECAR_DIRECTORY)?;
            let sidecar_manifest =
                verified_file(&sidecars, MANIFEST, "sidecars/manifest.json", MAX_MANIFEST)?;
            let sidecar_data = parse_manifest(&sidecar_manifest)?;
            if sidecar_data.get("arch").and_then(Value::as_str) != Some(architecture) {
                return Err(unavailable());
            }
            let binaries = sidecar_data
                .get("binaries")
                .and_then(Value::as_array)
                .filter(|entries| entries.len() == 2)
                .ok_or_else(unavailable)?;
            for name in [CLOUD_HYPERVISOR, VIRTIOFSD] {
                let matching: Vec<_> = binaries
                    .iter()
                    .filter(|entry| entry.get("name").and_then(Value::as_str) == Some(name))
                    .collect();
                if matching.len() != 1 {
                    return Err(unavailable());
                }
                let remote_name = if name == CLOUD_HYPERVISOR {
                    "sidecars/cloud-hypervisor"
                } else {
                    "sidecars/virtiofsd"
                };
                let file = verified_file(&sidecars, name, remote_name, MAX_SIDECAR)?;
                ensure_digest(matching[0], "sha256", &file)?;
                if matching[0].get("byteLength").and_then(Value::as_u64) != Some(file.length) {
                    return Err(unavailable());
                }
                files.push(file);
            }
            files.push(sidecar_manifest);
        }
        Ok(Self { files })
    }

    pub(crate) fn into_files(self) -> Vec<VerifiedResourceFile> {
        self.files
    }
}

fn unavailable() -> RemoteConnectError {
    RemoteConnectError::ResourceBundleUnavailable
}

fn directory(path: &Path) -> Result<File, RemoteConnectError> {
    if !path.is_absolute() {
        return Err(unavailable());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut current = File::from(open("/", flags, Mode::empty()).map_err(|_| unavailable())?);
    for part in path.components() {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => {
                current = File::from(
                    openat(&current, name, flags, Mode::empty()).map_err(|_| unavailable())?,
                );
            }
            _ => return Err(unavailable()),
        }
    }
    Ok(current)
}

fn child_directory(parent: &File, name: &str) -> Result<File, RemoteConnectError> {
    Ok(File::from(
        openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| unavailable())?,
    ))
}

fn verified_file(
    parent: &File,
    name: &'static str,
    remote_name: &'static str,
    maximum: u64,
) -> Result<VerifiedResourceFile, RemoteConnectError> {
    let mut file = File::from(
        openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|_| unavailable())?,
    );
    let metadata = file.metadata().map_err(|_| unavailable())?;
    if !metadata.is_file()
        || metadata.len() == 0
        || metadata.len() > maximum
        || metadata.nlink() != SINGLE_LINK
    {
        return Err(unavailable());
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; READ_CHUNK];
    loop {
        let count = file.read(&mut buffer).map_err(|_| unavailable())?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    std::io::Seek::rewind(&mut file).map_err(|_| unavailable())?;
    Ok(VerifiedResourceFile {
        name: remote_name,
        length: metadata.len(),
        digest: format!("{:x}", hasher.finalize()),
        file,
    })
}

fn parse_manifest(file: &VerifiedResourceFile) -> Result<Value, RemoteConnectError> {
    let mut file = file.file.try_clone().map_err(|_| unavailable())?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|_| unavailable())?;
    std::io::Seek::rewind(&mut file).map_err(|_| unavailable())?;
    serde_json::from_slice(&bytes).map_err(|_| unavailable())
}

fn ensure_digest(
    manifest: &Value,
    field: &str,
    file: &VerifiedResourceFile,
) -> Result<(), RemoteConnectError> {
    if manifest.get(field).and_then(Value::as_str) != Some(file.digest.as_str()) {
        return Err(unavailable());
    }
    Ok(())
}
