use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use providers::password_manager::SecretItem;
use providers::relay_spaces::{RelayRole, RelaySpace};
use serde::Serialize;
use shared_errors::{Error, RelayRefusal, RelaySpaceError, Result};
use shared_types::{SpaceDevice, SpaceRole, SpaceStatus};
use store::{SpaceKey, SpaceRejection, SqlStore, StoredSpaceEntryState};
use team_docs::{
    AdmissionCode, DeviceCode, DeviceId, RecordId, RecoveryKey, Seat, SpaceId, SpaceIdentity,
    Zeroizing, refuse,
};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::code_index::{CodeIndexService, CodeShare, share_code_index};
use workspace_runtime::live_spaces::{
    SpaceReport, SpaceTransfer, space_identity, space_status, synchronize,
};
use workspace_runtime::space_admin::{
    self, AdminOutcome, PastedDevice, Recovered, Removal, SpaceOffer,
};
use workspace_runtime::space_link::{self, LinkOutcome};
use workspace_runtime::space_log::SpaceLog;
use workspace_runtime::space_replica::{SpaceReplica, TakenVersion};
use workspace_runtime::space_sync::take_space_version;
use workspace_runtime::team_identity::trust_scope_at;

use crate::gitvane_account::GitVaneAccountRelay;
use crate::password_manager::{SavedSecret, save_secret_to};
pub use crate::space_log::SpaceAccountName;

const OPERATION: &str = "space_service";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CodeSharing {
    Off,
    On,
    Unavailable,
}

pub const GIT_PUBLISHING_CONSEQUENCE: &str = "Reviews of this repository can then be published \
    through Git again, including content that came from the space.";

pub const LINK_CONSEQUENCE: &str = "All branch reviews and local pull request reviews of this \
    repository, also the existing ones, will be shared with every member of the space. So will the \
    programmes that contain its pull requests: title, goal, groups, pull request titles and links, \
    steps, dependencies and pull request state. Notes on code in this repository, also the \
    existing ones, are shared with every member too.";

const RECOVERY_ITEM_TITLE: &str = "GitVane recovery code";
const RECOVERY_ITEM_NOTES: &str = "Opens the encrypted GitVane space named in the user name when \
    all devices are lost. The GitVane account is needed as well.";
const RECOVERY_ITEM_TAG: &str = "GitVane";

