use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rustix::fs::{
    AtFlags, Dir, FileType, FlockOperation, Mode, OFlags, RenameFlags, flock, fstat, mkdirat, open,
    openat, renameat_with, statat, unlinkat,
};
use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, CredentialSettlementCause, Error, Result};
use shared_types::account_registry::{AccountToolKind, LoginEmail};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::File;
use std::io::{Read, Write};
use std::marker::PhantomData;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use tokio::time::{Instant, sleep};

const ROOT_DIRECTORY: &str = "/";
const CODEX_CREDENTIAL_FILE: &str = "auth.json";
const CLAUDE_CREDENTIAL_FILE: &str = ".credentials.json";
const CLAUDE_ACCOUNT_FILE: &str = ".claude.json";
const JSON_OBJECT_START: u8 = b'{';
const MAX_LOGIN_EMAIL_BYTES: usize = 254;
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
const LEGACY_TEMPORARY_PREFIX: &str = ".credential-";
const STAGING_DIRECTORY_PREFIX: &str = ".gitvane-staging-";
const STAGED_CREDENTIAL_NAME: &str = "credential";
const QUARANTINE_DIRECTORY_PREFIX: &str = ".gitvane-quarantine-";
const MANAGED_CREDENTIAL_FILE: &str = ".gitvane-auth.json";
const MANAGED_CREDENTIAL_LOCK_FILE: &str = ".gitvane-auth.lock";
const MANAGED_CREDENTIAL_BYTE_CAP: u64 = CREDENTIAL_BYTE_CAP * 4 + 1_024;
const SOURCE_DIGEST_BYTES: usize = 32;
const TEMPORARY_NAME_BYTES: usize = 16;
const TEMPORARY_NAME_HEX_DIGITS: usize = TEMPORARY_NAME_BYTES * 2;
const PRIVATE_CREDENTIAL_MODE: u32 = 0o600;
const PRIVATE_STAGING_MODE: u32 = 0o700;
const PRIVATE_FILE_LINKS: u64 = 1;
const CREDENTIAL_LOCK_RETRY: Duration = Duration::from_millis(50);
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

fn credential_name(tool: AccountToolKind) -> Result<&'static OsStr> {
    match tool {
        AccountToolKind::Codex => Ok(OsStr::new(CODEX_CREDENTIAL_FILE)),
        AccountToolKind::ClaudeCode => Ok(OsStr::new(CLAUDE_CREDENTIAL_FILE)),
        AccountToolKind::Antigravity => Err(unavailable()),
    }
}

fn read_credential_in_directory(directory: &File, name: &OsStr) -> Result<Option<Vec<u8>>> {
    read_credential_snapshot(directory, name).map(|snapshot| snapshot.map(|(_, bytes)| bytes))
}

fn read_credential_snapshot(
    directory: &File,
    name: &OsStr,
) -> Result<Option<(FileIdentity, Vec<u8>)>> {
    let snapshot = read_file_snapshot(directory, name)?;
    if let Some((_, bytes)) = &snapshot {
        validate_credential(bytes)?;
    }
    Ok(snapshot)
}

fn read_file_snapshot(directory: &File, name: &OsStr) -> Result<Option<(FileIdentity, Vec<u8>)>> {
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
    Ok(Some((FileIdentity::of(&metadata), bytes)))
}

fn require_json_object(bytes: &[u8]) -> Result<()> {
    if bytes.trim_ascii_start().first() != Some(&JSON_OBJECT_START) {
        return Err(unavailable());
    }
    Ok(())
}

