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
const DIRECTORY_SUFFIX: &str = "/";
const CURRENT_DIRECTORY: &str = "./";
const UNMODIFIED_COLUMN: &str = " ";
const COLUMN_SEPARATOR: char = ' ';
const LINE_END: char = '\n';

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
        text.push(COLUMN_SEPARATOR);
        if let Some(original) = &entry.orig_path {
            push_quoted(&mut text, &directory_path(paths, original)?, true);
            text.push_str(views::RENAME_ARROW);
        }
        push_quoted(&mut text, &directory_path(paths, &entry.path)?, true);
        text.push(LINE_END);
    }
    Ok(text)
}

fn directory_path(paths: &PathDisplay, path: &str) -> Result<String, Failure> {
    let shown = paths.path(path)?;
    if !path.ends_with(DIRECTORY_SUFFIX) || shown.ends_with(DIRECTORY_SUFFIX) {
        return Ok(shown);
    }
    if shown.is_empty() {
        return Ok(CURRENT_DIRECTORY.to_owned());
    }
    Ok(format!("{shown}{DIRECTORY_SUFFIX}"))
}

fn short_columns(entry: &StatusEntry) -> [&'static str; 2] {
    let index = match entry.worktree_status {
        WorkingTreeStatus::Untracked | WorkingTreeStatus::Ignored => entry.worktree_status,
        _ => entry.index_status,
    };
    [short_letter(index), short_letter(entry.worktree_status)]
}

fn short_letter(status: WorkingTreeStatus) -> &'static str {
    match status {
        WorkingTreeStatus::Unmodified => UNMODIFIED_COLUMN,
        _ => views::letter(status),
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