pub fn recovery_code_item(space: SpaceId, code: Zeroizing<String>) -> SecretItem {
    SecretItem {
        title: RECOVERY_ITEM_TITLE.to_owned(),
        username: space.to_hex(),
        secret: code,
        notes: RECOVERY_ITEM_NOTES.to_owned(),
        tags: vec![RECOVERY_ITEM_TAG.to_owned()],
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceSummary {
    pub space_id: String,
    pub role: SpaceRole,
    pub linked_repositories: usize,
    pub pending_change: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SpaceDeletion {
    Everywhere,
    Membership,
    LocalCopy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryLink {
    NotLinked,
    Linked { space: SpaceId, programmes: bool },
    Unlinked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConflictedDocument {
    pub name: String,
    pub scope: String,
}

fn conflicted(store: &SqlStore, space: &SpaceKey) -> Result<Vec<ConflictedDocument>> {
    let reused = StoredSpaceEntryState::Rejected(SpaceRejection::ReusedOperation);
    let names: BTreeSet<String> = store::list_space_entries(store, space)?
        .into_iter()
        .filter(|(_, row)| row.state == reused)
        .filter_map(|(_, row)| row.document)
        .collect();
    Ok(store::list_space_documents(store, space)?
        .into_iter()
        .filter(|document| names.contains(&document.name))
        .map(|document| ConflictedDocument { name: document.name, scope: document.scope })
        .collect())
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

    pub async fn account_spaces(&self) -> Result<Vec<RelaySpace>> {
        self.relay.space_account().await?.list_spaces().await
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

    pub async fn conflicts(&self, space: SpaceId) -> Result<Vec<ConflictedDocument>> {
        self.stored(move |store| conflicted(store, space.as_bytes())).await
    }

    pub async fn take_space_version(
        &self,
        space: SpaceId,
        document: String,
    ) -> Result<TakenVersion> {
        let mut replica = self.replica(space).await?;
        let mut relay = self.relay.space_connection().await?;
        take_space_version(&mut replica, &mut relay.log, document).await
    }

    pub async fn removed_trusted(&self, space: SpaceId) -> Result<Vec<SpaceDevice>> {
        space_admin::removed_trusted(&mut self.replica(space).await?).await
    }

    pub async fn drop_removed_trust(&self, space: SpaceId, device: DeviceId) -> Result<()> {
        space_admin::drop_removed_trust(&mut self.replica(space).await?, device).await
    }

    pub async fn account_names(
        &self,
        space: SpaceId,
    ) -> Result<BTreeMap<String, SpaceAccountName>> {
        self.relay.space_account().await?.account_names(space).await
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

    pub async fn save_recovery_code(
        &self,
        space: SpaceId,
        code: Zeroizing<String>,
        directories: Vec<PathBuf>,
        account: Option<String>,
        vault: String,
    ) -> Result<SavedSecret> {
        let store = Arc::clone(&self.store);
        run_blocking(OPERATION, move || {
            let item = recovery_code_item(space, code);
            save_secret_to(&directories, &store, &item, account.as_deref(), &vault)
        })
        .await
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
            let repository = trust_scope_at(store, &path)?;
            if let Some(link) = store::get_space_link(store, &repository)? {
                let shared = store::list_programme_links(store)?;
                return Ok(RepositoryLink::Linked {
                    space: SpaceId::from_bytes(link.space),
                    programmes: shared.iter().any(|(linked, _)| *linked == repository),
                });
            }
            Ok(match store::git_publishing_refusal(store, &repository)? {
                Some(_) => RepositoryLink::Unlinked,
                None => RepositoryLink::NotLinked,
            })
        })
        .await
    }

    pub async fn share_programmes(&self, path: String, shared: bool) -> Result<()> {
        self.stored(move |store| {
            store::share_repository_programmes(store, &trust_scope_at(store, &path)?, shared)
        })
        .await
    }

    pub async fn answer_programme_question(&self, space: SpaceId, shared: bool) -> Result<()> {
        self.stored(move |store| store::answer_programme_question(store, space.as_bytes(), shared))
            .await
    }

    pub async fn unlink(&self, path: String) -> Result<bool> {
        self.stored(move |store| {
            store::unlink_space_repository(store, &trust_scope_at(store, &path)?)
        })
        .await
    }

    pub async fn allow_git_publishing(&self, path: String) -> Result<()> {
        self.stored(move |store| space_link::allow_git_publishing(store, &path)).await
    }

    pub async fn sync(&self, space: SpaceId) -> Result<SpaceReport> {
        let mut replica = self.replica(space).await?;
        match self.transfer(&mut replica, SpaceTransfer::PullAndPublish).await {
            Err(Error::RelaySpace {
                reason:
                    RelaySpaceError::Relay(
                        RelayRefusal::StorageQuotaExceeded | RelayRefusal::InvalidSeqs,
                    ),
            }) => self.transfer(&mut replica, SpaceTransfer::MakeRoom).await,
            synced => synced,
        }
    }

    async fn transfer(
        &self,
        replica: &mut SpaceReplica,
        transfer: SpaceTransfer,
    ) -> Result<SpaceReport> {
        let mut relay = self.relay.space_connection().await?;
        synchronize(replica, transfer, &mut relay.account, &mut relay.log).await
    }

    pub async fn code_sharing(&self, space: SpaceId) -> Result<CodeSharing> {
        self.stored(move |store| {
            Ok(match store::shares_code_index(store, space.as_bytes())? {
                true => CodeSharing::On,
                false => CodeSharing::Off,
            })
        })
        .await
    }

    pub async fn set_code_sharing(&self, space: SpaceId, shared: bool) -> Result<()> {
        self.stored(move |store| store::set_code_index_sharing(store, space.as_bytes(), shared))
            .await
    }

    pub async fn code_index_offered(&self) -> Result<bool> {
        Ok(self.relay.space_connection().await?.log.shares_code_index())
    }

    pub async fn share_code_index(
        &self,
        index: Arc<CodeIndexService>,
        path: String,
    ) -> Result<CodeShare> {
        let (due_index, due_path) = (Arc::clone(&index), path.clone());
        let due = self.stored(move |store| due_index.code_share_due(store, &due_path)).await?;
        let Some(space) = due else {
            return Ok(CodeShare::Off);
        };
        let mut replica = self.replica(space).await?;
        let mut relay = self.relay.space_connection().await?;
        share_code_index(index, &mut replica, &mut relay.log, path).await
    }

    pub async fn mark_seen(&self, space: SpaceId, record: RecordId) -> Result<()> {
        space_admin::mark_seen(&mut self.replica(space).await?, record).await
    }

    pub async fn deletion(&self, space: SpaceId) -> Result<SpaceDeletion> {
        let listed = self.account_spaces().await?.into_iter().find(|listed| listed.id == space);
        match listed.map(|listed| listed.role) {
            Some(RelayRole::Owner) => Ok(SpaceDeletion::Everywhere),
            Some(RelayRole::Writer | RelayRole::Reader) => Ok(SpaceDeletion::Membership),
            None if self.is_stored(space).await? => Ok(SpaceDeletion::LocalCopy),
            None => Err(refuse(RelaySpaceError::NotStored)),
        }
    }

    pub async fn delete(&self, space: SpaceId) -> Result<SpaceDeletion> {
        let deletion = self.deletion(space).await?;
        let account = self.relay.space_account().await?;
        match deletion {
            SpaceDeletion::Everywhere => account.delete_space(space).await?,
            SpaceDeletion::Membership => account.leave_space(space, self.device().await?).await?,
            SpaceDeletion::LocalCopy => {}
        }
        self.stored(move |store| store::remove_space(store, space.as_bytes())).await?;
        Ok(deletion)
    }
}
