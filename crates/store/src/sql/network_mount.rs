use std::path::Path;

use shared_errors::{Error, Result};

#[cfg(target_os = "macos")]
const FILESYSTEM_TYPE_BUFFER: usize = 16;
#[cfg(target_os = "linux")]
const NFS_SUPER_MAGIC: libc::c_long = 0x6969;
#[cfg(target_os = "linux")]
const CIFS_SUPER_MAGIC: libc::c_long = 0xff534d42_u32 as libc::c_long;
#[cfg(target_os = "linux")]
const SMB2_SUPER_MAGIC: libc::c_long = 0xfe534d42_u32 as libc::c_long;
#[cfg(target_os = "linux")]
const AFS_SUPER_MAGIC: libc::c_long = 0x5346414f;
#[cfg(target_os = "linux")]
const CEPH_SUPER_MAGIC: libc::c_long = 0x00c36400;
const NETWORK_MOUNT_OPERATION: &str = "sql_network_mount_check";
const SQL_DATABASE_SUBJECT: &str = "sql_database";
const NETWORK_DATA_DIRECTORY: &str = "state.sqlite3 requires a local filesystem";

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
    let network = matches!(
        info.f_type as libc::c_long,
        NFS_SUPER_MAGIC | CIFS_SUPER_MAGIC | SMB2_SUPER_MAGIC | AFS_SUPER_MAGIC | CEPH_SUPER_MAGIC
    );
    #[cfg(target_os = "macos")]
    let network = {
        let end = match info.f_fstypename.iter().position(|byte| *byte == 0) {
            Some(end) => end,
            None => FILESYSTEM_TYPE_BUFFER,
        };
        let name =
            info.f_fstypename[..end].iter().map(|byte| *byte as u8 as char).collect::<String>();
        matches!(name.as_str(), "nfs" | "smbfs" | "webdav")
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let network = false;
    if network { Err(unavailable()) } else { Ok(()) }
}

#[cfg(not(unix))]
pub(crate) fn ensure_local_filesystem(_: &Path) -> Result<()> {
    Ok(())
}

fn unavailable() -> Error {
    Error::Store {
        operation: NETWORK_MOUNT_OPERATION,
        table: SQL_DATABASE_SUBJECT.to_owned(),
        detail: NETWORK_DATA_DIRECTORY.to_owned(),
    }
}
