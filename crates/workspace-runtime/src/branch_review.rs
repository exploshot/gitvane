use std::sync::Arc;

use providers::contract::time::{Clock, SystemClock};
use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, TeamDocumentRejection};
use store::{SqlStore, fresh_team_document_peer, list_team_changes, merge_team_snapshot};
use team_docs::{
    NAME_SEPARATOR, ReviewState, ReviewThreadDocument, ReviewVerdict, Schema, TeamDocument, Threads,
};

use crate::repository_scope::RepositoryAdmission;
use crate::team_identity::device_identity;

const BRANCH_REF_PREFIX: &str = "refs/heads/";
const ANCHOR_SEPARATOR: char = ':';
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const BRANCH_TOO_LONG: &str = "branch name is too long";
const MAX_BRANCH_BYTES: usize = 128;
const EMPTY_PATH: &str = "review path must be set";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BranchReviewComment {
    pub id: String,
    pub author: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BranchReviewThread {
    pub id: String,
    pub anchor: String,
    pub resolved: bool,
    pub comments: Vec<BranchReviewComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BranchReviewVerdict {
    pub reviewer: String,
    pub verdict: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BranchReviewSnapshot {
    pub branch: String,
    pub head: String,
    pub threads: Vec<BranchReviewThread>,
    pub stale_threads: usize,
    pub verdicts: Vec<BranchReviewVerdict>,
}

pub struct BranchReview {
    store: SqlStore,
    root: String,
    path: String,
    branch: String,
}

pub(crate) fn scoped_document_name(prefix: &str, root: &str, scope: &str) -> String {
    let digits = git_engine::MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH - prefix.len() - 1;
    let digest = Sha256::new().chain_update(root).chain_update([0]).chain_update(scope).finalize();
    let mut name = format!("{prefix}{NAME_SEPARATOR}{digest:x}");
    name.truncate(prefix.len() + 1 + digits);
    name
}

fn scoped_name<S: Schema>(root: &str, branch: &str) -> String {
    scoped_document_name(S::KIND.document_prefix(), root, branch)
}

fn digest_id(parts: &[&str]) -> Result<String> {
    let stamp = SystemClock.unix_seconds()?.to_string();
    let mut hasher = Sha256::new();
    for part in parts.iter().copied().chain(std::iter::once(stamp.as_str())) {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

impl BranchReview {
    pub fn open(
        store: SqlStore,
        admission: &Arc<RepositoryAdmission>,
        branch: &str,
    ) -> Result<Self> {
        git_engine::validated_branch_name(branch)?;
        if branch.len() > MAX_BRANCH_BYTES {
            return Err(Error::Validation { reason: BRANCH_TOO_LONG.to_owned() });
        }
        let path = admission
            .canonical()
            .to_str()
            .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?
            .to_owned();
        let root = git_engine::first_parent_root(&path, &format!("{BRANCH_REF_PREFIX}{branch}"))?;
        Ok(Self { store, root, path, branch: branch.to_owned() })
    }

    pub fn head(&self) -> Result<String> {
        git_engine::resolve_revision(&self.path, &format!("{BRANCH_REF_PREFIX}{}", self.branch))
    }

    pub async fn snapshot(&self) -> Result<BranchReviewSnapshot> {
        let head = self.head()?;
        let mut threads = Vec::new();
        let mut stale_threads = 0;
        for thread in self.load::<Threads>()?.threads()? {
            let (bound, place) = thread
                .anchor
                .split_once(ANCHOR_SEPARATOR)
                .ok_or(Error::TeamDocument { reason: TeamDocumentRejection::MalformedRecord })?;
            if bound != head {
                stale_threads += 1;
                continue;
            }
            threads.push(BranchReviewThread {
                id: thread.id,
                anchor: place.to_owned(),
                resolved: thread.resolved,
                comments: thread
                    .comments
                    .into_iter()
                    .map(|comment| BranchReviewComment {
                        id: comment.id,
                        author: comment.author,
                        body: comment.body,
                    })
                    .collect(),
            });
        }
        let verdicts = self
            .load::<ReviewState>()?
            .verdicts(&head)?
            .into_iter()
            .map(|(reviewer, verdict)| BranchReviewVerdict { reviewer, verdict: verdict.as_str() })
            .collect();
        Ok(BranchReviewSnapshot {
            branch: self.branch.clone(),
            head,
            threads,
            stale_threads,
            verdicts,
        })
    }

    pub async fn open_thread(&self, path: &str, line: u64, body: &str) -> Result<String> {
        if path.is_empty() {
            return Err(Error::Validation { reason: EMPTY_PATH.to_owned() });
        }
        let head = self.head()?;
        let anchor = format!("{head}{ANCHOR_SEPARATOR}{path}{ANCHOR_SEPARATOR}{line}");
        let author = self.reviewer()?;
        let thread = digest_id(&[&head, &anchor, &author])?;
        let comment = digest_id(&[&thread, &author, body])?;
        let document = self.load::<Threads>()?;
        document.open_thread(&thread, &anchor)?;
        document.add_comment(&thread, &comment, &author, body)?;
        self.persist(&document)?;
        Ok(thread)
    }

    pub async fn reply(&self, thread: &str, body: &str) -> Result<String> {
        let author = self.reviewer()?;
        let comment = digest_id(&[thread, &author, body])?;
        let document = self.load::<Threads>()?;
        self.require_current_thread(&document, thread)?;
        document.add_comment(thread, &comment, &author, body)?;
        self.persist(&document)?;
        Ok(comment)
    }

    pub async fn set_resolved(&self, thread: &str, resolved: bool) -> Result<()> {
        let document = self.load::<Threads>()?;
        self.require_current_thread(&document, thread)?;
        document.set_resolved(thread, resolved)?;
        self.persist(&document)
    }

    pub async fn set_verdict(&self, verdict: ReviewVerdict) -> Result<()> {
        let head = self.head()?;
        let reviewer = self.reviewer()?;
        let document = self.load::<ReviewState>()?;
        document.set_verdict(&reviewer, &head, verdict)?;
        self.persist(&document)
    }

    fn require_current_thread(&self, document: &ReviewThreadDocument, thread: &str) -> Result<()> {
        let head = self.head()?;
        let current = document.threads()?.iter().any(|open| {
            open.id == thread
                && open.anchor.split_once(ANCHOR_SEPARATOR).is_some_and(|(bound, _)| bound == head)
        });
        if current {
            Ok(())
        } else {
            Err(Error::TeamDocument { reason: TeamDocumentRejection::MissingParent })
        }
    }

    fn reviewer(&self) -> Result<String> {
        Ok(device_identity(&self.store)?.device_id)
    }

    fn load<S: Schema>(&self) -> Result<TeamDocument<S>> {
        let name = scoped_name::<S>(&self.root, &self.branch);
        let document = TeamDocument::new(fresh_team_document_peer()?)?;
        for stored in list_team_changes(&self.store, &name)? {
            document.merge(&stored)?;
        }
        Ok(document)
    }

    fn persist<S: Schema>(&self, document: &TeamDocument<S>) -> Result<()> {
        let name = scoped_name::<S>(&self.root, &self.branch);
        merge_team_snapshot(&self.store, &name, |stored| {
            for update in stored {
                document.merge(update)?;
            }
            document.snapshot()
        })
    }
}
