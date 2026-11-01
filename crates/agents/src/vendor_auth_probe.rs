use rustix::fs::{
    AtFlags, FlockOperation, Mode, OFlags, RenameFlags, flock, linkat, mkdirat, open, openat,
    renameat_with, unlinkat,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::AccountToolKind;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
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
const SETTLED_CREDENTIAL_PREFIX: &str = ".settled-";
const BACKUP_CREDENTIAL_PREFIX: &str = ".backup-";
const RESCUE_CREDENTIAL_PREFIX: &str = ".rescue-";
const PRESERVED_LOGIN_PREFIX: &str = ".host-login-";
const SETTLEMENT_DIRECTORY_PREFIX: &str = ".credential-settlement-";
const MANAGED_CREDENTIAL_FILE: &str = ".gitvane-auth.json";
const MANAGED_CREDENTIAL_LOCK_FILE: &str = ".gitvane-auth.lock";
const MANAGED_CREDENTIAL_BYTE_CAP: u64 = CREDENTIAL_BYTE_CAP * 4 + 1_024;
const SOURCE_DIGEST_BYTES: usize = 32;
const TEMPORARY_NAME_BYTES: usize = 16;
const PRIVATE_CREDENTIAL_MODE: u32 = 0o600;
const PRIVATE_SETTLEMENT_MODE: u32 = 0o300;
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
    read_managed_bytes_snapshot_with_mode(directory, name, true)
}

fn read_managed_bytes_snapshot_with_mode(
    directory: &File,
    name: &str,
    require_private_mode: bool,
) -> Result<Option<(FileIdentity, Vec<u8>)>> {
    open_managed(directory, name, require_private_mode)
        .map(|held| held.map(|held| (held.identity, held.bytes)))
}

struct HeldManagedFile {
    file: File,
    identity: FileIdentity,
    links: u64,
    bytes: Vec<u8>,
}

impl HeldManagedFile {
    fn is_sole_link_of(&self, own: FileIdentity, bytes: &[u8]) -> bool {
        self.links == PRIVATE_FILE_LINKS
            && own.same_file(self.identity)
            && self.bytes.as_slice() == bytes
    }

    fn is_single_link_unchanged(&mut self, bytes: &[u8]) -> Result<bool> {
        self.file.seek(SeekFrom::Start(0)).map_err(|_| unavailable())?;
        self.bytes = read_managed_bytes(&mut self.file)?;
        self.links = self.file.metadata().map_err(|_| unavailable())?.nlink();
        Ok(self.links == PRIVATE_FILE_LINKS && self.bytes.as_slice() == bytes)
    }
}

fn read_managed_bytes(file: &mut File) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    Read::by_ref(file)
        .take(MANAGED_CREDENTIAL_BYTE_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.len() as u64 > MANAGED_CREDENTIAL_BYTE_CAP {
        return Err(unavailable());
    }
    Ok(bytes)
}

