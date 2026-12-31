use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::gitvane_account::GitVaneAccountRelay;
use gitvane_core::space_service::{CodeSharing, JoinOffer, RecoveryOffer, SpaceService};
use shared_errors::{Error, RelaySpaceError, Result};
use shared_types::SpaceDevice;
use shared_types::gitvane_account::GitVaneConnectionState;
use store::SqlStore;
use team_docs::{AdmissionCode, DeviceId, KeyVault, RecoveryKey, SpaceId, Zeroizing};
use tokio::runtime::Handle;
use workspace_runtime::gitvane_account::GitVaneAccountService;
use workspace_runtime::live_spaces::LiveSpaces;
use workspace_runtime::space_admin::{AdminOutcome, Recovered};

use crate::copy;
use crate::messages::escape_control;
use crate::model::{SpaceOverview, SpaceRow, SpaceSecret, SpaceStep};
use crate::password_backend::PasswordBackend;
use crate::runtime::{RuntimeFuture, run_on};

#[derive(Clone)]
pub struct SpaceBackend {
    handle: Handle,
    service: Arc<SpaceService>,
    pub(crate) relay: Arc<GitVaneAccountRelay>,
    pub account: Arc<GitVaneAccountService>,
    pub live: Arc<LiveSpaces>,
    pub passwords: PasswordBackend,
}

#[derive(Default)]
pub(crate) enum Held {
    #[default]
    Nothing,
    Join(JoinOffer),
    Recovery(SpaceId, RecoveryOffer),
    Replacement(Recovered),
}

#[derive(Default)]
pub(crate) struct Next {
    pub(crate) step: Option<SpaceStep>,
    pub(crate) held: Held,
    pub(crate) outcome: Option<(SpaceId, String, AdminOutcome)>,
    pub(crate) failure: Option<Error>,
    pub(crate) code_failure: Option<(SpaceId, &'static str, String)>,
    pub(crate) left: Option<SpaceId>,
    pub(crate) link: Option<String>,
    pub(crate) done: Option<(SpaceId, String)>,
    pub(crate) unshared_notes: Option<SpaceId>,
}

impl Next {
    fn show(step: SpaceStep, held: Held) -> Self {
        Self { step: Some(step), held, ..Self::default() }
    }

