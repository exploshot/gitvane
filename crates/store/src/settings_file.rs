use std::fs;
use std::io::{ErrorKind, Write};
use std::ops::Range;
use std::os::fd::OwnedFd;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{FlockOperation, OFlags, flock};
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{Error, NEWER_SETTINGS_REASON, Result};
use shared_types::automatic_fetch::FetchScope;
use shared_types::dependency_insights::DependencyNetworkMode;
use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingKind, SettingScope};
use shared_types::{AgentNetworkPolicy, AppSettings, RepositorySettings, TeamRelay};
use toml_edit::{DocumentMut, ImDocument, Item, Table, Value};

use crate::SqlStore;
use crate::durable::legacy_app_settings;
use crate::durable_blob::plain_key;
use crate::engine::{APP_SETTINGS, REPOSITORY_SETTINGS, RecordKey};
use crate::error::{store_err, store_failure};
use crate::schema::APP_SETTINGS_CURRENT_KEY;
use crate::secure_fs::{create_private_directory, create_private_staging_file};
use crate::sidecar_lock::open_private_file;

pub const SETTINGS_FILE_NAME: &str = "settings.toml";
const REPOSITORY_SETTINGS_DIRECTORY: &str = "gitvane";
const SETTINGS_SUBJECT: &str = "settings_file";
const VERSION_KEY: &str = "version";
const SETTINGS_FILE_VERSION: i64 = 4;
const NETWORK_MODE_FILE_VERSION: i64 = 3;
const DEPENDENCY_TABLE: &str = "dependencyInsights";
const LEGACY_OFFLINE_ONLY: &str = "offlineOnly";
const LEGACY_ONLINE_SCAN: &str = "onlineScanEnabled";
const NETWORK_MODE: &str = "networkMode";
const NETWORK_MODE_ONLINE: &str = "online";
const NETWORK_MODE_OFFLINE: &str = "offline";
const RETIRED_SANDBOX_KEY: &str = "osSandboxAgentsEnabled";
const SANDBOXING_TABLE: &str = "sandboxing";
const RETIRED_BACKEND_KEY: &str = "isolationBackend";
const LEGACY_RECORD_OPERATION: &str = "legacy_app_settings_upgrade";
const LEGACY_FLAG_NOT_BOOLEAN: &str = "legacy dependency flag must be a boolean";
const OLDEST_READABLE_VERSION: i64 = 1;
const LOCK_OPERATION: &str = "settings_lock";
const LOCK_SUFFIX: &str = "toml.lock";
const REPOSITORY_HEAD_FILE: &str = "HEAD";
const REPOSITORY_OBJECTS_DIRECTORY: &str = "objects";
const NON_CANONICAL_IDENTITY: &str =
    "repository identity must be an absolute path without relative components";
