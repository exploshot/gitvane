use crate::jobs::{GitOperationKind, GitScheduler};
use crate::mutations::MutationAdmission;
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use crate::team_document_access::{
    claim_document, require_claimable_document, require_held_document,
};
use crate::transport::LazyPublication;
use git_engine::Converged;
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use team_docs::{DeviceId, DeviceKey, ReplicaDocument, SignedUpdate};

const COMMAND_NAME: &str = "team_document_sync";
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const SETTLEMENT_OPERATION: &str = "team_document_sync";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamDocumentSyncOutcome {
    pub document: String,
    pub peer: u64,
    pub merged_updates: usize,
    pub records: usize,
    pub skipped: Vec<git_engine::SkippedTeamDocumentRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamDocumentSyncRequest {
    pub remote_name: String,
    pub document: String,
    pub take_ownership: bool,
}

pub fn peer_ref_name(peer: u64) -> String {
    format!("{peer:016x}")
}

#[derive(Clone)]
pub struct TeamDocumentReplica {
    pub scope: Arc<RepositoryScope>,
    pub admission: Arc<RepositoryAdmission>,
    pub scheduler: GitScheduler,
    pub gate: Arc<dyn MutationAdmission>,
    pub data_dir: PathBuf,
    pub key: Arc<DeviceKey>,
    pub take_ownership: bool,
}

#[derive(Serialize)]
struct ConvergeIdentity<'a> {
    document: &'a str,
    requester: String,
    merges_remote: bool,
    take_ownership: bool,
}

