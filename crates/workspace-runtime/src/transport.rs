use crate::jobs::{GitOperationKind, GitScheduler, JobContext};
use crate::mutations::MutationAdmission;
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{
    FetchOutcome, FetchRequest, JobId, PullOutcome, PullRequest, PullStatus, PushOutcome,
    PushRequest,
};
use std::path::PathBuf;
use std::sync::Arc;
#[path = "transport_wire.rs"]
mod wire;

const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const RESULT_MISMATCH: &str = "repository transport response does not match its operation";
#[derive(Debug, Clone)]
pub enum TransportOperation {
    Fetch { request: FetchRequest },
    Pull { request: PullRequest },
    Push { request: PushRequest },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase", deny_unknown_fields)]
pub enum TransportResult {
    Fetch(FetchOutcome),
    Pull(PullOutcome),
    Push(PushOutcome),
}
impl shared_types::remote_protocol::RpcOperation for TransportOperation {
    fn method(&self) -> shared_types::remote_protocol::RpcMethod {
        shared_types::remote_protocol::RpcMethod::RepositoryTransport
    }
}
impl TransportOperation {
    pub fn command_name(&self) -> &'static str {
        match self {
            Self::Fetch { .. } => "fetch_remote",
            Self::Pull { .. } => "pull_branch",
            Self::Push { .. } => "push_branch",
        }
    }
    fn kind(&self) -> GitOperationKind {
        match self {
            Self::Pull { .. } => GitOperationKind::TransportMutation,
            Self::Fetch { .. } | Self::Push { .. } => GitOperationKind::Mutation,
        }
    }
}
impl TransportResult {
    pub fn matches(&self, operation: &TransportOperation) -> bool {
        matches!(
            (self, operation),
            (Self::Fetch(_), TransportOperation::Fetch { .. })
                | (Self::Pull(_), TransportOperation::Pull { .. })
                | (Self::Push(_), TransportOperation::Push { .. })
        )
    }
    pub fn into_fetch_remote(self) -> Result<FetchOutcome, Error> {
        match self {
            Self::Fetch(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_pull_branch(self) -> Result<PullOutcome, Error> {
        match self {
            Self::Pull(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_push_branch(self) -> Result<PushOutcome, Error> {
        match self {
            Self::Push(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
}
#[derive(Serialize)]
struct AdmittedRepository {
    canonical: PathBuf,
    #[serde(skip)]
    admission: RepositoryAdmission,
}
pub async fn execute_transport(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    path: PathBuf,
    operation: TransportOperation,
    credentials: Arc<dyn git_engine::CredentialSource>,
    job: Option<JobId>,
) -> Result<TransportResult, Error> {
    let admission_scope = Arc::clone(&scope);
    let admitted = scheduler
        .run(GitOperationKind::Read, None, None, move |_| {
            let admission = admission_scope.admit(&path)?;
            Ok(AdmittedRepository { canonical: admission.canonical().to_path_buf(), admission })
        })
        .await?;
    let common = admitted.admission.common().to_path_buf();
    scheduler
        .run(operation.kind(), Some(common), job, move |context| {
            scope.validate_repository_admission(&admitted.admission)?;
            context.checkpoint()?;
            let path = admitted
                .canonical
                .to_str()
                .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_string() })?;
            dispatch_transport(path, operation, credentials.as_ref(), &context, &|| {
                scope.validate_repository_admission(&admitted.admission)
            })
        })
        .await
}
pub async fn execute_guarded_transport(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    path: PathBuf,
    operation: TransportOperation,
    credentials: Arc<dyn git_engine::CredentialSource>,
    job: Option<JobId>,
    gate: Arc<dyn MutationAdmission>,
) -> Result<TransportResult, Error> {
    let admission_scope = Arc::clone(&scope);
    let admitted = scheduler
        .run(GitOperationKind::Read, None, None, move |_| {
            let admission = admission_scope.admit(&path)?;
            Ok(AdmittedRepository { canonical: admission.canonical().to_path_buf(), admission })
        })
        .await?;
    execute_admitted_guarded_transport(
        TransportAuthority::new(scope, Arc::new(admitted.admission), credentials),
        scheduler,
        operation,
        job,
        gate,
        || Ok(()),
    )
    .await
}

pub struct TransportAuthority {
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    credentials: Arc<dyn git_engine::CredentialSource>,
}
impl TransportAuthority {
    pub fn new(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
        credentials: Arc<dyn git_engine::CredentialSource>,
    ) -> Self {
        Self { scope, admission, credentials }
    }
}

pub async fn execute_admitted_guarded_transport<F>(
    authority: TransportAuthority,
    scheduler: &GitScheduler,
    operation: TransportOperation,
    job: Option<JobId>,
    gate: Arc<dyn MutationAdmission>,
    external_checkpoint: F,
) -> Result<TransportResult, Error>
where
    F: Fn() -> Result<(), Error> + Send + Sync + 'static,
{
    let TransportAuthority { scope, admission, credentials } = authority;
    let common = admission.common().to_path_buf();
    scheduler
        .run(operation.kind(), Some(common), job, move |context| {
            scope.validate_repository_admission(&admission)?;
            context.checkpoint()?;
            external_checkpoint()?;
            let guard = gate.acquire(Arc::clone(&admission))?;
            let path = admission
                .canonical()
                .to_str()
                .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
            let checkpoint = || {
                scope.validate_repository_admission(&admission)?;
                external_checkpoint()?;
                guard.checkpoint()
            };
            dispatch_transport(path, operation, credentials.as_ref(), &context, &checkpoint)
        })
        .await
}

fn dispatch_transport(
    path: &str,
    operation: TransportOperation,
    credentials: &dyn git_engine::CredentialSource,
    context: &JobContext,
    authority: &dyn Fn() -> Result<(), Error>,
) -> Result<TransportResult, Error> {
    authority()?;
    match operation {
        TransportOperation::Fetch { request } => {
            git_engine::fetch_remote(path, &request, credentials).map(TransportResult::Fetch)
        }
        TransportOperation::Push { request } => {
            git_engine::push_branch(path, &request, credentials).map(TransportResult::Push)
        }
        TransportOperation::Pull { request } => {
            let failure = std::cell::RefCell::new(None);
            let result = git_engine::pull_branch(path, &request, credentials, &|| {
                if failure.borrow().is_some() {
                    return true;
                }
                match authority().and_then(|()| context.cancellation_requested()) {
                    Ok(requested) => requested,
                    Err(error) => {
                        *failure.borrow_mut() = Some(error);
                        true
                    }
                }
            });
            if let Some(error) = failure.into_inner() {
                return Err(error);
            }
            let outcome = result?;
            if outcome.status == PullStatus::Cancelled {
                context.complete_transport_cancellation()?;
            }
            Ok(TransportResult::Pull(outcome))
        }
    }
}
