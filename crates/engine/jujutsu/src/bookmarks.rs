use std::collections::{HashMap, HashSet};
use std::pin::pin;

use futures_util::StreamExt as _;
use jj_lib::backend::CommitId;
use jj_lib::commit::Commit;
use jj_lib::evolution::walk_predecessors;
use jj_lib::git::{self, GitExportStats, GitImportOptions, GitRefKind};
use jj_lib::index::Index;
use jj_lib::object_id::ObjectId as _;
use jj_lib::op_store::RefTarget;
use jj_lib::ref_name::{REMOTE_NAME_FOR_LOCAL_GIT_REPO, RefName, RemoteName, RemoteRefSymbol};
use jj_lib::repo::{MutableRepo, Repo as _};
use shared_errors::{Error, JujutsuRefusal};

use crate::JujutsuRepository;
use crate::change::TRUNKS;
use crate::operations::EXCHANGED_REFERENCES;
use crate::read::{contained, refused, unreadable};
use crate::references::BOOKMARKS;

const EXISTS: &str = "branch already exists";
const MOVED: &str = "branch tip changed since the menu opened";
const NOT_FORWARD: &str = "the current tip is not an ancestor of the target";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JujutsuBookmarkChange {
    Create { name: String, revision: String },
    Move { name: String, revision: String, expected: Option<String> },
    Rename { from: String, to: String },
    Delete { name: String, expected: Option<String> },
    Track { name: String, remote: String },
}

#[derive(Clone, Copy, Debug)]
pub enum JujutsuExchange<'a> {
    Everything,
    Joined { remote: &'a str, name: &'a str },
    Released { remote: &'a str, name: &'a str },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuLease {
    pub tip: String,
    pub expected: String,
    pub default_branch_known: bool,
}

impl JujutsuBookmarkChange {
    pub(crate) fn revision(&self) -> Option<&str> {
        match self {
            Self::Create { revision, .. } | Self::Move { revision, .. } => Some(revision),
            Self::Rename { .. } | Self::Delete { .. } | Self::Track { .. } => None,
        }
    }

    pub(crate) async fn apply(
        &self,
        changed: &mut MutableRepo,
        target: &Commit,
        beside_git: bool,
    ) -> Result<String, Error> {
        let target = RefTarget::normal(target.id().clone());
        Ok(match self {
            Self::Create { name, revision } => {
                require_free(changed, name)?;
                put(changed, name, target, beside_git)?;
                if let Some(remote) = revision.strip_suffix(&format!("/{name}")) {
                    join(changed, remote, name).await?;
                }
                format!("create bookmark {name}")
            }
            Self::Move { name, expected, .. } => {
                let before = present(changed, name)?;
                require_expected(name, &before, expected.as_deref())?;
                require_forward(changed.index(), name, &before, &target).await?;
                put(changed, name, target, beside_git)?;
                format!("point bookmark {name} to another commit")
            }
            Self::Rename { from, to } => {
                let target = present(changed, from)?;
                if target.as_normal().is_none() {
                    return Err(refused(JujutsuRefusal::BookmarkConflicted, from));
                }
                require_free(changed, to)?;
                if beside_git {
                    require_place_in_git(changed, from, to)?;
                }
                untrack(changed, from);
                let point = |changed: &mut MutableRepo, old, new| {
                    changed.set_local_bookmark_target(RefName::new(from), old);
                    changed.set_local_bookmark_target(RefName::new(to), new);
                    if beside_git { export_references(changed) } else { Ok(Vec::new()) }
                };
                let failed = point(changed, RefTarget::absent(), target.clone())?;
                if failed.iter().any(|name| name == from || name == to) {
                    point(changed, target, RefTarget::absent())?;
                    return Err(refused(JujutsuRefusal::BookmarkNotInGit, to));
                }
                format!("rename bookmark {from} to {to}")
            }
            Self::Delete { name, expected } => {
                let before = present(changed, name)?;
                require_expected(name, &before, expected.as_deref())?;
                untrack(changed, name);
                put(changed, name, RefTarget::absent(), beside_git)?;
                format!("delete bookmark {name}")
            }
            Self::Track { name, remote } => {
                let symbol = RefName::new(name).to_remote_symbol(RemoteName::new(remote));
                if changed.get_remote_bookmark(symbol).target.is_absent() {
                    return Err(Error::RevisionNotFound { revision: format!("{remote}/{name}") });
                }
                changed.track_remote_bookmark(symbol).await.map_err(unreadable)?;
                format!("track remote bookmark {name}@{remote}")
            }
        })
    }
}

