#[cfg(unix)]
const OPENED_IDENTITY_NOT_DIRECTORY: &str = "opened identity is not a directory";

use std::path::{Path, PathBuf};

#[cfg(unix)]
const DIRECTORY_IDENTITY_PREFIX: &str = "directory";

#[cfg(not(unix))]
const PATH_IDENTITY_PREFIX: &str = "path";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepositoryIdentity(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryIdentityError {
    Metadata { path: PathBuf, kind: std::io::ErrorKind, detail: String },
    NotUtf8 { path: PathBuf },
}

impl RepositoryIdentity {
    #[cfg(unix)]
    pub fn from_file(file: &std::fs::File) -> Result<Self, std::io::Error> {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        Ok(Self(format!("{DIRECTORY_IDENTITY_PREFIX}:{}:{}", metadata.dev(), metadata.ino())))
    }

    #[cfg(unix)]
    pub fn from_directory(path: &Path) -> Result<Self, RepositoryIdentityError> {
        use std::os::unix::fs::MetadataExt;
        let metadata = path.metadata().map_err(|error| RepositoryIdentityError::Metadata {
            path: path.to_path_buf(),
            kind: error.kind(),
            detail: error.to_string(),
        })?;
        Ok(Self(format!("{DIRECTORY_IDENTITY_PREFIX}:{}:{}", metadata.dev(), metadata.ino())))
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
        Ok((
            Self(format!("{DIRECTORY_IDENTITY_PREFIX}:{}:{}", metadata.dev(), metadata.ino())),
            file,
        ))
    }

    #[cfg(not(unix))]
    pub fn from_directory(path: &Path) -> Result<Self, RepositoryIdentityError> {
        let text = path
            .to_str()
            .ok_or_else(|| RepositoryIdentityError::NotUtf8 { path: path.to_path_buf() })?;
        Ok(Self(format!("{PATH_IDENTITY_PREFIX}:{text}")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
