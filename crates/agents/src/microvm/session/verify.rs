use super::*;

pub(super) fn verify_file_digest(
    path: &Path,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
) -> Result<()> {
    let mut file = open_artifact(path)?;
    let metadata = file
        .metadata()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
    if !valid_artifact_metadata(&metadata, bytes) || metadata.len() != bytes {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
    }
    verify_open_artifact_digest(&mut file, path, expected, bytes)
}

#[cfg(target_os = "macos")]
pub(super) fn verify_open_artifact_digest(
    file: &mut std::fs::File,
    path: &Path,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
) -> Result<()> {
    crate::microvm::backend::verify_digest_cached(file, path, expected, bytes)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn verify_open_artifact_digest(
    file: &mut std::fs::File,
    _path: &Path,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
) -> Result<()> {
    crate::microvm::backend::verify_digest(file, expected, bytes)
}

pub(super) fn verify_file_hex(path: &Path, expected: &str, limit: u64, exact: bool) -> Result<()> {
    let mut file = open_artifact(path)?;
    let metadata = file
        .metadata()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
    if !valid_artifact_metadata(&metadata, limit) || (exact && metadata.len() != limit) {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
    }
    let invalid = || refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest);
    let actual = read_bounded_sha256(&mut file, metadata.len(), limit).map_err(|_| invalid())?;
    if (exact && actual.bytes != limit) || actual.hex_digest() != expected {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn require_account_disk_image(manifest: &Path, limit: u64) -> Result<()> {
    if image_contracts(manifest, limit)?.account_disk() != Some(ACCOUNT_DISK_IMAGE_VERSION) {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::GuestImageOutdated));
    }
    Ok(())
}

pub(super) fn require_keyed_program_image(manifest: &Path, limit: u64) -> Result<()> {
    if image_contracts(manifest, limit)?.keyed_programs() != Some(KEYED_PROGRAMS_IMAGE_VERSION) {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::GuestImageOutdated));
    }
    Ok(())
}

fn image_contracts(manifest: &Path, limit: u64) -> Result<GuestManifest> {
    let invalid = || refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest);
    let mut bytes = Vec::new();
    open_artifact(manifest)?.take(limit).read_to_end(&mut bytes).map_err(|_| invalid())?;
    decode_guest_manifest(&bytes).map_err(|reason| refused(MicroVmStage::Artifact, reason))
}

pub(super) fn open_artifact(path: &Path) -> Result<std::fs::File> {
    let invalid = || refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest);
    let mut components = path.components().peekable();
    if components.next() != Some(Component::RootDir) {
        return Err(invalid());
    }
    let mut directory = std::fs::File::from(
        open("/", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| invalid())?,
    );
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(invalid());
        };
        let flags = if components.peek().is_some() {
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
        } else {
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC
        };
        let opened = std::fs::File::from(
            openat(&directory, name, flags, Mode::empty()).map_err(|_| invalid())?,
        );
        if components.peek().is_none() {
            return Ok(opened);
        }
        directory = opened;
    }
    Err(invalid())
}

pub(super) fn valid_artifact_metadata(metadata: &std::fs::Metadata, max_bytes: u64) -> bool {
    metadata.is_file()
        && metadata.len() > 0
        && metadata.len() <= max_bytes
        && metadata.nlink() == SINGLE_LINK
        && (metadata.uid() == ROOT_UID || metadata.uid() == rustix::process::geteuid().as_raw())
}