impl JujutsuRepository {
    pub fn exchange_references(
        mut self,
        exchange: JujutsuExchange<'_>,
    ) -> Result<(Self, Vec<String>), Error> {
        let unexported = contained(async {
            self.take_over_git_references(|kind, symbol| {
                kind == GitRefKind::Bookmark && symbol.remote == REMOTE_NAME_FOR_LOCAL_GIT_REPO
            })
            .await?;
            let mut transaction = self.repo.start_transaction();
            let changed = transaction.repo_mut();
            if let JujutsuExchange::Released { remote, name } = exchange {
                let symbol = RefName::new(name).to_remote_symbol(RemoteName::new(remote));
                if changed.get_remote_bookmark(symbol).is_tracked() {
                    changed.untrack_remote_bookmark(symbol);
                }
            }
            import_references(changed, |_, _| true).await?;
            if let JujutsuExchange::Joined { remote, name } = exchange {
                join(changed, remote, name).await?;
            }
            changed.rebase_descendants().await.map_err(unreadable)?;
            let unexported = export_references(changed)?;
            if transaction.repo().has_changes() {
                self.repo = transaction.commit(EXCHANGED_REFERENCES).await.map_err(unreadable)?;
            }
            Ok(unexported)
        })?;
        Ok((self, unexported))
    }

    pub fn expected_before_push(
        &self,
        source: &str,
        remote: &str,
        destination: &str,
    ) -> Result<Option<JujutsuLease>, Error> {
        contained(async {
            let source = short(source);
            let view = self.repo.view();
            let bookmark = view.get_local_bookmark(RefName::new(source));
            let tip = match bookmark.as_normal() {
                Some(id) => id.clone(),
                None if bookmark.is_present() => {
                    return Err(refused(JujutsuRefusal::BookmarkConflicted, source));
                }
                None => match self.resolve(source).await {
                    Ok(commit) => commit.id().clone(),
                    Err(Error::RevisionNotFound { .. }) => return Ok(None),
                    Err(error) => return Err(error),
                },
            };
            self.require_finished(&tip, remote).await?;
            let destination = short(destination);
            let symbol = RefName::new(destination).to_remote_symbol(RemoteName::new(remote));
            let held = view.get_remote_bookmark(symbol);
            let (true, Some(theirs)) = (held.is_tracked(), held.target.as_normal()) else {
                return Ok(None);
            };
            let default = self.default_branch(symbol.remote)?;
            if destination != source
                || TRUNKS.contains(&destination)
                || default.as_deref() == Some(destination)
                || !self.only_rewrites(theirs, &tip).await?
            {
                return Ok(None);
            }
            Ok(Some(JujutsuLease {
                tip: tip.hex(),
                expected: theirs.hex(),
                default_branch_known: default.is_some(),
            }))
        })
    }

    async fn only_rewrites(&self, theirs: &CommitId, own: &CommitId) -> Result<bool, Error> {
        let dropped = self.missing_from(vec![own.clone()], theirs).await?;
        if dropped.is_empty() {
            return Ok(false);
        }
        let sent = self.missing_from(vec![theirs.clone()], own).await?;
        let mut replaced = HashSet::new();
        let mut versions = pin!(walk_predecessors(&self.repo, &sent));
        while let Some(version) = versions.next().await {
            replaced.insert(version.map_err(unreadable)?.commit.id().clone());
        }
        Ok(dropped.iter().all(|id| replaced.contains(id)))
    }

    async fn require_finished(&self, tip: &CommitId, remote: &str) -> Result<(), Error> {
        let view = self.repo.view();
        let mut there = vec![self.repo.store().root_commit_id().clone()];
        for (symbol, held) in view.all_remote_bookmarks() {
            if symbol.remote.as_str() == remote {
                there.extend(held.target.present_adds().cloned());
            }
        }
        for id in self.missing_from(there, tip).await? {
            let commit = self.commit(&id).await?;
            if commit.has_conflict() {
                return Err(refused(JujutsuRefusal::CommitConflicted, commit.id().hex()));
            }
            if commit.description().is_empty() {
                return Err(refused(JujutsuRefusal::CommitUndescribed, commit.id().hex()));
            }
        }
        Ok(())
    }
}

