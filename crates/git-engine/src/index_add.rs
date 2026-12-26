use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use git2::{
    ErrorCode, FileMode, Index, IndexEntry, IndexEntryExtendedFlag, IndexEntryFlag, ObjectType,
    Oid, Repository,
};
use shared_errors::Error;

use crate::discard::{GITLINK_MODE, LINK_MODE, index_entry};
use crate::external_filter::{
    FilterUse, cancellation, stored_form_filter, stored_form_refusal, with_filters,
};
use crate::git_environment::GitEnvironmentPolicy;
use crate::pathspecs::Pathspec;
use crate::repository::git_err;
use crate::status::{Conventions, SparsePatterns, Unstaged, repository_head, unstaged_paths};
use crate::validation::is_absent;
use crate::worktree_update::read_stat;

const OPERATION: &str = "stage_pathspec";
const INDEX_ADD_PATH: &str = "index_add_path";
const WORKDIR_REQUIRED: &str = "repository must have a working directory";
const UNBORN_EMBEDDED_REPOSITORY: &str = "does not have a commit checked out";
const BEYOND_LINK: &str = "is beyond a symbolic link";
const IN_SUBMODULE: &str = "is in a submodule";
const OUTSIDE_SPARSE: &str = "is outside the sparse checkout";
const NOT_ADDABLE: &str = "is not a file, a symbolic link or a repository";
const GIT_ENTRY: &str = ".git";
const SEPARATOR: u8 = b'/';
const EXECUTE_BITS: u32 = 0o111;
const INDEX_STAGES: [i32; 4] = [0, 1, 2, 3];
const CONFLICT_STAGES: [i32; 3] = [1, 2, 3];

#[derive(Clone, Copy)]
pub(crate) struct AddOptions {
    pub(crate) force: bool,
    pub(crate) intent_to_add: bool,
}

struct Addition<'a> {
    repo: &'a Repository,
    root: &'a Path,
    options: AddOptions,
    conventions: Conventions,
    sparse: SparsePatterns,
}

pub(crate) fn add_to_index(
    repo: &Repository,
    index: &mut Index,
    mut pathspecs: Vec<Pathspec>,
    options: AddOptions,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    if pathspecs.is_empty() {
        return Ok(());
    }
    let checkpoint = &|| cancellation().and_then(|()| checkpoint());
    let root =
        repo.workdir().ok_or_else(|| Error::Validation { reason: WORKDIR_REQUIRED.to_owned() })?;
    let conventions = Conventions::read(repo)?;
    for spec in &mut pathspecs {
        spec.normalize(|name| conventions.repository_name(name))?;
    }
    let sparse = SparsePatterns::read(repo, index)?;
    let addition = Addition { repo, root, options, conventions, sparse };
    for spec in &pathspecs {
        addition.refuse_unreachable(index, spec.text())?;
    }
    let mut selected = match addition.named_files(index, &pathspecs)? {
        Some(selected) => selected,
        None => addition.matching_paths(index, &pathspecs, checkpoint)?,
    };
    if !options.force {
        addition.refuse_ignored(index, &pathspecs)?;
    }
    addition.refuse_outside_sparse(&selected.untracked)?;
    selected.tracked.retain(|path| addition.sparse.contains(path));
    with_filters(repo, GitEnvironmentPolicy::ScrubInherited, FilterUse::Add, checkpoint, || {
        for path in &selected.tracked {
            checkpoint()?;
            addition.update(index, path)?;
        }
        for path in &selected.untracked {
            checkpoint()?;
            addition.add(index, path)?;
        }
        Ok(())
    })
}

pub(crate) fn remove_from_index(
    repo: &Repository,
    index: &mut Index,
    path: &[u8],
) -> Result<bool, Error> {
    let mut paths = if is_indexed(index, path) {
        BTreeSet::from([path.to_vec()])
    } else {
        indexed_below(index, path)
    };
    if paths.is_empty() {
        return Ok(false);
    }
    let sparse = SparsePatterns::read(repo, index)?;
    retain_visible(index, &sparse, &mut paths);
    if paths.is_empty() {
        return Err(refused(path, OUTSIDE_SPARSE));
    }
    for path in &paths {
        index.remove_path(relative(path)).map_err(staging_failed)?;
    }
    Ok(true)
}

fn retain_visible(index: &Index, sparse: &SparsePatterns, paths: &mut BTreeSet<Vec<u8>>) {
    paths
        .retain(|path| indexed_entry(index, path).is_none_or(|entry| !sparse.hides(&entry, false)));
}

