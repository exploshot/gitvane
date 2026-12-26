use std::{
    collections::BTreeSet,
    fs,
    io::ErrorKind,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use git2::{IndexEntryExtendedFlag, Oid, Repository};
use shared_errors::Error;

use crate::{
    GitEnvironmentPolicy, atomic_write,
    commit_writer::{CommitDraft, identity, write_commit_object},
    external_filter::with_clean_filters,
    open_change::OpenChange,
    ref_transaction::transaction,
    repository::git_err,
    tree_merge::{MergeBase, MergeRequest, MergeSide, apply_merge, merge_trees},
    tree_switch::{self, IgnoredFiles},
};

const OPERATION: &str = "autostash";
const STASH_REF: &str = "refs/stash";
const MESSAGE: &str = "autostash";
const MAX_REF_BYTES: u64 = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AutostashFile {
    Rebase,
    ApplyRebase,
    Merge,
}

impl AutostashFile {
    fn path(self, repo: &Repository) -> PathBuf {
        repo.path().join(match self {
            Self::Rebase => "rebase-merge/autostash",
            Self::ApplyRebase => "rebase-apply/autostash",
            Self::Merge => "MERGE_AUTOSTASH",
        })
    }

    fn read(self, repo: &Repository) -> Result<Option<Oid>, Error> {
        let path = self.path(repo);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_REF_BYTES => {}
            Ok(_) => return Err(failure("invalid autostash state file")),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failure(&error.to_string())),
        };
        let bytes = fs::read(&path).map_err(|error| failure(&error.to_string()))?;
        let text = std::str::from_utf8(&bytes).map_err(|error| failure(&error.to_string()))?;
        crate::validation::parse_oid(text.trim())
            .map(Some)
            .map_err(|error| git_err(OPERATION, error))
    }

    fn remove(self, repo: &Repository) -> Result<(), Error> {
        fs::remove_file(self.path(repo)).map_err(|error| failure(&error.to_string()))
    }
}

pub(crate) enum AutostashEnd {
    None,
    Applied,
    KeptInStash(Oid),
}

pub(crate) fn create_autostash(
    repo: &mut Repository,
    policy: GitEnvironmentPolicy,
    to: AutostashFile,
) -> Result<Option<Oid>, Error> {
    let change = OpenChange::begin(OPERATION)?;
    if to.read(repo)?.is_some() {
        return Err(failure("an autostash already exists; recover it before starting another"));
    }
    let head = repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|error| git_err(OPERATION, error))?;
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    index.read(true).map_err(|error| git_err(OPERATION, error))?;
    tree_switch::index_of_present_files(repo)?;
    if index.has_conflicts() {
        return Err(failure("resolve index conflicts before creating an autostash"));
    }
    let index_tree = index.write_tree_to(repo).map_err(|error| git_err(OPERATION, error))?;
    let sparse: BTreeSet<Vec<u8>> = index
        .iter()
        .filter(|entry| entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0)
        .map(|entry| entry.path)
        .collect();
    let worktree = with_clean_filters(repo, policy, || {
        let mut skip_sparse = |path: &Path, _matched: &[u8]| -> i32 {
            if sparse.contains(path.as_os_str().as_bytes()) { 1 } else { 0 }
        };
        index
            .update_all(["*"], Some(&mut skip_sparse))
            .map_err(|error| git_err(OPERATION, error))?;
        index.write_tree_to(repo).map_err(|error| git_err(OPERATION, error))
    })?;
    if index_tree == head.tree_id() && worktree == head.tree_id() {
        return Ok(None);
    }
    let author = identity(repo, policy, true, None)?;
    let committer = identity(repo, policy, false, None)?;
    let branch = head_name(repo)?;
    let short = head.as_object().short_id().map_err(|error| git_err(OPERATION, error))?;
    let short = short.as_str().map_err(|error| git_err(OPERATION, error))?;
    let description = match head.summary_bytes() {
        Some(summary) => format!("{short} {}", String::from_utf8_lossy(summary)),
        None => short.to_owned(),
    };
    let mut draft = CommitDraft {
        tree: index_tree,
        parents: vec![head.id()],
        author: author.clone(),
        committer: committer.clone(),
        message: format!("index on {branch}: {description}\n").into_bytes(),
        encoding: None,
        extra_headers: Vec::new(),
        sign: false,
    };
    let index_commit = write_commit_object(repo, policy, &draft, None)?;
    draft.tree = worktree;
    draft.parents.push(index_commit);
    // No trailing newline: matches stash/save.rs and git's own "w" commit
    // message byte-for-byte (NGG-4248).
    draft.message = format!("On {branch}: {MESSAGE}").into_bytes();
    let stash = write_commit_object(repo, policy, &draft, None)?;
    atomic_write::publish(&to.path(repo), format!("{stash}\n").as_bytes(), true)
        .map_err(|error| failure(&error.to_string()))?;
    if let Err(error) = reset_worktree_and_index(repo, policy, head.tree_id()) {
        return Err(recover_or_discard_autostash(repo, policy, to, stash, error));
    }
    change.complete();
    Ok(Some(stash))
}

