use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use providers::CiWorkflowSources;
use providers::contract::{capability::CapabilityOutcome, dto as domain, identity};
use providers::transport::conditional::ConditionalFetch;
use shared_errors::{Error, PROVIDER_NOT_FOUND_STATUS, Result};
use shared_types::ci_runs::{
    CiAction, CiActionSupport, CiBlocked, CiJobPlan, CiRun, CiRunFilter, CiRunPage, CiRunSnapshot,
    CiStep, CiWorkflow,
};
use shared_types::provider::ProviderRepository;
use tokio::sync::Mutex;
use workspace_runtime::ci_workflow::{
    checked_values, link_needs, parse_pipeline_inputs, parse_workflow, typed_value,
};

use crate::provider_adapter::Adapter;
use crate::provider_commands::{repository_identity, resolve_current_provider_repository};
use crate::provider_service::{Connection, ProviderService};

pub const CI_GITLAB_PIPELINE_WORKFLOW: &str = ".gitlab-ci.yml";

const BLOCKED_PROVIDER: &str = "This provider does not offer this CI action";
const BLOCKED_SIGN_IN: &str = "This account is signed in with read-only permissions";
const BLOCKED_ACCESS: &str = "This account has no write access to the repository";
const BLOCKED_VERSION: &str = "your Forgejo version does not offer this";
const UNKNOWN_WORKFLOW: &str = "The workflow cannot be started on this branch or tag";
const COMMIT_SHAPE: &str = "Enter the full commit id, not a short one";
const WORKFLOW_SHAPE: &str = "Enter the workflow file name, such as ci.yml";
const MOVED: &str = "The branch or tag moved since the workflows were loaded; load them again";
const TRUNCATED: &str = "Only the first workflow files of this branch or tag are listed";
const COMMIT_LENGTHS: [usize; 2] = [40, 64];
const WORKFLOW_SUFFIXES: [&str; 2] = [".yml", ".yaml"];

