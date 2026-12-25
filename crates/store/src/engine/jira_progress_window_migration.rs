use shared_errors::Error;

use super::{
    registry::JIRA_PROGRESS,
    table::{EngineTable, append_to_values},
};
use crate::error::store_err;
use crate::jira_triage::IssueWindow;

pub(super) fn append_default_jira_progress_window(
    table: &mut EngineTable<'_>,
) -> Result<(), Error> {
    let window = postcard::to_allocvec(&IssueWindow::default())
        .map_err(store_err("encode", JIRA_PROGRESS.name()))?;
    append_to_values(table, &JIRA_PROGRESS, &window)
}
