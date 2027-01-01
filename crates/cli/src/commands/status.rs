use crate::data_dir;
use crate::quote::{display_names, push_path};
use crate::reply::{Failure, Output, expect_read};
use crate::target::{PathDisplay, Target};
use crate::views;
use serde::Serialize;
use shared_types::profile_writer::ProfileWriterState;
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};
use std::collections::BTreeMap;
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
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    display_names: BTreeMap<&'a str, String>,
    profile_writer: ProfileWriterState,
    #[serde(skip_serializing_if = "Option::is_none")]
    engine_metrics: Option<MetricsSnapshot>,
}

pub async fn run(target: &Target, short: bool) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::RefreshedStatus {}).await?;
    expect_read!(&result, Status(status), COMMAND);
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
    let display_names = display_names(
        status.entries.iter().flat_map(|entry| entry.orig_path.iter().chain([&entry.path])),
    );
    let report = StatusReport { result: &result, display_names, profile_writer, engine_metrics };
    Output::new(COMMAND, &report, text)
}

pub(super) fn short_text(
    status: &RepositoryStatus,
    paths: &PathDisplay,
) -> Result<String, Failure> {
    let mut text = String::new();
    for entry in &status.entries {
        text.extend(short_columns(entry));
        text.push(COLUMN_SEPARATOR);
        if let Some(original) = &entry.orig_path {
            push_path(&mut text, original, &directory_path(paths, original)?, true);
            text.push_str(views::RENAME_ARROW);
        }
        push_path(&mut text, &entry.path, &directory_path(paths, &entry.path)?, true);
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
    [index, entry.worktree_status].map(|status| match status {
        WorkingTreeStatus::Unmodified => UNMODIFIED_COLUMN,
        _ => views::letter(status),
    })
}

fn engine_metrics() -> Result<Option<MetricsSnapshot>, Failure> {
    Ok(store::cache_engine_metrics(&data_dir::app_data_dir()?)?)
}