pub fn ci_blocked_reason(blocked: CiBlocked) -> &'static str {
    match blocked {
        CiBlocked::Provider => BLOCKED_PROVIDER,
        CiBlocked::ReadOnlySignIn => BLOCKED_SIGN_IN,
        CiBlocked::NoWriteAccess => BLOCKED_ACCESS,
        CiBlocked::ServerVersion => BLOCKED_VERSION,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CiPlan {
    pub jobs: Vec<CiJobPlan>,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiRunRead {
    Gone,
    Unchanged,
    Fresh { snapshot: Box<CiRunSnapshot>, plan: CiPlan },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
pub struct CiWorkflows {
    pub commit: String,
    pub workflows: Vec<CiWorkflow>,
    pub problems: Vec<String>,
}

pub struct CiSession {
    connection: Arc<Connection>,
    source: ProviderRepository,
    repository: identity::RepositoryIdentity,
    support: CiActionSupport,
    lacking: AtomicBool,
    listed: Mutex<Option<CiWorkflows>>,
}

pub fn ci_action_support(
    kind: identity::ProviderKind,
    signed_in_to_write: bool,
    write_access: bool,
) -> CiActionSupport {
    let account = if !signed_in_to_write {
        Some(CiBlocked::ReadOnlySignIn)
    } else if !write_access {
        Some(CiBlocked::NoWriteAccess)
    } else {
        None
    };
    let absent = Some(CiBlocked::Provider);
    let writes = CiActionSupport {
        rerun_all: account,
        rerun_failed: account,
        cancel: account,
        start: account,
        logs: None,
    };
    match kind {
        identity::ProviderKind::GitHub => writes,
        identity::ProviderKind::GitLab => CiActionSupport { rerun_all: absent, ..writes },
        identity::ProviderKind::Forgejo => CiActionSupport { rerun_failed: absent, ..writes },
    }
}

fn refused(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn not_offered(kind: identity::ProviderKind) -> Error {
    Error::Provider { provider: kind.label().to_owned(), detail: BLOCKED_PROVIDER.to_owned() }
}

fn delivered(kind: identity::ProviderKind, outcome: domain::WriteOutcome<()>) -> Result<()> {
    match outcome {
        domain::WriteOutcome::Confirmed(())
        | domain::WriteOutcome::ConfirmedWithFault { value: (), .. } => Ok(()),
        domain::WriteOutcome::Uncertain { detail } => {
            Err(Error::Provider { provider: kind.label().to_owned(), detail })
        }
    }
}

pub async fn open_ci_session(
    service: &ProviderService,
    repository: &ProviderRepository,
) -> Result<CiSession> {
    let (command, current) = resolve_current_provider_repository(service, repository).await?;
    let identity = repository_identity(command.scope(), &current)?;
    let connection = service.connection(&repository.connection_id).await?;
    let support = ci_action_support(
        connection.adapter.scope().instance().kind(),
        connection.can_review(),
        current.can_write,
    );
    Ok(CiSession {
        connection,
        source: repository.clone(),
        repository: identity,
        support,
        lacking: AtomicBool::new(false),
        listed: Mutex::new(None),
    })
}

fn missing(error: &Error) -> bool {
    match error {
        Error::Dispatch { source, .. } => missing(source),
        Error::ProviderResponse { status_code, .. }
        | Error::ProviderRefused { status_code, .. } => *status_code == PROVIDER_NOT_FOUND_STATUS,
        _ => false,
    }
}

fn checked_filter(kind: identity::ProviderKind, filter: &CiRunFilter) -> Result<()> {
    let full = |commit: &String| {
        COMMIT_LENGTHS.contains(&commit.len()) && commit.chars().all(|c| c.is_ascii_hexdigit())
    };
    if filter.commit.as_ref().is_some_and(|commit| !full(commit)) {
        return Err(refused(COMMIT_SHAPE));
    }
    let file = |name: &String| {
        !name.contains('/') && WORKFLOW_SUFFIXES.iter().any(|end| name.ends_with(end))
    };
    let named = kind == identity::ProviderKind::GitLab;
    if !named && filter.workflow.as_ref().is_some_and(|name| !file(name)) {
        return Err(refused(WORKFLOW_SHAPE));
    }
    Ok(())
}

impl CiSession {
    pub fn source(&self) -> &ProviderRepository {
        &self.source
    }

    pub fn kind(&self) -> identity::ProviderKind {
        self.connection.adapter.scope().instance().kind()
    }

    pub fn support(&self) -> CiActionSupport {
        if !self.lacking.load(Ordering::Relaxed) {
            return self.support;
        }
        let version = Some(CiBlocked::ServerVersion);
        CiActionSupport { rerun_all: version, cancel: version, logs: version, ..self.support }
    }

    fn permit(&self, action: CiAction) -> Result<()> {
        match self.support().blocked(action) {
            Some(blocked) => Err(refused(ci_blocked_reason(blocked))),
            None => Ok(()),
        }
    }

    pub async fn runs(
        &self,
        filter: &CiRunFilter,
        page: u32,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<CiRunPage>> {
        checked_filter(self.kind(), filter)?;
        let repository = &self.repository;
        match &self.connection.adapter {
            Adapter::GitHub(adapter) => adapter.ci_runs(repository, filter, page, validator).await,
            Adapter::GitLab(adapter) => adapter.ci_runs(repository, filter, page, validator).await,
            Adapter::Forgejo(adapter) => adapter.ci_runs(repository, filter, page, validator).await,
        }
    }

    pub async fn run(
        &self,
        id: &str,
        known: Option<&CiRunSnapshot>,
        known_plan: Option<CiPlan>,
    ) -> Result<CiRunRead> {
        let repository = &self.repository;
        let fetched = match &self.connection.adapter {
            Adapter::GitHub(adapter) => adapter.ci_run(repository, id, known).await,
            Adapter::GitLab(adapter) => adapter.ci_run(repository, id, known).await,
            Adapter::Forgejo(adapter) => adapter.ci_run(repository, id, known).await,
        };
        match fetched {
            Ok(None) => Ok(CiRunRead::Unchanged),
            Ok(Some(mut snapshot)) => {
                if !snapshot.detail.jobs_offered {
                    self.lacking.store(true, Ordering::Relaxed);
                }
                let plan = match known_plan {
                    Some(plan) => plan,
                    None => self.plan(&snapshot.detail.run).await,
                };
                link_needs(&mut snapshot.detail.jobs, &plan.jobs);
                Ok(CiRunRead::Fresh { snapshot: Box::new(snapshot), plan })
            }
            Err(Error::ProviderResponse { status_code: PROVIDER_NOT_FOUND_STATUS, .. }) => {
                Ok(CiRunRead::Gone)
            }
            Err(error) => Err(error),
        }
    }

    async fn plan(&self, run: &CiRun) -> CiPlan {
        let Some(path) = run.workflow_path.as_deref() else {
            return CiPlan::default();
        };
        match self.planned_jobs(path, &run.head_oid).await {
            Ok(jobs) => CiPlan { jobs, problem: None },
            Err(error) => CiPlan { jobs: Vec::new(), problem: Some(error.to_string()) },
        }
    }

    async fn planned_jobs(&self, path: &str, revision: &str) -> Result<Vec<CiJobPlan>> {
        let repository = &self.repository;
        let source = match &self.connection.adapter {
            Adapter::GitHub(adapter) => {
                adapter.ci_workflow_source(repository, path, revision).await?
            }
            Adapter::Forgejo(adapter) => {
                adapter.ci_workflow_source(repository, path, revision).await?
            }
            Adapter::GitLab(_) => return Ok(Vec::new()),
        };
        Ok(parse_workflow(&source)?.jobs)
    }

    pub async fn job_steps(&self, job_id: &str) -> Result<Vec<CiStep>> {
        match &self.connection.adapter {
            Adapter::GitHub(adapter) => adapter.ci_job_steps(&self.repository, job_id).await,
            Adapter::Forgejo(adapter) => adapter.ci_job_steps(&self.repository, job_id).await,
            Adapter::GitLab(_) => Ok(Vec::new()),
        }
    }

    pub async fn job_log(
        &self,
        job_id: &str,
        search_query: Option<&str>,
    ) -> Result<domain::JobLog> {
        let repository = &self.repository;
        let Adapter::Forgejo(adapter) = &self.connection.adapter else {
            return self.connection.adapter.job_log(repository, job_id, search_query).await;
        };
        match adapter.ci_job_log(repository, job_id, search_query).await? {
            CapabilityOutcome::Available(log) => Ok(log),
            CapabilityOutcome::Unavailable { .. } => Err(Error::ProviderJobLogUnavailable),
        }
    }

    async fn resolve(&self, reference: &str) -> Result<String> {
        let repository = &self.repository;
        match &self.connection.adapter {
            Adapter::GitHub(adapter) => adapter.ci_resolve(repository, reference).await,
            Adapter::GitLab(adapter) => adapter.ci_resolve(repository, reference).await,
            Adapter::Forgejo(adapter) => adapter.ci_resolve(repository, reference).await,
        }
    }

    pub async fn workflows(&self, reference: &str) -> Result<CiWorkflows> {
        let commit = self.resolve(reference).await?;
        let mut cached = self.listed.lock().await;
        if let Some(listed) = cached.as_ref().filter(|listed| listed.commit == commit) {
            return Ok(listed.clone());
        }
        let listed = self.workflows_at(commit).await?;
        *cached = Some(listed.clone());
        Ok(listed)
    }

    async fn workflows_at(&self, commit: String) -> Result<CiWorkflows> {
        let mut listed = CiWorkflows { commit, ..CiWorkflows::default() };
        let repository = &self.repository;
        let sources = match &self.connection.adapter {
            Adapter::GitHub(adapter) => {
                adapter.ci_workflow_sources(repository, &listed.commit).await?
            }
            Adapter::Forgejo(adapter) => {
                adapter.ci_workflow_sources(repository, &listed.commit).await?
            }
            Adapter::GitLab(adapter) => {
                let source = adapter
                    .ci_pipeline_source(repository, CI_GITLAB_PIPELINE_WORKFLOW, &listed.commit)
                    .await;
                match source {
                    Ok(source) => listed.workflows.push(CiWorkflow {
                        id: CI_GITLAB_PIPELINE_WORKFLOW.to_owned(),
                        name: CI_GITLAB_PIPELINE_WORKFLOW.to_owned(),
                        inputs: parse_pipeline_inputs(&source)?,
                    }),
                    Err(Error::ProviderResponse {
                        status_code: PROVIDER_NOT_FOUND_STATUS, ..
                    }) => {}
                    Err(error) => return Err(error),
                }
                CiWorkflowSources::default()
            }
        };
        if sources.truncated {
            listed.problems.push(TRUNCATED.to_owned());
        }
        for (file, source) in sources.files {
            match parse_workflow(&source) {
                Ok(parsed) => {
                    if let Some(inputs) = parsed.dispatch {
                        let name = match parsed.name {
                            Some(name) => name,
                            None => file.clone(),
                        };
                        listed.workflows.push(CiWorkflow { id: file, name, inputs });
                    }
                }
                Err(error) => listed.problems.push(format!("{file}: {error}")),
            }
        }
        Ok(listed)
    }

    pub async fn start(
        &self,
        workflow: &str,
        reference: &str,
        expected_commit: Option<&str>,
        values: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.permit(CiAction::Start)?;
        let listed = self.workflows(reference).await?;
        if expected_commit.is_some_and(|expected| expected != listed.commit) {
            return Err(refused(MOVED));
        }
        let chosen = listed
            .workflows
            .iter()
            .find(|listed| listed.id == workflow)
            .ok_or_else(|| refused(UNKNOWN_WORKFLOW))?;
        let values = checked_values(&chosen.inputs, values)?;
        let repository = &self.repository;
        let outcome = match &self.connection.adapter {
            Adapter::GitHub(adapter) => {
                adapter.ci_start(repository, workflow, reference, &values).await?
            }
            Adapter::Forgejo(adapter) => {
                adapter.ci_start(repository, workflow, reference, &values).await?
            }
            Adapter::GitLab(adapter) => {
                let mut variables = BTreeMap::new();
                let mut inputs = BTreeMap::new();
                for input in &chosen.inputs {
                    let Some(value) = values.get(&input.name) else {
                        continue;
                    };
                    if input.variable {
                        variables.insert(input.name.clone(), value.clone());
                    } else {
                        let typed = typed_value(&input.kind, value)
                            .ok_or_else(|| refused(UNKNOWN_WORKFLOW))?;
                        inputs.insert(input.name.clone(), typed);
                    }
                }
                adapter.ci_start(repository, reference, &variables, &inputs).await?
            }
        };
        delivered(self.kind(), outcome)
    }

    pub async fn act(&self, action: CiAction, run_id: &str) -> Result<()> {
        self.permit(action)?;
        let repository = &self.repository;
        let kind = self.kind();
        let outcome = match (&self.connection.adapter, action) {
            (Adapter::GitHub(adapter), CiAction::RerunAll) => {
                adapter.ci_rerun(repository, run_id, false).await
            }
            (Adapter::GitHub(adapter), CiAction::RerunFailed) => {
                adapter.ci_rerun(repository, run_id, true).await
            }
            (Adapter::GitHub(adapter), CiAction::Cancel) => {
                adapter.ci_cancel(repository, run_id).await
            }
            (Adapter::GitLab(adapter), CiAction::RerunFailed) => {
                adapter.ci_retry(repository, run_id).await
            }
            (Adapter::GitLab(adapter), CiAction::Cancel) => {
                adapter.ci_cancel(repository, run_id).await
            }
            (Adapter::Forgejo(adapter), CiAction::RerunAll) => {
                adapter.ci_rerun(repository, run_id).await
            }
            (Adapter::Forgejo(adapter), CiAction::Cancel) => {
                adapter.ci_cancel(repository, run_id).await
            }
            (Adapter::GitHub(_), CiAction::Start)
            | (Adapter::GitLab(_), CiAction::Start | CiAction::RerunAll)
            | (Adapter::Forgejo(_), CiAction::Start | CiAction::RerunFailed) => {
                return Err(not_offered(kind));
            }
        };
        match outcome {
            Err(error) if kind == identity::ProviderKind::Forgejo && missing(&error) => {
                if self.run(run_id, None, None).await? == CiRunRead::Gone {
                    return Err(error);
                }
                self.lacking.store(true, Ordering::Relaxed);
                Err(refused(BLOCKED_VERSION))
            }
            outcome => delivered(kind, outcome?),
        }
    }
}
