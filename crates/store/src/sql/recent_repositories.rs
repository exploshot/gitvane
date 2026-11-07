use std::collections::HashSet;

use diesel::prelude::*;
use shared_errors::{Error, Result};
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use shared_types::remote_connect::{HOST_BYTES, USER_BYTES};
use shared_types::remote_path::MAX_SSH_ABSOLUTE_PATH_BYTES;
use shared_types::remote_protocol::MAX_DETAIL_CHARACTERS;

use crate::sql::error::{map_backend_error, write_transaction};
use crate::sql::tables::{RECENT_REPOSITORY_IMPORT_TABLE, RECENT_REPOSITORY_TABLE};
use crate::sql::worker::{SqlStore, payload_bytes_of};

pub const RECENT_REPOSITORY_LIMIT: usize = 9;
const REMOTE_RECENT_SCHEME: &str = "remote:";
const REMOTE_RECENT_AUTHORITY_SEPARATOR: &str = "//";
const REMOTE_RECENT_QUERY_PREFIX: &str = "?user=";
const REMOTE_RECENT_PORT_SEPARATOR: &str = "&port=";
const REMOTE_RECENT_LABEL_SEPARATOR: &str = "&label=";
const REMOTE_RECENT_MAX_PORT_DIGITS: usize = u16::MAX.ilog10() as usize + 1;
const UTF8_MAX_BYTES_PER_CHARACTER: usize = 4;
const PERCENT_ENCODED_BYTE_LENGTH: usize = 3;
const REMOTE_RECENT_LABEL_MAX_BYTES: usize = MAX_DETAIL_CHARACTERS
    * UTF8_MAX_BYTES_PER_CHARACTER
    * PERCENT_ENCODED_BYTE_LENGTH
    * PERCENT_ENCODED_BYTE_LENGTH;
pub const RECENT_REPOSITORY_PATH_MAX_BYTES: usize = MAX_SSH_ABSOLUTE_PATH_BYTES
    + REMOTE_RECENT_SCHEME.len()
    + REMOTE_RECENT_AUTHORITY_SEPARATOR.len()
    + HOST_BYTES
    + REMOTE_RECENT_QUERY_PREFIX.len()
    + USER_BYTES
    + REMOTE_RECENT_PORT_SEPARATOR.len()
    + REMOTE_RECENT_MAX_PORT_DIGITS
    + REMOTE_RECENT_LABEL_SEPARATOR.len()
    + REMOTE_RECENT_LABEL_MAX_BYTES;
const RECENT_REPOSITORY_QUERY_LIMIT: i64 = (RECENT_REPOSITORY_LIMIT + 1) as i64;
const MAX_OPENED_AT_MILLIS: i64 = 8_640_000_000_000_000;
const LOAD_OPERATION: &str = "load_recent_repositories";
const REPLACE_OPERATION: &str = "replace_recent_repositories";
const INVALID_ENTRY: &str = "recent repository entry is invalid";
const TOO_MANY_ENTRIES: &str = "recent repository list exceeds its limit";
const DUPLICATE_PATH: &str = "recent repository path occurs more than once";

fn validate(entries: &[RecentRepositoryEntry]) -> Result<()> {
    if entries.len() > RECENT_REPOSITORY_LIMIT {
        return Err(Error::Validation { reason: TOO_MANY_ENTRIES.to_string() });
    }
    let mut paths = HashSet::new();
    for entry in entries {
        if entry.path.trim().is_empty()
            || entry.path.len() > RECENT_REPOSITORY_PATH_MAX_BYTES
            || entry.opened_at < 0
            || entry.opened_at > MAX_OPENED_AT_MILLIS
        {
            return Err(Error::Validation { reason: INVALID_ENTRY.to_string() });
        }
        if !paths.insert(entry.path.as_str()) {
            return Err(Error::Validation { reason: DUPLICATE_PATH.to_string() });
        }
    }
    Ok(())
}

fn list(
    connection: &mut SqliteConnection,
    profile: RecentRepositoryProfile,
) -> Result<Vec<RecentRepositoryEntry>> {
    use crate::sql::schema::recent_repository::dsl as recent;

    let rows: Vec<(String, i64)> = recent::recent_repository
        .filter(recent::profile.eq(profile.as_str()))
        .select((recent::path, recent::opened_at))
        .order(recent::opened_at.desc())
        .then_order_by(recent::path.asc())
        .limit(RECENT_REPOSITORY_QUERY_LIMIT)
        .load(connection)
        .map_err(|error| map_backend_error(LOAD_OPERATION, RECENT_REPOSITORY_TABLE, error))?;
    if rows.len() > RECENT_REPOSITORY_LIMIT {
        return Err(Error::Validation { reason: TOO_MANY_ENTRIES.to_string() });
    }
    let entries = rows
        .into_iter()
        .map(|(path, opened_at)| RecentRepositoryEntry {
            path,
            opened_at,
            availability: None,
            remote: None,
        })
        .collect::<Vec<_>>();
    validate(&entries)?;
    Ok(entries)
}

