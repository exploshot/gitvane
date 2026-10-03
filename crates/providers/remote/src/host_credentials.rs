use git_engine::{CredentialRequest, CredentialSource, GitCredential, RemoteScheme};
use rustix::fs::{AtFlags, Dev, FileType, Mode, OFlags, open, openat, statat};
use shared_errors::{Error, Result};
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

const AGENT_VARIABLE: &str = "SSH_AUTH_SOCK";
const ROOT_UID: u32 = 0;
const UNTRUSTED_WRITE: u32 = 0o022;
const UNTRUSTED_SOCKET_ACCESS: Mode = Mode::RWXG.union(Mode::RWXO);
const STICKY_BIT: u32 = 0o1000;
const MODE_BITS: u32 = 0o7777;
const PRIVATE_MODE: u32 = 0o700;
const INVALID_AGENT: &str = "configured host SSH agent socket is unavailable or unsafe";

pub struct HostSshAgent {
    socket: Option<SocketIdentity>,
}
struct SocketIdentity {
    path: PathBuf,
    device: Dev,
    inode: u64,
}

impl HostSshAgent {
    pub fn disabled() -> Self {
        Self { socket: None }
    }

    pub fn configured(path: PathBuf) -> Result<Self> {
        let (device, inode) = validate_socket(&path)?;
        Ok(Self { socket: Some(SocketIdentity { path, device, inode }) })
    }
}

fn validate_socket(path: &Path) -> Result<(Dev, u64)> {
    let invalid = || Error::Validation { reason: INVALID_AGENT.to_owned() };
    if !path.is_absolute() {
        return Err(invalid());
    }
    let owner = rustix::process::geteuid().as_raw();
    let parent = path.parent().ok_or_else(invalid)?;
    let directory = agent_parent(parent, owner)?;
    let name = path.file_name().ok_or_else(invalid)?;
    let metadata = statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| invalid())?;
    if FileType::from_raw_mode(metadata.st_mode) != FileType::Socket
        || metadata.st_uid != owner
        || Mode::from_raw_mode(metadata.st_mode).intersects(UNTRUSTED_SOCKET_ACCESS)
    {
        return Err(invalid());
    }
    Ok((metadata.st_dev, metadata.st_ino))
}

fn agent_parent(path: &Path, owner: u32) -> Result<File> {
    let invalid = || Error::Validation { reason: INVALID_AGENT.to_owned() };
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = File::from(open("/", flags, Mode::empty()).map_err(|_| invalid())?);
    let root = directory.metadata().map_err(|_| invalid())?;
    if root.uid() != ROOT_UID || root.mode() & UNTRUSTED_WRITE != 0 {
        return Err(invalid());
    }
    let mut requires_private_child = false;
    for part in path.components() {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => {
                directory = File::from(
                    openat(&directory, name, flags, Mode::empty()).map_err(|_| invalid())?,
                );
                let metadata = directory.metadata().map_err(|_| invalid())?;
                if (metadata.uid() != ROOT_UID && metadata.uid() != owner)
                    || (requires_private_child
                        && (metadata.uid() != owner || metadata.mode() & MODE_BITS != PRIVATE_MODE))
                {
                    return Err(invalid());
                }
                requires_private_child = metadata.mode() & UNTRUSTED_WRITE != 0;
                if requires_private_child
                    && (metadata.uid() != ROOT_UID || metadata.mode() & STICKY_BIT == 0)
                {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
    }
    let metadata = directory.metadata().map_err(|_| invalid())?;
    if requires_private_child || metadata.uid() != owner || metadata.mode() & UNTRUSTED_WRITE != 0 {
        return Err(invalid());
    }
    Ok(directory)
}

impl CredentialSource for HostSshAgent {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        let missing = || Error::MissingCredential {
            host: request.remote().host().to_owned(),
            username: request.username_from_url().map(str::to_owned),
        };
        let socket = self.socket.as_ref().ok_or_else(missing)?;
        if request.remote().scheme() != RemoteScheme::Ssh {
            return Err(missing());
        }
        let username = request
            .username_from_url()
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(missing)?;
        if std::env::var_os(AGENT_VARIABLE).as_deref() != Some(socket.path.as_os_str())
            || validate_socket(&socket.path).map_err(|_| missing())?
                != (socket.device, socket.inode)
        {
            return Err(missing());
        }
        if request.allowed().ssh_agent {
            return Ok(GitCredential::SshAgent { username: username.to_owned() });
        }
        if request.allowed().username {
            return Ok(GitCredential::Username { username: username.to_owned() });
        }
        Err(missing())
    }
}
