use crate::data_dir;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use serde::Serialize;
use shared_types::profile_writer::ProfileWriterState;
use store::engine::MetricsSnapshot;
use workspace_runtime::profile_writer::derive_profile_writer_state;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "status";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusReport<'a> {
    #[serde(flatten)]
    result: &'a ReadResult,
    profile_writer: ProfileWriterState,
    #[serde(skip_serializing_if = "Option::is_none")]
    engine_metrics: Option<MetricsSnapshot>,
}

pub async fn run(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Status {}).await?;
    let ReadResult::Status(status) = &result else {
        return Err(result_mismatch(COMMAND));
    };
    let profile_writer = derive_profile_writer_state(target.daemon_runtime()).await;
    let mut text = views::status(status, &target.path_display()?)?;
    if let Some(line) = views::profile_writer(profile_writer) {
        text.push_str(&line);
    }
    let engine_metrics = engine_metrics()?;
    if let Some(metrics) = &engine_metrics {
        text.push_str(&views::engine_metrics(metrics));
    }
    Output::new(COMMAND, &StatusReport { result: &result, profile_writer, engine_metrics }, text)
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
