use std::{ffi::CString, io, mem::MaybeUninit, os::unix::ffi::OsStrExt, path::Path};

use shared_errors::Error;

use super::table::ENGINE_SUBJECT;
use crate::error::store_err;

pub const NETWORK_FILESYSTEM_MAGICS: &[(u64, &str)] = &[
    (0x0000_6969, "nfs"),
    (0x0000_517B, "smb"),
    (0xFE53_4D42, "smb2"),
    (0xFF53_4D42, "cifs"),
    (0x7375_7245, "coda"),
    (0x5346_414F, "afs"),
    (0x0102_1997, "9p"),
    (0x00C3_6400, "ceph"),
    (0x0BD0_0BD0, "lustre"),
];

pub const NETWORK_FILESYSTEM_TYPE_NAMES: &[&str] =
    &["nfs", "smbfs", "afpfs", "webdav", "cifs", "ftp"];

pub fn network_filesystem_magic(magic: u64) -> Option<&'static str> {
    NETWORK_FILESYSTEM_MAGICS.iter().find(|(known, _)| *known == magic).map(|(_, name)| *name)
}

pub fn network_filesystem_type_name(name: &str) -> Option<&'static str> {
    NETWORK_FILESYSTEM_TYPE_NAMES.iter().copied().find(|known| *known == name)
}

pub(super) fn refuse_network_filesystem(path: &Path) -> Result<(), Error> {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        Some(_) | None => Path::new("."),
    };
    match network_filesystem(directory)? {
        Some(filesystem) => Err(Error::StoreNetworkFilesystem {
            path: path.display().to_string(),
            filesystem: filesystem.to_owned(),
        }),
        None => Ok(()),
    }
}

fn statfs_of(directory: &Path) -> Result<libc::statfs, Error> {
    let location = CString::new(directory.as_os_str().as_bytes())
        .map_err(store_err("statfs", ENGINE_SUBJECT))?;
    let mut buffer = MaybeUninit::<libc::statfs>::uninit();
    let status = unsafe { libc::statfs(location.as_ptr(), buffer.as_mut_ptr()) };
    if status != 0 {
        return Err(store_err("statfs", ENGINE_SUBJECT)(io::Error::last_os_error()));
    }
    Ok(unsafe { buffer.assume_init() })
}

#[cfg(target_os = "linux")]
fn network_filesystem(directory: &Path) -> Result<Option<&'static str>, Error> {
    let buffer = statfs_of(directory)?;
    let magic = u64::try_from(buffer.f_type).map_err(store_err("statfs", ENGINE_SUBJECT))?;
    Ok(network_filesystem_magic(magic))
}

#[cfg(target_os = "macos")]
fn network_filesystem(directory: &Path) -> Result<Option<&'static str>, Error> {
    let buffer = statfs_of(directory)?;
    let name = unsafe { std::ffi::CStr::from_ptr(buffer.f_fstypename.as_ptr()) }
        .to_str()
        .map_err(store_err("statfs", ENGINE_SUBJECT))?;
    Ok(network_filesystem_type_name(name))
}
