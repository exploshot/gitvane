use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, ObjectType, Oid, Reference, Repository, Revwalk, StatusOptions, Statuses};
use shared_errors::{DiscardRejection, Error, NestedReason};
use shared_types::TAG_REF_PREFIX;

use crate::{
    credentials::SCHEME_SEPARATOR,
    external_filter::filtered_statuses,
    ref_prefixes::REMOTE_BRANCH_REF_PREFIX,
    remote_guard::is_scp_like_remote_url,
    remotes::filesystem_remote_path,
    repository::{git_err, open_repository_path},
    staged_admin_removal::{
        MODULES_DIRECTORY, admin_modules_present, refuse_staged_admin_modules, restore_staged_admin,
    },
    worktrees::{
        GITLINK_FILE, REMOVE_OPERATION, nested_repository_at, removal_file_type, remove_error,
        unignored_nested_repository,
    },
};

const ALL_REFERENCES_GLOB: &str = "refs/*";
const SOURCE_REFERENCE_GLOBS: [&str; 2] = ["refs/heads/*", "refs/tags/*"];
const LINKED_WORKTREES_DIRECTORY: &str = "worktrees";
const LINKED_HEAD_FILE: &str = "HEAD";
const SYMBOLIC_HEAD_PREFIX: &str = "ref:";
const STASH_REFERENCE: &str = "refs/stash";
const WORKTREE_CONFIG_KEY: &str = "core.worktree";
const MAX_NAMED_TAGS: usize = 3;

pub(crate) struct NestedBlock {
    pub(crate) path: PathBuf,
    pub(crate) reason: NestedReason,
}

impl fmt::Display for NestedBlock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.path.display(), self.reason)
    }
}

pub(crate) fn tags_confirmation_required(path: &Path, reason: &NestedReason) -> Error {
    Error::Discard {
        reason: DiscardRejection::SaveRequired {
            paths: vec![path.display().to_string()],
            reason: reason.to_string(),
        },
    }
}

pub(crate) fn refuse_staged_modules_unless_verified(
    admin: &Path,
    staged_admin: &Path,
    verified: bool,
    tags_confirmed: bool,
) -> Result<(), Error> {
    let modules_present = match admin_modules_present(staged_admin) {
        Ok(present) => present,
        Err(error) => return restore_staged_admin(admin, staged_admin, error),
    };
    if !verified || !modules_present {
        return refuse_staged_admin_modules(admin, staged_admin);
    }
    let gitdirs = match module_gitdirs(staged_admin) {
        Ok(Some(gitdirs)) => gitdirs,
        Ok(None) => return refuse_staged_admin_modules(admin, staged_admin),
        Err(error) => return restore_staged_admin(admin, staged_admin, error),
    };
    let staged = match staged_admin.canonicalize() {
        Ok(staged) => staged,
        Err(error) => return restore_staged_admin(admin, staged_admin, remove_error(error)),
    };
    for gitdir in gitdirs {
        let Ok(module) = gitdir.strip_prefix(&staged) else {
            return refuse_staged_admin_modules(admin, staged_admin);
        };
        let home = admin.join(module);
        match surviving_module(admin, staged_admin, &gitdir).and_then(|survivor| {
            let repo =
                Repository::open_bare(&gitdir).map_err(|error| git_err(REMOVE_OPERATION, error))?;
            history_block(&repo, survivor.as_ref(), &[staged_admin], &home)
        }) {
            Ok(None) => {}
            Ok(Some(NestedReason::TagsOnly { .. })) if tags_confirmed => {}
            Ok(Some(_)) => return refuse_staged_admin_modules(admin, staged_admin),
            Err(error) => return restore_staged_admin(admin, staged_admin, error),
        }
    }
    Ok(())
}

pub(crate) fn unaccounted_modules(
    admin: &Path,
    checkout: &Path,
    absorbed: &BTreeSet<PathBuf>,
) -> Result<Option<NestedReason>, Error> {
    let Some(found) = module_gitdirs(admin)? else {
        return Ok(Some(NestedReason::UnaccountedModules));
    };
    if !absorbed.is_subset(&found) {
        return Ok(Some(NestedReason::UnaccountedModules));
    }
    let mut tags = None;
    for gitdir in found.difference(absorbed) {
        let survivor = surviving_module(admin, admin, gitdir)?;
        if let Err(reason) = unaccounted_gitdir_clean(admin, gitdir, checkout, survivor.as_ref()) {
            if !matches!(reason, NestedReason::TagsOnly { .. }) {
                return Ok(Some(reason));
            }
            tags.get_or_insert(reason);
        }
    }
    Ok(tags)
}

