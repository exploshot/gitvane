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

// see NGG-193: trailer keys are ASCII by construction, so the line/key
// scan stays byte-wise; only matched values go through lossy decoding.
pub(super) fn parse_subtree_trailers(
    commit_oid: &str,
    message: &[u8],
) -> Result<Option<SubtreeTrailers>, Error> {
    let mut dir_bytes: Option<&[u8]> = None;
    let mut split_value: Option<String> = None;
    let mut mainline_value: Option<String> = None;
    let mut remote_bytes: Option<&[u8]> = None;
    for line in message.split(|byte| *byte == b'\n') {
        let trimmed = line.trim_ascii();
        if let Some(value) = trimmed.strip_prefix(DIR_TRAILER_PREFIX) {
            dir_bytes = Some(value.trim_ascii());
        } else if let Some(value) = trimmed.strip_prefix(SPLIT_TRAILER_PREFIX) {
            split_value = Some(decode_trailer_value(value));
        } else if let Some(value) = trimmed.strip_prefix(MAINLINE_TRAILER_PREFIX) {
            mainline_value = Some(decode_trailer_value(value));
        } else if let Some(value) = trimmed.strip_prefix(REMOTE_TRAILER_PREFIX) {
            remote_bytes = Some(value.trim_ascii());
        }
    }
    let Some(dir_bytes) = dir_bytes else {
        return Ok(None);
    };
    let dir_value = std::str::from_utf8(dir_bytes)
        .map_err(|_| malformed(commit_oid, SubtreeTrailerRejection::DirNotUtf8))?;
    let prefix = validate_prefix(commit_oid, dir_value)?;
    let split_commit = validate_oid(
        commit_oid,
        split_value.as_deref(),
        SubtreeTrailerRejection::SplitCommitInvalid,
    )?;
    let mainline_commit = validate_oid(
        commit_oid,
        mainline_value.as_deref(),
        SubtreeTrailerRejection::MainlineCommitInvalid,
    )?;
    let remote_hint = validate_remote_hint(commit_oid, remote_bytes)?;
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
    match git2::Oid::from_str(value) {
        Ok(oid) => Ok(Some(oid.to_string())),
        Err(_) => Err(malformed(commit_oid, rejection)),
    }
}

fn malformed(commit_oid: &str, reason: SubtreeTrailerRejection) -> Error {
    Error::SubtreeTrailerMalformed { commit_oid: commit_oid.to_string(), reason }
}
