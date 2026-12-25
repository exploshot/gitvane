use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{Diff, Index, Oid, Repository};
use shared_errors::{Error, StashMutationRefusal};
use tempfile::TempDir;

use crate::{
    checkout_filters::ignores_case,
    open_change::IndexLock,
    path_identity::encode,
    repository::{git_err, open_repository_path},
};

const SCRATCH_PREFIX: &str = "gitvane-stash-";
const SCRATCH_INDEX: &str = "index";
const SEPARATOR: u8 = b'/';

pub(super) struct StagedAside {
    operation: &'static str,
    holder: Repository,
    real: Index,
    lock: IndexLock,
    scratch: Index,
    head: Oid,
    _directory: TempDir,
}

impl StagedAside {
    pub(super) fn begin(
        operation: &'static str,
        applying: &Repository,
        repository: &Repository,
        stashed_index: (Oid, Oid),
        written: &Diff<'_>,
    ) -> Result<Option<Self>, Error> {
        let failed = |error| git_err(operation, error);
        let head = repository.head().and_then(|head| head.peel_to_tree()).map_err(failed)?;
        let staged = |index: &Index| {
            repository
                .diff_tree_to_index(Some(&head), Some(index), None)
                .map(|diff| delta_paths(&diff))
                .map_err(failed)
        };
        let current = repository.index().map_err(failed)?;
        if current.has_conflicts() || staged(&current)?.is_empty() {
            return Ok(None);
        }
        let holder = open_repository_path(repository.path())?;
        let (real, lock) = IndexLock::take(&holder, operation)?;

        let tree = |oid| repository.find_commit(oid).and_then(|commit| commit.tree());
        let (base, index_commit) = stashed_index;
        let restaged = repository
            .diff_tree_to_tree(
                Some(&tree(base).map_err(failed)?),
                Some(&tree(index_commit).map_err(failed)?),
                None,
            )
            .map_err(failed)?;
        let mut stashed = delta_paths(written);
        stashed.extend(delta_paths(&restaged));
        let staged = staged(&real)?;
        let overlapping = overlapping(&staged, &stashed, ignores_case(repository)?);
        if !overlapping.is_empty() {
            let paths = overlapping.iter().map(|path| encode(path)).collect();
            let reason = StashMutationRefusal::LocalChangesWouldBeOverwritten { paths };
            return Err(Error::StashMutationRefused { operation, reason });
        }

        let directory = tempfile::Builder::new()
            .prefix(SCRATCH_PREFIX)
            .tempdir_in(repository.path())
            .map_err(|error| Error::Git { operation, detail: error.to_string() })?;
        let path = directory.path().join(SCRATCH_INDEX);
        let mut scratch = Index::open_ext(&path, repository.object_format()).map_err(failed)?;
        scratch.read_tree(&head).map_err(failed)?;
        scratch.write().map_err(failed)?;
        applying.set_index(&mut scratch).map_err(failed)?;
        let head = head.id();
        Ok(Some(Self { operation, holder, real, lock, scratch, head, _directory: directory }))
    }

    pub(super) fn merge_back(mut self) -> Result<(), Error> {
        let operation = self.operation;
        let failed = |error| git_err(operation, error);
        let head = self.holder.find_tree(self.head).map_err(failed)?;
        let changed = self
            .holder
            .diff_tree_to_index(Some(&head), Some(&self.scratch), None)
            .map(|diff| delta_paths(&diff))
            .map_err(failed)?;
        for path in &changed {
            self.real.remove_path(Path::new(OsStr::from_bytes(path))).map_err(failed)?;
        }
        for entry in self.scratch.iter().filter(|entry| changed.contains(&entry.path)) {
            self.real.add(&entry).map_err(failed)?;
        }
        self.lock.commit().map_err(failed)
    }
}

fn delta_paths(diff: &Diff<'_>) -> BTreeSet<Vec<u8>> {
    diff.deltas()
        .flat_map(|delta| [delta.old_file().path_bytes(), delta.new_file().path_bytes()])
        .flatten()
        .map(<[u8]>::to_vec)
        .collect()
}

fn overlapping<'paths>(
    staged: &'paths BTreeSet<Vec<u8>>,
    stashed: &BTreeSet<Vec<u8>>,
    ignores_case: bool,
) -> Vec<&'paths Vec<u8>> {
    let folded = |path: &Vec<u8>| match ignores_case {
        true => path.to_ascii_lowercase(),
        false => path.clone(),
    };
    let holds = |folder: &[u8], file: &[u8]| {
        file.strip_prefix(folder).is_some_and(|rest| rest.first() == Some(&SEPARATOR))
    };
    let stashed: Vec<_> = stashed.iter().map(folded).collect();
    staged
        .iter()
        .filter(|path| {
            let path = folded(path);
            stashed.iter().any(|other| *other == path || holds(other, &path) || holds(&path, other))
        })
        .collect()
}