fn unaccounted_gitdir_clean(
    admin: &Path,
    gitdir: &Path,
    contained_in: &Path,
    survivor: Option<&Repository>,
) -> Result<(), NestedReason> {
    let mut repo =
        Repository::open_bare(gitdir).map_err(|error| git_err(REMOVE_OPERATION, error))?;
    let modified = match recorded_checkout(&repo, gitdir, contained_in)? {
        Some(checkout) => {
            repo.set_workdir(&checkout, false).map_err(|error| git_err(REMOVE_OPERATION, error))?;
            if unignored_nested_repository(&repo, &checkout, &HashSet::new())?.is_some() {
                return Err(NestedReason::NestedRepository);
            }
            !checkout_statuses(&repo)?.is_empty()
        }
        None => index_differs_from_head(&repo)?,
    };
    if modified {
        return Err(NestedReason::Modified);
    }
    match history_block(&repo, survivor, &[admin, contained_in], gitdir)? {
        Some(reason) => Err(reason),
        None => Ok(()),
    }
}

fn recorded_checkout(
    repo: &Repository,
    gitdir: &Path,
    contained_in: &Path,
) -> Result<Option<PathBuf>, NestedReason> {
    let Some(configured) = configured_work_tree(repo)? else {
        return Ok(None);
    };
    let recorded = gitdir.join(configured);
    match removal_file_type(&recorded)? {
        None => return Ok(None),
        Some(kind) if kind.is_symlink() => return Err(NestedReason::WorkdirMismatch),
        Some(kind) if !kind.is_dir() => return Ok(None),
        Some(_) => {}
    }
    let recorded = recorded.canonicalize().map_err(remove_error)?;
    let root = contained_in.canonicalize().map_err(remove_error)?;
    if recorded == root || !recorded.starts_with(&root) {
        return Err(NestedReason::WorkdirMismatch);
    }
    let populated = std::fs::read_dir(&recorded)
        .map_err(remove_error)?
        .next()
        .transpose()
        .map_err(remove_error)?
        .is_some();
    Ok(populated.then_some(recorded))
}

fn configured_work_tree(repo: &Repository) -> Result<Option<PathBuf>, Error> {
    let config = repo.config().map_err(|error| git_err(REMOVE_OPERATION, error))?;
    match config.get_path(WORKTREE_CONFIG_KEY) {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(REMOVE_OPERATION, error)),
    }
}

fn index_differs_from_head(repo: &Repository) -> Result<bool, Error> {
    let git_error = |error| git_err(REMOVE_OPERATION, error);
    let head = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(git_error)?),
        Err(error) if error.code() == ErrorCode::UnbornBranch => None,
        Err(error) => return Err(git_error(error)),
    };
    let index = repo.index().map_err(git_error)?;
    let diff = repo.diff_tree_to_index(head.as_ref(), Some(&index), None).map_err(git_error)?;
    Ok(diff.deltas().next().is_some())
}

fn checkout_statuses(repo: &Repository) -> Result<Statuses<'_>, Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true).update_index(false);
    filtered_statuses(repo, REMOVE_OPERATION, &mut options)
}

fn surviving_module(
    admin: &Path,
    doomed_admin: &Path,
    gitdir: &Path,
) -> Result<Option<Repository>, Error> {
    let Some(linked_worktrees) = admin.parent() else {
        return Ok(None);
    };
    let Some(common) = linked_worktrees.parent() else {
        return Ok(None);
    };
    if !linked_worktrees.ends_with(LINKED_WORKTREES_DIRECTORY) {
        return Ok(None);
    }
    let doomed = match doomed_admin.join(MODULES_DIRECTORY).canonicalize() {
        Ok(doomed) => doomed,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(remove_error(error)),
    };
    let Ok(module) = gitdir.strip_prefix(&doomed) else {
        return Ok(None);
    };
    let survivor = match Repository::open_bare(common.join(MODULES_DIRECTORY).join(module)) {
        Ok(survivor) => survivor,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(REMOVE_OPERATION, error)),
    };
    let location = survivor.path().canonicalize().map_err(remove_error)?;
    Ok((!location.starts_with(&doomed)).then_some(survivor))
}