fn reset_worktree_and_index(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    target: Oid,
) -> Result<(), Error> {
    tree_switch::reset_worktree_to(repo, policy, target, tree_switch::AssumedUnchanged::Keep)?;
    tree_switch::reset_index_to(repo, policy, target)
}

// A failed reset's progress cannot be told reliably, so the stash is kept
// reachable on refs/stash before the state file is removed. NGG-4248 (F3).
fn recover_or_discard_autostash(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    to: AutostashFile,
    stash: Oid,
    error: Error,
) -> Error {
    if let Err(cleanup) = keep_in_stash(repo, policy, stash) {
        return error.with_cleanup(cleanup);
    }
    match to.remove(repo) {
        Ok(()) => error.with_cleanup(failure("the changes were kept on refs/stash")),
        Err(cleanup) => {
            error.with_cleanup(failure("the changes were kept on refs/stash")).with_cleanup(cleanup)
        }
    }
}

pub(crate) fn apply_autostash(
    repo: &mut Repository,
    policy: GitEnvironmentPolicy,
    from: AutostashFile,
) -> Result<AutostashEnd, Error> {
    let change = OpenChange::begin(OPERATION)?;
    let Some(stash) = from.read(repo)? else { return Ok(AutostashEnd::None) };
    let saved = repo.find_commit(stash).map_err(|error| git_err(OPERATION, error))?;
    let base = saved.parent(0).map_err(|error| git_err(OPERATION, error))?;
    let index_commit = saved.parent(1).map_err(|error| git_err(OPERATION, error))?;
    let head = repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|error| git_err(OPERATION, error))?;
    prepare_autostash_checkout(repo, policy, &base, &head, &saved)?;
    let request = MergeRequest {
        base: MergeBase::Tree { tree: base.tree_id(), label: "Stash base".into() },
        ours: MergeSide { tree: head.tree_id(), label: "Updated upstream".into() },
        theirs: MergeSide { tree: saved.tree_id(), label: "Stashed changes".into() },
        options: crate::merge_options::MergeOptions::default(),
    };
    // A failure to even build the merge (an unparsable diff.renames, for
    // one) must still land the changes in the stash list, not only in the
    // state file this function is about to remove. NGG-4248 (M M1).
    let merged = match merge_trees(repo, policy, &request, &|| Ok(())) {
        Ok(merged) => merged,
        Err(error) => {
            tracing::warn!(%error, "autostash reapply failed; keeping the changes in the stash");
            return end_kept_in_stash(repo, policy, from, stash, change);
        }
    };
    let applied =
        apply_merge(repo, policy, head.id(), &merged, IgnoredFiles::Keep).and_then(|()| {
            if merged.conflicts.is_empty() {
                tree_switch::write_outside_cone(repo, policy, head.tree_id(), merged.tree)?;
            }
            Ok(())
        });
    if let Err(error) = applied {
        // An outside-cone edit lives only in the stash until this write
        // succeeds; a duplicate stash entry is fine, losing it is not.
        // NGG-4248 (F11).
        tracing::warn!(%error, "autostash reapply failed; keeping the changes in the stash");
        return end_kept_in_stash(repo, policy, from, stash, change);
    }
    if !merged.conflicts.is_empty() {
        return end_kept_in_stash(repo, policy, from, stash, change);
    }
    tree_switch::reset_index_to(repo, policy, head.tree_id())?;
    restage_originally_staged_paths(repo, policy, &base, &index_commit)?;
    from.remove(repo)?;
    change.complete();
    Ok(AutostashEnd::Applied)
}

