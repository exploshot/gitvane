use std::collections::BTreeMap;

use gitvane_core::ci_runs::{CiPlan, CiRunRead, CiSession, CiWorkflows, open_ci_session};
use gitvane_core::provider_commands::job_log_dto;
use gitvane_core::repository_pull_requests::repository_branch_ci_insights;
use providers::transport::conditional::ConditionalFetch;
use shared_types::ci_runs::{CiAction, CiRunFilter, CiRunPage, CiRunSnapshot, CiStep};

use super::*;

impl RepositoryRuntime {
    pub fn ci_session(&self, repository: ProviderRepository) -> RuntimeFuture<Arc<CiSession>> {
        self.on_providers(move |providers| async move {
            open_ci_session(providers?.environment.provider().as_ref(), &repository)
                .await
                .map(Arc::new)
        })
    }

    pub fn ci_runs(
        &self,
        session: Arc<CiSession>,
        filter: CiRunFilter,
        page: u32,
        validator: Option<String>,
    ) -> RuntimeFuture<ConditionalFetch<CiRunPage>> {
        run_on(&self.handle, async move { session.runs(&filter, page, validator.as_deref()).await })
    }

    pub fn ci_run(
        &self,
        session: Arc<CiSession>,
        id: String,
        known: Option<Box<CiRunSnapshot>>,
        plan: Option<CiPlan>,
    ) -> RuntimeFuture<CiRunRead> {
        run_on(&self.handle, async move { session.run(&id, known.as_deref(), plan).await })
    }

    pub fn ci_job_log(
        &self,
        session: Arc<CiSession>,
        job_id: String,
        searched: Option<String>,
    ) -> RuntimeFuture<ProviderJobLog> {
        run_on(&self.handle, async move {
            session.job_log(&job_id, searched.as_deref()).await.map(job_log_dto)
        })
    }

    pub fn ci_job_steps(
        &self,
        session: Arc<CiSession>,
        job_id: String,
    ) -> RuntimeFuture<Vec<CiStep>> {
        run_on(&self.handle, async move { session.job_steps(&job_id).await })
    }

    pub fn ci_act(
        &self,
        session: Arc<CiSession>,
        action: CiAction,
        run_id: String,
    ) -> RuntimeFuture<()> {
        run_on(&self.handle, async move { session.act(action, &run_id).await })
    }

    pub fn ci_workflows(
        &self,
        session: Arc<CiSession>,
        reference: String,
    ) -> RuntimeFuture<CiWorkflows> {
        run_on(&self.handle, async move { session.workflows(&reference).await })
    }

    pub fn ci_start(
        &self,
        session: Arc<CiSession>,
        workflow: String,
        reference: String,
        commit: Option<String>,
        values: BTreeMap<String, String>,
    ) -> RuntimeFuture<()> {
        run_on(&self.handle, async move {
            session.start(&workflow, &reference, commit.as_deref(), &values).await
        })
    }

    pub fn repository_branch_ci_insights(
        &self,
        repository: ProviderRepository,
        branch: String,
    ) -> RuntimeFuture<CiInsights> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            repository_branch_ci_insights(
                &providers.environment,
                &providers.cache,
                repository,
                branch,
            )
            .await
        })
    }
}
