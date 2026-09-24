use std::fmt::Display;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use redb::{Database, ReadableTable, TableHandle};
#[cfg(unix)]
use rustix::fs::{linkat, mkdirat, openat, renameat, unlinkat, AtFlags, Dir, Mode, OFlags};
use shared_errors::{Error, Result};

use crate::cache_compaction::{
    compact_if_fragmented, report as report_compaction, CacheCompaction,
};
use crate::schema::{
    CACHE_ENTRY_BYTES_TABLE, CACHE_IDENTITY_TABLE, CACHE_TOTAL_BYTES_TABLE,
    COMMIT_GRAPH_CACHE_TABLE, COMMIT_INDEX_BYTES, COMMIT_INDEX_META, COMMIT_INDEX_POSITIONS,
    COMMIT_INDEX_ROWS, COMMIT_NODE_CACHE_TABLE, META_TABLE, OLD_COMMIT_INDEX_META,
    OLD_COMMIT_INDEX_ROWS, SCHEMA_VERSION_KEY, STORE_FILE_NAME,
};
use crate::secure_fs::open_private_directory;
use crate::{SqlStore, StoreHandle};

const CACHE_ROLE_KEY: &str = "role";
const CACHE_INSTANCE_KEY: &str = "instance";
const GUI_INSTANCE_ID: &str = "gui";
const CACHE_FILE_PREFIX: &str = "cache-";
const CACHE_FILE_SUFFIX: &str = ".redb";
const CACHE_OPERATION: &str = "cache_role";
const CACHE_IDENTITY_OPERATION: &str = "cache_identity";
const CACHE_PATH_SUBJECT: &str = "cache_path";
const CACHE_ROLE_SUBJECT: &str = "cache_role";
const QUARANTINE_PREFIX: &str = "cache-quarantine-";
const LEGACY_SHARED_SCHEMA_VERSION: u32 = 12;
const LEGACY_SHARED_SCHEMA_VERSION_WITH_IDENTITY: u32 = 13;

#[derive(Clone, PartialEq, Eq)]
enum CacheCandidate {
    Instance(CacheInstance),
    LegacyShared,
}

impl CacheCandidate {
    fn is_inactive(&self, instance: &CacheInstance) -> bool {
        match self {
            Self::Instance(candidate) => candidate.role.clears_inactive() && candidate != instance,
            Self::LegacyShared => true,
        }
    }

    fn validate(&self, database: &Database) -> Result<()> {
        match self {
            Self::Instance(instance) => validate_identity(database, instance),
            Self::LegacyShared => validate_legacy_shared_cache(database),
        }
    }

    #[cfg(unix)]
    fn validate_file(&self, file: &File) -> Result<()> {
        use std::os::unix::fs::MetadataExt;

        if matches!(self, Self::LegacyShared)
            && file
                .metadata()
                .map_err(|error| failure("metadata", CACHE_PATH_SUBJECT, error))?
                .nlink()
                != 1
        {
            return Err(cache_error("legacy_shared_cache", "legacy cache has another hard link"));
        }
        Ok(())
    }
}

static CLI_INSTANCE: OnceLock<CacheInstance> = OnceLock::new();
static DAEMON_INSTANCE: OnceLock<CacheInstance> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheRole {
    Gui,
    Cli,
    Daemon,
}

