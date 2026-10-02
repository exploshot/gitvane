use std::sync::Arc;

use gitvane_core::provider_commands::ProviderFuture;
use gitvane_core::stack_submission::{SubmissionConnection, SubmissionProvider};
use shared_types::{
    ConfirmStackSubmissionRequest, JobId, StackSubmissionPreview, StackSubmissionPreviewRequest,
    StackSubmissionReceipt,
};

use crate::error::IpcError;
use crate::ipc::dispatch::{self, GitOperationKind, RepositoryCredentials};
use crate::provider_commands::{Connection, ProviderService};
use crate::remote_connections::routing::RemoteRoute;

impl SubmissionConnection for Connection {
    fn adapter(&self) -> &gitvane_core::provider_adapter::Adapter {
        &self.adapter
    }
}

impl SubmissionProvider for ProviderService {
    fn accounts(&self) -> ProviderFuture<'_, shared_types::provider::ProviderAccountListing> {
        Box::pin(ProviderService::accounts(self))
    }

    fn connection<'a>(&'a self, id: &'a str) -> ProviderFuture<'a, Arc<dyn SubmissionConnection>> {
        Box::pin(async move {
            let connection: Arc<dyn SubmissionConnection> =
                ProviderService::connection(self, id).await?;
            Ok(connection)
        })
    }

    fn report_credential_warning(&self, warning: String) {
        dispatch::report_credential_warning(Some(warning));
    }
}

pub async fn preview_stack_submission_impl(
    store: &Arc<store::SqlStore>,
    provider: &Arc<ProviderService>,
    credentials: &Arc<dyn RepositoryCredentials>,
    request: StackSubmissionPreviewRequest,
) -> Result<StackSubmissionPreview, IpcError> {
    let store = Arc::clone(store);
    let provider: Arc<dyn SubmissionProvider> = provider.clone();
    let credentials = Arc::clone(credentials);
    dispatch::run_repository_identity_operation(
        request.repo_path.clone(),
        GitOperationKind::Read,
        move |canonical| {
            gitvane_core::stack_submission::preview_stack_submission_impl(
                &store,
                provider.as_ref(),
                credentials.as_ref(),
                &canonical,
                request,
            )
        },
    )
    .await
}

pub async fn confirm_stack_submission_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    provider: Arc<ProviderService>,
    credentials: Arc<dyn RepositoryCredentials>,
    request: ConfirmStackSubmissionRequest,
    job: JobId,
) -> Result<StackSubmissionReceipt, IpcError> {
    let provider: Arc<dyn SubmissionProvider> = provider;
    let job_marker = job.clone();
    dispatch::run_resumable_repository_stack_mutation(
        route,
        request.repo_path,
        Some(job),
        move |canonical, context| {
            gitvane_core::stack_submission::confirm_stack_submission_impl(
                &canonical,
                store,
                provider,
                credentials,
                request.preview,
                job_marker,
                &context,
            )
        },
    )
    .await
}

#[cfg(test)]
use crate::ipc::dispatch::CredentialSource;
#[cfg(test)]
use git_engine::StackOperationJournal;
#[cfg(test)]
use gitvane_core::stack_convert::{stack_with_import_to_dto, stored_stack_operation_to_dto};
#[cfg(test)]
use gitvane_core::stack_journal::SqlStackOperationJournal;
#[cfg(test)]
use gitvane_core::stack_submission::*;
#[cfg(test)]
use providers::contract::identity::{RemoteRepositoryId, RepositoryIdentity, RepositoryLocator};
#[cfg(test)]
use shared_errors::{DispatchPhase, Error, StackRejection};
#[cfg(test)]
use shared_types::{
    ProviderRepositoryKey, Stack, StackOperation, StackOperationId, StackOperationKind,
    StackOperationState, StackOperationStep, StackProviderBinding, StackStepAction, StackStepState,
    StackSubmissionAction, StackSubmissionOutcome, StackSubmissionRejection,
};
#[cfg(test)]
use std::collections::BTreeMap;

#[cfg(test)]
#[path = "../tests/unit/stack_submission.rs"]
mod tests;
