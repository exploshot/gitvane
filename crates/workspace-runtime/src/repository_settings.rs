use crate::jobs::{GitScheduler, MutationInterruption};
use crate::mutations::MutationAdmission;
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use std::path::Path;
use std::sync::Arc;

use git_engine::StructuralPolicy;
use shared_errors::{Error, Result};
use shared_types::RepositorySettings;
use shared_types::repository_settings::RepositorySettingsOperation;

const REPOSITORY_IDENTITY_NOT_UTF8: &str = "repository identity is not UTF-8";
const SETTINGS_SET_RESULT_MISSING: &str = "repository settings set returned no result";

pub(crate) fn identity(common_directory: &Path) -> Result<&str> {
    common_directory
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_IDENTITY_NOT_UTF8.to_owned() })
}

pub fn read(store: &store::SqlStore, common_directory: &Path) -> Result<RepositorySettings> {
    store::get_repository_settings(store, identity(common_directory)?)
}

pub fn write(
    store: &store::SqlStore,
    common_directory: &Path,
    settings: RepositorySettings,
) -> Result<RepositorySettings> {
    store::put_repository_settings(store, identity(common_directory)?, settings)
}

pub fn set(
    store: &store::SqlStore,
    common_directory: &Path,
    structural_merge_enabled: bool,
) -> Result<RepositorySettings> {
    let mut settings = read(store, common_directory)?;
    settings.structural_merge_enabled = Some(structural_merge_enabled);
    write(store, common_directory, settings)
}

pub fn set_os_sandbox_agents(
    store: &store::SqlStore,
    common_directory: &Path,
    enabled: bool,
) -> Result<RepositorySettings> {
    let mut settings = read(store, common_directory)?;
    settings.os_sandbox_agents_enabled = Some(enabled);
    store::put_repository_settings(store, identity(common_directory)?, settings)
}

pub fn execute(
    store: &store::SqlStore,
    common_directory: &Path,
    operation: RepositorySettingsOperation,
) -> Result<RepositorySettings> {
    match operation {
        RepositorySettingsOperation::Show => read(store, common_directory),
        RepositorySettingsOperation::SetStructuralMergeEnabled(enabled) => {
            set(store, common_directory, enabled)
        }
        RepositorySettingsOperation::SetOsSandboxAgentsEnabled(enabled) => {
            set_os_sandbox_agents(store, common_directory, enabled)
        }
    }
}

pub struct AdmittedRepositorySettingsSet {
    pub store: Arc<store::SqlStore>,
    pub operation: RepositorySettingsOperation,
    pub job: shared_types::JobId,
}

pub async fn execute_admitted_guarded_set<F>(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    admission: Arc<RepositoryAdmission>,
    gate: Arc<dyn MutationAdmission>,
    request: AdmittedRepositorySettingsSet,
    external_checkpoint: F,
) -> Result<RepositorySettings>
where
    F: Fn() -> Result<()> + Send + Sync + 'static,
{
    let AdmittedRepositorySettingsSet { store, operation, job } = request;
    let common = admission.common().to_path_buf();
    scheduler
        .run_mutation(MutationInterruption::Unsupported, Some(common), Some(job), move |context| {
            scope.validate_repository_admission(&admission)?;
            context.checkpoint()?;
            external_checkpoint()?;
            let guard = gate.acquire(Arc::clone(&admission))?;
            let mut result = None;
            guard.execute_with_publication(&mut |publication| {
                scope.validate_repository_admission(&admission)?;
                context.checkpoint()?;
                external_checkpoint()?;
                publication()?;
                result = Some(
                    admission.with_binding(|| execute(&store, admission.common(), operation))?,
                );
                Ok(())
            })?;
            result
                .ok_or_else(|| Error::Validation { reason: SETTINGS_SET_RESULT_MISSING.to_owned() })
        })
        .await
}

pub fn policy(store: &store::SqlStore, common_directory: &Path) -> Result<StructuralPolicy> {
    let settings = read(store, common_directory)?;
    Ok(StructuralPolicy::from_enabled(settings.structural_merge()))
}

pub fn policy_at(repository_path: &str) -> Result<StructuralPolicy> {
    let metadata = git_engine::repository_metadata(repository_path)?;
    let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
    policy(&store, metadata.common())
}
