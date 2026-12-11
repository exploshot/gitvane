use std::{io, path::Path};

use shared_errors::{AgentBusRejection, Error, Result};

const EXT_SUPER_MAGIC: u64 = 0xef53;
const XFS_SUPER_MAGIC: u64 = 0x58465342;
const BTRFS_SUPER_MAGIC: u64 = 0x9123683e;
const TMPFS_MAGIC: u64 = 0x01021994;
const F2FS_SUPER_MAGIC: u64 = 0xf2f52010;
const ZFS_SUPER_MAGIC: u64 = 0x2fc12fc1;
const OVERLAYFS_SUPER_MAGIC: u64 = 0x794c7630;
const BCACHEFS_SUPER_MAGIC: u64 = 0xca451a4e;

pub fn is_local_linux_filesystem(kind: u64) -> bool {
    matches!(
        kind,
        EXT_SUPER_MAGIC
            | XFS_SUPER_MAGIC
            | BTRFS_SUPER_MAGIC
            | TMPFS_MAGIC
            | F2FS_SUPER_MAGIC
            | ZFS_SUPER_MAGIC
            | OVERLAYFS_SUPER_MAGIC
            | BCACHEFS_SUPER_MAGIC
    )
}

pub fn is_local_macos_filesystem(kind: &str, local_flag: bool) -> bool {
    local_flag && matches!(kind, "apfs" | "hfs" | "tmpfs")
}

pub fn require_local_linux_filesystem(kind: u64) -> Result<()> {
    if is_local_linux_filesystem(kind) { Ok(()) } else { Err(network_mount_refused()) }
}

pub fn require_local_macos_filesystem(kind: &str, local_flag: bool) -> Result<()> {
    if is_local_macos_filesystem(kind, local_flag) { Ok(()) } else { Err(network_mount_refused()) }
}

pub(crate) fn ensure_local_filesystem(path: &Path) -> Result<()> {
    if is_local_filesystem(path).map_err(|_| storage_unavailable())? {
        Ok(())
    } else {
        Err(network_mount_refused())
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn is_local_filesystem(path: &Path) -> io::Result<bool> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut info = unsafe { std::mem::zeroed::<libc::statfs>() };
    if unsafe { libc::statfs(path.as_ptr(), &mut info) } != 0 {
        return Err(io::Error::last_os_error());
    }
    #[cfg(target_os = "linux")]
    let local = is_local_linux_filesystem(info.f_type as u64);
    #[cfg(target_os = "macos")]
    let local = {
        let name_bytes = info.f_fstypename;
        let end =
            name_bytes.iter().position(|byte| *byte == 0).ok_or(io::ErrorKind::InvalidData)?;
        let name = name_bytes[..end].iter().map(|byte| *byte as u8 as char).collect::<String>();
        is_local_macos_filesystem(&name, (info.f_flags as u64) & (libc::MNT_LOCAL as u64) != 0)
    };
    Ok(local)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn is_local_filesystem(_: &Path) -> io::Result<bool> {
    Err(io::ErrorKind::Unsupported.into())
}

fn storage_unavailable() -> Error {
    Error::AgentBus { reason: AgentBusRejection::StorageUnavailable }
}

fn network_mount_refused() -> Error {
    Error::AgentBus { reason: AgentBusRejection::NetworkMountRefused }
}
