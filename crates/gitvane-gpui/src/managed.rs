use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::model_providers;
use gitvane_core::provider_accounts;
use gitvane_core::provider_service::ProviderService;
use shared_errors::{Error, Result};
use shared_types::account_registry::AccountId;
use store::{AccountRegistryMutation, SqlStore};
use tokio::runtime::Handle;
use workspace_runtime::{guest_layers, user_layers};

use crate::copy;
use crate::model::{
    ManagedCommand, ManagedPage, ManagedRow, about_rows, git_account_rows, guest_layer_rows,
    layer_rows, model_provider_rows, signing_rows,
};
use crate::runtime::{RuntimeFuture, run_on};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Error::Ipc { detail: format!("{}: {error}", copy::MANAGED_TASK_FAILED) })?
}

fn account(id: String) -> Result<AccountId> {
    AccountId::try_from(id).map_err(|reason| Error::AccountRegistry { reason })
}

#[derive(Clone)]
pub struct ManagedBackend {
    handle: Handle,
    store: Arc<SqlStore>,
    provider: Arc<ProviderService>,
    data_dir: PathBuf,
}

impl ManagedBackend {
    pub fn new(
        handle: Handle,
        store: Arc<SqlStore>,
        provider: Arc<ProviderService>,
        data_dir: PathBuf,
    ) -> Self {
        Self { handle, store, provider, data_dir }
    }

    pub fn load(&self, page: ManagedPage) -> RuntimeFuture<Vec<ManagedRow>> {
        let store = Arc::clone(&self.store);
        let data_dir = self.data_dir.clone();
        run_on(&self.handle, async move {
            match page {
                ManagedPage::GitAccounts => {
                    blocking(move || {
                        provider_accounts::list(&store).map(|listing| git_account_rows(&listing))
                    })
                    .await
                }
                ManagedPage::ModelProviders => {
                    let root = model_providers::model_provider_profile_root(&data_dir);
                    let snapshot = model_providers::snapshot_with_probe(store, &root).await?;
                    Ok(model_provider_rows(&snapshot))
                }
                ManagedPage::CommitSigning => {
                    blocking(|| {
                        git_engine::get_signing_settings(None)
                            .map(|settings| signing_rows(&settings))
                    })
                    .await
                }
                ManagedPage::GuestImage => guest_layers::status(&data_dir)
                    .await
                    .and_then(|layers| guest_layer_rows(&layers)),
                ManagedPage::UserLayers => {
                    user_layers::status(&data_dir).await.map(|layers| layer_rows(&layers))
                }
                ManagedPage::About => {
                    let settings_file =
                        blocking(move || store::global_settings_path(&store)).await?;
                    Ok(about_rows(APP_VERSION, &data_dir, &settings_file, store::SCHEMA_VERSION))
                }
            }
        })
    }

    pub fn run(&self, command: ManagedCommand) -> RuntimeFuture<()> {
        let store = Arc::clone(&self.store);
        let provider = Arc::clone(&self.provider);
        let data_dir = self.data_dir.clone();
        run_on(&self.handle, async move {
            let root = model_providers::model_provider_profile_root(&data_dir);
            match command {
                ManagedCommand::Disconnect(id) => provider.disconnect(&id).await,
                ManagedCommand::SetModelEnabled { account: id, enabled, revision } => {
                    let mutation =
                        AccountRegistryMutation::SetEnabled { account: account(id)?, enabled };
                    model_providers::mutate_with_probe(store, &root, revision, mutation)
                        .await
                        .map(drop)
                }
                ManagedCommand::RemoveModel { account: id, revision } => {
                    let mutation = AccountRegistryMutation::Remove(account(id)?);
                    model_providers::mutate_with_probe(store, &root, revision, mutation)
                        .await
                        .map(drop)
                }
                ManagedCommand::SetSigning { key, value } => {
                    blocking(move || git_engine::set_global_signing_value(key, value)).await
                }
                ManagedCommand::ActivateLayer(name) => {
                    user_layers::activate(&data_dir, &name).await.map(drop)
                }
                ManagedCommand::RemoveLayer(name) => user_layers::remove(&data_dir, &name).await,
                ManagedCommand::FetchGuestLayer(name) => {
                    let fetcher = providers::guest_layers::GuestLayerFetcher::new()?;
                    guest_layers::fetch(&data_dir, &name, &fetcher).await.map(drop)
                }
                ManagedCommand::RemoveGuestLayer(name) => {
                    guest_layers::remove(&data_dir, Some(name), None).await.map(drop)
                }
                ManagedCommand::RemoveAllGuestLayers => {
                    guest_layers::remove(&data_dir, None, None).await.map(drop)
                }
                ManagedCommand::PruneGuestLayers => {
                    guest_layers::prune(&data_dir, None).await.map(drop)
                }
                ManagedCommand::RefreshGuestLayers => {
                    guest_layers::status(&data_dir).await.map(drop)
                }
            }
        })
    }
}
