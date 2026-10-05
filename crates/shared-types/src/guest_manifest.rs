use serde::Deserialize;
use shared_errors::MicroVmRefusal;

pub const MAX_GUEST_MANIFEST_BYTES: usize = 1024 * 1024;
pub const MAX_UNCOMPRESSED_GUEST_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const SHA256_HEX_BYTES: usize = 64;
const SHA256_BYTES: usize = 32;
const HEX_PAIR: usize = 2;
const HEX_RADIX: u32 = 16;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawGuestManifest {
    arch: String,
    kernel_sha256: String,
    rootfs_sha256: String,
    rootfs_uncompressed_sha256: String,
    rootfs_uncompressed_bytes: u64,
}

pub struct GuestManifest {
    raw: RawGuestManifest,
    kernel_digest: [u8; SHA256_BYTES],
    rootfs_digest: [u8; SHA256_BYTES],
    rootfs_uncompressed_digest: [u8; SHA256_BYTES],
}

impl GuestManifest {
    pub fn arch(&self) -> &str {
        &self.raw.arch
    }
    pub fn kernel_sha256(&self) -> &str {
        &self.raw.kernel_sha256
    }
    pub fn rootfs_sha256(&self) -> &str {
        &self.raw.rootfs_sha256
    }
    pub fn rootfs_uncompressed_sha256(&self) -> &str {
        &self.raw.rootfs_uncompressed_sha256
    }
    pub fn rootfs_uncompressed_bytes(&self) -> u64 {
        self.raw.rootfs_uncompressed_bytes
    }
    pub fn kernel_digest(&self) -> [u8; SHA256_BYTES] {
        self.kernel_digest
    }
    pub fn rootfs_digest(&self) -> [u8; SHA256_BYTES] {
        self.rootfs_digest
    }
    pub fn rootfs_uncompressed_digest(&self) -> [u8; SHA256_BYTES] {
        self.rootfs_uncompressed_digest
    }
}

pub fn decode_guest_manifest(bytes: &[u8]) -> Result<GuestManifest, MicroVmRefusal> {
    if bytes.len() > MAX_GUEST_MANIFEST_BYTES {
        return Err(MicroVmRefusal::InvalidGuestDigest);
    }
    let raw: RawGuestManifest =
        serde_json::from_slice(bytes).map_err(|_| MicroVmRefusal::InvalidGuestDigest)?;
    if !matches!(raw.arch.as_str(), "aarch64-linux" | "x86_64-linux") {
        return Err(MicroVmRefusal::WrongArchitecture);
    }
    let kernel_digest = parse_digest(&raw.kernel_sha256)?;
    let rootfs_digest = parse_digest(&raw.rootfs_sha256)?;
    let rootfs_uncompressed_digest = parse_digest(&raw.rootfs_uncompressed_sha256)?;
    if raw.rootfs_uncompressed_bytes == 0
        || raw.rootfs_uncompressed_bytes > MAX_UNCOMPRESSED_GUEST_BYTES
    {
        return Err(MicroVmRefusal::InvalidGuestDigest);
    }
    Ok(GuestManifest { raw, kernel_digest, rootfs_digest, rootfs_uncompressed_digest })
}

fn parse_digest(value: &str) -> Result<[u8; SHA256_BYTES], MicroVmRefusal> {
    if value.len() != SHA256_HEX_BYTES
        || !value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(MicroVmRefusal::InvalidGuestDigest);
    }
    let mut digest = [0_u8; SHA256_BYTES];
    let (pairs, _) = value.as_bytes().as_chunks::<HEX_PAIR>();
    for (byte, chunk) in digest.iter_mut().zip(pairs) {
        let pair = std::str::from_utf8(chunk).map_err(|_| MicroVmRefusal::InvalidGuestDigest)?;
        *byte =
            u8::from_str_radix(pair, HEX_RADIX).map_err(|_| MicroVmRefusal::InvalidGuestDigest)?;
    }
    Ok(digest)
}
