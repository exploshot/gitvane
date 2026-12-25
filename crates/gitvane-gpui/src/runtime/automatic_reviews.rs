use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitvane_core::antigravity;
use gitvane_core::automatic_reviews::{AutomaticReviews, ReviewOutcome, prepare};
use gitvane_core::dashboard_pull_requests::load_pull_request_scan;
use gitvane_core::notifications::PullRequestFact;
use shared_errors::{Error, Result};
use shared_types::automatic_review::StoredAutomaticReview;
use shared_types::multiplan::ProviderPrIdentity;
use store::{RecordId, SqlStore};
use tokio::sync::Mutex;
use workspace_runtime::automatic_review::{
    automatic_review_settings, cancel_review, default_review_settings, forget_muted_patterns,
    mark_not_useful, repository_review_settings, review_again, running_reviews,
    set_default_review_settings, set_repository_review_settings, stored_review,
};

use super::{
    RepositoryRuntime, RuntimeFuture, is_remote_path, repository_path_str, resolve_run_services,
    run_blocking,
};
use crate::model::{
    LoadedReview, ReviewSettingsLoad, ReviewSettingsSave, ReviewSettingsScope, ReviewTarget,
    run_accounts,
};

const AUTOMATIC_REVIEW_OPERATION: &str = "automatic review";

pub fn load_review_settings(
    store: &SqlStore,
    common: Option<&Path>,
    scope: ReviewSettingsScope,
) -> Result<ReviewSettingsLoad> {
    let registry = store.load_configured_account_registry()?;
    let data_directory = workspace_runtime::app_data::app_data_dir()?;
    Ok(ReviewSettingsLoad {
        scope,
        own: match common {
            Some(common) => repository_review_settings(store, common)?,
            None => None,
        },
        default: default_review_settings(store)?,
        accounts: run_accounts(&registry, antigravity::availability(&data_directory)?),
    })
}

pub fn save_review_settings(
    store: &SqlStore,
    common: Option<&Path>,
    save: ReviewSettingsSave,
) -> Result<()> {
    match (save, common) {
        (ReviewSettingsSave::Defaults(settings), _) => {
            set_default_review_settings(store, &settings)
        }
        (ReviewSettingsSave::Repository(settings), Some(common)) => {
            set_repository_review_settings(store, common, settings)
        }
        (ReviewSettingsSave::ForgetMuted, Some(common)) => forget_muted_patterns(store, common),
        (ReviewSettingsSave::Repository(_) | ReviewSettingsSave::ForgetMuted, None) => {
            Err(Error::Validation { reason: crate::copy::REPOSITORY_UNAVAILABLE.to_owned() })
        }
    }
}

impl RepositoryRuntime {
    fn common_directory(&self, path: &Path) -> Result<PathBuf> {
        Ok(self.session.repository_scope().admit(path)?.common().to_path_buf())
    }