fn relative(path: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(path))
}

fn without_separator(path: &[u8]) -> &[u8] {
    match path.strip_suffix(&[SEPARATOR]) {
        Some(path) => path,
        None => path,
    }
}

fn refused(path: &[u8], reason: &str) -> Error {
    Error::Git {
        operation: OPERATION,
        detail: format!("'{}' {reason}", String::from_utf8_lossy(path)),
    }
}

fn staging_failed(error: git2::Error) -> Error {
    Error::Staging { operation: INDEX_ADD_PATH, detail: error.message().to_owned() }
}

fn indexed_entry(index: &Index, path: &[u8]) -> Option<IndexEntry> {
    INDEX_STAGES.iter().find_map(|stage| index.get_path(relative(path), *stage))
}

fn is_indexed(index: &Index, path: &[u8]) -> bool {
    indexed_entry(index, path).is_some()
}

fn indexed_below(index: &Index, path: &[u8]) -> BTreeSet<Vec<u8>> {
    let directory = [without_separator(path), &[SEPARATOR]].concat();
    index.iter().map(|entry| entry.path).filter(|path| path.starts_with(&directory)).collect()
}

fn metadata_of(path: &Path) -> Result<Option<Metadata>, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if is_absent(&error) => Ok(None),
        Err(error) => Err(Error::Repo {
            operation: OPERATION,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        }),
    }
}

