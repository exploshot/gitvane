use std::collections::BTreeSet;
use std::sync::Arc;

use crate::local_review_quality::timestamp;
use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{
    Error, LocalReviewRefusal, Result, ReviewAnchorRejection, TeamDocumentRejection,
};
use shared_types::{
    AnchorPathMapping, DiffFileStatus, DiffSide, LocalReviewAnchorOutcome, LocalReviewAuthor,
    RefKind, ReviewAnchor,
};
use store::{SqlStore, fresh_team_document_peer, list_team_changes, merge_team_snapshot};
use team_docs::{
    CommentMeta, KeyVault, NAME_SEPARATOR, ReviewState, ReviewThreadDocument, Schema, TeamDocument,
    ThreadAnchor, Threads,
};

pub use team_docs::ReviewVerdict;

use crate::repository_scope::RepositoryAdmission;
use crate::team_identity::device_identity;

const BRANCH_REF_PREFIX: &str = "refs/heads/";
const LOCAL_PULL_REQUEST_SCOPE_PREFIX: &str = "local-pull-request:";
const LINE_OUT_OF_RANGE: &str = "review line is out of range";
const PLACE_SEPARATOR: char = ':';
const UNANCHORED_HASH: &str = "";
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const BRANCH_TOO_LONG: &str = "branch name is too long";
const MAX_BRANCH_BYTES: usize = 128;
const EMPTY_PATH: &str = "review path must be set";
const ORPHANED_AT_HEAD: &str = "anchor could not be reconciled at the current head";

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
    pub verdict: ReviewVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BranchReviewSnapshot {
    pub branch: String,
    pub head: String,
    pub threads: Vec<BranchReviewThread>,
    pub reanchored_threads: usize,
    pub outdated_threads: usize,
    pub stale_threads: usize,
    pub verdicts: Vec<BranchReviewVerdict>,
}

pub struct BranchReview {
    store: Arc<SqlStore>,
    vault: Arc<dyn KeyVault + Send + Sync>,
    root: String,
    path: String,
    branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewScope {
    Branch { root: String, branch: String },
    LocalPullRequest { root: String, id: String },
}

impl ReviewScope {
    fn key(&self) -> (&str, String) {
        match self {
            Self::Branch { root, branch } => (root, branch.clone()),
            Self::LocalPullRequest { root, id } => {
                (root, format!("{LOCAL_PULL_REQUEST_SCOPE_PREFIX}{id}"))
            }
        }
    }
}

fn scoped_name<S: Schema>(scope: &ReviewScope) -> String {
    let (root, key) = scope.key();
    scoped_document_name(S::KIND.document_prefix(), root, &key)
}

fn review_root(store: &SqlStore, path: &str, branch: &str) -> Result<String> {
    store::branch_review_root(store, path, branch, || {
        git_engine::first_parent_root(path, &format!("{BRANCH_REF_PREFIX}{branch}"))
    })
}

fn names_review_document(scope: &ReviewScope, document: &str) -> bool {
    scoped_name::<Threads>(scope) == document || scoped_name::<ReviewState>(scope) == document
}

pub(crate) fn is_scoped_name(prefix: &str, document: &str) -> bool {
    document.len() == scoped_document_name(prefix, "", "").len()
        && document
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix(NAME_SEPARATOR))
            .is_some_and(|digest| digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

pub(crate) fn repository_reviews_document(
    store: &SqlStore,
    path: &str,
    document: &str,
) -> Result<bool> {
    let stored = store::branch_review_roots(store, path)?;
    let names = |root: &str, branch: &str| {
        let scope = ReviewScope::Branch { root: root.to_owned(), branch: branch.to_owned() };
        names_review_document(&scope, document)
    };
    if stored.iter().any(|(branch, root)| names(root, branch)) {
        return Ok(true);
    }
    let mut branches = git_engine::list_branch_refs(path)?;
    branches.retain(|branch| branch.kind == RefKind::LocalBranch);
    let mut roots: BTreeSet<String> = stored.into_iter().map(|(_, root)| root).collect();
    if let Some(current) = branches.iter().find(|branch| branch.is_head).or(branches.first()) {
        roots.insert(git_engine::first_parent_root(path, &current.full_name)?);
    }
    let pull_requests = match git_engine::list_local_pull_requests(path)? {
        git_engine::ListLocalPullRequestsOutcome::Listed(pull_requests) => pull_requests,
        git_engine::ListLocalPullRequestsOutcome::Refused(reason) => {
            return Err(Error::LocalReviewRefused { reason: LocalReviewRefusal::from(&reason) });
        }
    };
    Ok(roots.iter().any(|root| {
        branches.iter().any(|branch| names(root, &branch.name))
            || pull_requests.iter().any(|pull_request| {
                let id = pull_request.id.as_str().to_owned();
                let scope = ReviewScope::LocalPullRequest { root: root.clone(), id };
                names_review_document(&scope, document)
            })
    }))
}

pub(crate) fn scoped_document_name(prefix: &str, root: &str, scope: &str) -> String {
    let digest = Sha256::new().chain_update(root).chain_update([0]).chain_update(scope).finalize();
    let mut name = format!("{prefix}{NAME_SEPARATOR}{digest:x}");
    name.truncate(git_engine::MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH);
    name
}

pub(crate) fn load_scoped<S: Schema>(
    store: &SqlStore,
    scope: &ReviewScope,
) -> Result<TeamDocument<S>> {
    let name = scoped_name::<S>(scope);
    let document = TeamDocument::new(fresh_team_document_peer()?)?;
    for stored in list_team_changes(store, &name)? {
        document.merge(&stored)?;
    }
    Ok(document)
}

pub(crate) fn persist_scoped<S: Schema>(
    store: &SqlStore,
    scope: &ReviewScope,
    document: &TeamDocument<S>,
) -> Result<()> {
    let name = scoped_name::<S>(scope);
    merge_team_snapshot(store, &name, |stored| {
        for update in stored {
            document.merge(update)?;
        }
        document.snapshot()
    })
}

fn human_meta() -> Result<CommentMeta> {
    Ok(CommentMeta { created_at: timestamp()?, kind: LocalReviewAuthor::Human })
}

fn place_of(anchor: &ReviewAnchor) -> String {
    format!("{}{PLACE_SEPARATOR}{}", anchor.file_path, anchor.line_start)
}

fn readable_text(
    reader: &git_engine::RevisionBlobReader<'_>,
    path: &str,
) -> Result<Option<String>> {
    match reader.read_blob_text(path) {
        Err(Error::Validation { .. }) => Ok(None),
        other => other,
    }
}

fn outdated_on_rejection<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Err(Error::ReviewAnchor {
            reason:
                ReviewAnchorRejection::RevisionTooLarge
                | ReviewAnchorRejection::LineRangeOutsideRevision,
        }) => Ok(None),
        other => other.map(Some),
    }
}

