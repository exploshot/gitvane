use workspace_runtime::local_pull_request_create::LocalPullRequestDraft;

use crate::copy;
use crate::model::form_focus::FieldFocus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalPullRequestField {
    Base,
    Head,
    Title,
}

impl LocalPullRequestField {
    pub const ORDERED: [Self; 3] = [Self::Base, Self::Head, Self::Title];

    pub fn label(self) -> &'static str {
        match self {
            Self::Base => copy::REPO_PR_LOCAL_BASE,
            Self::Head => copy::REPO_PR_LOCAL_HEAD,
            Self::Title => copy::REPO_PR_LOCAL_TITLE_FIELD,
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Base => copy::REPO_PR_LOCAL_BASE_PLACEHOLDER,
            Self::Head => copy::REPO_PR_LOCAL_HEAD_PLACEHOLDER,
            Self::Title => copy::REPO_PR_LOCAL_TITLE_PLACEHOLDER,
        }
    }
}

#[derive(Debug, Default)]
pub struct LocalPullRequestForm {
    focus: FieldFocus<LocalPullRequestField>,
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
            LocalPullRequestField::Title => self.title = text,
        }
    }

    pub fn clear(&mut self) {
        self.base.clear();
        self.head.clear();
        self.title.clear();
        self.focus.set(None);
    }

    pub fn draft(&self) -> LocalPullRequestDraft {
        LocalPullRequestDraft {
            title: self.title.trim().to_owned(),
            base: self.base.trim().to_owned(),
            head: self.head.trim().to_owned(),
        }
    }
}
