use crate::jobs::{GitOperationKind, GitScheduler};
use crate::mutations::MutationAdmission;
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use crate::space_link::register_documents;
use crate::team_document_access::{
    claim_document, require_claimable_document, require_git_publishing, require_held_document,
};
use crate::team_document_generations::{Generations, Offered, Settlement, later_generations};
use crate::transport::LazyPublication;
use engine_git::Converged;
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use team_docs::{DeviceId, DeviceKey, ReplicaDocument, SignedUpdate, VerifiedUpdate, rejected};
use text_sources::copy;

const COMMAND_NAME: &str = "team_document_sync";
const SETTLEMENT_OPERATION: &str = "team_document_sync";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamDocumentSyncOutcome {
    pub document: String,
    pub peer: u64,
    pub merged_updates: usize,
    pub records: usize,
    pub skipped: Vec<engine_git::SkippedTeamDocumentRef>,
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
        let common_directory = self.admission.common().to_path_buf();
        run_publication_job(
            Arc::clone(&self.scope),
            Arc::clone(&self.admission),
            &self.scheduler,
            Arc::clone(&self.gate),
            &identity,
            move |path, checkpoint| {
                checkpoint(engine_git::TransportCheckpointPhase::FetchBeforeTipUpdate)?;
                let store = store::open_peer_sql_store(&data_dir)?;
                let trust_scope = crate::team_identity::trust_scope(&store, &common_directory)?;
                let trusted = crate::team_identity::trusted_device_set(&store, &trust_scope)?;
                if !trusted.contains(&requester) {
                    return Err(Error::TeamDocument {
                        reason: shared_errors::TeamDocumentRejection::UntrustedPeer,
                    });
                }
                let mut settlement = Settlement {
                    store: &store,
                    path,
                    trust_scope: &trust_scope,
                    own: key.device_id(),
                    trusted: &trusted,
                    generations: Generations::load(&store)?,
                };
                let open_remote =
                    |bytes: &Vec<u8>| SignedUpdate::open(bytes, &name, &trust_scope, &trusted);
                let arrived = remote.as_ref().map(open_remote).transpose()?;
                match (settlement.offered(&name, arrived.is_some())?, &arrived) {
                    (Offered::Known, _) => {}
                    (Offered::Unseen(unseen), Some(update)) => settlement.adopt(update, unseen)?,
                    (Offered::Unseen(_), None) => {
                        let peer = store::repository_document_peer(&store, &common, &name)?;
                        let empty = NamedReplica::open(&name, peer)?.document.snapshot()?;
                        let snapshot = SignedUpdate::seal(&key, &name, &empty)?;
                        return Ok(Converged { snapshot, skipped: Vec::new() });
                    }
                    (Offered::Retired, _) => {
                        return Err(rejected(
                            shared_errors::TeamDocumentRejection::GenerationRetired,
                        ));
                    }
                    (Offered::Refused, _) => {
                        return Err(rejected(
                            shared_errors::TeamDocumentRejection::DocumentMismatch,
                        ));
                    }
                }
                if remote.is_some() {
                    require_held_document(&store, &common, &trust_scope, &name)?;
                } else {
                    require_claimable_document(&store, &name, &trust_scope, take_ownership)?;
                }
                let peer = store::repository_document_peer(&store, &common, &name)?;
                let merged = NamedReplica::open(&name, peer)?;
                let mut skipped = Vec::new();
                let mut merged_updates = merge_local_updates(
                    path,
                    &trust_scope,
                    peer,
                    key.device_id(),
                    &merged,
                    &trusted,
                    &mut skipped,
                )?;
                if let Some(update) = arrived {
                    merged.apply(&update, key.device_id())?;
                    merged_updates.push(update);
                }
                fold_local_store(&store, &merged)?;
                if remote.is_none() {
                    claim_document(&store, &name, &trust_scope, take_ownership)?;
                } else {
                    require_held_document(&store, &common, &trust_scope, &name)?;
                }
                register_documents(&store, path, &trust_scope, Some(&name))?;
                let snapshot = SignedUpdate::seal(&key, &name, &merged.document.snapshot()?)?;
                if store::git_publishing_refusal(&store, &trust_scope)?.is_none() {
                    engine_git::publish_team_document(
                        path,
                        &name,
                        &peer_ref_name(peer),
                        &snapshot,
                    )?;
                }
                if remote.is_some() {
                    settlement.settle(&name, &merged_updates, &mut skipped)?;
                }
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
            &dyn Fn(engine_git::TransportCheckpointPhase) -> Result<(), Error>,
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
                let path = admission.canonical().to_str().ok_or_else(|| Error::Validation {
                    reason: copy::NON_UTF8_REPOSITORY_PATH.to_owned(),
                })?;
                let publication = LazyPublication::new(gate.as_ref(), Arc::clone(&admission));
                let checkpoint = |phase| {
                    scope.validate_repository_admission(&admission)?;
                    context.checkpoint()?;
                    publication.enter_for(phase)?;
                    publication.checkpoint()
                };
                let synced = engine_git::with_repository_binding(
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

pub(crate) struct NamedReplica {
    name: String,
    document: Box<dyn ReplicaDocument>,
}

impl NamedReplica {
    fn open(name: &str, peer: u64) -> Result<Self, Error> {
        Ok(Self { name: name.to_owned(), document: team_docs::open_document(name, peer)? })
    }

    pub(crate) fn empty(name: &str) -> Result<Self, Error> {
        let document = team_docs::open_replica(name, store::fresh_team_document_peer()?)?;
        Ok(Self { name: name.to_owned(), document })
    }

    pub(crate) fn stored(store: &store::SqlStore, name: &str) -> Result<Self, Error> {
        let replica = Self::empty(name)?;
        for update in store::list_team_changes(store, name)? {
            replica.document.merge_stored(&update)?;
        }
        Ok(replica)
    }

    pub(crate) fn document(&self) -> &dyn ReplicaDocument {
        self.document.as_ref()
    }

    fn require_named(&self, update: &VerifiedUpdate) -> Result<(), Error> {
        if update.document() != self.name {
            return Err(rejected(shared_errors::TeamDocumentRejection::DocumentMismatch));
        }
        Ok(())
    }

    pub(crate) fn apply(&self, update: &VerifiedUpdate, own: DeviceId) -> Result<(), Error> {
        self.require_named(update)?;
        let merged = if update.signer() == own {
            self.document.merge_stored(update.payload())
        } else {
            self.document.merge(update.payload())
        };
        merged.map_err(|error| update.attribute(error))
    }

    pub(crate) fn apply_together(&self, updates: &[&VerifiedUpdate]) -> Result<(), Error> {
        updates.iter().try_for_each(|update| self.require_named(update))?;
        let payloads: Vec<&[u8]> = updates.iter().map(|update| update.payload()).collect();
        self.document.merge_all(&payloads)
    }
}

fn merge_local_updates(
    path: &str,
    trust_scope: &str,
    peer: u64,
    own_device: DeviceId,
    replica: &NamedReplica,
    trusted: &HashSet<DeviceId>,
    skipped: &mut Vec<engine_git::SkippedTeamDocumentRef>,
) -> Result<Vec<VerifiedUpdate>, Error> {
    let own_peer = peer_ref_name(peer);
    let reads = engine_git::read_team_document_updates(path, &replica.name)?;
    if let Some(own) =
        reads.skipped.iter().find(|entry| entry.peer.as_deref() == Some(own_peer.as_str()))
    {
        return Err(Error::TeamDocumentRef {
            ref_name: own.ref_name.clone(),
            reason: own.reason.clone(),
            cause: own.cause.clone(),
        });
    }
    skipped.extend(reads.skipped);
    let mut merged = Vec::new();
    for update in reads.updates {
        let mut own_signed = false;
        let merge = SignedUpdate::open(&update.bytes, &replica.name, trust_scope, trusted)
            .and_then(|opened| {
                own_signed = opened.signer() == own_device;
                replica.apply(&opened, own_device)?;
                Ok(opened)
            });
        match merge {
            Ok(opened) => merged.push(opened),
            Err(Error::TeamDocument { reason }) if !own_signed => {
                skipped.push(engine_git::SkippedTeamDocumentRef {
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

pub(crate) fn fold_local_store(
    store: &store::SqlStore,
    replica: &NamedReplica,
) -> Result<(), Error> {
    store::merge_team_snapshot(store, &replica.name, |stored| {
        for update in stored {
            replica.document.merge_stored(update)?;
        }
        replica.document.snapshot()
    })
}

pub(crate) struct LocalPeer<'a> {
    pub(crate) peer_id: u64,
    pub(crate) common: &'a str,
    pub(crate) data_dir: &'a Path,
    pub(crate) vault: &'a dyn team_docs::KeyVault,
}

pub(crate) fn synchronise(
    path: &str,
    request: &TeamDocumentSyncRequest,
    local: LocalPeer<'_>,
    credentials: &dyn engine_git::CredentialSource,
    checkpoint: &dyn Fn(engine_git::TransportCheckpointPhase) -> Result<(), Error>,
    environment: engine_git::GitEnvironmentPolicy,
) -> Result<TeamDocumentSyncOutcome, Error> {
    let LocalPeer { peer_id, common, data_dir, vault } = local;
    checkpoint(engine_git::TransportCheckpointPhase::FetchBeforeTipUpdate)?;
    let store = store::open_peer_sql_store(data_dir)?;
    let trust_scope = &crate::team_identity::trust_scope(&store, Path::new(common))?;
    let key = crate::team_identity::local_device_key(&store, vault, trust_scope)?;
    let trusted = crate::team_identity::trusted_device_set(&store, trust_scope)?;
    NamedReplica::open(&request.document, peer_id)?;
    require_claimable_document(&store, &request.document, trust_scope, request.take_ownership)?;
    engine_git::fetch_team_documents(path, &request.remote_name, credentials, environment)?;
    let own = key.device_id();
    let generations = Generations::load(&store)?;
    let mut upcoming = generations.live(&store, &request.document)?.into_iter().next();
    let mut settlement =
        Settlement { store: &store, path, trust_scope, own, trusted: &trusted, generations };
    let mut outcome = TeamDocumentSyncOutcome {
        document: request.document.clone(),
        peer: peer_id,
        merged_updates: 0,
        records: 0,
        skipped: Vec::new(),
    };
    while let Some(document) = upcoming {
        let peer_id = store::repository_document_peer(&store, common, &document)?;
        let peer = peer_ref_name(peer_id);
        let replica = NamedReplica::open(&document, peer_id)?;
        engine_git::seed_team_document_ref(path, &request.remote_name, &document, &peer)?;
        let skipped = &mut outcome.skipped;
        let merged =
            merge_local_updates(path, trust_scope, peer_id, own, &replica, &trusted, skipped)?;
        fold_local_store(&store, &replica)?;
        claim_document(&store, &document, trust_scope, request.take_ownership)?;
        register_documents(&store, path, trust_scope, Some(&document))?;
        require_git_publishing(&store, trust_scope)?;
        let sealed = SignedUpdate::seal(&key, &document, &replica.document.snapshot()?)?;
        engine_git::publish_team_document(path, &document, &peer, &sealed)?;
        engine_git::push_team_document(
            path,
            &request.remote_name,
            &document,
            &peer,
            credentials,
            checkpoint,
            environment,
        )?;
        outcome.merged_updates += merged.len();
        outcome.records = replica.document.record_count();
        settlement.settle(&document, &merged, skipped)?;
        upcoming = settlement.generations.next(&document).map(str::to_owned);
    }
    Ok(outcome)
}

pub(crate) fn repository_key(admission: &RepositoryAdmission) -> Result<String, Error> {
    admission
        .common()
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: copy::NON_UTF8_REPOSITORY_PATH.to_owned() })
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
        let trust_scope = crate::team_identity::trust_scope(&store, admission.common())?;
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

    pub fn live_generations(&self, document: &str) -> Result<Vec<String>, Error> {
        Generations::load(&self.store)?.live(&self.store, document)
    }

    pub fn later_generations(&self, document: &str) -> Result<Vec<String>, Error> {
        let path = self.template.admission.canonical().to_str();
        let path = path.ok_or_else(|| Error::Validation {
            reason: copy::NON_UTF8_REPOSITORY_PATH.to_owned(),
        })?;
        later_generations(&self.store, path, document)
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
