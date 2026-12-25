use std::collections::BTreeMap;

use serde_json::{Value, json};
use shared_errors::{Error, PROVIDER_NOT_FOUND_STATUS, Result};
use shared_types::ci_runs::{
    CI_RUN_PAGE_SIZE, CiJob, CiRun, CiRunDetail, CiRunFilter, CiRunPage, CiRunState,
};

use super::{
    counted_next, file_name, file_text, finished_at, listed_files, page_number, run_id, seconds,
    settled,
};
use crate::contract::dto::WriteOutcome;
use crate::contract::identity::RepositoryIdentity;
use crate::forgejo::ForgejoAdapter;
use crate::github::borrow_path;
use crate::transport::conditional::ConditionalFetch;
use crate::wire;

const WORKFLOW_DIRECTORIES: [[&str; 2]; 3] =
    [[".forgejo", "workflows"], [".gitea", "workflows"], [".github", "workflows"]];
const PAGE_LIMIT_PARAMETER: &str = "limit";
const BRANCH_REF_PREFIX: &str = "refs/heads/";
const MAX_TASK_PAGES: usize = 10;
const STATE_FIELD: &str = "run state filter";

fn state_of(value: &Value) -> Result<CiRunState> {
    Ok(match wire::text(value, "status")?.as_str() {
        "success" => CiRunState::Success,
        "failure" => CiRunState::Failure,
        "cancelled" => CiRunState::Cancelled,
        "skipped" => CiRunState::Skipped,
        "running" => CiRunState::Running,
        "waiting" => CiRunState::Queued,
        "blocked" => CiRunState::Waiting,
        _ => CiRunState::Unknown,
    })
}

fn state_query(state: CiRunState) -> Result<&'static str> {
    Ok(match state {
        CiRunState::Queued => "waiting",
        CiRunState::Running => "running",
        CiRunState::Success => "success",
        CiRunState::Failure => "failure",
        CiRunState::Cancelled => "cancelled",
        CiRunState::Skipped => "skipped",
        CiRunState::Waiting => "blocked",
        CiRunState::Unknown => return Err(wire::rejected(STATE_FIELD)),
    })
}

fn parse_run(value: &Value) -> Result<CiRun> {
    let state = state_of(value)?;
    let workflow = file_name(&wire::text(value, "workflow_id")?)?;
    let actor = match wire::optional_object(value, "trigger_user")? {
        Some(user) => wire::optional_ci_name(user, "login")?,
        None => None,
    };
    Ok(CiRun {
        id: wire::count(value, "id")?.to_string(),
        name: workflow.clone(),
        title: wire::optional_ci_name(value, "title")?,
        number: wire::optional_count(value, "index_in_repo")?,
        ref_name: wire::optional_ci_name(value, "prettyref")?,
        head_oid: wire::commit_oid_field(value, "commit_sha")?,
        actor,
        state,
        started_at: seconds(value, "started")?,
        finished_at: finished_at(value, "stopped", state)?,
        web_url: wire::optional_https_url(value, "html_url")?,
        attempt: None,
        workflow_path: Some(workflow),
    })
}

fn parse_task(value: &Value) -> Result<CiJob> {
    let state = state_of(value)?;
    Ok(CiJob {
        id: wire::count(value, "id")?.to_string(),
        name: wire::ci_name(value, "name")?,
        stage: None,
        state,
        started_at: seconds(value, "run_started_at")?,
        finished_at: finished_at(value, "updated_at", state)?,
        web_url: wire::optional_https_url(value, "url")?,
        needs: Vec::new(),
        steps: Vec::new(),
    })
}