const STAGING_SUFFIX: &str = "staging";
const ASIDE_STAMP: &str = "%Y%m%d-%H%M%S";
const NOT_DAMAGED: &str = "the file is not damaged, so nothing was changed";
const READ_OPERATION: &str = "settings_read";
const WRITE_OPERATION: &str = "settings_write";
const SERIALIZE_OPERATION: &str = "settings_serialize";
const MIGRATE_OPERATION: &str = "settings_migrate";
const MISSING_PARENT_DETAIL: &str = "store path has no parent directory";
const MISSING_VERSION: &str = "missing version key";
const UNSUPPORTED_VERSION: &str = "unsupported settings file version";
const VERSION_SPAN_UNKNOWN: &str = "version key position is unknown";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsMigrationFailure {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SettingsMigrationReport {
    pub app_settings_migrated: bool,
    pub repositories_migrated: usize,
    pub repositories_skipped: Vec<PathBuf>,
    pub failures: Vec<SettingsMigrationFailure>,
}

impl SettingsMigrationReport {
    fn fail(&mut self, path: PathBuf, reason: String) {
        self.failures.push(SettingsMigrationFailure { path, reason });
    }
}

pub(crate) fn require_available(store: &SqlStore, path: &Path) -> Result<()> {
    match store.settings_migration_report().failures.iter().find(|failure| failure.path == path) {
        Some(failure) => Err(Error::SettingsFile {
            path: path.to_path_buf(),
            line: None,
            reason: failure.reason.clone(),
        }),
        None => Ok(()),
    }
}

pub fn global_path(store: &SqlStore) -> Result<PathBuf> {
    store.durable().handle()?;
    let directory = store
        .database_path()
        .parent()
        .ok_or_else(|| store_failure(READ_OPERATION, SETTINGS_SUBJECT, MISSING_PARENT_DETAIL))?;
    Ok(directory.join(SETTINGS_FILE_NAME))
}

pub fn configured_microvm_scratch_root_in(app_data_dir: &Path) -> Result<Option<String>> {
    let path = app_data_dir.join(SETTINGS_FILE_NAME);
    let Some(settings) = read::<AppSettings>(&path, SettingScope::Global)? else {
        return Ok(None);
    };
    settings.validated().map_err(|error| rejection(&path, "", None, error.to_string()))?;
    Ok(settings.sandboxing.microvm_scratch_root.filter(|root| !root.trim().is_empty()))
}

pub(crate) fn admitted_repository(identity: &str) -> Result<&Path> {
    let path = Path::new(identity);
    let canonical = path.is_absolute()
        && path.components().all(|part| {
            matches!(part, Component::RootDir | Component::Prefix(_) | Component::Normal(_))
        });
    if !canonical {
        return Err(Error::SettingsFile {
            path: path.to_path_buf(),
            line: None,
            reason: NON_CANONICAL_IDENTITY.to_owned(),
        });
    }
    if path.join(REPOSITORY_HEAD_FILE).is_file() && path.join(REPOSITORY_OBJECTS_DIRECTORY).is_dir()
    {
        Ok(path)
    } else {
        Err(Error::RepositoryNotFound { path: path.to_path_buf() })
    }
}

pub fn repository_path(store: &SqlStore, common_directory: &str) -> Result<PathBuf> {
    store.durable().handle()?;
    admitted_repository(common_directory).map(repository_settings_location)
}

fn repository_settings_location(common_directory: &Path) -> PathBuf {
    common_directory.join(REPOSITORY_SETTINGS_DIRECTORY).join(SETTINGS_FILE_NAME)
}

pub(crate) fn rejection(
    path: &Path,
    text: &str,
    span: Option<Range<usize>>,
    reason: String,
) -> Error {
    let line = span.and_then(|span| {
        let preceding = text.bytes().take(span.start).filter(|byte| *byte == b'\n').count();
        u32::try_from(preceding + 1).ok()
    });
    let reason = match line {
        Some(line) => format!("line {line}: {reason}"),
        None => reason,
    };
    Error::SettingsFile { path: path.to_path_buf(), line, reason }
}

fn read_text(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) if error.kind() == ErrorKind::InvalidData => {
            Err(rejection(path, "", None, error.to_string()))
        }
        Err(error) => Err(store_err(READ_OPERATION, SETTINGS_SUBJECT)(error)),
    }
}

fn lookup<'a>(document: &'a ImDocument<&str>, dotted_key: &str) -> Option<&'a Item> {
    dotted_key.split('.').try_fold(document.as_item(), |item, part| item.as_table_like()?.get(part))
}

fn check_ranges(
    path: &Path,
    text: &str,
    document: &ImDocument<&str>,
    scope: SettingScope,
) -> Result<()> {
    for descriptor in SETTING_DESCRIPTORS.iter().filter(|descriptor| descriptor.scope == scope) {
        let SettingKind::Number { min, max, .. } = descriptor.kind else { continue };
        let Some(item) = lookup(document, descriptor.id.key()) else { continue };
        let in_range = item
            .as_integer()
            .is_some_and(|value| value >= 0 && (min..=max).contains(&value.unsigned_abs()));
        if !in_range {
            let reason = format!("{} must be between {min} and {max}", descriptor.id.key());
            return Err(rejection(path, text, item.span(), reason));
        }
    }
    Ok(())
}

fn blank_version(
    path: &Path,
    text: &str,
    key_span: Option<Range<usize>>,
    end: usize,
) -> Result<String> {
    let range = key_span
        .map(|span| span.start..end)
        .ok_or_else(|| rejection(path, text, None, VERSION_SPAN_UNKNOWN.to_owned()))?;
    let mut bytes = text.as_bytes().to_vec();
    bytes
        .get_mut(range)
        .ok_or_else(|| rejection(path, text, None, VERSION_SPAN_UNKNOWN.to_owned()))?
        .fill(b' ');
    String::from_utf8(bytes).map_err(|error| rejection(path, text, None, error.to_string()))
}

