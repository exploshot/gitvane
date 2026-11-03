use rustix::fs::{
    AtFlags, FlockOperation, Mode, OFlags, RenameFlags, Stat, flock, mkdirat, open, openat,
    renameat_with, statat, unlinkat,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, CredentialSettlementCause, Error, Result};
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
const QUARANTINE_DIRECTORY_PREFIX: &str = ".gitvane-quarantine-";
const QUARANTINED_CREDENTIAL_NAME: &str = "credential";
const MANAGED_CREDENTIAL_FILE: &str = ".gitvane-auth.json";
const MANAGED_CREDENTIAL_LOCK_FILE: &str = ".gitvane-auth.lock";
const MANAGED_CREDENTIAL_BYTE_CAP: u64 = CREDENTIAL_BYTE_CAP * 4 + 1_024;
const SOURCE_DIGEST_BYTES: usize = 32;
const TEMPORARY_NAME_BYTES: usize = 16;
const PRIVATE_CREDENTIAL_MODE: u32 = 0o600;
const PRIVATE_QUARANTINE_MODE: u32 = 0o700;
const PRIVATE_FILE_LINKS: u64 = 1;
const LOCK_FLAGS: OFlags = OFlags::RDWR
    .union(OFlags::CREATE)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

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
    read_credential_snapshot(directory, name).map(|snapshot| snapshot.map(|(_, bytes)| bytes))
}

fn read_credential_snapshot(
    directory: &File,
    name: &OsStr,
) -> Result<Option<(FileIdentity, Vec<u8>)>> {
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
    validate_credential(&bytes)?;
    Ok(Some((FileIdentity::of(&metadata), bytes)))
}

fn validate_credential(bytes: &[u8]) -> Result<()> {
    if bytes.len() > CREDENTIAL_BYTE_CAP as usize
        || !serde_json::from_slice::<serde_json::Value>(bytes)
            .map_err(|_| unavailable())?
            .is_object()
    {
        return Err(unavailable());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialPublication {
    Published,
    ConcurrentLoginRestored,
    ConcurrentWritesPreserved,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Serialize)]
struct FileIdentity {
    device: u64,
    inode: u64,
    changed_seconds: i64,
    changed_nanoseconds: i64,
}

impl FileIdentity {
    fn of(metadata: &std::fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            changed_seconds: metadata.ctime(),
            changed_nanoseconds: metadata.ctime_nsec(),
        }
    }

    fn same_file(self, other: Self) -> bool {
        self.device == other.device && self.inode == other.inode
    }

    fn same_stat(self, stat: &Stat) -> bool {
        #[cfg(target_os = "linux")]
        let device = stat.st_dev;
        #[cfg(not(target_os = "linux"))]
        let device = stat.st_dev as u64;
        self.device == device && self.inode == stat.st_ino
    }
}

struct ManagedSnapshot {
    identity: FileIdentity,
    bytes: Vec<u8>,
    credential: ManagedCredential,
}

impl ManagedSnapshot {
    fn matches(&self, identity: FileIdentity, bytes: &[u8]) -> bool {
        self.identity.same_file(identity) && self.bytes.as_slice() == bytes
    }
}

#[derive(Deserialize, Serialize)]
struct ManagedCredential {
    source: FileIdentity,
    source_digest: [u8; SOURCE_DIGEST_BYTES],
    refreshed_bytes: Vec<u8>,
}

impl ManagedCredential {
    fn matches_source(&self, source: FileIdentity, bytes: &[u8]) -> bool {
        let digest: [u8; SOURCE_DIGEST_BYTES] = Sha256::digest(bytes).into();
        self.source == source && self.source_digest == digest
    }
}

