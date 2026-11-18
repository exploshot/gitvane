use shared_errors::Result;
use shared_types::provider::{ProviderRepository, ProviderReviewSubmit};
use shared_types::review_draft_ipc::{AnchorStateDto, ReviewDraftDto, ReviewDraftVerdictDto};

use crate::copy;
use crate::model::review_actions::MAX_REVIEW_BODY_BYTES;
use crate::model::{CommentTarget, ReviewVerdict};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftBinding {
    pub pull_request_id: String,
    pub local_repository_id: String,
    pub repo_path: String,
}

#[derive(Debug, Clone)]
pub struct DraftSnapshot {
    pub binding: Option<DraftBinding>,
    pub draft: Option<ReviewDraftDto>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DraftPhase {
    #[default]
    Loading,
    Ready,
    Unlinked,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRow {
    pub location: String,
    pub body: String,
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftCommentEdit {
    Add(CommentTarget, String),
    Replace { id: String, body: String },
}

#[derive(Debug, Clone)]
pub struct DraftSave {
    pub binding: DraftBinding,
    pub draft: Option<ReviewDraftDto>,
    pub base_oid: Option<String>,
    pub head_oid: String,
    pub edit: DraftCommentEdit,
}

#[derive(Debug, Clone)]
pub struct DraftSubmit {
    pub binding: DraftBinding,
    pub draft: ReviewDraftDto,
    pub repository: ProviderRepository,
    pub number: u64,
    pub verdict: ReviewDraftVerdictDto,
    pub body: String,
    pub head_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ComposerSubject {
    New(CommentTarget),
    Existing(String),
}

#[derive(Debug)]
pub struct DraftComposer {
    subject: ComposerSubject,
    body: String,
    saving: bool,
}

impl DraftComposer {
    pub fn title(&self) -> &'static str {
        match self.subject {
            ComposerSubject::New(_) => copy::REVIEW_DRAFT_COMPOSER_NEW,
            ComposerSubject::Existing(_) => copy::REVIEW_DRAFT_COMPOSER_EDIT,
        }
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn set_body(&mut self, body: String) {
        self.body = body;
    }

    pub fn saving(&self) -> bool {
        self.saving
    }

    pub fn block(&self) -> Option<&'static str> {
        if self.body.len() > MAX_REVIEW_BODY_BYTES {
            Some(copy::REVIEW_BODY_TOO_LONG)
        } else if self.body.trim().is_empty() {
            Some(copy::REVIEW_DRAFT_BODY_REQUIRED)
        } else {
            None
        }
    }
}

#[derive(Debug, Default)]
pub struct ReviewDrafts {
    phase: DraftPhase,
    generation: u64,
    binding: Option<DraftBinding>,
    draft: Option<ReviewDraftDto>,
    composer: Option<DraftComposer>,
    busy: bool,
}

impl ReviewDrafts {
    pub fn begin_load(&mut self) -> u64 {
        self.generation += 1;
        if self.phase != DraftPhase::Ready {
            self.phase = DraftPhase::Loading;
        }
        self.generation
    }

    pub fn admits(&self, generation: u64) -> bool {
        generation == self.generation
    }

    pub fn apply(&mut self, generation: u64, snapshot: DraftSnapshot) {
        if !self.admits(generation) {
            return;
        }
        self.phase =
            if snapshot.binding.is_some() { DraftPhase::Ready } else { DraftPhase::Unlinked };
        self.binding = snapshot.binding;
        self.draft = snapshot.draft;
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        let admitted = self.admits(generation);
        if admitted {
            self.phase = DraftPhase::Failed;
        }
        admitted
    }

    pub fn phase(&self) -> DraftPhase {
        self.phase
    }

    pub fn count(&self) -> usize {
        self.draft.as_ref().map_or(0, |draft| draft.comments.len())
    }

    pub fn rows(&self) -> Vec<PendingRow> {
        self.draft
            .iter()
            .flat_map(|draft| draft.comments.iter())
            .map(|comment| PendingRow {
                location: copy::review_pending_location(&comment.path, comment.line_end),
                body: comment.body.clone(),
                stale: comment.anchor_state == AnchorStateDto::Stale,
            })
            .collect()
    }

    pub fn can_comment(&self) -> bool {
        self.phase == DraftPhase::Ready && !self.busy
    }

    pub fn compose(&mut self, target: CommentTarget) {
        if self.can_comment() && self.composer.is_none() {
            self.composer = Some(DraftComposer {
                subject: ComposerSubject::New(target),
                body: String::new(),
                saving: false,
            });
        }
    }

    pub fn edit(&mut self, index: usize) {
        if !self.can_comment() || self.composer.is_some() {
            return;
        }
        let Some(comment) = self.draft.as_ref().and_then(|draft| draft.comments.get(index)) else {
            return;
        };
        self.composer = Some(DraftComposer {
            subject: ComposerSubject::Existing(comment.id.clone()),
            body: comment.body.clone(),
            saving: false,
        });
    }

    pub fn composer(&self) -> Option<&DraftComposer> {
        self.composer.as_ref()
    }

    pub fn composer_mut(&mut self) -> Option<&mut DraftComposer> {
        self.composer.as_mut()
    }

    pub fn close_composer(&mut self) {
        if self.composer.as_ref().is_some_and(|composer| !composer.saving) {
            self.composer = None;
        }
    }

    pub fn begin_save(&mut self, base_oid: Option<String>, head_oid: String) -> Option<DraftSave> {
        let binding = self.binding.clone()?;
        let composer = self.composer.as_mut()?;
        if composer.saving || composer.block().is_some() {
            return None;
        }
        composer.saving = true;
        let body = composer.body.clone();
        let edit = match &composer.subject {
            ComposerSubject::New(target) => DraftCommentEdit::Add(target.clone(), body),
            ComposerSubject::Existing(id) => DraftCommentEdit::Replace { id: id.clone(), body },
        };
        Some(DraftSave { binding, draft: self.draft.clone(), base_oid, head_oid, edit })
    }

    pub fn finish_save(&mut self, outcome: Result<ReviewDraftDto>) -> Result<()> {
        if let Some(composer) = self.composer.as_mut() {
            composer.saving = false;
        }
        let draft = outcome?;
        self.draft = Some(draft);
        self.composer = None;
        Ok(())
    }

    pub fn begin_delete(&mut self, index: usize) -> Option<String> {
        if !self.can_comment() || self.composer.is_some() {
            return None;
        }
        let id = self.draft.as_ref()?.comments.get(index)?.id.clone();
        self.busy = true;
        Some(id)
    }

    pub fn finish_delete(&mut self, id: &str, outcome: Result<bool>) -> Result<()> {
        self.busy = false;
        outcome?;
        if let Some(draft) = self.draft.as_mut() {
            draft.comments.retain(|comment| comment.id != id);
        }
        Ok(())
    }

    pub fn begin_submit(
        &self,
        request: &ProviderReviewSubmit,
        verdict: ReviewVerdict,
    ) -> Option<DraftSubmit> {
        let draft = self.draft.clone().filter(|draft| !draft.comments.is_empty())?;
        Some(DraftSubmit {
            binding: self.binding.clone()?,
            draft,
            repository: request.repository.clone(),
            number: request.number,
            verdict: verdict.draft_verdict(),
            body: request.body.clone(),
            head_oid: request.expected_head.clone(),
        })
    }
}
