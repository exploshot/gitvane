mod forgejo;
mod github;
mod gitlab;

use std::collections::BTreeMap;

use serde_json::{Value, json};
use shared_errors::{Error, PROVIDER_NOT_FOUND_STATUS, Result};
use shared_types::ci_runs::{
    CI_RUN_PAGE_SIZE, CI_WORKFLOW_LIMIT, CiJob, CiRun, CiRunDetail, CiRunPage, CiRunSnapshot,
    CiRunState,
};

use crate::contract::dto::WriteOutcome;
use crate::contract::time::Timestamp;
use crate::github::{borrow_path, map_write};
use crate::transport::ApiClient;
use crate::transport::conditional::ConditionalFetch;
use crate::wire;

const MAX_JOB_PAGES: usize = 5;
const JOB_PAGE_SIZE: u64 = 100;
const PAGE_PARAMETER: &str = "page";
const PER_PAGE_PARAMETER: &str = "per_page";
const UNSET_TIME_DATE: &str = "1969-12-31T";
const WORKFLOW_SUFFIXES: [&str; 2] = [".yml", ".yaml"];
const FILE_FIELD: &str = "workflow file";
const RUN_ID_FIELD: &str = "run_id";
const PAGE_FIELD: &str = "page";
const JOB_PAGE_FIELD: &str = "run jobs page limit";
const UNCHANGED_FIELD: &str = "unchanged answer to a first request";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CiWorkflowSources {
    pub files: BTreeMap<String, String>,
    pub truncated: bool,
}

type Validated<T> = (T, Option<String>);

async fn changed(
    client: &ApiClient,
    path: &[String],
    query: &[(&str, String)],
    validator: Option<&str>,
) -> Result<Option<Validated<Value>>> {
    match client.conditional_fetch(&borrow_path(path), query, validator).await? {
        ConditionalFetch::NotModified { .. } => Ok(None),
        ConditionalFetch::Fresh { value, validator, .. } => Ok(Some((value, validator))),
    }
}

async fn job_pages(
    client: &ApiClient,
    path: &[String],
    listed: fn(&Value) -> Result<&[Value]>,
    validator: Option<&str>,
) -> Result<Option<Validated<Vec<Value>>>> {
    let query = |page: usize| {
        [(PER_PAGE_PARAMETER, JOB_PAGE_SIZE.to_string()), (PAGE_PARAMETER, page.to_string())]
    };
    let Some((first, validator)) = changed(client, path, &query(1), validator).await? else {
        return Ok(None);
    };
    let mut jobs = listed(&first)?.to_vec();
    if (jobs.len() as u64) < JOB_PAGE_SIZE {
        return Ok(Some((jobs, validator)));
    }
    for page in 2..=MAX_JOB_PAGES {
        let value = client.get_with_query(&borrow_path(path), &query(page)).await?;
        let more = listed(&value)?;
        jobs.extend_from_slice(more);
        if (more.len() as u64) < JOB_PAGE_SIZE {
            return Ok(Some((jobs, None)));
        }
    }
    Err(wire::rejected(JOB_PAGE_FIELD))
}

fn kept<T>(
    fresh: Option<Validated<T>>,
    known: Option<(T, &Option<String>)>,
) -> Result<Validated<T>> {
    match (fresh, known) {
        (Some(fresh), _) => Ok(fresh),
        (None, Some((value, validator))) => Ok((value, validator.clone())),
        (None, None) => Err(wire::rejected(UNCHANGED_FIELD)),
    }
}

fn known_run(known: Option<&CiRunSnapshot>) -> Option<(CiRun, &Option<String>)> {
    known.map(|known| (known.detail.run.clone(), &known.run_validator))
}

fn known_jobs(
    known: Option<&CiRunSnapshot>,
    has_log: bool,
) -> Option<(Vec<CiJob>, &Option<String>)> {
    known.map(|known| {
        let jobs = known.detail.jobs.iter().filter(|job| job.has_log == has_log).cloned().collect();
        let validator = if has_log { &known.jobs_validator } else { &known.bridges_validator };
        (jobs, validator)
    })
}

fn snapshot(run: Validated<CiRun>, jobs: Validated<Vec<CiJob>>) -> CiRunSnapshot {
    CiRunSnapshot {
        detail: CiRunDetail { run: run.0, jobs: jobs.0, jobs_offered: true, problem: None },
        run_validator: run.1,
        jobs_validator: jobs.1,
        bridges_validator: None,
    }
}

async fn workflow_sources(
    client: &ApiClient,
    base: &[String],
    file_root: &str,
    directory: [&str; 2],
    revision: &str,
) -> Result<Option<CiWorkflowSources>> {
    let mut listing_path = base.to_vec();
    listing_path.push("contents".into());
    listing_path.extend(directory.map(str::to_owned));
    let query = [("ref", revision.to_owned())];
    let listing = match client.get_with_query(&borrow_path(&listing_path), &query).await {
        Ok(listing) => listing,
        Err(Error::ProviderResponse { status_code: PROVIDER_NOT_FOUND_STATUS, .. }) => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut names = listed_files(&listing)?;
    let truncated = names.len() > CI_WORKFLOW_LIMIT;
    names.truncate(CI_WORKFLOW_LIMIT);
    let mut files = BTreeMap::new();
    for name in names {
        let mut path = base.to_vec();
        path.push(file_root.into());
        path.extend(directory.map(str::to_owned));
        path.push(name.clone());
        let bytes = client.github_file(&borrow_path(&path), revision).await?;
        files.insert(name, file_text(bytes)?);
    }
    Ok((!files.is_empty()).then_some(CiWorkflowSources { files, truncated }))
}

fn workflow_run_page(
    value: &Value,
    parse_run: fn(&Value) -> Result<CiRun>,
    page: u32,
) -> Result<CiRunPage> {
    Ok(CiRunPage {
        runs: wire::list(value, "workflow_runs")?.iter().map(parse_run).collect::<Result<_>>()?,
        next_page: counted_next(wire::count(value, "total_count")?, page),
    })
}

async fn dispatch_workflow(
    client: &ApiClient,
    mut path: Vec<String>,
    workflow: &str,
    reference: &str,
    inputs: &BTreeMap<String, String>,
) -> Result<WriteOutcome<()>> {
    path.extend(["actions".into(), "workflows".into(), file_name(workflow)?, "dispatches".into()]);
    let body = json!({ "ref": reference, "inputs": inputs });
    settled(client.post(&borrow_path(&path), body).await?)
}

async fn resolved_commit(
    client: &ApiClient,
    mut path: Vec<String>,
    query: &[(&str, String)],
    field: &str,
) -> Result<String> {
    path.push("commits".into());
    let value = client.get_with_query(&borrow_path(&path), query).await?;
    let first = wire::root_list(&value, "commits")?.first().ok_or_else(|| wire::rejected("ref"))?;
    wire::commit_oid_field(first, field)
}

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
    let raw = value.get(field).and_then(Value::as_str);
    if raw.is_some_and(|raw| raw.starts_with(UNSET_TIME_DATE)) {
        return Ok(None);
    }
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
    Ok(names)
}

fn file_text(bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| wire::rejected(FILE_FIELD))
}

fn settled(outcome: WriteOutcome<Value>) -> Result<WriteOutcome<()>> {
    map_write(outcome, |_| Ok(()))
}
