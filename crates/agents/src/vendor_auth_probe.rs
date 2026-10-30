use rustix::fs::{AtFlags, Mode, OFlags, RenameFlags, open, openat, renameat_with, unlinkat};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::AccountToolKind;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

const ROOT_DIRECTORY: &str = "/";
const CODEX_CREDENTIAL_FILE: &str = "auth.json";
const CLAUDE_CREDENTIAL_FILE: &str = ".credentials.json";
const CREDENTIAL_BYTE_CAP: u64 = 1_048_576;
const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const CREDENTIAL_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
const CREATE_FLAGS: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const TEMPORARY_CREDENTIAL_PREFIX: &str = ".credential-";
const PRESERVED_LOGIN_PREFIX: &str = ".host-login-";
const TEMPORARY_NAME_BYTES: usize = 16;
const PRIVATE_CREDENTIAL_MODE: u32 = 0o600;

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

fn open_directory(path: &Path) -> Result<File> {
    if !path.is_absolute() {
        return Err(unavailable());
    }
    let mut directory = File::from(
        open(Path::new(ROOT_DIRECTORY), DIRECTORY_FLAGS, Mode::empty())
            .map_err(|_| unavailable())?,
    );
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                directory = File::from(
                    openat(&directory, name, DIRECTORY_FLAGS, Mode::empty())
                        .map_err(|_| unavailable())?,
                );
            }
            _ => return Err(unavailable()),
        }
    }
    Ok(directory)
}

fn credential_name(tool: AccountToolKind) -> &'static OsStr {
    match tool {
        AccountToolKind::Codex => OsStr::new(CODEX_CREDENTIAL_FILE),
        AccountToolKind::ClaudeCode => OsStr::new(CLAUDE_CREDENTIAL_FILE),
    }
}

fn read_credential(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
) -> Result<Option<Vec<u8>>> {
    if profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    read_credential_in_directory(&directory, credential_name(tool))
}

