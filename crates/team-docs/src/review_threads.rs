use shared_errors::{Result, TeamDocumentRejection};

use crate::document::{
    ContainerShape, Schema, TeamDocument, TeamDocumentKind, join, require_identifier, require_text,
    split,
};
use crate::rejected;

const THREADS: &str = "threads";
const COMMENTS: &str = "comments";
const RESOLVED: &str = "resolved";

pub struct Threads;

impl Schema for Threads {
    const KIND: TeamDocumentKind = TeamDocumentKind::Threads;
    const CONTAINERS: &'static [ContainerShape] = &[
        ContainerShape { name: THREADS, parts: 2, position_last: false, allowed_last: &[] },
        ContainerShape { name: COMMENTS, parts: 4, position_last: false, allowed_last: &[] },
        ContainerShape { name: RESOLVED, parts: 1, position_last: false, allowed_last: &[] },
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
    pub anchors: Vec<String>,
    pub resolved: bool,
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

    pub fn reanchor_thread(&self, thread: &str, anchor: &str) -> Result<()> {
        require_identifier(thread)?;
        require_text(anchor)?;
        for key in self.keys(THREADS) {
            let [id, _] = split::<2>(&key)?;
            if id == thread {
                self.remove(THREADS, &key)?;
            }
        }
        self.put(THREADS, &join(&[thread, anchor]))?;
        self.commit();
        Ok(())
    }

    pub fn threads(&self) -> Result<Vec<ReviewThread>> {
        let resolved = self.keys(RESOLVED);
        let comment_keys = self.keys(COMMENTS);
        let comments =
            comment_keys.iter().map(|key| split::<4>(key)).collect::<Result<Vec<_>>>()?;
        let mut threads: Vec<ReviewThread> = Vec::new();
        for key in self.keys(THREADS) {
            let [id, anchor] = split::<2>(&key)?;
            if let Some(thread) = threads.last_mut().filter(|thread| thread.id == id) {
                thread.anchors.push(anchor.to_owned());
                continue;
            }
            threads.push(ReviewThread {
                id: id.to_owned(),
                anchors: vec![anchor.to_owned()],
                resolved: resolved.binary_search_by(|found| found.as_str().cmp(id)).is_ok(),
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
