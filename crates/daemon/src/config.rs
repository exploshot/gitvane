use rustix::fs::{open, openat, Mode, OFlags};
use serde::Deserialize;
use shared_errors::{Error, Result};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use workspace_runtime::repository_watch::MAX_SUBSCRIPTIONS;

pub const SOCKET_NAME: &str = "gitvane.sock";
pub(crate) const CONFIG_NAME: &str = "config.json";
pub(crate) const TOKEN_NAME: &str = "token";
const CONFIG_LIMIT: u64 = 32 * 1024;
const CONFIG_VERSION: u16 = 1;
const OWNER_DIRECTORY_MODE: u32 = 0o700;
const OWNER_FILE_MODE: u32 = 0o600;
const MODE_MASK: u32 = 0o7777;
const TOKEN_BYTES: usize = 32;
const INVALID: &str = "daemon configuration or private runtime directory is invalid";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repository {
    pub label: String,
    pub path: PathBuf,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    version: u16,
    repositories: Vec<Repository>,
}
pub struct PrivateConfig {
    pub directory: File,
    pub config_file: File,
    pub token_file: File,
    pub path: PathBuf,
    pub repositories: Vec<Repository>,
    pub token: [u8; TOKEN_BYTES],
}

pub fn load(path: &Path) -> Result<PrivateConfig> {
    let directory = open_directory(path)?;
    let metadata = directory.metadata().map_err(|_| invalid())?;
    if metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & MODE_MASK != OWNER_DIRECTORY_MODE
    {
        return Err(invalid());
    }
    let mut config_file = private_file(&directory, CONFIG_NAME)?;
    let bytes = read_bounded(&mut config_file, CONFIG_LIMIT)?;
    let config: Config = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if config.version != CONFIG_VERSION
        || config.repositories.is_empty()
        || config.repositories.len() > MAX_SUBSCRIPTIONS
    {
        return Err(invalid());
    }
    let mut token_file = private_file(&directory, TOKEN_NAME)?;
    if token_file.metadata().map_err(|_| invalid())?.len() != TOKEN_BYTES as u64 {
        return Err(invalid());
    }
    let mut token = [0; TOKEN_BYTES];
    token_file.read_exact(&mut token).map_err(|_| invalid())?;
    let mut trailing = [0; 1];
    if token_file.read(&mut trailing).map_err(|_| invalid())? != 0 {
        return Err(invalid());
    }
    Ok(PrivateConfig {
        directory,
        config_file,
        token_file,
        path: path.to_path_buf(),
        repositories: config.repositories,
        token,
    })
}
pub(crate) fn read_bounded(file: &mut File, limit: u64) -> Result<Vec<u8>> {
    if file.metadata().map_err(|_| invalid())?.len() > limit {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|_| invalid())?;
    if bytes.len() as u64 > limit {
        return Err(invalid());
    }
    Ok(bytes)
}
pub(crate) fn private_file(directory: &File, name: &str) -> Result<File> {
    let file = File::from(
        openat(
            directory,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|_| invalid())?,
    );
    let metadata = file.metadata().map_err(|_| invalid())?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & MODE_MASK != OWNER_FILE_MODE
    {
        return Err(invalid());
    }
    Ok(file)
}
pub(crate) fn open_directory(path: &Path) -> Result<File> {
    if !path.is_absolute() {
        return Err(invalid());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = File::from(open("/", flags, Mode::empty()).map_err(|_| invalid())?);
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                directory = File::from(
                    openat(&directory, name, flags, Mode::empty()).map_err(|_| invalid())?,
                );
            }
            _ => return Err(invalid()),
        }
    }
    Ok(directory)
}
pub fn verify_directory(config: &PrivateConfig) -> Result<()> {
    let current = open_directory(&config.path)?.metadata().map_err(|_| invalid())?;
    let original = config.directory.metadata().map_err(|_| invalid())?;
    if current.dev() != original.dev()
        || current.ino() != original.ino()
        || current.uid() != rustix::process::geteuid().as_raw()
        || current.mode() & MODE_MASK != OWNER_DIRECTORY_MODE
    {
        return Err(invalid());
    }
    Ok(())
}
fn invalid() -> Error {
    Error::Validation { reason: INVALID.to_owned() }
}

#[cfg(test)]
#[path = "../tests/unit/config.rs"]
mod tests;
