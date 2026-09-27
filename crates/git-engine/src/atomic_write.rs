use std::fs;
use std::io::{self, Write};
use std::path::Path;

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

#[cfg(unix)]
const NEW_FILE_MODE: u32 = 0o666;

pub(crate) fn publish(path: &Path, bytes: &[u8], create_new: bool) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| io::Error::other("destination has no parent"))?;
    let permissions = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(io::Error::other("destination is a symlink"));
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err(io::Error::other("destination is not a regular file"));
        }
        Ok(_) if create_new => {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "destination exists"));
        }
        Ok(metadata) => {
            ensure_writable(path, &metadata)?;
            Some(metadata.permissions())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(match &permissions {
        Some(permissions) => permissions.clone(),
        None => fs::Permissions::from_mode(NEW_FILE_MODE),
    });
    let mut temporary = builder.tempfile_in(parent)?;
    temporary.write_all(bytes)?;
    if let Some(permissions) = permissions {
        temporary.as_file().set_permissions(permissions)?;
    }
    temporary.as_file().sync_all()?;
    let current = fs::symlink_metadata(path);
    match current {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(io::Error::other("destination is a symlink"));
        }
        Ok(_) if create_new => {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "destination exists"));
        }
        Ok(metadata) => ensure_writable(path, &metadata)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if create_new {
        temporary.persist_noclobber(path).map_err(|error| error.error)?;
    } else {
        temporary.persist(path).map_err(|error| error.error)?;
    }
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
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