pub fn load_recent_repositories(
    connection: &mut SqliteConnection,
    profile: RecentRepositoryProfile,
    legacy_entries: &[RecentRepositoryEntry],
) -> Result<Vec<RecentRepositoryEntry>> {
    use crate::sql::schema::recent_repository::dsl as recent;
    use crate::sql::schema::recent_repository_import::dsl as imported;

    write_transaction(connection, LOAD_OPERATION, RECENT_REPOSITORY_TABLE, |connection| {
        let completed: Option<String> = imported::recent_repository_import
            .find(profile.as_str())
            .select(imported::profile)
            .first(connection)
            .optional()
            .map_err(|error| {
                map_backend_error(LOAD_OPERATION, RECENT_REPOSITORY_IMPORT_TABLE, error)
            })?;
        if completed.is_none() {
            if list(connection, profile)?.is_empty() {
                validate(legacy_entries)?;
                for entry in legacy_entries {
                    diesel::insert_into(recent::recent_repository)
                        .values((
                            recent::profile.eq(profile.as_str()),
                            recent::path.eq(&entry.path),
                            recent::opened_at.eq(entry.opened_at),
                        ))
                        .execute(connection)
                        .map_err(|error| {
                            map_backend_error(LOAD_OPERATION, RECENT_REPOSITORY_TABLE, error)
                        })?;
                }
            }
            diesel::insert_into(imported::recent_repository_import)
                .values(imported::profile.eq(profile.as_str()))
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(LOAD_OPERATION, RECENT_REPOSITORY_IMPORT_TABLE, error)
                })?;
        }
        list(connection, profile)
    })
}

pub fn list_recent_repositories(
    connection: &mut SqliteConnection,
    profile: RecentRepositoryProfile,
) -> Result<Vec<RecentRepositoryEntry>> {
    list(connection, profile)
}

pub fn replace_recent_repositories(
    connection: &mut SqliteConnection,
    profile: RecentRepositoryProfile,
    entries: &[RecentRepositoryEntry],
) -> Result<()> {
    use crate::sql::schema::recent_repository::dsl as recent;
    use crate::sql::schema::recent_repository_import::dsl as imported;

    validate(entries)?;
    write_transaction(connection, REPLACE_OPERATION, RECENT_REPOSITORY_TABLE, |connection| {
        diesel::delete(recent::recent_repository.filter(recent::profile.eq(profile.as_str())))
            .execute(connection)
            .map_err(|error| {
                map_backend_error(REPLACE_OPERATION, RECENT_REPOSITORY_TABLE, error)
            })?;
        for entry in entries {
            diesel::insert_into(recent::recent_repository)
                .values((
                    recent::profile.eq(profile.as_str()),
                    recent::path.eq(&entry.path),
                    recent::opened_at.eq(entry.opened_at),
                ))
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(REPLACE_OPERATION, RECENT_REPOSITORY_TABLE, error)
                })?;
        }
        if entries.is_empty() {
            diesel::insert_into(imported::recent_repository_import)
                .values(imported::profile.eq(profile.as_str()))
                .on_conflict_do_nothing()
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(REPLACE_OPERATION, RECENT_REPOSITORY_IMPORT_TABLE, error)
                })?;
        }
        Ok(())
    })
}

impl SqlStore {
    pub async fn list_recent_repositories(
        &self,
        profile: RecentRepositoryProfile,
    ) -> Result<Vec<RecentRepositoryEntry>> {
        self.read(move |connection| list_recent_repositories(connection, profile)).await
    }

    pub async fn load_recent_repositories(
        &self,
        profile: RecentRepositoryProfile,
        legacy_entries: Vec<RecentRepositoryEntry>,
    ) -> Result<Vec<RecentRepositoryEntry>> {
        self.write(payload_bytes_of(&(&legacy_entries, &profile))?, move |connection| {
            load_recent_repositories(connection, profile, &legacy_entries)
        })
        .await
    }

    pub async fn replace_recent_repositories(
        &self,
        profile: RecentRepositoryProfile,
        entries: Vec<RecentRepositoryEntry>,
    ) -> Result<()> {
        self.write(payload_bytes_of(&(&entries, &profile))?, move |connection| {
            replace_recent_repositories(connection, profile, &entries)
        })
        .await
    }
}
