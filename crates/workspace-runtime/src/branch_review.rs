use std::sync::Arc;

use providers::contract::time::{Clock, SystemClock};
use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use store::{SqlStore, list_team_changes, replace_team_snapshot};
use team_docs::{ReviewStateDocument, ReviewThreadDocument, ReviewVerdict};

use crate::repository_scope::RepositoryAdmission;
use crate::team_document_sync::repository_key;
use crate::team_identity::device_identity;

const THREADS_PREFIX: &str = "branch-review-threads";
const STATE_PREFIX: &str = "branch-review-state";
const BRANCH_REF_PREFIX: &str = "refs/heads/";
const ANCHOR_SEPARATOR: char = ':';
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const EMPTY_BRANCH: &str = "branch name must be set";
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
    pub verdicts: Vec<BranchReviewVerdict>,
}

pub struct BranchReview {
    store: SqlStore,
    repository: String,
    path: String,
    branch: String,
}

fn threads_name(branch: &str) -> String {
    format!("{THREADS_PREFIX}/{branch}")
}

fn state_name(branch: &str) -> String {
    format!("{STATE_PREFIX}/{branch}")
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
        if branch.is_empty() {
            return Err(Error::Validation { reason: EMPTY_BRANCH.to_owned() });
        }
        let path = admission
            .canonical()
            .to_str()
            .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?
            .to_owned();
        Ok(Self { store, repository: repository_key(admission)?, path, branch: branch.to_owned() })
    }

    pub fn head(&self) -> Result<String> {
        git_engine::resolve_revision(&self.path, &format!("{BRANCH_REF_PREFIX}{}", self.branch))
    }

    pub async fn snapshot(&self) -> Result<BranchReviewSnapshot> {
        let head = self.head()?;
        let threads = self.load_threads().await?.threads()?;
        let verdicts = self.load_state().await?.verdicts(&head)?;
        Ok(BranchReviewSnapshot {
            branch: self.branch.clone(),
            head,
            threads: threads
                .into_iter()
                .map(|thread| BranchReviewThread {
                    id: thread.id,
                    anchor: thread.anchor,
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
                })
                .collect(),
            verdicts: verdicts
                .into_iter()
                .map(|(reviewer, verdict)| BranchReviewVerdict {
                    reviewer,
                    verdict: verdict.as_str(),
                })
                .collect(),
        })
    }

    pub async fn open_thread(&self, path: &str, line: u64, body: &str) -> Result<String> {
        if path.is_empty() {
            return Err(Error::Validation { reason: EMPTY_PATH.to_owned() });
        }
        let head = self.head()?;
        let anchor = format!("{path}{ANCHOR_SEPARATOR}{line}");
        let author = self.reviewer()?;
        let thread = digest_id(&[&head, &anchor, &author])?;
        let comment = digest_id(&[&thread, &author, body])?;
        let document = self.load_threads().await?;
        document.open_thread(&thread, &anchor)?;
        document.add_comment(&thread, &comment, &author, body)?;
        self.persist_threads(&document)?;
        Ok(thread)
    }

    pub async fn reply(&self, thread: &str, body: &str) -> Result<String> {
        let author = self.reviewer()?;
        let comment = digest_id(&[thread, &author, body])?;
        let document = self.load_threads().await?;
        document.add_comment(thread, &comment, &author, body)?;
        self.persist_threads(&document)?;
        Ok(comment)
    }

    pub async fn set_resolved(&self, thread: &str, resolved: bool) -> Result<()> {
        let document = self.load_threads().await?;
        if !document.threads()?.iter().any(|open| open.id == thread) {
            return Err(Error::TeamDocument {
                reason: shared_errors::TeamDocumentRejection::MissingParent,
            });
        }
        document.set_resolved(thread, resolved)?;
        self.persist_threads(&document)
    }

    pub async fn set_verdict(&self, verdict: ReviewVerdict) -> Result<()> {
        let head = self.head()?;
        let reviewer = self.reviewer()?;
        let document = self.load_state().await?;
        document.set_verdict(&reviewer, &head, verdict)?;
        self.persist_state(&document)
    }

    fn reviewer(&self) -> Result<String> {
        Ok(device_identity(&self.store)?.device_id)
    }

    async fn load_threads(&self) -> Result<ReviewThreadDocument> {
        let name = threads_name(&self.branch);
        let peer = self.store.team_document_peer(self.repository.clone(), name.clone()).await?;
        let document = ReviewThreadDocument::new(peer)?;
        for stored in list_team_changes(&self.store, &name)? {
            document.merge(&stored)?;
        }
        Ok(document)
    }

    async fn load_state(&self) -> Result<ReviewStateDocument> {
        let name = state_name(&self.branch);
        let peer = self.store.team_document_peer(self.repository.clone(), name.clone()).await?;
        let document = ReviewStateDocument::new(peer)?;
        for stored in list_team_changes(&self.store, &name)? {
            document.merge(&stored)?;
        }
        Ok(document)
    }

    fn persist_threads(&self, document: &ReviewThreadDocument) -> Result<()> {
        let name = threads_name(&self.branch);
        for stored in list_team_changes(&self.store, &name)? {
            document.merge(&stored)?;
        }
        replace_team_snapshot(&self.store, &name, &document.snapshot()?)
    }

    fn persist_state(&self, document: &ReviewStateDocument) -> Result<()> {
        let name = state_name(&self.branch);
        for stored in list_team_changes(&self.store, &name)? {
            document.merge(&stored)?;
        }
        replace_team_snapshot(&self.store, &name, &document.snapshot()?)
    }
}
