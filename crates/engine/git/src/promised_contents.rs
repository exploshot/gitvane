use std::collections::BTreeSet;

use git2::{Delta, Diff, DiffFile, DiffOptions, FileMode, ObjectType, Oid, Repository, Sort, Tree};
use shared_errors::Error;
use shared_types::{DiffTarget, MissingContents};

use crate::GitEnvironmentPolicy;
use crate::credentials::{CredentialSource, RemoteIntent};
use crate::history_search::MAX_HISTORY_SEARCH_COMMITS;
use crate::promisor::{Demand, Promisor, configured, promisor_remote};
use crate::repository::{git_err, open_repository};
use crate::validation::validated_diff_path;

const OPERATION: &str = "missing_contents";

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

pub fn promisor_remote_name(repo_path: &str) -> Result<Option<String>, Error> {
    promisor_remote(&open_repository(repo_path)?)
}

pub fn fetch_missing_contents(
    repo_path: &str,
    contents: &MissingContents,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
    environment: GitEnvironmentPolicy,
) -> Result<u32, Error> {
    let repo = open_repository(repo_path)?;
    let Some(promisor) = configured(&repo, environment)? else {
        return Ok(0);
    };
    let demand = Demand { source, intent: RemoteIntent::Fetch, cancelled };
    let request = Request { repo: &repo, promisor, demand };
    let fetched = match contents {
        MissingContents::Commit { revision } => request.commit(revision)?,
        MissingContents::Diff { target } => request.diff(target)?,
        MissingContents::History { revision, path } => {
            request.history(revision, path.as_deref())?
        }
    };
    u32::try_from(fetched)
        .map_err(|error| Error::Validation { reason: format!("{OPERATION}: {error}") })
}

struct Request<'a> {
    repo: &'a Repository,
    promisor: Promisor,
    demand: Demand<'a>,
}

impl<'a> Request<'a> {
    fn root(&self, revision: &str) -> Result<Oid, Error> {
        let named = crate::own_head::revision(self.repo, revision)?;
        let object = self.repo.revparse_single(&named).map_err(failed)?;
        if object.kind() == Some(ObjectType::Tree) {
            return Ok(object.id());
        }
        Ok(object.peel_to_commit().map_err(failed)?.tree_id())
    }

    fn head_root(&self) -> Result<Option<Oid>, Error> {
        Ok(crate::staging::head_commit(self.repo)?.map(|commit| commit.tree_id()))
    }

    fn trees(&self, roots: impl IntoIterator<Item = Oid>) -> Result<usize, Error> {
        let roots = roots.into_iter().collect();
        self.promisor.walk_trees(self.repo, roots, false, Some(&self.demand))
    }

    fn fetch(&self, wanted: BTreeSet<Oid>) -> Result<usize, Error> {
        self.promisor.fetch_absent(self.repo, wanted, Some(&self.demand))
    }