fn legacy_flag(
    path: &Path,
    text: &str,
    table: &dyn toml_edit::TableLike,
    key: &str,
) -> Result<Option<bool>> {
    table
        .get(key)
        .map(|item| {
            item.as_bool().ok_or_else(|| {
                rejection(path, text, item.span(), LEGACY_FLAG_NOT_BOOLEAN.to_owned())
            })
        })
        .transpose()
}

fn legacy_network_mode(
    offline_only: Option<bool>,
    online_scan: Option<bool>,
) -> Option<&'static str> {
    if offline_only.is_none() && online_scan.is_none() {
        return None;
    }
    let explicit_online = offline_only == Some(false) && online_scan == Some(true);
    let old_default =
        matches!(offline_only, Some(true) | None) && matches!(online_scan, Some(false) | None);
    Some(if explicit_online || old_default { NETWORK_MODE_ONLINE } else { NETWORK_MODE_OFFLINE })
}

fn legacy_json_flag(
    table: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<Option<bool>> {
    table
        .get(key)
        .map(|value| {
            value.as_bool().ok_or_else(|| {
                store_failure(
                    LEGACY_RECORD_OPERATION,
                    APP_SETTINGS.name(),
                    &format!("{key}: {LEGACY_FLAG_NOT_BOOLEAN}"),
                )
            })
        })
        .transpose()
}

pub(crate) fn upgrade_legacy_record(mut record: serde_json::Value) -> Result<serde_json::Value> {
    if let Some(sandboxing) =
        record.get_mut(SANDBOXING_TABLE).and_then(serde_json::Value::as_object_mut)
    {
        sandboxing.remove(RETIRED_BACKEND_KEY);
    }
    let Some(table) = record.get_mut(DEPENDENCY_TABLE).and_then(serde_json::Value::as_object_mut)
    else {
        return Ok(record);
    };
    let offline_only = legacy_json_flag(table, LEGACY_OFFLINE_ONLY)?;
    let online_scan = legacy_json_flag(table, LEGACY_ONLINE_SCAN)?;
    let stored_default = offline_only.is_none()
        && online_scan.is_none()
        && table.get(NETWORK_MODE).and_then(serde_json::Value::as_str)
            == Some(NETWORK_MODE_OFFLINE);
    if stored_default {
        table.remove(NETWORK_MODE);
    }
    if let Some(mode) = legacy_network_mode(offline_only, online_scan) {
        table.remove(LEGACY_OFFLINE_ONLY);
        table.remove(LEGACY_ONLINE_SCAN);
        table.insert(NETWORK_MODE.to_owned(), serde_json::Value::from(mode));
    }
    Ok(record)
}

fn upgrade_document(path: &Path, text: String, scope: SettingScope) -> Result<String> {
    let mut document: DocumentMut = text.parse().map_err(|error: toml_edit::TomlError| {
        rejection(path, &text, error.span(), error.message().to_owned())
    })?;
    let retired = match scope {
        SettingScope::Repository => document.as_table_mut().remove(RETIRED_SANDBOX_KEY),
        SettingScope::Global => document
            .as_table_mut()
            .get_mut(SANDBOXING_TABLE)
            .and_then(Item::as_table_like_mut)
            .and_then(|table| table.remove(RETIRED_BACKEND_KEY)),
    }
    .is_some();
    let text = if retired { document.to_string() } else { text };
    let version = document.as_table().get(VERSION_KEY).and_then(Item::as_integer);
    let legacy_file = version
        .is_some_and(|found| (OLDEST_READABLE_VERSION..NETWORK_MODE_FILE_VERSION).contains(&found));
    let stored_default_file = version == Some(NETWORK_MODE_FILE_VERSION);
    let Some(table) = document
        .as_table_mut()
        .get_mut(DEPENDENCY_TABLE)
        .and_then(Item::as_table_like_mut)
        .filter(|_| legacy_file || stored_default_file)
    else {
        return Ok(text);
    };
    if stored_default_file {
        let stored_default = table
            .get(NETWORK_MODE)
            .and_then(Item::as_str)
            .is_some_and(|mode| mode == NETWORK_MODE_OFFLINE);
        if !stored_default {
            return Ok(text);
        }
        table.remove(NETWORK_MODE);
        return Ok(document.to_string());
    }
    let offline_only = legacy_flag(path, &text, table, LEGACY_OFFLINE_ONLY)?;
    let online_scan = legacy_flag(path, &text, table, LEGACY_ONLINE_SCAN)?;
    let Some(mode) = legacy_network_mode(offline_only, online_scan) else {
        return Ok(text);
    };
    table.remove(LEGACY_OFFLINE_ONLY);
    table.remove(LEGACY_ONLINE_SCAN);
    table.insert(NETWORK_MODE, Item::Value(Value::from(mode)));
    Ok(document.to_string())
}

fn written_by_newer(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .take_while(|line| !line.starts_with('['))
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| key.trim() == VERSION_KEY)
        .filter_map(|(_, value)| value.split('#').next())
        .any(|value| value.trim().parse::<i64>().is_ok_and(|found| found > SETTINGS_FILE_VERSION))
}

