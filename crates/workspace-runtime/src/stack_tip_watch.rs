use crate::blocking::run_blocking;
use crate::mutations::MutationOperation;
use shared_errors::{Error, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::{CommitOid, SqlStore};

const BEGIN_OPERATION: &str = "stack_tip_watch_begin";
const SETTLE_OPERATION: &str = "stack_tip_watch_settle";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const STACK_VANISHED: &str = "stack vanished while following a branch rewrite";

struct FollowedTip {
    stack_id: String,
    branch_name: String,
    tip: String,
}

pub(crate) struct StackTipWatch {
    store: Arc<SqlStore>,
    repository_path: PathBuf,
    repository_identity: String,
    followed: Vec<FollowedTip>,
}

pub(crate) fn rewrites_branch_tip(operation: &MutationOperation) -> bool {
    matches!(
        operation,
        MutationOperation::AmendCommit { .. }
            | MutationOperation::ResetBranch { .. }
            | MutationOperation::ExecuteRebase { .. }
            | MutationOperation::RunNativeRebase { .. }
            | MutationOperation::ContinueNativeRebase { .. }
            | MutationOperation::ContinueRebase { .. }
    )
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })
}

fn branch_tip(repository: &git_engine::StackRepository, branch: &str) -> Result<Option<String>> {
    match repository.branch_tip(branch) {
        Ok(tip) => Ok(Some(tip)),
        Err(Error::GitRefNotFound { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn open_repository(path: &Path) -> Result<git_engine::StackRepository> {
    git_engine::StackRepository::open(utf8(path)?, git_engine::STACK_ANCESTRY_MAX_COMMITS)
}

impl StackTipWatch {
    pub(crate) async fn begin(repository_path: PathBuf) -> Result<Option<Self>> {
        let path = repository_path.clone();
        let (store, identity) = run_blocking(BEGIN_OPERATION, move || {
            let identity = git_engine::repository_identity(utf8(&path)?)?;
            let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
            Ok((store, utf8(&identity)?.to_owned()))
        })
        .await?;
        let store = Arc::new(store);
        let records = store.list_stacks_for_repository(identity.clone()).await?;
        if records.is_empty() {
            return Ok(None);
        }
        let path = repository_path.clone();
        let followed = run_blocking(BEGIN_OPERATION, move || {
            let repository = open_repository(&path)?;
            let mut followed = Vec::new();
            for record in &records {
                for node in &record.nodes {
                    let tip = branch_tip(&repository, &node.branch_name)?;
                    if tip.as_deref() == Some(node.tip_oid.as_str()) {
                        followed.push(FollowedTip {
                            stack_id: record.id.clone(),
                            branch_name: node.branch_name.clone(),
                            tip: node.tip_oid.as_str().to_owned(),
                        });
                    }
                }
            }
            Ok(followed)
        })
        .await?;
        Ok(Some(Self { store, repository_path, repository_identity: identity, followed }))
    }

    pub(crate) async fn settle(self) -> Result<()> {
        let Self { store, repository_path, repository_identity, followed } = self;
        let moved = run_blocking(SETTLE_OPERATION, move || {
            let repository = open_repository(&repository_path)?;
            let mut moved: BTreeMap<String, Vec<(String, CommitOid)>> = BTreeMap::new();
            for tip in followed {
                if let Some(now) = branch_tip(&repository, &tip.branch_name)?
                    && now != tip.tip
                {
                    moved
                        .entry(tip.stack_id)
                        .or_default()
                        .push((tip.branch_name, CommitOid::parse(&now)?));
                }
            }
            Ok(moved)
        })
        .await?;
        for (stack_id, tips) in moved {
            let expected = store
                .load_stack_with_import(stack_id.clone(), repository_identity.clone())
                .await?
                .ok_or_else(|| Error::Validation {
                    reason: format!("{STACK_VANISHED}: {stack_id}"),
                })?;
            let mut replacement = expected.stack.clone();
            for node in &mut replacement.nodes {
                if let Some((_, tip)) = tips.iter().find(|(branch, _)| *branch == node.branch_name)
                {
                    node.tip_oid = tip.clone();
                }
            }
            replacement.updated_at_unix_ms = now_unix_ms()?;
            store.replace_stack_if_unchanged(expected, replacement).await?;
        }
        Ok(())
    }
}

fn now_unix_ms() -> Result<i64> {
    crate::unix_millis::now()
        .map_err(|error| Error::Validation { reason: format!("{SETTLE_OPERATION}: {error:?}") })
}