    fn tree(&self, oid: Option<Oid>) -> Result<Option<Tree<'a>>, Error> {
        oid.map(|oid| self.repo.find_tree(oid)).transpose().map_err(failed)
    }

    fn commit(&self, revision: &str) -> Result<usize, Error> {
        let named = crate::own_head::revision(self.repo, revision)?;
        let tip = self.repo.revparse_single(&named).map_err(failed)?;
        let commit = tip.peel_to_commit().map_err(failed)?;
        let new_sha = commit.id().to_string();
        self.diff(&match commit.parents().next() {
            Some(parent) => DiffTarget::TreeToTree { old_sha: parent.id().to_string(), new_sha },
            None => DiffTarget::EmptyTreeToTree { new_sha },
        })
    }

    fn diff(&self, target: &DiffTarget) -> Result<usize, Error> {
        let (old, new) = match target {
            DiffTarget::TreeToTree { old_sha, new_sha } => {
                (Some(self.root(old_sha)?), Some(self.root(new_sha)?))
            }
            DiffTarget::EmptyTreeToTree { new_sha } => (None, Some(self.root(new_sha)?)),
            DiffTarget::TreeToWorkdir { sha } => (Some(self.root(sha)?), None),
            DiffTarget::TreeToIndex { old_sha } => (Some(self.root(old_sha)?), None),
            DiffTarget::IndexToHead => (self.head_root()?, None),
            DiffTarget::WorkdirToIndex => (None, None),
        };
        let trees = self.trees(old.into_iter().chain(new))?;
        let (old, new) = (self.tree(old)?, self.tree(new)?);
        let mut read_only = DiffOptions::new();
        read_only.update_index(false);
        let diff = match target {
            DiffTarget::TreeToTree { .. } | DiffTarget::EmptyTreeToTree { .. } => {
                self.repo.diff_tree_to_tree(old.as_ref(), new.as_ref(), None)
            }
            DiffTarget::TreeToWorkdir { .. } => {
                self.repo.diff_tree_to_workdir_with_index(old.as_ref(), Some(&mut read_only))
            }
            DiffTarget::TreeToIndex { .. } | DiffTarget::IndexToHead => {
                self.repo.diff_tree_to_index(old.as_ref(), None, None)
            }
            DiffTarget::WorkdirToIndex => {
                self.repo.diff_index_to_workdir(None, Some(&mut read_only))
            }
        }
        .map_err(failed)?;
        let new_is_workdir =
            matches!(target, DiffTarget::TreeToWorkdir { .. } | DiffTarget::WorkdirToIndex);
        let mut wanted = BTreeSet::new();
        for delta in diff.deltas() {
            collect(&mut wanted, &delta.old_file());
            if !new_is_workdir {
                collect(&mut wanted, &delta.new_file());
            }
        }
        Ok(trees + self.fetch(wanted)?)
    }

    fn history(&self, revision: &str, path: Option<&str>) -> Result<usize, Error> {
        let mut walk = self.repo.revwalk().map_err(failed)?;
        let searched = path.is_none();
        walk.set_sorting(if searched { Sort::TOPOLOGICAL | Sort::TIME } else { Sort::TOPOLOGICAL })
            .map_err(failed)?;
        let named = crate::own_head::revision(self.repo, revision)?;
        let tip = self.repo.revparse_single(&named).map_err(failed)?;
        walk.push(tip.peel_to_commit().map_err(failed)?.id()).map_err(failed)?;
        let mut commits = Vec::new();
        for (position, oid) in (0u32..).zip(walk) {
            self.demand.check()?;
            if searched && position == MAX_HISTORY_SEARCH_COMMITS {
                break;
            }
            let commit = self.repo.find_commit(oid.map_err(failed)?).map_err(failed)?;
            if searched && commit.parent_count() > 1 {
                continue;
            }
            commits.push(commit);
        }
        let trees = self.trees(commits.iter().flat_map(|commit| {
            std::iter::once(commit.tree_id()).chain(commit.parents().map(|parent| parent.tree_id()))
        }))?;
        let mut tracked = path
            .map(validated_diff_path)
            .transpose()?
            .map(|path| BTreeSet::from([path.as_os_str().as_encoded_bytes().to_vec()]));
        let mut wanted = BTreeSet::new();
        for commit in &commits {
            self.demand.check()?;
            let current = self.tree(Some(commit.tree_id()))?;
            let mut parents =
                commit.parents().map(|parent| Some(parent.tree_id())).collect::<Vec<_>>();
            if parents.is_empty() {
                parents.push(None);
            }
            for parent in parents {
                let parent = self.tree(parent)?;
                let diff = self
                    .repo
                    .diff_tree_to_tree(parent.as_ref(), current.as_ref(), None)
                    .map_err(failed)?;
                match tracked.as_mut() {
                    Some(tracked) => follow(&diff, tracked, &mut wanted)?,
                    None => diff.deltas().for_each(|delta| {
                        collect(&mut wanted, &delta.old_file());
                        collect(&mut wanted, &delta.new_file());
                    }),
                }
            }
        }
        Ok(trees + self.fetch(wanted)?)
    }
}

fn collect(wanted: &mut BTreeSet<Oid>, file: &DiffFile<'_>) {
    if !file.id().is_zero() && file.mode() != FileMode::Commit {
        wanted.insert(file.id());
    }
}

fn follow(
    diff: &Diff<'_>,
    tracked: &mut BTreeSet<Vec<u8>>,
    wanted: &mut BTreeSet<Oid>,
) -> Result<(), Error> {
    let mut introduced = false;
    for delta in diff.deltas() {
        let file = match delta.status() {
            Delta::Deleted => delta.old_file(),
            _ => delta.new_file(),
        };
        let path = file.path_bytes().ok_or_else(|| Error::Validation {
            reason: format!("{OPERATION}: a changed file has no path"),
        })?;
        if tracked.contains(path) {
            collect(wanted, &delta.old_file());
            collect(wanted, &delta.new_file());
            introduced |= delta.status() == Delta::Added;
        }
    }
    if !introduced || !diff.deltas().any(|delta| delta.status() == Delta::Deleted) {
        return Ok(());
    }
    for delta in diff.deltas() {
        match delta.status() {
            Delta::Added => collect(wanted, &delta.new_file()),
            Delta::Deleted => {
                collect(wanted, &delta.old_file());
                if let Some(path) = delta.old_file().path_bytes() {
                    tracked.insert(path.to_vec());
                }
            }
            _ => {}
        }
    }
    Ok(())
}
