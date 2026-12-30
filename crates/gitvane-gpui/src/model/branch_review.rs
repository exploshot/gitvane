use workspace_runtime::branch_review::{BranchReviewSnapshot, ReviewVerdict as StoredVerdict};

use super::ReviewVerdict;
use crate::copy;
use crate::element_ids::{
    BRANCH_REVIEW_SLUG_BODY, BRANCH_REVIEW_SLUG_BRANCH, BRANCH_REVIEW_SLUG_LINE,
    BRANCH_REVIEW_SLUG_PATH,
};

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum BranchReviewField {
        Branch => (BRANCH_REVIEW_SLUG_BRANCH,),
        Path => (BRANCH_REVIEW_SLUG_PATH,),
        Line => (BRANCH_REVIEW_SLUG_LINE,),
        Body => (BRANCH_REVIEW_SLUG_BODY,),
    }
    slug: &'static str = 0;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchReviewAction {
    Close,
    Edit(BranchReviewField, String),
    Menu(bool),
    Load,
    Select(String),
    OpenThread,
    Reply,
    Resolve(String, bool),
    Verdict(ReviewVerdict),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchReviewWrite {
    OpenThread { path: String, line: u64, body: String },
    Reply { thread: String, body: String },
    Resolve { thread: String, resolved: bool },
    Verdict(ReviewVerdict),
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum BranchReviewRefusal {
        BranchRequired => (copy::BRANCH_REVIEW_BRANCH_REQUIRED,),
        BodyRequired => (copy::BRANCH_REVIEW_BODY_REQUIRED,),
        ThreadRequired => (copy::BRANCH_REVIEW_THREAD_REQUIRED,),
        LineInvalid => (copy::BRANCH_REVIEW_LINE_INVALID,),
    }
    line: &'static str = 0;
}

#[derive(Debug, Default)]
pub struct BranchReviewModel {
    open: bool,
    menu: bool,
    branch: String,
    path: String,
    line: String,
    body: String,
    selected: Option<String>,
    snapshot: Option<BranchReviewSnapshot>,
}

impl BranchReviewModel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, head_branch: Option<String>) {
        self.open = true;
        if self.branch.is_empty()
            && let Some(branch) = head_branch
        {
            self.branch = branch;
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.menu = false;
        self.unload();
    }

    fn unload(&mut self) {
        self.snapshot = None;
        self.selected = None;
    }

    pub fn menu(&self) -> bool {
        self.menu
    }

    pub fn set_menu(&mut self, open: bool) {
        self.menu = open;
    }

    pub fn text(&self, field: BranchReviewField) -> &str {
        match field {
            BranchReviewField::Branch => &self.branch,
            BranchReviewField::Path => &self.path,
            BranchReviewField::Line => &self.line,
            BranchReviewField::Body => &self.body,
        }
    }

    pub fn set_text(&mut self, field: BranchReviewField, text: String) {
        match field {
            BranchReviewField::Branch => {
                self.branch = text;
                self.menu = false;
                self.unload();
            }
            BranchReviewField::Path => self.path = text,
            BranchReviewField::Line => self.line = text,
            BranchReviewField::Body => self.body = text,
        }
    }

    pub fn select(&mut self, thread: String) {
        self.selected = Some(thread);
    }

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn snapshot(&self) -> Option<&BranchReviewSnapshot> {
        self.snapshot.as_ref()
    }

    pub fn branch(&self) -> Result<String, BranchReviewRefusal> {
        let branch = self.branch.trim();
        if branch.is_empty() {
            return Err(BranchReviewRefusal::BranchRequired);
        }
        Ok(branch.to_owned())
    }

    pub fn loaded_branch(&self) -> Result<String, BranchReviewRefusal> {
        self.snapshot
            .as_ref()
            .map(|snapshot| snapshot.branch.clone())
            .ok_or(BranchReviewRefusal::BranchRequired)
    }

    pub fn accept(&mut self, snapshot: BranchReviewSnapshot, wrote: bool) {
        if wrote {
            self.body.clear();
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|selected| !snapshot.threads.iter().any(|thread| &thread.id == selected))
        {
            self.selected = None;
        }
        self.snapshot = Some(snapshot);
    }

    pub fn open_thread_write(&self) -> Result<BranchReviewWrite, BranchReviewRefusal> {
        let body = self.comment_body()?;
        let line = self.line.trim().parse::<u64>().map_err(|_| BranchReviewRefusal::LineInvalid)?;
        Ok(BranchReviewWrite::OpenThread { path: self.path.trim().to_owned(), line, body })
    }

    pub fn reply_write(&self) -> Result<BranchReviewWrite, BranchReviewRefusal> {
        let body = self.comment_body()?;
        let thread = self.selected.clone().ok_or(BranchReviewRefusal::ThreadRequired)?;
        Ok(BranchReviewWrite::Reply { thread, body })
    }

    fn comment_body(&self) -> Result<String, BranchReviewRefusal> {
        let body = self.body.trim();
        if body.is_empty() {
            return Err(BranchReviewRefusal::BodyRequired);
        }
        Ok(body.to_owned())
    }
}

impl From<ReviewVerdict> for StoredVerdict {
    fn from(verdict: ReviewVerdict) -> Self {
        match verdict {
            ReviewVerdict::Comment => Self::Comment,
            ReviewVerdict::Approve => Self::Approve,
            ReviewVerdict::RequestChanges => Self::RequestChanges,
        }
    }
}

impl From<StoredVerdict> for ReviewVerdict {
    fn from(verdict: StoredVerdict) -> Self {
        match verdict {
            StoredVerdict::Comment => Self::Comment,
            StoredVerdict::Approve => Self::Approve,
            StoredVerdict::RequestChanges => Self::RequestChanges,
        }
    }
}
