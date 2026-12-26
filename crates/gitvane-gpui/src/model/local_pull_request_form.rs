use git_engine::MAX_LOCAL_PULL_REQUEST_TITLE_BYTES;
use shared_errors::{Error, Result};

use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalPullRequestField {
    Base,
    Head,
    Title,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPullRequestDraft {
    pub title: String,
    pub base: String,
    pub head: String,
}

#[derive(Debug, Default)]
pub struct LocalPullRequestForm {
    open: bool,
    creating: bool,
    menu: Option<LocalPullRequestField>,
    base: String,
    head: String,
    title: String,
}

impl LocalPullRequestForm {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn close(&mut self) {
        if !self.creating {
            self.open = false;
            self.clear();
        }
    }

    pub fn escape(&mut self) {
        if self.menu.is_some() {
            self.menu = None;
        } else if !self.creating {
            self.open = false;
        }
    }

    pub fn holds_text(&self) -> bool {
        !self.title.trim().is_empty()
    }

    pub fn menu(&self) -> Option<LocalPullRequestField> {
        self.menu
    }

    pub fn set_menu(&mut self, menu: Option<LocalPullRequestField>) {
        self.menu = menu;
    }

    pub fn pick(&mut self, field: LocalPullRequestField, branch: String) {
        self.set_text(field, branch);
        self.menu = None;
    }

    pub fn text(&self, field: LocalPullRequestField) -> &str {
        match field {
            LocalPullRequestField::Base => &self.base,
            LocalPullRequestField::Head => &self.head,
            LocalPullRequestField::Title => &self.title,
        }
    }

    pub fn set_text(&mut self, field: LocalPullRequestField, text: String) {
        match field {
            LocalPullRequestField::Base => self.base = text,
            LocalPullRequestField::Head => self.head = text,
            LocalPullRequestField::Title => self.title = text,
        }
    }

    pub fn clear(&mut self) {
        self.base.clear();
        self.head.clear();
        self.title.clear();
        self.menu = None;
    }

    pub fn creating(&self) -> bool {
        self.creating
    }

    pub fn finish_create(&mut self) {
        self.creating = false;
    }

    pub fn begin_create(&mut self) -> Result<Option<LocalPullRequestDraft>> {
        if self.creating {
            return Ok(None);
        }
        let draft = LocalPullRequestDraft {
            title: self.title.trim().to_owned(),
            base: self.base.trim().to_owned(),
            head: self.head.trim().to_owned(),
        };
        if draft.title.is_empty() || draft.base.is_empty() || draft.head.is_empty() {
            return Err(Error::Validation { reason: copy::REPO_PR_LOCAL_INCOMPLETE.to_owned() });
        }
        if draft.title.len() > MAX_LOCAL_PULL_REQUEST_TITLE_BYTES {
            return Err(Error::Validation {
                reason: copy::REPO_PR_LOCAL_TITLE_TOO_LONG.to_owned(),
            });
        }
        if draft.base == draft.head {
            return Err(Error::Validation { reason: copy::REPO_PR_LOCAL_SAME_BRANCH.to_owned() });
        }
        self.creating = true;
        Ok(Some(draft))
    }
}
