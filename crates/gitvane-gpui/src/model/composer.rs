use std::collections::HashMap;
use std::path::{Path, PathBuf};

use shared_types::{
    CommitIdentity, CommitRequest, MessageAvailability, MessageInsights, MessageWarning, Signature,
};
use workspace_runtime::message_insights::ticket_key;
use workspace_runtime::mutations::MutationOperation;

use super::coupling::Notice;
use super::management::{ManagementPlan, stash_plan};
use crate::copy;
use crate::messages::MessageSeverity;

const STASH_INCLUDE_UNTRACKED: bool = true;
const PARAGRAPH_BREAK: &str = "\n\n";
pub const SUMMARY_LIMIT: usize = 72;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerAction {
    Commit,
    CommitAndPush,
    Stash,
}

impl ComposerAction {
    pub fn creates_commit(self) -> bool {
        self != Self::Stash
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComposerTab {
    #[default]
    Commit,
    Stash,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComposerField {
    #[default]
    Summary,
    Description,
    AuthorName,
    AuthorEmail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerRefusal {
    EmptyMessage,
    NothingStaged,
    IdentityMissing,
    AuthorIncomplete,
    AmendHeadUnknown,
    AmendHeadChanged,
    Busy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmendState {
    Off,
    Current,
    Unknown,
    Moved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitMoment {
    pub timestamp: i64,
    pub offset_minutes: i32,
}

#[derive(Debug, Clone, Default)]
pub struct ComposerModel {
    summary: String,
    description: String,
    amend: bool,
    amend_head: Option<String>,
    author_editing: bool,
    author_name: String,
    author_email: String,
    field: ComposerField,
    tab: ComposerTab,
    options_open: bool,
    push_after: bool,
    skip_hooks: bool,
    stash_title: String,
    stash_description: String,
}

impl ComposerModel {
    pub fn summary(&self) -> &str {
        match self.tab {
            ComposerTab::Commit => &self.summary,
            ComposerTab::Stash => &self.stash_title,
        }
    }

    pub fn description(&self) -> &str {
        match self.tab {
            ComposerTab::Commit => &self.description,
            ComposerTab::Stash => &self.stash_description,
        }
    }

    pub fn tab(&self) -> ComposerTab {
        self.tab
    }

    pub fn set_tab(&mut self, tab: ComposerTab) {
        self.tab = tab;
        self.field = ComposerField::Summary;
    }

    pub fn options_open(&self) -> bool {
        self.options_open
    }

    pub fn toggle_options(&mut self) {
        self.options_open = !self.options_open;
    }

    pub fn push_after(&self) -> bool {
        self.push_after
    }

    pub fn toggle_push_after(&mut self) {
        self.push_after = !self.push_after;
    }

    pub fn skip_hooks(&self) -> bool {
        self.skip_hooks
    }

    pub fn toggle_skip_hooks(&mut self) {
        self.skip_hooks = !self.skip_hooks;
    }

    pub fn summary_remaining(&self) -> i64 {
        SUMMARY_LIMIT as i64 - self.summary.chars().count() as i64
    }

    pub fn stash_plan(&self) -> ManagementPlan {
        stash_plan(&self.stash_message(), STASH_INCLUDE_UNTRACKED)
    }

    fn stash_message(&self) -> String {
        [self.stash_title.trim(), self.stash_description.trim()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(PARAGRAPH_BREAK)
    }

    pub fn commit_summary(&self) -> &str {
        &self.summary
    }

    pub fn field(&self) -> ComposerField {
        self.field
    }

    pub fn focus(&mut self, field: ComposerField) {
        self.field = field;
    }

    pub fn active_text(&self) -> &str {
        match self.field {
            ComposerField::Summary => self.summary(),
            ComposerField::Description => self.description(),
            ComposerField::AuthorName => &self.author_name,
            ComposerField::AuthorEmail => &self.author_email,
        }
    }

    pub fn set_active_text(&mut self, text: String) {
        match (self.field, self.tab) {
            (ComposerField::Summary, ComposerTab::Commit) => self.summary = text,
            (ComposerField::Summary, ComposerTab::Stash) => self.stash_title = text,
            (ComposerField::Description, ComposerTab::Commit) => self.description = text,
            (ComposerField::Description, ComposerTab::Stash) => self.stash_description = text,
            (ComposerField::AuthorName, _) => self.author_name = text,
            (ComposerField::AuthorEmail, _) => self.author_email = text,
        }
    }

    pub fn author_editing(&self) -> bool {
        self.author_editing
    }

    pub fn author_name(&self) -> &str {
        &self.author_name
    }

    pub fn author_email(&self) -> &str {
        &self.author_email
    }

    pub fn toggle_author(&mut self, identity: Option<&CommitIdentity>) {
        self.author_editing = !self.author_editing;
        self.clear_author();
        if self.author_editing {
            if let Some(identity) = identity {
                self.author_name = identity.name.clone();
                self.author_email = identity.email.clone();
            }
            self.field = ComposerField::AuthorName;
        } else if self.field != ComposerField::Description {
            self.field = ComposerField::Summary;
        }
    }

    fn clear_author(&mut self) {
        self.author_name.clear();
        self.author_email.clear();
    }

    fn author(&self, identity: Option<&CommitIdentity>) -> Result<CommitIdentity, ComposerRefusal> {
        if !self.author_editing {
            return identity.cloned().ok_or(ComposerRefusal::IdentityMissing);
        }
        let name = self.author_name.trim();
        let email = self.author_email.trim();
        if name.is_empty() || email.is_empty() {
            return Err(ComposerRefusal::AuthorIncomplete);
        }
        Ok(CommitIdentity { name: name.to_owned(), email: email.to_owned() })
    }

    pub fn amend(&self) -> bool {
        self.amend
    }

    pub fn toggle_amend(&mut self, head: Option<&str>) {
        self.amend = !self.amend;
        self.amend_head = head.filter(|_| self.amend).map(str::to_owned);
    }

    pub fn amend_state(&self, head: Option<&str>) -> AmendState {
        match (self.amend, head, self.amend_head.as_deref()) {
            (false, _, _) => AmendState::Off,
            (true, None, _) => AmendState::Unknown,
            (true, Some(head), Some(targeted)) if head == targeted => AmendState::Current,
            (true, Some(_), _) => AmendState::Moved,
        }
    }

    pub fn retarget_amend(&mut self, head: Option<&str>) {
        if self.amend {
            self.amend_head = head.map(str::to_owned);
        }
    }

    pub fn apply_prefix(&mut self, prefix: &str) {
        let subject = self.summary.trim_start();
        let ticket = ticket_prefix_len(subject);
        let (ticket, rest) = subject.split_at(ticket);
        self.summary = format!("{ticket}{prefix}{rest}");
        self.field = ComposerField::Summary;
    }

    pub fn message(&self) -> String {
        let summary = self.summary.trim();
        let description = self.description.trim();
        if description.is_empty() {
            summary.to_owned()
        } else {
            format!("{summary}{PARAGRAPH_BREAK}{description}")
        }
    }

    pub(crate) fn checked(
        &self,
        staged: usize,
        identity: Option<&CommitIdentity>,
        head: Option<&str>,
    ) -> Result<CommitIdentity, ComposerRefusal> {
        if self.summary.trim().is_empty() {
            return Err(ComposerRefusal::EmptyMessage);
        }
        if !self.amend && staged == 0 {
            return Err(ComposerRefusal::NothingStaged);
        }
        let author = self.author(identity)?;
        match (self.amend, head) {
            (false, _) => Ok(author),
            (true, None) => Err(ComposerRefusal::AmendHeadUnknown),
            (true, Some(head)) if self.amend_head.as_deref() == Some(head) => Ok(author),
            (true, Some(_)) => Err(ComposerRefusal::AmendHeadChanged),
        }
    }

    pub fn submit(
        &self,
        staged: usize,
        identity: Option<&CommitIdentity>,
        head: Option<&str>,
        moment: CommitMoment,
    ) -> Result<MutationOperation, ComposerRefusal> {
        let CommitIdentity { name, email } = self.checked(staged, identity, head)?;
        let request = CommitRequest {
            message: self.message(),
            author: Signature {
                name,
                email,
                timestamp: moment.timestamp,
                offset_minutes: moment.offset_minutes,
            },
            author_date: None,
            committer_date: None,
            no_verify: self.skip_hooks,
        };
        Ok(if self.amend {
            MutationOperation::AmendCommit { request }
        } else {
            MutationOperation::CreateCommit { request }
        })
    }

    pub fn reset_stash(&mut self) {
        self.stash_title.clear();
        self.stash_description.clear();
        if self.tab == ComposerTab::Stash {
            self.field = ComposerField::Summary;
        }
    }

    pub fn reset_commit(&mut self) {
        self.summary.clear();
        self.description.clear();
        self.amend = false;
        self.amend_head = None;
        self.author_editing = false;
        self.clear_author();
        if self.tab == ComposerTab::Commit {
            self.field = ComposerField::Summary;
        }
    }

    fn is_blank(&self) -> bool {
        self.summary.is_empty()
            && self.description.is_empty()
            && self.stash_title.is_empty()
            && self.stash_description.is_empty()
            && !self.amend
            && !self.author_editing
    }

    fn draft(&self) -> Self {
        Self { field: ComposerField::Summary, ..self.clone() }
    }
}

fn ticket_prefix_len(subject: &str) -> usize {
    let Some((word, rest)) = subject.split_once([' ', '\t']) else { return 0 };
    if ticket_key(word).is_none() {
        return 0;
    }
    subject.len() - rest.trim_start_matches([' ', '\t']).len()
}

pub fn commit_prefix(insights: &MessageInsights) -> Option<String> {
    let suggested = insights.suggested_type.as_deref()?;
    let available = matches!(insights.availability, MessageAvailability::Available);
    if !available || !insights.conventional {
        return None;
    }
    Some(match insights.suggested_scope.as_deref() {
        Some(scope) => format!("{suggested}({scope}): "),
        None => format!("{suggested}: "),
    })
}

fn warning_line(insights: &MessageInsights, warning: &MessageWarning) -> String {
    match warning {
        MessageWarning::SubjectTooLong => match insights.subject_limit {
            Some(limit) => copy::message_subject_too_long(limit),
            None => copy::MESSAGE_SUBJECT_TOO_LONG_GENERIC.to_owned(),
        },
        MessageWarning::ExpectedConventional => copy::MESSAGE_EXPECTED_CONVENTIONAL.to_owned(),
        MessageWarning::ExpectedTicketPrefix => copy::MESSAGE_EXPECTED_TICKET_PREFIX.to_owned(),
        MessageWarning::ExpectedTicketSuffix => copy::MESSAGE_EXPECTED_TICKET_SUFFIX.to_owned(),
    }
}

pub fn message_notices(insights: &MessageInsights) -> Vec<Notice> {
    if matches!(insights.availability, MessageAvailability::Unavailable) {
        return vec![Notice::line(MessageSeverity::Warning, copy::MESSAGE_INSIGHTS_UNAVAILABLE)];
    }
    insights
        .warnings
        .iter()
        .map(|warning| Notice::line(MessageSeverity::Warning, &warning_line(insights, warning)))
        .collect()
}

#[derive(Debug, Default)]
pub struct CommitDrafts {
    drafts: HashMap<PathBuf, ComposerModel>,
}

impl CommitDrafts {
    pub fn take(&mut self, path: &Path) -> Option<ComposerModel> {
        self.drafts.remove(path)
    }

    pub fn keep(&mut self, path: PathBuf, composer: &ComposerModel) {
        if composer.is_blank() {
            self.drafts.remove(&path);
        } else {
            self.drafts.insert(path, composer.draft());
        }
    }
}
