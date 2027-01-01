use futures_util::StreamExt as _;
use jj_lib::backend::{CommitId, Signature as JujutsuSignature};
use jj_lib::commit::Commit;
use jj_lib::object_id::{HexPrefix, ObjectId as _, PrefixResolution};
use jj_lib::ref_name::RefName;
use jj_lib::repo::Repo as _;
use jj_lib::revset::ResolvedRevsetExpression;
use shared_errors::Error;
use shared_types::{CommitMark, CommitMarks, CommitNode, Signature};

use crate::read::{contained, unreadable};
use crate::references::{BOOKMARKS, REMOTE_BOOKMARKS, TAGS};
use crate::{Checkpoint, JujutsuRepository};

pub const WORKING_COPY_REVISION: &str = "@";
pub(crate) const HEAD_REVISION: &str = "HEAD";
const PARENT_SUFFIX: char = '-';
const REMOTE_SEPARATOR: char = '/';
const MILLIS_PER_SECOND: i64 = 1_000;

#[derive(Clone, Debug)]
pub struct JujutsuRevision {
    pub commit: CommitNode,
    pub change_id: String,
    pub conflicted: bool,
    pub workspaces: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct JujutsuHistory {
    pub revisions: Vec<JujutsuRevision>,
    pub more: bool,
}

impl JujutsuRepository {
    pub fn history(
        &self,
        start: usize,
        limit: usize,
        checkpoint: Checkpoint<'_>,
    ) -> Result<JujutsuHistory, Error> {
        contained(async {
            let visible =
                ResolvedRevsetExpression::all().evaluate(self.repo.as_ref()).map_err(unreadable)?;
            let mut ids = visible.stream().skip(start);
            let mut revisions = Vec::new();
            while let Some(id) = ids.next().await {
                checkpoint()?;
                let id = id.map_err(unreadable)?;
                if self.is_root(&id) {
                    continue;
                }
                if revisions.len() == limit {
                    return Ok(JujutsuHistory { revisions, more: true });
                }
                revisions.push(self.described(&self.commit(&id).await?));
            }
            Ok(JujutsuHistory { revisions, more: false })
        })
    }

    pub fn revision(&self, revision: &str) -> Result<JujutsuRevision, Error> {
        contained(async { Ok(self.described(&self.resolve(revision).await?)) })
    }

    pub fn marks(
        &self,
        shas: impl IntoIterator<Item = String>,
        checkpoint: Checkpoint<'_>,
    ) -> Result<CommitMarks, Error> {
        contained(async {
            let mut marks = CommitMarks::new();
            for sha in shas {
                checkpoint()?;
                let Some(id) = CommitId::try_from_hex(&sha) else {
                    return Err(Error::RevisionNotFound { revision: sha });
                };
                if !self.repo.index().has_id(&id).await.map_err(unreadable)? {
                    continue;
                }
                let commit = self.commit(&id).await?;
                let mark = CommitMark {
                    change_id: commit.change_id().to_string(),
                    conflicted: commit.has_conflict(),
                    working_copies: self.working_copies_at(&id),
                };
                marks.insert(sha, mark);
            }
            Ok(marks)
        })
    }

    pub(crate) async fn commit(&self, id: &CommitId) -> Result<Commit, Error> {
        self.repo.store().get_commit_async(id).await.map_err(unreadable)
    }

    pub(crate) async fn resolve(&self, revision: &str) -> Result<Commit, Error> {
        let not_found = || Error::RevisionNotFound { revision: revision.to_owned() };
        let found = match revision {
            WORKING_COPY_REVISION => return self.working_copy_commit().await,
            HEAD_REVISION => self.working_copy_commit().await?.parent_ids().first().cloned(),
            _ => self.named(revision).await?,
        };
        if let Some(id) = found {
            return if self.is_root(&id) { Err(not_found()) } else { self.commit(&id).await };
        }
        let descendant = revision.trim_end_matches(PARENT_SUFFIX);
        let mut commit = match descendant {
            WORKING_COPY_REVISION => self.working_copy_commit().await?,
            _ => {
                let id = self.named(descendant).await?.ok_or_else(not_found)?;
                self.commit(&id).await?
            }
        };
        for _ in descendant.len()..revision.len() {
            let [parent] = commit.parent_ids() else {
                return Err(not_found());
            };
            commit = self.commit(parent).await?;
        }
        if descendant.len() == revision.len() || self.is_root(commit.id()) {
            return Err(not_found());
        }
        Ok(commit)
    }

