use std::env::VarError;
use std::sync::Arc;

use crate::space_log::{RelaySpaceAccount, SpaceConnection};
use crate::team_document_endpoint::local_key_vault;
use git_engine::network_timeouts::NetworkTimeouts;
use team_docs::{DeviceId, KeyVault};
use tokio::sync::{Mutex, broadcast};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::team_identity::local_device;

use providers::gitvane_account::{
    ACCOUNT_RELAY_URL_ENV, DeviceCredential, OsGitVaneAccountStore, RelayClient, RelayOrigin,
    RelayPoll, StoredAccount,
};
use providers::oauth::secret::OAuthSecret;
use providers::transport::{HttpTransport, ReqwestTransport, TransportConfig};
use shared_errors::{Error, Result};
use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEndpointStatus, GitVaneEnrollmentPoll,
};
use shared_types::team_relay_url_valid;
use workspace_runtime::gitvane_account::{
    AccountRelay, AccountWatch, AttemptCredential, EnrolledAttempt, GitVaneAccountService,
    RelayFuture, WatchHint, account_status,
};

pub const INVITE_ONLY: &str = "GitVane is invite-only at the moment. If the browser says that your \
    account needs an invitation, stop waiting and ask for one, or sign in with another account.";
const RELAY_URL_NOT_UNICODE: &str = "GitVane account relay url variable is not valid UTF-8";
const INSECURE_ACCOUNT_RELAY: &str = "GitVane account relay needs https";
const OPERATION: &str = "gitvane_account";
const UNAUTHORIZED_STATUS: u16 = 401;

struct ConfiguredRelay {
    client: RelayClient,
    store: OsGitVaneAccountStore,
    vault: Arc<dyn KeyVault + Send + Sync>,
    bound: Mutex<Option<String>>,
}

pub fn resolve_account_relay_url(
    runtime: Option<String>,
    baked: Option<&'static str>,
) -> Option<String> {
    match runtime {
        Some(raw) => Some(raw).filter(|raw| !raw.is_empty()),
        None => baked.filter(|raw| !raw.is_empty()).map(str::to_owned),
    }
}

fn configured_origin(baked: Option<&'static str>) -> Result<Option<RelayOrigin>> {
    let runtime = match std::env::var(ACCOUNT_RELAY_URL_ENV) {
        Ok(raw) => Some(raw),
        Err(VarError::NotPresent) => None,
        Err(VarError::NotUnicode(_)) => {
            return Err(Error::Validation { reason: RELAY_URL_NOT_UNICODE.to_owned() });
        }
    };
    resolve_account_relay_url(runtime, baked).map(|raw| RelayOrigin::parse(&raw)).transpose()
}

pub fn signed_in_relay(baked: Option<&'static str>) -> Result<Option<String>> {
    let Some(origin) = configured_origin(baked)? else {
        return Ok(None);
    };
    match OsGitVaneAccountStore::new(&origin).inspect()? {
        StoredAccount::Present(_) => {
            let address = origin.text();
            if !team_relay_url_valid(&address) {
                return Err(Error::Validation { reason: INSECURE_ACCOUNT_RELAY.to_owned() });
            }
            Ok(Some(address))
        }
        StoredAccount::Absent | StoredAccount::Malformed => Ok(None),
    }
}

pub struct GitVaneAccountRelay {
    configured: Option<ConfiguredRelay>,
}

impl GitVaneAccountRelay {
    pub fn from_environment(baked: Option<&'static str>) -> Result<Self> {
        let Some(origin) = configured_origin(baked)? else {
            return Ok(Self { configured: None });
        };
        let transport: Arc<dyn HttpTransport> =
            Arc::new(ReqwestTransport::new(TransportConfig::default())?);
        let store = OsGitVaneAccountStore::new(&origin);
        Ok(Self::new(RelayClient::new(transport, origin), store))
    }

