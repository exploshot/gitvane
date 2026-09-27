use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use providers::review_repository::{CachedReviewRepository, ReviewRepositoryIdentity};
use shared_errors::{Error, ReviewRepositoryRejection};
use shared_types::{
    ReviewAnalysis, ReviewAnalysisScope, ReviewRepositoryPhase, ReviewRepositoryProgress,
};
use tauri::ipc::Channel;
use tokio::sync::OnceCell;
use workspace_runtime::repository_scope::RepositoryAdmission;

use crate::error::IpcError;
use crate::ipc::dispatch::managed_review::{
    find_review_sandbox, new_review_control, open_review_root, open_review_sandbox,
    prepare_review_sandbox, run_review_sandbox, run_review_sandbox_controlled, CredentialSource,
    ManagedReviewControl, ManagedReviewLease, ManagedReviewRequest, ManagedReviewRoot,
};
use crate::ipc::dispatch::{
    admitted_worktree_for_common_directory, repository_scope, scheduler, GitOperationKind,
    JobContext,
};
use crate::provider_commands::Connection;

#[cfg(debug_assertions)]
pub type PreparationDriver = dyn Fn(
        &ManagedReviewRoot,
        &ManagedReviewRequest,
        &ManagedReviewControl,
    ) -> shared_errors::Result<ManagedReviewLease>
    + Send
    + Sync;

const MAX_CACHED_CARD_ANALYSES: usize = 4;
const CARD_SLOT_CACHE_AND_CALLER_OWNERS: usize = 2;

pub(crate) struct CachedCardAnalysis {
    pub(crate) analysis: Arc<ReviewAnalysis>,
    pub(crate) publication: store::ReviewPublicationBaseline,
}

#[cfg(debug_assertions)]
pub type CardAnalysisLoadHook = dyn Fn(
        ReviewAnalysisScope,
    )
        -> std::pin::Pin<Box<dyn std::future::Future<Output = shared_errors::Result<()>> + Send>>
    + Send
    + Sync;

struct CardAnalysisSlot {
    scope: ReviewAnalysisScope,
    publication: store::ReviewPublicationBaseline,
    value: OnceCell<Option<Arc<CachedCardAnalysis>>>,
}

pub struct ReviewRepositoryService {
    card_analyses: Arc<Mutex<VecDeque<Arc<CardAnalysisSlot>>>>,
    #[cfg(debug_assertions)]
    card_analysis_load_hook: Option<Arc<CardAnalysisLoadHook>>,
    app_data_dir: PathBuf,
    #[cfg(debug_assertions)]
    preparer: Option<Arc<PreparationDriver>>,
    #[cfg(debug_assertions)]
    opener: Option<Arc<PreparationDriver>>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ReviewLinkIdentity {
    link_id: store::RecordId,
    local_repository_id: store::RecordId,
    canonical_git_dir: String,
}

struct PreparationCancellation(ManagedReviewControl);

impl Drop for PreparationCancellation {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub(crate) enum ResolvedReviewRepository {
    Linked {
        admission: RepositoryAdmission,
        link_identity: ReviewLinkIdentity,
    },
    Managed {
        lease: Arc<ManagedReviewLease>,
        root: Arc<ManagedReviewRoot>,
        request: Arc<ManagedReviewRequest>,
        scope: ReviewAnalysisScope,
    },
}

pub(crate) fn refused(reason: ReviewRepositoryRejection) -> Error {
    Error::ReviewRepository { reason }
}

pub(crate) fn progress(
    channel: &Channel<ReviewRepositoryProgress>,
    phase: ReviewRepositoryPhase,
) -> Result<(), IpcError> {
    channel
        .send(ReviewRepositoryProgress { phase })
        .map_err(|_| IpcError::from(refused(ReviewRepositoryRejection::Interrupted)))
}

pub(crate) async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> shared_errors::Result<T> + Send + 'static,
) -> shared_errors::Result<T> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| refused(ReviewRepositoryRejection::Interrupted))?
}

pub(crate) async fn linked_repository(
    store: &store::SqlStore,
    repository_id: &store::RecordId,
) -> shared_errors::Result<Option<ResolvedReviewRepository>> {
    let Some(link) =
        store.find_repository_provider_link_by_provider_repository(repository_id.clone()).await?
    else {
        return Ok(None);
    };
    let local = store
        .find_repository(link.local_repository_id.clone())
        .await?
        .ok_or_else(|| refused(ReviewRepositoryRejection::IdentityMismatch))?;
    let path = admitted_worktree_for_common_directory(Path::new(local.canonical_git_dir.as_str()))?;
    let admission = repository_scope().admit(&path)?;
    Ok(Some(ResolvedReviewRepository::Linked {
        admission,
        link_identity: ReviewLinkIdentity {
            link_id: link.id,
            local_repository_id: local.id,
            canonical_git_dir: local.canonical_git_dir.as_str().to_owned(),
        },
    }))
}

