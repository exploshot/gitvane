use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use store::CommitDraft;

use shared_types::commit_suggestion::SuggestedCommitMessage;
use shared_types::{
    CommitIdentity, CommitRequest, MessageAvailability, MessageInsights, MessageWarning, Signature,
};
use workspace_runtime::message_insights::ticket_key;
use workspace_runtime::mutations::MutationOperation;

use super::commit_suggestion::CommitSuggestionModel;
use super::coupling::Notice;
use crate::copy;
use crate::messages::MessageSeverity;

const PARAGRAPH_BREAK: &str = "\n\n";
pub const SUMMARY_LIMIT: usize = 72;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerAction {
    Commit,
    CommitAndPush,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComposerField {
    #[default]
    Summary,
    Description,
    StashMessage,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DockTab {
    #[default]
    Commit,
    Stash,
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

impl ComposerRefusal {
    pub fn line(self) -> ::texts::Text {
        match self {
            Self::EmptyMessage => copy::COMPOSER_EMPTY_MESSAGE,
            Self::NothingStaged => copy::COMPOSER_NOTHING_STAGED,
            Self::IdentityMissing => copy::COMPOSER_IDENTITY_MISSING,
            Self::AuthorIncomplete => copy::COMPOSER_AUTHOR_INCOMPLETE,
            Self::AmendHeadUnknown => copy::COMPOSER_AMEND_HEAD_UNKNOWN,
            Self::AmendHeadChanged => copy::COMPOSER_AMEND_HEAD_CHANGED,
            Self::Busy => copy::COMPOSER_BUSY,
        }
    }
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComposerSnapshot {
    pub summary: String,
    pub description: String,
}

impl ComposerSnapshot {
    pub fn is_blank(&self) -> bool {
        self.message().is_empty()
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
}

impl From<&SuggestedCommitMessage> for ComposerSnapshot {
    fn from(message: &SuggestedCommitMessage) -> Self {
        Self { summary: message.title.clone(), description: message.body.iter().cloned().collect() }
    }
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
    tab: DockTab,
    stash_message: String,
    stash_untracked: bool,
    push_after: bool,
    skip_hooks: bool,
    message_typed: bool,
    author_typed: bool,
}

impl ComposerModel {
    pub fn summary(&self) -> &str {
        &self.summary
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn tab(&self) -> DockTab {
        self.tab
    }

    pub fn show_tab(&mut self, tab: DockTab) {
        self.tab = tab;
    }

    pub fn stash_message(&self) -> &str {
        &self.stash_message
    }

    pub fn stash_untracked(&self) -> bool {
        self.stash_untracked
    }

    pub fn toggle_stash_untracked(&mut self) {
        self.stash_untracked = !self.stash_untracked;
    }

    pub fn clear_stash_message(&mut self) {
        self.stash_message.clear();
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

    pub fn summary_remaining(&self, guideline: Option<usize>) -> i64 {
        let limit = match guideline {
            Some(limit) => limit,
            None => SUMMARY_LIMIT,
        };
        limit as i64 - self.summary.chars().count() as i64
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

    pub fn set_active_text(&mut self, text: String) {
        match self.field {
            ComposerField::Summary | ComposerField::Description => self.message_typed = true,
            ComposerField::StashMessage => {}
        }
        match self.field {
            ComposerField::Summary => self.summary = text,
            ComposerField::Description => self.description = text,
            ComposerField::StashMessage => self.stash_message = text,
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

    pub fn use_configured_author(&mut self) {
        self.author_editing = false;
        self.clear_author();
    }

    pub fn use_author(&mut self, identity: CommitIdentity) {
        self.author_editing = true;
        self.author_typed = true;
        self.author_name = identity.name;
        self.author_email = identity.email;
    }

    fn clear_author(&mut self) {
        self.author_name.clear();
        self.author_email.clear();
        self.author_typed = false;
    }

    pub(crate) fn author(
        &self,
        identity: Option<&CommitIdentity>,
    ) -> Result<CommitIdentity, ComposerRefusal> {
        if !self.author_editing
            && let Some(identity) = identity
        {
            return Ok(identity.clone());
        }
        let name = self.author_name.trim();
        let email = self.author_email.trim();
        if name.is_empty() || email.is_empty() {
            let untouched = !self.author_editing && name.is_empty() && email.is_empty();
            return Err(if untouched {
                ComposerRefusal::IdentityMissing
            } else {
                ComposerRefusal::AuthorIncomplete
            });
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
        self.message_typed = true;
        self.field = ComposerField::Summary;
    }

    pub fn message(&self) -> String {
        self.snapshot().message()
    }

    pub fn written_message(&self) -> Option<String> {
        Some(self.message()).filter(|message| !message.trim().is_empty())
    }

    pub fn snapshot(&self) -> ComposerSnapshot {
        ComposerSnapshot { summary: self.summary.clone(), description: self.description.clone() }
    }

    pub fn fill(&mut self, text: ComposerSnapshot) {
        self.summary = text.summary;
        self.description = text.description;
        self.message_typed = true;
        self.field = ComposerField::Summary;
    }

    pub fn suggest(&mut self, text: ComposerSnapshot) {
        self.fill(text);
        self.message_typed = false;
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
            MutationOperation::AmendCommit { request, author: Default::default() }
        } else {
            MutationOperation::CreateCommit { request }
        })
    }

    pub fn reset_commit(&mut self) {
        self.summary.clear();
        self.description.clear();
        self.message_typed = false;
        self.author_typed = false;
        self.amend = false;
        self.amend_head = None;
        if std::mem::take(&mut self.author_editing) {
            self.clear_author();
        }
        self.field = ComposerField::Summary;
    }

    pub fn commit_made(&mut self, message: &str) -> bool {
        let unchanged = self.message() == message;
        if unchanged {
            self.reset_commit();
        } else {
            self.amend = false;
            self.amend_head = None;
        }
        unchanged
    }

    fn is_blank(&self) -> bool {
        self.summary.is_empty()
            && self.description.is_empty()
            && !self.amend
            && !self.author_editing
            && self.author_name.is_empty()
            && self.author_email.is_empty()
            && self.stash_message.is_empty()
    }

    pub fn holds_text(&self) -> bool {
        let written = |texts: [&String; 2]| texts.iter().any(|text| !text.trim().is_empty());
        self.message_typed && written([&self.summary, &self.description])
            || self.author_typed && written([&self.author_name, &self.author_email])
            || self.holds_stash_message()
    }

    fn holds_stash_message(&self) -> bool {
        !self.stash_message.trim().is_empty()
    }

    pub fn stored_draft(&self) -> Option<CommitDraft> {
        if !self.holds_text() {
            return None;
        }
        let typed = |typed: bool, text: &String| if typed { text.clone() } else { String::new() };
        Some(CommitDraft {
            summary: typed(self.message_typed, &self.summary),
            description: typed(self.message_typed, &self.description),
            author_name: typed(self.author_typed, &self.author_name),
            author_email: typed(self.author_typed, &self.author_email),
            amend: self.amend,
            amend_head: self.amend_head.clone(),
            stash_message: self.stash_message.clone(),
        })
    }

    pub fn restore(&mut self, draft: CommitDraft) {
        if self.holds_text() {
            return;
        }
        self.message_typed = !draft.summary.is_empty() || !draft.description.is_empty();
        self.author_typed = !draft.author_name.is_empty() || !draft.author_email.is_empty();
        if self.message_typed {
            self.summary = draft.summary;
            self.description = draft.description;
        }
        if self.author_typed {
            self.author_editing = true;
            self.author_name = draft.author_name;
            self.author_email = draft.author_email;
        }
        self.amend = draft.amend;
        self.amend_head = draft.amend_head;
        self.stash_message = draft.stash_message;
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
        .map(|warning| Notice::line(MessageSeverity::Warning, warning_line(insights, warning)))
        .collect()
}

#[derive(Debug, Default)]
pub struct CommitDrafts {
    drafts: HashMap<PathBuf, ComposerModel>,
    replaced: HashMap<PathBuf, Vec<ComposerSnapshot>>,
    unsaved: HashSet<PathBuf>,
    committed: HashMap<PathBuf, CommitDraft>,
}

impl CommitDrafts {
    pub fn holds_text_where(&self, unstored: impl Fn(&Path, &ComposerModel) -> bool) -> bool {
        let lost = |(path, draft): (&PathBuf, &ComposerModel)| {
            draft.holds_text() && (self.unsaved(path) || unstored(path, draft))
        };
        !self.replaced.is_empty() || self.drafts.iter().any(lost)
    }

    pub fn switch(
        &mut self,
        composer: &mut ComposerModel,
        suggestion: &mut CommitSuggestionModel,
        from: PathBuf,
        to: &Path,
    ) {
        let replaced = suggestion.swap_replaced(self.replaced.remove(to));
        if !replaced.is_empty() {
            self.replaced.insert(from.clone(), replaced);
        }
        self.keep(from, composer);
        *composer = ComposerModel::default();
        if let Some(kept) = self.take(to) {
            *composer = kept;
        }
    }

    pub fn hand_over(&mut self, path: &Path, suggestion: &mut CommitSuggestionModel) {
        let replaced = suggestion.swap_replaced(None);
        if !replaced.is_empty() {
            self.replaced.entry(path.to_path_buf()).or_default().extend(replaced);
        }
    }

    pub fn take_back(&mut self, path: &Path, suggestion: &mut CommitSuggestionModel) {
        suggestion.swap_replaced(self.replaced.remove(path));
    }

    pub fn note_written(&mut self, path: &Path, saved: bool) {
        if saved {
            self.unsaved.remove(path);
        } else {
            self.unsaved.insert(path.to_path_buf());
        }
    }

    pub fn unsaved(&self, path: &Path) -> bool {
        self.unsaved.contains(path)
    }

    pub fn note_committed(&mut self, path: &Path, message: &str, sent: Option<CommitDraft>) {
        let typed_since = self.drafts.get(path).is_some_and(|kept| match &sent {
            Some(_) => kept.stored_draft() != sent,
            None => kept.holds_text() && kept.message() != message,
        });
        if typed_since {
            self.unsaved.insert(path.to_path_buf());
        } else if let Some(kept) =
            self.drafts.get_mut(path).filter(|kept| kept.holds_stash_message())
        {
            kept.reset_commit();
            self.unsaved.insert(path.to_path_buf());
        } else {
            self.drafts.remove(path);
            self.unsaved.remove(path);
        }
        if let Some(replaced) = self.replaced.get_mut(path) {
            replaced.retain(|typed| typed.message() != message);
        }
        self.replaced.retain(|_, replaced| !replaced.is_empty());
        if let Some(sent) = sent {
            self.committed.insert(path.to_path_buf(), sent);
        }
    }

    pub fn settle_committed(&mut self, path: &Path, composer: &mut ComposerModel) -> bool {
        let sent = self.committed.remove(path);
        let kept = sent.is_some() && composer.stored_draft() == sent;
        if kept {
            composer.reset_commit();
        }
        kept
    }

    pub fn clear(&mut self) {
        self.drafts.clear();
        self.replaced.clear();
    }

    pub fn take(&mut self, path: &Path) -> Option<ComposerModel> {
        self.drafts.remove(path)
    }

    pub fn relocate(&mut self, from: &Path, to: &Path) {
        if let Some(draft) = self.drafts.remove(from) {
            self.drafts.insert(to.to_path_buf(), draft);
        }
        if let Some(replaced) = self.replaced.remove(from) {
            self.replaced.insert(to.to_path_buf(), replaced);
        }
        if self.unsaved.remove(from) {
            self.unsaved.insert(to.to_path_buf());
        }
    }

    pub fn keep(&mut self, path: PathBuf, composer: &ComposerModel) {
        if composer.is_blank() {
            self.drafts.remove(&path);
        } else {
            self.drafts.insert(path, composer.draft());
        }
    }
}
