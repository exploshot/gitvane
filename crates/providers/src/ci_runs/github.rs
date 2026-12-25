use std::collections::BTreeMap;

use serde_json::{Value, json};
use shared_errors::{Error, PROVIDER_NOT_FOUND_STATUS, Result};
use shared_types::ci_runs::{
    CI_RUN_PAGE_SIZE, CiJob, CiRun, CiRunDetail, CiRunFilter, CiRunPage, CiRunState, CiStep,
};

use super::{
    JOB_PAGE_FIELD, JOB_PAGE_SIZE, MAX_JOB_PAGES, PAGE_PARAMETER, PER_PAGE_PARAMETER, counted_next,
    file_name, file_text, finished_at, listed_files, page_number, run_id, seconds, settled,
};
use crate::contract::dto::WriteOutcome;
use crate::contract::identity::RepositoryIdentity;
use crate::github::{GithubAdapter, borrow_path};
use crate::transport::conditional::ConditionalFetch;
use crate::wire;

const WORKFLOW_DIRECTORY: [&str; 2] = [".github", "workflows"];
const STATE_FIELD: &str = "run state filter";

fn state_of(value: &Value) -> Result<CiRunState> {
    Ok(match wire::text(value, "status")?.as_str() {
        "completed" => match wire::optional_text(value, "conclusion")?.as_deref() {
            Some("success" | "neutral") => CiRunState::Success,
            Some("failure" | "timed_out" | "startup_failure") => CiRunState::Failure,
            Some("cancelled") => CiRunState::Cancelled,
            Some("skipped" | "stale") => CiRunState::Skipped,
            Some("action_required") => CiRunState::Waiting,
            _ => CiRunState::Unknown,
        },
        "in_progress" => CiRunState::Running,
        "queued" | "pending" | "requested" => CiRunState::Queued,
        "waiting" => CiRunState::Waiting,
        _ => CiRunState::Unknown,
    })
}

fn state_query(state: CiRunState) -> Result<&'static str> {
    Ok(match state {
        CiRunState::Queued => "queued",
        CiRunState::Running => "in_progress",
        CiRunState::Success => "success",
        CiRunState::Failure => "failure",
        CiRunState::Cancelled => "cancelled",
        CiRunState::Skipped => "skipped",
        CiRunState::Waiting => "waiting",
        CiRunState::Unknown => return Err(wire::rejected(STATE_FIELD)),
    })
}

fn workflow_path(value: &Value) -> Result<Option<String>> {
    let Some(raw) = wire::optional_text(value, "path")? else {
        return Ok(None);
    };
    let path = raw.split_once('@').map_or(raw.as_str(), |(path, _)| path);
    wire::repository_relative_path(path, "path").map(Some)
}

fn parse_run(value: &Value) -> Result<CiRun> {
    let state = state_of(value)?;
    let title = wire::optional_ci_name(value, "display_title")?;
    let name = match wire::optional_ci_name(value, "name")? {
        Some(name) => name,
        None => wire::ci_name(value, "display_title")?,
    };
    let actor = match wire::optional_object(value, "actor")? {
        Some(actor) => wire::optional_ci_name(actor, "login")?,
        None => None,
    };
    let attempt = wire::optional_count(value, "run_attempt")?
        .map(|attempt| u32::try_from(attempt).map_err(|_| wire::rejected("run_attempt")))
        .transpose()?;
    Ok(CiRun {
        id: wire::count(value, "id")?.to_string(),
        name,
        title,
        number: wire::optional_count(value, "run_number")?,
        ref_name: wire::optional_ci_name(value, "head_branch")?,
        head_oid: wire::commit_oid_field(value, "head_sha")?,
        actor,
        state,
        started_at: seconds(value, "run_started_at")?,
        finished_at: finished_at(value, "updated_at", state)?,
        web_url: wire::optional_https_url(value, "html_url")?,
        attempt,
        workflow_path: workflow_path(value)?,
    })
}

fn parse_step(value: &Value) -> Result<CiStep> {
    Ok(CiStep {
        name: wire::ci_name(value, "name")?,
        state: state_of(value)?,
        started_at: seconds(value, "started_at")?,
        finished_at: seconds(value, "completed_at")?,
    })
}

fn parse_run_job(value: &Value) -> Result<CiJob> {
    let steps = match value.get("steps").filter(|steps| !steps.is_null()) {
        Some(_) => {
            wire::list(value, "steps")?.iter().map(parse_step).collect::<Result<Vec<_>>>()?
        }
        None => Vec::new(),
    };
    Ok(CiJob {
        id: wire::count(value, "id")?.to_string(),
        name: wire::ci_name(value, "name")?,
        stage: None,
        state: state_of(value)?,
        started_at: seconds(value, "started_at")?,
        finished_at: seconds(value, "completed_at")?,
        web_url: wire::optional_https_url(value, "html_url")?,
        needs: Vec::new(),
        steps,
    })
}