fn read_managed_bytes_snapshot(
    directory: &File,
    name: &str,
) -> Result<Option<(FileIdentity, Vec<u8>)>> {
    let mut file = match openat(directory, name, CREDENTIAL_FLAGS, Mode::empty()) {
        Ok(file) => File::from(file),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    let metadata = file.metadata().map_err(|_| unavailable())?;
    if !metadata.is_file()
        || metadata.len() > MANAGED_CREDENTIAL_BYTE_CAP
        || metadata.permissions().mode() & 0o777 != PRIVATE_CREDENTIAL_MODE
    {
        return Err(unavailable());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(MANAGED_CREDENTIAL_BYTE_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.len() as u64 > MANAGED_CREDENTIAL_BYTE_CAP {
        return Err(unavailable());
    }
    Ok(Some((FileIdentity::of(&metadata), bytes)))
}

fn read_managed_snapshot(directory: &File) -> Result<Option<ManagedSnapshot>> {
    read_managed_bytes_snapshot(directory, MANAGED_CREDENTIAL_FILE)?
        .map(|(identity, bytes)| {
            let credential: ManagedCredential =
                serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
            validate_credential(&credential.refreshed_bytes)?;
            Ok(ManagedSnapshot { identity, bytes, credential })
        })
        .transpose()
}

fn read_managed(directory: &File) -> Result<Option<ManagedCredential>> {
    read_managed_snapshot(directory).map(|snapshot| snapshot.map(|snapshot| snapshot.credential))
}

fn effective_credential(directory: &File, name: &OsStr) -> Result<Vec<u8>> {
    let (identity, bytes) = read_credential_snapshot(directory, name)?.ok_or_else(unavailable)?;
    match read_managed(directory)? {
        Some(managed) if managed.matches_source(identity, &bytes) => {
            let (latest_identity, latest_bytes) =
                read_credential_snapshot(directory, name)?.ok_or_else(unavailable)?;
            if managed.matches_source(latest_identity, &latest_bytes) {
                Ok(managed.refreshed_bytes)
            } else {
                Ok(latest_bytes)
            }
        }
        Some(_) | None => Ok(bytes),
    }
}

type MetadataReader = fn(&File) -> std::io::Result<std::fs::Metadata>;

fn random_name(prefix: &str) -> Result<String> {
    let mut random = [0_u8; TEMPORARY_NAME_BYTES];
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    Ok(format!("{prefix}{}", random.iter().map(|byte| format!("{byte:02x}")).collect::<String>()))
}

fn preserved(path: PathBuf, cause: CredentialSettlementCause) -> Error {
    Error::CredentialPublicationPreserved { path, cause }
}

#[derive(Clone, Copy)]
enum OnMismatch<'b> {
    Restore,
    RemoveOwned,
    RollBack(FileIdentity, &'b [u8]),
}

struct Settlement<'a> {
    directory: &'a File,
    profile: &'a Path,
    name: &'a str,
    quarantine_name: String,
    quarantine: File,
    read_metadata: MetadataReader,
    before_removal: &'a dyn Fn(),
}

impl Settlement<'_> {
    fn new<'a>(
        directory: &'a File,
        profile: &'a Path,
        name: &'a str,
        read_metadata: MetadataReader,
        before_removal: &'a dyn Fn(),
    ) -> Result<Settlement<'a>> {
        let quarantine_name = random_name(QUARANTINE_DIRECTORY_PREFIX)?;
        mkdirat(directory, quarantine_name.as_str(), Mode::RWXU).map_err(|_| unavailable())?;
        let quarantine = match Self::open_quarantine(directory, &quarantine_name) {
            Ok(quarantine) => quarantine,
            Err(error) => {
                unlinkat(directory, quarantine_name.as_str(), AtFlags::REMOVEDIR)
                    .map_err(|_| unavailable())?;
                return Err(error);
            }
        };
        Ok(Settlement {
            directory,
            profile,
            name,
            quarantine_name,
            quarantine,
            read_metadata,
            before_removal,
        })
    }

    fn retire(&self, expected: FileIdentity, expected_bytes: &[u8]) -> Result<()> {
        self.retire_inner(Some(expected), expected_bytes, OnMismatch::Restore).map(|_| ())
    }

    fn retire_owned(&self, created: FileIdentity, created_bytes: &[u8]) -> Result<()> {
        self.retire_inner(Some(created), created_bytes, OnMismatch::RemoveOwned).map(|_| ())
    }

    fn retire_empty(&self) -> Result<()> {
        self.retire_inner(None, &[], OnMismatch::Restore).map(|_| ())
    }

    fn retire_displaced(
        &self,
        expected: FileIdentity,
        expected_bytes: &[u8],
        published: FileIdentity,
        published_bytes: &[u8],
    ) -> Result<CredentialPublication> {
        self.retire_inner(
            Some(expected),
            expected_bytes,
            OnMismatch::RollBack(published, published_bytes),
        )
    }

    fn retire_inner(
        &self,
        expected: Option<FileIdentity>,
        expected_bytes: &[u8],
        mismatch: OnMismatch<'_>,
    ) -> Result<CredentialPublication> {
        match renameat_with(
            self.directory,
            self.name,
            &self.quarantine,
            QUARANTINED_CREDENTIAL_NAME,
            RenameFlags::NOREPLACE,
        ) {
            Ok(()) => {}
            Err(_) => return self.retire_unmoved(expected, expected_bytes),
        }
        match (self.verify(expected, expected_bytes, self.read_metadata), mismatch) {
            (Ok(()), _) => self.remove_quarantined(),
            (Err(cause), OnMismatch::RollBack(published, published_bytes)) => self
                .rollback_displaced(
                    expected.ok_or_else(unavailable)?,
                    expected_bytes,
                    published,
                    published_bytes,
                    cause,
                ),
            (Err(cause), OnMismatch::RemoveOwned) => self.remove_owned(expected, cause),
            (Err(cause), OnMismatch::Restore) => self.restore(cause),
        }
    }

    fn remove_quarantined(&self) -> Result<CredentialPublication> {
        if unlinkat(&self.quarantine, QUARANTINED_CREDENTIAL_NAME, AtFlags::empty()).is_err() {
            return self.restore(CredentialSettlementCause::Unremovable);
        }
        self.remove_quarantine().map(|()| CredentialPublication::Published)
    }

    fn remove_owned(
        &self,
        created: Option<FileIdentity>,
        cause: CredentialSettlementCause,
    ) -> Result<CredentialPublication> {
        let Some(created) = created else {
            return self.restore(cause);
        };
        match statat(&self.quarantine, QUARANTINED_CREDENTIAL_NAME, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(current) if created.same_stat(&current) => self.remove_quarantined(),
            Ok(_) => self.restore(CredentialSettlementCause::Replaced),
            Err(_) => self.restore(cause),
        }
    }

    fn retire_unmoved(
        &self,
        expected: Option<FileIdentity>,
        expected_bytes: &[u8],
    ) -> Result<CredentialPublication> {
        let entry = match openat(self.directory, self.name, CREDENTIAL_FLAGS, Mode::empty()) {
            Ok(entry) => File::from(entry),
            Err(rustix::io::Errno::NOENT) => {
                self.remove_quarantine()?;
                return Ok(CredentialPublication::Published);
            }
            Err(_) => return self.preserve_unmoved(CredentialSettlementCause::Unverifiable),
        };
        let verified = match entry.metadata() {
            Ok(metadata) => FileIdentity::of(&metadata),
            Err(_) => return self.preserve_unmoved(CredentialSettlementCause::Unverifiable),
        };
        if let Err(cause) = Self::verify_file(entry, expected, expected_bytes, File::metadata) {
            return self.preserve_unmoved(cause);
        }
        (self.before_removal)();
        match statat(self.directory, self.name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(current) if verified.same_stat(&current) => {}
            Ok(_) => return self.preserve_unmoved(CredentialSettlementCause::Replaced),
            Err(rustix::io::Errno::NOENT) => {
                self.remove_quarantine()?;
                return Ok(CredentialPublication::Published);
            }
            Err(_) => return self.preserve_unmoved(CredentialSettlementCause::Unverifiable),
        }
        if unlinkat(self.directory, self.name, AtFlags::empty()).is_err() {
            return self.preserve_unmoved(CredentialSettlementCause::Unremovable);
        }
        self.remove_quarantine()?;
        Ok(CredentialPublication::Published)
    }

    fn preserve_unmoved<T>(&self, cause: CredentialSettlementCause) -> Result<T> {
        let cause = match self.remove_quarantine() {
            Ok(()) => cause,
            Err(_) => CredentialSettlementCause::Unremovable,
        };
        Err(preserved(self.profile.join(self.name), cause))
    }

    fn rollback_displaced(
        &self,
        displaced: FileIdentity,
        displaced_bytes: &[u8],
        published: FileIdentity,
        published_bytes: &[u8],
        cause: CredentialSettlementCause,
    ) -> Result<CredentialPublication> {
        let current = match read_managed_bytes_snapshot(self.directory, MANAGED_CREDENTIAL_FILE) {
            Ok(current) => current,
            Err(_) => {
                return self.discard_displaced(
                    displaced,
                    displaced_bytes,
                    CredentialSettlementCause::Unverifiable,
                );
            }
        };
        if !current.is_some_and(|(identity, bytes)| {
            published.same_file(identity) && bytes == published_bytes
        }) {
            return self.discard_displaced(
                displaced,
                displaced_bytes,
                CredentialSettlementCause::Replaced,
            );
        }
        if renameat_with(
            &self.quarantine,
            QUARANTINED_CREDENTIAL_NAME,
            self.directory,
            MANAGED_CREDENTIAL_FILE,
            RenameFlags::EXCHANGE,
        )
        .is_err()
        {
            return self.discard_displaced(
                displaced,
                displaced_bytes,
                CredentialSettlementCause::Unverifiable,
            );
        }
        if let Err(cause) = self.verify(Some(published), published_bytes, File::metadata) {
            if renameat_with(
                &self.quarantine,
                QUARANTINED_CREDENTIAL_NAME,
                self.directory,
                MANAGED_CREDENTIAL_FILE,
                RenameFlags::EXCHANGE,
            )
            .is_err()
            {
                return self.restore(cause);
            }
            return self.discard_displaced(displaced, displaced_bytes, cause);
        }
        if unlinkat(&self.quarantine, QUARANTINED_CREDENTIAL_NAME, AtFlags::empty()).is_err() {
            return self.restore(CredentialSettlementCause::Unremovable);
        }
        self.remove_quarantine()
            .map_err(|_| preserved(self.profile.join(MANAGED_CREDENTIAL_FILE), cause))?;
        match cause {
            CredentialSettlementCause::Replaced => {
                Ok(CredentialPublication::ConcurrentWritesPreserved)
            }
            _ => Err(preserved(self.profile.join(MANAGED_CREDENTIAL_FILE), cause)),
        }
    }

    fn discard_displaced(
        &self,
        displaced: FileIdentity,
        displaced_bytes: &[u8],
        cause: CredentialSettlementCause,
    ) -> Result<CredentialPublication> {
        if let Err(failure) = self.verify(Some(displaced), displaced_bytes, File::metadata) {
            return self.restore(failure);
        }
        if unlinkat(&self.quarantine, QUARANTINED_CREDENTIAL_NAME, AtFlags::empty()).is_err() {
            return self.restore(CredentialSettlementCause::Unremovable);
        }
        self.remove_quarantine()
            .map_err(|_| preserved(self.profile.join(MANAGED_CREDENTIAL_FILE), cause))?;
        Err(preserved(self.profile.join(MANAGED_CREDENTIAL_FILE), cause))
    }

    fn open_quarantine(directory: &File, quarantine_name: &str) -> Result<File> {
        let quarantine = File::from(
            openat(directory, quarantine_name, DIRECTORY_FLAGS, Mode::empty())
                .map_err(|_| unavailable())?,
        );
        quarantine
            .set_permissions(std::fs::Permissions::from_mode(PRIVATE_QUARANTINE_MODE))
            .map_err(|_| unavailable())?;
        Ok(quarantine)
    }

    fn verify(
        &self,
        expected: Option<FileIdentity>,
        expected_bytes: &[u8],
        read_metadata: MetadataReader,
    ) -> std::result::Result<(), CredentialSettlementCause> {
        let entry = File::from(
            openat(&self.quarantine, QUARANTINED_CREDENTIAL_NAME, CREDENTIAL_FLAGS, Mode::empty())
                .map_err(|_| CredentialSettlementCause::Unverifiable)?,
        );
        Self::verify_file(entry, expected, expected_bytes, read_metadata)
    }

    fn verify_file(
        mut entry: File,
        expected: Option<FileIdentity>,
        expected_bytes: &[u8],
        read_metadata: MetadataReader,
    ) -> std::result::Result<(), CredentialSettlementCause> {
        if let Some(expected) = expected {
            let metadata =
                read_metadata(&entry).map_err(|_| CredentialSettlementCause::Unverifiable)?;
            if !metadata.is_file() || !FileIdentity::of(&metadata).same_file(expected) {
                return Err(CredentialSettlementCause::Replaced);
            }
        }
        let mut bytes = Vec::new();
        Read::by_ref(&mut entry)
            .take(expected_bytes.len() as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| CredentialSettlementCause::Unverifiable)?;
        if bytes != expected_bytes {
            return Err(CredentialSettlementCause::Replaced);
        }
        Ok(())
    }

    fn restore<T>(&self, cause: CredentialSettlementCause) -> Result<T> {
        match renameat_with(
            &self.quarantine,
            QUARANTINED_CREDENTIAL_NAME,
            self.directory,
            self.name,
            RenameFlags::NOREPLACE,
        ) {
            Ok(()) => {
                let path = self.profile.join(self.name);
                self.remove_quarantine().map_err(|_| preserved(path.clone(), cause))?;
                Err(preserved(path, cause))
            }
            Err(_) => Err(preserved(self.quarantined_path(), cause)),
        }
    }

    fn quarantined_path(&self) -> PathBuf {
        self.profile.join(&self.quarantine_name).join(QUARANTINED_CREDENTIAL_NAME)
    }

    fn remove_quarantine(&self) -> Result<()> {
        match unlinkat(self.directory, self.quarantine_name.as_str(), AtFlags::REMOVEDIR) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => {}
            Err(_) => return Err(unavailable()),
        }
        self.directory.sync_all().map_err(|_| unavailable())
    }
}