fn end_kept_in_stash(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    from: AutostashFile,
    stash: Oid,
    change: OpenChange,
) -> Result<AutostashEnd, Error> {
    keep_in_stash(repo, policy, stash)?;
    from.remove(repo)?;
    change.complete();
    Ok(AutostashEnd::KeptInStash(stash))
}

fn restage_originally_staged_paths(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    base: &git2::Commit<'_>,
    index_commit: &git2::Commit<'_>,
) -> Result<(), Error> {
    let base_tree = base.tree().map_err(|error| git_err(OPERATION, error))?;
    let index_tree = index_commit.tree().map_err(|error| git_err(OPERATION, error))?;
    let diff = repo
        .diff_tree_to_tree(Some(&base_tree), Some(&index_tree), None)
        .map_err(|error| git_err(OPERATION, error))?;
    let paths: Vec<PathBuf> = diff
        .deltas()
        .filter(|delta| delta.status() == git2::Delta::Added)
        .map(|delta| {
            delta
                .new_file()
                .path()
                .map(Path::to_path_buf)
                .ok_or_else(|| failure("staged autostash delta has no path"))
        })
        .collect::<Result<_, Error>>()?;
    if paths.is_empty() {
        return Ok(());
    }
    with_clean_filters(repo, policy, || {
        let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
        for path in &paths {
            index.add_path(path).map_err(|error| git_err(OPERATION, error))?;
        }
        index.write().map_err(|error| git_err(OPERATION, error))
    })
}

fn prepare_autostash_checkout(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    base: &git2::Commit<'_>,
    head: &git2::Commit<'_>,
    saved: &git2::Commit<'_>,
) -> Result<(), Error> {
    for commit in [base, head, saved] {
        let tree = match commit.tree() {
            Ok(tree) => tree,
            Err(error) => {
                return Err(crate::promisor::object_lookup_error(
                    repo,
                    commit.id(),
                    OPERATION,
                    error,
                )?);
            }
        };
        crate::promisor::prepare_checkout(repo, policy, &tree)?;
    }
    Ok(())
}

fn keep_in_stash(repo: &Repository, policy: GitEnvironmentPolicy, oid: Oid) -> Result<(), Error> {
    let signature = crate::operation_state::reflog_identity(repo, policy)?;
    let mut update = transaction(repo, policy, OPERATION)?;
    update.lock_ref(STASH_REF)?;
    let mut log = repo.reflog(STASH_REF).map_err(|error| git_err(OPERATION, error))?;
    if log.iter().any(|entry| entry.id_new() == oid) {
        return Ok(());
    }
    log.append(oid, &signature, Some(MESSAGE)).map_err(|error| git_err(OPERATION, error))?;
    update.set_target(STASH_REF, oid, Some(&signature), MESSAGE)?;
    update.set_reflog(STASH_REF, log)?;
    update.finish()
}

fn head_name(repo: &Repository) -> Result<String, Error> {
    let head = repo.head().map_err(|error| git_err(OPERATION, error))?;
    if repo.head_detached().map_err(|error| git_err(OPERATION, error))? {
        return Ok("(no branch)".to_owned());
    }
    head.shorthand().map(str::to_owned).map_err(|error| git_err(OPERATION, error))
}

fn failure(detail: &str) -> Error {
    Error::Git { operation: OPERATION, detail: detail.to_owned() }
}
