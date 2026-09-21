use std::path::{Path, PathBuf};
use std::sync::Arc;

use git_engine::{
    ManagedReviewControl, ManagedReviewLease, ManagedReviewRequest, ManagedReviewRoot,
};
use providers::review_repository::{CachedReviewRepository, ReviewRepositoryIdentity};
use shared_errors::{Error, ReviewRepositoryRejection};
use shared_types::{ReviewAnalysisScope, ReviewRepositoryPhase, ReviewRepositoryProgress};
use tauri::ipc::Channel;
use workspace_runtime::repository_scope::RepositoryAdmission;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    admitted_worktree_for_common_directory, repository_scope, run_repository_operation,
    GitOperationKind,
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

pub struct ReviewRepositoryService {
    app_data_dir: PathBuf,
    #[cfg(debug_assertions)]
    preparer: Option<Arc<PreparationDriver>>,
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
) -> Result<T, IpcError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| IpcError::from(refused(ReviewRepositoryRejection::Interrupted)))?
        .map_err(IpcError::from)
}

pub(crate) async fn linked_repository(
    store: &store::SqlStore,
    repository_id: &store::RecordId,
) -> Result<Option<ResolvedReviewRepository>, IpcError> {
    let Some(link) = store
        .find_repository_provider_link_by_provider_repository(repository_id.clone())
        .await
        .map_err(IpcError::from)?
    else {
        return Ok(None);
    };
    let local = store
        .find_repository(link.local_repository_id.clone())
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::from(refused(ReviewRepositoryRejection::IdentityMismatch)))?;
    let path = admitted_worktree_for_common_directory(Path::new(local.canonical_git_dir.as_str()))
        .map_err(IpcError::from)?;
    let admission = repository_scope().admit(&path).map_err(IpcError::from)?;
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
    let web_url = format!(
        "{}/{}",
        scope.instance().web_origin().canonical().trim_end_matches('/'),
        cached.full_path
    );
    ReviewRepositoryIdentity::derive(&cached, scope, &identity, &web_url)
}

pub(crate) fn managed_request(
    identity: &ReviewRepositoryIdentity,
    scope: &ReviewAnalysisScope,
    number: u64,
) -> shared_errors::Result<ManagedReviewRequest> {
    let base = store::CommitOid::parse(&scope.base_oid)?;
    let head = store::CommitOid::parse(&scope.head_oid)?;
    Ok(ManagedReviewRequest {
        key: identity.key().clone(),
        remote: identity.remote().clone(),
        base: base
            .as_str()
            .parse()
            .map_err(|_| refused(ReviewRepositoryRejection::MissingCommit))?,
        head: head
            .as_str()
            .parse()
            .map_err(|_| refused(ReviewRepositoryRejection::MissingCommit))?,
        head_ref: providers::review_capture::change_request_head_ref(
            identity.scope().instance().kind(),
            number,
        ),
    })
}

impl ReviewRepositoryService {
    pub fn new(app_data_dir: PathBuf) -> Self {
        Self {
            app_data_dir,
            #[cfg(debug_assertions)]
            preparer: None,
        }
    }

    #[cfg(debug_assertions)]
    pub fn with_preparer(app_data_dir: PathBuf, preparer: Arc<PreparationDriver>) -> Self {
        Self { app_data_dir, preparer: Some(preparer) }
    }

    pub(crate) async fn open(
        &self,
        request: ManagedReviewRequest,
        scope: ReviewAnalysisScope,
    ) -> Result<ResolvedReviewRepository, IpcError> {
        let app_data_dir = self.app_data_dir.clone();
        blocking(move || {
            let root = Arc::new(ManagedReviewRoot::open(&app_data_dir)?);
            let lease = git_engine::open_managed_review_repository(&root, &request)?;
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
            let root = Arc::new(ManagedReviewRoot::open(&app_data_dir)?);
            let Some(lease) =
                git_engine::managed_review::find_managed_review_repository(&root, &request)?
            else {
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
    }

    pub(crate) async fn prepare(
        &self,
        request: ManagedReviewRequest,
        scope: ReviewAnalysisScope,
        credentials: Arc<dyn git_engine::CredentialSource>,
    ) -> Result<ResolvedReviewRepository, IpcError> {
        let app_data_dir = self.app_data_dir.clone();
        let cancellation = PreparationCancellation(ManagedReviewControl::new());
        let control = cancellation.0.clone();
        #[cfg(debug_assertions)]
        let preparer = self.preparer.clone();
        let result = blocking(move || {
            let root = Arc::new(ManagedReviewRoot::open(&app_data_dir)?);
            #[cfg(debug_assertions)]
            let lease = match preparer {
                Some(driver) => driver(&root, &request, &control)?,
                None => git_engine::ensure_managed_review_repository(
                    &root,
                    &request,
                    credentials.as_ref(),
                    &control,
                )?,
            };
            #[cfg(not(debug_assertions))]
            let lease = git_engine::ensure_managed_review_repository(
                &root,
                &request,
                credentials.as_ref(),
                &control,
            )?;
            Ok(ResolvedReviewRepository::Managed {
                lease: Arc::new(lease),
                root,
                request: Arc::new(request),
                scope,
            })
        })
        .await;
        drop(cancellation);
        result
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
        let repository = Arc::clone(self);
        if let Self::Linked { admission, .. } = self.as_ref() {
            let path = admission
                .local()
                .to_str()
                .ok_or_else(|| IpcError::from(refused(ReviewRepositoryRejection::UnsafeDirectory)))?
                .to_owned();
            return run_repository_operation(path, GitOperationKind::Read, move || {
                if let Self::Linked { admission, .. } = repository.as_ref() {
                    repository_scope().validate_repository_admission(admission)?;
                }
                operation(repository.path())
            })
            .await;
        }
        blocking(move || {
            match repository.as_ref() {
                Self::Linked { admission, .. } => {
                    repository_scope().validate_repository_admission(admission)?
                }
                Self::Managed { root, request, .. } => {
                    let verified = git_engine::open_managed_review_repository(root, request)?;
                    if verified.path() != repository.path() {
                        return Err(refused(ReviewRepositoryRejection::IdentityMismatch));
                    }
                }
            }
            operation(repository.path())
        })
        .await
    }
}
