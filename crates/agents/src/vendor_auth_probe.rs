use rustix::fs::{
    AtFlags, Mode, OFlags, RenameFlags, mkdirat, open, openat, renameat_with, unlinkat,
};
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
const SETTLEMENT_DIRECTORY_PREFIX: &str = ".credential-settlement-";
const SETTLEMENT_FILE: &str = "pending";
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
        .map(|credential| credential.map(|credential| credential.bytes))
}

struct CredentialSnapshot {
    identity: FileIdentity,
    bytes: Vec<u8>,
}

fn read_credential_in_directory(
    directory: &File,
    name: &OsStr,
) -> Result<Option<CredentialSnapshot>> {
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
    Ok(Some(CredentialSnapshot { identity: FileIdentity::of(&metadata), bytes }))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CredentialPublication {
    Published,
    ConcurrentLoginRestored,
    ConcurrentWritesPreserved { path: PathBuf },
}

pub struct CredentialInterleaving<Publish, Restore, Settle, Cleanup> {
    pub before_publish: Publish,
    pub before_restore: Restore,
    pub before_settle: Settle,
    pub before_cleanup: Cleanup,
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
            before_cleanup: || {},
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
    interleaving: CredentialInterleaving<
        impl FnOnce(),
        impl FnOnce(),
        impl FnOnce(),
        impl FnOnce(),
    >,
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
    interleaving: CredentialInterleaving<
        impl FnOnce(),
        impl FnOnce(),
        impl FnOnce(),
        impl FnOnce(),
    >,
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
    let expected_identity = match current {
        Some(current) if current.bytes == expected => current.identity,
        _ => return Err(unavailable()),
    };
    let mut random = [0_u8; TEMPORARY_NAME_BYTES];
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    let suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let name = format!("{TEMPORARY_CREDENTIAL_PREFIX}{suffix}");
    let preserved_name = format!("{PRESERVED_LOGIN_PREFIX}{suffix}");
    let settlement_name = format!("{SETTLEMENT_DIRECTORY_PREFIX}{suffix}");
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
        settlement_name: settlement_name.as_str(),
        settlement_path: profile.join(settlement_name.as_str()).join(SETTLEMENT_FILE),
        credential,
        expected,
        expected_identity,
        bytes,
    };
    let created = pending.metadata().map(|metadata| FileIdentity::of(&metadata)).map_err(|_| {
        Error::CredentialPublicationPreserved { path: publication.temporary_path.clone() }
    })?;
    let refreshed = match publication.stage(&mut pending) {
        Ok(refreshed) => refreshed,
        Err(error) => {
            publication.settle_created(created)?;
            return Err(error);
        }
    };
    let outcome =
        publication.publish(refreshed, interleaving.before_publish, interleaving.before_restore);
    (interleaving.before_settle)();
    publication.settle(refreshed, outcome, interleaving.before_cleanup)
}

struct PendingPublication<'a> {
    directory: &'a File,
    name: &'a str,
    temporary_path: PathBuf,
    preserved_name: &'a str,
    preserved_path: PathBuf,
    settlement_name: &'a str,
    settlement_path: PathBuf,
    credential: &'a OsStr,
    expected: &'a [u8],
    expected_identity: FileIdentity,
    bytes: &'a [u8],
}