pub(crate) fn read<T: DeserializeOwned>(path: &Path, scope: SettingScope) -> Result<Option<T>> {
    let Some(text) = read_text(path)? else { return Ok(None) };
    if written_by_newer(&text) {
        return Err(rejection(path, &text, None, NEWER_SETTINGS_REASON.to_owned()));
    }
    let text = upgrade_document(path, text, scope)?;
    let document = ImDocument::parse(text.as_str())
        .map_err(|error| rejection(path, &text, error.span(), error.message().to_owned()))?;
    let (key, version) = document
        .as_table()
        .get_key_value(VERSION_KEY)
        .ok_or_else(|| rejection(path, &text, None, MISSING_VERSION.to_owned()))?;
    let readable = OLDEST_READABLE_VERSION..=SETTINGS_FILE_VERSION;
    if !version.as_integer().is_some_and(|found| readable.contains(&found)) {
        return Err(rejection(path, &text, version.span(), UNSUPPORTED_VERSION.to_owned()));
    }
    check_ranges(path, &text, &document, scope)?;
    let end = version
        .span()
        .map(|span| span.end)
        .ok_or_else(|| rejection(path, &text, None, VERSION_SPAN_UNKNOWN.to_owned()))?;
    let blanked = blank_version(path, &text, key.span(), end)?;
    toml::from_str(&blanked)
        .map(Some)
        .map_err(|error| rejection(path, &blanked, error.span(), error.message().to_owned()))
}

fn bare(value: &Value) -> String {
    value.clone().decorated("", "").to_string()
}

fn merge(existing: &mut Table, fresh: &Table) {
    existing.retain(|key, _| fresh.contains_key(key));
    for (key, item) in fresh {
        let merged = match (existing.get_mut(key), item) {
            (Some(Item::Table(old)), Item::Table(new)) => {
                merge(old, new);
                true
            }
            (Some(Item::Value(old)), Item::Value(new)) => {
                if bare(old) != bare(new) {
                    let decor = old.decor().clone();
                    *old = new.clone();
                    *old.decor_mut() = decor;
                }
                true
            }
            _ => false,
        };
        if !merged {
            existing.insert(key, item.clone());
        }
    }
}

fn publish(staging: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    let mut staged = create_private_staging_file(staging)?;
    staged.file_mut().write_all(bytes).map_err(store_err(WRITE_OPERATION, SETTINGS_SUBJECT))?;
    staged.file_mut().sync_all().map_err(store_err(WRITE_OPERATION, SETTINGS_SUBJECT))?;
    fs::rename(staging, path).map_err(store_err(WRITE_OPERATION, SETTINGS_SUBJECT))?;
    let parent = path
        .parent()
        .ok_or_else(|| store_failure(WRITE_OPERATION, SETTINGS_SUBJECT, MISSING_PARENT_DETAIL))?;
    fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(store_err(WRITE_OPERATION, SETTINGS_SUBJECT))
}

fn lock(path: &Path) -> Result<OwnedFd> {
    let parent = path
        .parent()
        .ok_or_else(|| store_failure(LOCK_OPERATION, SETTINGS_SUBJECT, MISSING_PARENT_DETAIL))?;
    create_private_directory(parent)?;
    let guard = open_private_file(
        &path.with_extension(LOCK_SUFFIX),
        OFlags::empty(),
        LOCK_OPERATION,
        SETTINGS_SUBJECT,
    )?;
    flock(&guard, FlockOperation::LockExclusive)
        .map_err(store_err(LOCK_OPERATION, SETTINGS_SUBJECT))?;
    Ok(guard)
}