fn open_managed(
    directory: &File,
    name: &str,
    require_private_mode: bool,
) -> Result<Option<HeldManagedFile>> {
    let mut file = match openat(directory, name, CREDENTIAL_FLAGS, Mode::empty()) {
        Ok(file) => File::from(file),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    let metadata = file.metadata().map_err(|_| unavailable())?;
    if !metadata.is_file()
        || metadata.len() > MANAGED_CREDENTIAL_BYTE_CAP
        || require_private_mode && metadata.permissions().mode() & 0o777 != PRIVATE_CREDENTIAL_MODE
    {
        return Err(unavailable());
    }
    let bytes = read_managed_bytes(&mut file)?;
    Ok(Some(HeldManagedFile {
        file,
        identity: FileIdentity::of(&metadata),
        links: metadata.nlink(),
        bytes,
    }))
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

struct PendingPublication<'a> {
    directory: &'a File,
    settlement: File,
    settlement_name: String,
    name: String,
    settled_name: String,
    backup_name: String,
    rescue_name: String,
    preserved_name: String,
    profile: &'a Path,
}

impl PendingPublication<'_> {
    fn temporary_path(&self) -> PathBuf {
        self.profile.join(&self.settlement_name).join(&self.name)
    }

    fn preserved_path(&self) -> PathBuf {
        self.profile.join(&self.preserved_name)
    }

    fn settled_path(&self) -> PathBuf {
        self.profile.join(&self.settlement_name).join(&self.settled_name)
    }

    fn backup_path(&self) -> PathBuf {
        self.profile.join(&self.settlement_name).join(&self.backup_name)
    }

    fn rescue_path(&self) -> PathBuf {
        self.profile.join(&self.settlement_name).join(&self.rescue_name)
    }

    fn settlement_path(&self) -> PathBuf {
        self.profile.join(&self.settlement_name)
    }

    fn finish(&self) -> Result<()> {
        unlinkat(self.directory, self.settlement_name.as_str(), AtFlags::REMOVEDIR)
            .map_err(|_| unavailable())?;
        self.directory.sync_all().map_err(|_| unavailable())
    }

    fn finish_empty(&self) -> Result<()> {
        match unlinkat(self.directory, self.settlement_name.as_str(), AtFlags::REMOVEDIR) {
            Ok(()) => self.directory.sync_all().map_err(|_| unavailable()),
            Err(rustix::io::Errno::NOTEMPTY) | Err(rustix::io::Errno::EXIST) => {
                match renameat_with(
                    &self.settlement,
                    self.name.as_str(),
                    &self.settlement,
                    self.settled_name.as_str(),
                    RenameFlags::NOREPLACE,
                ) {
                    Ok(()) => self.preserve_named(self.settled_name.as_str(), self.settled_path()),
                    Err(rustix::io::Errno::NOENT) => {
                        Err(Error::CredentialPublicationPreserved { path: self.settlement_path() })
                    }
                    Err(_) => {
                        Err(Error::CredentialPublicationPreserved { path: self.temporary_path() })
                    }
                }
            }
            Err(_) => Err(Error::CredentialPublicationPreserved { path: self.settlement_path() }),
        }
    }

    fn preserve(&self) -> Result<()> {
        match self.move_to_settled(|_| {}) {
            Ok(true) => self.preserve_named(self.settled_name.as_str(), self.settled_path()),
            Ok(false) => Err(unavailable()),
            Err(_) => {
                renameat_with(
                    &self.settlement,
                    self.name.as_str(),
                    &self.settlement,
                    self.backup_name.as_str(),
                    RenameFlags::NOREPLACE,
                )
                .map_err(|_| Error::CredentialPublicationPreserved {
                    path: self.temporary_path(),
                })?;
                self.preserve_named(self.backup_name.as_str(), self.backup_path())
            }
        }
    }

    fn preserve_named(&self, name: &str, path: PathBuf) -> Result<()> {
        let preserved = self.move_preserved(name, path)?;
        Err(Error::CredentialPublicationPreserved { path: preserved })
    }

    fn move_preserved(&self, name: &str, path: PathBuf) -> Result<PathBuf> {
        renameat_with(
            &self.settlement,
            name,
            self.directory,
            self.preserved_name.as_str(),
            RenameFlags::NOREPLACE,
        )
        .map_err(|_| Error::CredentialPublicationPreserved { path })?;
        self.finish()
            .map_err(|_| Error::CredentialPublicationPreserved { path: self.preserved_path() })?;
        Ok(self.preserved_path())
    }

    fn move_to_settled(&self, before_rename: impl FnOnce(&Path)) -> Result<bool> {
        self.settlement
            .set_permissions(std::fs::Permissions::from_mode(PRIVATE_SETTLEMENT_MODE))
            .map_err(|_| Error::CredentialPublicationPreserved { path: self.temporary_path() })?;
        before_rename(&self.settled_path());
        match renameat_with(
            &self.settlement,
            self.name.as_str(),
            &self.settlement,
            self.settled_name.as_str(),
            RenameFlags::NOREPLACE,
        ) {
            Ok(()) => Ok(true),
            Err(rustix::io::Errno::NOENT) => {
                self.finish_empty()?;
                Ok(false)
            }
            Err(_) => Err(Error::CredentialPublicationPreserved { path: self.temporary_path() }),
        }
    }

    fn discard(&self, own: FileIdentity, bytes: &[u8]) -> Result<()> {
        match self.move_to_settled(|_| {}) {
            Ok(true) => self.reconcile_settled(own, bytes, || {}, || {}),
            Ok(false) => Ok(()),
            Err(_) => {
                self.reconcile_temporary(own, bytes)?;
                Err(Error::CredentialPublicationPreserved { path: self.settled_path() })
            }
        }
    }

    fn reconcile_temporary(&self, own: FileIdentity, bytes: &[u8]) -> Result<()> {
        renameat_with(
            &self.settlement,
            self.name.as_str(),
            &self.settlement,
            self.backup_name.as_str(),
            RenameFlags::NOREPLACE,
        )
        .map_err(|_| Error::CredentialPublicationPreserved { path: self.temporary_path() })?;
        self.reconcile_named(self.backup_name.as_str(), self.backup_path(), own, bytes, || {})
    }

    fn reconcile_settled(
        &self,
        own: FileIdentity,
        bytes: &[u8],
        before_unlink: impl FnOnce(),
        after_unlink: impl FnOnce(),
    ) -> Result<()> {
        let settled = open_managed(&self.settlement, self.settled_name.as_str(), false);
        if !matches!(settled, Ok(Some(ref held)) if held.is_sole_link_of(own, bytes)) {
            return self.preserve_named(self.settled_name.as_str(), self.settled_path());
        }
        before_unlink();
        renameat_with(
            &self.settlement,
            self.settled_name.as_str(),
            &self.settlement,
            self.backup_name.as_str(),
            RenameFlags::NOREPLACE,
        )
        .map_err(|_| Error::CredentialPublicationPreserved { path: self.settled_path() })?;
        self.reconcile_named(
            self.backup_name.as_str(),
            self.backup_path(),
            own,
            bytes,
            after_unlink,
        )
    }

    fn reconcile_named(
        &self,
        name: &str,
        path: PathBuf,
        own: FileIdentity,
        bytes: &[u8],
        after_unlink: impl FnOnce(),
    ) -> Result<()> {
        let mut held = match open_managed(&self.settlement, name, false) {
            Ok(Some(held)) => held,
            Ok(None) => return self.finish_empty(),
            Err(_) => return self.preserve_named(name, path),
        };
        if !held.is_sole_link_of(own, bytes) {
            return self.preserve_named(name, path);
        }
        linkat(
            &self.settlement,
            name,
            &self.settlement,
            self.rescue_name.as_str(),
            AtFlags::empty(),
        )
        .map_err(|_| Error::CredentialPublicationPreserved { path: path.clone() })?;
        unlinkat(&self.settlement, name, AtFlags::empty())
            .map_err(|_| Error::CredentialPublicationPreserved { path: path.clone() })?;
        after_unlink();
        match held.is_single_link_unchanged(bytes) {
            Ok(true) => {
                unlinkat(&self.settlement, self.rescue_name.as_str(), AtFlags::empty()).map_err(
                    |_| Error::CredentialPublicationPreserved { path: self.rescue_path() },
                )?;
                self.finish_empty()
            }
            Ok(false) | Err(_) => {
                self.preserve_named(self.rescue_name.as_str(), self.rescue_path())
            }
        }
    }
}

