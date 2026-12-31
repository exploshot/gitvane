use serde::Deserialize;
use shared_errors::MicroVmRefusal;

pub const MAX_GUEST_MANIFEST_BYTES: usize = 1024 * 1024;
pub const MAX_UNCOMPRESSED_GUEST_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_UNCOMPRESSED_LAYER_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const SHA256_HEX_BYTES: usize = 64;
const SHA256_BYTES: usize = 32;
const HEX_PAIR: usize = 2;
const HEX_RADIX: u32 = 16;
const NIXPKGS_REVISION_BYTES: usize = 40;
const HOST_PROGRAM_VERSION_SUFFIX: &str = "+host";
const LAYER_CONTRACT: [(&str, &str); 3] =
    [("codex", "/dev/vdc"), ("claude-code", "/dev/vdd"), ("rust-toolchain", "/dev/vde")];
const OPTIONAL_LAYERS: [(&str, &str); 2] =
    [("nix-builder", "/dev/vdf"), ("antigravity", "/dev/vdh")];

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestLayer {
    name: String,
    version: String,
    sha256: String,
    uncompressed_bytes: u64,
    shipped_bytes: u64,
    mount_point: String,
    device: String,
    format: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawGuestManifest {
    arch: String,
    format: String,
    nixpkgs_revision: Option<String>,
    kernel_sha256: String,
    kernel_bytes: u64,
    rootfs_sha256: String,
    rootfs_uncompressed_bytes: u64,
    rootfs_shipped_bytes: u64,
    layers: Vec<GuestLayer>,
    account_disk: Option<u32>,
    keyed_programs: Option<u32>,
    preview_services: Option<u32>,
}

pub struct GuestManifest {
    raw: RawGuestManifest,
    kernel_digest: [u8; SHA256_BYTES],
    rootfs_digest: [u8; SHA256_BYTES],
}

impl GuestLayer {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn version(&self) -> &str {
        &self.version
    }
    pub fn needs_host_program(&self) -> bool {
        self.version.ends_with(HOST_PROGRAM_VERSION_SUFFIX)
    }
    pub fn mount_point(&self) -> &str {
        &self.mount_point
    }
    pub fn format(&self) -> &str {
        &self.format
    }
    pub fn uncompressed_bytes(&self) -> u64 {
        self.uncompressed_bytes
    }
    pub fn sha256_bytes(&self) -> Result<[u8; SHA256_BYTES], MicroVmRefusal> {
        parse_digest(&self.sha256)
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn shipped_bytes(&self) -> u64 {
        self.shipped_bytes
    }
    pub fn device(&self) -> &str {
        &self.device
    }
}

impl GuestManifest {
    pub fn nixpkgs_revision(&self) -> Result<&str, MicroVmRefusal> {
        let revision =
            self.raw.nixpkgs_revision.as_deref().ok_or(MicroVmRefusal::InvalidGuestDigest)?;
        if revision.len() != NIXPKGS_REVISION_BYTES
            || !revision.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(MicroVmRefusal::InvalidGuestDigest);
        }
        Ok(revision)
    }

    pub fn account_disk(&self) -> Option<u32> {
        self.raw.account_disk
    }

    pub fn keyed_programs(&self) -> Option<u32> {
        self.raw.keyed_programs
    }

    pub fn preview_services(&self) -> Option<u32> {
        self.raw.preview_services
    }

    pub fn layers(&self) -> &[GuestLayer] {
        &self.raw.layers
    }
    pub fn arch(&self) -> &str {
        &self.raw.arch
    }
    pub fn kernel_sha256(&self) -> &str {
        &self.raw.kernel_sha256
    }
    pub fn kernel_bytes(&self) -> u64 {
        self.raw.kernel_bytes
    }
    pub fn rootfs_sha256(&self) -> &str {
        &self.raw.rootfs_sha256
    }
    pub fn rootfs_uncompressed_bytes(&self) -> u64 {
        self.raw.rootfs_uncompressed_bytes
    }
    pub fn rootfs_shipped_bytes(&self) -> u64 {
        self.raw.rootfs_shipped_bytes
    }
    pub fn kernel_digest(&self) -> [u8; SHA256_BYTES] {
        self.kernel_digest
    }
    pub fn rootfs_digest(&self) -> [u8; SHA256_BYTES] {
        self.rootfs_digest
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
    if raw.format != "squashfs"
        || raw.kernel_bytes == 0
        || raw.kernel_bytes > MAX_UNCOMPRESSED_GUEST_BYTES
        || raw.rootfs_uncompressed_bytes == 0
        || raw.rootfs_uncompressed_bytes > MAX_UNCOMPRESSED_GUEST_BYTES
        || raw.rootfs_shipped_bytes == 0
        || raw.rootfs_shipped_bytes > raw.rootfs_uncompressed_bytes
    {
        return Err(MicroVmRefusal::InvalidGuestDigest);
    }
    let mut known = 0_usize;
    for (name, device) in LAYER_CONTRACT.into_iter().chain(OPTIONAL_LAYERS) {
        let mut matching = raw.layers.iter().filter(|layer| layer.name == name);
        let Some(layer) = matching.next() else {
            if LAYER_CONTRACT.iter().any(|(required, _)| *required == name) {
                return Err(MicroVmRefusal::InvalidGuestDigest);
            }
            continue;
        };
        known += 1;
        if layer.device != device
            || layer.mount_point != format!("/run/gitvane/layers/{name}")
            || layer.format != "squashfs"
            || layer.version.is_empty()
            || layer.uncompressed_bytes == 0
            || layer.uncompressed_bytes > MAX_UNCOMPRESSED_LAYER_BYTES
            || layer.shipped_bytes == 0
            || layer.shipped_bytes > layer.uncompressed_bytes
        {
            return Err(MicroVmRefusal::InvalidGuestDigest);
        }
        parse_digest(&layer.sha256)?;
    }
    if known != raw.layers.len() {
        return Err(MicroVmRefusal::InvalidGuestDigest);
    }
    let kernel_digest = parse_digest(&raw.kernel_sha256)?;
    let rootfs_digest = parse_digest(&raw.rootfs_sha256)?;
    Ok(GuestManifest { raw, kernel_digest, rootfs_digest })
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
