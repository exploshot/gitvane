use std::path::{Component, Path};

use shared_errors::Error;

use crate::diff::resolve_tree;
use crate::repository::{git_err, open_repository};

pub const MAX_BLOB_TEXT_BYTES: usize = 4 * 1024 * 1024;
const REGULAR_FILE_MODE: i32 = 0o100644;
const EXECUTABLE_FILE_MODE: i32 = 0o100755;

const BLOB_TOO_LARGE: &str = "anchor source blob exceeds the reconciliation read budget";
const TREE_ENTRY_NOT_BLOB: &str = "anchor source tree entry is not a blob";
const PATH_NOT_REPOSITORY_RELATIVE: &str =
    "anchor source path is not a repository-relative path without traversal";

const PATH_SEPARATOR: u8 = b'/';
const WINDOWS_PATH_SEPARATOR: u8 = b'\\';
const NUL_BYTE: u8 = b'\0';
const PERCENT_ESCAPE: u8 = b'%';
const HEX_RADIX: u32 = 16;
const CURRENT_DIRECTORY_SEGMENT: &[u8] = b".";
const PARENT_DIRECTORY_SEGMENT: &[u8] = b"..";

fn hex_digit(byte: u8) -> Option<u32> {
    char::from(byte).to_digit(HEX_RADIX)
}

fn escaped_byte(segment: &[u8]) -> Option<(u8, &[u8])> {
    let (marker, rest) = segment.split_first()?;
    if *marker != PERCENT_ESCAPE {
        return None;
    }
    let (high, rest) = rest.split_first()?;
    let (low, rest) = rest.split_first()?;
    let value = hex_digit(*high)? * HEX_RADIX + hex_digit(*low)?;
    Some((u8::try_from(value).ok()?, rest))
}

fn percent_decoded(segment: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::with_capacity(segment.len());
    let mut remaining = segment;
    while let Some((literal, tail)) = remaining.split_first() {
        match escaped_byte(remaining) {
            Some((byte, unescaped_tail)) => {
                decoded.push(byte);
                remaining = unescaped_tail;
            }
            None => {
                decoded.push(*literal);
                remaining = tail;
            }
        }
    }
    decoded
}

fn is_unsafe_segment(segment: &[u8]) -> bool {
    let decoded = percent_decoded(segment);
    decoded.is_empty()
        || decoded == CURRENT_DIRECTORY_SEGMENT
        || decoded == PARENT_DIRECTORY_SEGMENT
        || decoded.contains(&PATH_SEPARATOR)
        || decoded.contains(&WINDOWS_PATH_SEPARATOR)
        || decoded.contains(&NUL_BYTE)
}

fn repository_relative_path(candidate: &str) -> Result<&Path, Error> {
    let unsafe_segment =
        candidate.as_bytes().split(|byte| *byte == PATH_SEPARATOR).any(is_unsafe_segment);
    let path = Path::new(candidate);
    let unsafe_component =
        path.components().any(|component| !matches!(component, Component::Normal(_)));
    if unsafe_segment || unsafe_component {
        return Err(Error::Validation { reason: PATH_NOT_REPOSITORY_RELATIVE.to_string() });
    }
    Ok(path)
}

pub fn read_blob_text_at(
    repo_path: &str,
    commit_oid: &str,
    repo_relative_path: &str,
) -> Result<Option<String>, Error> {
    let relative_path = repository_relative_path(repo_relative_path)?;
    let repository = open_repository(repo_path)?;
    let tree = resolve_tree(&repository, commit_oid)?;
    let entry = match tree.get_path(relative_path) {
        Ok(entry) => entry,
        Err(err)
            if matches!(err.code(), git2::ErrorCode::NotFound | git2::ErrorCode::InvalidSpec) =>
        {
            return Ok(None);
        }
        Err(err) => return Err(git_err("anchor_source_tree_path", err)),
    };
    let mode = entry.filemode();
    if mode != REGULAR_FILE_MODE && mode != EXECUTABLE_FILE_MODE {
        return Ok(None);
    }
    let object = entry
        .to_object(&repository)
        .map_err(|err| git_err("anchor_source_tree_entry_object", err))?;
    let blob = match object.as_blob() {
        Some(blob) => blob,
        None => return Err(Error::Validation { reason: TREE_ENTRY_NOT_BLOB.to_string() }),
    };
    if blob.is_binary() {
        return Ok(None);
    }
    if blob.content().len() > MAX_BLOB_TEXT_BYTES {
        return Err(Error::Validation { reason: BLOB_TOO_LARGE.to_string() });
    }
    Ok(Some(String::from_utf8_lossy(blob.content()).into_owned()))
}