fn exchange_managed(settlement: &File, pending: &str, directory: &File) -> Result<()> {
    renameat_with(settlement, pending, directory, MANAGED_CREDENTIAL_FILE, RenameFlags::EXCHANGE)
        .map_err(|_| unavailable())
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
        CredentialPublicationHooks {
            before_write: |_: &Path| Ok(()),
            before_publish: || {},
            after_publish: || {},
            before_cleanup: || {},
            before_settlement: |_: &Path| {},
            before_unlink: || {},
            after_unlink: || {},
        },
    )
}

pub struct CredentialPublicationHooks<
    BeforeWrite,
    BeforePublish,
    AfterPublish,
    BeforeCleanup,
    BeforeSettlement,
    BeforeUnlink,
    AfterUnlink,
> {
    pub before_write: BeforeWrite,
    pub before_publish: BeforePublish,
    pub after_publish: AfterPublish,
    pub before_cleanup: BeforeCleanup,
    pub before_settlement: BeforeSettlement,
    pub before_unlink: BeforeUnlink,
    pub after_unlink: AfterUnlink,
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
        CredentialPublicationHooks {
            before_write: |_: &Path| Ok(()),
            before_publish,
            after_publish,
            before_cleanup: || {},
            before_settlement: |_: &Path| {},
            before_unlink: || {},
            after_unlink: || {},
        },
    )
}