impl Addition<'_> {
    fn metadata(&self, path: &[u8]) -> Result<Option<Metadata>, Error> {
        metadata_of(&self.root.join(relative(path)))
    }

    fn named_files(
        &self,
        index: &Index,
        pathspecs: &[Pathspec],
    ) -> Result<Option<Unstaged>, Error> {
        let mut selected = Unstaged::default();
        for spec in pathspecs {
            if !spec.names_one_path() || self.is_inside_repository(spec.text())? {
                return Ok(None);
            }
        }
        let mut folded: Option<HashSet<Vec<u8>>> = None;
        for spec in pathspecs {
            let path = spec.text();
            let metadata = self.metadata(path)?;
            if metadata.as_ref().is_some_and(Metadata::is_dir) {
                return Ok(None);
            }
            if let Some(entry) = indexed_entry(index, path) {
                if self.sparse.hides(&entry, metadata.is_some()) {
                    return Err(refused(path, OUTSIDE_SPARSE));
                }
                let assumed = IndexEntryFlag::VALID.bits();
                if entry.flags & assumed == 0 {
                    selected.tracked.push(path.to_vec());
                }
            } else if metadata.is_some() {
                let alias = self.conventions.ignore_case
                    && folded
                        .get_or_insert_with(|| {
                            index.iter().map(|entry| entry.path.to_ascii_lowercase()).collect()
                        })
                        .contains(&path.to_ascii_lowercase());
                if !alias {
                    selected.untracked.push(path.to_vec());
                }
            } else {
                let mut below = indexed_below(index, path);
                if below.is_empty() {
                    return Err(Error::StagePathspecUnmatched { path: spec.raw.clone() });
                }
                retain_visible(index, &self.sparse, &mut below);
                if below.is_empty() {
                    return Err(refused(path, OUTSIDE_SPARSE));
                }
                selected.tracked.extend(below);
            }
        }
        Ok(Some(selected))
    }

    fn matching_paths(
        &self,
        index: &Index,
        pathspecs: &[Pathspec],
        checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<Unstaged, Error> {
        let all = unstaged_paths(self.repo, self.options.force, checkpoint)?;
        let (excluded, included): (Vec<_>, Vec<_>) =
            pathspecs.iter().partition(|spec| spec.is_exclusion());
        let mut selected = Unstaged::default();
        for (from, to) in
            [(&all.tracked, &mut selected.tracked), (&all.untracked, &mut selected.untracked)]
        {
            for path in from {
                if (included.is_empty() || self.any_matches(&included, path)?)
                    && !self.any_matches(&excluded, path)?
                {
                    to.push(path.clone());
                }
            }
        }
        if included.is_empty() && all.untracked.is_empty() {
            self.finds_visible(index, &[], |_| Ok(true))?;
        }
        for spec in included {
            if self.any_covered(spec, &all.untracked)? {
                continue;
            }
            let named = spec.text();
            let found = self.finds_visible(index, named, |path| spec.matches(self.repo, path))?;
            if !found && !named.is_empty() && (spec.must_match() || self.metadata(named)?.is_none())
            {
                return Err(Error::StagePathspecUnmatched { path: spec.raw.clone() });
            }
        }
        Ok(selected)
    }

    fn finds_visible(
        &self,
        index: &Index,
        named: &[u8],
        matches: impl Fn(&[u8]) -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        let mut hidden = false;
        for entry in index.iter() {
            if !matches(&entry.path)? {
                continue;
            }
            if !self.sparse.hides(&entry, self.metadata(&entry.path)?.is_some()) {
                return Ok(true);
            }
            hidden = true;
        }
        if hidden { Err(refused(named, OUTSIDE_SPARSE)) } else { Ok(false) }
    }

    fn any_matches(&self, specs: &[&Pathspec], path: &[u8]) -> Result<bool, Error> {
        for spec in specs {
            if spec.matches(self.repo, path)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn any_covered(&self, spec: &Pathspec, paths: &[Vec<u8>]) -> Result<bool, Error> {
        for path in paths {
            if spec.matches(self.repo, path)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn is_inside_repository(&self, path: &[u8]) -> Result<bool, Error> {
        for ancestor in relative(path).ancestors() {
            if ancestor.file_name().is_some_and(|name| name.eq_ignore_ascii_case(GIT_ENTRY)) {
                return Ok(true);
            }
        }
        for ancestor in relative(path).ancestors().skip(1) {
            if !ancestor.as_os_str().is_empty()
                && metadata_of(&self.root.join(ancestor).join(GIT_ENTRY))?.is_some()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn refuse_unreachable(&self, index: &Index, path: &[u8]) -> Result<(), Error> {
        let own = usize::from(path.last() != Some(&SEPARATOR));
        for ancestor in relative(without_separator(path)).ancestors().skip(own) {
            if ancestor.as_os_str().is_empty() {
                continue;
            }
            if ancestor.as_os_str().len() < without_separator(path).len()
                && indexed_entry(index, ancestor.as_os_str().as_bytes())
                    .is_some_and(|entry| entry.mode == GITLINK_MODE)
            {
                return Err(refused(path, IN_SUBMODULE));
            }
            if self.is_link(ancestor)? {
                return Err(refused(path, BEYOND_LINK));
            }
        }
        Ok(())
    }

    fn is_link(&self, path: &Path) -> Result<bool, Error> {
        Ok(metadata_of(&self.root.join(path))?.is_some_and(|metadata| metadata.is_symlink()))
    }

    fn refuse_ignored(&self, index: &Index, pathspecs: &[Pathspec]) -> Result<(), Error> {
        let mut ignored = BTreeSet::new();
        for spec in pathspecs {
            let named = without_separator(spec.fixed_prefix());
            if named.is_empty() {
                continue;
            }
            let ends = named
                .iter()
                .enumerate()
                .filter(|(_, byte)| **byte == SEPARATOR)
                .map(|(position, _)| position)
                .chain(std::iter::once(named.len()));
            for end in ends {
                let path = &named[..end];
                if self.metadata(path)?.is_none() {
                    break;
                }
                let is_ignored = self
                    .repo
                    .status_should_ignore(relative(path))
                    .map_err(|error| git_err(OPERATION, error))?;
                if is_ignored && !is_indexed(index, path) {
                    ignored.insert(path.to_vec());
                    break;
                }
            }
        }
        if ignored.is_empty() {
            return Ok(());
        }
        Err(Error::StagePathIgnored {
            paths: ignored.iter().map(|path| crate::path_identity::encode(path)).collect(),
        })
    }

    fn refuse_outside_sparse(&self, untracked: &[Vec<u8>]) -> Result<(), Error> {
        match untracked.iter().find(|path| !self.sparse.contains(without_separator(path))) {
            Some(path) => Err(refused(path, OUTSIDE_SPARSE)),
            None => Ok(()),
        }
    }

    fn update(&self, index: &mut Index, path: &[u8]) -> Result<(), Error> {
        let file = relative(path);
        let mut metadata = self.metadata(path)?;
        for ancestor in file.ancestors().skip(1) {
            if !ancestor.as_os_str().is_empty() && self.is_link(ancestor)? {
                metadata = None;
            }
        }
        let recorded = index.get_path(file, 0).map(|entry| (entry.id, entry.mode));
        let Some(metadata) = metadata else {
            return index.remove_path(file).map_err(staging_failed);
        };
        let only_removes = self.options.intent_to_add;
        if !metadata.is_dir() {
            return if only_removes { Ok(()) } else { self.add_file(index, path, &metadata) };
        }
        match (repository_head(&self.root.join(file))?, recorded) {
            (Some(_), _) if only_removes => Ok(()),
            (Some((_, head)), _) => self.add_repository(index, path, head, &metadata),
            (None, Some((_, GITLINK_MODE))) => Ok(()),
            (None, _) => index.remove_path(file).map_err(staging_failed),
        }
    }

    fn add(&self, index: &mut Index, path: &[u8]) -> Result<(), Error> {
        let path = without_separator(path);
        let metadata = self.metadata(path)?.ok_or_else(|| Error::StagePathspecUnmatched {
            path: crate::path_identity::encode(path),
        })?;
        if !metadata.is_dir() {
            return self.add_file(index, path, &metadata);
        }
        match repository_head(&self.root.join(relative(path)))? {
            Some((_, head)) => self.add_repository(index, path, head, &metadata),
            None => Err(Error::Staging {
                operation: INDEX_ADD_PATH,
                detail: format!(
                    "'{}/' {UNBORN_EMBEDDED_REPOSITORY}",
                    String::from_utf8_lossy(path)
                ),
            }),
        }
    }

    fn add_file(&self, index: &mut Index, path: &[u8], metadata: &Metadata) -> Result<(), Error> {
        if !metadata.is_file() && !metadata.is_symlink() {
            return Err(refused(path, NOT_ADDABLE));
        }
        if !self.options.intent_to_add {
            if !metadata.is_symlink()
                && let Some(driver) = stored_form_filter(self.repo, relative(path))?
            {
                return self.add_stored_form(index, path, &driver, metadata);
            }
            return index.add_path(relative(path)).map_err(staging_failed);
        }
        let empty = self.repo.blob(&[]).map_err(staging_failed)?;
        let executable =
            self.conventions.file_mode && metadata.permissions().mode() & EXECUTE_BITS != 0;
        let mode = if metadata.is_symlink() {
            LINK_MODE
        } else if executable {
            u32::from(FileMode::BlobExecutable)
        } else {
            u32::from(FileMode::Blob)
        };
        let mut entry = index_entry(path.to_vec(), empty, mode);
        entry.flags_extended |= IndexEntryExtendedFlag::INTENT_TO_ADD.bits();
        index.add(&entry).map_err(staging_failed)
    }

    // A private clone holds filtered files as stored: only such a form is
    // taken, as it is. NGG-4444.
    fn add_stored_form(
        &self,
        index: &mut Index,
        path: &[u8],
        driver: &str,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let file = relative(path);
        let content = fs::read(self.root.join(file)).map_err(|error| Error::Staging {
            operation: INDEX_ADD_PATH,
            detail: error.to_string(),
        })?;
        let written = Oid::hash_object_ext(ObjectType::Blob, &content, self.repo.object_format())
            .map_err(staging_failed)?;
        let head = self.repo.head().and_then(|head| head.peel_to_tree()).map_err(staging_failed)?;
        let checked_out = match head.get_path(file) {
            Ok(entry) => Some(entry.id()),
            Err(error) if error.code() == ErrorCode::NotFound => None,
            Err(error) => return Err(staging_failed(error)),
        };
        let mut sides = CONFLICT_STAGES
            .iter()
            .skip(1)
            .filter_map(|stage| index.get_path(file, *stage))
            .map(|entry| entry.id);
        if checked_out != Some(written) && !sides.any(|side| side == written) {
            return Err(stored_form_refusal(file, driver));
        }
        if CONFLICT_STAGES.iter().any(|stage| index.get_path(file, *stage).is_some()) {
            index.conflict_remove(file).map_err(staging_failed)?;
        }
        let executable =
            self.conventions.file_mode && metadata.permissions().mode() & EXECUTE_BITS != 0;
        let mode = if executable { FileMode::BlobExecutable } else { FileMode::Blob };
        let mut entry = index_entry(path.to_vec(), written, u32::from(mode));
        read_stat(&mut entry, metadata);
        index.add(&entry).map_err(staging_failed)
    }

    fn add_repository(
        &self,
        index: &mut Index,
        path: &[u8],
        head: Oid,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let file = relative(path);
        if CONFLICT_STAGES.iter().any(|stage| index.get_path(file, *stage).is_some()) {
            index.conflict_remove(file).map_err(staging_failed)?;
        }
        let mut entry = index_entry(path.to_vec(), head, GITLINK_MODE);
        read_stat(&mut entry, metadata);
        index.add(&entry).map_err(staging_failed)
    }
}
