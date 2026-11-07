use crate::config::{self, PrivateConfig};
use rustix::fs::{
    AtFlags, Dir, FileType, FlockOperation, Mode, OFlags, Stat, flock, fstat, open, openat, statat,
    unlinkat,
};
use shared_errors::DaemonBootstrapError as Error;
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use tokio::task::JoinSet;

const ROOT_UID: u32 = 0;
const MODE_BITS: u32 = 0o7777;
const OWNER_MODE: u32 = 0o700;
const UNTRUSTED_WRITE: u32 = 0o022;
const STICKY_BIT: u32 = 0o1000;
const OWNED_FILE_NAMES: [&str; 2] = [config::CONFIG_NAME, config::TOKEN_NAME];
const PRIVATE_FILE: Mode = Mode::from_raw_mode(0o600);
const PRIVATE_DIRECTORY: Mode = Mode::RWXU;
const ROOT_OWNER_REASON: &str = "root directory has an unexpected owner";
const ROOT_MODE_REASON: &str = "root directory is group or world writable";
const OWNER_REASON: &str = "directory has an unexpected owner";
const PRIVATE_CHILD_REASON: &str = "directory below a writable ancestor is not private";
const WRITABLE_REASON: &str = "writable ancestor is not root owned and sticky";
const PARENT_WRITABLE_REASON: &str = "private parent is group or world writable";
const PARENT_MODE_REASON: &str = "private parent mode is not 0700";
pub const CONNECTION_FAILED: &str = "GitVane daemon connection failed";

pub type Result<T> = std::result::Result<T, Error>;