fn exchange_managed(directory: &File, pending: &str) -> Result<()> {
    renameat_with(directory, pending, directory, MANAGED_CREDENTIAL_FILE, RenameFlags::EXCHANGE)
        .map_err(|_| unavailable())
}

fn pending_matches(
    directory: &File,
    name: &str,
    identity: FileIdentity,
    digest: [u8; SOURCE_DIGEST_BYTES],
) -> Result<bool> {
    let current = read_managed_bytes_snapshot(directory, name)?;
    Ok(current.is_some_and(|(found, current_bytes)| {
        let current_digest: [u8; SOURCE_DIGEST_BYTES] = Sha256::digest(&current_bytes).into();
        identity.same_file(found) && current_digest == digest
    }))
}

fn lock_managed(directory: &File) -> Result<File> {
    let mode = Mode::RUSR.union(Mode::WUSR);
    let lock = File::from(
        openat(directory, MANAGED_CREDENTIAL_LOCK_FILE, LOCK_FLAGS, mode)
            .map_err(|_| unavailable())?,
    );
    let metadata = lock.metadata().map_err(|_| unavailable())?;
    if !metadata.is_file()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o777 != PRIVATE_CREDENTIAL_MODE
        || metadata.nlink() != PRIVATE_FILE_LINKS
    {
        return Err(unavailable());
    }
    flock(&lock, FlockOperation::LockExclusive).map_err(|_| unavailable())?;
    let path = File::from(
        openat(directory, MANAGED_CREDENTIAL_LOCK_FILE, CREDENTIAL_FLAGS, Mode::empty())
            .map_err(|_| unavailable())?,
    );
    let current = path.metadata().map_err(|_| unavailable())?;
    if !FileIdentity::of(&metadata).same_file(FileIdentity::of(&current)) {
        return Err(unavailable());
    }
    Ok(lock)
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
        PublicationHooks {
            after_create: || {},
            before_publish: || {},
            after_exchange: || {},
            after_publish: || {},
            created_metadata: File::metadata,
            read_metadata: File::metadata,
            before_removal: || {},
        },
    )
}

