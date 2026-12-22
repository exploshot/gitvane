use std::sync::Arc;

use providers::relay_spaces::RelayRole;
use serde::Serialize;
use shared_errors::{Error, RelaySpaceError, Result};
use shared_types::{SpaceRole, SpaceStatus};
use store::SqlStore;
use team_docs::{
    AdmissionCode, DeviceCode, DeviceId, RecordId, RecoveryKey, Seat, SpaceId, SpaceIdentity,
};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::live_spaces::{
    SpaceReport, SpaceTransfer, space_identity, space_status, synchronize,
};
use workspace_runtime::space_admin::{
    self, AdminOutcome, PastedDevice, Recovered, Removal, SpaceOffer,
};
use workspace_runtime::space_link::{self, LinkOutcome};
use workspace_runtime::space_replica::SpaceReplica;
use workspace_runtime::team_identity::trust_scope_at;

use crate::gitvane_account::GitVaneAccountRelay;

const OPERATION: &str = "space_service";

pub const GIT_PUBLISHING_CONSEQUENCE: &str = "Reviews of this repository can then be published \
    through Git again, including content that came from the space.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceSummary {
    pub space_id: String,
    pub role: SpaceRole,
    pub linked_repositories: usize,
    pub pending_change: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSpace {
    pub space_id: String,
    pub role: RelayRole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SpaceDeletion {
    Everywhere,
    LocalCopy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryLink {
    NotLinked,
    Linked(SpaceId),
    Unlinked,
}

pub struct JoinOffer {
    offer: SpaceOffer,
    replaces_stored: bool,
}

impl JoinOffer {
    pub fn inviter(&self) -> DeviceId {
        self.offer.signer()
    }

    pub fn status(&self) -> SpaceStatus {
        self.offer.status()
    }

    pub fn replaces_stored(&self) -> bool {
        self.replaces_stored
    }
}

pub struct RecoveryOffer {
    recovery: RecoveryKey,
    offer: SpaceOffer,
}

impl RecoveryOffer {
    pub fn status(&self) -> SpaceStatus {
        self.offer.status()
    }
}

pub struct SpaceService {
    relay: Arc<GitVaneAccountRelay>,
    store: Arc<SqlStore>,
}

fn refused(reason: RelaySpaceError) -> Error {
    Error::RelaySpace { reason }
}

impl SpaceService {
    pub fn new(relay: Arc<GitVaneAccountRelay>, store: Arc<SqlStore>) -> Self {
        Self { relay, store }
    }

    async fn identity(&self) -> Result<Arc<SpaceIdentity>> {
        space_identity(self.relay.vault()?).await
    }

    pub async fn device(&self) -> Result<DeviceId> {
        Ok(self.identity().await?.device_id())
    }

    async fn replica(&self, space: SpaceId) -> Result<SpaceReplica> {
        SpaceReplica::open(Arc::clone(&self.store), self.identity().await?, space).await
    }

    async fn stored<T: Send + 'static>(
        &self,
        work: impl FnOnce(&SqlStore) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let store = Arc::clone(&self.store);
        run_blocking(OPERATION, move || work(&store)).await
    }

    async fn is_stored(&self, space: SpaceId) -> Result<bool> {
        self.stored(move |store| Ok(store::get_space(store, space.as_bytes())?.is_some())).await
    }

    pub async fn list(&self) -> Result<Vec<SpaceSummary>> {
        self.stored(|store| {
            let links = store::list_space_links(store)?;
            Ok(store::list_spaces(store)?
                .into_iter()
                .map(|(space, record)| SpaceSummary {
                    space_id: SpaceId::from_bytes(space).to_hex(),
                    role: record.space.role,
                    linked_repositories: links
                        .iter()
                        .filter(|(_, link)| link.space == space)
                        .count(),
                    pending_change: record.space.admin_work.is_some(),
                })
                .collect())
        })
        .await
    }

    pub async fn account_spaces(&self) -> Result<Vec<AccountSpace>> {
        let listed = self.relay.space_account()?.list_spaces().await?;
        Ok(listed
            .into_iter()
            .map(|space| AccountSpace { space_id: space.id.to_hex(), role: space.role })
            .collect())
    }

    pub async fn device_code(&self, label: &str) -> Result<String> {
        DeviceCode::new(self.identity().await?.as_ref(), label)?.encode()
    }

    pub async fn create(&self, label: &str) -> Result<SpaceStatus> {
        let identity = self.identity().await?;
        DeviceCode::new(&identity, label)?;
        let mut relay = self.relay.space_connection().await?;
        let store = Arc::clone(&self.store);
        let mut replica =
            space_admin::create(store, identity, label, &mut relay.account, &mut relay.log).await?;
        space_status(&mut replica).await
    }

    pub async fn members(&self, space: SpaceId) -> Result<SpaceStatus> {
        space_status(&mut self.replica(space).await?).await
    }

    pub async fn read_device(&self, space: SpaceId, code: &str) -> Result<PastedDevice> {
        space_admin::paste(&mut self.replica(space).await?, code).await
    }

    pub async fn admit(
        &self,
        space: SpaceId,
        device: &PastedDevice,
        seat: Seat,
    ) -> Result<AdmissionCode> {
        let mut replica = self.replica(space).await?;
        let mut relay = self.relay.space_connection().await?;
        space_admin::admit(&mut replica, &mut relay.account, &mut relay.log, device, seat).await
    }

    pub async fn read_invitation(&self, code: &AdmissionCode) -> Result<JoinOffer> {
        let identity = self.identity().await?;
        let mut relay = self.relay.space_connection().await?;
        let offer = space_admin::join(&identity, &mut relay.account, &mut relay.log, code).await?;
        Ok(JoinOffer { offer, replaces_stored: self.is_stored(code.space()).await? })
    }

    pub async fn join(&self, invitation: JoinOffer) -> Result<SpaceStatus> {
        let store = Arc::clone(&self.store);
        let mut replica =
            space_admin::confirm(store, self.identity().await?, invitation.offer).await?;
        space_status(&mut replica).await
    }

    pub async fn remove(&self, space: SpaceId, removal: Removal) -> Result<AdminOutcome> {
        let mut replica = self.replica(space).await?;
        let mut relay = self.relay.space_connection().await?;
        space_admin::remove(&mut replica, &mut relay.account, &mut relay.log, removal).await
    }

    pub async fn recovery_key(&self, space: SpaceId) -> Result<RecoveryKey> {
        space_admin::recovery_key(&mut self.replica(space).await?).await
    }

    pub async fn set_recovery(
        &self,
        space: SpaceId,
        recovery: Option<&RecoveryKey>,
    ) -> Result<AdminOutcome> {
        let mut replica = self.replica(space).await?;
        let mut relay = self.relay.space_connection().await?;
        space_admin::set_recovery(&mut replica, &mut relay.account, &mut relay.log, recovery).await
    }

    pub async fn read_recovery(
        &self,
        space: SpaceId,
        recovery: RecoveryKey,
    ) -> Result<RecoveryOffer> {
        let mut relay = self.relay.space_connection().await?;
        let offer = space_admin::unlock(&recovery, &mut relay.log, space).await?;
        Ok(RecoveryOffer { recovery, offer })
    }

    pub async fn recover(&self, offer: RecoveryOffer, label: &str) -> Result<Recovered> {
        let RecoveryOffer { recovery, offer } = offer;
        let mut relay = self.relay.space_connection().await?;
        space_admin::recover(
            Arc::clone(&self.store),
            &recovery,
            self.identity().await?,
            label,
            offer,
            &mut relay.account,
            &mut relay.log,
        )
        .await
    }

    pub async fn replace_recovery(&self, recovered: Recovered) -> Result<SpaceStatus> {
        let mut relay = self.relay.space_connection().await?;
        let mut replica = recovered.replace_code(&mut relay.account, &mut relay.log).await?;
        space_status(&mut replica).await
    }

    pub async fn link(
        &self,
        space: SpaceId,
        path: String,
        clones_confirmed: bool,
        moves_from: Option<SpaceId>,
    ) -> Result<LinkOutcome> {
        self.stored(move |store| {
            space_link::link(store, &path, space, clones_confirmed, moves_from)
        })
        .await
    }

    pub async fn repository_link(&self, path: String) -> Result<RepositoryLink> {
        self.stored(move |store| {
            let repository = trust_scope_at(&path)?;
            if let Some(link) = store::get_space_link(store, &repository)? {
                return Ok(RepositoryLink::Linked(SpaceId::from_bytes(link.space)));
            }
            Ok(match store::git_publishing_refusal(store, &repository)? {
                Some(_) => RepositoryLink::Unlinked,
                None => RepositoryLink::NotLinked,
            })
        })
        .await
    }

    pub async fn unlink(&self, path: String) -> Result<bool> {
        self.stored(move |store| store::unlink_space_repository(store, &trust_scope_at(&path)?))
            .await
    }

    pub async fn allow_git_publishing(&self, path: String) -> Result<()> {
        self.stored(move |store| space_link::allow_git_publishing(store, &path)).await
    }

    pub async fn sync(&self, space: SpaceId) -> Result<SpaceReport> {
        let identity = self.identity().await?;
        let mut relay = self.relay.space_connection().await?;
        synchronize(
            Arc::clone(&self.store),
            identity,
            space,
            SpaceTransfer::PullAndPublish,
            &mut relay.account,
            &mut relay.log,
        )
        .await
    }

    pub async fn mark_seen(&self, space: SpaceId, record: RecordId) -> Result<()> {
        space_admin::mark_seen(&mut self.replica(space).await?, record).await
    }

    pub async fn delete(&self, space: SpaceId) -> Result<SpaceDeletion> {
        let account = self.relay.space_account()?;
        let listed = account.list_spaces().await?.into_iter().find(|listed| listed.id == space);
        let deletion = match listed.map(|listed| listed.role) {
            Some(RelayRole::Owner) => {
                account.delete_space(space).await?;
                SpaceDeletion::Everywhere
            }
            Some(_) => return Err(refused(RelaySpaceError::NotAdmin)),
            None if self.is_stored(space).await? => SpaceDeletion::LocalCopy,
            None => return Err(refused(RelaySpaceError::NotStored)),
        };
        self.stored(move |store| store::remove_space(store, space.as_bytes())).await?;
        Ok(deletion)
    }
}
