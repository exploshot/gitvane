use std::collections::HashSet;

use futures_util::StreamExt as _;
use jj_lib::backend::CommitId;
use jj_lib::object_id::ObjectId as _;
use jj_lib::op_store::RefTarget;
use jj_lib::ref_name::{REMOTE_NAME_FOR_LOCAL_GIT_REPO, RefName};
use jj_lib::repo::Repo as _;
use jj_lib::revset::ResolvedRevsetExpression;
use shared_errors::Error;
use shared_types::{BranchRef, RefKind};

use crate::change::TRUNKS;
use crate::read::{contained, unreadable};
use crate::{Checkpoint, JujutsuRepository};

pub(crate) const BOOKMARKS: &str = "refs/heads/";
pub(crate) const REMOTE_BOOKMARKS: &str = "refs/remotes/";
pub(crate) const TAGS: &str = "refs/tags/";

#[derive(Clone, Debug)]
pub struct JujutsuReference {
    pub branch: BranchRef,
    pub other_targets: Vec<String>,
    pub moved_from: Option<String>,
}

impl JujutsuRepository {
    pub fn references(&self, checkpoint: Checkpoint<'_>) -> Result<Vec<JujutsuReference>, Error> {
        contained(async {
            let view = self.repo.view();
            let mut references = Vec::new();
            for (name, target) in view.local_bookmarks() {
                checkpoint()?;
                if let Some(mut found) = reference(RefKind::LocalBranch, name.as_str(), target) {
                    self.compare_with_upstream(name, target, &mut found.branch).await?;
                    references.push(found);
                }
            }
            for (symbol, remote) in view.all_remote_bookmarks() {
                if symbol.remote == REMOTE_NAME_FOR_LOCAL_GIT_REPO {
                    continue;
                }
                let name = remote_name(symbol.remote.as_str(), symbol.name);
                if let Some(mut found) = reference(RefKind::RemoteBranch, &name, &remote.target) {
                    found.branch.remote_name = Some(symbol.remote.as_str().to_owned());
                    references.push(found);
                }
            }
            for (name, target) in view.local_tags() {
                references.extend(reference(RefKind::Tag, name.as_str(), target));
            }
            Ok(references)
        })
    }

    pub fn current_bookmark(&self) -> Result<Option<String>, Error> {
        contained(async {
            let working_copy = self.working_copy_commit().await?;
            let index = self.repo.index();
            let (mut below, mut above) = (Vec::new(), Vec::new());
            for (name, target) in self.repo.view().local_bookmarks() {
                for id in target.present_adds() {
                    if index.is_ancestor(id, working_copy.id()).await.map_err(unreadable)? {
                        below.push((name.as_str(), id));
                    } else if let [parent] = working_copy.parent_ids()
                        && !self.is_root(parent)
                        && index.is_ancestor(parent, id).await.map_err(unreadable)?
                    {
                        above.push((name.as_str(), id));
                    }
                }
            }
            let nearest =
                index.heads(&mut below.iter().map(|(_, id)| *id)).await.map_err(unreadable)?;
            let (names, trunk): (Vec<&str>, bool) = match nearest.as_slice() {
                [] => (above.into_iter().map(|(name, _)| name).collect(), true),
                [nearest] => {
                    let at = below.iter().filter(|(_, id)| *id == nearest);
                    (at.map(|(name, _)| *name).collect(), false)
                }
                _ => return Ok(None),
            };
            let preferred: Vec<&str> =
                names.iter().copied().filter(|name| TRUNKS.contains(name) == trunk).collect();
            Ok(match (names.as_slice(), preferred.as_slice()) {
                ([name], _) | (_, [name]) => Some((*name).to_owned()),
                _ => None,
            })
        })
    }

    pub fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool, Error> {
        contained(async {
            let ancestor = self.resolve(ancestor).await?;
            let descendant = self.resolve(descendant).await?;
            let index = self.repo.index();
            index.is_ancestor(ancestor.id(), descendant.id()).await.map_err(unreadable)
        })
    }

