use crate::jobs::{GitOperationKind, GitScheduler};
use crate::mutations::MutationAdmission;
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use crate::transport::LazyPublication;
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use std::sync::Arc;
use team_docs::GraphDocument;

const COMMAND_NAME: &str = "team_document_sync";
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const SETTLEMENT_OPERATION: &str = "team_document_sync";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamDocumentSyncOutcome {
    pub document: String,
    pub merged_updates: usize,
    pub nodes: usize,
}

pub struct TeamDocumentSyncRequest {
    pub remote_name: String,
    pub document: String,
    pub peer: u64,
    pub environment: git_engine::GitEnvironmentPolicy,
}

#[derive(Serialize)]
struct SyncIdentity<'a> {
    remote_name: &'a str,
    document: &'a str,
    peer: u64,
}

pub fn peer_ref_name(peer: u64) -> String {
    format!("{peer:016x}")
}

pub async fn sync_team_document(
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    scheduler: &GitScheduler,
    credentials: Arc<dyn git_engine::CredentialSource>,
    gate: Arc<dyn MutationAdmission>,
    request: TeamDocumentSyncRequest,
) -> Result<TeamDocumentSyncOutcome, Error> {
    let common = admission.common().to_path_buf();
    let identity = SyncIdentity {
        remote_name: &request.remote_name,
        document: &request.document,
        peer: request.peer,
    };
    let job = crate::jobs::mutation_submission_job(crate::jobs::named_job_for_request(
        COMMAND_NAME,
        &common,
        &identity,
    )?)?;
    scheduler
        .run(
            GitOperationKind::BackgroundTransportMutation,
            Some(common),
            Some(job),
            move |context| {
                scope.validate_repository_admission(&admission)?;
                context.checkpoint()?;
                let path = admission
                    .canonical()
                    .to_str()
                    .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
                let publication = LazyPublication::new(gate.as_ref(), Arc::clone(&admission));
                let checkpoint = |phase| {
                    scope.validate_repository_admission(&admission)?;
                    context.checkpoint()?;
                    publication.enter_for(phase)?;
                    publication.checkpoint()
                };
                let synced = git_engine::with_repository_binding(
                    admission.canonical(),
                    admission.metadata(),
                    || synchronise(path, &request, credentials.as_ref(), &checkpoint),
                );
                match (synced, publication.finish()) {
                    (Ok(outcome), Ok(())) => Ok(outcome),
                    (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
                    (Err(primary), Err(cleanup)) => Err(Error::LeaseSettlement {
                        operation: SETTLEMENT_OPERATION,
                        primary: Box::new(primary),
                        cleanup: Box::new(cleanup),
                    }),
                }
            },
        )
        .await
}

fn synchronise(
    path: &str,
    request: &TeamDocumentSyncRequest,
    credentials: &dyn git_engine::CredentialSource,
    checkpoint: &dyn Fn(git_engine::TransportCheckpointPhase) -> Result<(), Error>,
) -> Result<TeamDocumentSyncOutcome, Error> {
    let peer = peer_ref_name(request.peer);
    let document = GraphDocument::new(request.peer)?;
    for update in git_engine::read_team_document_updates(path, &request.document)? {
        document.merge(&update.bytes)?;
    }
    git_engine::publish_team_document(path, &request.document, &peer, &document.snapshot()?)?;
    git_engine::push_team_document(
        path,
        &request.remote_name,
        &request.document,
        &peer,
        credentials,
        checkpoint,
        request.environment,
    )?;
    git_engine::fetch_team_documents(path, &request.remote_name, credentials, request.environment)?;
    let updates = git_engine::read_team_document_updates(path, &request.document)?;
    for update in &updates {
        document.merge(&update.bytes)?;
    }
    git_engine::publish_team_document(path, &request.document, &peer, &document.snapshot()?)?;
    Ok(TeamDocumentSyncOutcome {
        document: request.document.clone(),
        merged_updates: updates.len(),
        nodes: document.nodes().len(),
    })
}
