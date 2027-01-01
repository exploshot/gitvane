use super::*;
use text_sources::copy;

const SPLIT_LABEL: &str = "Split changes";
const INDEX_BEFORE: &str = "index-before";
const INDEX_AFTER: &str = "index-after";
const RECORD_REFLOG: &str = "split changes recorded";
const BLOB_MODE: i32 = 0o100644;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SplitState {
    pub(super) index_before: Option<String>,
    pub(super) index_after: Option<String>,
    pub(super) trees: Vec<String>,
    heads: Vec<String>,
}

pub(crate) struct SplitLedger {
    ref_name: String,
    entry: UndoEntry,
    environment: GitEnvironmentPolicy,
}

impl SplitLedger {
    pub(crate) fn begin(
        path: &str,
        environment: GitEnvironmentPolicy,
        trees: &[Oid],
    ) -> Result<Self, Error> {
        let repo = open_repository(path)?;
        let index_before = index_image(&repo)?;
        let split = SplitState {
            index_after: index_before.clone(),
            index_before,
            trees: trees.iter().map(Oid::to_string).collect(),
            heads: Vec::new(),
        };
        let scope = UndoScope {
            kind: UndoKind::Commit,
            label: SPLIT_LABEL.to_owned(),
            head: true,
            branches: Vec::new(),
            tags: Vec::new(),
            stash: false,
            continuation: false,
        };
        let pending = begin_undo_with_split(path, scope, environment, Some(split))?
            .ok_or_else(|| invalid(copy::MALFORMED_MANIFEST))?;
        let entry = read_entry(&repo, &repo.find_reference(&pending.ref_name).map_err(git_error)?)?
            .ok_or_else(|| invalid(copy::MALFORMED_MANIFEST))?;
        Ok(Self { ref_name: pending.ref_name, entry, environment })
    }

    pub(crate) fn id(&self) -> &str {
        &self.entry.id
    }

    // Written before the branch moves, so a crash keeps the step.
    pub(crate) fn record(&mut self, repo: &Repository, commit: Oid) -> Result<(), Error> {
        let tree = repo.find_commit(commit).map_err(git_error)?.tree_id();
        let message = &mut self.entry.message;
        let split = message.split.as_mut().ok_or_else(|| invalid(copy::MALFORMED_MANIFEST))?;
        split.trees.push(tree.to_string());
        for tracked in &mut message.refs {
            tracked.after = match &tracked.before {
                Some(RefValueRecord::Object { .. }) => {
                    if let Some(RefValueRecord::Object { oid }) = &tracked.after {
                        split.heads.push(oid.clone());
                    }
                    Some(RefValueRecord::Object { oid: commit.to_string() })
                }
                symbolic => symbolic.clone(),
            };
        }
        self.publish(repo)
    }

    pub(crate) fn close(mut self, repo: &Repository, index: Option<Oid>) -> Result<(), Error> {
        if let (Some(split), Some(tree)) = (&mut self.entry.message.split, index) {
            split.trees.push(tree.to_string());
        }
        for tracked in &mut self.entry.message.refs {
            tracked.after = read_ref_value(repo, &tracked.name)?;
        }
        self.publish(repo)?;
        apply::supersede(repo, self.environment)?;
        let mut repo = Repository::open(repo.path()).map_err(git_error)?;
        let identity = crate::ref_ledger::worktree_identity(&repo);
        let keep = BTreeSet::from([self.entry.id]);
        tidy_and_evict(&mut repo, &identity, self.environment, &keep);
        Ok(())
    }

    fn publish(&mut self, repo: &Repository) -> Result<(), Error> {
        let message = &mut self.entry.message;
        let index = index_image(repo)?;
        if let Some(split) = &mut message.split {
            split.index_after = index;
        }
        message.status = UndoMessageStatus::Applied;
        message.changed_at_ms = next_timestamp(repo)?;
        let names = message.refs.iter().map(|tracked| tracked.name.as_str());
        message.branch_config_after = Some(branch_configs(repo, names)?);
        self.entry.oid = apply::revision(repo, &self.entry)?;
        repo.reference(&self.ref_name, self.entry.oid, true, RECORD_REFLOG).map_err(git_error)?;
        let ref_path = repo.commondir().join(&self.ref_name);
        crate::ref_ledger::sync_with_parents(OPERATION, repo, &[&ref_path])
    }
}

// A split that died before its first commit only moved the index, so it counts
// as applied with unmoved refs and can be undone.
pub(super) fn unrecorded(message: &mut UndoMessage) {
    if message.split.is_none() || message.status != UndoMessageStatus::Pending {
        return;
    }
    message.status = UndoMessageStatus::Applied;
    for tracked in &mut message.refs {
        tracked.after.clone_from(&tracked.before);
    }
    message.branch_config_after.clone_from(&message.branch_config_before);
}

// A crash can leave the branch at an earlier commit of the same split.
pub(super) fn settle(repo: &Repository, message: &mut UndoMessage) -> Result<(), Error> {
    let Some(split) = &message.split else {
        return Ok(());
    };
    for tracked in &mut message.refs {
        let current = read_ref_value(repo, &tracked.name)?;
        let reached = current == tracked.before
            || matches!(&current, Some(RefValueRecord::Object { oid }) if split.heads.contains(oid));
        if reached {
            tracked.after = current;
        }
    }
    Ok(())
}

fn index_image(repo: &Repository) -> Result<Option<String>, Error> {
    let index = repo.index().map_err(git_error)?;
    let path = index.path().ok_or_else(|| invalid(copy::MALFORMED_MANIFEST))?;
    match std::fs::read(path) {
        Ok(bytes) => repo.blob(&bytes).map(|oid| Some(oid.to_string())).map_err(git_error),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(crate::ref_ledger::io_error(OPERATION, path, error)),
    }
}

pub(super) fn entry_tree<'repo>(
    repo: &'repo Repository,
    message: &UndoMessage,
) -> Result<git2::Tree<'repo>, Error> {
    let Some(split) = &message.split else {
        return empty_tree(repo);
    };
    let mut tree = repo.treebuilder(None).map_err(git_error)?;
    for (name, oid) in [(INDEX_BEFORE, &split.index_before), (INDEX_AFTER, &split.index_after)] {
        if let Some(oid) = oid {
            let oid = Oid::from_str(oid).map_err(git_error)?;
            tree.insert(name, oid, BLOB_MODE).map_err(git_error)?;
        }
    }
    repo.find_tree(tree.write().map_err(git_error)?).map_err(git_error)
}
