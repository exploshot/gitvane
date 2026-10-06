use flate2::read::GzDecoder;
use rustix::fs::{Mode, OFlags, open, openat};
use sha2::{Digest, Sha256};
use shared_errors::RemoteConnectError;
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::guest_manifest::decode_guest_manifest;
use shared_types::remote_consent::RemoteConsentResource;
use shared_types::sidecar_manifest::{SidecarArchitecture, decode_sidecar_manifest};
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
        let architecture = match target.arch() {
            "aarch64" => ("aarch64-linux", SidecarArchitecture::Aarch64Linux),
            "x86_64" => ("x86_64-linux", SidecarArchitecture::X86_64Linux),
            _ => return Err(unavailable()),
        };
        let manifest =
            decode_guest_manifest(&manifest_bytes(&guest_manifest)?).map_err(|_| unavailable())?;
        if manifest.arch() != architecture.0 {
            return Err(unavailable());
        }
        let kernel = verified_file(&guest, KERNEL, "guest-image/kernel", MAX_KERNEL)?;
        let rootfs = verified_file(&guest, ROOTFS, "guest-image/rootfs.img.gz", MAX_ROOTFS)?;
        ensure_digest(manifest.kernel_sha256(), &kernel)?;
        ensure_digest(manifest.rootfs_sha256(), &rootfs)?;
        verify_uncompressed(
            &rootfs,
            manifest.rootfs_uncompressed_sha256(),
            manifest.rootfs_uncompressed_bytes(),
        )?;
        let mut files = vec![kernel, rootfs, guest_manifest];
        if target.os() == "linux" {
            let sidecars = child_directory(&root, SIDECAR_DIRECTORY)?;
            let sidecar_manifest =
                verified_file(&sidecars, MANIFEST, "sidecars/manifest.json", MAX_MANIFEST)?;
            let sidecar_data =
                decode_sidecar_manifest(&manifest_bytes(&sidecar_manifest)?, architecture.1)
                    .map_err(|_| unavailable())?;
            let binaries = sidecar_data.binaries();
            for name in [CLOUD_HYPERVISOR, VIRTIOFSD] {
                let remote_name = if name == CLOUD_HYPERVISOR {
                    "sidecars/cloud-hypervisor"
                } else {
                    "sidecars/virtiofsd"
                };
                let file = verified_file(&sidecars, name, remote_name, MAX_SIDECAR)?;
                let binary = if name == CLOUD_HYPERVISOR { &binaries[0] } else { &binaries[1] };
                ensure_digest(binary.sha256(), &file)?;
                if binary.byte_length() != file.length {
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

    pub fn consent_resources(&self) -> Vec<RemoteConsentResource> {
        self.files
            .iter()
            .map(|file| RemoteConsentResource {
                path: file.name.to_owned(),
                sha256: file.digest.clone(),
                byte_length: file.length,
            })
            .collect()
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

fn manifest_bytes(file: &VerifiedResourceFile) -> Result<Vec<u8>, RemoteConnectError> {
    let mut file = file.file.try_clone().map_err(|_| unavailable())?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|_| unavailable())?;
    std::io::Seek::rewind(&mut file).map_err(|_| unavailable())?;
    Ok(bytes)
}

fn ensure_digest(expected: &str, file: &VerifiedResourceFile) -> Result<(), RemoteConnectError> {
    if expected != file.digest {
        return Err(unavailable());
    }
    Ok(())
}

fn verify_uncompressed(
    rootfs: &VerifiedResourceFile,
    expected_digest: &str,
    expected_bytes: u64,
) -> Result<(), RemoteConnectError> {
    let file = rootfs.file.try_clone().map_err(|_| unavailable())?;
    let mut decoder = GzDecoder::new(file).take(expected_bytes + 1);
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; READ_CHUNK];
    let mut length = 0_u64;
    loop {
        let count = decoder.read(&mut buffer).map_err(|_| unavailable())?;
        if count == 0 {
            break;
        }
        length += count as u64;
        hasher.update(&buffer[..count]);
    }
    std::io::Seek::rewind(decoder.get_mut().get_mut()).map_err(|_| unavailable())?;
    if length != expected_bytes || format!("{:x}", hasher.finalize()) != expected_digest {
        return Err(unavailable());
    }
    Ok(())
}
