#[cfg(unix)]
const OPENED_IDENTITY_NOT_DIRECTORY: &str = "opened identity is not a directory";

use std::path::{Path, PathBuf};

#[cfg(unix)]
const DIRECTORY_IDENTITY_PREFIX: &str = "directory";
#[cfg(target_os = "macos")]
const VOLUME_IDENTITY_PREFIX: &str = "volume";
#[cfg(target_os = "macos")]
const VOLUME_UUID_BYTES: usize = 16;
#[cfg(target_os = "macos")]
const VOLUME_UUID_HEX_DIGITS: usize = VOLUME_UUID_BYTES * 2;
#[cfg(target_os = "macos")]
const VOLUME_UUID_RADIX: u32 = 16;
#[cfg(target_os = "macos")]
const VOLUME_ATTRIBUTE_LENGTH_BYTES: usize = std::mem::size_of::<u32>();
#[cfg(target_os = "macos")]
const VOLUME_ATTRIBUTE_RESPONSE_BYTES: usize = VOLUME_ATTRIBUTE_LENGTH_BYTES + VOLUME_UUID_BYTES;
const REPOSITORY_IDENTITY_SEPARATOR: char = ':';

#[cfg(not(unix))]
const PATH_IDENTITY_PREFIX: &str = "path";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepositoryIdentity {
    value: String,
    #[cfg(unix)]
    directory: DirectoryIdentity,
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DirectoryIdentity {
    DeviceInode {
        device: u64,
        inode: u64,
    },
    #[cfg(target_os = "macos")]
    VolumeInode {
        volume: u128,
        inode: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryIdentityError {
    Metadata { path: PathBuf, kind: std::io::ErrorKind, detail: String },
    NotUtf8 { path: PathBuf },
    MalformedRecorded,
}

impl RepositoryIdentity {
    #[cfg(unix)]
    fn from_parts(device: u64, inode: u64) -> Self {
        Self {
            value: format!(
                "{DIRECTORY_IDENTITY_PREFIX}{REPOSITORY_IDENTITY_SEPARATOR}{device}{REPOSITORY_IDENTITY_SEPARATOR}{inode}"
            ),
            directory: DirectoryIdentity::DeviceInode { device, inode },
        }
    }

    #[cfg(target_os = "macos")]
    fn from_volume(volume: u128, inode: u64) -> Self {
        Self {
            value: format!(
                "{VOLUME_IDENTITY_PREFIX}:{volume:0width$x}:{inode}",
                width = VOLUME_UUID_HEX_DIGITS
            ),
            directory: DirectoryIdentity::VolumeInode { volume, inode },
        }
    }

    #[cfg(unix)]
    pub fn parse_recorded(value: &str) -> Result<Self, RepositoryIdentityError> {
        #[cfg(target_os = "macos")]
        if let Some(parts) = value.strip_prefix("volume:") {
            let (volume, inode) = parts
                .split_once(REPOSITORY_IDENTITY_SEPARATOR)
                .ok_or(RepositoryIdentityError::MalformedRecorded)?;
            if volume.len() != VOLUME_UUID_HEX_DIGITS {
                return Err(RepositoryIdentityError::MalformedRecorded);
            }
            let volume = u128::from_str_radix(volume, VOLUME_UUID_RADIX)
                .map_err(|_| RepositoryIdentityError::MalformedRecorded)?;
            let inode =
                inode.parse::<u64>().map_err(|_| RepositoryIdentityError::MalformedRecorded)?;
            let identity = Self::from_volume(volume, inode);
            if identity.as_str() != value {
                return Err(RepositoryIdentityError::MalformedRecorded);
            }
            return Ok(identity);
        }
        let parts = value
            .strip_prefix(DIRECTORY_IDENTITY_PREFIX)
            .and_then(|value| value.strip_prefix(REPOSITORY_IDENTITY_SEPARATOR))
            .and_then(|value| value.split_once(REPOSITORY_IDENTITY_SEPARATOR))
            .ok_or(RepositoryIdentityError::MalformedRecorded)?;
        let device =
            parts.0.parse::<u64>().map_err(|_| RepositoryIdentityError::MalformedRecorded)?;
        let inode =
            parts.1.parse::<u64>().map_err(|_| RepositoryIdentityError::MalformedRecorded)?;
        let identity = Self::from_parts(device, inode);
        if identity.as_str() != value {
            return Err(RepositoryIdentityError::MalformedRecorded);
        }
        Ok(identity)
    }

    #[cfg(not(unix))]
    pub fn parse_recorded(value: &str) -> Result<Self, RepositoryIdentityError> {
        let path = value
            .strip_prefix(PATH_IDENTITY_PREFIX)
            .and_then(|value| value.strip_prefix(REPOSITORY_IDENTITY_SEPARATOR))
            .filter(|path| !path.is_empty())
            .ok_or(RepositoryIdentityError::MalformedRecorded)?;
        Ok(Self { value: format!("{PATH_IDENTITY_PREFIX}{REPOSITORY_IDENTITY_SEPARATOR}{path}") })
    }

    #[cfg(unix)]
    pub fn from_file(file: &std::fs::File) -> Result<Self, std::io::Error> {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        #[cfg(target_os = "macos")]
        return Ok(Self::from_volume(volume_uuid(file)?, metadata.ino()));
        #[cfg(not(target_os = "macos"))]
        Ok(Self::from_parts(metadata.dev(), metadata.ino()))
    }

    #[cfg(unix)]
    pub fn from_directory(path: &Path) -> Result<Self, RepositoryIdentityError> {
        #[cfg(target_os = "macos")]
        return Self::open_directory(path).map(|(identity, _)| identity);
        #[cfg(not(target_os = "macos"))]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = path.metadata().map_err(|error| RepositoryIdentityError::Metadata {
                path: path.to_path_buf(),
                kind: error.kind(),
                detail: error.to_string(),
            })?;
            Ok(Self::from_parts(metadata.dev(), metadata.ino()))
        }
    }

    #[cfg(unix)]
    pub fn open_directory(path: &Path) -> Result<(Self, std::fs::File), RepositoryIdentityError> {
        use std::os::unix::fs::MetadataExt;
        let descriptor = rustix::fs::open(
            path,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|error| RepositoryIdentityError::Metadata {
            path: path.to_path_buf(),
            kind: std::io::Error::from(error).kind(),
            detail: error.to_string(),
        })?;
        let file = std::fs::File::from(descriptor);
        let metadata = file.metadata().map_err(|error| RepositoryIdentityError::Metadata {
            path: path.to_path_buf(),
            kind: error.kind(),
            detail: error.to_string(),
        })?;
        if !metadata.is_dir() {
            return Err(RepositoryIdentityError::Metadata {
                path: path.to_path_buf(),
                kind: std::io::ErrorKind::NotADirectory,
                detail: OPENED_IDENTITY_NOT_DIRECTORY.to_owned(),
            });
        }
        #[cfg(target_os = "macos")]
        let identity = Self::from_volume(
            volume_uuid(&file).map_err(|error| RepositoryIdentityError::Metadata {
                path: path.to_path_buf(),
                kind: error.kind(),
                detail: error.to_string(),
            })?,
            metadata.ino(),
        );
        #[cfg(not(target_os = "macos"))]
        let identity = Self::from_parts(metadata.dev(), metadata.ino());
        Ok((identity, file))
    }

    #[cfg(not(unix))]
    pub fn from_directory(path: &Path) -> Result<Self, RepositoryIdentityError> {
        let text = path
            .to_str()
            .ok_or_else(|| RepositoryIdentityError::NotUtf8 { path: path.to_path_buf() })?;
        Ok(Self { value: format!("{PATH_IDENTITY_PREFIX}{REPOSITORY_IDENTITY_SEPARATOR}{text}") })
    }

    pub fn as_str(&self) -> &str {
        &self.value
    }

    #[cfg(target_os = "macos")]
    pub fn is_legacy_identity_for(&self, live: &Self) -> bool {
        matches!(
            (self.directory, live.directory),
            (
                DirectoryIdentity::DeviceInode { inode: recorded, .. },
                DirectoryIdentity::VolumeInode { inode: current, .. }
            ) if recorded == current
        )
    }
}

#[cfg(target_os = "macos")]
fn volume_uuid(file: &std::fs::File) -> Result<u128, std::io::Error> {
    use std::os::fd::AsRawFd;
    let mut attributes = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut buffer = [0_u8; VOLUME_ATTRIBUTE_RESPONSE_BYTES];
    let result = unsafe {
        libc::fgetattrlist(
            file.as_raw_fd(),
            (&mut attributes as *mut libc::attrlist).cast(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            0,
        )
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut response_length = [0_u8; VOLUME_ATTRIBUTE_LENGTH_BYTES];
    response_length.copy_from_slice(&buffer[..VOLUME_ATTRIBUTE_LENGTH_BYTES]);
    if u32::from_ne_bytes(response_length) != buffer.len() as u32 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid volume UUID response",
        ));
    }
    let mut uuid = [0_u8; VOLUME_UUID_BYTES];
    uuid.copy_from_slice(&buffer[VOLUME_ATTRIBUTE_LENGTH_BYTES..]);
    let volume = u128::from_be_bytes(uuid);
    if volume == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "volume has no persistent UUID",
        ));
    }
    Ok(volume)
}