struct PublicationHooks<AfterCreate, BeforePublish, AfterExchange, AfterPublish, BeforeRemoval> {
    after_create: AfterCreate,
    before_publish: BeforePublish,
    after_exchange: AfterExchange,
    after_publish: AfterPublish,
    created_metadata: MetadataReader,
    read_metadata: MetadataReader,
    before_removal: BeforeRemoval,
}

#[cfg(feature = "test-support")]
pub fn replace_selected_cli_credential_with_interleaving_for_test(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    before_publish: impl FnOnce(),
    after_publish: impl FnOnce(),
) -> Result<CredentialPublication> {
    replace_selected_cli_credential_with_interleaving(
        tool,
        profile_root,
        profile,
        expected,
        bytes,
        PublicationHooks {
            after_create: || {},
            before_publish,
            after_exchange: || {},
            after_publish,
            created_metadata: File::metadata,
            read_metadata: File::metadata,
            before_removal: || {},
        },
    )
}

#[cfg(feature = "test-support")]
pub fn replace_selected_cli_credential_with_exchange_interleaving_for_test(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    after_exchange: impl FnOnce(),
) -> Result<CredentialPublication> {
    replace_selected_cli_credential_with_interleaving(
        tool,
        profile_root,
        profile,
        expected,
        bytes,
        PublicationHooks {
            after_create: || {},
            before_publish: || {},
            after_exchange,
            after_publish: || {},
            created_metadata: File::metadata,
            read_metadata: File::metadata,
            before_removal: || {},
        },
    )
}