pub(crate) fn managed_identity(
    connection: &Connection,
    account: &store::ProviderAccountRecord,
    repository: &store::ProviderRepositoryRecord,
) -> shared_errors::Result<ReviewRepositoryIdentity> {
    let scope = connection.adapter.scope();
    if scope.account().as_str() != account.remote_account_id
        || repository.provider_account_id != account.id
    {
        return Err(refused(ReviewRepositoryRejection::IdentityMismatch));
    }
    let cached = CachedReviewRepository {
        scope: scope.clone(),
        host: account.host.as_str().to_owned(),
        remote_id: repository.remote_repository_id.clone(),
        full_path: repository.full_path.clone(),
    };
    let identity = providers::contract::identity::RepositoryIdentity::new(
        scope.clone(),
        providers::contract::identity::RemoteRepositoryId::new(&cached.remote_id)?,
        providers::contract::identity::RepositoryLocator::parse(&cached.full_path)?,
    );
    let full_path = identity.locator().full_path();
    let segments: Vec<_> = full_path.split('/').collect();
    let web_url = scope.instance().web_origin().resolve(&segments, &[])?;
    ReviewRepositoryIdentity::derive(&cached, scope, &identity, web_url.as_str())
}

impl ReviewRepositoryService {
    pub fn new(app_data_dir: PathBuf) -> Self {
        Self {
            app_data_dir,
            card_analyses: Arc::new(Mutex::new(VecDeque::new())),
            #[cfg(debug_assertions)]
            card_analysis_load_hook: None,
            #[cfg(debug_assertions)]
            preparer: None,
            #[cfg(debug_assertions)]
            opener: None,
        }
    }

    #[cfg(debug_assertions)]
    pub fn with_preparer(app_data_dir: PathBuf, preparer: Arc<PreparationDriver>) -> Self {
        Self {
            app_data_dir,
            card_analyses: Arc::new(Mutex::new(VecDeque::new())),
            #[cfg(debug_assertions)]
            card_analysis_load_hook: None,
            preparer: Some(preparer),
            opener: None,
        }
    }

    #[cfg(debug_assertions)]
    pub fn with_opener(mut self, opener: Arc<PreparationDriver>) -> Self {
        self.opener = Some(opener);
        self
    }

    #[cfg(debug_assertions)]
    pub fn with_card_analysis_load_hook(mut self, hook: Arc<CardAnalysisLoadHook>) -> Self {
        self.card_analysis_load_hook = Some(hook);
        self
    }

    #[cfg(test)]
    pub(crate) fn card_analysis_cache_size(&self) -> shared_errors::Result<usize> {
        self.card_analyses
            .lock()
            .map(|cache| cache.len())
            .map_err(|_| refused(ReviewRepositoryRejection::StorageUnavailable))
    }

