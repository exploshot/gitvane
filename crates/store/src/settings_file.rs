use std::fs;
use std::io::{ErrorKind, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{Error, Result};
use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingKind, SettingScope};
use toml_edit::{DocumentMut, ImDocument, Item, Table, Value};

use crate::SqlStore;
use crate::durable::legacy_app_settings;
use crate::durable_blob::plain_key;
use crate::engine::{APP_SETTINGS, REPOSITORY_SETTINGS, WriteSet};
use crate::error::{store_err, store_failure};
use crate::schema::APP_SETTINGS_CURRENT_KEY;
use crate::secure_fs::create_private_staging_file;

pub const SETTINGS_FILE_NAME: &str = "settings.toml";
const REPOSITORY_SETTINGS_DIRECTORY: &str = "gitvane";
const SETTINGS_SUBJECT: &str = "settings_file";
const VERSION_KEY: &str = "version";
const SETTINGS_FILE_VERSION: i64 = 1;
const STAGING_SUFFIX: &str = "staging";
const READ_OPERATION: &str = "settings_read";
const WRITE_OPERATION: &str = "settings_write";
const SERIALIZE_OPERATION: &str = "settings_serialize";
const MIGRATE_OPERATION: &str = "settings_migrate";
const MISSING_PARENT_DETAIL: &str = "store path has no parent directory";
const UNDECODABLE_KEY_DETAIL: &str = "repository settings record key is not a path";
const MISSING_VERSION: &str = "missing version key";
const UNSUPPORTED_VERSION: &str = "unsupported settings file version";
const VERSION_SPAN_UNKNOWN: &str = "version key position is unknown";

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SettingsMigrationReport {
    pub app_settings_migrated: bool,
    pub repositories_migrated: usize,
    pub repositories_skipped: Vec<PathBuf>,
}

pub(crate) fn global_path(store: &SqlStore) -> Result<PathBuf> {
    store.durable().handle()?;
    let directory = store
        .database_path()
        .parent()
        .ok_or_else(|| store_failure(READ_OPERATION, SETTINGS_SUBJECT, MISSING_PARENT_DETAIL))?;
    Ok(directory.join(SETTINGS_FILE_NAME))
}

pub(crate) fn repository_path(store: &SqlStore, common_directory: &str) -> Result<PathBuf> {
    store.durable().handle()?;
    Ok(Path::new(common_directory).join(REPOSITORY_SETTINGS_DIRECTORY).join(SETTINGS_FILE_NAME))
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
        let Some(item) = lookup(document, descriptor.key) else { continue };
        let Some(value) = item.as_integer() else { continue };
        if value < 0 || !(min..=max).contains(&value.unsigned_abs()) {
            let reason = format!("{} must be between {min} and {max}", descriptor.key);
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

pub(crate) fn read<T: DeserializeOwned>(path: &Path, scope: SettingScope) -> Result<Option<T>> {
    let Some(text) = read_text(path)? else { return Ok(None) };
    let document = ImDocument::parse(text.as_str())
        .map_err(|error| rejection(path, &text, error.span(), error.message().to_owned()))?;
    let (key, version) = document
        .as_table()
        .get_key_value(VERSION_KEY)
        .ok_or_else(|| rejection(path, &text, None, MISSING_VERSION.to_owned()))?;
    if version.as_integer() != Some(SETTINGS_FILE_VERSION) {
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

pub(crate) fn write<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let body = toml::to_string(value).map_err(store_err(SERIALIZE_OPERATION, SETTINGS_SUBJECT))?;
    let fresh_text = format!("{VERSION_KEY} = {SETTINGS_FILE_VERSION}\n{body}");
    let fresh: DocumentMut =
        fresh_text.parse().map_err(store_err(SERIALIZE_OPERATION, SETTINGS_SUBJECT))?;
    let merged = match read_text(path)? {
        Some(text) => {
            let mut existing: DocumentMut =
                text.parse().map_err(|error: toml_edit::TomlError| {
                    rejection(path, &text, error.span(), error.message().to_owned())
                })?;
            merge(existing.as_table_mut(), fresh.as_table());
            existing
        }
        None => fresh,
    };
    let staging = path.with_extension(format!("toml.{}.{STAGING_SUFFIX}", std::process::id()));
    let mut staged = create_private_staging_file(&staging)?;
    staged
        .file_mut()
        .write_all(merged.to_string().as_bytes())
        .map_err(store_err(WRITE_OPERATION, SETTINGS_SUBJECT))?;
    staged.file_mut().sync_all().map_err(store_err(WRITE_OPERATION, SETTINGS_SUBJECT))?;
    fs::rename(&staging, path).map_err(store_err(WRITE_OPERATION, SETTINGS_SUBJECT))
}

pub(crate) fn migrate_records(store: &SqlStore) -> Result<SettingsMigrationReport> {
    let mut report = SettingsMigrationReport::default();
    let global = global_path(store)?;
    if let Some(legacy) = legacy_app_settings(store)? {
        if !global.try_exists().map_err(store_err(MIGRATE_OPERATION, SETTINGS_SUBJECT))? {
            write(&global, &legacy)?;
        }
        let mut writes = WriteSet::new();
        writes.delete(&APP_SETTINGS, &plain_key(APP_SETTINGS_CURRENT_KEY))?;
        store.durable().commit(writes)?;
        report.app_settings_migrated = true;
    }
    for (key, record) in store.durable().scan(&REPOSITORY_SETTINGS)? {
        let identity = key.single_text().ok_or_else(|| {
            store_failure(MIGRATE_OPERATION, SETTINGS_SUBJECT, UNDECODABLE_KEY_DETAIL)
        })?;
        let common = PathBuf::from(&identity);
        if !common.is_dir() {
            report.repositories_skipped.push(common);
            continue;
        }
        let target = repository_path(store, &identity)?;
        if !target.try_exists().map_err(store_err(MIGRATE_OPERATION, SETTINGS_SUBJECT))? {
            write(&target, &record.value)?;
        }
        store.durable().delete_if_present(&REPOSITORY_SETTINGS, &key)?;
        report.repositories_migrated += 1;
    }
    Ok(report)
}