    pub fn new(client: RelayClient, store: OsGitVaneAccountStore) -> Self {
        Self::with_key_vault(client, store, Arc::new(local_key_vault()))
    }

    pub fn with_key_vault(
        client: RelayClient,
        store: OsGitVaneAccountStore,
        vault: Arc<dyn KeyVault + Send + Sync>,
    ) -> Self {
        Self { configured: Some(ConfiguredRelay { client, store, vault, bound: Mutex::new(None) }) }
    }

    fn configured(&self) -> Result<&ConfiguredRelay> {
        self.configured.as_ref().ok_or(Error::GitVaneAccountUnconfigured)
    }

    pub(crate) fn vault(&self) -> Result<Arc<dyn KeyVault + Send + Sync>> {
        Ok(Arc::clone(&self.configured()?.vault))
    }

    pub(crate) async fn offers_relay(&self) -> Result<bool> {
        let client = &self.configured()?.client;
        Ok(team_relay_url_valid(&client.origin().text()) && client.offers_relay().await?)
    }

    pub(crate) async fn replace_phones(&self, signed_at: i64, phones: &[DeviceId]) -> Result<bool> {
        let relay = self.configured()?;
        let (store, vault) = (relay.store.clone(), Arc::clone(&relay.vault));
        let (credential, key) = run_blocking(OPERATION, move || {
            let credential = store.load()?.ok_or(Error::GitVaneAccountNotConnected)?;
            Ok((credential, local_device(vault.as_ref())?))
        })
        .await?;
        match relay.client.replace_phones(&credential, &key, signed_at, phones).await {
            Err(error) if is_unauthorized(&error) => Ok(true),
            replaced => replaced,
        }
    }

    pub(crate) async fn space_account(&self) -> Result<RelaySpaceAccount> {
        let relay = self.configured()?;
        let store = relay.store.clone();
        let credential = run_blocking(OPERATION, move || store.load())
            .await?
            .ok_or(Error::GitVaneAccountNotConnected)?;
        Ok(RelaySpaceAccount::new(relay.client.clone(), credential.token))
    }

    pub(crate) async fn space_connection(&self) -> Result<SpaceConnection> {
        let limits = NetworkTimeouts::from_overrides(None, None)?;
        SpaceConnection::open(self.space_account().await?, &limits).await
    }
}

pub fn account_service(baked: Option<&'static str>) -> Result<GitVaneAccountService> {
    Ok(GitVaneAccountService::new(Arc::new(GitVaneAccountRelay::from_environment(baked)?)))
}

fn is_unauthorized(error: &Error) -> bool {
    matches!(error, Error::GitVaneRelayRejected { status_code, .. } if *status_code == UNAUTHORIZED_STATUS)
}

