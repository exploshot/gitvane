use std::env::VarError;
use std::sync::Arc;

use providers::device_key_vault::KeychainKeyVault;
use providers::team_document_iroh::{TEAM_RELAY_URL_ENV, TeamDocumentEndpoint};
use shared_errors::{Error, Result};
use team_docs::DeviceKey;
use workspace_runtime::presence::PresenceHost;
use workspace_runtime::space_presence::SpacePresence;
use workspace_runtime::team_identity::LOCAL_DEVICE_ACCOUNT;

const RELAY_URL_NOT_UNICODE: &str = "team document relay url variable is not valid UTF-8";

pub fn local_key_vault() -> KeychainKeyVault {
    KeychainKeyVault::new(LOCAL_DEVICE_ACCOUNT)
}

pub fn skipped_entry_text(entry: &git_engine::SkippedTeamDocumentRef) -> String {
    match &entry.cause {
        Some(cause) => format!("{}: {} ({cause})", entry.ref_name, entry.reason),
        None => format!("{}: {}", entry.ref_name, entry.reason),
    }
}

pub async fn bind_team_endpoint(
    key: &DeviceKey,
    trusted: impl Fn() -> Result<Vec<String>> + Send + Sync + 'static,
    room: Option<Arc<SpacePresence>>,
) -> Result<(TeamDocumentEndpoint, Arc<PresenceHost>)> {
    let relay = match std::env::var(TEAM_RELAY_URL_ENV) {
        Ok(url) => Some(url),
        Err(VarError::NotPresent) => None,
        Err(VarError::NotUnicode(_)) => {
            return Err(Error::Validation { reason: RELAY_URL_NOT_UNICODE.to_owned() });
        }
    };
    let endpoint = TeamDocumentEndpoint::bind(key, relay.as_deref()).await?;
    let presence = Arc::new(PresenceHost::new(key.device_id(), trusted).with_room(room));
    Ok((endpoint, presence))
}

pub struct PeerDocumentReplica(pub workspace_runtime::team_document_sync::PeerDocumentReplica);

impl providers::team_document_iroh::TeamDocumentReplica for PeerDocumentReplica {
    async fn converge(
        &self,
        document: String,
        requester: team_docs::DeviceId,
        remote: Option<Vec<u8>>,
    ) -> Result<git_engine::Converged> {
        self.0.converge(document, requester, remote).await
    }

    async fn trusted_devices(&self) -> Result<Vec<String>> {
        self.0.trusted_devices()
    }
}

pub struct TeamDocumentFailure {
    pub peer: Option<team_docs::DeviceId>,
    pub error: Error,
}

impl From<Error> for TeamDocumentFailure {
    fn from(error: Error) -> Self {
        Self { peer: None, error }
    }
}
