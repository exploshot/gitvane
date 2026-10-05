use serde::Deserialize;
use shared_errors::MicroVmRefusal;

pub const MAX_GUEST_MANIFEST_BYTES: usize = 1024 * 1024;
pub const MAX_UNCOMPRESSED_GUEST_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const SHA256_HEX_BYTES: usize = 64;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestManifest {
    arch: String,
    kernel_sha256: String,
    rootfs_sha256: String,
    rootfs_uncompressed_sha256: String,
    rootfs_uncompressed_bytes: u64,
}

impl GuestManifest {
    pub fn arch(&self) -> &str {
        &self.arch
    }
    pub fn kernel_sha256(&self) -> &str {
        &self.kernel_sha256
    }
    pub fn rootfs_sha256(&self) -> &str {
        &self.rootfs_sha256
    }
    pub fn rootfs_uncompressed_sha256(&self) -> &str {
        &self.rootfs_uncompressed_sha256
    }
    pub fn rootfs_uncompressed_bytes(&self) -> u64 {
        self.rootfs_uncompressed_bytes
    }
}

pub fn decode_guest_manifest(bytes: &[u8]) -> Result<GuestManifest, MicroVmRefusal> {
    if bytes.len() > MAX_GUEST_MANIFEST_BYTES {
        return Err(MicroVmRefusal::InvalidGuestDigest);
    }
    let manifest: GuestManifest =
        serde_json::from_slice(bytes).map_err(|_| MicroVmRefusal::InvalidGuestDigest)?;
    if !matches!(manifest.arch.as_str(), "aarch64-linux" | "x86_64-linux") {
        return Err(MicroVmRefusal::WrongArchitecture);
    }
    for digest in
        [&manifest.kernel_sha256, &manifest.rootfs_sha256, &manifest.rootfs_uncompressed_sha256]
    {
        if digest.len() != SHA256_HEX_BYTES
            || !digest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(MicroVmRefusal::InvalidGuestDigest);
        }
    }
    if manifest.rootfs_uncompressed_bytes == 0
        || manifest.rootfs_uncompressed_bytes > MAX_UNCOMPRESSED_GUEST_BYTES
    {
        return Err(MicroVmRefusal::InvalidGuestDigest);
    }
    Ok(manifest)
}
