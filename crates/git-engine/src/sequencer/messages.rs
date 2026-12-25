use git2::Commit;

const REVERT_OPEN: &str = "Revert \"";
const REAPPLY_OPEN: &str = "Reapply \"";
const QUOTE_CLOSE: &str = "\"";
const REVERTS_PREFIX: &str = "This reverts commit ";
const REVERSING_PREFIX: &str = ",\nreversing\nchanges made to ";
const SHORT_LEN: usize = 7;

pub(crate) fn short_oid(oid: git2::Oid) -> String {
    oid.to_string().chars().take(SHORT_LEN).collect()
}

fn subject_line(commit: &Commit<'_>) -> String {
    match commit.summary() {
        Some(summary) => summary.to_owned(),
        None => String::new(),
    }
}

fn commit_reference(commit: &Commit<'_>) -> String {
    format!("{} ({})", short_oid(commit.id()), subject_line(commit))
}

pub(crate) fn pick_base_label(parent: &Commit<'_>) -> String {
    format!("parent of {}", commit_reference(parent))
}

pub(crate) fn pick_theirs_label(commit: &Commit<'_>) -> String {
    commit_reference(commit)
}

pub(crate) fn revert_base_label(commit: &Commit<'_>) -> String {
    commit_reference(commit)
}

pub(crate) fn revert_theirs_label(parent: &Commit<'_>) -> String {
    format!("parent of {}", commit_reference(parent))
}

pub(crate) fn pick_todo_line(commit: &Commit<'_>) -> String {
    format!("pick {} {}\n", commit.id(), subject_line(commit))
}

pub(crate) fn revert_todo_line(commit: &Commit<'_>) -> String {
    format!("revert {} {}\n", commit.id(), subject_line(commit))
}

pub(crate) fn revert_message(commit: &Commit<'_>, mainline_parent: Option<&Commit<'_>>) -> Vec<u8> {
    let subject = subject_line(commit);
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
    body.into_bytes()
}