impl ForgejoAdapter {
    pub async fn ci_runs(
        &self,
        repository: &RepositoryIdentity,
        filter: &CiRunFilter,
        page: u32,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<CiRunPage>> {
        let mut path = self.rest().repository_path(repository).await?;
        path.extend(["actions".into(), "runs".into()]);
        let mut query = vec![
            (PAGE_LIMIT_PARAMETER, CI_RUN_PAGE_SIZE.to_string()),
            ("page", page_number(page)?),
        ];
        if let Some(branch) = &filter.branch {
            let branch = wire::ref_name(branch, "branch")?;
            query.push(("ref", format!("{BRANCH_REF_PREFIX}{branch}")));
        }
        if let Some(state) = filter.state {
            query.push(("status", state_query(state)?.to_owned()));
        }
        if let Some(commit) = &filter.commit {
            query.push(("head_sha", wire::commit_oid(commit, "commit")?));
        }
        if let Some(workflow) = &filter.workflow {
            query.push(("workflow_id", file_name(workflow)?));
        }
        self.client().conditional_fetch(&borrow_path(&path), &query, validator).await?.try_map(
            |value| {
                Ok(CiRunPage {
                    runs: wire::list(&value, "workflow_runs")?
                        .iter()
                        .map(parse_run)
                        .collect::<Result<_>>()?,
                    next_page: counted_next(wire::count(&value, "total_count")?, page),
                })
            },
        )
    }

    pub async fn ci_run(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<CiRunDetail>> {
        let base = self.rest().repository_path(repository).await?;
        let mut path = base.clone();
        path.extend(["actions".into(), "runs".into(), run_id(id)?]);
        let fetched = self.client().conditional_fetch(&borrow_path(&path), &[], validator).await?;
        match fetched {
            ConditionalFetch::NotModified { server_at } => {
                Ok(ConditionalFetch::NotModified { server_at })
            }
            ConditionalFetch::Fresh { value, validator, server_at } => {
                let run = parse_run(&value)?;
                let jobs = match run.number {
                    Some(number) => self.run_tasks(base, number).await?,
                    None => Vec::new(),
                };
                Ok(ConditionalFetch::Fresh {
                    value: CiRunDetail { run, jobs },
                    validator,
                    server_at,
                })
            }
        }
    }

    async fn run_tasks(&self, mut path: Vec<String>, number: u64) -> Result<Vec<CiJob>> {
        path.extend(["actions".into(), "tasks".into()]);
        let mut jobs = BTreeMap::new();
        for page in 1..=MAX_TASK_PAGES {
            let query =
                [(PAGE_LIMIT_PARAMETER, CI_RUN_PAGE_SIZE.to_string()), ("page", page.to_string())];
            let value = self.client().get_with_query(&borrow_path(&path), &query).await?;
            let listed = wire::list(&value, "workflow_runs")?;
            let mut older = listed.is_empty();
            for task in listed {
                let run_number = wire::count(task, "run_number")?;
                older |= run_number < number;
                if run_number == number {
                    jobs.insert(wire::count(task, "id")?, parse_task(task)?);
                }
            }
            if older {
                break;
            }
        }
        Ok(jobs.into_values().collect())
    }

    async fn directory_files(
        &self,
        base: &[String],
        directory: [&str; 2],
        revision: &str,
    ) -> Result<Vec<String>> {
        let mut path = base.to_vec();
        path.push("contents".into());
        path.extend(directory.map(str::to_owned));
        let query = [("ref", revision.to_owned())];
        match self.client().get_with_query(&borrow_path(&path), &query).await {
            Ok(listing) => listed_files(&listing),
            Err(Error::ProviderResponse { status_code: PROVIDER_NOT_FOUND_STATUS, .. }) => {
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        }
    }

    pub async fn ci_workflow_sources(
        &self,
        repository: &RepositoryIdentity,
        revision: &str,
    ) -> Result<BTreeMap<String, String>> {
        let revision = wire::ref_name(revision, "ref")?;
        let base = self.rest().repository_path(repository).await?;
        let mut sources = BTreeMap::new();
        for directory in WORKFLOW_DIRECTORIES {
            let names = self.directory_files(&base, directory, &revision).await?;
            if names.is_empty() {
                continue;
            }
            for name in names {
                let mut path = base.clone();
                path.push("raw".into());
                path.extend(directory.map(str::to_owned));
                path.push(name.clone());
                let bytes = self.client().github_file(&borrow_path(&path), &revision).await?;
                sources.insert(name, file_text(bytes)?);
            }
            break;
        }
        Ok(sources)
    }

    pub async fn ci_start(
        &self,
        repository: &RepositoryIdentity,
        workflow: &str,
        reference: &str,
        inputs: &BTreeMap<String, String>,
    ) -> Result<WriteOutcome<()>> {
        let reference = wire::ref_name(reference, "ref")?;
        let mut path = self.rest().repository_path(repository).await?;
        path.extend([
            "actions".into(),
            "workflows".into(),
            file_name(workflow)?,
            "dispatches".into(),
        ]);
        let body = json!({ "ref": reference, "inputs": inputs });
        settled(self.client().post(&borrow_path(&path), body).await?)
    }
}