    fn end<T>(result: Result<T>) -> Self {
        Self { failure: result.err(), ..Self::default() }
    }
}

fn chosen<T>(options: &[T], choice: Option<usize>) -> Result<&T> {
    choice
        .and_then(|index| options.get(index))
        .ok_or_else(|| Error::Validation { reason: copy::SPACE_NOTHING_CHOSEN.to_owned() })
}

pub(crate) async fn new_recovery_code(service: &SpaceService, space: SpaceId) -> Result<SpaceStep> {
    let code = service.recovery_key(space).await?.to_code();
    Ok(SpaceStep::RecoveryCode { space, code, forced: false })
}

pub(crate) async fn advance(
    service: Arc<SpaceService>,
    step: SpaceStep,
    choice: Option<usize>,
    text: SpaceSecret,
    held: Held,
) -> Result<Next> {
    Ok(match (step, held) {
        (SpaceStep::Create, _) => {
            let space = SpaceId::from_hex(&service.create(&text).await?.space_id)?;
            match new_recovery_code(&service, space).await {
                Ok(step) => Next::show(step, Held::Nothing),
                Err(error) => Next {
                    code_failure: Some((
                        space,
                        copy::SPACE_WITHOUT_CODE.as_str(),
                        error.to_string(),
                    )),
                    ..Next::default()
                },
            }
        }
        (SpaceStep::JoinName, _) => {
            let own_code = Zeroizing::new(service.device_code(&text).await?);
            Next::show(SpaceStep::JoinCode { own_code }, Held::Nothing)
        }
        (SpaceStep::JoinCode { .. }, _) => {
            let offer = service.read_invitation(&AdmissionCode::decode(&text)?).await?;
            let (inviter, replaces_stored) = (offer.inviter(), offer.replaces_stored());
            Next::show(SpaceStep::JoinConfirm { inviter, replaces_stored }, Held::Join(offer))
        }
        (SpaceStep::JoinConfirm { .. }, Held::Join(offer)) => Next::end(service.join(offer).await),
        (SpaceStep::AddDevice { space, seats }, _) => {
            let device = Arc::new(service.read_device(space, &text).await?);
            Next::show(SpaceStep::Admit { space, device, seats }, Held::Nothing)
        }
        (SpaceStep::Admit { space, device, seats }, _) => {
            let seat = chosen(&seats, choice)?.0;
            let code = service.admit(space, &device, seat).await?.encode()?;
            Next::show(SpaceStep::Admitted { code }, Held::Nothing)
        }
        (SpaceStep::RecoverCode { space }, _) => {
            let offer = service.read_recovery(space, RecoveryKey::from_code(&text)?).await?;
            Next::show(SpaceStep::RecoverName, Held::Recovery(space, offer))
        }
        (SpaceStep::RecoverName, Held::Recovery(space, offer)) => {
            match service.recover(offer, &text).await {
                Ok(recovered) => {
                    let code = recovered.key().to_code();
                    let step = SpaceStep::RecoveryCode { space, code, forced: true };
                    Next::show(step, Held::Replacement(recovered))
                }
                failed => Next::end(failed),
            }
        }
        (SpaceStep::RecoveryCode { space, forced: true, .. }, Held::Replacement(recovered)) => {
            let failure = service.replace_recovery(recovered).await.err();
            let code_failure = failure.map(|error| {
                (space, copy::SPACE_RECOVERY_PENDING.as_str(), copy::space_code_unsure(&error))
            });
            Next { code_failure, ..Next::default() }
        }
        (SpaceStep::RecoveryCode { space, code, forced: false }, _) => {
            let key = RecoveryKey::from_code(&code)?;
            let outcome = service.set_recovery(space, Some(&key)).await?;
            let summary = copy::space_line(space, copy::SPACE_ATTENTION.as_str());
            Next { outcome: Some((space, summary, outcome)), ..Next::default() }
        }
        (SpaceStep::Remove { space, removal, label, .. }, _) => {
            let outcome = service.remove(space, removal).await?;
            let summary = copy::space_removal_open(&label);
            Next { outcome: Some((space, summary, outcome)), ..Next::default() }
        }
        (SpaceStep::Delete { space, .. }, _) => {
            service.delete(space).await?;
            Next { left: Some(space), ..Next::default() }
        }
        (SpaceStep::TakeVersion { space, document, .. }, _) => {
            let taken = service.take_space_version(space, document).await?;
            Next { done: Some((space, copy::space_version_taken(&taken))), ..Next::default() }
        }
        (SpaceStep::DropTrust { space, device, .. }, _) => {
            service.drop_removed_trust(space, device).await?;
            Next::default()
        }
        (SpaceStep::Link { path, spaces, moves_from, clones }, _) => {
            let space = *chosen(&spaces, choice)?;
            let linking = service.link(space, path.clone(), !clones.is_empty(), moves_from);
            let (moves_from, clones) =
                match linking.await {
                    Err(Error::RelaySpace {
                        reason: RelaySpaceError::LinkedElsewhere { space },
                    }) if moves_from.is_none() => (Some(SpaceId::from_bytes(space)), clones),
                    outcome => {
                        let outcome = outcome?;
                        if outcome.linked {
                            let unshared_notes = outcome.notes_elsewhere.then_some(space);
                            let link = Some(path);
                            return Ok(Next { link, unshared_notes, ..Next::default() });
                        }
                        let unknown = outcome.unknown_root.iter();
                        let unknown = unknown.map(copy::space_unknown_clone);
                        (moves_from, outcome.same_root.into_iter().chain(unknown).collect())
                    }
                };
            let step = SpaceStep::Link { path, spaces, moves_from, clones };
            Next::show(step, Held::Nothing)
        }
        (SpaceStep::Unlink { path, allow_git }, _) => {
            if allow_git {
                service.allow_git_publishing(path.clone()).await?;
            } else {
                service.unlink(path.clone()).await?;
            }
            Next { link: Some(path), ..Next::default() }
        }
        (
            SpaceStep::Admitted { .. }
            | SpaceStep::JoinConfirm { .. }
            | SpaceStep::RecoverName
            | SpaceStep::RecoveryCode { .. },
            _,
        ) => Next::default(),
    })
}

fn shown_devices(devices: Vec<SpaceDevice>) -> Result<Vec<(DeviceId, SpaceDevice)>> {
    devices
        .into_iter()
        .map(|mut entry| {
            entry.label = escape_control(&entry.label);
            Ok((DeviceId::from_hex(&entry.device_id)?, entry))
        })
        .collect()
}

impl SpaceBackend {
    pub fn new(
        handle: Handle,
        relay: Arc<GitVaneAccountRelay>,
        store: Arc<SqlStore>,
        vault: Arc<dyn KeyVault + Send + Sync>,
        directories: Vec<PathBuf>,
    ) -> Self {
        Self {
            passwords: PasswordBackend::new(handle.clone(), Arc::clone(&store), directories),
            handle,
            service: Arc::new(SpaceService::new(Arc::clone(&relay), Arc::clone(&store))),
            relay: Arc::clone(&relay),
            account: Arc::new(GitVaneAccountService::new(relay)),
            live: Arc::new(LiveSpaces::new(store, vault)),
        }
    }

