use shared_errors::{Result, TeamDocumentRejection};

use crate::document::{
    ContainerShape, Schema, TeamDocument, TeamDocumentKind, join, require_identifier, require_text,
    split,
};
use crate::rejected;

const THREADS: &str = "threads";
const COMMENTS: &str = "comments";
const RESOLVED: &str = "resolved";
const OUTDATED: &str = "outdated";

pub struct Threads;

impl Schema for Threads {
    const KIND: TeamDocumentKind = TeamDocumentKind::Threads;
    const CONTAINERS: &'static [ContainerShape] = &[
        ContainerShape { name: THREADS, parts: 2, position_last: false, allowed_last: &[] },
        ContainerShape { name: COMMENTS, parts: 4, position_last: false, allowed_last: &[] },
        ContainerShape { name: RESOLVED, parts: 1, position_last: false, allowed_last: &[] },
        ContainerShape { name: OUTDATED, parts: 1, position_last: false, allowed_last: &[] },
    ];
}

pub type ReviewThreadDocument = TeamDocument<Threads>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThreadComment {
    pub id: String,
    pub author: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThread {
    pub id: String,
    pub anchor: String,
    pub resolved: bool,
    pub outdated: bool,
    pub comments: Vec<ReviewThreadComment>,
}

impl ReviewThreadDocument {
    pub fn open_thread(&self, thread: &str, anchor: &str) -> Result<()> {
        require_identifier(thread)?;
        require_text(anchor)?;
        self.put(THREADS, &join(&[thread, anchor]))?;
        self.commit();
        Ok(())
    }

    pub fn add_comment(&self, thread: &str, comment: &str, author: &str, body: &str) -> Result<()> {
        require_identifier(comment)?;
        require_identifier(author)?;
        require_text(body)?;
        if !self.threads()?.iter().any(|open| open.id == thread) {
            return Err(rejected(TeamDocumentRejection::MissingParent));
        }
        self.put(COMMENTS, &join(&[thread, comment, author, body]))?;
        self.commit();
        Ok(())
    }

    pub fn set_resolved(&self, thread: &str, resolved: bool) -> Result<()> {
        require_identifier(thread)?;
        if resolved {
            self.put(RESOLVED, thread)?;
        } else {
            self.remove(RESOLVED, thread)?;
        }
        self.commit();
        Ok(())
    }

    pub fn reanchor_thread(&self, thread: &str, previous: &str, next: &str) -> Result<()> {
        require_identifier(thread)?;
        require_text(next)?;
        self.remove(THREADS, &join(&[thread, previous]))?;
        self.put(THREADS, &join(&[thread, next]))?;
        self.commit();
        Ok(())
    }

    pub fn mark_outdated(&self, thread: &str) -> Result<()> {
        require_identifier(thread)?;
        if !self.threads()?.iter().any(|open| open.id == thread) {
            return Err(rejected(TeamDocumentRejection::MissingParent));
        }
        self.put(OUTDATED, thread)?;
        self.commit();
        Ok(())
    }

    pub fn threads(&self) -> Result<Vec<ReviewThread>> {
        let resolved = self.keys(RESOLVED);
        let outdated = self.keys(OUTDATED);
        let comment_keys = self.keys(COMMENTS);
        let comments =
            comment_keys.iter().map(|key| split::<4>(key)).collect::<Result<Vec<_>>>()?;
        let mut threads: Vec<ReviewThread> = Vec::new();
        for key in self.keys(THREADS) {
            let [id, anchor] = split::<2>(&key)?;
            if threads.last().is_some_and(|thread| thread.id == id) {
                continue;
            }
            threads.push(ReviewThread {
                id: id.to_owned(),
                anchor: anchor.to_owned(),
                resolved: resolved.binary_search_by(|found| found.as_str().cmp(id)).is_ok(),
                outdated: outdated.binary_search_by(|found| found.as_str().cmp(id)).is_ok(),
                comments: comments
                    .iter()
                    .filter(|[thread, _, _, _]| *thread == id)
                    .map(|[_, comment, author, body]| ReviewThreadComment {
                        id: (*comment).to_owned(),
                        author: (*author).to_owned(),
                        body: (*body).to_owned(),
                    })
                    .collect(),
            });
        }
        Ok(threads)
    }
}