pub(crate) fn write<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let _guard = lock(path)?;
    write_locked(path, value)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedSettings<T> {
    Present(T),
    Absent,
}

pub(crate) fn update<T, F>(path: &Path, scope: SettingScope, change: F) -> Result<T>
where
    T: Serialize + DeserializeOwned,
    F: FnOnce(SavedSettings<T>) -> Result<T>,
{
    let _guard = lock(path)?;
    let saved = match read::<T>(path, scope)? {
        Some(current) => SavedSettings::Present(current),
        None => SavedSettings::Absent,
    };
    let next = change(saved)?;
    write_locked(path, &next)?;
    Ok(next)
}

fn write_locked<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let fresh: DocumentMut =
        fresh_text(value)?.parse().map_err(store_err(SERIALIZE_OPERATION, SETTINGS_SUBJECT))?;
    let merged = match read_text(path)? {
        Some(text) => {
            let mut existing: DocumentMut =
                text.parse().map_err(|error: toml_edit::TomlError| {
                    rejection(path, &text, error.span(), error.message().to_owned())
                })?;
            let on_disk_version = existing.as_table().get(VERSION_KEY).and_then(Item::as_integer);
            if on_disk_version.is_some_and(|version| version > SETTINGS_FILE_VERSION) {
                return Err(rejection(path, &text, None, NEWER_SETTINGS_REASON.to_owned()));
            }
            merge(existing.as_table_mut(), fresh.as_table());
            existing
        }
        None => fresh,
    };
    replace(path, merged.to_string().as_bytes())
}