    pub(crate) async fn card_analysis(
        &self,
        store: &Arc<store::SqlStore>,
        scope: &ReviewAnalysisScope,
    ) -> shared_errors::Result<Option<Arc<CachedCardAnalysis>>> {
        let publication = store.snapshot_review_publication(card_selector(scope)).await?;
        let slot = {
            let mut cache = self
                .card_analyses
                .lock()
                .map_err(|_| refused(ReviewRepositoryRejection::StorageUnavailable))?;
            cache.retain(|slot| {
                slot.value.get().is_some()
                    || Arc::strong_count(slot) >= CARD_SLOT_CACHE_AND_CALLER_OWNERS
            });
            match cache.iter().find(|slot| slot.scope == *scope && slot.publication == publication)
            {
                Some(slot) => Arc::clone(slot),
                None => {
                    cache.retain(|slot| {
                        slot.value.get().is_none()
                            || slot.scope.provider_repository_id != scope.provider_repository_id
                            || slot.scope.pull_request_id != scope.pull_request_id
                    });
                    while cache.iter().filter(|slot| slot.value.get().is_some()).count()
                        >= MAX_CACHED_CARD_ANALYSES
                    {
                        let index =
                            cache.iter().position(|slot| slot.value.get().is_some()).ok_or_else(
                                || refused(ReviewRepositoryRejection::StorageUnavailable),
                            )?;
                        cache.remove(index);
                    }
                    let slot = Arc::new(CardAnalysisSlot {
                        scope: scope.clone(),
                        publication,
                        value: OnceCell::new(),
                    });
                    cache.push_back(Arc::clone(&slot));
                    slot
                }
            }
        };
        if let Some(value) = slot.value.get() {
            return Ok(value.clone());
        }
        let store = Arc::clone(store);
        let scope = scope.clone();
        let cache = Arc::clone(&self.card_analyses);
        #[cfg(debug_assertions)]
        let hook = self.card_analysis_load_hook.clone();
        tokio::spawn(async move {
            let result = slot
                .value
                .get_or_try_init(|| async {
                    #[cfg(debug_assertions)]
                    if let Some(hook) = hook {
                        hook(scope.clone()).await?;
                    }
                    let Some(analysis) = store.get_review_analysis(scope.clone()).await? else {
                        return Ok(None);
                    };
                    if store.snapshot_review_publication(card_selector(&scope)).await?
                        != slot.publication
                    {
                        return Ok(None);
                    }
                    Ok(Some(Arc::new(CachedCardAnalysis {
                        analysis: Arc::new(analysis),
                        publication: slot.publication.clone(),
                    })))
                })
                .await
                .cloned();
            let mut cache =
                cache.lock().map_err(|_| refused(ReviewRepositoryRejection::StorageUnavailable))?;
            if result.is_err() && Arc::strong_count(&slot) == CARD_SLOT_CACHE_AND_CALLER_OWNERS {
                cache.retain(|entry| !Arc::ptr_eq(entry, &slot));
            }
            while cache.iter().filter(|slot| slot.value.get().is_some()).count()
                > MAX_CACHED_CARD_ANALYSES
            {
                let index = cache
                    .iter()
                    .position(|slot| slot.value.get().is_some())
                    .ok_or_else(|| refused(ReviewRepositoryRejection::StorageUnavailable))?;
                cache.remove(index);
            }
            result
        })
        .await
        .map_err(|_| refused(ReviewRepositoryRejection::Interrupted))?
    }

    pub(crate) async fn open(
        &self,
        request: ManagedReviewRequest,
        scope: ReviewAnalysisScope,
        context: JobContext,
    ) -> shared_errors::Result<ResolvedReviewRepository> {
        let app_data_dir = self.app_data_dir.clone();
        #[cfg(debug_assertions)]
        let opener = self.opener.clone();
        blocking(move || {
            context.checkpoint()?;
            let root = Arc::new(open_review_root(&app_data_dir)?);
            let control =
                ManagedReviewControl::with_checkpoint(Arc::new(move || context.checkpoint()));
            #[cfg(debug_assertions)]
            let lease = match opener {
                Some(driver) => driver(&root, &request, &control)?,
                None => open_review_sandbox(&root, &request, &control)?,
            };
            #[cfg(not(debug_assertions))]
            let lease = open_review_sandbox(&root, &request, &control)?;
            Ok(ResolvedReviewRepository::Managed {
                lease: Arc::new(lease),
                root,
                request: Arc::new(request),
                scope,
            })
        })
        .await
    }

    pub(crate) async fn find(
        &self,
        request: ManagedReviewRequest,
        scope: ReviewAnalysisScope,
    ) -> Result<Option<ResolvedReviewRepository>, IpcError> {
        let app_data_dir = self.app_data_dir.clone();
        blocking(move || {
            let root = Arc::new(open_review_root(&app_data_dir)?);
            let Some(lease) = find_review_sandbox(&root, &request)? else {
                return Ok(None);
            };
            Ok(Some(ResolvedReviewRepository::Managed {
                lease: Arc::new(lease),
                root,
                request: Arc::new(request),
                scope,
            }))
        })
        .await
        .map_err(IpcError::from)
    }

    pub(crate) async fn prepare(
        &self,
        request: ManagedReviewRequest,
        scope: ReviewAnalysisScope,
        credentials: Arc<dyn CredentialSource>,
    ) -> Result<ResolvedReviewRepository, IpcError> {
        let app_data_dir = self.app_data_dir.clone();
        let cancellation = PreparationCancellation(new_review_control());
        let control = cancellation.0.clone();
        #[cfg(debug_assertions)]
        let preparer = self.preparer.clone();
        let result = blocking(move || {
            let root = Arc::new(open_review_root(&app_data_dir)?);
            #[cfg(debug_assertions)]
            let lease = match preparer {
                Some(driver) => driver(&root, &request, &control)?,
                None => prepare_review_sandbox(&root, &request, credentials.as_ref(), &control)?,
            };
            #[cfg(not(debug_assertions))]
            let lease = prepare_review_sandbox(&root, &request, credentials.as_ref(), &control)?;
            Ok(ResolvedReviewRepository::Managed {
                lease: Arc::new(lease),
                root,
                request: Arc::new(request),
                scope,
            })
        })
        .await;
        drop(cancellation);
        result.map_err(IpcError::from)
    }
}

