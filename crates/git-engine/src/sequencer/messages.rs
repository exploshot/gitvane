use git2::Commit;
use shared_errors::Error;

use crate::repository::git_err;

const OPERATION: &str = "sequencer_message";

const REVERT_OPEN: &str = "Revert \"";
const REAPPLY_OPEN: &str = "Reapply \"";
const QUOTE_CLOSE: &str = "\"";
const REVERTS_PREFIX: &str = "This reverts commit ";
const REVERSING_PREFIX: &str = ",\nreversing\nchanges made to ";
const SHORT_LEN: usize = 7;

pub(crate) fn short_oid(oid: git2::Oid) -> String {
    oid.to_string().chars().take(SHORT_LEN).collect()
}

fn subject_line(commit: &Commit<'_>) -> Result<String, Error> {
    Ok(match commit.summary().map_err(|error| git_err(OPERATION, error))? {
        Some(summary) => summary.to_owned(),
        None => String::new(),
    })
}

pub(super) fn commit_label(commit: &Commit<'_>) -> Result<String, Error> {
    Ok(format!("{} ({})", short_oid(commit.id()), subject_line(commit)?))
}

pub(super) fn parent_label(commit: &Commit<'_>) -> Result<String, Error> {
    Ok(format!("parent of {}", commit_label(commit)?))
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
    let mut body = format!("{new_subject}\n\n{REVERTS_PREFIX}{}.", commit.id());
    if let Some(parent) = mainline_parent {
        body.push_str(REVERSING_PREFIX);
        body.push_str(&parent.id().to_string());
        body.push('.');
    }
    body.push('\n');
    Ok(body.into_bytes())
}
