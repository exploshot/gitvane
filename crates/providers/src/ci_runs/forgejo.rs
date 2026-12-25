use std::collections::BTreeMap;

use serde_json::{Value, json};
use shared_errors::{Error, PROVIDER_NOT_FOUND_STATUS, Result};
use shared_types::ci_runs::{
    CI_RUN_PAGE_SIZE, CiJob, CiRun, CiRunFilter, CiRunPage, CiRunSnapshot, CiRunState, CiStep,
};

use super::{
    CiWorkflowSources, FILE_FIELD, changed, counted_next, file_name, file_text, finished_at, kept,
    known_jobs, known_run, page_number, resolved_commit, run_id, seconds, settled, snapshot,
    workflow_sources,
};
use crate::contract::capability::{Capability, CapabilityOutcome};
use crate::contract::dto::{JobLog, WriteOutcome};
use crate::contract::identity::RepositoryIdentity;
use crate::forgejo::ForgejoAdapter;
use crate::github::borrow_path;
use crate::transport::conditional::ConditionalFetch;
use crate::wire;

const WORKFLOW_DIRECTORIES: [[&str; 2]; 3] =
    [[".forgejo", "workflows"], [".gitea", "workflows"], [".github", "workflows"]];
const PAGE_LIMIT_PARAMETER: &str = "limit";
const REF_PREFIX: &str = "refs/";
const BRANCH_REF_PREFIX: &str = "refs/heads/";
const TAG_REF_PREFIX: &str = "refs/tags/";
const TASK_PAGE_SIZE: &str = "100";
const JOB_ID_FIELD: &str = "job_id";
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

fn parse_step(value: &Value) -> Result<CiStep> {
    Ok(CiStep {
        name: wire::ci_name(value, "name")?,
        state: state_of(value)?,
        started_at: seconds(value, "started")?,
        finished_at: seconds(value, "stopped")?,
    })
}

type TimeSpan = (Option<i64>, Option<i64>);
type TaskTimes = BTreeMap<u64, TimeSpan>;

fn parse_task(value: &Value) -> Result<(u64, TimeSpan)> {
    let started = seconds(value, "run_started_at")?;
    let finished = finished_at(value, "updated_at", state_of(value)?)?;
    Ok((wire::count(value, "id")?, (started, finished)))
}

fn parse_steps(value: &Value) -> Result<Vec<CiStep>> {
    match value.get("steps").filter(|steps| !steps.is_null()) {
        Some(_) => wire::list(value, "steps")?.iter().map(parse_step).collect(),
        None => Ok(Vec::new()),
    }
}