    pub fn reference_target(&self, full_name: &str) -> Option<String> {
        let view = self.repo.view();
        let target = if let Some(name) = full_name.strip_prefix(BOOKMARKS) {
            view.get_local_bookmark(RefName::new(name)).as_normal()
        } else if let Some(name) = full_name.strip_prefix(TAGS) {
            view.get_local_tag(RefName::new(name)).as_normal()
        } else {
            full_name.strip_prefix(REMOTE_BOOKMARKS).and_then(|name| self.published(name))
        };
        target.map(|id| id.hex())
    }

    fn published(&self, name: &str) -> Option<&CommitId> {
        let mut remotes = self.repo.view().all_remote_bookmarks();
        let (_, found) = remotes.find(|(symbol, _)| {
            name.strip_prefix(symbol.remote.as_str())
                .and_then(|rest| rest.strip_prefix(REMOTE_SEPARATOR))
                == Some(symbol.name.as_str())
        })?;
        found.target.as_normal()
    }

    async fn named(&self, revision: &str) -> Result<Option<CommitId>, Error> {
        let whole = CommitId::try_from_hex(revision)
            .filter(|id| id.as_bytes().len() == self.repo.store().commit_id_length());
        if let Some(id) = whole {
            let known = self.repo.index().has_id(&id).await.map_err(unreadable)?;
            return Ok(known.then_some(id));
        }
        let bookmark = self.repo.view().get_local_bookmark(RefName::new(revision));
        let tag = self.repo.view().get_local_tag(RefName::new(revision));
        let named =
            bookmark.as_normal().or_else(|| tag.as_normal()).or_else(|| self.published(revision));
        match named {
            Some(id) => Ok(Some(id.clone())),
            None => self.id_starting_with(revision).await,
        }
    }

    fn working_copies_at(&self, id: &CommitId) -> Vec<String> {
        let names = self.repo.view().workspaces_for_wc_commit_id(id);
        names.iter().map(|name| name.as_str().to_owned()).collect()
    }

    async fn id_starting_with(&self, text: &str) -> Result<Option<CommitId>, Error> {
        if text.is_empty() {
            return Ok(None);
        }
        if let Some(prefix) = HexPrefix::try_from_hex(text) {
            let found =
                self.repo.index().resolve_commit_id_prefix(&prefix).await.map_err(unreadable)?;
            return Ok(match found {
                PrefixResolution::SingleMatch(id) => Some(id),
                PrefixResolution::NoMatch | PrefixResolution::AmbiguousMatch => None,
            });
        }
        let Some(prefix) = HexPrefix::try_from_reverse_hex(text) else {
            return Ok(None);
        };
        let found = self.repo.resolve_change_id_prefix(&prefix).await.map_err(unreadable)?;
        let PrefixResolution::SingleMatch(targets) = found else {
            return Ok(None);
        };
        let mut visible = targets.into_visible().into_iter().flatten();
        Ok(match (visible.next(), visible.next()) {
            (Some(id), None) => Some(id),
            _ => None,
        })
    }

    pub(crate) fn is_root(&self, id: &CommitId) -> bool {
        id == self.repo.store().root_commit_id()
    }

    fn described(&self, commit: &Commit) -> JujutsuRevision {
        let (summary, body) = match commit.description().split_once('\n') {
            Some((summary, body)) => (summary, body.trim()),
            None => (commit.description(), ""),
        };
        JujutsuRevision {
            commit: CommitNode {
                sha: commit.id().hex(),
                parents: commit
                    .parent_ids()
                    .iter()
                    .filter(|id| !self.is_root(id))
                    .map(|id| id.hex())
                    .collect(),
                author: signature(commit.author()),
                committer: signature(commit.committer()),
                summary: summary.to_owned(),
                body: (!body.is_empty()).then(|| body.to_owned()),
            },
            change_id: commit.change_id().to_string(),
            conflicted: commit.has_conflict(),
            workspaces: self.working_copies_at(commit.id()),
        }
    }
}

fn signature(signature: &JujutsuSignature) -> Signature {
    Signature {
        name: signature.name.clone(),
        email: signature.email.clone(),
        timestamp: signature.timestamp.timestamp.0.div_euclid(MILLIS_PER_SECOND),
        offset_minutes: signature.timestamp.tz_offset,
    }
}
