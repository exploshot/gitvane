use git_engine::MAX_LOCAL_PULL_REQUEST_TITLE_BYTES;
use shared_errors::{Error, Result};

use crate::copy;
use crate::model::form_focus::FieldFocus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalPullRequestField {
    Base,
    Head,
    Title,
}

impl LocalPullRequestField {
    pub const ORDERED: [Self; 1] = [Self::Title];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPullRequestDraft {
    pub title: String,
    pub base: String,
    pub head: String,
}

#[derive(Debug, Default)]
pub struct LocalPullRequestForm {
    creating: bool,
    focus: FieldFocus<LocalPullRequestField>,
    menu: Option<LocalPullRequestField>,
    base: String,
    head: String,
    title: String,
}

impl LocalPullRequestForm {
    pub fn focused(&self) -> Option<LocalPullRequestField> {
        self.focus.current()
    }

    pub fn focus(&mut self, field: Option<LocalPullRequestField>) {
        self.focus.set(field);
        self.menu = None;
    }

    pub fn menu(&self) -> Option<LocalPullRequestField> {
        self.menu
    }

    pub fn set_menu(&mut self, menu: Option<LocalPullRequestField>) {
        self.menu = menu;
        self.focus.set(None);
    }

    pub fn pick(&mut self, field: LocalPullRequestField, branch: String) {
        self.set_text(field, branch);
        self.menu = None;
    }

    pub fn focus_next(&mut self) {
        self.focus.advance(&LocalPullRequestField::ORDERED);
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
            LocalPullRequestField::Title if text.len() <= MAX_LOCAL_PULL_REQUEST_TITLE_BYTES => {
                self.title = text;
            }
            LocalPullRequestField::Title => {}
        }
    }

    pub fn clear(&mut self) {
        self.base.clear();
        self.head.clear();
        self.title.clear();
        self.focus.set(None);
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
        if draft.base == draft.head {
            return Err(Error::Validation { reason: copy::REPO_PR_LOCAL_SAME_BRANCH.to_owned() });
        }
        self.creating = true;
        Ok(Some(draft))
    }
}
