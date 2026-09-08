use std::path::{Path, PathBuf};

#[cfg(unix)]
const DIRECTORY_IDENTITY_PREFIX: &str = "directory";

#[cfg(not(unix))]
const PATH_IDENTITY_PREFIX: &str = "path";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepositoryIdentity(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryIdentityError {
    Metadata { path: PathBuf, detail: String },
    NotUtf8 { path: PathBuf },
}

impl RepositoryIdentity {
    #[cfg(unix)]
    pub fn from_directory(path: &Path) -> Result<Self, RepositoryIdentityError> {
        use std::os::unix::fs::MetadataExt;
        let metadata = path.metadata().map_err(|error| RepositoryIdentityError::Metadata {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?;
        Ok(Self(format!("{DIRECTORY_IDENTITY_PREFIX}:{}:{}", metadata.dev(), metadata.ino())))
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
