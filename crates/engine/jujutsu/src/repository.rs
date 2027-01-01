use std::path::Path;
use std::sync::Arc;

use jj_lib::backend::BackendLoadError;
use jj_lib::commit::Commit;
use jj_lib::default_backend_factories::{
    default_backend_factories, default_working_copy_factories,
};
use jj_lib::default_index::DefaultIndexStore;
use jj_lib::git_backend::GitBackend;
use jj_lib::object_id::ObjectId as _;
use jj_lib::op_store::OperationId;
use jj_lib::op_walk::{closest_common_ancestors, get_current_head_ops};
use jj_lib::operation::Operation;
use jj_lib::repo::{MutableRepo, ReadonlyRepo, Repo as _};
use jj_lib::store_factories::{StoreFactories, StoreLoadError};
use jj_lib::workspace::{
    DefaultWorkspaceLoaderFactory, Workspace, WorkspaceLoadError, WorkspaceLoaderFactory as _,
};
use shared_errors::{Error, JujutsuRefusal};
use shared_types::CommitIdentity;

use crate::read::{contained, refused, unreadable};
use crate::settings::settings;

const NO_OPERATION: &str = "the operation log was being written";
const NO_COMMON_OPERATION: &str = "the operations share no start";
const NO_WORKING_COPY: &str = "the workspace has no working-copy commit";

pub struct JujutsuRepository {
    pub(crate) workspace: Workspace,
    pub(crate) repo: Arc<ReadonlyRepo>,
}

impl JujutsuRepository {
    pub fn open(root: &Path, index: &Path) -> Result<Self, Error> {
        let index = index.to_owned();
        let mut factories = default_backend_factories();
        factories.add_index_store(
            DefaultIndexStore::NAME,
            Box::new(move |_, _| {
                let own = DefaultIndexStore::init(&index).map_err(BackendLoadError::new)?;
                Ok(Box::new(own))
            }),
        );
        contained(async {
            let workspace = loaded(root, None, &factories)?;
            let repo = at_every_operation(&workspace).await?;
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

pub(crate) fn loaded(
    root: &Path,
    otherwise: Option<&CommitIdentity>,
    factories: &StoreFactories,
) -> Result<Workspace, Error> {
    let settings = settings(root, otherwise)?;
    DefaultWorkspaceLoaderFactory
        .create(root)
        .and_then(|loader| loader.load(&settings, factories, &default_working_copy_factories()))
        .map_err(not_loaded)
}

pub(crate) async fn at_latest_operation(workspace: &Workspace) -> Result<Arc<ReadonlyRepo>, Error> {
    let (repo, _) = workspace
        .repo_loader()
        .merge_operations(
            latest_operations(workspace).await?,
            Some(workspace.workspace_name()),
            None,
            [],
        )
        .await
        .map_err(unreadable)?;
    Ok(repo)
}

async fn latest_operations(workspace: &Workspace) -> Result<Vec<Operation>, Error> {
    let loader = workspace.repo_loader();
    let operations = get_current_head_ops(loader.op_store(), loader.op_heads_store().as_ref())
        .await
        .map_err(unreadable)?;
    if operations.is_empty() {
        return Err(refused(JujutsuRefusal::Unreadable, NO_OPERATION));
    }
    Ok(operations)
}

async fn at_every_operation(workspace: &Workspace) -> Result<Arc<ReadonlyRepo>, Error> {
    let loader = workspace.repo_loader();
    let mut operations = latest_operations(workspace).await?;
    operations.sort_unstable_by(|left, right| left.id().cmp(right.id()));
    let (first, others) = operations
        .split_first()
        .ok_or_else(|| refused(JujutsuRefusal::Unreadable, NO_OPERATION))?;
    let repo = loader.load_at(first).await.map_err(unreadable)?;
    if others.is_empty() {
        return Ok(repo);
    }
    let mut joined = MutableRepo::new(repo.clone(), repo.readonly_index(), repo.view());
    let mut seen = vec![first.clone()];
    let mut id = first.id().to_bytes();
    for other in others {
        let shared = closest_common_ancestors(seen.clone(), [other.clone()])
            .await
            .map_err(unreadable)?
            .into_iter()
            .next()
            .ok_or_else(|| refused(JujutsuRefusal::Unreadable, NO_COMMON_OPERATION))?;
        let shared = loader.load_at(&shared).await.map_err(unreadable)?;
        let theirs = loader.load_at(other).await.map_err(unreadable)?;
        joined.merge(&shared, &theirs).await.map_err(unreadable)?;
        for replaced in shared.view().heads().difference(theirs.view().heads()) {
            joined.remove_head(replaced);
        }
        id.iter_mut().zip(other.id().as_bytes()).for_each(|(byte, other)| *byte ^= other);
        seen.push(other.clone());
    }
    let (index, view, _) = joined.consume().await.map_err(unreadable)?;
    let mut record = first.store_operation().clone();
    record.parents = operations.iter().map(|operation| operation.id().clone()).collect();
    let operation = Operation::new(loader.op_store().clone(), OperationId::new(id), record);
    let index = loader.index_store().write_index(index, &operation).map_err(unreadable)?;
    Ok(loader.create_from(operation, view, index))
}

fn not_loaded(error: WorkspaceLoadError) -> Error {
    match error {
        WorkspaceLoadError::StoreLoadError(error @ StoreLoadError::UnsupportedType { .. }) => {
            refused(JujutsuRefusal::UnsupportedStore, error.to_string())
        }
        error => unreadable(error),
    }
}