pub(crate) fn normalized_join(base: &Path, relative: impl AsRef<Path>) -> PathBuf {
    let mut joined = PathBuf::new();
    for component in base.join(relative).components() {
        match component {
            std::path::Component::ParentDir => {
                joined.pop();
            }
            std::path::Component::CurDir => {}
            other => joined.push(other),
        }
    }
    joined
}

pub(crate) fn submodule_history_block(
    repo: &Repository,
    admin: &Path,
    checkout: &Path,
) -> Result<Option<NestedReason>, Error> {
    let gitdir = repo.path().canonicalize().map_err(remove_error)?;
    let survivor = surviving_module(admin, admin, &gitdir)?;
    history_block(repo, survivor.as_ref(), &[admin, checkout], &gitdir)
}

fn history_block(
    repo: &Repository,
    survivor: Option<&Repository>,
    doomed: &[&Path],
    home: &Path,
) -> Result<Option<NestedReason>, Error> {
    if admin_modules_present(repo.path())? {
        return Ok(Some(NestedReason::AdminModules));
    }
    match repo.find_reference(STASH_REFERENCE) {
        Ok(_) => return Ok(Some(NestedReason::Stash)),
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(git_err(REMOVE_OPERATION, error)),
    }
    let work_tree = configured_work_tree(repo)?.map(|tree| normalized_join(home, tree));
    unpushed_work(repo, survivor, doomed, work_tree.as_deref())
}

fn unpushed_work(
    repo: &Repository,
    survivor: Option<&Repository>,
    doomed: &[&Path],
    work_tree: Option<&Path>,
) -> Result<Option<NestedReason>, Error> {
    let walk_error = |error| git_err(REMOVE_OPERATION, error);
    let mut walk = repo.revwalk().map_err(walk_error)?;
    let mut own = Vec::new();
    let mut tags = Vec::new();
    let mut tag_names = Vec::new();
    for reference in repo.references_glob(ALL_REFERENCES_GLOB).map_err(walk_error)? {
        let reference = reference.map_err(walk_error)?;
        if tag_survives(survivor, &reference)? {
            continue;
        }
        let tag = reference.is_tag().then(|| {
            String::from_utf8_lossy(reference.name_bytes())
                .trim_start_matches(TAG_REF_PREFIX)
                .to_owned()
        });
        match reference.peel(ObjectType::Commit) {
            Ok(commit) => {
                walk.push(commit.id()).map_err(walk_error)?;
                match tag {
                    Some(name) => tags.push((name, commit.id())),
                    None => own.push(commit.id()),
                }
            }
            Err(error) if error.code() == ErrorCode::Peel => match tag {
                Some(name) => tag_names.push(name),
                None => return Ok(Some(NestedReason::UnpushedCommits)),
            },
            Err(error) if error.code() == ErrorCode::NotFound && reference.is_remote() => {}
            Err(error) => return Err(walk_error(error)),
        }
    }
    match repo.head() {
        Ok(head) => {
            let commit = head.peel(ObjectType::Commit).map_err(walk_error)?.id();
            walk.push(commit).map_err(walk_error)?;
            own.push(commit);
        }
        Err(error) if error.code() == ErrorCode::UnbornBranch => {}
        Err(error) => return Err(walk_error(error)),
    }
    for detached in linked_worktree_heads(repo)? {
        walk.push(detached).map_err(walk_error)?;
        own.push(detached);
    }
    hide_remote_commits(repo, &mut walk, doomed, work_tree)?;
    let unreached = walk.collect::<Result<HashSet<_>, _>>().map_err(walk_error)?;
    if own.iter().any(|commit| unreached.contains(commit)) {
        return Ok(Some(NestedReason::UnpushedCommits));
    }
    tag_names.extend(
        tags.into_iter().filter(|(_, commit)| unreached.contains(commit)).map(|(name, _)| name),
    );
    if tag_names.is_empty() {
        return Ok((!unreached.is_empty()).then_some(NestedReason::UnpushedCommits));
    }
    tag_names.sort();
    let count = tag_names.len();
    tag_names.truncate(MAX_NAMED_TAGS);
    Ok(Some(NestedReason::TagsOnly { count, names: tag_names }))
}

