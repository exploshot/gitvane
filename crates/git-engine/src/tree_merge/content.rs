use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{
    AttrCheckFlags, AttrValue, ErrorCode, FileFavor, MergeFileInput, MergeFileOptions, Oid,
    Repository,
};
use shared_errors::Error;

use crate::repository::git_err;

const OPERATION: &str = "tree_merge_content";
const DEFAULT_MARKER_SIZE: u16 = 7;
const CONFLICT_STYLE_KEY: &str = "merge.conflictStyle";
const UNKNOWN_STYLE: &str = "merge.conflictStyle names an unsupported style";
const MARKER_SIZE_ATTRIBUTE: &str = "conflict-marker-size";
const MARKER_SIZE_NOT_NUMERIC: &str = "conflict-marker-size attribute is not a number";
const MERGE_ATTRIBUTE: &str = "merge";
const MERGE_DRIVER_TEXT: &str = "text";
const MERGE_DRIVER_BINARY: &str = "binary";
const MERGE_DRIVER_UNION: &str = "union";
const PROBE_LEN: usize = 8000;

#[derive(Debug, Clone)]
pub(crate) enum MergeAttribute {
    Binary,
    Text,
    Union,
    Driver(String),
    Default,
}

pub(crate) fn merge_attribute_for(repo: &Repository, path: &[u8]) -> Result<MergeAttribute, Error> {
    let native = Path::new(OsStr::from_bytes(path));
    let value = repo
        .get_attr_bytes(native, MERGE_ATTRIBUTE, AttrCheckFlags::FILE_THEN_INDEX)
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(match AttrValue::from_bytes(value) {
        AttrValue::False => MergeAttribute::Binary,
        AttrValue::True => MergeAttribute::Text,
        AttrValue::String(MERGE_DRIVER_TEXT) => MergeAttribute::Text,
        AttrValue::String(MERGE_DRIVER_BINARY) => MergeAttribute::Binary,
        AttrValue::String(MERGE_DRIVER_UNION) => MergeAttribute::Union,
        AttrValue::String(name) => MergeAttribute::Driver(name.to_owned()),
        AttrValue::Bytes(_) | AttrValue::Unspecified => MergeAttribute::Default,
    })
}

pub(crate) fn driver_command(repo: &Repository, name: &str) -> Result<Option<String>, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    match config.get_string(&format!("merge.{name}.driver")) {
        Ok(command) => Ok(Some(command)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

pub(super) const MODE_BLOB: i32 = 0o100644;
pub(super) const MODE_EXECUTABLE: i32 = 0o100755;
pub(super) const MODE_COMMIT: i32 = 0o160000;
pub(super) const MODE_TREE: i32 = 0o40000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConflictStyle {
    Merge,
    Diff3,
    Zdiff3,
}

pub(crate) struct ContentSide<'a> {
    pub(crate) bytes: Option<&'a [u8]>,
    pub(crate) label: &'a str,
}

pub(crate) struct ContentMergeRequest<'a> {
    pub(crate) path: &'a [u8],
    pub(crate) base: ContentSide<'a>,
    pub(crate) ours: ContentSide<'a>,
    pub(crate) theirs: ContentSide<'a>,
    pub(crate) style: ConflictStyle,
    pub(crate) marker_size: u16,
    pub(crate) favor: FileFavor,
}

pub(crate) struct ContentMergeResult {
    pub(crate) content: Vec<u8>,
    pub(crate) clean: bool,
}

pub(crate) fn merge_blob_content(
    request: &ContentMergeRequest<'_>,
) -> Result<ContentMergeResult, Error> {
    let ancestor = merge_file_input(request.path, &request.base)?;
    let ours = merge_file_input(request.path, &request.ours)?;
    let theirs = merge_file_input(request.path, &request.theirs)?;
    let mut options = MergeFileOptions::new();
    options.marker_size(request.marker_size);
    options.histogram(true);
    options.favor(request.favor);
    match request.style {
        ConflictStyle::Merge => {
            options.style_standard(true);
        }
        ConflictStyle::Diff3 => {
            options.style_diff3(true);
        }
        ConflictStyle::Zdiff3 => {
            options.style_zdiff3(true);
        }
    }
    options
        .ancestor_label(request.base.label)
        .map_err(|error| git_err(OPERATION, error))?
        .our_label(request.ours.label)
        .map_err(|error| git_err(OPERATION, error))?
        .their_label(request.theirs.label)
        .map_err(|error| git_err(OPERATION, error))?;
    let result = git2::merge_file(&ancestor, &ours, &theirs, Some(&mut options))
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(ContentMergeResult { content: result.content().to_vec(), clean: result.is_automergeable() })
}

fn merge_file_input<'a>(
    path: &'a [u8],
    side: &ContentSide<'a>,
) -> Result<MergeFileInput<'a>, Error> {
    let mut input = MergeFileInput::new();
    if let Some(bytes) = side.bytes {
        input.content(bytes);
    }
    input.path(path).map_err(|error| git_err(OPERATION, error))?;
    Ok(input)
}

pub(crate) fn conflict_style_from_config(repo: &Repository) -> Result<ConflictStyle, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    match config.get_string(CONFLICT_STYLE_KEY) {
        Ok(value) => match value.as_str() {
            "merge" => Ok(ConflictStyle::Merge),
            "diff3" => Ok(ConflictStyle::Diff3),
            "zdiff3" => Ok(ConflictStyle::Zdiff3),
            _ => Err(Error::Validation { reason: UNKNOWN_STYLE.to_owned() }),
        },
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(ConflictStyle::Merge),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

pub(crate) fn marker_size_for(repo: &Repository, path: &[u8]) -> Result<u16, Error> {
    let native = Path::new(OsStr::from_bytes(path));
    let value = repo
        .get_attr_bytes(native, MARKER_SIZE_ATTRIBUTE, AttrCheckFlags::FILE_THEN_INDEX)
        .map_err(|error| git_err(OPERATION, error))?;
    match AttrValue::from_bytes(value) {
        AttrValue::String(text) => text
            .parse::<u16>()
            .map_err(|_| Error::Validation { reason: MARKER_SIZE_NOT_NUMERIC.to_owned() }),
        _ => Ok(DEFAULT_MARKER_SIZE),
    }
}

pub(super) fn blob_bytes(repo: &Repository, oid: Oid) -> Result<Vec<u8>, Error> {
    repo.find_blob(oid)
        .map(|blob| blob.content().to_vec())
        .map_err(|error| git_err(OPERATION, error))
}

pub(super) fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(PROBE_LEN).any(|&byte| byte == 0)
}