fn parse_job(value: &Value, times: &TaskTimes) -> Result<CiJob> {
    let task = wire::optional_count(value, "task_id")?;
    let (started_at, finished_at) = match task.and_then(|task| times.get(&task)) {
        Some(times) => *times,
        None => (None, None),
    };
    Ok(CiJob {
        id: wire::count(value, "id")?.to_string(),
        name: wire::ci_name(value, "name")?,
        stage: None,
        state: state_of(value)?,
        started_at,
        finished_at,
        web_url: wire::optional_https_url(value, "html_url")?,
        needs: Vec::new(),
        steps: parse_steps(value)?,
        has_log: true,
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
        let Some(branch) = &filter.branch else {
            return self.runs_of(repository, filter, None, page, validator).await;
        };
        let branch = wire::ref_name(branch, "branch")?;
        if branch.starts_with(REF_PREFIX) {
            return self.runs_of(repository, filter, Some(branch), page, validator).await;
        }
        let heads = Some(format!("{BRANCH_REF_PREFIX}{branch}"));
        match self.runs_of(repository, filter, heads, page, validator).await? {
            ConditionalFetch::Fresh { value, .. } if value.runs.is_empty() => {
                let tags = Some(format!("{TAG_REF_PREFIX}{branch}"));
                self.runs_of(repository, filter, tags, page, validator).await
            }
            fetched => Ok(fetched),
        }
    }

    async fn runs_of(
        &self,
        repository: &RepositoryIdentity,
        filter: &CiRunFilter,
        reference: Option<String>,
        page: u32,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<CiRunPage>> {
        let mut path = self.rest().repository_path(repository).await?;
        path.extend(["actions".into(), "runs".into()]);
        let mut query = vec![
            (PAGE_LIMIT_PARAMETER, CI_RUN_PAGE_SIZE.to_string()),
            ("page", page_number(page)?),
        ];
        if let Some(reference) = reference {
            query.push(("ref", reference));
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
        known: Option<&CiRunSnapshot>,
    ) -> Result<Option<CiRunSnapshot>> {
        let mut path = self.rest().repository_path(repository).await?;
        path.extend(["actions".into(), "runs".into(), run_id(id)?]);
        let validator = known.and_then(|known| known.run_validator.as_deref());
        let run = match changed(self.client(), &path, &[], validator).await? {
            Some((value, validator)) => Some((parse_run(&value)?, validator)),
            None => None,
        };
        path.push("jobs".into());
        let mut problem = None;
        let validator = known.and_then(|known| known.jobs_validator.as_deref());
        let jobs = match changed(self.client(), &path, &[], validator).await {
            Ok(Some((value, validator))) => {
                let listed = wire::root_list(&value, "jobs")?;
                let (times, validator) = match self.task_times(repository, listed).await {
                    Ok(times) => (times, validator),
                    Err(error) => {
                        problem = Some(error.to_string());
                        (TaskTimes::new(), None)
                    }
                };
                let jobs =
                    listed.iter().map(|job| parse_job(job, &times)).collect::<Result<Vec<_>>>()?;
                Some((jobs, validator))
            }
            Ok(None) => None,
            Err(Error::ProviderResponse { status_code: PROVIDER_NOT_FOUND_STATUS, .. }) => {
                let run = kept(run, known_run(known))?;
                let mut snapshot = snapshot(run, (Vec::new(), None));
                snapshot.detail.jobs_offered = false;
                return Ok(Some(snapshot));
            }
            Err(error) => return Err(error),
        };
        if run.is_none() && jobs.is_none() {
            return Ok(None);
        }
        let run = kept(run, known_run(known))?;
        let mut snapshot = snapshot(run, kept(jobs, known_jobs(known, true))?);
        snapshot.detail.problem = problem;
        Ok(Some(snapshot))
    }

    async fn task_times(
        &self,
        repository: &RepositoryIdentity,
        jobs: &[Value],
    ) -> Result<TaskTimes> {
        if jobs.iter().all(|job| job.get("task_id").is_none()) {
            return Ok(TaskTimes::new());
        }
        let mut path = self.rest().repository_path(repository).await?;
        path.extend(["actions".into(), "tasks".into()]);
        let query = [(PAGE_LIMIT_PARAMETER, TASK_PAGE_SIZE.to_owned())];
        let value = self.client().get_with_query(&borrow_path(&path), &query).await?;
        wire::list(&value, "workflow_runs")?.iter().map(parse_task).collect()
    }

    pub async fn ci_job_steps(
        &self,
        repository: &RepositoryIdentity,
        job_id: &str,
    ) -> Result<Vec<CiStep>> {
        let job_id = wire::positive_number_field(job_id, JOB_ID_FIELD)?;
        let mut path = self.rest().repository_path(repository).await?;
        path.extend(["actions".into(), "jobs".into(), job_id]);
        match self.client().get_with_query(&borrow_path(&path), &[]).await {
            Ok(job) => parse_steps(&job),
            Err(Error::ProviderResponse { status_code: PROVIDER_NOT_FOUND_STATUS, .. }) => {
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        }
    }

    pub async fn ci_workflow_source(
        &self,
        repository: &RepositoryIdentity,
        workflow: &str,
        revision: &str,
    ) -> Result<String> {
        let workflow = file_name(workflow)?;
        let revision = wire::ref_name(revision, "ref")?;
        let mut base = self.rest().repository_path(repository).await?;
        base.push("raw".into());
        let mut missing = wire::rejected(FILE_FIELD);
        for directory in WORKFLOW_DIRECTORIES {
            let mut path = base.clone();
            path.extend(directory.map(str::to_owned));
            path.push(workflow.clone());
            match self.client().github_file(&borrow_path(&path), &revision).await {
                Ok(bytes) => return file_text(bytes),
                Err(
                    error @ Error::ProviderResponse {
                        status_code: PROVIDER_NOT_FOUND_STATUS, ..
                    },
                ) => missing = error,
                Err(error) => return Err(error),
            }
        }
        Err(missing)
    }

    pub async fn ci_job_log(
        &self,
        repository: &RepositoryIdentity,
        job_id: &str,
        search_query: Option<&str>,
    ) -> Result<CapabilityOutcome<JobLog>> {
        let job_id = wire::positive_number_field(job_id, JOB_ID_FIELD)?;
        let mut path = self.rest().repository_path(repository).await?;
        path.extend(["actions".into(), "jobs".into(), job_id.clone(), "logs".into()]);
        match self.client().job_log(&borrow_path(&path), Capability::JobLogs).await? {
            CapabilityOutcome::Available(body) => {
                Ok(CapabilityOutcome::Available(JobLog::build(job_id, body, search_query)?))
            }
            CapabilityOutcome::Unavailable { capability, detail } => {
                Ok(CapabilityOutcome::Unavailable { capability, detail })
            }
        }
    }

    async fn run_command(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
        verb: &str,
    ) -> Result<WriteOutcome<()>> {
        let mut path = self.rest().repository_path(repository).await?;
        path.extend(["actions".into(), "runs".into(), run_id(id)?, verb.into()]);
        settled(self.client().post_empty(&borrow_path(&path)).await?)
    }

    pub async fn ci_rerun(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
    ) -> Result<WriteOutcome<()>> {
        self.run_command(repository, id, "rerun").await
    }

    pub async fn ci_cancel(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
    ) -> Result<WriteOutcome<()>> {
        self.run_command(repository, id, "cancel").await
    }

    pub async fn ci_resolve(
        &self,
        repository: &RepositoryIdentity,
        reference: &str,
    ) -> Result<String> {
        let path = self.rest().repository_path(repository).await?;
        let query =
            [("sha", wire::ref_name(reference, "ref")?), (PAGE_LIMIT_PARAMETER, "1".to_owned())];
        resolved_commit(self.client(), path, &query, "sha").await
    }

    pub async fn ci_workflow_sources(
        &self,
        repository: &RepositoryIdentity,
        revision: &str,
    ) -> Result<CiWorkflowSources> {
        let revision = wire::ref_name(revision, "ref")?;
        let base = self.rest().repository_path(repository).await?;
        for directory in WORKFLOW_DIRECTORIES {
            let found = workflow_sources(self.client(), &base, "raw", directory, &revision).await?;
            if let Some(sources) = found {
                return Ok(sources);
            }
        }
        Ok(CiWorkflowSources::default())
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