impl GithubAdapter {
    pub async fn ci_runs(
        &self,
        repository: &RepositoryIdentity,
        filter: &CiRunFilter,
        page: u32,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<CiRunPage>> {
        let mut path = self.repository_path(repository).await?;
        path.push("actions".into());
        if let Some(workflow) = &filter.workflow {
            path.extend(["workflows".into(), file_name(workflow)?]);
        }
        path.push("runs".into());
        let mut query = vec![
            (PER_PAGE_PARAMETER, CI_RUN_PAGE_SIZE.to_string()),
            (PAGE_PARAMETER, page_number(page)?),
        ];
        if let Some(branch) = &filter.branch {
            query.push(("branch", wire::ref_name(branch, "branch")?));
        }
        if let Some(state) = filter.state {
            query.push(("status", state_query(state)?.to_owned()));
        }
        if let Some(commit) = &filter.commit {
            query.push(("head_sha", wire::commit_oid(commit, "commit")?));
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
        let mut path = self.repository_path(repository).await?;
        path.extend(["actions".into(), "runs".into(), run_id(id)?]);
        let fetched = self.client().conditional_fetch(&borrow_path(&path), &[], validator).await?;
        match fetched {
            ConditionalFetch::NotModified { server_at } => {
                Ok(ConditionalFetch::NotModified { server_at })
            }
            ConditionalFetch::Fresh { value, validator, server_at } => {
                let run = parse_run(&value)?;
                path.push("jobs".into());
                let jobs = self.run_jobs(&path).await?;
                Ok(ConditionalFetch::Fresh {
                    value: CiRunDetail { run, jobs },
                    validator,
                    server_at,
                })
            }
        }
    }

    async fn run_jobs(&self, path: &[String]) -> Result<Vec<CiJob>> {
        let mut jobs = Vec::new();
        for page in 1..=MAX_JOB_PAGES {
            let query = [
                ("filter", "latest".to_owned()),
                (PER_PAGE_PARAMETER, JOB_PAGE_SIZE.to_string()),
                (PAGE_PARAMETER, page.to_string()),
            ];
            let value = self.client().get_with_query(&borrow_path(path), &query).await?;
            let listed = wire::list(&value, "jobs")?;
            for job in listed {
                jobs.push(parse_run_job(job)?);
            }
            if listed.is_empty() || jobs.len() as u64 >= wire::count(&value, "total_count")? {
                return Ok(jobs);
            }
        }
        Err(wire::rejected(JOB_PAGE_FIELD))
    }

    async fn workflow_bytes(&self, path: &[String], revision: &str) -> Result<String> {
        file_text(self.client().github_file(&borrow_path(path), revision).await?)
    }

    pub async fn ci_workflow_source(
        &self,
        repository: &RepositoryIdentity,
        workflow: &str,
        revision: &str,
    ) -> Result<String> {
        let relative = wire::repository_relative_path(workflow, "workflow path")?;
        let mut path = self.repository_path(repository).await?;
        path.push("contents".into());
        path.extend(relative.split('/').map(str::to_owned));
        self.workflow_bytes(&path, revision).await
    }

    pub async fn ci_workflow_sources(
        &self,
        repository: &RepositoryIdentity,
        revision: &str,
    ) -> Result<BTreeMap<String, String>> {
        let mut path = self.repository_path(repository).await?;
        path.push("contents".into());
        path.extend(WORKFLOW_DIRECTORY.map(str::to_owned));
        let query = [("ref", wire::ref_name(revision, "ref")?)];
        let listing = match self.client().get_with_query(&borrow_path(&path), &query).await {
            Ok(listing) => listing,
            Err(Error::ProviderResponse { status_code: PROVIDER_NOT_FOUND_STATUS, .. }) => {
                return Ok(BTreeMap::new());
            }
            Err(error) => return Err(error),
        };
        let mut sources = BTreeMap::new();
        for name in listed_files(&listing)? {
            path.push(name.clone());
            sources.insert(name, self.workflow_bytes(&path, revision).await?);
            path.pop();
        }
        Ok(sources)
    }

    async fn run_command(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
        verb: &str,
    ) -> Result<WriteOutcome<()>> {
        let mut path = self.repository_path(repository).await?;
        path.extend(["actions".into(), "runs".into(), run_id(id)?, verb.into()]);
        settled(self.client().post_empty(&borrow_path(&path)).await?)
    }

    pub async fn ci_rerun(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
        failed_only: bool,
    ) -> Result<WriteOutcome<()>> {
        let verb = if failed_only { "rerun-failed-jobs" } else { "rerun" };
        self.run_command(repository, id, verb).await
    }

    pub async fn ci_cancel(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
    ) -> Result<WriteOutcome<()>> {
        self.run_command(repository, id, "cancel").await
    }

    pub async fn ci_start(
        &self,
        repository: &RepositoryIdentity,
        workflow: &str,
        reference: &str,
        inputs: &BTreeMap<String, String>,
    ) -> Result<WriteOutcome<()>> {
        let reference = wire::ref_name(reference, "ref")?;
        let mut path = self.repository_path(repository).await?;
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
