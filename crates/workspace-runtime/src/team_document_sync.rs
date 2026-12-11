use crate::jobs::{GitOperationKind, GitScheduler};
use crate::mutations::MutationAdmission;
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use crate::transport::LazyPublication;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, TeamDocumentRejection};
use std::sync::Arc;
use team_docs::ReplicaDocument;

const COMMAND_NAME: &str = "team_document_sync";
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const SETTLEMENT_OPERATION: &str = "team_document_sync";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamDocumentSyncOutcome {
    pub document: String,
    pub merged_updates: usize,
    pub records: usize,
    pub skipped: Vec<SkippedTeamDocument>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkippedTeamDocument {
    pub ref_name: String,
    pub reason: TeamDocumentRejection,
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
    let remote_name = request.remote_name.clone();
    let document = request.document.clone();
    let identity =
        SyncIdentity { remote_name: &remote_name, document: &document, peer: request.peer };
    run_publication_job(scope, admission, scheduler, gate, &identity, move |path, checkpoint| {
        synchronise(path, &request, credentials.as_ref(), checkpoint)
    })
    .await
}

#[derive(Clone)]
pub struct TeamDocumentReplica {
    pub scope: Arc<RepositoryScope>,
    pub admission: Arc<RepositoryAdmission>,
    pub scheduler: GitScheduler,
    pub gate: Arc<dyn MutationAdmission>,
    pub peer: u64,
}

#[derive(Serialize)]
struct ConvergeIdentity<'a> {
    document: &'a str,
    peer: u64,
    merges_remote: bool,
}

impl TeamDocumentReplica {
    pub async fn converge(
        &self,
        document: String,
        remote: Option<Vec<u8>>,
    ) -> Result<Vec<u8>, Error> {
        let identity = ConvergeIdentity {
            document: &document,
            peer: self.peer,
            merges_remote: remote.is_some(),
        };
        let peer = self.peer;
        let name = document.clone();
        run_publication_job(
            Arc::clone(&self.scope),
            Arc::clone(&self.admission),
            &self.scheduler,
            Arc::clone(&self.gate),
            &identity,
            move |path, checkpoint| {
                checkpoint(git_engine::TransportCheckpointPhase::FetchBeforeTipUpdate)?;
                let merged = team_docs::open_document(&name, peer)?;
                merge_local_updates(path, &name, peer, merged.as_ref(), &mut Vec::new())?;
                if let Some(remote) = &remote {
                    merged.merge(remote)?;
                }
                fold_local_store(&name, merged.as_ref())?;
                let snapshot = merged.snapshot()?;
                git_engine::publish_team_document(path, &name, &peer_ref_name(peer), &snapshot)?;
                Ok(snapshot)
            },
        )
        .await
    }
}