#[cfg(feature = "test-support")]
pub fn replace_selected_cli_credential_with_settlement_metadata_for_test(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    read_metadata: MetadataReader,
    after_publish: impl FnOnce(),
) -> Result<CredentialPublication> {
    replace_selected_cli_credential_with_interleaving(
        tool,
        profile_root,
        profile,
        expected,
        bytes,
        PublicationHooks {
            after_create: || {},
            before_publish: || {},
            after_exchange: || {},
            after_publish,
            created_metadata: File::metadata,
            read_metadata,
            before_removal: || {},
        },
    )
}

#[cfg(feature = "test-support")]
pub fn replace_selected_cli_credential_with_created_metadata_for_test(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    created_metadata: MetadataReader,
    after_create: impl FnOnce(),
) -> Result<CredentialPublication> {
    replace_selected_cli_credential_with_interleaving(
        tool,
        profile_root,
        profile,
        expected,
        bytes,
        PublicationHooks {
            after_create,
            before_publish: || {},
            after_exchange: || {},
            after_publish: || {},
            created_metadata,
            read_metadata: File::metadata,
            before_removal: || {},
        },
    )
}

#[cfg(feature = "test-support")]
pub fn replace_selected_cli_credential_with_removal_interleaving_for_test(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    after_publish: impl FnOnce(),
    before_removal: impl Fn(),
) -> Result<CredentialPublication> {
    replace_selected_cli_credential_with_interleaving(
        tool,
        profile_root,
        profile,
        expected,
        bytes,
        PublicationHooks {
            after_create: || {},
            before_publish: || {},
            after_exchange: || {},
            after_publish,
            created_metadata: File::metadata,
            read_metadata: File::metadata,
            before_removal,
        },
    )
}

