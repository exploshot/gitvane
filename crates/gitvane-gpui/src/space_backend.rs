use std::sync::Arc;

use gitvane_core::gitvane_account::GitVaneAccountRelay;
use gitvane_core::space_service::SpaceService;
use gitvane_core::team_document_endpoint::local_key_vault;
use providers::relay_spaces::RelayRole;
use shared_errors::Result;
use shared_types::SpaceDevice;
use shared_types::gitvane_account::GitVaneConnectionState;
use store::SqlStore;
use team_docs::{DeviceId, SpaceId};
use tokio::runtime::Handle;
use workspace_runtime::gitvane_account::GitVaneAccountService;
use workspace_runtime::live_spaces::LiveSpaces;

use crate::messages::escape_control;
use crate::model::{SpaceMember, SpaceOverview, SpaceRow};
use crate::runtime::{RuntimeFuture, run_on};

#[derive(Clone)]
pub struct SpaceBackend {
    handle: Handle,
    account: Arc<GitVaneAccountService>,
    service: Arc<SpaceService>,
    live: Arc<LiveSpaces>,
}

fn space_member(device: SpaceDevice) -> Result<SpaceMember> {
    Ok(SpaceMember {
        device: DeviceId::from_hex(&device.device_id)?,
        member: device.member_id,
        role: device.role,
        label: escape_control(&device.label).into(),
    })
}

impl SpaceBackend {
    pub fn new(
        handle: Handle,
        relay: Arc<GitVaneAccountRelay>,
        store: Arc<SqlStore>,
        live: LiveSpaces,
    ) -> Self {
        let accounts = Arc::clone(&relay);
        Self {
            handle,
            account: Arc::new(GitVaneAccountService::new(accounts)),
            service: Arc::new(SpaceService::new(relay, store)),
            live: Arc::new(live),
        }
    }

    pub fn from_environment(
        handle: Handle,
        store: Arc<SqlStore>,
        baked: Option<&'static str>,
    ) -> Result<Self> {
        let relay = Arc::new(GitVaneAccountRelay::from_environment(baked)?);
        let live = LiveSpaces::new(Arc::clone(&store), Arc::new(local_key_vault()));
        Ok(Self::new(handle, relay, store, live))
    }

    pub fn account(&self) -> Arc<GitVaneAccountService> {
        Arc::clone(&self.account)
    }

    pub fn live(&self) -> Arc<LiveSpaces> {
        Arc::clone(&self.live)
    }

    pub fn call<T, F>(&self, work: impl FnOnce(Arc<SpaceService>) -> F) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        run_on(&self.handle, work(Arc::clone(&self.service)))
    }

    pub fn overview(&self) -> RuntimeFuture<SpaceOverview> {
        let account = self.account();
        self.call(|service| async move {
            let mut overview = SpaceOverview {
                account: account.status().await?.state,
                device: None,
                spaces: Vec::new(),
                elsewhere: Vec::new(),
                failures: Vec::new(),
            };
            let mut listed = None;
            if overview.account == GitVaneConnectionState::Connected {
                overview.device = Some(service.device().await?);
                match service.account_spaces().await {
                    Ok(spaces) => listed = Some(spaces),
                    Err(error) => overview.failures.push(error),
                }
            }
            for stored in service.list().await? {
                let space = SpaceId::from_hex(&stored.space_id)?;
                let mut devices = Vec::new();
                match service.members(space).await {
                    Ok(status) => {
                        devices =
                            status.devices.into_iter().map(space_member).collect::<Result<_>>()?;
                    }
                    Err(error) => overview.failures.push(error),
                }
                let owner = listed.as_mut().map(|listed| {
                    let position =
                        listed.iter().position(|known| known.space_id == stored.space_id);
                    position.is_some_and(|at| listed.swap_remove(at).role == RelayRole::Owner)
                });
                overview.spaces.push(SpaceRow {
                    space,
                    admin: stored.role.is_admin(),
                    owner,
                    linked_repositories: stored.linked_repositories,
                    pending_change: stored.pending_change,
                    devices,
                });
            }
            for space in listed.into_iter().flatten() {
                overview.elsewhere.push(SpaceId::from_hex(&space.space_id)?);
            }
            Ok(overview)
        })
    }
}
