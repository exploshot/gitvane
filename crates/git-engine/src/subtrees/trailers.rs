use shared_errors::{Error, SubtreeTrailerRejection};

use crate::submodules::gitmodules::sanitized_url;

const DIR_TRAILER_PREFIX: &[u8] = b"git-subtree-dir:";
const SPLIT_TRAILER_PREFIX: &[u8] = b"git-subtree-split:";
const MAINLINE_TRAILER_PREFIX: &[u8] = b"git-subtree-mainline:";
// see NGG-193: GitVane extension trailer, not part of upstream git-subtree.
const REMOTE_TRAILER_PREFIX: &[u8] = b"git-subtree-remote:";
const PATH_SEPARATOR: char = '/';
const CURRENT_COMPONENT: &str = ".";
const PARENT_COMPONENT: &str = "..";

pub(super) struct SubtreeTrailers {
    pub(super) prefix: String,
    pub(super) split_commit: Option<String>,
    pub(super) mainline_commit: Option<String>,
    pub(super) remote_hint: Option<String>,
}

pub(super) struct SubtreeSplitClaim {
    pub(super) prefix: String,
    pub(super) split_commit: Option<String>,
}

struct RawTrailers<'message> {
    dir: Option<&'message [u8]>,
    split: Option<String>,
    mainline: Option<String>,
    remote: Option<&'message [u8]>,
}

// see NGG-193: trailer keys are ASCII by construction, so the line/key
// scan stays byte-wise; only matched values go through lossy decoding.
fn scan_trailers(message: &[u8]) -> RawTrailers<'_> {
    let mut raw = RawTrailers { dir: None, split: None, mainline: None, remote: None };
    for line in message.split(|byte| *byte == b'\n') {
        let trimmed = line.trim_ascii();
        if let Some(value) = trimmed.strip_prefix(DIR_TRAILER_PREFIX) {
            raw.dir = Some(value.trim_ascii());
        } else if let Some(value) = trimmed.strip_prefix(SPLIT_TRAILER_PREFIX) {
            raw.split = Some(decode_trailer_value(value));
        } else if let Some(value) = trimmed.strip_prefix(MAINLINE_TRAILER_PREFIX) {
            raw.mainline = Some(decode_trailer_value(value));
        } else if let Some(value) = trimmed.strip_prefix(REMOTE_TRAILER_PREFIX) {
            raw.remote = Some(value.trim_ascii());
        }
    }
    raw
}

fn validated_dir_and_split(
    commit_oid: &str,
    raw: &RawTrailers<'_>,
) -> Result<Option<SubtreeSplitClaim>, Error> {
    let Some(dir_bytes) = raw.dir else {
        return Ok(None);
    };
    let dir_value = std::str::from_utf8(dir_bytes)
        .map_err(|_| malformed(commit_oid, SubtreeTrailerRejection::DirNotUtf8))?;
    let prefix = validate_prefix(commit_oid, dir_value)?;
    let split_commit = validate_oid(
        commit_oid,
        raw.split.as_deref(),
        SubtreeTrailerRejection::SplitCommitInvalid,
    )?;
    Ok(Some(SubtreeSplitClaim { prefix, split_commit }))
}

pub(super) fn parse_subtree_split_claim(
    commit_oid: &str,
    message: &[u8],
) -> Result<Option<SubtreeSplitClaim>, Error> {
    validated_dir_and_split(commit_oid, &scan_trailers(message))
}

pub(super) fn parse_subtree_trailers(
    commit_oid: &str,
    message: &[u8],
) -> Result<Option<SubtreeTrailers>, Error> {
    let raw = scan_trailers(message);
    let Some(SubtreeSplitClaim { prefix, split_commit }) =
        validated_dir_and_split(commit_oid, &raw)?
    else {
        return Ok(None);
    };
    let mainline_commit = validate_oid(
        commit_oid,
        raw.mainline.as_deref(),
        SubtreeTrailerRejection::MainlineCommitInvalid,
    )?;
    let remote_hint = validate_remote_hint(commit_oid, raw.remote)?;
    Ok(Some(SubtreeTrailers { prefix, split_commit, mainline_commit, remote_hint }))
}

fn validate_remote_hint(commit_oid: &str, value: Option<&[u8]>) -> Result<Option<String>, Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_empty() {
        return Ok(None);
    }
    let text = std::str::from_utf8(value)
        .map_err(|_| malformed(commit_oid, SubtreeTrailerRejection::RemoteInvalid))?;
    match sanitized_url(text) {
        Ok(url) => Ok(Some(url.display)),
        Err(_) => Err(malformed(commit_oid, SubtreeTrailerRejection::RemoteInvalid)),
    }
}

fn decode_trailer_value(value: &[u8]) -> String {
    String::from_utf8_lossy(value.trim_ascii()).into_owned()
}

fn validate_prefix(commit_oid: &str, value: &str) -> Result<String, Error> {
    if value.is_empty() {
        return Err(malformed(commit_oid, SubtreeTrailerRejection::PrefixEmpty));
    }
    if value.starts_with(PATH_SEPARATOR) {
        return Err(malformed(commit_oid, SubtreeTrailerRejection::PrefixAbsolute));
    }
    for component in value.split(PATH_SEPARATOR) {
        if component.is_empty() || component == CURRENT_COMPONENT || component == PARENT_COMPONENT {
            return Err(malformed(commit_oid, SubtreeTrailerRejection::PrefixEscapesRoot));
        }
    }
    Ok(value.to_string())
}

fn validate_oid(
    commit_oid: &str,
    value: Option<&str>,
    rejection: SubtreeTrailerRejection,
) -> Result<Option<String>, Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_empty() {
        return Ok(None);
    }
    match crate::validation::parse_oid(value) {
        Ok(oid) => Ok(Some(oid.to_string())),
        Err(_) => Err(malformed(commit_oid, rejection)),
    }
}

fn malformed(commit_oid: &str, reason: SubtreeTrailerRejection) -> Error {
    Error::SubtreeTrailerMalformed { commit_oid: commit_oid.to_string(), reason }
}