impl CacheRole {
    fn name(self) -> &'static str {
        match self {
            Self::Gui => "gui",
            Self::Cli => "cli",
            Self::Daemon => "daemon",
        }
    }

    fn clears_inactive(self) -> bool {
        !matches!(self, Self::Gui)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheInstance {
    role: CacheRole,
    identifier: String,
}

impl CacheInstance {
    pub fn gui() -> Self {
        Self { role: CacheRole::Gui, identifier: GUI_INSTANCE_ID.to_owned() }
    }

    pub fn cli() -> Result<Self> {
        Self::process_instance(&CLI_INSTANCE, CacheRole::Cli)
    }

    pub fn daemon() -> Result<Self> {
        Self::process_instance(&DAEMON_INSTANCE, CacheRole::Daemon)
    }

    fn new(role: CacheRole) -> Result<Self> {
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes)
            .map_err(|error| failure("random", CACHE_ROLE_SUBJECT, error))?;
        let identifier = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self { role, identifier })
    }

    fn process_instance(slot: &OnceLock<Self>, role: CacheRole) -> Result<Self> {
        if let Some(instance) = slot.get() {
            return Ok(instance.clone());
        }
        let instance = Self::new(role)?;
        if slot.set(instance.clone()).is_ok() {
            return Ok(instance);
        }
        slot.get()
            .cloned()
            .ok_or_else(|| cache_error("cache_instance", "process cache identity is unavailable"))
    }

    fn file_name(&self) -> String {
        match self.role {
            CacheRole::Gui => {
                format!("{CACHE_FILE_PREFIX}{}{}", self.role.name(), CACHE_FILE_SUFFIX)
            }
            CacheRole::Cli | CacheRole::Daemon => format!(
                "{CACHE_FILE_PREFIX}{}-{}{}",
                self.role.name(),
                self.identifier,
                CACHE_FILE_SUFFIX
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheCleanup {
    pub removed_inactive: usize,
    pub retained_active: usize,
    pub retained_invalid: usize,
    pub residues: Vec<CacheCleanupResidue>,
    pub compaction: CacheCompaction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheCleanupResidue {
    Active { location: String },
    Invalid { location: String },
}

pub const CACHE_RETENTION_POLICY: &str = "drop-inactive";
pub const CACHE_FILE_LOGICAL_BUDGET_BYTES: u64 =
    crate::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES + crate::GLOBAL_CACHE_BUDGET_BYTES as u64;

pub fn cache_aggregate_logical_budget_bytes(active_instances: u64) -> Result<u64> {
    CACHE_FILE_LOGICAL_BUDGET_BYTES
        .checked_mul(active_instances)
        .ok_or_else(|| cache_error("aggregate_budget", "active cache budget overflows u64"))
}

pub fn open_cache_store(
    app_data_dir: &Path,
    instance: &CacheInstance,
) -> Result<(StoreHandle, CacheCleanup)> {
    let (database, cleanup) = open_cache_store_report(app_data_dir, instance)?;
    report_compaction(&cleanup.compaction)?;
    Ok((database, cleanup))
}

pub fn open_cache_store_report(
    app_data_dir: &Path,
    instance: &CacheInstance,
) -> Result<(StoreHandle, CacheCleanup)> {
    std::fs::create_dir_all(app_data_dir)
        .map_err(|error| failure("create_directory", CACHE_PATH_SUBJECT, error))?;
    let parent = canonical_parent(app_data_dir)?;
    let directory = open_private_directory(&parent)?;
    let mut cleanup = cleanup_inactive(&directory, instance)?;
    let (database, compaction) = open_cache_database(&directory, instance)?;
    cleanup.compaction = compaction;
    Ok((database, cleanup))
}

fn open_cache_database(
    directory: &File,
    instance: &CacheInstance,
) -> Result<(StoreHandle, CacheCompaction)> {
    let name = instance.file_name();
    if let Some(file) = try_create_cache_file(directory, &name)? {
        let database = crate::db::open_cache_file(file)?;
        write_or_validate_identity(&database, instance)?;
        return Ok((database, CacheCompaction::NotAttempted));
    }
    let file = open_existing_cache_file(directory, &name)?;
    let measured = duplicate_for_measurement(&file)?;
    let mut database = crate::db::open_file(file)?;
    validate_identity(&database, instance)?;
    crate::db::ensure_cache_schema(&database)?;
    let file_bytes = file_length(&measured)?;
    let compaction = compact_if_fragmented(&mut database, file_bytes)?;
    Ok((database, compaction))
}

fn duplicate_for_measurement(file: &File) -> Result<File> {
    file.try_clone().map_err(|error| failure("measure_cache", CACHE_PATH_SUBJECT, error))
}

fn file_length(file: &File) -> Result<u64> {
    let metadata =
        file.metadata().map_err(|error| failure("metadata", CACHE_PATH_SUBJECT, error))?;
    if !metadata.is_file() {
        return Err(cache_error("metadata", "cache is not a regular file"));
    }
    Ok(metadata.len())
}

pub fn open_gui_cache_store(app_data_dir: &Path, sql_store: &SqlStore) -> Result<StoreHandle> {
    let (database, compaction) = open_gui_cache_store_report(app_data_dir, sql_store)?;
    report_compaction(&compaction)?;
    Ok(database)
}

pub fn open_gui_cache_store_report(
    app_data_dir: &Path,
    sql_store: &SqlStore,
) -> Result<(StoreHandle, CacheCompaction)> {
    let source = app_data_dir.join(STORE_FILE_NAME);
    let destination_instance = CacheInstance::gui();
    let original_directory = open_private_directory(app_data_dir)?;
    if let Some(source_file) = try_open_existing_cache_file(&original_directory, STORE_FILE_NAME)? {
        let source_identity = file_identity_from_file(&source_file)?;
        let measured = duplicate_for_measurement(&source_file)?;
        let mut database = crate::db::open_file(source_file)?;
        crate::migrate_legacy_durable_state(&database, sql_store, &source)?;
        let parent = canonical_parent(app_data_dir)?;
        let destination_directory = open_private_directory(&parent)?;
        crate::db::ensure_cache_schema(&database)?;
        write_or_validate_identity(&database, &destination_instance)?;
        publish_adoption(
            &original_directory,
            STORE_FILE_NAME,
            &destination_directory,
            &destination_instance.file_name(),
            source_identity,
        )?;
        let file_bytes = file_length(&measured)?;
        let compaction = compact_if_fragmented(&mut database, file_bytes)?;
        return Ok((database, compaction));
    }

    let durable_completion = crate::has_valid_legacy_durable_completion(sql_store, &source)?;
    let parent = canonical_parent(app_data_dir)?;
    let directory = open_private_directory(&parent)?;
    let destination_name = destination_instance.file_name();
    if durable_completion {
        if let Some(destination_file) = try_open_existing_cache_file(&directory, &destination_name)?
        {
            let measured = duplicate_for_measurement(&destination_file)?;
            let mut database = crate::db::open_file(destination_file)?;
            validate_identity(&database, &destination_instance)?;
            let file_bytes = file_length(&measured)?;
            let compaction = compact_if_fragmented(&mut database, file_bytes)?;
            return Ok((database, compaction));
        }
        return Err(cache_error("adoption_recovery", "durable completion has no cache file"));
    }
    if try_open_existing_cache_file(&directory, &destination_name)?.is_some() {
        return Err(cache_error("adoption_conflict", "cache exists without durable completion"));
    }
    crate::initialize_fresh_durable_state(sql_store, &source)?;
    let (database, cleanup) = open_cache_store_report(&parent, &destination_instance)?;
    Ok((database, cleanup.compaction))
}

#[cfg(unix)]
fn cleanup_inactive(directory: &File, instance: &CacheInstance) -> Result<CacheCleanup> {
    let mut removed_inactive = 0;
    let mut retained_active = 0;
    let mut retained_invalid = 0;
    let mut residues = Vec::new();
    let directory_entries = Dir::read_from(directory)
        .map_err(|error| failure("read_directory", CACHE_PATH_SUBJECT, error))?;
    let mut entries = Vec::new();
    for entry in directory_entries {
        let entry = entry.map_err(|error| failure("read_directory", CACHE_PATH_SUBJECT, error))?;
        entries.push(
            entry
                .file_name()
                .to_str()
                .map_err(|_| cache_error("claim_inactive", "cache filename is not UTF-8"))?
                .to_owned(),
        );
    }
    let (quarantines, candidates): (Vec<_>, Vec<_>) =
        entries.into_iter().partition(|name| name.starts_with(QUARANTINE_PREFIX));
    for quarantine_name in quarantines {
        let outcome = cleanup_quarantine(directory, &quarantine_name)?;
        match outcome {
            QuarantineCleanup::Removed => removed_inactive += 1,
            QuarantineCleanup::Active => {
                retained_active += 1;
                residues.push(CacheCleanupResidue::Active { location: quarantine_name });
            }
            QuarantineCleanup::Invalid => {
                retained_invalid += 1;
                residues.push(CacheCleanupResidue::Invalid { location: quarantine_name });
            }
        }
    }
    for name in candidates {
        let Some(candidate) = parse_cache_file(&name) else {
            continue;
        };
        if !candidate.is_inactive(instance) {
            continue;
        }
        let file = match open_existing_cache_file(directory, &name) {
            Ok(file) => file,
            Err(_) => {
                retained_invalid += 1;
                residues.push(CacheCleanupResidue::Invalid { location: name });
                continue;
            }
        };
        if candidate.validate_file(&file).is_err() {
            retained_invalid += 1;
            residues.push(CacheCleanupResidue::Invalid { location: name });
            continue;
        }
        let identity = file_identity_from_file(&file)?;
        let database = match crate::db::try_open_file(file) {
            Ok(Some(database)) if candidate.validate(&database).is_ok() => database,
            Ok(Some(_)) | Err(_) => {
                retained_invalid += 1;
                residues.push(CacheCleanupResidue::Invalid { location: name });
                continue;
            }
            Ok(None) => {
                retained_active += 1;
                residues.push(CacheCleanupResidue::Active { location: name });
                continue;
            }
        };
        let quarantine_name = quarantine_name()?;
        mkdirat(directory, &quarantine_name, Mode::RWXU)
            .map_err(|error| failure("create_quarantine", CACHE_PATH_SUBJECT, error))?;
        let quarantine = File::from(
            openat(
                directory,
                &quarantine_name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|error| failure("open_quarantine", CACHE_PATH_SUBJECT, error))?,
        );
        match renameat(directory, &name, &quarantine, &name) {
            Ok(()) => {}
            Err(error) if error == rustix::io::Errno::NOENT => {
                unlinkat(directory, &quarantine_name, AtFlags::REMOVEDIR)
                    .map_err(|error| failure("remove_quarantine", CACHE_PATH_SUBJECT, error))?;
                retained_invalid += 1;
                residues.push(CacheCleanupResidue::Invalid { location: name });
                continue;
            }
            Err(error) => return Err(failure("claim_inactive", CACHE_PATH_SUBJECT, error)),
        }
        let claimed = match open_existing_cache_file(&quarantine, &name) {
            Ok(file) => file,
            Err(_) => {
                retained_invalid += 1;
                residues.push(CacheCleanupResidue::Invalid { location: quarantine_name });
                continue;
            }
        };
        if file_identity_from_file(&claimed)? != identity
            || candidate.validate_file(&claimed).is_err()
        {
            retained_invalid += 1;
            residues.push(CacheCleanupResidue::Invalid { location: quarantine_name });
            continue;
        }
        unlinkat(&quarantine, &name, AtFlags::empty())
            .map_err(|error| failure("remove_inactive", CACHE_PATH_SUBJECT, error))?;
        drop(database);
        unlinkat(directory, &quarantine_name, AtFlags::REMOVEDIR)
            .map_err(|error| failure("remove_quarantine", CACHE_PATH_SUBJECT, error))?;
        removed_inactive += 1;
    }
    Ok(CacheCleanup {
        removed_inactive,
        retained_active,
        retained_invalid,
        residues,
        compaction: CacheCompaction::NotAttempted,
    })
}

#[cfg(unix)]
enum QuarantineCleanup {
    Removed,
    Active,
    Invalid,
}

#[cfg(unix)]
fn cleanup_quarantine(directory: &File, quarantine_name: &str) -> Result<QuarantineCleanup> {
    let quarantine = match openat(
        directory,
        quarantine_name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(quarantine) => File::from(quarantine),
        Err(error) if error == rustix::io::Errno::NOENT => return Ok(QuarantineCleanup::Invalid),
        Err(error) => return Err(failure("open_quarantine", CACHE_PATH_SUBJECT, error)),
    };
    let mut names = Vec::new();
    for entry in Dir::read_from(&quarantine)
        .map_err(|error| failure("read_quarantine", CACHE_PATH_SUBJECT, error))?
    {
        let entry = entry.map_err(|error| failure("read_quarantine", CACHE_PATH_SUBJECT, error))?;
        let name = entry
            .file_name()
            .to_str()
            .map_err(|_| cache_error("read_quarantine", "cache filename is not UTF-8"))?;
        if name != "." && name != ".." {
            names.push(name.to_owned());
        }
    }
    let [name] = names.as_slice() else {
        return Ok(QuarantineCleanup::Invalid);
    };
    let Some(candidate) = parse_cache_file(name) else {
        return Ok(QuarantineCleanup::Invalid);
    };
    let file = match open_existing_cache_file(&quarantine, name) {
        Ok(file) => file,
        Err(_) => return Ok(QuarantineCleanup::Invalid),
    };
    if candidate.validate_file(&file).is_err() {
        return Ok(QuarantineCleanup::Invalid);
    }
    match crate::db::try_open_file(file) {
        Ok(Some(database)) if candidate.validate(&database).is_ok() => {
            unlinkat(&quarantine, name, AtFlags::empty())
                .map_err(|error| failure("remove_inactive", CACHE_PATH_SUBJECT, error))?;
            drop(database);
            unlinkat(directory, quarantine_name, AtFlags::REMOVEDIR)
                .map_err(|error| failure("remove_quarantine", CACHE_PATH_SUBJECT, error))?;
            Ok(QuarantineCleanup::Removed)
        }
        Ok(None) => Ok(QuarantineCleanup::Active),
        Ok(Some(_)) | Err(_) => Ok(QuarantineCleanup::Invalid),
    }
}

#[cfg(not(unix))]
fn cleanup_inactive(_directory: &File, _instance: &CacheInstance) -> Result<CacheCleanup> {
    Err(cache_error("cleanup", "cache cleanup requires unix"))
}

#[cfg(unix)]
fn quarantine_name() -> Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| failure("random", CACHE_PATH_SUBJECT, error))?;
    let suffix: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("{QUARANTINE_PREFIX}{suffix}"))
}

#[cfg(not(unix))]
fn quarantine_name() -> Result<String> {
    Err(cache_error("quarantine", "cache cleanup requires unix"))
}

#[cfg(unix)]
fn publish_adoption(
    source_directory: &File,
    source_name: &str,
    destination_directory: &File,
    destination_name: &str,
    source_identity: (u64, u64),
) -> Result<()> {
    match linkat(
        source_directory,
        source_name,
        destination_directory,
        destination_name,
        AtFlags::empty(),
    ) {
        Ok(()) => {}
        Err(error) if error == rustix::io::Errno::EXIST => {
            let destination = open_existing_cache_file(destination_directory, destination_name)?;
            if file_identity_from_file(&destination)? != source_identity {
                return Err(cache_error("adoption_conflict", "destination already exists"));
            }
        }
        Err(error) => return Err(failure("publish_adoption", CACHE_PATH_SUBJECT, error)),
    }
    let destination = open_existing_cache_file(destination_directory, destination_name)?;
    if file_identity_from_file(&destination)? != source_identity {
        return Err(cache_error("adoption_conflict", "published cache does not match source"));
    }
    let source = open_existing_cache_file(source_directory, source_name)?;
    if file_identity_from_file(&source)? != source_identity {
        return Err(cache_error("adoption_conflict", "source changed before finalization"));
    }
    unlinkat(source_directory, source_name, AtFlags::empty())
        .map_err(|error| failure("finalize_adoption", CACHE_PATH_SUBJECT, error))
}

#[cfg(not(unix))]
fn publish_adoption(
    _source_directory: &File,
    _source_name: &str,
    _destination_directory: &File,
    _destination_name: &str,
    _source_identity: (u64, u64),
) -> Result<()> {
    Err(cache_error("publish_adoption", "cache adoption requires unix"))
}

fn write_or_validate_identity(database: &Database, instance: &CacheInstance) -> Result<()> {
    let write = database
        .begin_write()
        .map_err(|error| failure("begin_write", CACHE_IDENTITY_TABLE.name(), error))?;
    let mut table = write
        .open_table(CACHE_IDENTITY_TABLE)
        .map_err(|error| failure("open_table", CACHE_IDENTITY_TABLE.name(), error))?;
    let existing_role = table
        .get(CACHE_ROLE_KEY)
        .map_err(|error| failure("get", CACHE_IDENTITY_TABLE.name(), error))?
        .map(|value| value.value().to_owned());
    let existing_instance = table
        .get(CACHE_INSTANCE_KEY)
        .map_err(|error| failure("get", CACHE_IDENTITY_TABLE.name(), error))?
        .map(|value| value.value().to_owned());
    match (existing_role, existing_instance) {
        (None, None) => {
            table
                .insert(CACHE_ROLE_KEY, instance.role.name())
                .map_err(|error| failure("insert", CACHE_IDENTITY_TABLE.name(), error))?;
            table
                .insert(CACHE_INSTANCE_KEY, instance.identifier.as_str())
                .map_err(|error| failure("insert", CACHE_IDENTITY_TABLE.name(), error))?;
        }
        (Some(role), Some(identifier))
            if role == instance.role.name() && identifier == instance.identifier => {}
        _ => {
            return Err(cache_error(CACHE_IDENTITY_OPERATION, "cache identity does not match path"))
        }
    }
    drop(table);
    write.commit().map_err(|error| failure("commit", CACHE_IDENTITY_TABLE.name(), error))
}

fn validate_identity(database: &Database, instance: &CacheInstance) -> Result<()> {
    let identity = read_identity(database)?;
    if identity == *instance {
        return Ok(());
    }
    Err(cache_error(CACHE_IDENTITY_OPERATION, "cache identity does not match path"))
}

pub(crate) fn cache_file_name(database: &Database) -> Result<String> {
    Ok(read_identity(database)?.file_name())
}

fn read_identity(database: &Database) -> Result<CacheInstance> {
    let read = database
        .begin_read()
        .map_err(|error| failure("begin_read", CACHE_IDENTITY_TABLE.name(), error))?;
    let table = read
        .open_table(CACHE_IDENTITY_TABLE)
        .map_err(|error| failure("open_table", CACHE_IDENTITY_TABLE.name(), error))?;
    let role = table
        .get(CACHE_ROLE_KEY)
        .map_err(|error| failure("get", CACHE_IDENTITY_TABLE.name(), error))?
        .map(|value| value.value().to_owned());
    let identifier = table
        .get(CACHE_INSTANCE_KEY)
        .map_err(|error| failure("get", CACHE_IDENTITY_TABLE.name(), error))?
        .map(|value| value.value().to_owned());
    let role = match role.as_deref() {
        Some("gui") => CacheRole::Gui,
        Some("cli") => CacheRole::Cli,
        Some("daemon") => CacheRole::Daemon,
        _ => return Err(cache_error(CACHE_IDENTITY_OPERATION, "cache role is invalid")),
    };
    let identifier = identifier
        .ok_or_else(|| cache_error(CACHE_IDENTITY_OPERATION, "cache instance is missing"))?;
    if role == CacheRole::Gui && identifier != GUI_INSTANCE_ID {
        return Err(cache_error(CACHE_IDENTITY_OPERATION, "GUI cache instance is invalid"));
    }
    if role.clears_inactive()
        && (identifier.len() != 32 || !identifier.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(cache_error(CACHE_IDENTITY_OPERATION, "cache instance is invalid"));
    }
    Ok(CacheInstance { role, identifier })
}

fn validate_legacy_shared_cache(database: &Database) -> Result<()> {
    let read =
        database.begin_read().map_err(|error| failure("begin_read", META_TABLE.name(), error))?;
    let tables: Vec<String> = read
        .list_tables()
        .map_err(|error| failure("list_tables", META_TABLE.name(), error))?
        .map(|table| table.name().to_owned())
        .collect();
    let allowed = [
        META_TABLE.name(),
        COMMIT_GRAPH_CACHE_TABLE.name(),
        COMMIT_NODE_CACHE_TABLE.name(),
        CACHE_ENTRY_BYTES_TABLE.name(),
        CACHE_TOTAL_BYTES_TABLE.name(),
        CACHE_IDENTITY_TABLE.name(),
        COMMIT_INDEX_ROWS.name(),
        COMMIT_INDEX_META.name(),
        COMMIT_INDEX_BYTES.name(),
        COMMIT_INDEX_POSITIONS.name(),
        OLD_COMMIT_INDEX_ROWS.name(),
        OLD_COMMIT_INDEX_META.name(),
    ];
    let required = [
        META_TABLE.name(),
        COMMIT_GRAPH_CACHE_TABLE.name(),
        COMMIT_NODE_CACHE_TABLE.name(),
        CACHE_ENTRY_BYTES_TABLE.name(),
        CACHE_TOTAL_BYTES_TABLE.name(),
    ];
    if !required.iter().all(|name| tables.iter().any(|table| table.as_str() == *name))
        || tables.iter().any(|table| !allowed.contains(&table.as_str()))
        || read
            .list_multimap_tables()
            .map_err(|error| failure("list_multimap_tables", META_TABLE.name(), error))?
            .next()
            .is_some()
    {
        return Err(cache_error("legacy_shared_cache", "legacy cache layout is invalid"));
    }
    let meta = read
        .open_table(META_TABLE)
        .map_err(|error| failure("open_table", META_TABLE.name(), error))?;
    let version = meta
        .get(SCHEMA_VERSION_KEY)
        .map_err(|error| failure("get", META_TABLE.name(), error))?
        .map(|value| value.value());
    match version {
        Some(LEGACY_SHARED_SCHEMA_VERSION)
            if !tables.iter().any(|table| table.as_str() == CACHE_IDENTITY_TABLE.name()) =>
        {
            Ok(())
        }
        Some(LEGACY_SHARED_SCHEMA_VERSION_WITH_IDENTITY)
            if tables.iter().any(|table| table.as_str() == CACHE_IDENTITY_TABLE.name()) =>
        {
            let identity = read
                .open_table(CACHE_IDENTITY_TABLE)
                .map_err(|error| failure("open_table", CACHE_IDENTITY_TABLE.name(), error))?;
            if identity
                .iter()
                .map_err(|error| failure("iter", CACHE_IDENTITY_TABLE.name(), error))?
                .next()
                .is_none()
            {
                return Ok(());
            }
            Err(cache_error("legacy_shared_cache", "shared cache identity is not empty"))
        }
        _ => Err(cache_error("legacy_shared_cache", "legacy cache schema version is invalid")),
    }
}

fn canonical_parent(app_data_dir: &Path) -> Result<PathBuf> {
    let metadata = std::fs::symlink_metadata(app_data_dir)
        .map_err(|error| failure("metadata", CACHE_PATH_SUBJECT, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(cache_error("canonicalize", "app data path is not a directory"));
    }
    let parent = std::fs::canonicalize(app_data_dir)
        .map_err(|error| failure("canonicalize", CACHE_PATH_SUBJECT, error))?;
    if parent.is_dir() {
        return Ok(parent);
    }
    Err(cache_error("canonicalize", "app data path is not a directory"))
}

#[cfg(unix)]
fn try_create_cache_file(directory: &File, name: &str) -> Result<Option<File>> {
    let file = match openat(
        directory,
        name,
        OFlags::RDWR
            | OFlags::CREATE
            | OFlags::EXCL
            | OFlags::NOFOLLOW
            | OFlags::CLOEXEC
            | OFlags::NONBLOCK,
        Mode::RUSR | Mode::WUSR,
    ) {
        Ok(file) => File::from(file),
        Err(error) if error == rustix::io::Errno::EXIST => return Ok(None),
        Err(error) => return Err(failure("create_cache", CACHE_PATH_SUBJECT, error)),
    };
    let metadata =
        file.metadata().map_err(|error| failure("metadata", CACHE_PATH_SUBJECT, error))?;
    if metadata.is_file() {
        return Ok(Some(file));
    }
    Err(cache_error("create_cache", "cache is not a regular file"))
}

#[cfg(unix)]
fn open_existing_cache_file(directory: &File, name: &str) -> Result<File> {
    let file = File::from(
        openat(
            directory,
            name,
            OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|error| failure("open_cache", CACHE_PATH_SUBJECT, error))?,
    );
    let metadata =
        file.metadata().map_err(|error| failure("metadata", CACHE_PATH_SUBJECT, error))?;
    if metadata.is_file() {
        return Ok(file);
    }
    Err(cache_error("open_cache", "cache is not a regular file"))
}

#[cfg(unix)]
fn try_open_existing_cache_file(directory: &File, name: &str) -> Result<Option<File>> {
    let file = match openat(
        directory,
        name,
        OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(file) => File::from(file),
        Err(error) if error == rustix::io::Errno::NOENT => return Ok(None),
        Err(error) => return Err(failure("open_cache", CACHE_PATH_SUBJECT, error)),
    };
    let metadata =
        file.metadata().map_err(|error| failure("metadata", CACHE_PATH_SUBJECT, error))?;
    if metadata.is_file() {
        return Ok(Some(file));
    }
    Err(cache_error("open_cache", "cache is not a regular file"))
}

#[cfg(not(unix))]
fn try_create_cache_file(_directory: &File, _name: &str) -> Result<Option<File>> {
    Err(cache_error("create_cache", "cache ownership requires unix"))
}

#[cfg(not(unix))]
fn open_existing_cache_file(_directory: &File, _name: &str) -> Result<File> {
    Err(cache_error("open_cache", "cache ownership requires unix"))
}

#[cfg(not(unix))]
fn try_open_existing_cache_file(_directory: &File, _name: &str) -> Result<Option<File>> {
    Err(cache_error("open_cache", "cache ownership requires unix"))
}

#[cfg(unix)]
fn file_identity_from_file(file: &File) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;

    let metadata =
        file.metadata().map_err(|error| failure("metadata", CACHE_PATH_SUBJECT, error))?;
    if !metadata.is_file() {
        return Err(cache_error("metadata", "cache is not a regular file"));
    }
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn file_identity_from_file(_file: &File) -> Result<(u64, u64)> {
    Err(cache_error("file_identity", "cache adoption requires unix file identity"))
}

fn parse_cache_file(name: &str) -> Option<CacheCandidate> {
    let stem = name.strip_prefix(CACHE_FILE_PREFIX)?.strip_suffix(CACHE_FILE_SUFFIX)?;
    if stem == CacheRole::Gui.name() {
        return Some(CacheCandidate::Instance(CacheInstance::gui()));
    }
    if stem == CacheRole::Cli.name() || stem == CacheRole::Daemon.name() {
        return Some(CacheCandidate::LegacyShared);
    }
    let (role, identifier) = stem.split_once('-')?;
    let role = match role {
        "cli" => CacheRole::Cli,
        "daemon" => CacheRole::Daemon,
        _ => return None,
    };
    if identifier.len() != 32 || !identifier.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(CacheCandidate::Instance(CacheInstance { role, identifier: identifier.to_owned() }))
}

fn failure(error_operation: &'static str, table: &str, error: impl Display) -> Error {
    Error::Store { operation: error_operation, table: table.to_owned(), detail: error.to_string() }
}

fn cache_error(operation: &'static str, detail: &str) -> Error {
    Error::Store { operation, table: CACHE_OPERATION.to_owned(), detail: detail.to_owned() }
}
