use rustix::fs::{AtFlags, Mode, OFlags, RenameFlags, open, openat, renameat_with, unlinkat};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::AccountToolKind;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialPublication {
    Published,
    ConcurrentLoginRestored,
    ConcurrentWritesPreserved,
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

fn discard(directory: &File, pending: &str) -> Result<()> {
    unlinkat(directory, pending, AtFlags::empty()).map_err(|_| unavailable())?;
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
        || {},
        || {},
    )
}

#[cfg(feature = "test-support")]
pub fn replace_selected_cli_credential_with_interleaving_for_test(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    before_publish: impl FnOnce(),
    before_restore: impl FnOnce(),
) -> Result<CredentialPublication> {
    replace_selected_cli_credential_with_interleaving(
        tool,
        profile_root,
        profile,
        expected,
        bytes,
        before_publish,
        before_restore,
    )
}

fn replace_selected_cli_credential_with_interleaving(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    before_publish: impl FnOnce(),
    before_restore: impl FnOnce(),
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
    let name = format!(
        "{TEMPORARY_CREDENTIAL_PREFIX}{}",
        random.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
    );
    let mode = Mode::RUSR.union(Mode::WUSR);
    let mut pending = File::from(
        openat(&directory, name.as_str(), CREATE_FLAGS, mode).map_err(|_| unavailable())?,
    );
    let written = pending
        .set_permissions(std::fs::Permissions::from_mode(PRIVATE_CREDENTIAL_MODE))
        .and_then(|()| pending.write_all(bytes))
        .and_then(|()| pending.sync_all())
        .and_then(|()| pending.metadata());
    let refreshed = match written {
        Ok(metadata) => FileIdentity::of(&metadata),
        Err(_) => {
            discard(&directory, name.as_str())?;
            return Err(unavailable());
        }
    };
    before_publish();
    if exchange(&directory, name.as_str(), credential).is_err() {
        discard(&directory, name.as_str())?;
        return Err(unavailable());
    }
    if read_displaced(&directory, name.as_str()).holds(expected) {
        discard(&directory, name.as_str())?;
        return Ok(CredentialPublication::Published);
    }
    before_restore();
    exchange(&directory, name.as_str(), credential)?;
    if read_displaced(&directory, name.as_str()).is_unchanged(refreshed, bytes) {
        discard(&directory, name.as_str())?;
        return Ok(CredentialPublication::ConcurrentLoginRestored);
    }
    exchange(&directory, name.as_str(), credential)?;
    directory.sync_all().map_err(|_| unavailable())?;
    Ok(CredentialPublication::ConcurrentWritesPreserved)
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
