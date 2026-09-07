use diesel::deserialize::FromSqlRow;
use diesel::expression::AsExpression;
use shared_errors::{Error, Result};

use crate::sql::types::text_column;

pub const MAX_PATH_BYTES: usize = 4_096;

const POSIX_SEPARATOR: char = '/';
const WINDOWS_SEPARATOR: char = '\\';
const DRIVE_SEPARATOR: char = ':';
const PARENT_COMPONENT: &str = "..";
const CURRENT_COMPONENT: &str = ".";
const GIT_METADATA_COMPONENT: &str = ".git";
const UNC_PREFIX: &str = "\\\\";
const DRIVE_PREFIX_LENGTH: usize = 2;

const EMPTY_PATH: &str = "path must not be empty";
const OVERSIZED_PATH: &str = "path exceeds its stored budget";
const CONTROL_CHARACTER_IN_PATH: &str = "path must not contain control characters";
const ABSOLUTE_REPOSITORY_PATH: &str =
    "repository relative path must not be absolute or carry a drive or share prefix";
const WINDOWS_SEPARATOR_IN_REPOSITORY_PATH: &str =
    "repository relative path must use forward separators";
const TRAVERSAL_COMPONENT: &str =
    "path must not contain an empty, current or parent directory component";
const GIT_DIRECTORY_COMPONENT: &str =
    "repository relative path must not descend into the git metadata directory";
const RELATIVE_LOCAL_PATH: &str = "local path must be absolute";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression, FromSqlRow)]
#[diesel(sql_type = diesel::sql_types::Text)]
pub struct RepoRelativePath(String);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression, FromSqlRow)]
#[diesel(sql_type = diesel::sql_types::Text)]
pub struct LocalDirectoryPath(String);

impl RepoRelativePath {
    pub fn parse(raw: &str) -> Result<Self> {
        shared_shape(raw)?;
        if raw.contains(WINDOWS_SEPARATOR) {
            return Err(invalid(WINDOWS_SEPARATOR_IN_REPOSITORY_PATH));
        }
        if raw.starts_with(POSIX_SEPARATOR) || has_drive_prefix(raw) {
            return Err(invalid(ABSOLUTE_REPOSITORY_PATH));
        }
        for component in raw.split(POSIX_SEPARATOR) {
            if component.is_empty()
                || component == PARENT_COMPONENT
                || component == CURRENT_COMPONENT
            {
                return Err(invalid(TRAVERSAL_COMPONENT));
            }
            if component.eq_ignore_ascii_case(GIT_METADATA_COMPONENT) {
                return Err(invalid(GIT_DIRECTORY_COMPONENT));
            }
        }
        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl LocalDirectoryPath {
    pub fn parse(raw: &str) -> Result<Self> {
        shared_shape(raw)?;
        let absolute =
            raw.starts_with(POSIX_SEPARATOR) || raw.starts_with(UNC_PREFIX) || has_drive_root(raw);
        if !absolute {
            return Err(invalid(RELATIVE_LOCAL_PATH));
        }
        for component in raw.split([POSIX_SEPARATOR, WINDOWS_SEPARATOR]) {
            if component == PARENT_COMPONENT || component == CURRENT_COMPONENT {
                return Err(invalid(TRAVERSAL_COMPONENT));
            }
        }
        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn shared_shape(raw: &str) -> Result<()> {
    if raw.is_empty() {
        return Err(invalid(EMPTY_PATH));
    }
    if raw.len() > MAX_PATH_BYTES {
        return Err(invalid(OVERSIZED_PATH));
    }
    if raw.chars().any(char::is_control) {
        return Err(invalid(CONTROL_CHARACTER_IN_PATH));
    }
    Ok(())
}

fn has_drive_prefix(raw: &str) -> bool {
    let mut characters = raw.chars();
    let drive = characters.next().is_some_and(|character| character.is_ascii_alphabetic());
    let separator = characters.next() == Some(DRIVE_SEPARATOR);
    raw.len() >= DRIVE_PREFIX_LENGTH && drive && separator
}

fn has_drive_root(raw: &str) -> bool {
    has_drive_prefix(raw)
        && raw
            .chars()
            .nth(DRIVE_PREFIX_LENGTH)
            .is_some_and(|character| character == POSIX_SEPARATOR || character == WINDOWS_SEPARATOR)
}

fn invalid(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_string() }
}

text_column!(RepoRelativePath);
text_column!(LocalDirectoryPath);