fn replace_selected_cli_credential_with_interleaving(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    hooks: PublicationHooks<impl FnOnce(), impl FnOnce(), impl FnOnce(), impl FnOnce(), impl Fn()>,
) -> Result<CredentialPublication> {
    if tool != AccountToolKind::Codex || profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    validate_credential(bytes)?;
    let directory = open_directory(profile)?;
    let credential = credential_name(tool);
    let (source, source_bytes) =
        read_credential_snapshot(&directory, credential)?.ok_or_else(unavailable)?;
    let previous = read_managed_snapshot(&directory)?;
    let current = match &previous {
        Some(managed) if managed.credential.matches_source(source, &source_bytes) => {
            managed.credential.refreshed_bytes.as_slice()
        }
        Some(_) | None => source_bytes.as_slice(),
    };
    if current != expected {
        return Err(unavailable());
    }
    let record = ManagedCredential {
        source,
        source_digest: Sha256::digest(&source_bytes).into(),
        refreshed_bytes: bytes.to_vec(),
    };
    let record_bytes = serde_json::to_vec(&record).map_err(|_| unavailable())?;
    if record_bytes.len() as u64 > MANAGED_CREDENTIAL_BYTE_CAP {
        return Err(unavailable());
    }
    let record_digest: [u8; SOURCE_DIGEST_BYTES] = Sha256::digest(&record_bytes).into();
    let name = random_name(TEMPORARY_CREDENTIAL_PREFIX)?;
    let settlement = Settlement::new(
        &directory,
        profile,
        name.as_str(),
        hooks.read_metadata,
        &hooks.before_removal,
    )?;
    let mode = Mode::RUSR.union(Mode::WUSR);
    let mut pending = match openat(&directory, name.as_str(), CREATE_FLAGS, mode) {
        Ok(pending) => File::from(pending),
        Err(_) => {
            settlement.remove_quarantine()?;
            return Err(unavailable());
        }
    };
    (hooks.after_create)();
    let published = match (hooks.created_metadata)(&pending) {
        Ok(metadata) => FileIdentity::of(&metadata),
        Err(_) => {
            let metadata = match (hooks.created_metadata)(&pending) {
                Ok(metadata) => metadata,
                Err(_) => {
                    settlement.retire_empty()?;
                    return Err(unavailable());
                }
            };
            settlement.retire_owned(FileIdentity::of(&metadata), &[])?;
            return Err(unavailable());
        }
    };
    let mut written_len = 0;
    let written = pending
        .set_permissions(std::fs::Permissions::from_mode(PRIVATE_CREDENTIAL_MODE))
        .and_then(|()| {
            while written_len < record_bytes.len() {
                let count = pending.write(&record_bytes[written_len..])?;
                if count == 0 {
                    return Err(std::io::ErrorKind::WriteZero.into());
                }
                written_len += count;
            }
            Ok(())
        })
        .and_then(|()| pending.sync_all());
    if written.is_err() {
        settlement.retire_owned(published, &record_bytes[..written_len])?;
        return Err(unavailable());
    }
    let unchanged = match read_credential_snapshot(&directory, credential) {
        Ok(snapshot) => {
            snapshot.is_some_and(|(identity, bytes)| identity == source && bytes == source_bytes)
        }
        Err(error) => {
            settlement.retire_owned(published, &record_bytes)?;
            return Err(error);
        }
    };
    if !unchanged {
        settlement.retire_owned(published, &record_bytes)?;
        return Ok(CredentialPublication::ConcurrentLoginRestored);
    }
    (hooks.before_publish)();
    let _lock = match lock_managed(&directory) {
        Ok(lock) => lock,
        Err(error) => {
            settlement.retire_owned(published, &record_bytes)?;
            return Err(error);
        }
    };
    let current_managed = match read_managed_bytes_snapshot(&directory, MANAGED_CREDENTIAL_FILE) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            settlement.retire_owned(published, &record_bytes)?;
            return Err(error);
        }
    };
    let managed_unchanged = match (&previous, current_managed) {
        (None, None) => true,
        (Some(previous), Some((identity, bytes))) => previous.matches(identity, &bytes),
        _ => false,
    };
    if !managed_unchanged {
        settlement.retire_owned(published, &record_bytes)?;
        return Ok(CredentialPublication::ConcurrentWritesPreserved);
    }
    let pending_unchanged = pending_matches(&directory, name.as_str(), published, record_digest);
    if !pending_unchanged.is_ok_and(|unchanged| unchanged) {
        settlement.retire_owned(published, &record_bytes)?;
        return Err(unavailable());
    }
    match previous {
        Some(previous) => {
            if exchange_managed(&directory, name.as_str()).is_err() {
                settlement.retire_owned(published, &record_bytes)?;
                return Err(unavailable());
            }
            (hooks.after_exchange)();
            if !pending_matches(&directory, MANAGED_CREDENTIAL_FILE, published, record_digest)
                .is_ok_and(|unchanged| unchanged)
            {
                if exchange_managed(&directory, name.as_str()).is_err() {
                    settlement.retire(previous.identity, &previous.bytes)?;
                    return Err(unavailable());
                }
                settlement.retire_owned(published, &record_bytes)?;
                return Err(unavailable());
            }
            (hooks.after_publish)();
            let disposition = settlement.retire_displaced(
                previous.identity,
                &previous.bytes,
                published,
                &record_bytes,
            )?;
            if disposition == CredentialPublication::ConcurrentWritesPreserved {
                return Ok(disposition);
            }
        }
        None => {
            match renameat_with(
                &directory,
                name.as_str(),
                &directory,
                MANAGED_CREDENTIAL_FILE,
                RenameFlags::NOREPLACE,
            ) {
                Ok(()) => {}
                Err(rustix::io::Errno::EXIST) => {
                    settlement.retire_owned(published, &record_bytes)?;
                    return Ok(CredentialPublication::ConcurrentWritesPreserved);
                }
                Err(_) => {
                    settlement.retire_owned(published, &record_bytes)?;
                    return Err(unavailable());
                }
            }
            if !pending_matches(&directory, MANAGED_CREDENTIAL_FILE, published, record_digest)
                .is_ok_and(|unchanged| unchanged)
            {
                if renameat_with(
                    &directory,
                    MANAGED_CREDENTIAL_FILE,
                    &directory,
                    name.as_str(),
                    RenameFlags::NOREPLACE,
                )
                .is_err()
                {
                    return Err(preserved(
                        profile.join(MANAGED_CREDENTIAL_FILE),
                        CredentialSettlementCause::Unverifiable,
                    ));
                }
                settlement.retire_owned(published, &record_bytes)?;
                return Err(unavailable());
            }
            settlement.remove_quarantine()?;
            (hooks.after_publish)();
        }
    }
    directory.sync_all().map_err(|_| unavailable())?;
    let latest = read_managed_bytes_snapshot(&directory, MANAGED_CREDENTIAL_FILE)?;
    if !latest
        .is_some_and(|(identity, bytes)| published.same_file(identity) && bytes == record_bytes)
    {
        return Ok(CredentialPublication::ConcurrentWritesPreserved);
    }
    if read_credential_snapshot(&directory, credential)?
        .is_some_and(|(identity, bytes)| identity == source && bytes == source_bytes)
    {
        Ok(CredentialPublication::Published)
    } else {
        Ok(CredentialPublication::ConcurrentLoginRestored)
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
    match tool {
        AccountToolKind::Codex => effective_credential(&directory, credential_name(tool)),
        AccountToolKind::ClaudeCode => {
            read_credential_in_directory(&directory, credential_name(tool))?.ok_or_else(unavailable)
        }
    }
}
