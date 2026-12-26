use git2::{Commit, ErrorCode, Repository};
use shared_errors::Error;

use crate::{commit_writer::RawIdentity, repository::git_err};

const OPERATION: &str = "sequencer_messages";
const REVERT_OPEN: &str = "Revert \"";
const REAPPLY_OPEN: &str = "Reapply \"";
const QUOTE_CLOSE: &str = "\"";
const REVERTS_PREFIX: &str = "This reverts commit ";
const REVERSING_PREFIX: &str = ", reversing\nchanges made to ";
const SHORT_LEN: usize = 7;
const UNDECLARED_ENCODING: &str = "latin1";
const ENCODING_KEY: &str = "i18n.commitEncoding";
const ENCODING_MISMATCH: &str = "commit message does not fit i18n.commitEncoding";

pub(crate) fn short_oid(oid: git2::Oid) -> String {
    oid.to_string().chars().take(SHORT_LEN).collect()
}

pub(super) fn abbreviated(commit: &Commit<'_>) -> Result<String, Error> {
    let short = commit.as_object().short_id().map_err(|error| git_err(OPERATION, error))?;
    short.as_str().map(str::to_owned).map_err(|error| git_err(OPERATION, error))
}

pub(super) fn subject_line(commit: &Commit<'_>) -> Result<String, Error> {
    let decoded = decoded_message(commit)?;
    Ok(String::from_utf8_lossy(&crate::commit_message::reflog_subject(&decoded)).into_owned())
}

pub(super) fn commit_label(repo: &Repository, commit: &Commit<'_>) -> Result<Vec<u8>, Error> {
    let label = format!("{} ({})", abbreviated(commit)?, subject_line(commit)?);
    encode_for_commit(repo, label.into_bytes())
}

pub(super) fn parent_label(repo: &Repository, commit: &Commit<'_>) -> Result<Vec<u8>, Error> {
    Ok([b"parent of ".as_slice(), commit_label(repo, commit)?.as_slice()].concat())
}

pub(crate) fn pick_todo_line(commit: &Commit<'_>) -> Result<String, Error> {
    Ok(format!("pick {} {}\n", commit.id(), subject_line(commit)?))
}

pub(crate) fn revert_message(
    commit: &Commit<'_>,
    mainline_parent: Option<&Commit<'_>>,
) -> Result<Vec<u8>, Error> {
    let subject = subject_line(commit)?;
    let reapplying = subject
        .strip_prefix(REVERT_OPEN)
        .and_then(|rest| rest.strip_suffix(QUOTE_CLOSE))
        .map(str::to_owned);
    let new_subject = match reapplying {
        Some(inner) => format!("{REAPPLY_OPEN}{inner}{QUOTE_CLOSE}"),
        None => format!("{REVERT_OPEN}{subject}{QUOTE_CLOSE}"),
    };
    let mut body = format!("{new_subject}\n\n{REVERTS_PREFIX}{}", commit.id());
    match mainline_parent {
        Some(parent) => {
            body.push_str(REVERSING_PREFIX);
            body.push_str(&parent.id().to_string());
            body.push('.');
        }
        None => body.push('.'),
    }
    body.push('\n');
    Ok(body.into_bytes())
}

pub(super) fn target_commit_encoding(repo: &Repository) -> Result<Option<String>, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let label = match config.get_string(ENCODING_KEY) {
        Ok(value) => Some(value),
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    Ok(label.filter(|label| {
        !label.eq_ignore_ascii_case("utf-8") && !label.eq_ignore_ascii_case("utf8")
    }))
}

pub(super) fn encode_for_commit(repo: &Repository, decoded: Vec<u8>) -> Result<Vec<u8>, Error> {
    match target_commit_encoding(repo)? {
        Some(label) => crate::worktree_encoding::encode(&label, &decoded).ok_or_else(|| {
            Error::Git { operation: OPERATION, detail: ENCODING_MISMATCH.to_owned() }
        }),
        None => Ok(decoded),
    }
}

// NGG-4248: git reads undeclared bytes that are not UTF-8 as Latin-1.
fn decoded(bytes: &[u8], encoding: Option<&str>) -> Vec<u8> {
    let encoding = match encoding {
        None if std::str::from_utf8(bytes).is_err() => Some(UNDECLARED_ENCODING),
        declared => declared,
    };
    crate::log_text::decode_bytes(bytes, encoding).into_owned().into_bytes()
}

pub(super) fn decoded_message(commit: &Commit<'_>) -> Result<Vec<u8>, Error> {
    let encoding = commit.message_encoding().map_err(|error| git_err(OPERATION, error))?;
    Ok(decoded(commit.message_bytes(), encoding))
}

pub(crate) fn replay_author(repo: &Repository, commit: &Commit<'_>) -> Result<RawIdentity, Error> {
    let encoding = commit.message_encoding().map_err(|error| git_err(OPERATION, error))?;
    let mut author = RawIdentity::from_signature(&commit.author());
    author.name = encode_for_commit(repo, decoded(&author.name, encoding))?;
    author.email = encode_for_commit(repo, decoded(&author.email, encoding))?;
    Ok(author)
}
