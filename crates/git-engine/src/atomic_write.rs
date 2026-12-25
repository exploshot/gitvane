use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

#[cfg(unix)]
const NEW_FILE_MODE: u32 = 0o666;
const FULL_SYNC_UNSUPPORTED: [i32; 3] = [libc::ENOTSUP, libc::EINVAL, libc::ENOTTY];

pub(crate) fn sync_file(file: &fs::File) -> io::Result<()> {
    match file.sync_all() {
        Err(error)
            if cfg!(target_os = "macos")
                && error
                    .raw_os_error()
                    .is_some_and(|code| FULL_SYNC_UNSUPPORTED.contains(&code)) =>
        {
            rustix::fs::fsync(file).map_err(io::Error::from)
        }
        synced => synced,
    }
}

#[derive(Debug)]
pub(crate) enum UnsafeDestination {
    Symlink,
    NotRegularFile,
}

impl std::fmt::Display for UnsafeDestination {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Symlink => formatter.write_str("destination is a symlink"),
            Self::NotRegularFile => formatter.write_str("destination is not a regular file"),
        }
    }
}

impl std::error::Error for UnsafeDestination {}

pub(crate) fn publish(path: &Path, bytes: &[u8], create_new: bool) -> io::Result<()> {
    publish_inner_with_prefix(path, bytes, create_new, None, None, None).map(|_| ())
}

pub(crate) fn publish_new_with(
    path: &Path,
    bytes: &[u8],
    permissions: fs::Permissions,
) -> io::Result<()> {
    publish_inner_with_prefix(path, bytes, true, None, None, Some(permissions)).map(|_| ())
}

pub(crate) fn publish_prefixed(
    path: &Path,
    bytes: &[u8],
    create_new: bool,
    prefix: &str,
) -> io::Result<()> {
    publish_inner_with_prefix(path, bytes, create_new, None, Some(prefix), None).map(|_| ())
}

pub(crate) fn publish_if_matches(path: &Path, bytes: &[u8], expected: &[u8]) -> io::Result<bool> {
    publish_inner_with_prefix(path, bytes, false, Some(expected), None, None)
}

pub(crate) fn publish_streamed(
    path: &Path,
    create_new: bool,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| io::Error::other("destination has no parent"))?;
    check_destination_is_safe(path, create_new)?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(fs::Permissions::from_mode(NEW_FILE_MODE));
    let mut temporary = builder.tempfile_in(parent)?;
    write(temporary.as_file_mut())?;
    sync_file(temporary.as_file())?;
    check_destination_is_safe(path, create_new)?;
    if create_new {
        temporary.persist_noclobber(path).map_err(|error| error.error)?;
    } else {
        temporary.persist(path).map_err(|error| error.error)?;
    }
    #[cfg(unix)]
    sync_file(&fs::File::open(parent)?)?;
    Ok(())
}