pub fn aside_path(path: &Path) -> PathBuf {
    let stamp = jiff::Zoned::now().strftime(ASIDE_STAMP);
    path.with_extension(format!("damaged-{stamp}.toml"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsCondition {
    Usable,
    Newer,
    Unopenable,
    Damaged { rejected: Option<String> },
}

pub fn settings_condition(path: &Path, scope: SettingScope) -> SettingsCondition {
    let outcome = match scope {
        SettingScope::Global => read::<AppSettings>(path, scope).map(|saved| {
            saved.filter(|settings| settings.validated().is_err()).as_ref().map(rejected_value)
        }),
        SettingScope::Repository => read::<RepositorySettings>(path, scope).map(|_| None),
    };
    match outcome {
        Ok(None) => SettingsCondition::Usable,
        Ok(Some(rejected)) => SettingsCondition::Damaged { rejected },
        Err(Error::SettingsFile { reason, .. }) if reason.ends_with(NEWER_SETTINGS_REASON) => {
            SettingsCondition::Newer
        }
        Err(Error::SettingsFile { .. }) => SettingsCondition::Damaged { rejected: None },
        Err(_) => SettingsCondition::Unopenable,
    }
}

pub(crate) fn rejected_value(settings: &AppSettings) -> Option<String> {
    let saved = toml::Value::try_from(settings).ok()?;
    let sections = saved.as_table()?;
    sections
        .iter()
        .filter_map(|(section, value)| value.as_table().map(|table| (section, table)))
        .flat_map(|(section, table)| table.iter().map(move |(key, value)| (section, key, value)))
        .find(|(section, key, _)| {
            let mut without = sections.clone();
            let table = without.get_mut(section.as_str()).and_then(toml::Value::as_table_mut);
            table.and_then(|table| table.remove(key.as_str())).is_some()
                && toml::Value::Table(without)
                    .try_into::<AppSettings>()
                    .is_ok_and(|settings| settings.validated().is_ok())
        })
        .map(|(section, key, value)| format!("{section}.{key} = {value}"))
}

pub fn start_default_settings(path: &Path, scope: SettingScope, aside: &Path) -> Result<()> {
    let _guard = lock(path)?;
    if !matches!(settings_condition(path, scope), SettingsCondition::Damaged { .. }) {
        return Err(rejection(path, "", None, NOT_DAMAGED.to_owned()));
    }
    let fresh = match scope {
        SettingScope::Global => fresh_text(&guarded_app_defaults())?,
        SettingScope::Repository => fresh_text(&guarded_repository_defaults())?,
    };
    let damaged = fs::read(path).map_err(store_err(READ_OPERATION, SETTINGS_SUBJECT))?;
    let mut kept = create_private_staging_file(aside)?;
    kept.file_mut().write_all(&damaged).map_err(store_err(WRITE_OPERATION, SETTINGS_SUBJECT))?;
    kept.file_mut().sync_all().map_err(store_err(WRITE_OPERATION, SETTINGS_SUBJECT))?;
    replace(path, fresh.as_bytes())
}

fn guarded_app_defaults() -> AppSettings {
    let mut settings = AppSettings::default();
    settings.sandboxing.network_policy = AgentNetworkPolicy::Off;
    settings.dependency_insights.network_mode = DependencyNetworkMode::Offline;
    settings.presence.relay = TeamRelay::Off;
    settings.automatic_fetch.scope = FetchScope::Off;
    settings.version_check.automatic = false;
    settings
}

fn guarded_repository_defaults() -> RepositorySettings {
    let mut settings = RepositorySettings::default();
    settings.pull_requests.automatic_sync = Some(false);
    settings
}

fn fresh_text<T: Serialize>(value: &T) -> Result<String> {
    let body = toml::to_string(value).map_err(store_err(SERIALIZE_OPERATION, SETTINGS_SUBJECT))?;
    Ok(format!("{VERSION_KEY} = {SETTINGS_FILE_VERSION}\n{body}"))
}

fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let staging = path.with_extension(format!("toml.{}.{STAGING_SUFFIX}", std::process::id()));
    let outcome = publish(&staging, path, bytes);
    let Err(failure) = outcome else { return Ok(()) };
    match fs::remove_file(&staging) {
        Err(cleanup) if cleanup.kind() != ErrorKind::NotFound => Err(store_failure(
            WRITE_OPERATION,
            SETTINGS_SUBJECT,
            &format!("{failure}; staging cleanup failed: {cleanup}"),
        )),
        _ => Err(failure),
    }
}

fn settle<T: Serialize + DeserializeOwned>(
    path: &Path,
    scope: SettingScope,
    legacy: &T,
) -> Result<()> {
    if path.try_exists().map_err(store_err(MIGRATE_OPERATION, SETTINGS_SUBJECT))? {
        read::<T>(path, scope).map(drop)
    } else {
        write_locked(path, legacy)
    }
}

fn migrate_app(store: &SqlStore, global: &Path) -> Result<bool> {
    let _guard = lock(global)?;
    let Some(legacy) = legacy_app_settings(store)? else { return Ok(false) };
    settle(global, SettingScope::Global, &legacy)?;
    store.durable().delete_if_present(&APP_SETTINGS, &plain_key(APP_SETTINGS_CURRENT_KEY))
}

fn settle_repository(store: &SqlStore, key: &RecordKey, target: &Path) -> Result<bool> {
    let _guard = lock(target)?;
    let Some(record) = store.durable().get(&REPOSITORY_SETTINGS, key)? else {
        return Ok(false);
    };
    settle(target, SettingScope::Repository, &record.value)?;
    store.durable().delete_if_present(&REPOSITORY_SETTINGS, key)
}

fn migrate_repository(store: &SqlStore, key: &RecordKey, report: &mut SettingsMigrationReport) {
    let identity = match key.single_text() {
        Ok(identity) => identity,
        Err(error) => {
            report.fail(store.database_path().to_path_buf(), error.to_string());
            return;
        }
    };
    let common = match admitted_repository(&identity) {
        Ok(common) => common.to_path_buf(),
        Err(_) => {
            report.repositories_skipped.push(PathBuf::from(&identity));
            return;
        }
    };
    let target = repository_settings_location(&common);
    match settle_repository(store, key, &target) {
        Ok(true) => report.repositories_migrated += 1,
        Ok(false) => {}
        Err(error) => report.fail(target, error.to_string()),
    }
}

pub(crate) fn migrate_records(store: &SqlStore) -> SettingsMigrationReport {
    let mut report = SettingsMigrationReport::default();
    let global = match global_path(store) {
        Ok(global) => global,
        Err(error) => {
            report.fail(store.database_path().to_path_buf(), error.to_string());
            return report;
        }
    };
    match migrate_app(store, &global) {
        Ok(migrated) => report.app_settings_migrated = migrated,
        Err(error) => report.fail(global, error.to_string()),
    }
    match store.durable().scan(&REPOSITORY_SETTINGS) {
        Ok(records) => {
            for (key, _) in records {
                migrate_repository(store, &key, &mut report);
            }
        }
        Err(error) => report.fail(store.database_path().to_path_buf(), error.to_string()),
    }
    report
}