impl ResolvedReviewRepository {
    pub(crate) fn path_string(&self) -> shared_errors::Result<String> {
        self.path()
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| refused(ReviewRepositoryRejection::UnsafeDirectory))
    }

    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Linked { admission, .. } => admission.local(),
            Self::Managed { lease, .. } => lease.path(),
        }
    }

    pub(crate) fn same_identity(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Linked { admission: left, link_identity: left_link },
                Self::Linked { admission: right, link_identity: right_link },
            ) => {
                left_link == right_link
                    && left.local() == right.local()
                    && left.common() == right.common()
            }
            (
                Self::Managed { request: left, scope: left_scope, lease: left_lease, .. },
                Self::Managed { request: right, scope: right_scope, lease: right_lease, .. },
            ) => {
                left.key == right.key
                    && left.remote.url() == right.remote.url()
                    && left_scope == right_scope
                    && left_lease.path() == right_lease.path()
            }
            _ => false,
        }
    }

    pub(crate) async fn run<T: serde::Serialize + Send + 'static>(
        self: &Arc<Self>,
        operation: impl FnOnce(&Path) -> shared_errors::Result<T> + Send + 'static,
    ) -> Result<T, IpcError> {
        self.run_checked(false, move |path, _| operation(path)).await
    }

    pub(crate) async fn analyzed(self: &Arc<Self>) -> Result<(), IpcError> {
        self.run_checked(true, |_, _| Ok(())).await
    }

    pub(crate) async fn run_in_context<T: Send + 'static>(
        self: &Arc<Self>,
        context: JobContext,
        operation: impl FnOnce(&Path, &JobContext) -> shared_errors::Result<T> + Send + 'static,
    ) -> shared_errors::Result<T> {
        let repository = Arc::clone(self);
        blocking(move || {
            context.checkpoint()?;
            match repository.as_ref() {
                Self::Linked { admission, .. } => {
                    repository_scope().validate_repository_admission(admission)?;
                    admission.with_binding(|| {
                        context.checkpoint()?;
                        operation(repository.path(), &context)
                    })
                }
                Self::Managed { root, request, .. } => {
                    let checkpoint = context.clone();
                    let control = ManagedReviewControl::with_checkpoint(Arc::new(move || {
                        checkpoint.checkpoint()
                    }));
                    run_review_sandbox_controlled(root, request, &control, |path| {
                        context.checkpoint()?;
                        if path != repository.path() {
                            return Err(refused(ReviewRepositoryRejection::IdentityMismatch));
                        }
                        operation(path, &context)
                    })
                }
            }
        })
        .await
    }

    async fn run_checked<T: serde::Serialize + Send + 'static>(
        self: &Arc<Self>,
        successful_analysis: bool,
        operation: impl FnOnce(&Path, &JobContext) -> shared_errors::Result<T> + Send + 'static,
    ) -> Result<T, IpcError> {
        let repository = Arc::clone(self);
        let repository_key = match self.as_ref() {
            Self::Linked { admission, .. } => admission.common().to_path_buf(),
            Self::Managed { lease, .. } => lease.path().to_path_buf(),
        };
        scheduler()
            .run(GitOperationKind::Read, Some(repository_key), None, move |context| {
                context.checkpoint()?;
                let result = match repository.as_ref() {
                    Self::Linked { admission, .. } => {
                        repository_scope().validate_repository_admission(admission)?;
                        admission.with_binding(|| {
                            context.checkpoint()?;
                            operation(repository.path(), &context)
                        })
                    }
                    Self::Managed { root, request, .. } => {
                        run_review_sandbox(root, request, successful_analysis, |path| {
                            context.checkpoint()?;
                            if path != repository.path() {
                                return Err(refused(ReviewRepositoryRejection::IdentityMismatch));
                            }
                            operation(path, &context)
                        })
                    }
                }?;
                context.checkpoint()?;
                Ok(result)
            })
            .await
    }
}

pub(crate) fn card_selector(scope: &ReviewAnalysisScope) -> store::ReviewPublicationSelector {
    store::ReviewPublicationSelector {
        provider_account_id: scope.provider_account_id.clone(),
        provider_repository_id: scope.provider_repository_id.clone(),
        pull_request_id: scope.pull_request_id.clone(),
    }
}
