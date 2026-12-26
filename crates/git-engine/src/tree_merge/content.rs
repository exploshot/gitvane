use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{
    AttrCheckFlags, AttrValue, ErrorCode, FileFavor, MergeFileInput, MergeFileOptions, Oid,
    Repository,
};
use shared_errors::Error;

use crate::repository::git_err;
use crate::tree_switch;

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
    pub(crate) label: &'a [u8],
}

pub(crate) struct ContentMergeRequest<'a> {
    pub(crate) path: &'a [u8],
    pub(crate) base: ContentSide<'a>,
    pub(crate) ours: ContentSide<'a>,
    pub(crate) theirs: ContentSide<'a>,
    pub(crate) style: ConflictStyle,
    pub(crate) marker_size: u16,
    pub(crate) favor: FileFavor,
    pub(crate) diff_algorithm: crate::merge_options::DiffAlgorithm,
    pub(crate) whitespace: crate::merge_options::WhitespaceMode,
}

pub(crate) struct ContentMergeResult {
    pub(crate) content: Vec<u8>,
    pub(crate) clean: bool,
}

pub(crate) fn merge_blob_content(
    request: &ContentMergeRequest<'_>,
) -> Result<ContentMergeResult, Error> {
    if request.whitespace == crate::merge_options::WhitespaceMode::IgnoreCrAtEol
        && let Some(result) = merge_ignoring_cr_at_eol(request)?
    {
        return Ok(result);
    }
    merge_file_direct(request, request.whitespace)
}

fn merge_file_direct(
    request: &ContentMergeRequest<'_>,
    whitespace: crate::merge_options::WhitespaceMode,
) -> Result<ContentMergeResult, Error> {
    let ancestor = merge_file_input(request.path, &request.base)?;
    let ours = merge_file_input(request.path, &request.ours)?;
    let theirs = merge_file_input(request.path, &request.theirs)?;
    let mut options = MergeFileOptions::new();
    options.marker_size(request.marker_size);
    match request.diff_algorithm {
        crate::merge_options::DiffAlgorithm::Myers => {}
        crate::merge_options::DiffAlgorithm::Minimal => {
            options.minimal(true);
        }
        crate::merge_options::DiffAlgorithm::Patience => {
            options.patience(true);
        }
        crate::merge_options::DiffAlgorithm::Histogram => {
            options.histogram(true);
        }
    }
    match whitespace {
        crate::merge_options::WhitespaceMode::Normal => {}
        crate::merge_options::WhitespaceMode::IgnoreChange => {
            options.ignore_whitespace_change(true);
        }
        crate::merge_options::WhitespaceMode::IgnoreAll => {
            options.ignore_whitespace(true);
        }
        crate::merge_options::WhitespaceMode::IgnoreAtEol
        | crate::merge_options::WhitespaceMode::IgnoreCrAtEol => {
            options.ignore_whitespace_eol(true);
        }
    }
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

fn strip_cr(line: &[u8]) -> Vec<u8> {
    match line.len() {
        length if length >= 2 && line[length - 2] == b'\r' && line[length - 1] == b'\n' => {
            let mut out = Vec::with_capacity(length - 1);
            out.extend_from_slice(&line[..length - 2]);
            out.push(b'\n');
            out
        }
        _ => line.to_vec(),
    }
}

fn split_lines_with_terminators(bytes: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        if byte == b'\n' {
            lines.push(&bytes[start..=index]);
            start = index + 1;
        }
    }
    if start < bytes.len() {
        lines.push(&bytes[start..]);
    }
    lines
}

fn normalize_cr_at_eol(bytes: &[u8]) -> Vec<u8> {
    split_lines_with_terminators(bytes).into_iter().flat_map(strip_cr).collect()
}

// NGG-4248: byte-exact only when ancestor/ours/theirs keep the same line
// count (no insertion or deletion alongside the CR change); otherwise falls
// back to the broader (space-and-CR) libgit2 EOL comparator below.
fn reconstruct_cr_preserved(
    normalized_result: &[u8],
    ancestor_original: &[u8],
    ours_original: &[u8],
    theirs_original: &[u8],
) -> Option<Vec<u8>> {
    let ancestor_lines = split_lines_with_terminators(ancestor_original);
    let ours_lines = split_lines_with_terminators(ours_original);
    let theirs_lines = split_lines_with_terminators(theirs_original);
    let result_lines = split_lines_with_terminators(normalized_result);
    if ancestor_lines.len() != ours_lines.len()
        || ancestor_lines.len() != theirs_lines.len()
        || ancestor_lines.len() != result_lines.len()
    {
        return None;
    }
    let ancestor_normalized: Vec<Vec<u8>> = ancestor_lines.iter().copied().map(strip_cr).collect();
    let ours_normalized: Vec<Vec<u8>> = ours_lines.iter().copied().map(strip_cr).collect();
    let theirs_normalized: Vec<Vec<u8>> = theirs_lines.iter().copied().map(strip_cr).collect();
    let mut rebuilt = Vec::with_capacity(normalized_result.len());
    for (index, result_line) in result_lines.iter().enumerate() {
        if *result_line == ancestor_normalized[index].as_slice() {
            rebuilt.extend_from_slice(ancestor_lines[index]);
        } else if *result_line == ours_normalized[index].as_slice() {
            rebuilt.extend_from_slice(ours_lines[index]);
        } else if *result_line == theirs_normalized[index].as_slice() {
            rebuilt.extend_from_slice(theirs_lines[index]);
        } else {
            rebuilt.extend_from_slice(result_line);
        }
    }
    Some(rebuilt)
}

fn merge_ignoring_cr_at_eol(
    request: &ContentMergeRequest<'_>,
) -> Result<Option<ContentMergeResult>, Error> {
    let strict = merge_file_direct(request, crate::merge_options::WhitespaceMode::Normal)?;
    if strict.clean {
        return Ok(Some(strict));
    }
    let (Some(ours_original), Some(theirs_original)) = (request.ours.bytes, request.theirs.bytes)
    else {
        return Ok(None);
    };
    let normalized_base = request.base.bytes.map(normalize_cr_at_eol);
    let normalized_ours = normalize_cr_at_eol(ours_original);
    let normalized_theirs = normalize_cr_at_eol(theirs_original);
    let normalized_request = ContentMergeRequest {
        path: request.path,
        base: ContentSide { bytes: normalized_base.as_deref(), label: request.base.label },
        ours: ContentSide { bytes: Some(&normalized_ours), label: request.ours.label },
        theirs: ContentSide { bytes: Some(&normalized_theirs), label: request.theirs.label },
        style: request.style,
        marker_size: request.marker_size,
        favor: request.favor,
        diff_algorithm: request.diff_algorithm,
        whitespace: crate::merge_options::WhitespaceMode::Normal,
    };
    let normalized =
        merge_file_direct(&normalized_request, crate::merge_options::WhitespaceMode::Normal)?;
    if !normalized.clean {
        return Ok(None);
    }
    let Some(ancestor_original) = request.base.bytes else {
        return Ok(None);
    };
    let rebuilt = reconstruct_cr_preserved(
        &normalized.content,
        ancestor_original,
        ours_original,
        theirs_original,
    );
    Ok(rebuilt.map(|content| ContentMergeResult { content, clean: true }))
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
    match repo.find_blob(oid) {
        Ok(blob) => Ok(blob.content().to_vec()),
        Err(error) => Err(tree_switch::object_lookup_error(repo, oid, OPERATION, error)?),
    }
}

pub(super) fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(PROBE_LEN).any(|&byte| byte == 0)
}