fn validate_credential(bytes: &[u8]) -> Result<()> {
    if bytes.len() > CREDENTIAL_BYTE_CAP as usize {
        return Err(unavailable());
    }
    require_json_object(bytes)?;
    let text = std::str::from_utf8(bytes).map_err(|_| unavailable())?;
    serde_json::from_str::<serde_json::Value>(text).map_err(|_| unavailable())?;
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

struct Pinned {
    file: File,
    identity: FileIdentity,
    bytes: Vec<u8>,
}

impl Pinned {
    fn matches(&self, identity: FileIdentity, bytes: &[u8]) -> bool {
        self.identity.same_file(identity) && self.bytes.as_slice() == bytes
    }
}

struct ManagedSnapshot {
    pinned: Pinned,
    credential: ManagedCredential,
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

fn read_managed_bytes_snapshot(directory: &File, name: &str) -> Result<Option<Pinned>> {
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
    Ok(Some(Pinned { file, identity: FileIdentity::of(&metadata), bytes }))
}

fn read_managed_snapshot(directory: &File) -> Result<Option<ManagedSnapshot>> {
    read_managed_bytes_snapshot(directory, MANAGED_CREDENTIAL_FILE)?
        .map(|pinned| {
            let credential: ManagedCredential =
                serde_json::from_slice(&pinned.bytes).map_err(|_| unavailable())?;
            validate_credential(&credential.refreshed_bytes)?;
            Ok(ManagedSnapshot { pinned, credential })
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

fn random_name(prefix: &str) -> Result<String> {
    let mut random = [0_u8; TEMPORARY_NAME_BYTES];
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    Ok(format!("{prefix}{}", random.iter().map(|byte| format!("{byte:02x}")).collect::<String>()))
}

fn preserved(path: PathBuf, cause: CredentialSettlementCause) -> Error {
    Error::CredentialPublicationPreserved { path, cause }
}

fn verify_file(
    mut entry: File,
    expected: FileIdentity,
    expected_bytes: &[u8],
) -> std::result::Result<(), CredentialSettlementCause> {
    let metadata = entry.metadata().map_err(|_| CredentialSettlementCause::Unverifiable)?;
    if !metadata.is_file() || !FileIdentity::of(&metadata).same_file(expected) {
        return Err(CredentialSettlementCause::Replaced);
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

#[derive(Clone, Copy)]
enum Leftover {
    Container,
    Legacy,
}

const PROFILE_LEFTOVERS: [(&str, Leftover); 2] =
    [(STAGING_DIRECTORY_PREFIX, Leftover::Container), (LEGACY_TEMPORARY_PREFIX, Leftover::Legacy)];
const STAGING_LEFTOVERS: [(&str, Leftover); 1] =
    [(QUARANTINE_DIRECTORY_PREFIX, Leftover::Container)];

fn is_random_suffix(suffix: &[u8]) -> bool {
    suffix.len() == TEMPORARY_NAME_HEX_DIGITS
        && suffix.iter().all(|byte| matches!(*byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn leftover(name: &[u8], kinds: &[(&str, Leftover)]) -> Option<Leftover> {
    kinds
        .iter()
        .find(|(prefix, _)| name.strip_prefix(prefix.as_bytes()).is_some_and(is_random_suffix))
        .map(|(_, kind)| *kind)
}

fn reconcile_leftovers(
    directory: &File,
    parent: &Path,
    kinds: &[(&str, Leftover)],
    before_removal: &dyn Fn(),
) -> Result<()> {
    let mut leftovers = Vec::new();
    for entry in Dir::read_from(directory).map_err(|_| unavailable())? {
        let entry = entry.map_err(|_| unavailable())?;
        let name = entry.file_name().to_bytes();
        if let Some(kind) = leftover(name, kinds) {
            leftovers.push((OsStr::from_bytes(name).to_os_string(), kind));
        }
    }
    for (name, kind) in leftovers {
        match kind {
            Leftover::Container => {
                Staging::open(directory, parent.to_path_buf(), name, before_removal)?
                    .retire_leftover()?
            }
            Leftover::Legacy => Staging::create(
                directory,
                parent.to_path_buf(),
                STAGING_DIRECTORY_PREFIX,
                before_removal,
            )?
            .retire_legacy(&name)?,
        }
    }
    Ok(())
}

fn fill(file: &File, bytes: &[u8]) -> Result<FileIdentity> {
    file.set_permissions(std::fs::Permissions::from_mode(PRIVATE_CREDENTIAL_MODE))
        .map_err(|_| unavailable())?;
    let mut writer = file;
    writer.write_all(bytes).map_err(|_| unavailable())?;
    file.sync_all().map_err(|_| unavailable())?;
    file.metadata().map(|metadata| FileIdentity::of(&metadata)).map_err(|_| unavailable())
}

struct Staging<'a> {
    directory: &'a File,
    parent: PathBuf,
    name: OsString,
    handle: File,
    before_removal: &'a dyn Fn(),
    quarantine: Option<Quarantine>,
}

struct Quarantine {
    name: OsString,
    handle: File,
}

impl<'a> Staging<'a> {
    fn create(
        directory: &'a File,
        parent: PathBuf,
        prefix: &str,
        before_removal: &'a dyn Fn(),
    ) -> Result<Staging<'a>> {
        let name = OsString::from(random_name(prefix)?);
        mkdirat(directory, name.as_os_str(), Mode::RWXU).map_err(|_| unavailable())?;
        match Self::open(directory, parent.clone(), name.clone(), before_removal) {
            Ok(staging) => Ok(staging),
            Err(error) => {
                unlinkat(directory, name.as_os_str(), AtFlags::REMOVEDIR).map_err(|_| {
                    preserved(parent.join(name), CredentialSettlementCause::Unremovable)
                })?;
                Err(error)
            }
        }
    }

    fn open(
        directory: &'a File,
        parent: PathBuf,
        name: OsString,
        before_removal: &'a dyn Fn(),
    ) -> Result<Staging<'a>> {
        let path = parent.join(&name);
        let handle = File::from(
            openat(directory, name.as_os_str(), DIRECTORY_FLAGS, Mode::empty())
                .map_err(|_| preserved(path.clone(), CredentialSettlementCause::Replaced))?,
        );
        handle
            .set_permissions(std::fs::Permissions::from_mode(PRIVATE_STAGING_MODE))
            .map_err(|_| preserved(path, CredentialSettlementCause::Replaced))?;
        Ok(Staging { directory, parent, name, handle, before_removal, quarantine: None })
    }

    fn path(&self) -> PathBuf {
        self.parent.join(&self.name)
    }

    fn staged_path(&self) -> PathBuf {
        self.path().join(STAGED_CREDENTIAL_NAME)
    }

    fn reserve_quarantine(&mut self) -> Result<()> {
        let quarantine = Staging::create(
            &self.handle,
            self.path(),
            QUARANTINE_DIRECTORY_PREFIX,
            self.before_removal,
        )?;
        self.quarantine = Some(Quarantine { name: quarantine.name, handle: quarantine.handle });
        Ok(())
    }

    fn stage(&mut self, bytes: &[u8]) -> Result<Pinned> {
        if let Err(error) = self.reserve_quarantine() {
            self.remove()?;
            return Err(error);
        }
        let mode = Mode::RUSR.union(Mode::WUSR);
        let file = match openat(&self.handle, STAGED_CREDENTIAL_NAME, CREATE_FLAGS, mode) {
            Ok(file) => File::from(file),
            Err(_) => {
                self.settle(&[])?;
                return Err(unavailable());
            }
        };
        match fill(&file, bytes) {
            Ok(identity) => Ok(Pinned { file, identity, bytes: bytes.to_vec() }),
            Err(error) => {
                self.settle(&[&file])?;
                Err(error)
            }
        }
    }

    fn settle(&self, owned: &[&File]) -> Result<()> {
        self.retire(owned)?;
        self.remove()
    }

    fn retire(&self, owned: &[&File]) -> Result<()> {
        (self.before_removal)();
        let quarantine = self.quarantine.as_ref().ok_or_else(|| {
            preserved(self.staged_path(), CredentialSettlementCause::Unverifiable)
        })?;
        match renameat_with(
            &self.handle,
            STAGED_CREDENTIAL_NAME,
            &quarantine.handle,
            STAGED_CREDENTIAL_NAME,
            RenameFlags::NOREPLACE,
        ) {
            Ok(()) => self.unlink_owned(owned, quarantine),
            Err(rustix::io::Errno::NOENT) => Ok(()),
            Err(_) => {
                self.remove_quarantine()?;
                Err(preserved(self.staged_path(), CredentialSettlementCause::Unremovable))
            }
        }
    }

    fn unlink_owned(&self, owned: &[&File], quarantine: &Quarantine) -> Result<()> {
        let quarantined_path = self.path().join(&quarantine.name).join(STAGED_CREDENTIAL_NAME);
        match Self::owns(&quarantine.handle, owned) {
            Ok(()) => unlinkat(&quarantine.handle, STAGED_CREDENTIAL_NAME, AtFlags::empty())
                .map_err(|_| preserved(quarantined_path, CredentialSettlementCause::Unremovable)),
            Err(cause) => {
                renameat_with(
                    &quarantine.handle,
                    STAGED_CREDENTIAL_NAME,
                    &self.handle,
                    STAGED_CREDENTIAL_NAME,
                    RenameFlags::NOREPLACE,
                )
                .map_err(|_| preserved(quarantined_path, cause))?;
                self.remove_quarantine()?;
                Err(preserved(self.staged_path(), cause))
            }
        }
    }

    fn owns(
        directory: &File,
        owned: &[&File],
    ) -> std::result::Result<(), CredentialSettlementCause> {
        let moved = statat(directory, STAGED_CREDENTIAL_NAME, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| CredentialSettlementCause::Unverifiable)?;
        if FileType::from_raw_mode(moved.st_mode) != FileType::RegularFile {
            return Err(CredentialSettlementCause::Replaced);
        }
        for file in owned {
            let pinned = fstat(file).map_err(|_| CredentialSettlementCause::Unverifiable)?;
            if pinned.st_dev == moved.st_dev && pinned.st_ino == moved.st_ino {
                return Ok(());
            }
        }
        Err(CredentialSettlementCause::Replaced)
    }

    fn remove_quarantine(&self) -> Result<()> {
        if let Some(quarantine) = &self.quarantine {
            match unlinkat(&self.handle, quarantine.name.as_os_str(), AtFlags::REMOVEDIR) {
                Ok(()) | Err(rustix::io::Errno::NOENT) => {}
                Err(_) => {
                    return Err(preserved(
                        self.path().join(&quarantine.name),
                        CredentialSettlementCause::Unremovable,
                    ));
                }
            }
            self.handle.sync_all().map_err(|_| unavailable())?;
        }
        Ok(())
    }

    fn remove(&self) -> Result<()> {
        self.remove_quarantine()?;
        match unlinkat(self.directory, self.name.as_os_str(), AtFlags::REMOVEDIR) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => {
                self.directory.sync_all().map_err(|_| unavailable())
            }
            Err(_) => Err(preserved(self.path(), CredentialSettlementCause::Unremovable)),
        }
    }

    fn holds(
        &self,
        identity: FileIdentity,
        bytes: &[u8],
    ) -> std::result::Result<(), CredentialSettlementCause> {
        let staged = File::from(
            openat(&self.handle, STAGED_CREDENTIAL_NAME, CREDENTIAL_FLAGS, Mode::empty())
                .map_err(|_| CredentialSettlementCause::Unverifiable)?,
        );
        verify_file(staged, identity, bytes)
    }

    fn staged_record(&self) -> std::result::Result<Option<Pinned>, CredentialSettlementCause> {
        match read_managed_bytes_snapshot(&self.handle, STAGED_CREDENTIAL_NAME) {
            Ok(None) => Ok(None),
            Ok(Some(pinned)) => match serde_json::from_slice::<ManagedCredential>(&pinned.bytes) {
                Ok(_) => Ok(Some(pinned)),
                Err(_) => Err(CredentialSettlementCause::Replaced),
            },
            Err(_) => Err(CredentialSettlementCause::Unverifiable),
        }
    }

    fn exchange(&self) -> rustix::io::Result<()> {
        renameat_with(
            &self.handle,
            STAGED_CREDENTIAL_NAME,
            self.directory,
            MANAGED_CREDENTIAL_FILE,
            RenameFlags::EXCHANGE,
        )
    }

    fn publish_new(&self) -> rustix::io::Result<()> {
        renameat_with(
            &self.handle,
            STAGED_CREDENTIAL_NAME,
            self.directory,
            MANAGED_CREDENTIAL_FILE,
            RenameFlags::NOREPLACE,
        )
    }

    fn settle_displaced(
        &self,
        previous: &Pinned,
        staged: &Pinned,
    ) -> Result<CredentialPublication> {
        match self.holds(previous.identity, &previous.bytes) {
            Ok(()) => self.settle(&[&previous.file]).map(|()| CredentialPublication::Published),
            Err(cause) => self.roll_back(staged, cause),
        }
    }

    fn roll_back(
        &self,
        staged: &Pinned,
        cause: CredentialSettlementCause,
    ) -> Result<CredentialPublication> {
        match self.exchange() {
            Ok(()) => self.settle(&[&staged.file])?,
            Err(_) => match self.publish_new() {
                Ok(()) | Err(rustix::io::Errno::NOENT) => self.remove()?,
                Err(_) => return Err(preserved(self.staged_path(), cause)),
            },
        }
        match cause {
            CredentialSettlementCause::Replaced => {
                Ok(CredentialPublication::ConcurrentWritesPreserved)
            }
            CredentialSettlementCause::Unverifiable | CredentialSettlementCause::Unremovable => {
                Err(preserved(self.parent.join(MANAGED_CREDENTIAL_FILE), cause))
            }
        }
    }

    fn retire_leftover(mut self) -> Result<()> {
        reconcile_leftovers(&self.handle, &self.path(), &STAGING_LEFTOVERS, self.before_removal)?;
        let record = self.staged_record().map_err(|cause| preserved(self.staged_path(), cause))?;
        self.reserve_quarantine()
            .map_err(|_| preserved(self.staged_path(), CredentialSettlementCause::Unremovable))?;
        self.settle(record.as_ref().map(|record| &record.file).as_slice())
    }

    fn retire_legacy(mut self, name: &OsStr) -> Result<()> {
        if self.reserve_quarantine().is_err() {
            self.remove()?;
            return Err(preserved(self.parent.join(name), CredentialSettlementCause::Unremovable));
        }
        match renameat_with(
            self.directory,
            name,
            &self.handle,
            STAGED_CREDENTIAL_NAME,
            RenameFlags::NOREPLACE,
        ) {
            Ok(()) => {}
            Err(rustix::io::Errno::NOENT) => return self.remove(),
            Err(_) => {
                self.remove()?;
                return Err(preserved(
                    self.parent.join(name),
                    CredentialSettlementCause::Unremovable,
                ));
            }
        }
        match self.staged_record() {
            Ok(record) => self.settle(record.as_ref().map(|record| &record.file).as_slice()),
            Err(cause) => self.restore(name, cause),
        }
    }

    fn restore(&self, name: &OsStr, cause: CredentialSettlementCause) -> Result<()> {
        renameat_with(
            &self.handle,
            STAGED_CREDENTIAL_NAME,
            self.directory,
            name,
            RenameFlags::NOREPLACE,
        )
        .map_err(|_| preserved(self.staged_path(), cause))?;
        self.remove()?;
        Err(preserved(self.parent.join(name), cause))
    }
}

fn open_managed_lock(directory: &File) -> Result<File> {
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
    Ok(lock)
}

fn confirm_managed_lock(directory: &File, lock: File) -> Result<File> {
    let metadata = lock.metadata().map_err(|_| unavailable())?;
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

#[cfg(feature = "test-support")]
fn lock_managed(directory: &File) -> Result<File> {
    let lock = open_managed_lock(directory)?;
    flock(&lock, FlockOperation::LockExclusive).map_err(|_| unavailable())?;
    confirm_managed_lock(directory, lock)
}

pub struct CodexCredentialLock {
    directory: File,
    profile: PathBuf,
    _lock: File,
}

pub async fn lock_codex_credential(
    profile_root: &Path,
    profile: &Path,
    wait: Duration,
) -> Result<CodexCredentialLock> {
    if profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    let lock = open_managed_lock(&directory)?;
    let deadline = Instant::now() + wait;
    loop {
        match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => break,
            Err(rustix::io::Errno::WOULDBLOCK) if Instant::now() < deadline => {
                sleep(CREDENTIAL_LOCK_RETRY).await;
            }
            Err(rustix::io::Errno::WOULDBLOCK) => return Err(Error::SubscriptionRefreshBusy),
            Err(_) => return Err(unavailable()),
        }
    }
    let _lock = confirm_managed_lock(&directory, lock)?;
    Ok(CodexCredentialLock { directory, profile: profile.to_path_buf(), _lock })
}

impl CodexCredentialLock {
    pub fn publish_if_unchanged(
        &self,
        expected: &[u8],
        bytes: &[u8],
    ) -> Result<CredentialPublication> {
        publish_codex_credential(
            &self.directory,
            &self.profile,
            expected,
            bytes,
            |_| Ok(()),
            CredentialPublicationHooks {
                before_publish: || {},
                before_exchange: || {},
                after_publish: || {},
                before_removal: || {},
            },
        )
    }
}

pub struct CredentialPublicationHooks<BeforePublish, BeforeExchange, AfterPublish, BeforeRemoval> {
    pub before_publish: BeforePublish,
    pub before_exchange: BeforeExchange,
    pub after_publish: AfterPublish,
    pub before_removal: BeforeRemoval,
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
    replace_selected_cli_credential_with_hooks_for_test(
        tool,
        profile_root,
        profile,
        expected,
        bytes,
        CredentialPublicationHooks {
            before_publish,
            before_exchange: || {},
            after_publish,
            before_removal: || {},
        },
    )
}

#[cfg(feature = "test-support")]
pub fn replace_selected_cli_credential_with_hooks_for_test(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    hooks: CredentialPublicationHooks<impl FnOnce(), impl FnOnce(), impl FnOnce(), impl Fn()>,
) -> Result<CredentialPublication> {
    if tool != AccountToolKind::Codex || profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    publish_codex_credential(&directory, profile, expected, bytes, lock_managed, hooks)
}

fn publish_codex_credential<Lock>(
    directory: &File,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    lock: impl FnOnce(&File) -> Result<Lock>,
    hooks: CredentialPublicationHooks<impl FnOnce(), impl FnOnce(), impl FnOnce(), impl Fn()>,
) -> Result<CredentialPublication> {
    validate_credential(bytes)?;
    let credential = credential_name(AccountToolKind::Codex)?;
    let (source, source_bytes) =
        read_credential_snapshot(directory, credential)?.ok_or_else(unavailable)?;
    let previous = read_managed_snapshot(directory)?;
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
    (hooks.before_publish)();
    let _lock = lock(directory)?;
    reconcile_leftovers(directory, profile, &PROFILE_LEFTOVERS, &hooks.before_removal)?;
    let pinned_previous =
        match (&previous, read_managed_bytes_snapshot(directory, MANAGED_CREDENTIAL_FILE)?) {
            (None, None) => None,
            (Some(previous), Some(current))
                if previous.pinned.matches(current.identity, &current.bytes) =>
            {
                Some(current)
            }
            _ => return Ok(CredentialPublication::ConcurrentWritesPreserved),
        };
    let mut staging = Staging::create(
        directory,
        profile.to_path_buf(),
        STAGING_DIRECTORY_PREFIX,
        &hooks.before_removal,
    )?;
    let staged = staging.stage(&record_bytes)?;
    (hooks.before_exchange)();
    match &pinned_previous {
        Some(previous) => {
            if staging.exchange().is_err() {
                staging.settle(&[&staged.file])?;
                return Err(unavailable());
            }
            (hooks.after_publish)();
            let settled = staging.settle_displaced(previous, &staged)?;
            if settled != CredentialPublication::Published {
                return Ok(settled);
            }
        }
        None => {
            match staging.publish_new() {
                Ok(()) => staging.remove()?,
                Err(rustix::io::Errno::EXIST) => {
                    staging.settle(&[&staged.file])?;
                    return Ok(CredentialPublication::ConcurrentWritesPreserved);
                }
                Err(_) => {
                    staging.settle(&[&staged.file])?;
                    return Err(unavailable());
                }
            }
            (hooks.after_publish)();
        }
    }
    directory.sync_all().map_err(|_| unavailable())?;
    let latest = read_managed_bytes_snapshot(directory, MANAGED_CREDENTIAL_FILE)?;
    if !latest.is_some_and(|latest| staged.matches(latest.identity, &latest.bytes)) {
        return Ok(CredentialPublication::ConcurrentWritesPreserved);
    }
    if read_credential_snapshot(directory, credential)?
        .is_some_and(|(identity, bytes)| identity == source && bytes == source_bytes)
    {
        Ok(CredentialPublication::Published)
    } else {
        Ok(CredentialPublication::ConcurrentLoginRestored)
    }
}

#[derive(PartialEq, Eq)]
pub struct CodexLoginStamp([u8; 32]);

pub fn codex_login_stamp(profile_root: &Path, profile: &Path) -> Result<Option<CodexLoginStamp>> {
    if profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    let Some((_, bytes)) =
        read_file_snapshot(&directory, credential_name(AccountToolKind::Codex)?)?
    else {
        return Ok(None);
    };
    let document: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| Error::ModelProviderLoginCredentialPending)?;
    let auth: CodexAuth = serde_json::from_value(document).map_err(|_| unavailable())?;
    Ok(non_empty(auth.tokens.and_then(|tokens| tokens.0.access_token))
        .map(|token| CodexLoginStamp(Sha256::digest(token.as_bytes()).into())))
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
    let name = credential_name(tool)?;
    if tool == AccountToolKind::Codex {
        return effective_credential(&directory, name);
    }
    read_credential_in_directory(&directory, name)?.ok_or_else(unavailable)
}

pub struct VendorSignIn {
    pub signed_in: bool,
    pub email: LoginEmail,
}

struct ObjectOnly<T>(T);

struct ObjectVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
    type Value = ObjectOnly<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<Self::Value, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map)).map(ObjectOnly)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for ObjectOnly<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

#[derive(Deserialize)]
struct CodexAuth {
    tokens: Option<ObjectOnly<CodexTokens>>,
}

#[derive(Deserialize)]
struct CodexTokens {
    id_token: Option<String>,
    access_token: Option<String>,
}

#[derive(Deserialize)]
struct IdTokenClaims {
    email: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeAccountFile {
    oauth_account: Option<ObjectOnly<ClaudeOAuthAccount>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeOAuthAccount {
    email_address: Option<String>,
}

fn non_empty(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.is_empty())
}

fn plausible_email(email: &str) -> bool {
    email.len() <= MAX_LOGIN_EMAIL_BYTES
        && email
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character.is_ascii_punctuation())
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
}

fn classify(found: Result<Option<String>>) -> LoginEmail {
    match found {
        Ok(None) => LoginEmail::Absent,
        Ok(Some(email)) if plausible_email(&email) => LoginEmail::Known(email),
        Ok(Some(_)) | Err(_) => LoginEmail::Unreadable,
    }
}

fn codex_email(credential: &[u8]) -> Result<Option<String>> {
    let auth: CodexAuth = serde_json::from_slice(credential).map_err(|_| unavailable())?;
    let Some(token) = non_empty(auth.tokens.and_then(|tokens| tokens.0.id_token)) else {
        return Ok(None);
    };
    let payload = token.split('.').nth(1).ok_or_else(unavailable)?.trim_end_matches('=');
    let claims = URL_SAFE_NO_PAD.decode(payload).map_err(|_| unavailable())?;
    require_json_object(&claims)?;
    let claims: IdTokenClaims = serde_json::from_slice(&claims).map_err(|_| unavailable())?;
    Ok(non_empty(claims.email))
}

fn claude_email(directory: &File) -> Result<Option<String>> {
    let Some((_, bytes)) = read_file_snapshot(directory, OsStr::new(CLAUDE_ACCOUNT_FILE))? else {
        return Ok(None);
    };
    require_json_object(&bytes)?;
    let account: ClaudeAccountFile = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
    Ok(non_empty(account.oauth_account.and_then(|account| account.0.email_address)))
}

pub fn vendor_sign_in(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
) -> Result<VendorSignIn> {
    if profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    let Some(credential) = read_credential_in_directory(&directory, credential_name(tool)?)? else {
        return Ok(VendorSignIn { signed_in: false, email: LoginEmail::Absent });
    };
    let email = classify(match tool {
        AccountToolKind::Codex => codex_email(&credential),
        AccountToolKind::ClaudeCode => claude_email(&directory),
        AccountToolKind::Antigravity => return Err(unavailable()),
    });
    Ok(VendorSignIn { signed_in: true, email })
}