impl AccountRelay for GitVaneAccountRelay {
    fn enroll(&self) -> RelayFuture<'_, EnrolledAttempt> {
        Box::pin(async move {
            let relay = self.configured()?;
            if relay.store.load()?.is_some() {
                return Err(Error::GitVaneAccountAlreadyConnected);
            }
            let platform = std::env::consts::OS;
            let enrollment = relay.client.enroll(platform, platform).await?;
            Ok(EnrolledAttempt {
                credential: AttemptCredential::new(enrollment.device_code.expose().to_owned()),
                user_code: enrollment.user_code,
                verification_url: enrollment.verification_url,
                expires_in_seconds: enrollment.expires_in_seconds,
                poll_interval_seconds: enrollment.interval_seconds,
            })
        })
    }

    fn poll<'a>(
        &'a self,
        credential: &'a AttemptCredential,
    ) -> RelayFuture<'a, GitVaneEnrollmentPoll> {
        Box::pin(async move {
            let relay = self.configured()?;
            let device_code = OAuthSecret::new(credential.expose())?;
            let key = local_device(relay.vault.as_ref())?;
            Ok(match relay.client.poll(&device_code, &key).await? {
                RelayPoll::Pending => GitVaneEnrollmentPoll::Pending,
                RelayPoll::SlowDown => GitVaneEnrollmentPoll::SlowDown,
                RelayPoll::Denied => GitVaneEnrollmentPoll::Denied,
                RelayPoll::Expired => GitVaneEnrollmentPoll::Expired,
                RelayPoll::Approved { device_id, token } => {
                    relay.store.save(&DeviceCredential { device_id: device_id.clone(), token })?;
                    *relay.bound.lock().await = Some(device_id.clone());
                    GitVaneEnrollmentPoll::Approved { device_id }
                }
            })
        })
    }

    fn local_status(&self) -> Result<GitVaneAccountStatus> {
        let Some(relay) = self.configured.as_ref() else {
            return Ok(account_status(GitVaneConnectionState::Unconfigured, None));
        };
        Ok(match relay.store.load()? {
            Some(credential) => {
                account_status(GitVaneConnectionState::Connected, Some(credential.device_id))
            }
            None => account_status(GitVaneConnectionState::Disconnected, None),
        })
    }

    fn status(&self) -> RelayFuture<'_, GitVaneAccountStatus> {
        Box::pin(async move {
            let Some(relay) = self.configured.as_ref() else {
                return Ok(account_status(GitVaneConnectionState::Unconfigured, None));
            };
            let Some(credential) = relay.store.load()? else {
                return Ok(account_status(GitVaneConnectionState::Disconnected, None));
            };
            let (state, endpoint) = match async {
                let devices = relay.client.list_devices(&credential.token).await?;
                if !devices
                    .iter()
                    .any(|device| device.id == credential.device_id && !device.revoked)
                {
                    return Ok((GitVaneConnectionState::Revoked, None));
                }
                let mut bound = relay.bound.lock().await;
                if bound.as_ref() != Some(&credential.device_id) {
                    let binding = async {
                        let key = local_device(relay.vault.as_ref())?;
                        relay
                            .client
                            .bind_endpoint_key(&credential.token, &credential.device_id, &key)
                            .await
                    }
                    .await;
                    if let Err(error) = binding {
                        if is_unauthorized(&error) {
                            return Err(error);
                        }
                        return Ok((
                            GitVaneConnectionState::Connected,
                            Some(GitVaneEndpointStatus::Unbound { code: error.code().to_owned() }),
                        ));
                    }
                    *bound = Some(credential.device_id.clone());
                }
                Ok((GitVaneConnectionState::Connected, Some(GitVaneEndpointStatus::Bound)))
            }
            .await
            {
                Ok(state) => state,
                Err(error) if is_unauthorized(&error) => (GitVaneConnectionState::Revoked, None),
                Err(error) => return Err(error),
            };
            Ok(GitVaneAccountStatus {
                endpoint,
                ..account_status(state, Some(credential.device_id))
            })
        })
    }

    fn watch(&self, hints: broadcast::Sender<WatchHint>) -> RelayFuture<'_, Box<dyn AccountWatch>> {
        Box::pin(async move {
            let connection = self.space_connection().await?.reporting(hints);
            Ok(Box::new(connection) as Box<dyn AccountWatch>)
        })
    }

    fn disconnect(&self) -> RelayFuture<'_, ()> {
        Box::pin(async move {
            let relay = self.configured()?;
            let credential = match relay.store.inspect()? {
                StoredAccount::Absent => return Err(Error::GitVaneAccountNotConnected),
                StoredAccount::Malformed => return relay.store.delete(),
                StoredAccount::Present(credential) => credential,
            };
            match relay.client.revoke(&credential.token, &credential.device_id).await {
                Ok(()) => {}
                Err(error) if is_unauthorized(&error) => {}
                Err(error) => return Err(error),
            }
            relay.store.delete()?;
            *relay.bound.lock().await = None;
            Ok(())
        })
    }
}
