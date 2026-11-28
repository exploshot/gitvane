use crate::data_dir;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::{PathDisplay, Target};
use crate::views;
use serde::Serialize;
use shared_types::profile_writer::ProfileWriterState;
use shared_types::{MergeConflict, RepositoryStatus, StatusEntry, WorkingTreeStatus};
use store::engine::MetricsSnapshot;
use workspace_runtime::profile_writer::derive_profile_writer_state;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "status";
const RENAME_ARROW: &str = " -> ";
const C_ESCAPES: [(u8, char); 7] =
    [(7, 'a'), (8, 'b'), (9, 't'), (10, 'n'), (11, 'v'), (12, 'f'), (13, 'r')];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusReport<'a> {
    #[serde(flatten)]
    result: &'a ReadResult,
    profile_writer: ProfileWriterState,
    #[serde(skip_serializing_if = "Option::is_none")]
    engine_metrics: Option<MetricsSnapshot>,
}

pub async fn run(target: &Target, short: bool) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Status {}).await?;
    let ReadResult::Status(status) = &result else {
        return Err(result_mismatch(COMMAND));
    };
    let profile_writer = derive_profile_writer_state(target.daemon_runtime()).await;
    let engine_metrics = engine_metrics()?;
    let paths = target.path_display()?;
    let mut text = if short {
        short_text(target, status, &paths).await?
    } else {
        views::status(status, &paths)?
    };
    if !short {
        if let Some(line) = views::profile_writer(profile_writer) {
            text.push_str(&line);
        }
        if let Some(metrics) = &engine_metrics {
            text.push_str(&views::engine_metrics(metrics));
        }
    }
    Output::new(COMMAND, &StatusReport { result: &result, profile_writer, engine_metrics }, text)
}

async fn short_text(
    target: &Target,
    status: &RepositoryStatus,
    paths: &PathDisplay,
) -> Result<String, Failure> {
    let conflicts = if status.entries.iter().any(is_conflicted) {
        target.read(ReadOperation::MergeConflicts {}).await?.into_get_merge_conflicts()?
    } else {
        Vec::new()
    };
    let mut text = String::new();
    for entry in &status.entries {
        text.push_str(&short_columns(entry, &conflicts)?);
        text.push(' ');
        if let Some(original) = &entry.orig_path {
            push_status_path(&mut text, &paths.path(original)?);
            text.push_str(RENAME_ARROW);
        }
        push_status_path(&mut text, &paths.path(&entry.path)?);
        text.push('\n');
    }
    Ok(text)
}

fn is_conflicted(entry: &StatusEntry) -> bool {
    matches!(entry.index_status, WorkingTreeStatus::Conflicted)
        || matches!(entry.worktree_status, WorkingTreeStatus::Conflicted)
}

fn short_columns(entry: &StatusEntry, conflicts: &[MergeConflict]) -> Result<String, Failure> {
    if is_conflicted(entry) {
        let conflict = conflicts
            .iter()
            .find(|conflict| conflict.path == entry.path)
            .ok_or_else(|| result_mismatch(COMMAND))?;
        return conflict_columns(conflict).map(str::to_owned);
    }
    let index = match entry.worktree_status {
        WorkingTreeStatus::Untracked | WorkingTreeStatus::Ignored => entry.worktree_status,
        _ => entry.index_status,
    };
    Ok([short_letter(index), short_letter(entry.worktree_status)].iter().collect())
}

fn conflict_columns(conflict: &MergeConflict) -> Result<&'static str, Failure> {
    match (conflict.ancestor.is_some(), conflict.ours.is_some(), conflict.theirs.is_some()) {
        (true, true, true) => Ok("UU"),
        (true, true, false) => Ok("UD"),
        (true, false, true) => Ok("DU"),
        (true, false, false) => Ok("DD"),
        (false, true, true) => Ok("AA"),
        (false, true, false) => Ok("AU"),
        (false, false, true) => Ok("UA"),
        (false, false, false) => Err(result_mismatch(COMMAND)),
    }
}

fn short_letter(status: WorkingTreeStatus) -> char {
    match status {
        WorkingTreeStatus::Unmodified => ' ',
        WorkingTreeStatus::Modified => 'M',
        WorkingTreeStatus::TypeChanged => 'T',
        WorkingTreeStatus::Added => 'A',
        WorkingTreeStatus::Deleted => 'D',
        WorkingTreeStatus::Renamed => 'R',
        WorkingTreeStatus::Copied => 'C',
        WorkingTreeStatus::Untracked => '?',
        WorkingTreeStatus::Ignored => '!',
        WorkingTreeStatus::Conflicted => 'U',
    }
}

fn push_status_path(text: &mut String, path: &str) {
    let start = text.len();
    for byte in path.bytes() {
        if let Some((_, escape)) = C_ESCAPES.iter().find(|(raw, _)| *raw == byte) {
            text.extend(['\\', *escape]);
        } else {
            match byte {
                b'"' | b'\\' => text.extend(['\\', char::from(byte)]),
                b' '..=b'~' => text.push(char::from(byte)),
                _ => text.push_str(&format!("\\{byte:03o}")),
            }
        }
    }
    if path.contains(' ') || text[start..] != *path {
        text.insert(start, '"');
        text.push('"');
    }
}

fn engine_metrics() -> Result<Option<MetricsSnapshot>, Failure> {
    let data_dir = data_dir::app_data_dir()?;
    if !store::cache_engine_path(&data_dir).is_file() {
        return Ok(None);
    }
    Ok(MetricsSnapshot::aggregate(
        &store::cache_engine_peer_metrics(&data_dir)?
            .iter()
            .map(|peer| peer.metrics)
            .collect::<Vec<_>>(),
    ))
}