pub struct Runtime {
    pub config: PrivateConfig,
    parent: File,
    name: std::ffi::OsString,
    socket: Option<Stat>,
    owned: bool,
    drained: bool,
    data: Option<store::OwnedRemoteData>,
}
impl Runtime {
    pub fn claim(path: &Path, owned: bool) -> Result<Self> {
        let config = config::load(path).map_err(lifecycle)?;
        match flock(&config.token_file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(error) if error == rustix::io::Errno::WOULDBLOCK => return Err(Error::Conflict),
            Err(error) => return Err(io("claim_runtime", error.into())),
        }
        config::verify_directory(&config).map_err(lifecycle)?;
        verify_file(&config.directory, config::CONFIG_NAME, &config.config_file)?;
        verify_file(&config.directory, config::TOKEN_NAME, &config.token_file)?;
        let parent_path = path.parent().ok_or(Error::InvalidPath)?;
        let parent = if owned {
            private_parent(parent_path)?
        } else {
            config::open_directory(parent_path).map_err(lifecycle)?
        };
        let name = path.file_name().ok_or(Error::InvalidPath)?.to_owned();
        verify_directory(&parent, &name, &config.directory)?;
        match statat(&config.directory, config::SOCKET_NAME, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => return Err(Error::Conflict),
            Err(error) if error == rustix::io::Errno::NOENT => {}
            Err(error) => return Err(io("inspect_socket", error.into())),
        }
        if owned {
            verify_population(&config.directory, false)?;
        }
        Ok(Self { config, parent, name, socket: None, owned, drained: true, data: None })
    }
    pub fn claim_data(&mut self) -> Result<()> {
        if self.owned {
            let base = self.config.path.parent().ok_or(Error::InvalidPath)?;
            self.data = Some(store::OwnedRemoteData::claim(base).map_err(claim_failure)?);
        }
        Ok(())
    }
    pub fn inherit_data_lock_into_runtime_children(&self) -> Result<()> {
        match &self.data {
            Some(data) => agents::microvm::inherited_lock::inherit_into_runtime_children(
                data.runtime_child_lock().map_err(lifecycle)?,
            )
            .map_err(claim_failure),
            None => Ok(()),
        }
    }
    pub fn published(&mut self) -> Result<()> {
        match &mut self.data {
            Some(data) => data.publish().map_err(lifecycle),
            None => Ok(()),
        }
    }
    pub fn work_started(&mut self) {
        self.drained = false;
    }
    pub fn work_drained(&mut self) {
        self.drained = true;
    }
    pub fn socket_created(&mut self) -> Result<()> {
        let metadata =
            statat(&self.config.directory, config::SOCKET_NAME, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|error| io("capture_socket", error.into()))?;
        if FileType::from_raw_mode(metadata.st_mode) != FileType::Socket
            || metadata.st_uid != rustix::process::geteuid().as_raw()
            || metadata.st_nlink != 1
        {
            return Err(Error::UnsafeResource);
        }
        self.socket = Some(metadata);
        Ok(())
    }
    pub fn finish(mut self, primary: Result<()>) -> Result<()> {
        if !self.drained {
            return combine(
                primary,
                Err(io("runtime_not_drained", std::io::ErrorKind::Interrupted.into())),
            );
        }
        let released = match self.data.take() {
            Some(data) => data.release().map_err(lifecycle),
            None => Ok(()),
        };
        combine(primary, combine(released, self.cleanup()))
    }
    fn cleanup(&self) -> Result<()> {
        config::verify_directory(&self.config).map_err(lifecycle)?;
        verify_directory(&self.parent, &self.name, &self.config.directory)?;
        if self.owned {
            verify_file(&self.config.directory, config::CONFIG_NAME, &self.config.config_file)?;
            verify_file(&self.config.directory, config::TOKEN_NAME, &self.config.token_file)?;
            verify_population(&self.config.directory, self.socket.is_some())?;
        }
        if let Some(expected) = &self.socket {
            let current =
                statat(&self.config.directory, config::SOCKET_NAME, AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(|error| io("verify_socket", error.into()))?;
            if !same_inode(&current, expected)
                || FileType::from_raw_mode(current.st_mode) != FileType::Socket
                || current.st_uid != rustix::process::geteuid().as_raw()
                || current.st_nlink != 1
            {
                return Err(Error::UnsafeResource);
            }
            unlinkat(&self.config.directory, config::SOCKET_NAME, AtFlags::empty())
                .map_err(|error| io("remove_socket", error.into()))?;
            sync(&self.config.directory)?;
        }
        if self.owned {
            for name in OWNED_FILE_NAMES {
                unlinkat(&self.config.directory, name, AtFlags::empty())
                    .map_err(|error| io("remove_owned_file", error.into()))?;
                sync(&self.config.directory)?;
            }
            unlinkat(&self.parent, &self.name, AtFlags::REMOVEDIR)
                .map_err(|error| io("remove_owned_runtime", error.into()))?;
            sync(&self.parent)?;
        }
        Ok(())
    }
}
pub(crate) fn private_parent(path: &Path) -> Result<File> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = File::from(
        open("/", flags, Mode::empty()).map_err(|error| io("open_owner_root", error.into()))?,
    );
    let root = directory.metadata().map_err(|error| io("owner_root", error))?;
    if root.uid() != ROOT_UID {
        return Err(unsafe_ancestry(Path::new("/"), &root, ROOT_OWNER_REASON));
    }
    if root.mode() & UNTRUSTED_WRITE != 0 {
        return Err(unsafe_ancestry(Path::new("/"), &root, ROOT_MODE_REASON));
    }
    let mut private_child = false;
    let mut current = PathBuf::from("/");
    for part in path.components() {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => {
                current.push(name);
                directory = File::from(
                    openat(&directory, name, flags, Mode::empty())
                        .map_err(|error| io("open_owner_parent", error.into()))?,
                );
                let metadata = directory.metadata().map_err(|error| io("owner_ancestry", error))?;
                if metadata.uid() != ROOT_UID
                    && metadata.uid() != rustix::process::geteuid().as_raw()
                {
                    return Err(unsafe_ancestry(&current, &metadata, OWNER_REASON));
                }
                if private_child
                    && (metadata.uid() != rustix::process::geteuid().as_raw()
                        || metadata.mode() & MODE_BITS != OWNER_MODE)
                {
                    return Err(unsafe_ancestry(&current, &metadata, PRIVATE_CHILD_REASON));
                }
                private_child = metadata.mode() & UNTRUSTED_WRITE != 0;
                if private_child
                    && (metadata.uid() != ROOT_UID || metadata.mode() & STICKY_BIT == 0)
                {
                    return Err(unsafe_ancestry(&current, &metadata, WRITABLE_REASON));
                }
            }
            _ => return Err(Error::InvalidPath),
        }
    }
    let metadata = directory.metadata().map_err(|error| io("owner_parent", error))?;
    if private_child {
        return Err(unsafe_ancestry(path, &metadata, PARENT_WRITABLE_REASON));
    }
    if metadata.uid() != rustix::process::geteuid().as_raw() {
        return Err(unsafe_ancestry(path, &metadata, OWNER_REASON));
    }
    if metadata.mode() & MODE_BITS != OWNER_MODE {
        return Err(unsafe_ancestry(path, &metadata, PARENT_MODE_REASON));
    }
    Ok(directory)
}
fn unsafe_ancestry(path: &Path, metadata: &std::fs::Metadata, reason: &'static str) -> Error {
    Error::UnsafeAncestry {
        path: path.to_path_buf(),
        reason,
        uid: metadata.uid(),
        mode: metadata.mode() & MODE_BITS,
    }
}
pub(crate) fn optional_config_present(
    directory: &Path,
    name: &str,
    operation: &'static str,
) -> Result<bool> {
    for path in [directory.to_path_buf(), directory.join(name)] {
        match std::fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(io(operation, error)),
        }
    }
    Ok(true)
}
fn verify_population(directory: &File, socket: bool) -> Result<()> {
    let entries = Dir::read_from(directory).map_err(|error| io("read_runtime", error.into()))?;
    let mut count = 0;
    for entry in entries {
        let entry = entry.map_err(|error| io("read_runtime_entry", error.into()))?;
        match entry.file_name().to_bytes() {
            b"." | b".." => {}
            name if OWNED_FILE_NAMES.iter().any(|expected| name == expected.as_bytes()) => {
                count += 1
            }
            name if socket && name == config::SOCKET_NAME.as_bytes() => count += 1,
            _ => return Err(Error::UnsafeResource),
        }
    }
    let expected = OWNED_FILE_NAMES.len() + usize::from(socket);
    if count != expected {
        return Err(Error::UnsafeResource);
    }
    Ok(())
}
fn verify_directory(parent: &File, name: &std::ffi::OsStr, expected: &File) -> Result<()> {
    let current = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
        .map_err(|error| io("verify_runtime", error.into()))?;
    if !same_inode(&current, &identity(expected)?)
        || current.st_uid != rustix::process::geteuid().as_raw()
        || FileType::from_raw_mode(current.st_mode) != FileType::Directory
        || Mode::from_raw_mode(current.st_mode) != PRIVATE_DIRECTORY
    {
        return Err(Error::UnsafeResource);
    }
    Ok(())
}
fn verify_file(parent: &File, name: &str, expected: &File) -> Result<()> {
    let current = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
        .map_err(|error| io("verify_owned_file", error.into()))?;
    if !same_inode(&current, &identity(expected)?)
        || current.st_uid != rustix::process::geteuid().as_raw()
        || current.st_nlink != 1
        || FileType::from_raw_mode(current.st_mode) != FileType::RegularFile
        || Mode::from_raw_mode(current.st_mode) != PRIVATE_FILE
    {
        return Err(Error::UnsafeResource);
    }
    Ok(())
}
fn identity(file: &File) -> Result<Stat> {
    fstat(file).map_err(|error| io("retained_identity", error.into()))
}
fn same_inode(left: &Stat, right: &Stat) -> bool {
    left.st_dev == right.st_dev && left.st_ino == right.st_ino
}
fn sync(file: &File) -> Result<()> {
    file.sync_all().map_err(|error| io("sync_runtime", error))
}
fn claim_failure(source: shared_errors::Error) -> Error {
    match source {
        shared_errors::Error::OwnedRemoteDataBusy => Error::OwnedRemoteDataBusy,
        other => lifecycle(other),
    }
}
pub fn lifecycle(source: shared_errors::Error) -> Error {
    io("serve", std::io::Error::other(source))
}
pub fn io(operation: &'static str, source: std::io::Error) -> Error {
    Error::Io { operation, source }
}
pub fn combine(primary: Result<()>, cleanup: Result<()>) -> Result<()> {
    match (primary, cleanup) {
        (Ok(()), result) | (result, Ok(())) => result,
        (Err(primary), Err(cleanup)) => {
            Err(Error::CleanupFailed { primary: Box::new(primary), cleanup: Box::new(cleanup) })
        }
    }
}
pub async fn abort_and_join_connections(
    connections: &mut JoinSet<shared_errors::Result<()>>,
) -> Result<()> {
    connections.abort_all();
    let mut outcome = Ok(());
    while let Some(joined) = connections.join_next().await {
        let joined = match joined {
            Ok(Ok(())) => Ok(()),
            Ok(Err(shared_errors::Error::RemotePeerClosed)) => Ok(()),
            Ok(Err(error)) => {
                eprintln!("{CONNECTION_FAILED}: {error}");
                Err(lifecycle(error))
            }
            Err(error) if error.is_cancelled() => Ok(()),
            Err(error) => Err(Error::ConnectionTaskFailed { reason: error.to_string() }),
        };
        outcome = combine(outcome, joined);
    }
    outcome
}
