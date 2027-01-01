use shared_errors::{Error, Result};
use text_sources::copy;

use crate::sql::types::text_newtype;

pub const MAX_PATH_BYTES: usize = 4_096;

const POSIX_SEPARATOR: char = '/';
const WINDOWS_SEPARATOR: char = '\\';
const DRIVE_SEPARATOR: char = ':';
const PARENT_COMPONENT: &str = "..";
const CURRENT_COMPONENT: &str = ".";
const GIT_METADATA_COMPONENT: &str = ".git";
const UNC_PREFIX: &str = "\\\\";
const DRIVE_PREFIX_LENGTH: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepoRelativePath(String);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalDirectoryPath(String);

impl RepoRelativePath {
    pub fn parse(raw: &str) -> Result<Self> {
        shared_shape(raw)?;
        if raw.contains(WINDOWS_SEPARATOR) {
            return Err(invalid(copy::WINDOWS_SEPARATOR_IN_REPOSITORY_PATH));
        }
        if raw.starts_with(POSIX_SEPARATOR) || has_drive_prefix(raw) {
            return Err(invalid(copy::ABSOLUTE_REPOSITORY_PATH));
        }
        for component in raw.split(POSIX_SEPARATOR) {
            if component.is_empty()
                || component == PARENT_COMPONENT
                || component == CURRENT_COMPONENT
            {
                return Err(invalid(copy::TRAVERSAL_COMPONENT));
            }
            if component.eq_ignore_ascii_case(GIT_METADATA_COMPONENT) {
                return Err(invalid(copy::GIT_DIRECTORY_COMPONENT));
            }
        }
        Ok(Self(raw.to_string()))
    }
}

impl LocalDirectoryPath {
    pub fn parse(raw: &str) -> Result<Self> {
        shared_shape(raw)?;
        let absolute =
            raw.starts_with(POSIX_SEPARATOR) || raw.starts_with(UNC_PREFIX) || has_drive_root(raw);
        if !absolute {
            return Err(invalid(copy::RELATIVE_LOCAL_PATH));
        }
        for component in raw.split([POSIX_SEPARATOR, WINDOWS_SEPARATOR]) {
            if component == PARENT_COMPONENT || component == CURRENT_COMPONENT {
                return Err(invalid(copy::TRAVERSAL_COMPONENT));
            }
        }
        Ok(Self(raw.to_string()))
    }
}

fn shared_shape(raw: &str) -> Result<()> {
    if raw.is_empty() {
        return Err(invalid(copy::EMPTY_PATH));
    }
    if raw.len() > MAX_PATH_BYTES {
        return Err(invalid(copy::OVERSIZED_PATH));
    }
    if raw.chars().any(char::is_control) {
        return Err(invalid(copy::CONTROL_CHARACTER_IN_PATH));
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

text_newtype!(RepoRelativePath);
text_newtype!(LocalDirectoryPath);