fn tag_survives(survivor: Option<&Repository>, reference: &Reference<'_>) -> Result<bool, Error> {
    let (Some(survivor), Some(target), true) = (survivor, reference.target(), reference.is_tag())
    else {
        return Ok(false);
    };
    let name = reference.name().map_err(|error| git_err(REMOVE_OPERATION, error))?;
    match survivor.find_reference(name) {
        Ok(held) => Ok(held.target() == Some(target)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(REMOVE_OPERATION, error)),
    }
}

fn hide_remote_commits(
    repo: &Repository,
    walk: &mut Revwalk<'_>,
    doomed: &[&Path],
    work_tree: Option<&Path>,
) -> Result<(), Error> {
    let remote_error = |error| git_err(REMOVE_OPERATION, error);
    let doomed = doomed
        .iter()
        .map(|root| root.canonicalize().map_err(remove_error))
        .collect::<Result<Vec<_>, _>>()?;
    for name in &repo.remotes().map_err(remote_error)? {
        let name = name.map_err(remote_error)?;
        let remote = repo.find_remote(name).map_err(remote_error)?;
        let url = remote.url().map_err(remote_error)?;
        let relative = !url.contains(SCHEME_SEPARATOR)
            && !is_scp_like_remote_url(url)
            && Path::new(url).is_relative();
        let tracking = format!("{REMOTE_BRANCH_REF_PREFIX}{name}/*");
        let path = if relative {
            let Some(work_tree) = work_tree else {
                continue;
            };
            normalized_join(work_tree, url)
        } else {
            match filesystem_remote_path(url, None) {
                Ok(Some(path)) => path,
                Ok(None) => {
                    walk.hide_glob(&tracking).map_err(remote_error)?;
                    continue;
                }
                Err(Error::Validation { .. }) => continue,
                Err(error) => return Err(error),
            }
        };
        let source = match open_repository_path(&path) {
            Ok(source) => source,
            Err(Error::RepositoryPathUnavailable { .. }) => continue,
            Err(error) => return Err(error),
        };
        let location = source.path().canonicalize().map_err(remove_error)?;
        if location == repo.path().canonicalize().map_err(remove_error)?
            || doomed.iter().any(|root| path.starts_with(root) || location.starts_with(root))
        {
            continue;
        }
        if source.is_shallow() {
            continue;
        }
        let held = source_tips(&source)?;
        for reference in repo.references_glob(&tracking).map_err(remote_error)? {
            let commit = match reference.map_err(remote_error)?.peel(ObjectType::Commit) {
                Ok(commit) => commit.id(),
                Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::Peel) => {
                    continue;
                }
                Err(error) => return Err(remote_error(error)),
            };
            if source_holds(&source, &held, commit)? {
                walk.hide(commit).map_err(remote_error)?;
            }
        }
    }
    Ok(())
}

fn source_tips(source: &Repository) -> Result<HashSet<Oid>, Error> {
    let source_error = |error| git_err(REMOVE_OPERATION, error);
    let mut tips = HashSet::new();
    for glob in SOURCE_REFERENCE_GLOBS {
        for reference in source.references_glob(glob).map_err(source_error)? {
            match reference.map_err(source_error)?.peel(ObjectType::Commit) {
                Ok(commit) => {
                    tips.insert(commit.id());
                }
                Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::Peel) => {}
                Err(error) => return Err(source_error(error)),
            }
        }
    }
    Ok(tips)
}

fn source_holds(source: &Repository, tips: &HashSet<Oid>, commit: Oid) -> Result<bool, Error> {
    let source_error = |error| git_err(REMOVE_OPERATION, error);
    if tips.contains(&commit) {
        return Ok(true);
    }
    match source.find_commit(commit) {
        Ok(_) => {}
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
        Err(error) => return Err(source_error(error)),
    }
    let mut walk = source.revwalk().map_err(source_error)?;
    walk.push(commit).map_err(source_error)?;
    for tip in tips {
        walk.hide(*tip).map_err(source_error)?;
    }
    Ok(walk.next().transpose().map_err(source_error)?.is_none())
}

