use std::collections::BTreeMap;

use serde_json::{Value, json};
use shared_errors::Result;
use shared_types::ci_runs::{
    CI_RUN_PAGE_SIZE, CiJob, CiRun, CiRunDetail, CiRunFilter, CiRunPage, CiRunState,
};

use super::{
    JOB_PAGE_FIELD, JOB_PAGE_SIZE, MAX_JOB_PAGES, PAGE_PARAMETER, PER_PAGE_PARAMETER, file_text,
    finished_at, page_number, run_id, seconds, settled,
};
use crate::contract::dto::WriteOutcome;
use crate::contract::identity::RepositoryIdentity;
use crate::github::borrow_path;
use crate::gitlab::GitlabAdapter;
use crate::transport::conditional::ConditionalFetch;
use crate::wire;

pub const PIPELINE_FILE: &str = ".gitlab-ci.yml";
const STATE_FIELD: &str = "pipeline state filter";
const UNNAMED_PIPELINE: &str = "Pipeline";

fn state_of(value: &Value) -> Result<CiRunState> {
    Ok(match wire::text(value, "status")?.as_str() {
        "created" | "pending" | "preparing" | "waiting_for_resource" | "scheduled" => {
            CiRunState::Queued
        }
        "running" | "canceling" => CiRunState::Running,
        "manual" => CiRunState::Waiting,
        "success" => CiRunState::Success,
        "failed" => CiRunState::Failure,
        "canceled" => CiRunState::Cancelled,
        "skipped" => CiRunState::Skipped,
        _ => CiRunState::Unknown,
    })
}

fn state_query(state: CiRunState) -> Result<&'static str> {
    Ok(match state {
        CiRunState::Queued => "pending",
        CiRunState::Running => "running",
        CiRunState::Success => "success",
        CiRunState::Failure => "failed",
        CiRunState::Cancelled => "canceled",
        CiRunState::Skipped => "skipped",
        CiRunState::Waiting => "manual",
        CiRunState::Unknown => return Err(wire::rejected(STATE_FIELD)),
    })
}

fn parse_run(value: &Value) -> Result<CiRun> {
    let state = state_of(value)?;
    let id = wire::count(value, "id")?.to_string();
    let name = match wire::optional_ci_name(value, "name")? {
        Some(name) => name,
        None => UNNAMED_PIPELINE.to_owned(),
    };
    let actor = match wire::optional_object(value, "user")? {
        Some(user) => wire::optional_ci_name(user, "username")?,
        None => None,
    };
    let started_at = match seconds(value, "started_at")? {
        Some(at) => Some(at),
        None => seconds(value, "created_at")?,
    };
    let finished_at = match finished_at(value, "finished_at", state)? {
        Some(at) => Some(at),
        None => finished_at(value, "updated_at", state)?,
    };
    Ok(CiRun {
        id,
        name,
        title: None,
        number: wire::optional_count(value, "iid")?,
        ref_name: wire::optional_ci_name(value, "ref")?,
        head_oid: wire::commit_oid_field(value, "sha")?,
        actor,
        state,
        started_at,
        finished_at,
        web_url: wire::optional_https_url(value, "web_url")?,
        attempt: None,
        workflow_path: None,
    })
}

fn parse_pipeline_job(value: &Value) -> Result<CiJob> {
    Ok(CiJob {
        id: wire::count(value, "id")?.to_string(),
        name: wire::ci_name(value, "name")?,
        stage: wire::optional_ci_name(value, "stage")?,
        state: state_of(value)?,
        started_at: seconds(value, "started_at")?,
        finished_at: seconds(value, "finished_at")?,
        web_url: wire::optional_https_url(value, "web_url")?,
        needs: Vec::new(),
        steps: Vec::new(),
    })
}