impl PendingPublication<'_> {
    fn quarantine_pending(&self) -> Result<Option<File>> {
        let preserved =
            || Error::CredentialPublicationPreserved { path: self.temporary_path.clone() };
        mkdirat(self.directory, self.settlement_name, Mode::RWXU).map_err(|_| preserved())?;
        let settlement =
            match openat(self.directory, self.settlement_name, DIRECTORY_FLAGS, Mode::empty()) {
                Ok(settlement) => File::from(settlement),
                Err(_) => {
                    unlinkat(self.directory, self.settlement_name, AtFlags::REMOVEDIR)
                        .map_err(|_| preserved())?;
                    return Err(preserved());
                }
            };
        match renameat_with(
            self.directory,
            self.name,
            &settlement,
            SETTLEMENT_FILE,
            RenameFlags::NOREPLACE,
        ) {
            Ok(()) => Ok(Some(settlement)),
            Err(error) => {
                unlinkat(self.directory, self.settlement_name, AtFlags::REMOVEDIR)
                    .map_err(|_| preserved())?;
                if error == rustix::io::Errno::NOENT { Ok(None) } else { Err(preserved()) }
            }
        }
    }

    fn finish_settlement(&self) -> Result<()> {
        unlinkat(self.directory, self.settlement_name, AtFlags::REMOVEDIR)
            .map_err(|_| unavailable())?;
        self.directory.sync_all().map_err(|_| unavailable())
    }

    fn remove_quarantined(&self, settlement: &File) -> Result<()> {
        unlinkat(settlement, SETTLEMENT_FILE, AtFlags::empty()).map_err(|_| {
            Error::CredentialPublicationPreserved { path: self.settlement_path.clone() }
        })?;
        self.finish_settlement()
    }

    fn preserve_quarantined(&self, settlement: &File) -> Result<PathBuf> {
        renameat_with(
            settlement,
            SETTLEMENT_FILE,
            self.directory,
            self.preserved_name,
            RenameFlags::NOREPLACE,
        )
        .map_err(|_| Error::CredentialPublicationPreserved {
            path: self.settlement_path.clone(),
        })?;
        self.finish_settlement().map_err(|_| Error::CredentialPublicationPreserved {
            path: self.preserved_path.clone(),
        })?;
        Ok(self.preserved_path.clone())
    }

    fn settle_created(&self, created: FileIdentity) -> Result<()> {
        let settlement = match self.quarantine_pending()? {
            Some(settlement) => settlement,
            None => return Ok(()),
        };
        let displaced = read_displaced(&settlement, SETTLEMENT_FILE);
        if matches!(displaced, Displaced::Regular { identity, ref bytes }
            if identity == created && self.bytes.starts_with(bytes))
        {
            self.remove_quarantined(&settlement)
        } else {
            let path = self.preserve_quarantined(&settlement)?;
            Err(Error::CredentialPublicationPreserved { path })
        }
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
        before_cleanup: impl FnOnce(),
    ) -> Result<CredentialPublication> {
        let settlement = match self.quarantine_pending()? {
            Some(settlement) => settlement,
            None => {
                return match outcome {
                    Err(error) => Err(error),
                    Ok(_) => Err(unavailable()),
                };
            }
        };
        before_cleanup();
        let displaced = read_displaced(&settlement, SETTLEMENT_FILE);
        match outcome {
            Ok(CredentialPublication::Published)
                if displaced.is_unchanged(self.expected_identity, self.expected) =>
            {
                self.remove_quarantined(&settlement)?;
                Ok(CredentialPublication::Published)
            }
            Ok(CredentialPublication::ConcurrentLoginRestored)
                if displaced.is_unchanged(refreshed, self.bytes) =>
            {
                self.remove_quarantined(&settlement)?;
                Ok(CredentialPublication::ConcurrentLoginRestored)
            }
            Ok(CredentialPublication::ConcurrentWritesPreserved { .. }) => {
                let path = self.preserve_quarantined(&settlement)?;
                Ok(CredentialPublication::ConcurrentWritesPreserved { path })
            }
            Err(error) if displaced.is_unchanged(refreshed, self.bytes) => {
                self.remove_quarantined(&settlement)?;
                Err(error)
            }
            _ => {
                let path = self.preserve_quarantined(&settlement)?;
                Err(Error::CredentialPublicationPreserved { path })
            }
        }
    }

    fn publish(
        &self,
        refreshed: FileIdentity,
        before_publish: impl FnOnce(),
        before_restore: impl FnOnce(),
    ) -> Result<CredentialPublication> {
        before_publish();
        exchange(self.directory, self.name, self.credential)?;
        if read_displaced(self.directory, self.name).holds(self.expected) {
            return Ok(CredentialPublication::Published);
        }
        before_restore();
        exchange(self.directory, self.name, self.credential)?;
        if read_displaced(self.directory, self.name).is_unchanged(refreshed, self.bytes) {
            return Ok(CredentialPublication::ConcurrentLoginRestored);
        }
        exchange(self.directory, self.name, self.credential)?;
        self.directory.sync_all().map_err(|_| unavailable())?;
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
    read_credential_in_directory(&directory, credential_name(tool))?
        .map(|credential| credential.bytes)
        .ok_or_else(unavailable)
}