    pub fn heads_without_reference(&self) -> Result<Vec<String>, Error> {
        let view = self.repo.view();
        let local = view
            .local_bookmarks()
            .map(|(name, target)| (format!("{BOOKMARKS}{}", name.as_str()), target));
        let remote = view
            .all_remote_bookmarks()
            .filter(|(symbol, _)| symbol.remote != REMOTE_NAME_FOR_LOCAL_GIT_REPO)
            .map(|(symbol, remote)| {
                let name = remote_name(symbol.remote.as_str(), symbol.name);
                (format!("{REMOTE_BOOKMARKS}{name}"), &remote.target)
            });
        let mut named = HashSet::new();
        for (reference, target) in local.chain(remote) {
            if let Some(id) = target.as_normal()
                && view.heads().contains(id)
                && !self.moved_in_git(&reference)?
            {
                named.insert(id);
            }
        }
        let root = self.repo.store().root_commit_id();
        let mut heads: Vec<String> = view
            .heads()
            .iter()
            .filter(|id| *id != root && !named.contains(id))
            .map(|id| id.hex())
            .collect();
        heads.sort_unstable();
        Ok(heads)
    }

    async fn compare_with_upstream(
        &self,
        name: &RefName,
        target: &RefTarget,
        branch: &mut BranchRef,
    ) -> Result<(), Error> {
        let upstream = self.repo.view().all_remote_bookmarks().find(|(symbol, remote)| {
            symbol.name == name
                && symbol.remote != REMOTE_NAME_FOR_LOCAL_GIT_REPO
                && remote.is_tracked()
        });
        let Some((symbol, remote)) = upstream else {
            return Ok(());
        };
        branch.upstream = Some(remote_name(symbol.remote.as_str(), name));
        if let (Some(own), Some(theirs)) = (target.as_normal(), remote.target.as_normal()) {
            branch.ahead = self.commits_between(theirs, own).await?;
            branch.behind = self.commits_between(own, theirs).await?;
        }
        Ok(())
    }

    async fn commits_between(&self, from: &CommitId, to: &CommitId) -> Result<u32, Error> {
        if from == to {
            return Ok(0);
        }
        let ids = self.missing_from(vec![from.clone()], to).await?;
        u32::try_from(ids.len()).map_err(unreadable)
    }

    pub(crate) async fn missing_from(
        &self,
        known: Vec<CommitId>,
        tip: &CommitId,
    ) -> Result<Vec<CommitId>, Error> {
        let range = ResolvedRevsetExpression::commits(known)
            .range(&ResolvedRevsetExpression::commit(tip.clone()))
            .evaluate(self.repo.as_ref())
            .map_err(unreadable)?;
        let mut ids = range.stream();
        let mut missing = Vec::new();
        while let Some(id) = ids.next().await {
            missing.push(id.map_err(unreadable)?);
        }
        Ok(missing)
    }
}

fn remote_name(remote: &str, name: &RefName) -> String {
    format!("{remote}/{}", name.as_str())
}

fn reference(kind: RefKind, name: &str, target: &RefTarget) -> Option<JujutsuReference> {
    let mut targets = target.adds().flatten().map(|id| id.hex());
    let target_sha = targets.next()?;
    let namespace = match kind {
        RefKind::LocalBranch => BOOKMARKS,
        RefKind::RemoteBranch => REMOTE_BOOKMARKS,
        RefKind::Tag => TAGS,
    };
    let other_targets: Vec<_> = targets.collect();
    Some(JujutsuReference {
        branch: BranchRef {
            name: name.to_owned(),
            full_name: format!("{namespace}{name}"),
            kind,
            remote_name: None,
            target_sha,
            is_head: false,
            upstream: None,
            upstream_gone: None,
            ahead: 0,
            behind: 0,
            conflicted: !other_targets.is_empty(),
        },
        other_targets,
        moved_from: target.removes().flatten().next().map(|id| id.hex()),
    })
}
