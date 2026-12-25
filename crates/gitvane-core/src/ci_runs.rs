use std::collections::BTreeMap;
use std::sync::Arc;

use providers::contract::{dto as domain, identity};
use providers::transport::conditional::ConditionalFetch;
use shared_errors::{Error, PROVIDER_NOT_FOUND_STATUS, Result};
use shared_types::ci_runs::{
    CiAction, CiActionSupport, CiBlocked, CiJobPlan, CiRunDetail, CiRunFilter, CiRunPage,
    CiWorkflow,
};
use shared_types::provider::ProviderRepository;
use workspace_runtime::ci_workflow::{
    checked_values, link_needs, parse_pipeline_inputs, parse_workflow,
};

use crate::provider_adapter::Adapter;
use crate::provider_commands::{repository_identity, resolve_current_provider_repository};
use crate::provider_service::{Connection, ProviderService};

pub const CI_GITLAB_PIPELINE_WORKFLOW: &str = ".gitlab-ci.yml";

const BLOCKED_PROVIDER: &str = "This provider does not offer this CI action";
const BLOCKED_SIGN_IN: &str = "This account is signed in with read-only permissions";
const BLOCKED_ACCESS: &str = "This account has no write access to the repository";
const UNKNOWN_WORKFLOW: &str = "The workflow cannot be started on this branch or tag";

pub fn ci_blocked_reason(blocked: CiBlocked) -> &'static str {
    match blocked {
        CiBlocked::Provider => BLOCKED_PROVIDER,
        CiBlocked::ReadOnlySignIn => BLOCKED_SIGN_IN,
        CiBlocked::NoWriteAccess => BLOCKED_ACCESS,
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
    Fresh { detail: CiRunDetail, plan: CiPlan, validator: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
pub struct CiWorkflows {
    pub workflows: Vec<CiWorkflow>,
    pub problems: Vec<String>,
}

pub struct CiSession {
    connection: Arc<Connection>,
    repository: identity::RepositoryIdentity,
    pub support: CiActionSupport,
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
        identity::ProviderKind::Forgejo => CiActionSupport {
            rerun_all: absent,
            rerun_failed: absent,
            cancel: absent,
            logs: absent,
            ..writes
        },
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
    Ok(CiSession { connection, repository: identity, support })
}

impl CiSession {
    pub fn kind(&self) -> identity::ProviderKind {
        self.connection.adapter.scope().instance().kind()
    }

    fn permit(&self, action: CiAction) -> Result<()> {
        match self.support.blocked(action) {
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
        validator: Option<&str>,
        known_plan: Option<CiPlan>,
    ) -> Result<CiRunRead> {
        let repository = &self.repository;
        let fetched = match &self.connection.adapter {
            Adapter::GitHub(adapter) => adapter.ci_run(repository, id, validator).await,
            Adapter::GitLab(adapter) => adapter.ci_run(repository, id, validator).await,
            Adapter::Forgejo(adapter) => adapter.ci_run(repository, id, validator).await,
        };
        match fetched {
            Ok(ConditionalFetch::NotModified { .. }) => Ok(CiRunRead::Unchanged),
            Ok(ConditionalFetch::Fresh { value: mut detail, validator, .. }) => {
                let plan = match known_plan {
                    Some(plan) => plan,
                    None => self.plan(&detail).await,
                };
                link_needs(&mut detail.jobs, &plan.jobs);
                Ok(CiRunRead::Fresh { detail, plan, validator })
            }
            Err(Error::ProviderResponse { status_code: PROVIDER_NOT_FOUND_STATUS, .. }) => {
                Ok(CiRunRead::Gone)
            }
            Err(error) => Err(error),
        }
    }

    async fn plan(&self, detail: &CiRunDetail) -> CiPlan {
        let Some(path) = detail.run.workflow_path.as_deref() else {
            return CiPlan::default();
        };
        match self.planned_jobs(path, &detail.run.head_oid).await {
            Ok(jobs) => CiPlan { jobs, problem: None },
            Err(error) => CiPlan { jobs: Vec::new(), problem: Some(error.to_string()) },
        }
    }

    async fn planned_jobs(&self, path: &str, revision: &str) -> Result<Vec<CiJobPlan>> {
        let source = match &self.connection.adapter {
            Adapter::GitHub(adapter) => {
                adapter.ci_workflow_source(&self.repository, path, revision).await?
            }
            Adapter::Forgejo(adapter) => adapter
                .ci_workflow_sources(&self.repository, revision)
                .await?
                .remove(path)
                .ok_or_else(|| refused(UNKNOWN_WORKFLOW))?,
            Adapter::GitLab(_) => return Ok(Vec::new()),
        };
        Ok(parse_workflow(&source)?.jobs)
    }

    pub async fn job_log(
        &self,
        job_id: &str,
        search_query: Option<&str>,
    ) -> Result<domain::JobLog> {
        self.connection.adapter.job_log(&self.repository, job_id, search_query).await
    }

    pub async fn workflows(&self, revision: &str) -> Result<CiWorkflows> {
        let sources = match &self.connection.adapter {
            Adapter::GitHub(adapter) => {
                adapter.ci_workflow_sources(&self.repository, revision).await?
            }
            Adapter::Forgejo(adapter) => {
                adapter.ci_workflow_sources(&self.repository, revision).await?
            }
            Adapter::GitLab(adapter) => {
                return match adapter.ci_pipeline_source(&self.repository, revision).await {
                    Ok(source) => Ok(CiWorkflows {
                        workflows: vec![CiWorkflow {
                            id: CI_GITLAB_PIPELINE_WORKFLOW.to_owned(),
                            name: CI_GITLAB_PIPELINE_WORKFLOW.to_owned(),
                            inputs: parse_pipeline_inputs(&source)?,
                        }],
                        problems: Vec::new(),
                    }),
                    Err(Error::ProviderResponse {
                        status_code: PROVIDER_NOT_FOUND_STATUS, ..
                    }) => Ok(CiWorkflows::default()),
                    Err(error) => Err(error),
                };
            }
        };
        let mut listed = CiWorkflows::default();
        for (file, source) in sources {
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
        values: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.permit(CiAction::Start)?;
        let listed = self.workflows(reference).await?;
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
                let (variables, inputs): (BTreeMap<_, _>, BTreeMap<_, _>) =
                    values.into_iter().partition(|(name, _)| {
                        chosen.inputs.iter().any(|input| input.variable && &input.name == name)
                    });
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
                adapter.ci_rerun(repository, run_id, false).await?
            }
            (Adapter::GitHub(adapter), CiAction::RerunFailed) => {
                adapter.ci_rerun(repository, run_id, true).await?
            }
            (Adapter::GitHub(adapter), CiAction::Cancel) => {
                adapter.ci_cancel(repository, run_id).await?
            }
            (Adapter::GitLab(adapter), CiAction::RerunFailed) => {
                adapter.ci_retry(repository, run_id).await?
            }
            (Adapter::GitLab(adapter), CiAction::Cancel) => {
                adapter.ci_cancel(repository, run_id).await?
            }
            (Adapter::GitHub(_), CiAction::Start)
            | (Adapter::GitLab(_), CiAction::Start | CiAction::RerunAll)
            | (Adapter::Forgejo(_), _) => return Err(not_offered(kind)),
        };
        delivered(kind, outcome)
    }
}