    pub fn call<T, F>(&self, work: impl FnOnce(Arc<SpaceService>) -> F) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        run_on(&self.handle, work(Arc::clone(&self.service)))
    }

    pub fn overview(&self) -> RuntimeFuture<SpaceOverview> {
        let account = Arc::clone(&self.account);
        self.call(|service| async move {
            let mut overview = SpaceOverview {
                account: account.status().await?.state,
                device: None,
                spaces: Vec::new(),
                elsewhere: Some(Vec::new()),
                failures: Vec::new(),
            };
            for stored in service.list().await? {
                let space = SpaceId::from_hex(&stored.space_id)?;
                let (devices, removed_members) = match service.members(space).await {
                    Ok(status) => {
                        (shown_devices(status.devices)?, shown_devices(status.removed_members)?)
                    }
                    Err(error) => {
                        overview.failures.push(error);
                        (Vec::new(), Vec::new())
                    }
                };
                let removed_trusted = match service.removed_trusted(space).await {
                    Ok(removed) => shown_devices(removed)?,
                    Err(error) => {
                        overview.failures.push(error);
                        Vec::new()
                    }
                };
                let conflicts = match service.conflicts(space).await {
                    Ok(conflicts) => conflicts,
                    Err(error) => {
                        overview.failures.push(error);
                        Vec::new()
                    }
                };
                let code_index = match service.code_sharing(space).await {
                    Ok(sharing) => sharing,
                    Err(error) => {
                        overview.failures.push(error);
                        CodeSharing::Off
                    }
                };
                overview.spaces.push(SpaceRow {
                    space,
                    code_index,
                    admin: stored.role.is_admin(),
                    linked_repositories: stored.linked_repositories,
                    devices,
                    accounts: BTreeMap::new(),
                    conflicts,
                    removed_trusted,
                    removed_members,
                });
            }
            if overview.account == GitVaneConnectionState::Connected {
                overview.device = Some(service.device().await?);
                if overview.spaces.iter().any(|row| row.code_index == CodeSharing::On) {
                    match service.code_index_offered().await {
                        Ok(true) => {}
                        Ok(false) => overview
                            .spaces
                            .iter_mut()
                            .filter(|row| row.code_index == CodeSharing::On)
                            .for_each(|row| row.code_index = CodeSharing::Unavailable),
                        Err(error) => overview.failures.push(error),
                    }
                }
                match service.account_spaces().await {
                    Ok(listed) => {
                        let at_relay = overview
                            .spaces
                            .iter_mut()
                            .filter(|row| listed.iter().any(|space| space.id == row.space));
                        for row in at_relay {
                            match service.account_names(row.space).await {
                                Ok(accounts) => row.accounts = accounts,
                                Err(error) => overview.failures.push(error),
                            }
                        }
                        let unknown = |space: &SpaceId| {
                            overview.spaces.iter().all(|stored| stored.space != *space)
                        };
                        overview.elsewhere = Some(
                            listed.into_iter().map(|space| space.id).filter(unknown).collect(),
                        );
                    }
                    Err(error) => {
                        overview.elsewhere = None;
                        overview.failures.push(error);
                    }
                }
            }
            Ok(overview)
        })
    }
}