impl TeamDocumentReplica {
    pub async fn converge(
        &self,
        document: String,
        requester: DeviceId,
        remote: Option<Vec<u8>>,
    ) -> Result<Converged, Error> {
        let identity = ConvergeIdentity {
            document: &document,
            requester: requester.to_hex(),
            merges_remote: remote.is_some(),
            take_ownership: self.take_ownership,
        };
        let take_ownership = self.take_ownership;
        let common = repository_key(&self.admission)?;
        let name = document.clone();
        let data_dir = self.data_dir.clone();
        let key = Arc::clone(&self.key);
        let trust_scope = crate::team_identity::trust_scope(&self.admission)?;
        run_publication_job(
            Arc::clone(&self.scope),
            Arc::clone(&self.admission),
            &self.scheduler,
            Arc::clone(&self.gate),
            &identity,
            move |path, checkpoint| {
                checkpoint(git_engine::TransportCheckpointPhase::FetchBeforeTipUpdate)?;
                let store = store::open_peer_sql_store(&data_dir)?;
                let trusted = crate::team_identity::trusted_device_set(&store, &trust_scope)?;
                if !trusted.contains(&requester) {
                    return Err(Error::TeamDocument {
                        reason: shared_errors::TeamDocumentRejection::UntrustedPeer,
                    });
                }
                if remote.is_some() {
                    require_held_document(&store, &common, &trust_scope, &name)?;
                } else {
                    require_claimable_document(&store, &name, &trust_scope, take_ownership)?;
                }
                let peer = store::repository_document_peer(&store, &common, &name)?;
                let merged = team_docs::open_document(&name, peer)?;
                let mut skipped = Vec::new();
                merge_local_updates(
                    path,
                    &name,
                    peer,
                    key.device_id(),
                    merged.as_ref(),
                    &trusted,
                    &mut skipped,
                )?;
                if let Some(remote) = &remote {
                    let (_, payload) = SignedUpdate::open(remote, &name, &trusted)?;
                    merged.merge(&payload)?;
                }
                fold_local_store(&data_dir, &name, merged.as_ref())?;
                if remote.is_none() {
                    claim_document(&store, &name, &trust_scope, take_ownership)?;
                } else {
                    require_held_document(&store, &common, &trust_scope, &name)?;
                }
                let snapshot =
                    publish_signed(path, &name, &peer_ref_name(peer), &key, merged.as_ref())?;
                Ok(Converged { snapshot, skipped })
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

fn publish_signed(
    path: &str,
    document_name: &str,
    peer_ref: &str,
    key: &DeviceKey,
    document: &dyn ReplicaDocument,
) -> Result<Vec<u8>, Error> {
    let sealed = SignedUpdate::seal(key, document_name, &document.snapshot()?)?;
    git_engine::publish_team_document(path, document_name, peer_ref, &sealed)?;
    Ok(sealed)
}

fn merge_local_updates(
    path: &str,
    document_name: &str,
    peer: u64,
    own_device: DeviceId,
    document: &dyn ReplicaDocument,
    trusted: &HashSet<DeviceId>,
    skipped: &mut Vec<git_engine::SkippedTeamDocumentRef>,
) -> Result<usize, Error> {
    let own_peer = peer_ref_name(peer);
    let reads = git_engine::read_team_document_updates(path, document_name)?;
    if let Some(own) =
        reads.skipped.iter().find(|entry| entry.peer.as_deref() == Some(own_peer.as_str()))
    {
        return Err(Error::TeamDocumentRef {
            ref_name: own.ref_name.clone(),
            reason: own.reason,
            cause: own.cause.clone(),
        });
    }
    skipped.extend(reads.skipped);
    let mut merged = 0;
    for update in reads.updates {
        let mut own_signed = false;
        let merge = SignedUpdate::open(&update.bytes, document_name, trusted).and_then(
            |(signer, payload)| {
                own_signed = signer == own_device;
                if own_signed { document.merge_stored(&payload) } else { document.merge(&payload) }
            },
        );
        match merge {
            Ok(()) => merged += 1,
            Err(Error::TeamDocument { reason }) if !own_signed => {
                skipped.push(git_engine::SkippedTeamDocumentRef {
                    ref_name: update.ref_name,
                    peer: Some(update.peer),
                    reason,
                    cause: None,
                });
            }
            Err(error) => return Err(error),
        }
    }
    Ok(merged)
}

fn fold_local_store(
    data_dir: &Path,
    name: &str,
    document: &dyn ReplicaDocument,
) -> Result<(), Error> {
    let store = store::open_peer_sql_store(data_dir)?;
    store::merge_team_snapshot(&store, name, |stored| {
        for update in stored {
            document.merge_stored(update)?;
        }
        document.snapshot()
    })
}

pub(crate) struct LocalPeer<'a> {
    pub(crate) peer_id: u64,
    pub(crate) trust_scope: &'a str,
    pub(crate) data_dir: &'a Path,
    pub(crate) vault: &'a dyn team_docs::KeyVault,
}

pub(crate) fn synchronise(
    path: &str,
    request: &TeamDocumentSyncRequest,
    local: LocalPeer<'_>,
    credentials: &dyn git_engine::CredentialSource,
    checkpoint: &dyn Fn(git_engine::TransportCheckpointPhase) -> Result<(), Error>,
    environment: git_engine::GitEnvironmentPolicy,
) -> Result<TeamDocumentSyncOutcome, Error> {
    let LocalPeer { peer_id, trust_scope, data_dir, vault } = local;
    checkpoint(git_engine::TransportCheckpointPhase::FetchBeforeTipUpdate)?;
    let peer = peer_ref_name(peer_id);
    let store = store::open_peer_sql_store(data_dir)?;
    let key = crate::team_identity::local_device_key(&store, vault, trust_scope)?;
    let trusted = crate::team_identity::trusted_device_set(&store, trust_scope)?;
    let document = team_docs::open_document(&request.document, peer_id)?;
    require_claimable_document(&store, &request.document, trust_scope, request.take_ownership)?;
    let mut skipped = Vec::new();
    git_engine::fetch_team_documents(path, &request.remote_name, credentials, environment)?;
    git_engine::seed_team_document_ref(path, &request.remote_name, &request.document, &peer)?;
    let merged_updates = merge_local_updates(
        path,
        &request.document,
        peer_id,
        key.device_id(),
        document.as_ref(),
        &trusted,
        &mut skipped,
    )?;
    fold_local_store(data_dir, &request.document, document.as_ref())?;
    claim_document(&store, &request.document, trust_scope, request.take_ownership)?;
    publish_signed(path, &request.document, &peer, &key, document.as_ref())?;
    git_engine::push_team_document(
        path,
        &request.remote_name,
        &request.document,
        &peer,
        credentials,
        checkpoint,
        environment,
    )?;
    Ok(TeamDocumentSyncOutcome {
        document: request.document.clone(),
        peer: peer_id,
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
    data_dir: &Path,
) -> Result<u64, Error> {
    let store = store::open_peer_sql_store(data_dir)?;
    store.team_document_peer(repository_key(admission)?, document.to_owned()).await
}

pub fn document_repository(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    document: &str,
    requested: PathBuf,
) -> Result<PathBuf, Error> {
    let Some(owner) = store::team_document_repository(store, document)? else {
        return Ok(requested);
    };
    let holder = match store::team_document_holding(store, document, &owner)? {
        store::DocumentHolding::Held => scope.granted_worktree_for_common_identity(&owner)?,
        store::DocumentHolding::Unowned | store::DocumentHolding::Elsewhere => None,
    };
    holder.ok_or_else(|| Error::TeamDocumentRef {
        ref_name: document.to_owned(),
        reason: shared_errors::TeamDocumentRejection::OwnedElsewhere,
        cause: None,
    })
}

pub struct PeerDocumentReplica {
    template: TeamDocumentReplica,
    trust_scope: String,
    store: store::SqlStore,
    key: Arc<DeviceKey>,
}

impl PeerDocumentReplica {
    pub fn open(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
        scheduler: GitScheduler,
        gate: Arc<dyn MutationAdmission>,
        data_dir: PathBuf,
        vault: &dyn team_docs::KeyVault,
    ) -> Result<Self, Error> {
        let store = store::open_peer_sql_store(&data_dir)?;
        let trust_scope = crate::team_identity::trust_scope(&admission)?;
        let key = crate::team_identity::local_device_key(&store, vault, &trust_scope)?;
        let key = Arc::new(key);
        let template = TeamDocumentReplica {
            scope,
            admission,
            scheduler,
            gate,
            data_dir,
            key: Arc::clone(&key),
            take_ownership: false,
        };
        Ok(Self { template, trust_scope, store, key })
    }

    pub fn open_in_app_data(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
        scheduler: GitScheduler,
        gate: Arc<dyn MutationAdmission>,
        vault: &dyn team_docs::KeyVault,
    ) -> Result<Self, Error> {
        Self::open(scope, admission, scheduler, gate, crate::app_data::app_data_dir()?, vault)
    }

    pub fn taking_ownership(mut self) -> Self {
        self.template.take_ownership = true;
        self
    }

    pub fn key(&self) -> &DeviceKey {
        &self.key
    }

    pub async fn converge(
        &self,
        document: String,
        requester: DeviceId,
        remote: Option<Vec<u8>>,
    ) -> Result<Converged, Error> {
        self.template.converge(document, requester, remote).await
    }

    pub fn trusted_devices(&self) -> Result<Vec<String>, Error> {
        store::list_trusted_devices(&self.store, &self.trust_scope)
    }

    pub fn remember_peer_address(
        &self,
        device: &team_docs::DeviceId,
        address: SocketAddr,
    ) -> Result<(), Error> {
        store::remember_team_peer_address(&self.store, &device.to_hex(), &address.to_string())
    }

    pub fn sync_routes(
        &self,
        peer: Option<DeviceId>,
        addresses: &[SocketAddr],
        relay: bool,
    ) -> Result<Vec<(DeviceId, Vec<SocketAddr>)>, Error> {
        use shared_errors::TeamDocumentRejection;
        let mut routes = self.peer_routes()?;
        if let Some(peer) = peer {
            routes.retain(|(device, _)| *device == peer);
            let (_, known) = routes
                .first_mut()
                .ok_or(Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer })?;
            for address in addresses {
                self.remember_peer_address(&peer, *address)?;
                if !known.contains(address) {
                    known.push(*address);
                }
            }
        }
        if routes.is_empty() {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::NoTrustedPeer });
        }
        if !relay && routes.iter().all(|(_, addresses)| addresses.is_empty()) {
            return Err(Error::TeamDocument {
                reason: TeamDocumentRejection::PeerAddressUnavailable,
            });
        }
        Ok(routes)
    }

    pub fn peer_routes(&self) -> Result<Vec<(team_docs::DeviceId, Vec<SocketAddr>)>, Error> {
        peer_routes(&self.store, self.trusted_devices()?, self.key.device_id())
    }
}

pub fn peer_routes(
    store: &store::SqlStore,
    trusted: Vec<String>,
    own: team_docs::DeviceId,
) -> Result<Vec<(team_docs::DeviceId, Vec<SocketAddr>)>, Error> {
    let mut stored = store::team_peer_addresses(store)?;
    let mut routes = Vec::new();
    for device in trusted {
        let id = team_docs::DeviceId::from_hex(&device)?;
        if id == own {
            continue;
        }
        let addresses = stored
            .remove(&device)
            .into_iter()
            .flatten()
            .map(|address| {
                address.parse::<SocketAddr>().map_err(|_| Error::TeamDocument {
                    reason: shared_errors::TeamDocumentRejection::Decode,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        routes.push((id, addresses));
    }
    Ok(routes)
}
