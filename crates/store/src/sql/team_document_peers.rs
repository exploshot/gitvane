use shared_errors::{Error, Result};

use crate::LocalDirectoryPath;
use crate::engine::{
    Engine, PULL_REQUEST_SNAPSHOT_MANIFESTS, RecordKey, TEAM_DOCUMENT_PEERS, WriteSet,
};
use crate::pull_request_snapshot::repository_prefix;
use crate::sql::store as queries;
use crate::sql::team_docs::{list_team_changes, team_document_repository};
use crate::sql::worker::{SqlStore, payload_bytes_of};

const PEER_ENTROPY_FAILED: &str = "team document peer id generation failed";
const NEGATIVE_PULL_REQUEST_NUMBER: &str = "cached pull request number is negative";

fn key(repository: &str, document: &str) -> RecordKey {
    RecordKey::new().text(repository).text(document)
}

pub fn fresh_team_document_peer() -> Result<u64> {
    let mut entropy = [0_u8; size_of::<u64>()];
    getrandom::fill(&mut entropy)
        .map_err(|error| Error::Validation { reason: format!("{PEER_ENTROPY_FAILED}: {error}") })?;
    Ok(u64::from_le_bytes(entropy))
}

pub fn team_document_peer(engine: &Engine, repository: &str, document: &str) -> Result<u64> {
    let fresh = fresh_team_document_peer()?;
    let key = key(repository, document);
    engine.commit_optimistic(|snapshot| {
        if let Some(record) = snapshot.get(&TEAM_DOCUMENT_PEERS, &key)? {
            return Ok((WriteSet::new(), record.value));
        }
        let mut writes = WriteSet::new();
        writes.put(&TEAM_DOCUMENT_PEERS, &key, &fresh)?;
        Ok((writes, fresh))
    })
}

pub struct TeamDocumentHolders {
    pub bound: Option<String>,
    pub repositories: Vec<String>,
    pub stored: bool,
}

pub fn team_document_holders(store: &SqlStore, document: &str) -> Result<TeamDocumentHolders> {
    let mut repositories = Vec::new();
    for (key, _) in store.durable().scan(&TEAM_DOCUMENT_PEERS)? {
        let mut texts = key.texts()?.into_iter();
        if let (Some(repository), Some(held)) = (texts.next(), texts.next())
            && held == document
        {
            repositories.push(repository);
        }
    }
    Ok(TeamDocumentHolders {
        bound: team_document_repository(store, document)?,
        repositories,
        stored: !list_team_changes(store, document)?.is_empty(),
    })
}

pub fn claim_team_document_peer(store: &SqlStore, repository: &str, document: &str) -> Result<u64> {
    team_document_peer(store.durable().handle()?.as_ref(), repository, document)
}

pub struct LinkedPullRequests {
    pub origin: String,
    pub remote_repository_id: String,
    pub numbers: Vec<u64>,
}

pub fn linked_pull_requests(
    store: &SqlStore,
    canonical_git_dir: &str,
) -> Result<Option<LinkedPullRequests>> {
    let snapshot = store.durable().snapshot()?;
    let directory = LocalDirectoryPath::parse(canonical_git_dir)?;
    let Some(local) = queries::find_repository_by_canonical_git_dir(&snapshot, &directory)? else {
        return Ok(None);
    };
    let Some(link) =
        queries::find_repository_provider_link_by_local_repository(&snapshot, &local.id)?
    else {
        return Ok(None);
    };
    let Some(repository) =
        queries::find_provider_repository(&snapshot, &link.provider_repository_id)?
    else {
        return Ok(None);
    };
    let Some(account) = queries::find_provider_account(&snapshot, &repository.provider_account_id)?
    else {
        return Ok(None);
    };
    let mut numbers = Vec::new();
    for (_, number) in queries::list_pull_request_identities(&snapshot, &repository.id)? {
        numbers.push(
            u64::try_from(number).map_err(|_| Error::Validation {
                reason: NEGATIVE_PULL_REQUEST_NUMBER.to_owned(),
            })?,
        );
    }
    let prefix = repository_prefix(repository.id.as_str());
    for (_, record) in snapshot.scan_prefix(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &prefix)? {
        numbers.push(record.value.key.number);
    }
    Ok(Some(LinkedPullRequests {
        origin: account.origin,
        remote_repository_id: repository.remote_repository_id,
        numbers,
    }))
}

impl SqlStore {
    pub async fn team_document_peer(&self, repository: String, document: String) -> Result<u64> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&repository, &document))?, move || {
            team_document_peer(durable.handle()?.as_ref(), &repository, &document)
        })
        .await
    }
}
