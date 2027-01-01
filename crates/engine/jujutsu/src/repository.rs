use std::path::Path;
use std::sync::Arc;

use jj_lib::commit::Commit;
use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
use jj_lib::default_backend_factories::{
    default_backend_factories, default_working_copy_factories,
};
use jj_lib::git_backend::GitBackend;
use jj_lib::object_id::ObjectId as _;
use jj_lib::op_walk::get_current_head_ops;
use jj_lib::repo::{ReadonlyRepo, Repo as _};
use jj_lib::settings::UserSettings;
use jj_lib::store_factories::StoreLoadError;
use jj_lib::workspace::{
    DefaultWorkspaceLoaderFactory, Workspace, WorkspaceLoadError, WorkspaceLoaderFactory as _,
};
use shared_errors::{Error, JujutsuRefusal};

use crate::read::{contained, refused, unreadable};

const WITHOUT_PROGRAMS: &str = r#"
fsmonitor.backend = "none"
git.executable-path = "/dev/null/absent"
signing.backend = "none"
signing.backends.gpg.program = "/dev/null/absent"
signing.backends.gpgsm.program = "/dev/null/absent"
signing.backends.ssh.program = "/dev/null/absent"
"#;
const NO_OPERATION: &str = "the operation log was being written";
const NO_WORKING_COPY: &str = "the workspace has no working-copy commit";

pub struct JujutsuRepository {
    pub(crate) workspace: Workspace,
    pub(crate) repo: Arc<ReadonlyRepo>,
}

impl JujutsuRepository {
    pub fn open(root: &Path) -> Result<Self, Error> {
        contained(async {
            let workspace = DefaultWorkspaceLoaderFactory
                .create(root)
                .and_then(|loader| {
                    loader.load(
                        &settings_without_programs()?,
                        &default_backend_factories(),
                        &default_working_copy_factories(),
                    )
                })
                .map_err(not_loaded)?;
            let repo = at_latest_operation(&workspace).await?;
            Ok(Self { workspace, repo })
        })
    }

    pub fn operation(&self) -> String {
        self.repo.op_id().hex()
    }

    pub fn keeps_commits_in(&self, git_directory: &Path) -> Result<bool, Error> {
        let Some(backend) = self.repo.store().backend_impl::<GitBackend>() else {
            return Ok(false);
        };
        Ok(backend.git_repo_path().canonicalize().map_err(unreadable)? == git_directory)
    }

    pub fn workspace(&self) -> &str {
        self.workspace.workspace_name().as_str()
    }

    pub(crate) async fn working_copy_commit(&self) -> Result<Commit, Error> {
        let id = self
            .repo
            .view()
            .get_wc_commit_id(self.workspace.workspace_name())
            .ok_or_else(|| refused(JujutsuRefusal::Unreadable, NO_WORKING_COPY))?;
        self.repo.store().get_commit_async(id).await.map_err(unreadable)
    }
}

fn settings_without_programs() -> Result<UserSettings, WorkspaceLoadError> {
    let invalid = |error: Box<dyn std::error::Error + Send + Sync>| {
        StoreLoadError::Backend(jj_lib::backend::BackendLoadError::new(error))
    };
    let mut config = StackedConfig::with_defaults();
    config.add_layer(
        ConfigLayer::parse(ConfigSource::CommandArg, WITHOUT_PROGRAMS)
            .map_err(|error| invalid(error.into()))?,
    );
    Ok(UserSettings::from_config_and_home_dir(config, None)
        .map_err(|error| invalid(error.into()))?)
}

async fn at_latest_operation(workspace: &Workspace) -> Result<Arc<ReadonlyRepo>, Error> {
    let loader = workspace.repo_loader();
    let operations = get_current_head_ops(loader.op_store(), loader.op_heads_store().as_ref())
        .await
        .map_err(unreadable)?;
    if operations.is_empty() {
        return Err(refused(JujutsuRefusal::Unreadable, NO_OPERATION));
    }
    let (repo, _) = loader
        .merge_operations(operations, Some(workspace.workspace_name()), None, [])
        .await
        .map_err(unreadable)?;
    Ok(repo)
}

fn not_loaded(error: WorkspaceLoadError) -> Error {
    match error {
        WorkspaceLoadError::StoreLoadError(error @ StoreLoadError::UnsupportedType { .. }) => {
            refused(JujutsuRefusal::UnsupportedStore, error.to_string())
        }
        error => unreadable(error),
    }
}