fn read_credential_in_directory(directory: &File, name: &OsStr) -> Result<Option<Vec<u8>>> {
    let mut credential = match openat(directory, name, CREDENTIAL_FLAGS, Mode::empty()) {
        Ok(credential) => File::from(credential),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    let metadata = credential.metadata().map_err(|_| unavailable())?;
    if !metadata.is_file() {
        return Err(unavailable());
    }
    if metadata.len() > CREDENTIAL_BYTE_CAP {
        return Err(unavailable());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut credential)
        .take(CREDENTIAL_BYTE_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.len() as u64 > CREDENTIAL_BYTE_CAP {
        return Err(unavailable());
    }
    let valid = serde_json::from_slice::<serde_json::Value>(&bytes)
        .map(|value| value.is_object())
        .map_err(|_| unavailable())?;
    if !valid {
        return Err(unavailable());
    }
    Ok(Some(bytes))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CredentialPublication {
    Published,
    ConcurrentLoginRestored,
    ConcurrentWritesPreserved { path: PathBuf },
}

pub struct CredentialInterleaving<Publish, Restore, Settle> {
    pub before_publish: Publish,
    pub before_restore: Restore,
    pub before_settle: Settle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
}

impl FileIdentity {
    fn of(metadata: &std::fs::Metadata) -> Self {
        Self { device: metadata.dev(), inode: metadata.ino() }
    }
}

enum Displaced {
    Absent,
    Regular { identity: FileIdentity, bytes: Vec<u8> },
    Unreadable,
}

impl Displaced {
    fn holds(&self, expected: &[u8]) -> bool {
        matches!(self, Self::Regular { bytes, .. } if bytes == expected)
    }

    fn is_unchanged(&self, identity: FileIdentity, expected: &[u8]) -> bool {
        matches!(
            self,
            Self::Regular { identity: found, bytes } if *found == identity && bytes == expected
        )
    }
}

fn read_displaced(directory: &File, name: &str) -> Displaced {
    let mut file = match openat(directory, name, CREDENTIAL_FLAGS, Mode::empty()) {
        Ok(file) => File::from(file),
        Err(rustix::io::Errno::NOENT) => return Displaced::Absent,
        Err(_) => return Displaced::Unreadable,
    };
    let metadata = match file.metadata() {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return Displaced::Unreadable,
    };
    let mut bytes = Vec::new();
    match Read::by_ref(&mut file).take(CREDENTIAL_BYTE_CAP + 1).read_to_end(&mut bytes) {
        Ok(_) => Displaced::Regular { identity: FileIdentity::of(&metadata), bytes },
        Err(_) => Displaced::Unreadable,
    }
}

fn exchange(directory: &File, pending: &str, credential: &OsStr) -> Result<()> {
    renameat_with(directory, pending, directory, credential, RenameFlags::EXCHANGE)
        .map_err(|_| unavailable())
}

fn remove_pending(directory: &File, pending: &str) -> Result<()> {
    match unlinkat(directory, pending, AtFlags::empty()) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => {}
        Err(_) => return Err(unavailable()),
    }
    directory.sync_all().map_err(|_| unavailable())
}

pub fn replace_selected_cli_credential_if_unchanged(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
) -> Result<CredentialPublication> {
    replace_selected_cli_credential_with_interleaving(
        tool,
        profile_root,
        profile,
        expected,
        bytes,
        CredentialInterleaving {
            before_publish: || {},
            before_restore: || {},
            before_settle: || {},
        },
    )
}

#[cfg(feature = "test-support")]
pub fn replace_selected_cli_credential_with_interleaving_for_test(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    interleaving: CredentialInterleaving<impl FnOnce(), impl FnOnce(), impl FnOnce()>,
) -> Result<CredentialPublication> {
    replace_selected_cli_credential_with_interleaving(
        tool,
        profile_root,
        profile,
        expected,
        bytes,
        interleaving,
    )
}

fn replace_selected_cli_credential_with_interleaving(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    interleaving: CredentialInterleaving<impl FnOnce(), impl FnOnce(), impl FnOnce()>,
) -> Result<CredentialPublication> {
    if tool != AccountToolKind::Codex
        || profile.parent() != Some(profile_root)
        || bytes.len() > CREDENTIAL_BYTE_CAP as usize
    {
        return Err(unavailable());
    }
    let valid = serde_json::from_slice::<serde_json::Value>(bytes)
        .map(|value| value.is_object())
        .map_err(|_| unavailable())?;
    if !valid {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    let credential = credential_name(tool);
    let current = read_credential_in_directory(&directory, credential)?;
    if !matches!(current, Some(ref current) if current == expected) {
        return Err(unavailable());
    }
    let mut random = [0_u8; TEMPORARY_NAME_BYTES];
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    let suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let name = format!("{TEMPORARY_CREDENTIAL_PREFIX}{suffix}");
    let preserved_name = format!("{PRESERVED_LOGIN_PREFIX}{suffix}");
    let mode = Mode::RUSR.union(Mode::WUSR);
    let mut pending = File::from(
        openat(&directory, name.as_str(), CREATE_FLAGS, mode).map_err(|_| unavailable())?,
    );
    let publication = PendingPublication {
        directory: &directory,
        name: name.as_str(),
        temporary_path: profile.join(name.as_str()),
        preserved_name: preserved_name.as_str(),
        preserved_path: profile.join(preserved_name.as_str()),
        credential,
        expected,
        bytes,
    };
    let refreshed = match publication.stage(&mut pending) {
        Ok(refreshed) => refreshed,
        Err(error) => {
            remove_pending(&directory, name.as_str())?;
            return Err(error);
        }
    };
    let outcome = publication.publish(refreshed, interleaving);
    publication.settle(refreshed, outcome)
}

struct PendingPublication<'a> {
    directory: &'a File,
    name: &'a str,
    temporary_path: PathBuf,
    preserved_name: &'a str,
    preserved_path: PathBuf,
    credential: &'a OsStr,
    expected: &'a [u8],
    bytes: &'a [u8],
}

impl PendingPublication<'_> {
    fn preserve_pending(&self) -> Result<PathBuf> {
        renameat_with(
            self.directory,
            self.name,
            self.directory,
            self.preserved_name,
            RenameFlags::NOREPLACE,
        )
        .map_err(|_| Error::CredentialPublicationPreserved { path: self.temporary_path.clone() })?;
        self.directory.sync_all().map_err(|_| Error::CredentialPublicationPreserved {
            path: self.preserved_path.clone(),
        })?;
        Ok(self.preserved_path.clone())
    }

    fn stage(&self, pending: &mut File) -> Result<FileIdentity> {
        pending
            .set_permissions(std::fs::Permissions::from_mode(PRIVATE_CREDENTIAL_MODE))
            .and_then(|()| pending.write_all(self.bytes))
            .and_then(|()| pending.sync_all())
            .and_then(|()| pending.metadata())
            .map(|metadata| FileIdentity::of(&metadata))
            .map_err(|_| unavailable())
    }

    fn settle(
        &self,
        refreshed: FileIdentity,
        outcome: Result<CredentialPublication>,
    ) -> Result<CredentialPublication> {
        let error = match outcome {
            Ok(CredentialPublication::Published)
                if read_displaced(self.directory, self.name).holds(self.expected) =>
            {
                remove_pending(self.directory, self.name)?;
                return Ok(CredentialPublication::Published);
            }
            Ok(CredentialPublication::ConcurrentLoginRestored)
                if read_displaced(self.directory, self.name)
                    .is_unchanged(refreshed, self.bytes) =>
            {
                remove_pending(self.directory, self.name)?;
                return Ok(CredentialPublication::ConcurrentLoginRestored);
            }
            Ok(CredentialPublication::ConcurrentWritesPreserved { .. }) => {
                let path = self.preserve_pending()?;
                return Ok(CredentialPublication::ConcurrentWritesPreserved { path });
            }
            Ok(_) => unavailable(),
            Err(error) => error,
        };
        match read_displaced(self.directory, self.name) {
            Displaced::Absent => Err(error),
            displaced if displaced.is_unchanged(refreshed, self.bytes) => {
                remove_pending(self.directory, self.name)?;
                Err(error)
            }
            _ => {
                let path = self.preserve_pending()?;
                Err(Error::CredentialPublicationPreserved { path })
            }
        }
    }

    fn publish(
        &self,
        refreshed: FileIdentity,
        interleaving: CredentialInterleaving<impl FnOnce(), impl FnOnce(), impl FnOnce()>,
    ) -> Result<CredentialPublication> {
        (interleaving.before_publish)();
        exchange(self.directory, self.name, self.credential)?;
        if read_displaced(self.directory, self.name).holds(self.expected) {
            return Ok(CredentialPublication::Published);
        }
        (interleaving.before_restore)();
        exchange(self.directory, self.name, self.credential)?;
        if read_displaced(self.directory, self.name).is_unchanged(refreshed, self.bytes) {
            return Ok(CredentialPublication::ConcurrentLoginRestored);
        }
        exchange(self.directory, self.name, self.credential)?;
        self.directory.sync_all().map_err(|_| unavailable())?;
        (interleaving.before_settle)();
        Ok(CredentialPublication::ConcurrentWritesPreserved { path: self.preserved_path.clone() })
    }
}

pub fn vendor_auth_probe(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
) -> Result<bool> {
    read_credential(tool, profile_root, profile).map(|credential| credential.is_some())
}

pub fn read_selected_cli_credential(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
) -> Result<Vec<u8>> {
    if profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    read_credential_in_directory(&directory, credential_name(tool))?.ok_or_else(unavailable)
}
