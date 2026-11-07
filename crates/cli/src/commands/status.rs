use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use serde::Serialize;
use shared_types::profile_writer::ProfileWriterState;
use workspace_runtime::profile_writer::derive_profile_writer_state;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "status";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusReport<'a> {
    #[serde(flatten)]
    result: &'a ReadResult,
    profile_writer: ProfileWriterState,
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
    Output::new(COMMAND, &StatusReport { result: &result, profile_writer }, text)
}