fn check_destination_is_safe(path: &Path, create_new: bool) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(io::Error::other(UnsafeDestination::Symlink))
        }
        Ok(_) if create_new => {
            Err(io::Error::new(io::ErrorKind::AlreadyExists, "destination exists"))
        }
        Ok(metadata) if !metadata.is_file() => {
            Err(io::Error::other(UnsafeDestination::NotRegularFile))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn publish_inner_with_prefix(
    path: &Path,
    bytes: &[u8],
    create_new: bool,
    expected: Option<&[u8]>,
    prefix: Option<&str>,
    permissions: Option<fs::Permissions>,
) -> io::Result<bool> {
    let parent = path.parent().ok_or_else(|| io::Error::other("destination has no parent"))?;
    let original = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(io::Error::other(UnsafeDestination::Symlink));
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err(io::Error::other(UnsafeDestination::NotRegularFile));
        }
        Ok(_) if create_new => {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "destination exists"));
        }
        Ok(metadata) => {
            ensure_writable(path, &metadata)?;
            Some(open_original(path)?)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if expected.is_some() && original.is_none() {
        return Ok(false);
    }
    let mut builder = tempfile::Builder::new();
    if let Some(prefix) = prefix {
        builder.prefix(prefix);
    }
    #[cfg(unix)]
    builder.permissions(match &original {
        Some(file) => file.metadata()?.permissions(),
        None => fs::Permissions::from_mode(NEW_FILE_MODE),
    });
    let mut temporary = builder.tempfile_in(parent)?;
    temporary.write_all(bytes)?;
    if let Some(original) = original {
        copy_metadata(&original, temporary.as_file())?;
    }
    sync_file(temporary.as_file())?;
    if let Some(permissions) = permissions {
        fs::set_permissions(temporary.path(), permissions)?;
    }
    let current = fs::symlink_metadata(path);
    match current {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(io::Error::other(UnsafeDestination::Symlink));
        }
        Ok(_) if create_new => {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "destination exists"));
        }
        Ok(metadata) => ensure_writable(path, &metadata)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if let Some(expected) = expected {
        let current = match open_original(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let expected_len = u64::try_from(expected.len()).map_err(io::Error::other)?;
        if current.metadata()?.len() != expected_len {
            return Ok(false);
        }
        let limit =
            expected_len.checked_add(1).ok_or_else(|| io::Error::other("preimage too large"))?;
        let mut actual = Vec::new();
        current.take(limit).read_to_end(&mut actual)?;
        if actual != expected {
            return Ok(false);
        }
    }
    if create_new {
        temporary.persist_noclobber(path).map_err(|error| error.error)?;
    } else {
        temporary.persist(path).map_err(|error| error.error)?;
    }
    #[cfg(unix)]
    sync_file(&fs::File::open(parent)?)?;
    Ok(true)
}

#[cfg(unix)]
fn copy_metadata(original: &fs::File, replacement: &fs::File) -> io::Result<()> {
    let source = original.metadata()?;
    let destination = replacement.metadata()?;
    if (source.uid() != destination.uid() || source.gid() != destination.gid())
        && unsafe { libc::fchown(replacement.as_raw_fd(), source.uid(), source.gid()) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    replacement.set_permissions(source.permissions())?;
    #[cfg(target_os = "macos")]
    if unsafe {
        libc::fcopyfile(
            original.as_raw_fd(),
            replacement.as_raw_fd(),
            std::ptr::null_mut(),
            libc::COPYFILE_METADATA,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    #[cfg(target_os = "linux")]
    copy_xattrs(original, replacement)?;
    Ok(())
}

#[cfg(not(unix))]
fn copy_metadata(original: &fs::File, replacement: &fs::File) -> io::Result<()> {
    replacement.set_permissions(original.metadata()?.permissions())
}

#[cfg(target_os = "linux")]
fn copy_xattrs(original: &fs::File, replacement: &fs::File) -> io::Result<()> {
    let size = unsafe { libc::flistxattr(original.as_raw_fd(), std::ptr::null_mut(), 0) };
    if size < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut names = vec![0_u8; size as usize];
    let count =
        unsafe { libc::flistxattr(original.as_raw_fd(), names.as_mut_ptr().cast(), names.len()) };
    if count < 0 {
        return Err(io::Error::last_os_error());
    }
    names.truncate(count as usize);
    for name in names.split(|byte| *byte == 0).filter(|name| !name.is_empty()) {
        let name = std::ffi::CString::new(name).map_err(io::Error::other)?;
        let size = unsafe {
            libc::fgetxattr(original.as_raw_fd(), name.as_ptr(), std::ptr::null_mut(), 0)
        };
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut value = vec![0_u8; size as usize];
        let count = unsafe {
            libc::fgetxattr(
                original.as_raw_fd(),
                name.as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
            )
        };
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        value.truncate(count as usize);
        if unsafe {
            libc::fsetxattr(
                replacement.as_raw_fd(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn open_original(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)
}

#[cfg(not(unix))]
fn open_original(path: &Path) -> io::Result<fs::File> {
    fs::File::open(path)
}

fn ensure_writable(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.permissions().readonly() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "destination is read only"));
    }
    #[cfg(unix)]
    fs::OpenOptions::new().write(true).custom_flags(libc::O_NOFOLLOW).open(path)?;
    #[cfg(not(unix))]
    fs::OpenOptions::new().write(true).open(path)?;
    Ok(())
}
