use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::{
    DiffSide, LocalReviewAnchorOutcome, LocalReviewAuthor, ReviewAnchor, UNREADABLE_PLACE,
};

use crate::document::{
    ContainerShape, Records, Schema, TeamDocument, TeamDocumentKind, join, require_identifier,
    require_text, split,
};
use crate::rejected;

const THREADS: &str = "threads";
const COMMENTS: &str = "comments";
const COMMENT_META: &str = "comment_meta";
const RESOLVED: &str = "resolved";
const STRUCTURED_ANCHOR_OPEN: char = '{';
const FLAT_ANCHOR_SEPARATOR: char = ':';
const THREADS_SCHEMA_VERSION: u32 = 2;
const LEGACY_LINE_OUT_OF_RANGE: &str = "legacy anchor line is out of range";
pub const MAX_REVIEW_THREADS: usize = 64;
pub const MAX_COMMENTS_PER_THREAD: usize = 32;
const MAX_TOTAL_COMMENTS: usize = MAX_REVIEW_THREADS * MAX_COMMENTS_PER_THREAD;
pub const MAX_COMMENT_BODY_BYTES: usize = 2 * 1024;

pub struct Threads;

impl Schema for Threads {
    const KIND: TeamDocumentKind = TeamDocumentKind::Threads;
    const VERSION: u32 = THREADS_SCHEMA_VERSION;
    const CONTAINERS: &'static [ContainerShape] = &[
        ContainerShape { name: THREADS, parts: 2, position_last: false, allowed_last: &[] },
        ContainerShape { name: COMMENTS, parts: 4, position_last: false, allowed_last: &[] },
        ContainerShape { name: COMMENT_META, parts: 3, position_last: false, allowed_last: &[] },
        ContainerShape { name: RESOLVED, parts: 1, position_last: false, allowed_last: &[] },
    ];

    fn verify_content(records: &Records) -> Result<()> {
        require_total_comment_capacity([
            records.keys(COMMENTS).len(),
            records.keys(COMMENT_META).len(),
            records.keys(RESOLVED).len(),
        ])?;
        Self::verify_stored_content(records)
    }

    fn verify_stored_content(records: &Records) -> Result<()> {
        let mut thread_ids: Vec<&str> = Vec::new();
        for key in records.keys(THREADS) {
            let [id, _] = split::<2>(key)?;
            if thread_ids.last() != Some(&id) {
                thread_ids.push(id);
            }
        }
        require_thread_capacity(thread_ids.len().saturating_sub(1))?;
        let mut per_thread: Vec<(&str, usize)> = Vec::new();
        for key in records.keys(COMMENTS) {
            let [thread, _, _, body] = split::<4>(key)?;
            require_body(body)?;
            match per_thread.last_mut().filter(|(id, _)| *id == thread) {
                Some((_, count)) => *count += 1,
                None => per_thread.push((thread, 1)),
            }
        }
        for (_, count) in per_thread {
            require_comment_capacity(count.saturating_sub(1))?;
        }
        Ok(())
    }
}

pub type ReviewThreadDocument = TeamDocument<Threads>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadAnchor {
    pub anchor: ReviewAnchor,
    pub outcome: LocalReviewAnchorOutcome,
}

impl ThreadAnchor {
    pub fn kept(anchor: ReviewAnchor) -> Self {
        Self { anchor, outcome: LocalReviewAnchorOutcome::Kept }
    }

    fn unreadable() -> Self {
        let anchor = ReviewAnchor {
            file_path: String::new(),
            side: DiffSide::New,
            line_start: 0,
            line_end: 0,
            base_oid: String::new(),
            head_oid: String::new(),
            context_hash: String::new(),
            target_hash: String::new(),
        };
        let reason = UNREADABLE_PLACE.to_owned();
        Self { anchor, outcome: LocalReviewAnchorOutcome::Orphaned { reason } }
    }

    pub fn is_unreadable(&self) -> bool {
        *self == Self::unreadable()
    }

