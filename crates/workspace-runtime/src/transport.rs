use crate::jobs::{GitOperationKind, GitScheduler, JobContext};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{
    FetchOutcome, FetchRequest, JobId, PullOutcome, PullRequest, PullStatus, PushOutcome,
    PushRequest,
};
use std::path::PathBuf;
use std::sync::Arc;
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const RESULT_MISMATCH: &str = "repository transport response does not match its operation";
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", content = "parameters", rename_all = "camelCase", deny_unknown_fields)]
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
            scope.validate(&admitted.admission)?;
            context.checkpoint()?;
            let path = admitted
                .canonical
                .to_str()
                .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_string() })?;
            dispatch_transport(path, operation, credentials.as_ref(), &context)
        })
        .await
}
fn dispatch_transport(
    path: &str,
    operation: TransportOperation,
    credentials: &dyn git_engine::CredentialSource,
    context: &JobContext,
) -> Result<TransportResult, Error> {
    match operation {
        TransportOperation::Fetch { request } => {
            git_engine::fetch_remote(path, &request, credentials).map(TransportResult::Fetch)
        }
        TransportOperation::Push { request } => {
            git_engine::push_branch(path, &request, credentials).map(TransportResult::Push)
        }
        TransportOperation::Pull { request } => {
            let failure = std::cell::RefCell::new(None);
            let outcome = git_engine::pull_branch(path, &request, credentials, &|| match context
                .cancellation_requested()
            {
                Ok(requested) => requested,
                Err(error) => {
                    *failure.borrow_mut() = Some(error);
                    true
                }
            })?;
            if let Some(error) = failure.into_inner() {
                return Err(error);
            }
            if outcome.status == PullStatus::Cancelled {
                context.complete_transport_cancellation()?;
            }
            Ok(TransportResult::Pull(outcome))
        }
    }
}
