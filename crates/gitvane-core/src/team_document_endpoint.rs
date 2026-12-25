use std::collections::BTreeSet;
use std::env::VarError;
use std::fs::{File, OpenOptions, TryLockError};
use std::net::SocketAddr;
use std::sync::Arc;

use providers::device_key_vault::KeychainKeyVault;
use providers::team_document_iroh::{PeerSyncOutcome, TEAM_RELAY_URL_ENV, TeamDocumentEndpoint};
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::{PresenceSettings, TeamRelay};
use store::SqlStore;
use team_docs::{DeviceId, DeviceKey};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::operational_settings::app_settings;
use workspace_runtime::presence::PresenceHost;
use workspace_runtime::space_presence::SpacePresence;
use workspace_runtime::team_identity::LOCAL_DEVICE_ACCOUNT;

use crate::gitvane_account::signed_in_relay;

const RELAY_URL_NOT_UNICODE: &str = "team document relay url variable is not valid UTF-8";
const RELAY_CHOICE_OPERATION: &str = "team_relay_choice";
const CLAIM_FILE: &str = "team-endpoint.lock";
const CLAIM_FAILED: &str = "the device identity could not be claimed";

pub fn local_key_vault() -> KeychainKeyVault {
    KeychainKeyVault::new(LOCAL_DEVICE_ACCOUNT)
}

pub fn skipped_entry_text(entry: &git_engine::SkippedTeamDocumentRef) -> String {
    match &entry.cause {
        Some(cause) => format!("{}: {} ({cause})", entry.ref_name, entry.reason),
        None => format!("{}: {}", entry.ref_name, entry.reason),
    }
}

fn overridden_relay() -> Result<Option<String>> {
    match std::env::var(TEAM_RELAY_URL_ENV) {
        Ok(url) => Ok(Some(url)),
        Err(VarError::NotPresent) => Ok(None),
        Err(VarError::NotUnicode(_)) => {
            Err(Error::Validation { reason: RELAY_URL_NOT_UNICODE.to_owned() })
        }
    }
}

pub(crate) fn uses_account_relay(store: &SqlStore) -> Result<bool> {
    Ok(overridden_relay()?.is_none() && app_settings(store)?.presence.relay == TeamRelay::Account)
}

pub fn choose_team_relay(
    overridden: Option<String>,
    settings: &PresenceSettings,
    account: impl FnOnce() -> Result<Option<String>>,
) -> Result<Option<String>> {
    if overridden.is_some() {
        return Ok(overridden);
    }
    match settings.relay {
        TeamRelay::Account => account(),
        TeamRelay::Own => {
            Ok(Some(settings.relay_url.clone()).filter(|address| !address.is_empty()))
        }
        TeamRelay::Off => Ok(None),
    }
}

fn claim_failed(error: std::io::Error) -> Error {
    Error::Ipc { detail: format!("{CLAIM_FAILED}: {error}") }
}

fn identity_file(store: &SqlStore) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.database_path().with_file_name(CLAIM_FILE))
        .map_err(claim_failed)
}

pub fn require_free_identity(store: &SqlStore) -> Result<()> {
    identity_file(store)?.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => {
            Error::TeamDocument { reason: TeamDocumentRejection::IdentityInUse }
        }
        TryLockError::Error(error) => claim_failed(error),
    })
}

pub async fn bind_team_endpoint(
    key: &DeviceKey,
    trusted: impl Fn() -> Result<Vec<String>> + Send + Sync + 'static,
    room: Option<Arc<SpacePresence>>,
    store: Arc<SqlStore>,
    baked_account_url: Option<&'static str>,
) -> Result<(TeamDocumentEndpoint, Arc<PresenceHost>)> {
    let overridden = overridden_relay()?;
    let claim = identity_file(&store)?;
    claim.lock_shared().map_err(claim_failed)?;
    let chosen = run_blocking(RELAY_CHOICE_OPERATION, move || {
        let settings = app_settings(&store)?;
        let offered = overridden.is_none() && settings.presence.relay == TeamRelay::Account;
        let relay = choose_team_relay(overridden, &settings.presence, || {
            signed_in_relay(baked_account_url)
        })?;
        Ok((relay, offered))
    })
    .await;
    let (relay, offered, unavailable) = match chosen {
        Ok((relay, offered)) => (relay, offered, None),
        Err(error) => (None, false, Some(error)),
    };
    let endpoint = match relay {
        Some(account) if offered => TeamDocumentEndpoint::bind_offering(key, &account).await?,
        fixed => TeamDocumentEndpoint::bind(key, fixed.as_deref()).await?,
    }
    .holding(claim);
    if let Some(error) = unavailable {
        endpoint.report_relay_failure(error);
    }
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

fn refused_for(outcome: &PeerSyncOutcome) -> Option<TeamDocumentRejection> {
    match &outcome.result {
        Err(Error::TeamDocument { reason }) => Some(reason.clone()),
        _ => None,
    }
}

fn is_retired(outcome: &PeerSyncOutcome) -> bool {
    refused_for(outcome) == Some(TeamDocumentRejection::GenerationRetired)
}

fn is_declined(outcome: &PeerSyncOutcome) -> bool {
    refused_for(outcome) == Some(TeamDocumentRejection::DocumentMismatch)
}

fn join_outcomes(known: &mut [PeerSyncOutcome], arrived: Vec<PeerSyncOutcome>) {
    for outcome in arrived {
        let Some(held) = known.iter_mut().find(|held| held.peer == outcome.peer) else {
            continue;
        };
        if is_declined(&outcome) {
            continue;
        }
        if is_declined(held) || is_retired(held) {
            held.result = outcome.result;
        } else if is_retired(&outcome) {
            continue;
        } else if let Ok(skipped) = &mut held.result {
            match outcome.result {
                Ok(more) => skipped.extend(more),
                Err(error) => held.result = Err(error),
            }
        }
    }
}

pub async fn sync_generations(
    endpoint: &TeamDocumentEndpoint,
    replica: &PeerDocumentReplica,
    document: &str,
    routes: &[(DeviceId, Vec<SocketAddr>)],
) -> Result<Vec<PeerSyncOutcome>> {
    let mut outcomes: Vec<PeerSyncOutcome> = Vec::new();
    let mut synced = BTreeSet::new();
    loop {
        while let Some(name) =
            replica.0.live_generations(document)?.into_iter().find(|name| !synced.contains(name))
        {
            let arrived = endpoint.sync_peers(replica, &name, routes).await;
            if synced.is_empty() {
                outcomes = arrived;
            } else {
                join_outcomes(&mut outcomes, arrived);
            }
            synced.insert(name);
        }
        if !outcomes.iter().any(is_retired) {
            return Ok(outcomes);
        }
        let mut adopted = false;
        for name in &replica.0.later_generations(document)? {
            let moved_on =
                |peer: DeviceId| outcomes.iter().any(|held| held.peer == peer && is_retired(held));
            let asked: Vec<_> =
                routes.iter().filter(|(peer, _)| moved_on(*peer)).cloned().collect();
            if asked.is_empty() {
                break;
            }
            let arrived = endpoint.sync_peers(replica, name, &asked).await;
            adopted = arrived.iter().any(|outcome| outcome.result.is_ok());
            join_outcomes(&mut outcomes, arrived);
            if adopted {
                break;
            }
        }
        if !adopted {
            return Ok(outcomes);
        }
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