async fn run_publication_job<T, W>(
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    scheduler: &GitScheduler,
    gate: Arc<dyn MutationAdmission>,
    identity: &impl Serialize,
    work: W,
) -> Result<T, Error>
where
    T: Serialize + Clone + Send + 'static,
    W: FnOnce(
            &str,
            &dyn Fn(git_engine::TransportCheckpointPhase) -> Result<(), Error>,
        ) -> Result<T, Error>
        + Send
        + 'static,
{
    let common = admission.common().to_path_buf();
    let job = crate::jobs::mutation_submission_job(crate::jobs::named_job_for_request(
        COMMAND_NAME,
        &common,
        identity,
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
                    || work(path, &checkpoint),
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

fn merge_local_updates(
    path: &str,
    document_name: &str,
    peer: u64,
    document: &dyn ReplicaDocument,
    skipped: &mut Vec<SkippedTeamDocument>,
) -> Result<usize, Error> {
    let own_peer = peer_ref_name(peer);
    let reads = git_engine::read_team_document_updates(path, document_name)?;
    if let Some(own) =
        reads.skipped.iter().find(|entry| entry.peer.as_deref() == Some(own_peer.as_str()))
    {
        return Err(Error::TeamDocument { reason: own.reason });
    }
    merge_reads(document, reads, &own_peer, skipped)
}

fn merge_reads(
    document: &dyn ReplicaDocument,
    reads: git_engine::TeamDocumentReads,
    own_peer: &str,
    skipped: &mut Vec<SkippedTeamDocument>,
) -> Result<usize, Error> {
    skipped.extend(
        reads
            .skipped
            .into_iter()
            .map(|entry| SkippedTeamDocument { ref_name: entry.ref_name, reason: entry.reason }),
    );
    let mut merged = 0;
    for update in reads.updates {
        match document.merge(&update.bytes) {
            Ok(()) => merged += 1,
            Err(Error::TeamDocument { reason }) if update.peer != own_peer => {
                skipped.push(SkippedTeamDocument { ref_name: update.ref_name, reason });
            }
            Err(error) => return Err(error),
        }
    }
    Ok(merged)
}

fn fold_local_store(name: &str, document: &dyn ReplicaDocument) -> Result<(), Error> {
    let store = store::open_peer_sql_store(&crate::app_data::app_data_dir()?)?;
    store::merge_team_snapshot(&store, name, |stored| {
        for update in stored {
            document.merge(update)?;
        }
        document.snapshot()
    })
}

fn synchronise(
    path: &str,
    request: &TeamDocumentSyncRequest,
    credentials: &dyn git_engine::CredentialSource,
    checkpoint: &dyn Fn(git_engine::TransportCheckpointPhase) -> Result<(), Error>,
) -> Result<TeamDocumentSyncOutcome, Error> {
    checkpoint(git_engine::TransportCheckpointPhase::FetchBeforeTipUpdate)?;
    let peer = peer_ref_name(request.peer);
    let document = team_docs::open_document(&request.document, request.peer)?;
    let mut skipped = Vec::new();
    git_engine::fetch_team_documents(path, &request.remote_name, credentials, request.environment)?;
    git_engine::seed_team_document_ref(path, &request.remote_name, &request.document, &peer)?;
    let merged_updates = merge_local_updates(
        path,
        &request.document,
        request.peer,
        document.as_ref(),
        &mut skipped,
    )?;
    fold_local_store(&request.document, document.as_ref())?;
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
    Ok(TeamDocumentSyncOutcome {
        document: request.document.clone(),
        merged_updates,
        records: document.record_count(),
        skipped,
    })
}

pub(crate) fn repository_key(admission: &RepositoryAdmission) -> Result<String, Error> {
    admission
        .common()
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })
}

pub async fn team_document_peer(
    admission: &RepositoryAdmission,
    document: &str,
) -> Result<u64, Error> {
    let store = store::open_peer_sql_store(&crate::app_data::app_data_dir()?)?;
    store.team_document_peer(repository_key(admission)?, document.to_owned()).await
}

pub struct PeerDocumentReplica {
    template: TeamDocumentReplica,
    repository: String,
    store: store::SqlStore,
    key: team_docs::DeviceKey,
}

impl PeerDocumentReplica {
    pub fn open(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
        scheduler: GitScheduler,
        gate: Arc<dyn MutationAdmission>,
    ) -> Result<Self, Error> {
        let repository = repository_key(&admission)?;
        let store = store::open_peer_sql_store(&crate::app_data::app_data_dir()?)?;
        let key = crate::team_identity::local_device_key(&store)?;
        let template = TeamDocumentReplica { scope, admission, scheduler, gate, peer: 0 };
        Ok(Self { template, repository, store, key })
    }

    pub fn key(&self) -> &team_docs::DeviceKey {
        &self.key
    }
}

impl providers::team_document_iroh::TeamDocumentReplica for PeerDocumentReplica {
    async fn converge(&self, document: String, remote: Option<Vec<u8>>) -> Result<Vec<u8>, Error> {
        let peer = self.store.team_document_peer(self.repository.clone(), document.clone()).await?;
        TeamDocumentReplica { peer, ..self.template.clone() }.converge(document, remote).await
    }

    async fn trusted_devices(&self) -> Result<Vec<String>, Error> {
        store::list_trusted_devices(&self.store)
    }
}