    fn on_repository<T: Send + 'static>(
        &self,
        path: PathBuf,
        work: impl FnOnce(&RepositoryRuntime, &SqlStore, &Path) -> Result<T> + Send + 'static,
    ) -> RuntimeFuture<T> {
        let runtime = self.clone();
        self.on_session(move |session| async move {
            run_blocking(AUTOMATIC_REVIEW_OPERATION, move || {
                let common = runtime.common_directory(&path)?;
                work(&runtime, &session.store(), &common)
            })
            .await
        })
    }

    pub fn review_settings(&self, path: PathBuf) -> RuntimeFuture<ReviewSettingsLoad> {
        let location = path.clone();
        self.on_repository(path, move |runtime, store, common| {
            let services = resolve_run_services(&runtime.run_services, &runtime.session)?;
            let choice = services.repository_choice(&repository_path_str(&location)?)?;
            load_review_settings(store, Some(common), ReviewSettingsScope::Repository { choice })
        })
    }

    pub fn save_repository_review_settings(
        &self,
        path: PathBuf,
        save: ReviewSettingsSave,
    ) -> RuntimeFuture<()> {
        self.on_repository(path, |_, store, common| save_review_settings(store, Some(common), save))
    }

    pub fn mark_review_note_not_useful(
        &self,
        path: PathBuf,
        pull_request: ProviderPrIdentity,
        finding: String,
    ) -> RuntimeFuture<()> {
        self.on_repository(path, move |_, store, common| {
            mark_not_useful(store, common, &pull_request, &finding)
        })
    }

    pub fn review_note_again(
        &self,
        path: PathBuf,
        pull_request: ProviderPrIdentity,
        reviews: Arc<Mutex<AutomaticReviews>>,
    ) -> RuntimeFuture<()> {
        let identity = pull_request.clone();
        let reopening = self
            .on_repository(path, move |_, store, common| review_again(store, common, &identity));
        Box::pin(async move {
            reopening.await?;
            reviews.lock().await.offer_again(&pull_request);
            Ok(())
        })
    }

    pub fn automatic_review(
        &self,
        path: PathBuf,
        target: &ReviewTarget,
    ) -> RuntimeFuture<Option<LoadedReview>> {
        let (connection_id, remote_id, number) =
            (target.connection_id.clone(), target.remote_id.clone(), target.number);
        let providers = self.providers();
        let runtime = self.clone();
        self.on_session(move |session| async move {
            if is_remote_path(&path) {
                return Ok(None);
            }
            let environment = providers?.environment;
            let Some(account) = environment.provider().connected_account_id(&connection_id).await
            else {
                return Ok(None);
            };
            let store = session.store();
            let Some(repository) = store
                .find_provider_repository_by_remote_id(
                    RecordId::parse(&account)?,
                    remote_id.clone(),
                )
                .await?
            else {
                return Ok(None);
            };
            let number = i32::try_from(number).map_err(|_| Error::Validation {
                reason: crate::copy::REVIEW_REPOSITORY_UNRESOLVED.to_owned(),
            })?;
            let Some(record) = store
                .find_pull_request_by_provider_repository_and_number(repository.id, number)
                .await?
            else {
                return Ok(None);
            };
            let pull_request = ProviderPrIdentity {
                provider_account_id: account,
                repository_remote_id: remote_id,
                remote_pull_request_id: record.remote_pull_request_id,
            };
            run_blocking(AUTOMATIC_REVIEW_OPERATION, move || {
                let common = runtime.common_directory(&path)?;
                let settings = automatic_review_settings(&store, &common)?;
                Ok(Some(LoadedReview {
                    enabled: settings.prepare_requested || settings.check_own,
                    review: stored_review(&store, &common, &pull_request)?,
                    pull_request,
                }))
            })
            .await
        })
    }

    pub fn due_automatic_reviews(
        &self,
        reviews: Arc<Mutex<AutomaticReviews>>,
    ) -> RuntimeFuture<Vec<PullRequestFact>> {
        let providers = self.providers();
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let services = || resolve_run_services(&cell, &session);
            if let Err(error) = reviews.lock().await.tidy(&session, services).await {
                tracing::warn!(%error, "what old automatic reviews left was not removed");
            }
            let environment = providers?.environment;
            let scan = load_pull_request_scan(&environment).await?;
            let now_ms = jiff::Timestamp::now().as_millisecond();
            reviews.lock().await.due(&environment, &scan, now_ms).await
        })
    }

    pub fn prepare_automatic_review(
        &self,
        fact: PullRequestFact,
        on_start: impl Fn(&StoredAutomaticReview) + Send + Sync + 'static,
    ) -> RuntimeFuture<ReviewOutcome> {
        let providers = self.providers();
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let environment = providers?.environment;
            let services = resolve_run_services(&cell, &session)?;
            prepare(&environment, &session, &services, &fact, on_start).await
        })
    }

    pub fn running_automatic_reviews(&self) -> RuntimeFuture<Vec<(String, StoredAutomaticReview)>> {
        self.on_session(move |session| async move {
            run_blocking(AUTOMATIC_REVIEW_OPERATION, move || running_reviews(&session.store()))
                .await
        })
    }

    pub fn cancel_automatic_review(&self, pull_request: ProviderPrIdentity) -> RuntimeFuture<()> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let services = resolve_run_services(&cell, &session)?;
            for (common, review) in running_reviews(&session.store())? {
                if review.pull_request == pull_request {
                    cancel_review(&services, Path::new(&common), &pull_request).await?;
                }
            }
            Ok(())
        })
    }
}
