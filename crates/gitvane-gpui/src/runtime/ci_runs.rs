use std::collections::BTreeMap;

use gitvane_core::ci_runs::{CiPlan, CiRunRead, CiSession, CiWorkflows, open_ci_session};
use gitvane_core::provider_commands::job_log_dto;
use gitvane_core::repository_pull_requests::repository_branch_ci_insights;
use gitvane_core::stored_reads::{StoredLog, bounded_log, now_millis, sign_in_needed};
use providers::transport::conditional::ConditionalFetch;
use shared_types::ci_runs::{CiAction, CiRunDetail, CiRunFilter, CiRunPage, CiRunSnapshot, CiStep};
use shared_types::provider::ProviderJobLogLine;

use crate::model::times::{MILLIS_PER_SECOND, stored_age, stored_notice};

use super::*;
use crate::copy;

pub struct CiLogRequest {
    pub job_id: String,
    pub searched: Option<String>,
    pub finished_at: Option<i64>,
}

fn stored_job_log(stored: Stored<StoredLog>, error: Option<&Error>) -> Result<ProviderJobLog> {
    let age = stored_age(stored.fetched_at_millis, now_millis()? / MILLIS_PER_SECOND);
    let sign_in = error.is_some_and(sign_in_needed);
    let (_, _, mut log) = stored.value;
    if let Some(text) = stored_notice(sign_in, Some(age)) {
        log.lines.insert(0, ProviderJobLogLine { number: 0, text });
    }
    Ok(log)
}

impl RepositoryRuntime {
    pub fn ci_session(&self, repository: ProviderRepository) -> RuntimeFuture<Arc<CiSession>> {
        self.on_provider(move |provider| async move {
            open_ci_session(provider.as_ref(), &repository).await.map(Arc::new)
        })
    }

    pub fn stored_ci_runs(
        &self,
        repository: ProviderRepository,
        filter: CiRunFilter,
    ) -> RuntimeFuture<Option<Stored<CiRunPage>>> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let item = StoredItem::CiRuns(filter);
            stored_reads::load(environment.store(), environment.provider(), &repository, &item)
                .await
        })
    }

    pub fn stored_ci_run(
        &self,
        repository: ProviderRepository,
        id: String,
    ) -> RuntimeFuture<Option<Stored<CiRunDetail>>> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let item = StoredItem::CiRun(id);
            stored_reads::load(environment.store(), environment.provider(), &repository, &item)
                .await
        })
    }

    pub fn ci_runs(
        &self,
        session: Arc<CiSession>,
        filter: CiRunFilter,
        page: u32,
        validator: Option<String>,
        faults: CacheFaults,
    ) -> RuntimeFuture<ConditionalFetch<CiRunPage>> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let fetched = session.runs(&filter, page, validator.as_deref()).await?;
            if let ConditionalFetch::Fresh { value, .. } = &fetched
                && page <= 1
                && let Err(error) = stored_reads::keep(
                    environment.store(),
                    environment.provider(),
                    session.source(),
                    &StoredItem::CiRuns(filter),
                    value,
                )
                .await
            {
                report_fault(&faults, copy::STORED_COPY_WRITE_FAILED.as_str(), error)?;
            }
            Ok(fetched)
        })
    }

    pub fn ci_run(
        &self,
        session: Arc<CiSession>,
        id: String,
        known: Option<Box<CiRunSnapshot>>,
        plan: Option<CiPlan>,
        faults: CacheFaults,
    ) -> RuntimeFuture<CiRunRead> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let read = session.run(&id, known.as_deref(), plan).await?;
            if let CiRunRead::Fresh { snapshot, .. } = &read
                && snapshot.detail.problem.is_none()
                && let Err(error) = stored_reads::keep(
                    environment.store(),
                    environment.provider(),
                    session.source(),
                    &StoredItem::CiRun(id),
                    &snapshot.detail,
                )
                .await
            {
                report_fault(&faults, copy::STORED_COPY_WRITE_FAILED.as_str(), error)?;
            }
            Ok(read)
        })
    }

    pub fn ci_job_log(
        &self,
        repository: ProviderRepository,
        session: Option<Arc<CiSession>>,
        request: CiLogRequest,
        faults: CacheFaults,
    ) -> RuntimeFuture<ProviderJobLog> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let (sql, service) = (environment.store(), environment.provider());
            let CiLogRequest { job_id, searched, finished_at } = request;
            let item = StoredItem::CiLog(job_id.clone());
            let loaded: Result<Option<Stored<StoredLog>>> =
                stored_reads::load(sql, service, &repository, &item).await;
            let stored = match loaded {
                Ok(stored) => stored,
                Err(error) => {
                    report_fault(&faults, copy::STORED_COPY_READ_FAILED.as_str(), error)?;
                    None
                }
            };
            let stored = match stored {
                Some(stored)
                    if searched.is_none()
                        && finished_at.is_some()
                        && stored.value.0 == finished_at
                        && !stored.value.1 =>
                {
                    return stored_job_log(stored, None);
                }
                other => other,
            };
            let live = async {
                let session = match session {
                    Some(session) => session,
                    None => Arc::new(open_ci_session(service.as_ref(), &repository).await?),
                };
                session.job_log(&job_id, searched.as_deref()).await.map(job_log_dto)
            }
            .await;
            match live {
                Ok(log) => {
                    if searched.is_none() {
                        let (cut, tail) = bounded_log(log.clone());
                        let kept = (finished_at, cut, tail);
                        if let Err(error) =
                            stored_reads::keep(sql, service, &repository, &item, kept).await
                        {
                            report_fault(&faults, copy::STORED_COPY_WRITE_FAILED.as_str(), error)?;
                        }
                    }
                    Ok(log)
                }
                Err(error) => match stored {
                    Some(stored) => {
                        let log = stored_job_log(stored, Some(&error))?;
                        report_fault(&faults, copy::CI_LOAD_FAILED.as_str(), error)?;
                        Ok(log)
                    }
                    None => Err(error),
                },
            }
        })
    }

    pub fn ci_job_steps(
        &self,
        session: Arc<CiSession>,
        job_id: String,
    ) -> RuntimeFuture<Vec<CiStep>> {
        run_on(&self.handle, async move { session.job_steps(&job_id).await })
    }

    pub fn check_job_steps(
        &self,
        repository: ProviderRepository,
        job_id: String,
    ) -> RuntimeFuture<Vec<CiStep>> {
        self.on_provider(move |provider| async move {
            open_ci_session(provider.as_ref(), &repository).await?.job_steps(&job_id).await
        })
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
