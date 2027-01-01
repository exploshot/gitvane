use futures_util::StreamExt as _;
use jj_lib::backend::{CommitId, Signature as JujutsuSignature};
use jj_lib::commit::Commit;
use jj_lib::object_id::{HexPrefix, ObjectId as _, PrefixResolution};
use jj_lib::ref_name::RefName;
use jj_lib::repo::Repo as _;
use jj_lib::revset::ResolvedRevsetExpression;
use shared_errors::Error;
use shared_types::{CommitNode, Signature};

use crate::read::{contained, unreadable};
use crate::{Checkpoint, JujutsuRepository};

pub const WORKING_COPY_REVISION: &str = "@";
const HEAD_REVISION: &str = "HEAD";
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

    pub(crate) async fn commit(&self, id: &CommitId) -> Result<Commit, Error> {
        self.repo.store().get_commit_async(id).await.map_err(unreadable)
    }

    pub(crate) async fn resolve(&self, revision: &str) -> Result<Commit, Error> {
        if matches!(revision, WORKING_COPY_REVISION | HEAD_REVISION) {
            return self.working_copy_commit().await;
        }
        let bookmark = self.repo.view().get_local_bookmark(RefName::new(revision));
        let found = match bookmark.as_normal() {
            Some(id) => Some(id.clone()),
            None => self.id_starting_with(revision).await?,
        };
        match found {
            Some(id) if !self.is_root(&id) => self.commit(&id).await,
            _ => Err(Error::RevisionNotFound { revision: revision.to_owned() }),
        }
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

    fn is_root(&self, id: &CommitId) -> bool {
        id == self.repo.store().root_commit_id()
    }

    fn described(&self, commit: &Commit) -> JujutsuRevision {
        let (summary, body) = match commit.description().split_once('\n') {
            Some((summary, body)) => (summary, body.trim()),
            None => (commit.description(), ""),
        };
        let view = self.repo.view();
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
            workspaces: view
                .workspaces_for_wc_commit_id(commit.id())
                .iter()
                .map(|name| name.as_str().to_owned())
                .collect(),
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