impl GitlabAdapter {
    pub async fn ci_runs(
        &self,
        repository: &RepositoryIdentity,
        filter: &CiRunFilter,
        page: u32,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<CiRunPage>> {
        let mut path = self.repository_path(repository)?;
        path.push("pipelines".into());
        let mut query = vec![
            (PER_PAGE_PARAMETER, CI_RUN_PAGE_SIZE.to_string()),
            (PAGE_PARAMETER, page_number(page)?),
        ];
        if let Some(branch) = &filter.branch {
            query.push(("ref", wire::ref_name(branch, "branch")?));
        }
        if let Some(state) = filter.state {
            query.push(("status", state_query(state)?.to_owned()));
        }
        if let Some(commit) = &filter.commit {
            query.push(("sha", wire::commit_oid(commit, "commit")?));
        }
        if let Some(name) = &filter.workflow {
            query.push(("name", wire::bounded_text(name, "workflow")?));
        }
        self.client().conditional_fetch(&borrow_path(&path), &query, validator).await?.try_map(
            |value| {
                let runs = wire::root_list(&value, "pipelines")?
                    .iter()
                    .map(parse_run)
                    .collect::<Result<Vec<_>>>()?;
                let next_page =
                    (runs.len() >= CI_RUN_PAGE_SIZE).then(|| page.checked_add(1)).flatten();
                Ok(CiRunPage { runs, next_page })
            },
        )
    }

    pub async fn ci_run(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<CiRunDetail>> {
        let mut path = self.repository_path(repository)?;
        path.extend(["pipelines".into(), run_id(id)?]);
        let fetched = self.client().conditional_fetch(&borrow_path(&path), &[], validator).await?;
        match fetched {
            ConditionalFetch::NotModified { server_at } => {
                Ok(ConditionalFetch::NotModified { server_at })
            }
            ConditionalFetch::Fresh { value, validator, server_at } => {
                let run = parse_run(&value)?;
                path.push("jobs".into());
                let jobs = self.pipeline_jobs(&path).await?;
                Ok(ConditionalFetch::Fresh {
                    value: CiRunDetail { run, jobs },
                    validator,
                    server_at,
                })
            }
        }
    }

    async fn pipeline_jobs(&self, path: &[String]) -> Result<Vec<CiJob>> {
        let mut jobs = BTreeMap::new();
        for page in 1..=MAX_JOB_PAGES {
            let query = [
                (PER_PAGE_PARAMETER, JOB_PAGE_SIZE.to_string()),
                (PAGE_PARAMETER, page.to_string()),
            ];
            let value = self.client().get_with_query(&borrow_path(path), &query).await?;
            let listed = wire::root_list(&value, "jobs")?;
            for job in listed {
                jobs.insert(wire::count(job, "id")?, parse_pipeline_job(job)?);
            }
            if (listed.len() as u64) < JOB_PAGE_SIZE {
                return Ok(jobs.into_values().collect());
            }
        }
        Err(wire::rejected(JOB_PAGE_FIELD))
    }

    pub async fn ci_pipeline_source(
        &self,
        repository: &RepositoryIdentity,
        revision: &str,
    ) -> Result<String> {
        let revision = wire::ref_name(revision, "ref")?;
        let mut path = self.repository_path(repository)?;
        path.extend(["repository".into(), "files".into(), PIPELINE_FILE.into(), "raw".into()]);
        file_text(self.client().github_file(&borrow_path(&path), &revision).await?)
    }

    async fn pipeline_command(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
        verb: &str,
    ) -> Result<WriteOutcome<()>> {
        let mut path = self.repository_path(repository)?;
        path.extend(["pipelines".into(), run_id(id)?, verb.into()]);
        settled(self.client().post_empty(&borrow_path(&path)).await?)
    }

    pub async fn ci_retry(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
    ) -> Result<WriteOutcome<()>> {
        self.pipeline_command(repository, id, "retry").await
    }

    pub async fn ci_cancel(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
    ) -> Result<WriteOutcome<()>> {
        self.pipeline_command(repository, id, "cancel").await
    }

    pub async fn ci_start(
        &self,
        repository: &RepositoryIdentity,
        reference: &str,
        variables: &BTreeMap<String, String>,
        inputs: &BTreeMap<String, String>,
    ) -> Result<WriteOutcome<()>> {
        let reference = wire::ref_name(reference, "ref")?;
        let mut path = self.repository_path(repository)?;
        path.push("pipeline".into());
        let variables: Vec<Value> =
            variables.iter().map(|(key, value)| json!({ "key": key, "value": value })).collect();
        let mut body = json!({ "ref": reference, "variables": variables });
        if !inputs.is_empty()
            && let Some(body) = body.as_object_mut()
        {
            body.insert("inputs".into(), json!(inputs));
        }
        settled(self.client().post(&borrow_path(&path), body).await?)
    }
}
