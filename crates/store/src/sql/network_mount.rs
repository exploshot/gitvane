use std::path::Path;

use shared_errors::{Error, Result};

const EXT_SUPER_MAGIC: u64 = 0xef53;
const XFS_SUPER_MAGIC: u64 = 0x58465342;
const BTRFS_SUPER_MAGIC: u64 = 0x9123683e;
const TMPFS_MAGIC: u64 = 0x01021994;
const F2FS_SUPER_MAGIC: u64 = 0xf2f52010;
const ZFS_SUPER_MAGIC: u64 = 0x2fc12fc1;
const OVERLAYFS_SUPER_MAGIC: u64 = 0x794c7630;
const BCACHEFS_SUPER_MAGIC: u64 = 0xca451a4e;
const NETWORK_MOUNT_OPERATION: &str = "sql_network_mount_check";
const SQL_DATABASE_SUBJECT: &str = "sql_database";
const NETWORK_DATA_DIRECTORY: &str = "state.sqlite3 requires a local filesystem";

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

#[cfg(unix)]
pub(crate) fn ensure_local_filesystem(path: &Path) -> Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let path = CString::new(path.as_os_str().as_bytes()).map_err(|_| unavailable())?;
    let mut info = unsafe { std::mem::zeroed::<libc::statfs>() };
    let status = unsafe { libc::statfs(path.as_ptr(), &mut info) };
    if status != 0 {
        return Err(unavailable());
    }
    #[cfg(target_os = "linux")]
    let local = is_local_linux_filesystem(info.f_type as u64);
    #[cfg(target_os = "macos")]
    let local = {
        let name_bytes = info.f_fstypename;
        let end = name_bytes.iter().position(|byte| *byte == 0).ok_or_else(unavailable)?;
        let name = name_bytes[..end].iter().map(|byte| *byte as u8 as char).collect::<String>();
        is_local_macos_filesystem(&name, (info.f_flags as u64) & (libc::MNT_LOCAL as u64) != 0)
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let local = false;
    if local { Ok(()) } else { Err(unavailable()) }
}

#[cfg(not(unix))]
pub(crate) fn ensure_local_filesystem(_: &Path) -> Result<()> {
    Err(unavailable())
}

fn unavailable() -> Error {
    Error::Store {
        operation: NETWORK_MOUNT_OPERATION,
        table: SQL_DATABASE_SUBJECT.to_owned(),
        detail: NETWORK_DATA_DIRECTORY.to_owned(),
    }
}
