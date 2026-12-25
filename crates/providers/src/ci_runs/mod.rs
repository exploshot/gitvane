mod forgejo;
mod github;
mod gitlab;

use serde_json::Value;
use shared_errors::Result;
use shared_types::ci_runs::{CI_RUN_PAGE_SIZE, CI_WORKFLOW_LIMIT, CiRunState};

use crate::contract::dto::WriteOutcome;
use crate::contract::time::Timestamp;
use crate::github::map_write;
use crate::wire;

const MAX_JOB_PAGES: usize = 5;
const JOB_PAGE_SIZE: u64 = 100;
const PAGE_PARAMETER: &str = "page";
const PER_PAGE_PARAMETER: &str = "per_page";
const WORKFLOW_SUFFIXES: [&str; 2] = [".yml", ".yaml"];
const FILE_FIELD: &str = "workflow file";
const RUN_ID_FIELD: &str = "run_id";
const PAGE_FIELD: &str = "page";
const JOB_PAGE_FIELD: &str = "run jobs page limit";
const WORKFLOW_LIMIT_FIELD: &str = "workflow count";

fn run_id(raw: &str) -> Result<String> {
    wire::positive_number_field(raw, RUN_ID_FIELD)
}

fn file_name(raw: &str) -> Result<String> {
    let path = wire::repository_relative_path(raw, FILE_FIELD)?;
    let named = !path.contains('/') && WORKFLOW_SUFFIXES.iter().any(|end| path.ends_with(end));
    if named { Ok(path) } else { Err(wire::rejected(FILE_FIELD)) }
}

fn page_number(page: u32) -> Result<String> {
    if page == 0 { Err(wire::rejected(PAGE_FIELD)) } else { Ok(page.to_string()) }
}

fn counted_next(total: u64, page: u32) -> Option<u32> {
    let shown = u64::from(page) * CI_RUN_PAGE_SIZE as u64;
    (shown < total).then(|| page.checked_add(1)).flatten()
}

fn seconds(value: &Value, field: &str) -> Result<Option<i64>> {
    Ok(Timestamp::optional_from_field(value, field)?
        .map(|at| at.epoch_seconds())
        .filter(|at| *at > 0))
}

fn finished_at(value: &Value, field: &str, state: CiRunState) -> Result<Option<i64>> {
    if state.finished() { seconds(value, field) } else { Ok(None) }
}

fn listed_files(listing: &Value) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in wire::root_list(listing, FILE_FIELD)? {
        let name = wire::text(entry, "name")?;
        if wire::text(entry, "type")? == "file"
            && WORKFLOW_SUFFIXES.iter().any(|end| name.ends_with(end))
        {
            names.push(file_name(&name)?);
        }
    }
    if names.len() > CI_WORKFLOW_LIMIT {
        return Err(wire::rejected(WORKFLOW_LIMIT_FIELD));
    }
    Ok(names)
}

fn file_text(bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| wire::rejected(FILE_FIELD))
}

fn settled(outcome: WriteOutcome<Value>) -> Result<WriteOutcome<()>> {
    map_write(outcome, |_| Ok(()))
}
