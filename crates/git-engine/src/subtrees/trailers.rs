use shared_errors::{Error, SubtreeTrailerRejection};

const DIR_TRAILER_PREFIX: &str = "git-subtree-dir:";
const SPLIT_TRAILER_PREFIX: &str = "git-subtree-split:";
const MAINLINE_TRAILER_PREFIX: &str = "git-subtree-mainline:";
const PATH_SEPARATOR: char = '/';
const CURRENT_COMPONENT: &str = ".";
const PARENT_COMPONENT: &str = "..";

pub(super) struct SubtreeTrailers {
    pub(super) prefix: String,
    pub(super) split_commit: Option<String>,
    pub(super) mainline_commit: Option<String>,
}

pub(super) fn parse_subtree_trailers(
    commit_oid: &str,
    message: &str,
) -> Result<Option<SubtreeTrailers>, Error> {
    let mut dir_value: Option<&str> = None;
    let mut split_value: Option<&str> = None;
    let mut mainline_value: Option<&str> = None;
    for line in message.lines() {
        let trimmed = line.trim();
        if let Some(value) = trimmed.strip_prefix(DIR_TRAILER_PREFIX) {
            dir_value = Some(value.trim());
        } else if let Some(value) = trimmed.strip_prefix(SPLIT_TRAILER_PREFIX) {
            split_value = Some(value.trim());
        } else if let Some(value) = trimmed.strip_prefix(MAINLINE_TRAILER_PREFIX) {
            mainline_value = Some(value.trim());
        }
    }
    let Some(dir_value) = dir_value else {
        return Ok(None);
    };
    let prefix = validate_prefix(commit_oid, dir_value)?;
    let split_commit =
        validate_oid(commit_oid, split_value, SubtreeTrailerRejection::SplitCommitInvalid)?;
    let mainline_commit =
        validate_oid(commit_oid, mainline_value, SubtreeTrailerRejection::MainlineCommitInvalid)?;
    Ok(Some(SubtreeTrailers { prefix, split_commit, mainline_commit }))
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