    pub fn encode(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|_| rejected(TeamDocumentRejection::Encode))
    }

    pub fn parse(text: &str) -> Result<Self> {
        if text.starts_with(STRUCTURED_ANCHOR_OPEN) {
            serde_json::from_str(text).map_err(|_| rejected(TeamDocumentRejection::MalformedRecord))
        } else {
            Self::parse_flat(text)
        }
    }

    fn parse_flat(text: &str) -> Result<Self> {
        let malformed = || rejected(TeamDocumentRejection::MalformedRecord);
        let (head, place) = text.split_once(FLAT_ANCHOR_SEPARATOR).ok_or_else(malformed)?;
        let (path, line) = place.rsplit_once(FLAT_ANCHOR_SEPARATOR).ok_or_else(malformed)?;
        let line: u64 = line.parse().map_err(|_| malformed())?;
        let (line, outcome) = match u32::try_from(line) {
            Ok(line) => (line, LocalReviewAnchorOutcome::Kept),
            Err(_) => (
                0,
                LocalReviewAnchorOutcome::Orphaned { reason: LEGACY_LINE_OUT_OF_RANGE.to_owned() },
            ),
        };
        Ok(Self {
            outcome,
            anchor: ReviewAnchor {
                file_path: path.to_owned(),
                side: DiffSide::New,
                line_start: line,
                line_end: line,
                base_oid: head.to_owned(),
                head_oid: head.to_owned(),
                context_hash: String::new(),
                target_hash: String::new(),
            },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommentMeta {
    pub created_at: i64,
    pub kind: LocalReviewAuthor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThreadComment {
    pub id: String,
    pub author: String,
    pub body: String,
    pub meta: Option<CommentMeta>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThread {
    pub id: String,
    pub anchors: Vec<ThreadAnchor>,
    pub resolved: bool,
    pub comments: Vec<ReviewThreadComment>,
}

fn require_thread_capacity(existing: usize) -> Result<()> {
    if existing >= MAX_REVIEW_THREADS {
        return Err(rejected(TeamDocumentRejection::ThreadLimit));
    }
    Ok(())
}

fn require_comment_capacity(existing: usize) -> Result<()> {
    if existing >= MAX_COMMENTS_PER_THREAD {
        return Err(rejected(TeamDocumentRejection::CommentLimit));
    }
    Ok(())
}

fn require_total_comment_capacity(counts: [usize; 3]) -> Result<()> {
    if counts.into_iter().any(|count| count > MAX_TOTAL_COMMENTS) {
        return Err(rejected(TeamDocumentRejection::CommentLimit));
    }
    Ok(())
}

fn require_body(body: &str) -> Result<()> {
    require_text(body)?;
    if body.len() > MAX_COMMENT_BODY_BYTES {
        return Err(rejected(TeamDocumentRejection::BodyTooLarge));
    }
    Ok(())
}

impl ReviewThreadDocument {
    pub fn open_thread(&self, thread: &str, anchor: &ThreadAnchor) -> Result<()> {
        self.require_new_thread(thread)?;
        self.add_thread_anchor(thread, anchor)
    }

    fn require_new_thread(&self, thread: &str) -> Result<()> {
        require_identifier(thread)?;
        let open = self.threads()?;
        if open.iter().any(|existing| existing.id == thread) {
            return Err(rejected(TeamDocumentRejection::DuplicateThread));
        }
        require_thread_capacity(open.len())
    }

    pub fn add_comment(
        &self,
        thread: &str,
        comment: &str,
        author: &str,
        body: &str,
        meta: &CommentMeta,
    ) -> Result<()> {
        require_identifier(comment)?;
        require_identifier(author)?;
        require_body(body)?;
        let open = self.threads()?;
        let Some(found) = open.iter().find(|open| open.id == thread) else {
            return Err(rejected(TeamDocumentRejection::MissingParent));
        };
        if found.comments.iter().any(|existing| existing.id == comment) {
            return Err(rejected(TeamDocumentRejection::DuplicateComment));
        }
        require_comment_capacity(found.comments.len())?;
        self.require_comment_growth(1, 0)?;
        self.write_comment(thread, comment, author, body, meta)?;
        self.commit();
        Ok(())
    }

    pub fn import_thread(&self, thread: &ReviewThread) -> Result<()> {
        self.require_new_thread(&thread.id)?;
        if thread.anchors.is_empty() {
            return Err(rejected(TeamDocumentRejection::MalformedRecord));
        }
        if thread.comments.len() > MAX_COMMENTS_PER_THREAD {
            return Err(rejected(TeamDocumentRejection::CommentLimit));
        }
        self.require_comment_growth(thread.comments.len(), usize::from(thread.resolved))?;
        let mut written = Vec::with_capacity(thread.comments.len());
        for comment in &thread.comments {
            require_identifier(&comment.id)?;
            require_identifier(&comment.author)?;
            require_body(&comment.body)?;
            let meta = comment
                .meta
                .as_ref()
                .ok_or_else(|| rejected(TeamDocumentRejection::MalformedRecord))?;
            written.push((comment, meta));
        }
        let anchors =
            thread.anchors.iter().map(|anchor| anchor.encode()).collect::<Result<Vec<_>>>()?;
        for anchor in &anchors {
            self.put(THREADS, &join(&[&thread.id, anchor]))?;
        }
        for (comment, meta) in written {
            self.write_comment(&thread.id, &comment.id, &comment.author, &comment.body, meta)?;
        }
        if thread.resolved {
            self.put(RESOLVED, &thread.id)?;
        }
        self.commit();
        Ok(())
    }

    fn require_comment_growth(&self, comments: usize, resolved: usize) -> Result<()> {
        require_total_comment_capacity([
            self.keys(COMMENTS).len().saturating_add(comments),
            self.keys(COMMENT_META).len().saturating_add(comments),
            self.keys(RESOLVED).len().saturating_add(resolved),
        ])
    }

    fn write_comment(
        &self,
        thread: &str,
        comment: &str,
        author: &str,
        body: &str,
        meta: &CommentMeta,
    ) -> Result<()> {
        let encoded =
            serde_json::to_string(meta).map_err(|_| rejected(TeamDocumentRejection::Encode))?;
        self.put(COMMENTS, &join(&[thread, comment, author, body]))?;
        self.put(COMMENT_META, &join(&[thread, comment, &encoded]))
    }

    pub fn set_resolved(&self, thread: &str, resolved: bool) -> Result<()> {
        require_identifier(thread)?;
        if resolved {
            self.require_comment_growth(
                0,
                usize::from(!self.keys(RESOLVED).iter().any(|id| id == thread)),
            )?;
            self.put(RESOLVED, thread)?;
        } else {
            self.remove(RESOLVED, thread)?;
        }
        self.commit();
        Ok(())
    }

    pub fn add_thread_anchor(&self, thread: &str, anchor: &ThreadAnchor) -> Result<()> {
        require_identifier(thread)?;
        self.put(THREADS, &join(&[thread, &anchor.encode()?]))?;
        self.commit();
        Ok(())
    }

    pub fn prune_thread_anchors(
        &self,
        thread: &str,
        mut prunable: impl FnMut(&str) -> Result<bool>,
    ) -> Result<usize> {
        require_identifier(thread)?;
        let mut doomed = Vec::new();
        for key in self.keys(THREADS) {
            let [id, encoded] = split::<2>(&key)?;
            if id != thread {
                continue;
            }
            if let Some(stored) = readable_anchor(encoded)?
                && prunable(&stored.anchor.head_oid)?
            {
                doomed.push(key);
            }
        }
        for key in &doomed {
            self.remove(THREADS, key)?;
        }
        if !doomed.is_empty() {
            self.commit();
        }
        Ok(doomed.len())
    }

    pub fn threads(&self) -> Result<Vec<ReviewThread>> {
        let resolved = self.keys(RESOLVED);
        let comment_keys = self.keys(COMMENTS);
        let comments =
            comment_keys.iter().map(|key| split::<4>(key)).collect::<Result<Vec<_>>>()?;
        let meta_keys = self.keys(COMMENT_META);
        let metas = meta_keys.iter().map(|key| split::<3>(key)).collect::<Result<Vec<_>>>()?;
        let mut threads: Vec<ReviewThread> = Vec::new();
        for key in self.keys(THREADS) {
            let [id, encoded] = split::<2>(&key)?;
            let anchor = readable_anchor(encoded)?;
            if let Some(thread) = threads.last_mut().filter(|thread| thread.id == id) {
                thread.anchors.extend(anchor);
                continue;
            }
            let mut thread_comments = comments
                .iter()
                .filter(|[thread, _, _, _]| *thread == id)
                .map(|[_, comment, author, body]| {
                    let meta = metas
                        .iter()
                        .find(|[thread, found, _]| *thread == id && found == comment)
                        .map(|[_, _, encoded]| {
                            serde_json::from_str::<CommentMeta>(encoded)
                                .map_err(|_| rejected(TeamDocumentRejection::MalformedRecord))
                        })
                        .transpose()?;
                    Ok(ReviewThreadComment {
                        id: (*comment).to_owned(),
                        author: (*author).to_owned(),
                        body: (*body).to_owned(),
                        meta,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            thread_comments
                .sort_by_key(|comment| comment.meta.as_ref().map(|meta| meta.created_at));
            threads.push(ReviewThread {
                id: id.to_owned(),
                anchors: anchor.into_iter().collect(),
                resolved: resolved.binary_search_by(|found| found.as_str().cmp(id)).is_ok(),
                comments: thread_comments,
            });
        }
        for thread in threads.iter_mut().filter(|thread| thread.anchors.is_empty()) {
            thread.anchors.push(ThreadAnchor::unreadable());
        }
        Ok(threads)
    }
}

fn readable_anchor(encoded: &str) -> Result<Option<ThreadAnchor>> {
    match ThreadAnchor::parse(encoded) {
        Ok(anchor) => Ok(Some(anchor)),
        Err(Error::TeamDocument { reason: TeamDocumentRejection::MalformedRecord }) => Ok(None),
        Err(error) => Err(error),
    }
}