fn renamed_path(repository: &str, bound: &str, head: &str, path: &str) -> Result<Option<Vec<u8>>> {
    let inventory = match git_engine::ReviewDiffFileEvidence::exact_tree_to_tree_review_inventory(
        repository, bound, head,
    ) {
        Err(Error::ReviewDiffInventoryBudget { .. }) => return Ok(None),
        other => other?,
    };
    Ok(inventory
        .into_iter()
        .find(|file| {
            file.status == DiffFileStatus::Renamed
                && file.old_path.as_deref() == Some(path.as_bytes())
        })
        .and_then(|file| file.new_path))
}

fn orphaned_at(stored: &ReviewAnchor, head: &str) -> ThreadAnchor {
    ThreadAnchor {
        anchor: ReviewAnchor { head_oid: head.to_owned(), ..stored.clone() },
        outcome: LocalReviewAnchorOutcome::Orphaned { reason: ORPHANED_AT_HEAD.to_owned() },
    }
}

fn commit_time_of(
    source: &git_engine::RevisionBlobSource,
    commit_oid: &str,
) -> Result<Option<i64>> {
    match source.commit_time(commit_oid) {
        Err(Error::RevisionInvalid { .. }) => Ok(None),
        other => other,
    }
}

fn digest_id(parts: &[&str]) -> Result<String> {
    let stamp = timestamp()?.to_string();
    let mut hasher = Sha256::new();
    for part in parts.iter().copied().chain(std::iter::once(stamp.as_str())) {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

impl BranchReview {
    pub fn open(
        store: Arc<SqlStore>,
        vault: Arc<dyn KeyVault + Send + Sync>,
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
        let root = review_root(&store, &path, branch)?;
        Ok(Self { store, vault, root, path, branch: branch.to_owned() })
    }

    pub fn head(&self) -> Result<String> {
        git_engine::resolve_revision(&self.path, &format!("{BRANCH_REF_PREFIX}{}", self.branch))
    }

    pub async fn snapshot(&self) -> Result<BranchReviewSnapshot> {
        let head = self.head()?;
        let mut threads = Vec::new();
        let mut reanchored_threads = 0;
        let mut outdated_threads = 0;
        let mut stale_threads = 0;
        let mut changed = false;
        let document = self.load::<Threads>()?;
        let source = git_engine::RevisionBlobSource::open(&self.path)?;
        let head_reader = source.revision(&head)?;
        for thread in document.threads()? {
            let place = match thread.anchors.iter().find(|stored| stored.anchor.head_oid == head) {
                Some(current)
                    if matches!(current.outcome, LocalReviewAnchorOutcome::Orphaned { .. }) =>
                {
                    outdated_threads += 1;
                    continue;
                }
                Some(current) => place_of(&current.anchor),
                None => {
                    let Some(stored) = self.newest_available(&source, &thread.anchors)? else {
                        stale_threads += 1;
                        continue;
                    };
                    let bound = stored.anchor.head_oid.as_str();
                    let recorded = match self.reconcile(&source, &head_reader, &head, stored)? {
                        Some(moved) => {
                            reanchored_threads += 1;
                            moved
                        }
                        None => {
                            outdated_threads += 1;
                            orphaned_at(&stored.anchor, &head)
                        }
                    };
                    document.add_thread_anchor(&thread.id, &recorded)?;
                    self.prune_superseded(&source, &document, &thread.id, &head, bound)?;
                    changed = true;
                    if matches!(recorded.outcome, LocalReviewAnchorOutcome::Orphaned { .. }) {
                        continue;
                    }
                    place_of(&recorded.anchor)
                }
            };
            threads.push(BranchReviewThread {
                id: thread.id,
                anchor: place,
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
        if changed {
            self.persist(&document)?;
        }
        let verdicts = self
            .load::<ReviewState>()?
            .verdicts(&head)?
            .into_iter()
            .map(|(reviewer, verdict)| BranchReviewVerdict { reviewer, verdict })
            .collect();
        Ok(BranchReviewSnapshot {
            branch: self.branch.clone(),
            head,
            threads,
            reanchored_threads,
            outdated_threads,
            stale_threads,
            verdicts,
        })
    }

    fn newest_available<'a>(
        &self,
        source: &git_engine::RevisionBlobSource,
        anchors: &'a [ThreadAnchor],
    ) -> Result<Option<&'a ThreadAnchor>> {
        let mut available = Vec::new();
        for stored in anchors {
            if let Some(time) = commit_time_of(source, &stored.anchor.head_oid)? {
                available.push((stored, time));
            }
        }
        let live = |stored: &ThreadAnchor| {
            !matches!(stored.outcome, LocalReviewAnchorOutcome::Orphaned { .. })
        };
        if available.iter().any(|(stored, _)| live(stored)) {
            available.retain(|(stored, _)| live(stored));
        }
        let mut maximal = Vec::new();
        for (stored, time) in &available {
            let mut superseded = false;
            for (other, _) in &available {
                if other.anchor.head_oid != stored.anchor.head_oid
                    && source.is_ancestor(&stored.anchor.head_oid, &other.anchor.head_oid)?
                {
                    superseded = true;
                    break;
                }
            }
            if !superseded {
                maximal.push((*stored, *time));
            }
        }
        Ok(maximal
            .into_iter()
            .max_by(|(left, left_time), (right, right_time)| {
                left_time
                    .cmp(right_time)
                    .then_with(|| left.anchor.head_oid.cmp(&right.anchor.head_oid))
            })
            .map(|(stored, _)| stored))
    }

    fn prune_superseded(
        &self,
        source: &git_engine::RevisionBlobSource,
        document: &TeamDocument<Threads>,
        thread: &str,
        head: &str,
        bound: &str,
    ) -> Result<()> {
        let bound_time = commit_time_of(source, bound)?;
        document.prune_thread_anchors(thread, |anchor_head| {
            if anchor_head == head || anchor_head == bound {
                return Ok(false);
            }
            let Some(time) = commit_time_of(source, anchor_head)? else {
                return Ok(false);
            };
            Ok(bound_time.is_some_and(|floor| time < floor)
                || source.is_ancestor(anchor_head, head)?)
        })?;
        Ok(())
    }

    fn reconcile(
        &self,
        source: &git_engine::RevisionBlobSource,
        head_reader: &git_engine::RevisionBlobReader<'_>,
        head: &str,
        stored: &ThreadAnchor,
    ) -> Result<Option<ThreadAnchor>> {
        let bound = stored.anchor.head_oid.as_str();
        let path = stored.anchor.file_path.as_str();
        if stored.anchor.side != DiffSide::New
            || matches!(stored.outcome, LocalReviewAnchorOutcome::Orphaned { .. })
        {
            return Ok(None);
        }
        let Some(text) = readable_text(&source.revision(bound)?, path)? else {
            return Ok(None);
        };
        let Some(previous) = outdated_on_rejection(git_engine::RevisionText::from_text(&text))?
        else {
            return Ok(None);
        };
        let Some(anchor) = outdated_on_rejection(git_engine::build_anchor(
            &git_engine::AnchorRequest {
                file_path: path,
                side: DiffSide::New,
                line_start: stored.anchor.line_start,
                line_end: stored.anchor.line_end,
                base_oid: bound,
                head_oid: bound,
            },
            &previous,
        ))?
        else {
            return Ok(None);
        };
        let (renames, next_text) = match readable_text(head_reader, path)? {
            Some(text) => (Vec::new(), Some(text)),
            None if head_reader.path_entry_exists(path)? => return Ok(None),
            None => match renamed_path(&self.path, bound, head, path)? {
                Some(next_bytes) => {
                    let Ok(next_path) = String::from_utf8(next_bytes) else {
                        return Ok(None);
                    };
                    let text = readable_text(head_reader, &next_path)?;
                    let mapping = AnchorPathMapping { previous_path: path.to_owned(), next_path };
                    (vec![mapping], text)
                }
                None => (Vec::new(), None),
            },
        };
        let next = match next_text
            .map(|text| outdated_on_rejection(git_engine::RevisionText::from_text(&text)))
            .transpose()?
        {
            Some(None) => return Ok(None),
            other => other.flatten(),
        };
        let transition = shared_types::HeadTransition {
            previous_base_oid: bound.to_owned(),
            previous_head_oid: bound.to_owned(),
            next_base_oid: head.to_owned(),
            next_head_oid: head.to_owned(),
            renames,
        };
        let Some(resolution) = outdated_on_rejection(git_engine::reconcile_anchor(
            &git_engine::AnchorReconciliationRequest {
                anchor: &anchor,
                transition: &transition,
                previous: &previous,
                next: next.as_ref(),
            },
        ))?
        else {
            return Ok(None);
        };
        Ok(match resolution {
            shared_types::AnchorResolution::Exact { anchor } => Some(ThreadAnchor::kept(anchor)),
            shared_types::AnchorResolution::Relocated { anchor, .. } => Some(ThreadAnchor {
                anchor,
                outcome: LocalReviewAnchorOutcome::Moved { previous: stored.anchor.clone() },
            }),
            shared_types::AnchorResolution::Orphaned { .. } => None,
        })
    }

    pub async fn open_thread(&self, path: &str, line: u64, body: &str) -> Result<String> {
        if path.is_empty() {
            return Err(Error::Validation { reason: EMPTY_PATH.to_owned() });
        }
        let head = self.head()?;
        let line = u32::try_from(line)
            .map_err(|_| Error::Validation { reason: LINE_OUT_OF_RANGE.to_owned() })?;
        let anchor = ThreadAnchor::kept(ReviewAnchor {
            file_path: path.to_owned(),
            side: DiffSide::New,
            line_start: line,
            line_end: line,
            base_oid: head.clone(),
            head_oid: head.clone(),
            context_hash: UNANCHORED_HASH.to_owned(),
            target_hash: UNANCHORED_HASH.to_owned(),
        });
        let author = self.reviewer()?;
        let thread = digest_id(&[&head, path, &line.to_string(), &author])?;
        let comment = digest_id(&[&thread, &author, body])?;
        let document = self.load::<Threads>()?;
        document.open_thread(&thread, &anchor)?;
        document.add_comment(&thread, &comment, &author, body, &human_meta()?)?;
        self.persist(&document)?;
        Ok(thread)
    }

    pub async fn reply(&self, thread: &str, body: &str) -> Result<String> {
        let author = self.reviewer()?;
        let comment = digest_id(&[thread, &author, body])?;
        let document = self.load::<Threads>()?;
        self.require_current_thread(&document, thread)?;
        document.add_comment(thread, &comment, &author, body, &human_meta()?)?;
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
        let threads = document.threads()?;
        let placed = threads
            .iter()
            .filter(|open| open.id == thread)
            .flat_map(|open| open.anchors.iter())
            .find(|anchor| anchor.anchor.head_oid == head);
        match placed {
            Some(anchor) if matches!(anchor.outcome, LocalReviewAnchorOutcome::Orphaned { .. }) => {
                Err(Error::LocalReviewRefused { reason: LocalReviewRefusal::ThreadOrphaned })
            }
            Some(_) => Ok(()),
            None => Err(team_docs::rejected(TeamDocumentRejection::MissingParent)),
        }
    }

    fn reviewer(&self) -> Result<String> {
        Ok(device_identity(self.vault.as_ref())?.device_id)
    }

    fn scope(&self) -> ReviewScope {
        ReviewScope::Branch { root: self.root.clone(), branch: self.branch.clone() }
    }

    fn load<S: Schema>(&self) -> Result<TeamDocument<S>> {
        load_scoped(&self.store, &self.scope())
    }

    fn persist<S: Schema>(&self, document: &TeamDocument<S>) -> Result<()> {
        persist_scoped(&self.store, &self.scope(), document)
    }
}
