use std::borrow::Cow;
use std::cell::RefCell;

use engine_shared::JUJUTSU_DIRECTORY;
use git2::{Branch, Index, Oid, Repository};
use shared_errors::Error;

use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::git_err;
use crate::staging::head_commit;

const OPERATION: &str = "own_head";
const GIT_ENTRY: &str = ".git";
const HEAD_NAMES: [&str; 2] = ["HEAD", "@"];
const ANCESTOR_MARKS: [char; 3] = ['~', '^', ':'];
const SELECTOR_MARKS: [char; 2] = ['@', '{'];

type HeadState = (Option<Oid>, Option<String>);

#[derive(Clone, Debug, Default)]
pub struct OwnHead {
    pub commit: Option<String>,
    pub branch: Option<String>,
}

thread_local! {
    static OWN_HEAD: RefCell<Option<OwnHead>> = const { RefCell::new(None) };
}

struct RestoreOwnHead(Option<OwnHead>);

impl Drop for RestoreOwnHead {
    fn drop(&mut self) {
        OWN_HEAD.set(self.0.take());
    }
}

pub fn with_own_head<T>(head: OwnHead, run: impl FnOnce() -> T) -> T {
    let _restore = RestoreOwnHead(OWN_HEAD.replace(Some(head)));
    run()
}

pub(crate) fn is_borrowed(repo: &Repository) -> bool {
    repo.workdir().is_some_and(|folder| {
        folder.join(JUJUTSU_DIRECTORY).exists() && !folder.join(GIT_ENTRY).exists()
    })
}

pub(crate) fn require_own(repo: &Repository) -> Result<(), Error> {
    if is_borrowed(repo) { Err(Error::JujutsuRepository) } else { Ok(()) }
}

pub(crate) fn in_scope() -> Option<OwnHead> {
    OWN_HEAD.with_borrow(Clone::clone)
}

pub(crate) fn held(repo: &Repository) -> Result<Option<HeadState>, Error> {
    if !is_borrowed(repo) {
        return Ok(None);
    }
    let own = in_scope().ok_or(Error::JujutsuRepository)?;
    let commit = own.commit.map(|id| crate::validation::parse_repository_oid(repo, &id));
    Ok(Some((commit.transpose().map_err(|error| git_err(OPERATION, error))?, own.branch)))
}

pub(crate) fn own_branch(repo: &Repository) -> Result<Option<String>, Error> {
    Ok(held(repo)?.and_then(|(_, branch)| branch))
}

pub(crate) fn is_head(repo: &Repository, branch: &Branch<'_>) -> bool {
    if !is_borrowed(repo) {
        return branch.is_head();
    }
    let name = branch.get().name_bytes().strip_prefix(LOCAL_BRANCH_REF_PREFIX.as_bytes());
    in_scope().and_then(|own| own.branch).is_some_and(|own| name == Some(own.as_bytes()))
}

pub(crate) fn revision<'t>(repo: &Repository, text: &'t str) -> Result<Cow<'t, str>, Error> {
    let further = HEAD_NAMES.iter().find_map(|name| text.strip_prefix(name));
    let Some(further) = further.filter(|_| is_borrowed(repo)) else {
        return Ok(text.into());
    };
    if further.starts_with(SELECTOR_MARKS) {
        return Err(Error::JujutsuRepository);
    }
    if !further.is_empty() && !further.starts_with(ANCESTOR_MARKS) {
        return Ok(text.into());
    }
    let commit = held(repo)?.and_then(|(commit, _)| commit);
    let commit = commit.ok_or_else(|| Error::RevisionInvalid { revision: text.to_owned() })?;
    Ok(format!("{commit}{further}").into())
}

pub(crate) fn detach_index(repo: &Repository) -> Result<(), Error> {
    let failed = |error| git_err(OPERATION, error);
    let mut index = Index::new_ext(repo.object_format()).map_err(failed)?;
    if in_scope().is_some()
        && let Some(commit) = head_commit(repo)?
    {
        index.read_tree(&commit.tree().map_err(failed)?).map_err(failed)?;
    }
    repo.set_index(&mut index).map_err(failed)
}
