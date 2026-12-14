use shared_errors::Error;

use super::{
    keyspace::{split_record, stored_record},
    registry::JIRA_PROGRESS,
    table::{EngineTable, rewrite_keyspace},
};
use crate::error::{store_err, store_failure};
use crate::jira_triage::IssueWindow;

const LEGACY_VALUE_FORMAT: u8 = 1;

pub(super) fn append_default_jira_progress_window(
    table: &mut EngineTable<'_>,
) -> Result<(), Error> {
    let window = postcard::to_allocvec(&IssueWindow::default())
        .map_err(store_err("encode", JIRA_PROGRESS.name()))?;
    rewrite_keyspace(table, &JIRA_PROGRESS, |stored| upgraded_record(stored, &window))
}

fn upgraded_record(stored: &[u8], window: &[u8]) -> Result<Vec<u8>, Error> {
    let (version, value) = split_record(stored, JIRA_PROGRESS.name())?;
    let (format, payload) = value.split_first().ok_or_else(|| {
        store_failure("migrate", JIRA_PROGRESS.name(), "value format byte missing")
    })?;
    if *format != LEGACY_VALUE_FORMAT {
        return Err(Error::Migration {
            version_found: u32::from(*format),
            version_expected: u32::from(LEGACY_VALUE_FORMAT),
        });
    }
    let upgraded = stored_record(version, &[&[*format], payload, window].concat());
    JIRA_PROGRESS.decode_record(&upgraded)?;
    Ok(upgraded)
}
