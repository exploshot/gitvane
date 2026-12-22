use std::sync::Arc;

use gpui::RenderImage;
use providers::feedback::{
    FEEDBACK_MAX_ATTACHMENTS, FEEDBACK_MAX_DESCRIPTION_BYTES, FEEDBACK_MAX_EMAIL_BYTES,
    FEEDBACK_MAX_SUMMARY_BYTES, validate_attachments,
};
use shared_errors::{Error, Result};
use shared_types::{
    FeedbackAttachment, FeedbackAttachmentKind, FeedbackDraft, FeedbackKind, FeedbackReporter,
};

use crate::copy;

const EMAIL_SEPARATOR: char = '@';
const ATTACHMENT_COUNT_REASON: &str = "file count";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedbackField {
    Email,
    Summary,
    Description,
}

impl FeedbackField {
    pub fn multiline(self) -> bool {
        self == Self::Description
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Email => copy::FEEDBACK_EMAIL,
            Self::Summary => copy::FEEDBACK_SUMMARY,
            Self::Description => copy::FEEDBACK_DESCRIPTION,
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Email => copy::FEEDBACK_EMAIL_PLACEHOLDER,
            Self::Summary => copy::FEEDBACK_SUMMARY_PLACEHOLDER,
            Self::Description => copy::FEEDBACK_DESCRIPTION_PLACEHOLDER,
        }
    }

    fn limit(self) -> usize {
        match self {
            Self::Email => FEEDBACK_MAX_EMAIL_BYTES,
            Self::Summary => FEEDBACK_MAX_SUMMARY_BYTES,
            Self::Description => FEEDBACK_MAX_DESCRIPTION_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedbackAction {
    Close,
    Submit,
    Reload,
    ToggleAnonymous,
    ForgetEmail,
    Edit(FeedbackField, String),
    SelectKind(usize),
    AddImages,
    ToggleLogs,
    Remove(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedbackPending {
    Idle,
    Loading,
    Attaching,
    Sending,
}

#[derive(Debug)]
pub struct AttachedImage {
    pub attachment: FeedbackAttachment,
    pub thumbnail: Option<Arc<RenderImage>>,
}

#[derive(Debug)]
pub struct FeedbackForm {
    anonymous: bool,
    email: String,
    remembered_email: String,
    summary: String,
    description: String,
    kinds: Vec<FeedbackKind>,
    kind: Option<usize>,
    attachments: Vec<FeedbackAttachment>,
    thumbnails: Vec<Option<Arc<RenderImage>>>,
    retired_thumbnails: Vec<Arc<RenderImage>>,
    log_lines: Vec<String>,
    pending: FeedbackPending,
    uncertain: bool,
}

impl Default for FeedbackForm {
    fn default() -> Self {
        Self {
            anonymous: true,
            email: String::new(),
            remembered_email: String::new(),
            summary: String::new(),
            description: String::new(),
            kinds: Vec::new(),
            kind: None,
            attachments: Vec::new(),
            thumbnails: Vec::new(),
            retired_thumbnails: Vec::new(),
            log_lines: Vec::new(),
            pending: FeedbackPending::Idle,
            uncertain: false,
        }
    }
}

impl FeedbackForm {
    pub fn anonymous(&self) -> bool {
        self.anonymous
    }

    pub fn fields(&self) -> Vec<FeedbackField> {
        if self.anonymous {
            vec![FeedbackField::Summary, FeedbackField::Description]
        } else {
            vec![FeedbackField::Email, FeedbackField::Summary, FeedbackField::Description]
        }
    }

    pub fn text(&self, field: FeedbackField) -> &str {
        match field {
            FeedbackField::Email => &self.email,
            FeedbackField::Summary => &self.summary,
            FeedbackField::Description => &self.description,
        }
    }

    pub fn set_text(&mut self, field: FeedbackField, text: String) {
        if text.len() > field.limit() {
            return;
        }
        match field {
            FeedbackField::Email => self.email = text,
            FeedbackField::Summary => self.summary = text,
            FeedbackField::Description => self.description = text,
        }
    }

    pub fn toggle_anonymous(&mut self) {
        self.set_anonymous(!self.anonymous);
    }

    pub fn set_anonymous(&mut self, anonymous: bool) {
        self.anonymous = anonymous;
        if self.anonymous {
            self.email.clear();
        } else if self.email.is_empty() {
            self.email.clone_from(&self.remembered_email);
        }
    }

    pub fn remember_email(&mut self, email: String) -> Result<()> {
        if email.len() > FeedbackField::Email.limit() {
            return Err(Error::Validation { reason: copy::FEEDBACK_EMAIL_TOO_LONG.to_owned() });
        }
        self.remembered_email = email;
        Ok(())
    }

    pub fn forget_email(&mut self) {
        self.remembered_email.clear();
        self.email.clear();
    }

    pub fn has_remembered_email(&self) -> bool {
        !self.remembered_email.is_empty()
    }

    pub fn sent_email(&self) -> Option<&str> {
        (!self.anonymous).then_some(self.email.as_str())
    }

    pub fn email_invalid(&self) -> bool {
        if self.anonymous || self.email.is_empty() {
            return false;
        }
        !self.email_valid()
    }

    fn email_valid(&self) -> bool {
        let mut parts = self.email.split(EMAIL_SEPARATOR);
        let local = parts.next().is_some_and(|part| !part.is_empty());
        let domain = parts.next().is_some_and(|part| !part.is_empty());
        local
            && domain
            && parts.next().is_none()
            && !self
                .email
                .chars()
                .any(|character| character.is_whitespace() || character.is_control())
    }

    pub fn kinds(&self) -> &[FeedbackKind] {
        &self.kinds
    }

    pub fn kind(&self) -> Option<usize> {
        self.kind
    }

    pub fn select_kind(&mut self, index: usize) {
        if index < self.kinds.len() {
            self.kind = Some(index);
        }
    }

    pub fn set_kinds(&mut self, kinds: Vec<FeedbackKind>) {
        let previous =
            self.kind.and_then(|index| self.kinds.get(index)).map(|kind| kind.id.clone());
        self.kind = previous
            .and_then(|id| kinds.iter().position(|kind| kind.id == id))
            .or_else(|| kinds.iter().position(|kind| kind.name == copy::FEEDBACK_DEFAULT_KIND))
            .or_else(|| (!kinds.is_empty()).then_some(0));
        self.kinds = kinds;
    }

    pub fn attachments(&self) -> &[FeedbackAttachment] {
        &self.attachments
    }

    pub fn thumbnail(&self, index: usize) -> Option<Arc<RenderImage>> {
        self.thumbnails.get(index)?.clone()
    }

    pub fn take_retired_thumbnails(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.retired_thumbnails)
    }

    pub fn log_lines(&self) -> &[String] {
        &self.log_lines
    }

    pub fn has_view(&self) -> bool {
        self.attachments
            .iter()
            .any(|attachment| attachment.kind == FeedbackAttachmentKind::ViewScreenshot)
    }

    pub fn has_logs(&self) -> bool {
        self.attachments.iter().any(|attachment| attachment.kind == FeedbackAttachmentKind::Logs)
    }

    pub fn attachment_slots(&self) -> usize {
        FEEDBACK_MAX_ATTACHMENTS.saturating_sub(self.attachments.len())
    }

    pub fn add_image(&mut self, image: AttachedImage) -> Result<()> {
        self.add_attachment(image.attachment, image.thumbnail)
    }

    fn add_attachment(
        &mut self,
        attachment: FeedbackAttachment,
        thumbnail: Option<Arc<RenderImage>>,
    ) -> Result<()> {
        if self.attachments.len() >= FEEDBACK_MAX_ATTACHMENTS {
            return Err(Error::FeedbackAttachmentLimit { reason: ATTACHMENT_COUNT_REASON });
        }
        self.attachments.push(attachment);
        if let Err(error) = validate_attachments(&self.attachments) {
            self.attachments.pop();
            return Err(error);
        }
        self.thumbnails.push(thumbnail);
        Ok(())
    }

    pub fn add_logs(&mut self, text: String, attachment: FeedbackAttachment) -> Result<()> {
        self.add_attachment(attachment, None)?;
        self.log_lines = text.lines().map(str::to_owned).collect();
        Ok(())
    }

    pub fn remove_attachment(&mut self, index: usize) {
        if index >= self.attachments.len() {
            return;
        }
        let removed = self.attachments.remove(index);
        self.retired_thumbnails.extend(self.thumbnails.remove(index));
        if removed.kind == FeedbackAttachmentKind::Logs {
            self.log_lines.clear();
        }
    }

    fn remove_kind(&mut self, kind: FeedbackAttachmentKind) {
        if let Some(index) = self.attachments.iter().position(|attached| attached.kind == kind) {
            self.remove_attachment(index);
        }
    }

    pub fn remove_view(&mut self) {
        self.remove_kind(FeedbackAttachmentKind::ViewScreenshot);
    }

    pub fn remove_logs(&mut self) {
        self.remove_kind(FeedbackAttachmentKind::Logs);
    }

    pub fn pending(&self) -> FeedbackPending {
        self.pending
    }

    pub fn set_pending(&mut self, pending: FeedbackPending) {
        self.pending = pending;
    }

    pub fn locked(&self) -> bool {
        matches!(self.pending, FeedbackPending::Sending | FeedbackPending::Attaching)
    }

    pub fn uncertain(&self) -> bool {
        self.uncertain
    }

    pub fn mark_uncertain(&mut self, error: &Error) -> bool {
        let uncertain = matches!(error, Error::FeedbackDeliveryUncertain { .. });
        self.uncertain |= uncertain;
        uncertain
    }

    pub fn can_send(&self) -> bool {
        self.pending == FeedbackPending::Idle
            && self.kind.is_some()
            && !self.summary.trim().is_empty()
            && (self.anonymous || self.email_valid())
    }

    pub fn draft(&self) -> Option<FeedbackDraft> {
        let kind = self.kind.and_then(|index| self.kinds.get(index))?;
        let reporter = if self.anonymous {
            FeedbackReporter::Anonymous
        } else {
            FeedbackReporter::Named { email: self.email.clone() }
        };
        Some(FeedbackDraft {
            reporter,
            summary: self.summary.clone(),
            description: self.description.clone(),
            kind_id: kind.id.clone(),
            attachments: self.attachments.clone(),
        })
    }

    pub fn clear_draft(&mut self) {
        let kinds = std::mem::take(&mut self.kinds);
        let kind = self.kind;
        let remembered_email = std::mem::take(&mut self.remembered_email);
        let anonymous = self.anonymous;
        let retired_thumbnails = std::mem::take(&mut self.thumbnails)
            .into_iter()
            .flatten()
            .chain(self.take_retired_thumbnails())
            .collect();
        *self = Self::default();
        self.retired_thumbnails = retired_thumbnails;
        self.kinds = kinds;
        self.kind = kind;
        self.remembered_email = remembered_email;
        self.set_anonymous(anonymous);
    }
}
