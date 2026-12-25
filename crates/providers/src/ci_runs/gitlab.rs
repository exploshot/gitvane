use std::collections::BTreeMap;

use serde_json::{Value, json};
use shared_errors::Result;
use shared_types::ci_runs::{
    CI_RUN_PAGE_SIZE, CiJob, CiRun, CiRunFilter, CiRunPage, CiRunSnapshot, CiRunState,
};

use super::{
    PAGE_PARAMETER, PER_PAGE_PARAMETER, changed, file_text, finished_at, job_pages, kept,
    known_jobs, known_run, page_number, resolved_commit, run_id, seconds, settled, snapshot,
};
use crate::contract::dto::WriteOutcome;
use crate::contract::identity::RepositoryIdentity;
use crate::github::borrow_path;
use crate::gitlab::GitlabAdapter;
use crate::transport::conditional::ConditionalFetch;
use crate::wire;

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
        has_log: true,
    })
}

fn pipeline_jobs(
    fetched: Option<(Vec<Value>, Option<String>)>,
    has_log: bool,
) -> Result<Option<(Vec<CiJob>, Option<String>)>> {
    let Some((values, validator)) = fetched else {
        return Ok(None);
    };
    let jobs = values
        .iter()
        .map(|value| parse_pipeline_job(value).map(|job| CiJob { has_log, ..job }))
        .collect::<Result<_>>()?;
    Ok(Some((jobs, validator)))
}

fn listed_jobs(value: &Value) -> Result<&[Value]> {
    wire::root_list(value, "jobs").map(Vec::as_slice)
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
        known: Option<&CiRunSnapshot>,
    ) -> Result<Option<CiRunSnapshot>> {
        let id = run_id(id)?;
        let mut path = self.repository_path(repository)?;
        path.extend(["pipelines".into(), id.clone()]);
        let validator = known.and_then(|known| known.run_validator.as_deref());
        let run = match changed(self.client(), &path, &[], validator).await? {
            Some((value, validator)) => Some((parse_run(&value)?, validator)),
            None => None,
        };
        path.push("jobs".into());
        let validator = known.and_then(|known| known.jobs_validator.as_deref());
        let jobs =
            pipeline_jobs(job_pages(self.client(), &path, listed_jobs, validator).await?, true)?;
        path.pop();
        path.push("bridges".into());
        let validator = known.and_then(|known| known.bridges_validator.as_deref());
        let listed = job_pages(self.client(), &path, listed_jobs, validator).await;
        let (bridges, mut problem) = match listed.and_then(|pages| pipeline_jobs(pages, false)) {
            Ok(bridges) => (bridges, None),
            Err(error) => (Some((Vec::new(), None)), Some(error.to_string())),
        };
        if run.is_none() && jobs.is_none() && bridges.is_none() {
            return Ok(None);
        }
        let relink = jobs.is_some() || bridges.is_some();
        let run = kept(run, known_run(known))?;
        let (mut jobs, mut jobs_validator) = kept(jobs, known_jobs(known, true))?;
        let (bridges, bridges_validator) = kept(bridges, known_jobs(known, false))?;
        match known.filter(|_| !relink) {
            Some(known) => jobs = known.detail.jobs.clone(),
            None => {
                jobs.extend(bridges);
                if let Err(error) = self.link_pipeline(repository, &id, &mut jobs).await {
                    problem = Some(error.to_string());
                    jobs_validator = None;
                }
            }
        }
        let mut snapshot = snapshot(run, (jobs, jobs_validator));
        snapshot.bridges_validator = bridges_validator;
        snapshot.detail.problem = problem;
        Ok(Some(snapshot))
    }

    async fn link_pipeline(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
        jobs: &mut [CiJob],
    ) -> Result<()> {
        let graph = self
            .client()
            .execute_gitlab_pipeline_graph(&repository.locator().full_path(), id)
            .await?;
        let ids: BTreeMap<String, String> =
            jobs.iter().map(|job| (job.name.clone(), job.id.clone())).collect();
        for job in jobs.iter_mut() {
            if let Some(needs) = graph.needs.get(&job.name) {
                job.needs = needs.iter().filter_map(|name| ids.get(name).cloned()).collect();
            }
        }
        jobs.sort_by_key(|job| {
            let stage = graph.stages.iter().position(|name| job.stage.as_ref() == Some(name));
            (stage, job.id.len(), job.id.clone())
        });
        Ok(())
    }

    pub async fn ci_resolve(
        &self,
        repository: &RepositoryIdentity,
        reference: &str,
    ) -> Result<String> {
        let mut path = self.repository_path(repository)?;
        path.push("repository".into());
        let query =
            [("ref_name", wire::ref_name(reference, "ref")?), (PER_PAGE_PARAMETER, "1".to_owned())];
        resolved_commit(self.client(), path, &query, "id").await
    }

    pub async fn ci_pipeline_source(
        &self,
        repository: &RepositoryIdentity,
        pipeline_file: &str,
        revision: &str,
    ) -> Result<String> {
        let revision = wire::ref_name(revision, "ref")?;
        let mut path = self.repository_path(repository)?;
        path.extend(["repository".into(), "files".into(), pipeline_file.into(), "raw".into()]);
        file_text(self.client().github_file(&borrow_path(&path), &revision).await?)
    }

    async fn pipeline_command(
        &self,
        repository: &RepositoryIdentity,
        id: &str,
        verb: &str,
    ) -> Result<WriteOutcome<()>> {
        let path = self.pipeline_path(repository, run_id(id)?, verb)?;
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
        inputs: &BTreeMap<String, Value>,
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