async fn join(changed: &mut MutableRepo, remote: &str, name: &str) -> Result<(), Error> {
    let symbol = RefName::new(name).to_remote_symbol(RemoteName::new(remote));
    let held = changed.get_remote_bookmark(symbol);
    let local = changed.get_local_bookmark(RefName::new(name));
    let (false, Some(theirs), Some(own)) =
        (held.is_tracked(), held.target.as_normal(), local.as_normal())
    else {
        return Ok(());
    };
    let index = changed.index();
    if index.is_ancestor(own, theirs).await.map_err(unreadable)?
        || index.is_ancestor(theirs, own).await.map_err(unreadable)?
    {
        changed.track_remote_bookmark(symbol).await.map_err(unreadable)?;
    }
    Ok(())
}

fn untrack(changed: &mut MutableRepo, name: &str) {
    let followed: Vec<_> = changed
        .view()
        .all_remote_bookmarks()
        .filter(|(symbol, remote)| {
            symbol.name.as_str() == name
                && symbol.remote != REMOTE_NAME_FOR_LOCAL_GIT_REPO
                && remote.is_tracked()
        })
        .map(|(symbol, _)| symbol.remote.to_owned())
        .collect();
    for remote in followed {
        changed.untrack_remote_bookmark(RefName::new(name).to_remote_symbol(&remote));
    }
}

pub(crate) async fn import_references(
    changed: &mut MutableRepo,
    wanted: impl Fn(GitRefKind, RemoteRefSymbol<'_>) -> bool,
) -> Result<(), Error> {
    let options = GitImportOptions {
        abandon_unreachable_commits: false,
        record_synthetic_predecessors: false,
        remote_auto_track_bookmarks: HashMap::new(),
    };
    git::import_some_refs(changed, &options, wanted).await.map_err(unreadable)?;
    Ok(())
}

pub(crate) fn export_references(changed: &mut MutableRepo) -> Result<Vec<String>, Error> {
    let GitExportStats { failed_bookmarks, .. } = git::export_refs(changed).map_err(unreadable)?;
    Ok(failed_bookmarks.into_iter().map(|(symbol, _)| symbol.name.as_str().to_owned()).collect())
}

fn put(
    changed: &mut MutableRepo,
    name: &str,
    target: RefTarget,
    beside_git: bool,
) -> Result<(), Error> {
    changed.set_local_bookmark_target(RefName::new(name), target);
    if beside_git && export_references(changed)?.iter().any(|failed| failed == name) {
        return Err(refused(JujutsuRefusal::BookmarkNotInGit, name));
    }
    Ok(())
}

fn present(changed: &MutableRepo, name: &str) -> Result<RefTarget, Error> {
    let target = changed.get_local_bookmark(RefName::new(name));
    if target.is_absent() {
        return Err(Error::RevisionNotFound { revision: name.to_owned() });
    }
    Ok(target.clone())
}

fn require_free(changed: &MutableRepo, name: &str) -> Result<(), Error> {
    if changed.get_local_bookmark(RefName::new(name)).is_present() {
        return Err(not_changed(name, EXISTS));
    }
    Ok(())
}

fn require_place_in_git(changed: &MutableRepo, from: &str, to: &str) -> Result<(), Error> {
    let below = |name: &str, other: &str| {
        name.strip_prefix(other).is_some_and(|rest| rest.starts_with('/'))
    };
    let taken = changed.view().local_bookmarks().any(|(name, _)| {
        let name = name.as_str();
        name != from && (below(name, to) || below(to, name))
    });
    if taken {
        return Err(refused(JujutsuRefusal::BookmarkNotInGit, to));
    }
    Ok(())
}

fn require_expected(name: &str, now: &RefTarget, expected: Option<&str>) -> Result<(), Error> {
    match expected {
        Some(expected) if !now.present_adds().any(|id| id.hex() == expected) => {
            Err(not_changed(name, MOVED))
        }
        _ => Ok(()),
    }
}

async fn require_forward(
    index: &dyn Index,
    name: &str,
    before: &RefTarget,
    target: &RefTarget,
) -> Result<(), Error> {
    if let (Some(before), Some(target)) = (before.as_normal(), target.as_normal())
        && !index.is_ancestor(before, target).await.map_err(unreadable)?
    {
        return Err(Error::BranchFastForwardRefused {
            branch_name: name.to_owned(),
            detail: NOT_FORWARD.to_owned(),
        });
    }
    Ok(())
}

fn not_changed(name: &str, detail: &str) -> Error {
    Error::BranchMutationRefused { branch_name: name.to_owned(), detail: detail.to_owned() }
}

fn short(name: &str) -> &str {
    match name.strip_prefix(BOOKMARKS) {
        Some(short) => short,
        None => name,
    }
}