#[cfg(feature = "test-support")]
pub fn replace_selected_cli_credential_with_cleanup_for_test(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    hooks: CredentialPublicationHooks<
        impl FnOnce(&Path) -> std::io::Result<()>,
        impl FnOnce(),
        impl FnOnce(),
        impl FnOnce(),
        impl FnOnce(&Path),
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
        hooks,
    )
}

fn replace_selected_cli_credential_with_interleaving(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    hooks: CredentialPublicationHooks<
        impl FnOnce(&Path) -> std::io::Result<()>,
        impl FnOnce(),
        impl FnOnce(),
        impl FnOnce(),
        impl FnOnce(&Path),
        impl FnOnce(),
        impl FnOnce(),
    >,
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
    let mut random = [0_u8; TEMPORARY_NAME_BYTES];
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    let suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    let settlement_suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let name = format!("{TEMPORARY_CREDENTIAL_PREFIX}{suffix}");
    let preserved_name = format!("{PRESERVED_LOGIN_PREFIX}{suffix}");
    let settlement_name = format!("{SETTLEMENT_DIRECTORY_PREFIX}{settlement_suffix}");
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    let settled_suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let settled_name = format!("{SETTLED_CREDENTIAL_PREFIX}{settled_suffix}");
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    let backup_suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let backup_name = format!("{BACKUP_CREDENTIAL_PREFIX}{backup_suffix}");
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    let rescue_suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let rescue_name = format!("{RESCUE_CREDENTIAL_PREFIX}{rescue_suffix}");
    mkdirat(&directory, settlement_name.as_str(), Mode::RWXU).map_err(|_| unavailable())?;
    let settlement =
        match openat(&directory, settlement_name.as_str(), DIRECTORY_FLAGS, Mode::empty()) {
            Ok(settlement) => File::from(settlement),
            Err(_) => {
                unlinkat(&directory, settlement_name.as_str(), AtFlags::REMOVEDIR)
                    .map_err(|_| unavailable())?;
                return Err(unavailable());
            }
        };
    if settlement.set_permissions(std::fs::Permissions::from_mode(PRIVATE_SETTLEMENT_MODE)).is_err()
    {
        unlinkat(&directory, settlement_name.as_str(), AtFlags::REMOVEDIR)
            .map_err(|_| unavailable())?;
        return Err(unavailable());
    }
    let publication = PendingPublication {
        directory: &directory,
        settlement,
        settlement_name,
        name,
        settled_name,
        backup_name,
        rescue_name,
        preserved_name,
        profile,
    };
    let mode = Mode::RUSR.union(Mode::WUSR);
    let mut pending =
        match openat(&publication.settlement, publication.name.as_str(), CREATE_FLAGS, mode) {
            Ok(pending) => File::from(pending),
            Err(_) => {
                publication.finish()?;
                return Err(unavailable());
            }
        };
    let created = match pending.metadata() {
        Ok(metadata) => FileIdentity::of(&metadata),
        Err(_) => {
            publication.preserve()?;
            return Err(unavailable());
        }
    };
    let written = (hooks.before_write)(&publication.settled_path())
        .and_then(|()| {
            pending.set_permissions(std::fs::Permissions::from_mode(PRIVATE_CREDENTIAL_MODE))
        })
        .and_then(|()| pending.write_all(&record_bytes))
        .and_then(|()| pending.sync_all())
        .and_then(|()| pending.metadata());
    let published = match written {
        Ok(metadata) => FileIdentity::of(&metadata),
        Err(_) => {
            match read_managed_bytes_snapshot_with_mode(
                &publication.settlement,
                publication.name.as_str(),
                false,
            ) {
                Ok(Some((identity, current)))
                    if created.same_file(identity) && record_bytes.starts_with(&current) =>
                {
                    publication.discard(created, &current)?;
                }
                Ok(None) => publication.finish_empty()?,
                Ok(Some(_)) | Err(_) => publication.preserve()?,
            }
            return Err(unavailable());
        }
    };
    let unchanged = match read_credential_snapshot(&directory, credential) {
        Ok(snapshot) => {
            snapshot.is_some_and(|(identity, bytes)| identity == source && bytes == source_bytes)
        }
        Err(error) => {
            publication.discard(published, &record_bytes)?;
            return Err(error);
        }
    };
    if !unchanged {
        publication.discard(published, &record_bytes)?;
        return Ok(CredentialPublication::ConcurrentLoginRestored);
    }
    (hooks.before_publish)();
    let _lock = match lock_managed(&directory) {
        Ok(lock) => lock,
        Err(error) => {
            publication.discard(published, &record_bytes)?;
            return Err(error);
        }
    };
    let current_managed = match read_managed_bytes_snapshot(&directory, MANAGED_CREDENTIAL_FILE) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            publication.discard(published, &record_bytes)?;
            return Err(error);
        }
    };
    let managed_unchanged = match (&previous, current_managed) {
        (None, None) => true,
        (Some(previous), Some((identity, bytes))) => previous.matches(identity, &bytes),
        _ => false,
    };
    if !managed_unchanged {
        publication.discard(published, &record_bytes)?;
        return Ok(CredentialPublication::ConcurrentWritesPreserved);
    }
    match previous {
        Some(previous) => {
            if exchange_managed(&publication.settlement, publication.name.as_str(), &directory)
                .is_err()
            {
                publication.discard(published, &record_bytes)?;
                return Err(unavailable());
            }
            (hooks.before_cleanup)();
            match publication.move_to_settled(hooks.before_settlement) {
                Ok(true) => {}
                Ok(false) => return Err(unavailable()),
                Err(_) => {
                    publication.reconcile_temporary(previous.identity, &previous.bytes)?;
                    return Err(Error::CredentialPublicationPreserved {
                        path: publication.settled_path(),
                    });
                }
            }
            publication.reconcile_settled(
                previous.identity,
                &previous.bytes,
                hooks.before_unlink,
                hooks.after_unlink,
            )?;
        }
        None => {
            match renameat_with(
                &publication.settlement,
                publication.name.as_str(),
                &directory,
                MANAGED_CREDENTIAL_FILE,
                RenameFlags::NOREPLACE,
            ) {
                Ok(()) => {
                    (hooks.before_cleanup)();
                    publication.finish_empty()?;
                }
                Err(rustix::io::Errno::EXIST) => {
                    publication.discard(published, &record_bytes)?;
                    return Ok(CredentialPublication::ConcurrentWritesPreserved);
                }
                Err(_) => {
                    publication.discard(published, &record_bytes)?;
                    return Err(unavailable());
                }
            }
        }
    }
    directory.sync_all().map_err(|_| unavailable())?;
    (hooks.after_publish)();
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