fn linked_worktree_heads(repo: &Repository) -> Result<Vec<Oid>, Error> {
    let directory = repo.commondir().join(LINKED_WORKTREES_DIRECTORY);
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(remove_error(error)),
    };
    let mut heads = Vec::new();
    for entry in entries {
        let head = entry.map_err(remove_error)?.path().join(LINKED_HEAD_FILE);
        let content = std::fs::read_to_string(head).map_err(remove_error)?;
        let content = content.trim();
        if !content.starts_with(SYMBOLIC_HEAD_PREFIX) {
            heads.push(
                crate::validation::parse_repository_oid(repo, content)
                    .map_err(|error| git_err(REMOVE_OPERATION, error))?,
            );
        }
    }
    Ok(heads)
}

pub(crate) fn module_gitdirs(admin: &Path) -> Result<Option<BTreeSet<PathBuf>>, Error> {
    let modules = admin.join(MODULES_DIRECTORY);
    let mut gitdirs = BTreeSet::new();
    match std::fs::symlink_metadata(&modules) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some(gitdirs));
        }
        Err(error) => return Err(remove_error(error)),
    }
    let mut directories = vec![modules.canonicalize().map_err(remove_error)?];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory).map_err(remove_error)? {
            let entry = entry.map_err(remove_error)?;
            let file_type = entry.file_type().map_err(remove_error)?;
            if !file_type.is_dir() {
                return Ok(None);
            }
            let path = entry.path();
            if nested_repository_at(&path)? {
                gitdirs.insert(path);
            } else {
                directories.push(path);
            }
        }
    }
    Ok(Some(gitdirs))
}

pub(crate) enum SubmoduleCheckout {
    Uninitialised,
    Absorbed { gitdir: PathBuf, tags: Option<NestedReason> },
    Blocked(NestedReason),
}

pub(crate) fn classify_submodule(
    admin: &Path,
    checkout: &Path,
    relative: &Path,
    recorded: Oid,
) -> Result<SubmoduleCheckout, Error> {
    let mut path = checkout.to_path_buf();
    for component in relative.components() {
        path.push(component);
        match removal_file_type(&path)? {
            None => return Ok(SubmoduleCheckout::Uninitialised),
            Some(file_type) if file_type.is_dir() => {}
            Some(_) => return Ok(SubmoduleCheckout::Blocked(NestedReason::NotDirectory)),
        }
    }
    if std::fs::read_dir(&path)
        .map_err(remove_error)?
        .next()
        .transpose()
        .map_err(remove_error)?
        .is_none()
    {
        return Ok(SubmoduleCheckout::Uninitialised);
    }
    if !removal_file_type(&path.join(GITLINK_FILE))?.is_some_and(|kind| kind.is_file()) {
        return Ok(SubmoduleCheckout::Blocked(NestedReason::MissingGitlinkFile));
    }
    Ok(match absorbed_gitdir(admin, checkout, &path, recorded) {
        Ok((gitdir, tags)) => SubmoduleCheckout::Absorbed { gitdir, tags },
        Err(reason) => SubmoduleCheckout::Blocked(reason),
    })
}

fn absorbed_gitdir(
    admin: &Path,
    checkout: &Path,
    path: &Path,
    recorded: Oid,
) -> Result<(PathBuf, Option<NestedReason>), NestedReason> {
    let repo = Repository::open(path).map_err(|error| git_err(REMOVE_OPERATION, error))?;
    let canonical_checkout = path.canonicalize().map_err(remove_error)?;
    let workdir_matches = match repo.workdir() {
        Some(workdir) => workdir.canonicalize().map_err(remove_error)? == canonical_checkout,
        None => false,
    };
    if !workdir_matches {
        return Err(NestedReason::WorkdirMismatch);
    }
    let head = repo
        .head()
        .map_err(|error| git_err(REMOVE_OPERATION, error))?
        .peel_to_commit()
        .map_err(|error| git_err(REMOVE_OPERATION, error))?
        .id();
    if head != recorded {
        return Err(NestedReason::HeadNotRecorded);
    }
    if !checkout_statuses(&repo)?.is_empty() {
        return Err(NestedReason::Modified);
    }
    if unignored_nested_repository(&repo, path, &HashSet::new())?.is_some() {
        return Err(NestedReason::NestedRepository);
    }
    let tags = match submodule_history_block(&repo, admin, checkout)? {
        Some(reason @ NestedReason::TagsOnly { .. }) => Some(reason),
        Some(reason) => return Err(reason),
        None => None,
    };
    Ok((repo.path().canonicalize().map_err(remove_error)?, tags))
}
