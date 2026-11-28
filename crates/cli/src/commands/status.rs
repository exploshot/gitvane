use crate::data_dir;
use crate::quote::push_quoted;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::{PathDisplay, Target};
use crate::views;
use serde::Serialize;
use shared_types::profile_writer::ProfileWriterState;
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};
use store::engine::MetricsSnapshot;
use workspace_runtime::profile_writer::derive_profile_writer_state;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "status";
const RENAME_ARROW: &str = " -> ";
const DIRECTORY_SUFFIX: &str = "/";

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
    let mut text = if short { short_text(status, &paths)? } else { views::status(status, &paths)? };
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

fn short_text(status: &RepositoryStatus, paths: &PathDisplay) -> Result<String, Failure> {
    let mut text = String::new();
    for entry in &status.entries {
        text.extend(short_columns(entry));
        text.push(' ');
        if let Some(original) = &entry.orig_path {
            push_quoted(&mut text, &directory_path(paths, original)?, true);
            text.push_str(RENAME_ARROW);
        }
        push_quoted(&mut text, &directory_path(paths, &entry.path)?, true);
        text.push('\n');
    }
    Ok(text)
}

fn directory_path(paths: &PathDisplay, path: &str) -> Result<String, Failure> {
    let mut shown = paths.path(path)?;
    if path.ends_with(DIRECTORY_SUFFIX) && !shown.ends_with(DIRECTORY_SUFFIX) {
        shown.push_str(DIRECTORY_SUFFIX);
    }
    Ok(shown)
}

fn short_columns(entry: &StatusEntry) -> [char; 2] {
    let index = match entry.worktree_status {
        WorkingTreeStatus::Untracked | WorkingTreeStatus::Ignored => entry.worktree_status,
        _ => entry.index_status,
    };
    [short_letter(index), short_letter(entry.worktree_status)]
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
