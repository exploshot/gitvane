use std::collections::HashSet;

use gitvane_core::review_drafts::AnchorBase;
use gpui::SharedString;
use shared_errors::{Error, Result};
use shared_types::DiffSide;
use shared_types::outbox::OutboxState;
use shared_types::provider::{ProviderRepository, ProviderReviewSubmit};
use shared_types::review_draft_ipc::{
    AnchorStateDto, DraftCommentDto, ReviewDraftDto, ReviewDraftVerdictDto,
};

use crate::copy;
use crate::model::review_actions::{MAX_REVIEW_BODY_BYTES, refused};
use crate::model::{
    CardNote, CommentTarget, ReviewVerdict, ThreadAnchor, ThreadComposeKind, draft_lines,
    suggestion_block,
};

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
    pub unsettled: Option<Error>,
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
    pub id: String,
    pub location: String,
    pub body: String,
    pub stale: bool,
    pub on_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftCommentEdit {
    Add(CommentTarget, String),
    Replace { id: String, body: String },
}

#[derive(Debug, Clone)]
pub struct DraftSave {
    pub binding: DraftBinding,
    pub base_oid: Option<String>,
    pub head_oid: String,
    pub anchor_base: AnchorBase,
    pub edit: DraftCommentEdit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftRecovery {
    Unconfirmed,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftRecoveryAction {
    Reconcile,
    Confirm,
    Reopen,
    Discard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingControls {
    pub recovery: Option<DraftRecovery>,
    pub discard_armed: bool,
    pub busy: bool,
    pub discardable: bool,
}

impl PendingControls {
    pub fn discard_label(&self) -> ::texts::Text {
        match self.discard_armed {
            true => copy::REVIEW_PENDING_DISCARD_CONFIRM,
            false => copy::REVIEW_PENDING_DISCARD,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DraftRecoveryRequest {
    pub binding: DraftBinding,
    pub review_draft_id: String,
    pub action: DraftRecoveryAction,
    pub repository: ProviderRepository,
    pub number: u64,
}

#[derive(Debug, Clone)]
pub enum SubmitRoute {
    Plain,
    Draft(Box<DraftSubmit>),
    Refused(&'static str),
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
    pub on_file: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerSurface {
    Dialog,
    Diff,
}

#[derive(Debug)]
pub struct DraftComposer {
    surface: ComposerSurface,
    title: String,
    target: CommentTarget,
    head: String,
    pub body: String,
    saving: bool,
}

#[derive(Debug)]
struct InlineEdit {
    id: String,
    buffer: String,
}

fn body_refusal(body: &str) -> Option<::texts::Text> {
    if body.len() > MAX_REVIEW_BODY_BYTES {
        Some(copy::REVIEW_BODY_TOO_LONG)
    } else if body.trim().is_empty() {
        Some(copy::REVIEW_DRAFT_BODY_REQUIRED)
    } else {
        None
    }
}

impl DraftComposer {
    pub fn anchor(&self) -> ThreadAnchor {
        self.target.anchor()
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn thread_kind(&self) -> ThreadComposeKind {
        self.target.thread_kind()
    }

    pub fn target(&self) -> &CommentTarget {
        &self.target
    }

    pub fn append_suggestion(&mut self, lines: &[String]) {
        if self.saving {
            return;
        }
        if !self.body.is_empty() && !self.body.ends_with('\n') {
            self.body.push('\n');
        }
        self.body.push_str(&suggestion_block(lines));
    }

    pub fn saving(&self) -> bool {
        self.saving
    }

    fn written(&self) -> bool {
        !self.body.trim().is_empty()
    }

    pub fn block(&self) -> Option<&'static str> {
        body_refusal(&self.body).map(|text| text.as_str())
    }
}

#[derive(Debug, Default)]
pub struct ReviewDrafts {
    saving: bool,
    phase: DraftPhase,
    generation: u64,
    binding: Option<DraftBinding>,
    draft: Option<ReviewDraftDto>,
    locations: Vec<CommentTarget>,
    composer: Option<DraftComposer>,
    inline: Option<InlineEdit>,
    held_composers: Vec<(CommentTarget, String, String)>,
    held_edits: Vec<InlineEdit>,
    reported_failure: Option<String>,
    busy: bool,
    loading: bool,
    reload_pending: bool,
    discard_armed: bool,
    on_file: HashSet<String>,
}

impl ReviewDrafts {
    pub fn begin_load(&mut self) -> Option<u64> {
        if self.busy {
            self.reload_pending = true;
            return None;
        }
        self.reload_pending = false;
        self.discard_armed = false;
        self.generation += 1;
        self.loading = true;
        if self.phase != DraftPhase::Ready {
            self.phase = DraftPhase::Loading;
        }
        Some(self.generation)
    }

    pub fn admits(&self, generation: u64) -> bool {
        generation == self.generation
    }

    pub fn apply(&mut self, generation: u64, snapshot: DraftSnapshot) -> Result<Vec<String>> {
        if !self.admits(generation) {
            return Ok(Vec::new());
        }
        let locations = draft_locations(snapshot.draft.as_ref())?;
        self.loading = false;
        self.discard_armed = false;
        self.phase =
            if snapshot.binding.is_some() { DraftPhase::Ready } else { DraftPhase::Unlinked };
        self.binding = snapshot.binding;
        self.draft = snapshot.draft;
        self.locations = locations;
        let mut lost = self.prune_held_edits();
        let draft = self.draft.as_ref();
        self.on_file.retain(|id| {
            draft.is_some_and(|draft| {
                draft.comments.iter().any(|comment| comment.id == *id && is_stale(comment))
            })
        });
        let gone = self.inline.take_if(|edit| {
            !draft.is_some_and(|draft| draft.comments.iter().any(|comment| comment.id == edit.id))
        });
        lost.extend(gone.map(|edit| edit.buffer));
        Ok(lost)
    }

    fn prune_held_edits(&mut self) -> Vec<String> {
        let draft = self.draft.as_ref();
        let (kept, lost): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.held_edits).into_iter().partition(|held| {
                draft
                    .is_some_and(|draft| draft.comments.iter().any(|comment| comment.id == held.id))
            });
        self.held_edits = kept;
        lost.into_iter().map(|edit| edit.buffer).collect()
    }

    pub fn new_failure(&mut self, failure: Option<&Error>) -> bool {
        let failure = failure.map(ToString::to_string);
        let new = failure.is_some() && failure != self.reported_failure;
        self.reported_failure = failure;
        new
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        let admitted = self.admits(generation);
        if admitted {
            self.loading = false;
            self.phase = DraftPhase::Failed;
        }
        admitted
    }

    pub fn checkout_path(&self) -> Option<&str> {
        self.binding.as_ref().map(|binding| binding.repo_path.as_str())
    }

    pub fn phase(&self) -> DraftPhase {
        self.phase
    }

    pub fn count(&self) -> usize {
        self.draft.as_ref().map_or(0, |draft| draft.comments.len())
    }

    pub fn notes_on(&self, path: &str, range: (u32, u32)) -> Vec<CardNote> {
        self.located_comments()
            .filter(|(comment, _)| !is_stale(comment))
            .filter(|(_, location)| location.path == path && location.side == DiffSide::New)
            .filter(|(_, location)| line_in(range, i64::from(location.line)))
            .map(|(comment, location)| CardNote {
                line: i64::from(location.line),
                author: SharedString::from(copy::CONSTELLATION_NOTE_PENDING),
                body: SharedString::from(comment.body.clone()),
            })
            .collect()
    }

    fn located_comments(&self) -> impl Iterator<Item = (&DraftCommentDto, &CommentTarget)> {
        self.draft.iter().flat_map(|draft| &draft.comments).zip(&self.locations)
    }

    pub fn comment_paths(&self) -> Vec<&str> {
        self.located_comments().map(|(_, location)| location.path.as_str()).collect()
    }

    pub fn rows(&self) -> Vec<PendingRow> {
        self.located_comments()
            .map(|(comment, location)| {
                pending_row(comment, location, self.on_file.contains(&comment.id))
            })
            .collect()
    }

    pub fn toggle_on_file(&mut self, index: usize) {
        let comment = self.draft.as_ref().and_then(|draft| draft.comments.get(index));
        let Some(comment) = comment.filter(|comment| !self.busy && is_stale(comment)) else {
            return;
        };
        if !self.on_file.remove(&comment.id) {
            self.on_file.insert(comment.id.clone());
        }
    }

    pub fn needs_placing(&self, shown: &str) -> bool {
        self.draft.as_ref().is_some_and(|draft| {
            draft.state == OutboxState::Queued
                && !draft.comments.is_empty()
                && (draft.head_oid != shown || draft.comments.iter().any(is_stale))
        })
    }

    pub fn can_comment(&self) -> bool {
        self.phase == DraftPhase::Ready
            && !self.busy
            && self.draft.as_ref().is_none_or(|draft| draft.state == OutboxState::Queued)
    }

    fn start_mutation(&mut self) {
        self.busy = true;
        self.discard_armed = false;
        if self.loading {
            self.loading = false;
            self.reload_pending = true;
        }
        self.generation += 1;
    }

    pub fn take_reload(&mut self) -> bool {
        !self.busy && std::mem::take(&mut self.reload_pending)
    }

    pub fn finish_operation(&mut self) {
        self.busy = false;
        self.reload_pending = true;
    }

    pub fn recovery(&self) -> Option<DraftRecovery> {
        if self.phase != DraftPhase::Ready {
            return None;
        }
        let draft = self.draft.as_ref()?;
        match draft.state {
            OutboxState::Uncertain => Some(DraftRecovery::Unconfirmed),
            OutboxState::Sending if !self.busy => Some(DraftRecovery::Interrupted),
            _ => None,
        }
    }

    pub fn controls(&self) -> PendingControls {
        PendingControls {
            recovery: self.recovery(),
            discard_armed: self.discard_armed,
            busy: self.busy,
            discardable: self.recovery_refusal().is_none(),
        }
    }

    pub fn recovery_refusal(&self) -> Option<::texts::Text> {
        if self.busy {
            Some(copy::REVIEW_DRAFT_BUSY)
        } else if self.phase != DraftPhase::Ready {
            Some(copy::REVIEW_DRAFT_NOT_READY)
        } else if self.composer.is_some() || self.inline.is_some() {
            Some(copy::REVIEW_DRAFT_COMPOSER_OPEN)
        } else {
            None
        }
    }

    pub fn save_refusal(&self) -> Option<&'static str> {
        let body = match (&self.composer, &self.inline) {
            (Some(composer), _) => composer.body.as_str(),
            (None, edit) => edit.as_ref()?.buffer.as_str(),
        };
        match self.edit_refusal() {
            Some(reason) => Some(reason),
            None => body_refusal(body).map(|text| text.as_str()),
        }
    }

    fn edit_refusal(&self) -> Option<&'static str> {
        if self.busy {
            Some(copy::REVIEW_DRAFT_BUSY.as_str())
        } else if self.phase != DraftPhase::Ready {
            Some(copy::REVIEW_DRAFT_NOT_READY.as_str())
        } else if !self.can_comment() {
            Some(copy::REVIEW_DRAFT_LOCKED)
        } else {
            None
        }
    }

    pub fn begin_recovery(
        &mut self,
        action: DraftRecoveryAction,
        repository: ProviderRepository,
        number: u64,
    ) -> Result<Option<DraftRecoveryRequest>> {
        if let Some(reason) = self.recovery_refusal() {
            return Err(refused(reason.as_str()));
        }
        if action == DraftRecoveryAction::Discard && !self.discard_armed {
            self.discard_armed = true;
            return Ok(None);
        }
        let review_draft_id = self
            .draft
            .as_ref()
            .ok_or_else(|| refused(copy::REVIEW_DRAFT_NOT_READY.as_str()))?
            .id
            .clone();
        let binding =
            self.binding.clone().ok_or_else(|| refused(copy::REVIEW_DRAFT_NOT_READY.as_str()))?;
        self.start_mutation();
        Ok(Some(DraftRecoveryRequest { binding, review_draft_id, action, repository, number }))
    }

    pub fn compose(&mut self, target: CommentTarget, surface: ComposerSurface, head: String) {
        if self.can_comment() && self.composer.is_none() && self.inline.is_none() {
            let held =
                self.held_composers.iter().position(|(held, at, _)| *held == target && *at == head);
            let body = match held {
                Some(index) => self.held_composers.remove(index).2,
                None => String::new(),
            };
            self.composer = Some(DraftComposer {
                surface,
                title: copy::review_draft_composer_title(copy::review_pending_location(
                    &target.path,
                    target.first,
                    target.line,
                )),
                target,
                head,
                body,
                saving: false,
            });
        }
    }

    pub fn begin_inline_edit(&mut self, index: usize) {
        if !self.can_comment() || self.composer.is_some() || self.inline.is_some() {
            return;
        }
        let Some(comment) = self.draft.as_ref().and_then(|draft| draft.comments.get(index)) else {
            return;
        };
        self.inline = Some(match self.held_edits.iter().position(|held| held.id == comment.id) {
            Some(index) => self.held_edits.remove(index),
            None => InlineEdit { id: comment.id.clone(), buffer: comment.body.clone() },
        });
    }

    pub fn hold_composer(&mut self) {
        if let Some(composer) = self.composer.as_ref()
            && !composer.saving
            && composer.written()
        {
            self.held_composers
                .retain(|(held, at, _)| *held != composer.target || *at != composer.head);
            self.held_composers.push((
                composer.target.clone(),
                composer.head.clone(),
                composer.body.clone(),
            ));
        }
        self.close_composer();
    }

    pub fn hold_inline_edit(&mut self) {
        if !self.busy
            && self.unsaved_text()
            && let Some(edit) = self.inline.take()
        {
            self.held_edits.push(edit);
        }
        self.cancel_inline_edit();
    }

    pub fn held_text(&self) -> bool {
        !self.held_composers.is_empty() || !self.held_edits.is_empty()
    }

    pub fn inline_edit(&self) -> Option<(usize, &str, Option<&'static str>)> {
        let edit = self.inline.as_ref()?;
        let index =
            self.draft.as_ref()?.comments.iter().position(|comment| comment.id == edit.id)?;
        Some((index, edit.buffer.as_str(), body_refusal(&edit.buffer).map(|text| text.as_str())))
    }

    pub fn set_inline_buffer(&mut self, buffer: String) {
        if let Some(edit) = self.inline.as_mut() {
            edit.buffer = buffer;
        }
    }

    pub fn cancel_inline_edit(&mut self) {
        if !self.busy {
            self.inline = None;
        }
    }

    pub fn inline_open(&self) -> bool {
        self.inline.is_some()
    }

    pub fn editing(&self) -> bool {
        self.composer.is_some() || self.inline.is_some()
    }

    pub fn unsent_comment(&self) -> bool {
        self.diff_composer().is_some_and(|composer| !composer.saving && composer.written())
    }

    pub fn unsaved_text(&self) -> bool {
        let edited = self.inline.as_ref().is_some_and(|edit| {
            let mut comments = self.draft.iter().flat_map(|draft| &draft.comments);
            comments.any(|comment| comment.id == edit.id && comment.body != edit.buffer)
        });
        edited || self.composer.as_ref().is_some_and(DraftComposer::written)
    }

    pub fn unkeepable_text(&self) -> bool {
        let body = match (&self.composer, &self.inline) {
            (Some(composer), _) => Some(composer.body.as_str()),
            (None, edit) => edit.as_ref().map(|edit| edit.buffer.as_str()),
        };
        self.unsaved_text() && body.and_then(body_refusal).is_some()
    }

    pub fn typed_texts(&self) -> impl Iterator<Item = &str> {
        let composed = self.composer.iter().map(|composer| composer.body.as_str());
        let edited = self.inline.iter().chain(&self.held_edits).map(|edit| edit.buffer.as_str());
        composed.chain(edited).chain(self.held_composers.iter().map(|held| held.2.as_str()))
    }

    pub fn drop_unsaved_text(&mut self) {
        self.composer = None;
        self.inline = None;
        self.held_composers.clear();
        self.held_edits.clear();
    }

    pub fn composer(&self) -> Option<&DraftComposer> {
        self.composer.as_ref()
    }

    pub fn dialog_composer(&self) -> Option<&DraftComposer> {
        self.composer().filter(|composer| composer.surface == ComposerSurface::Dialog)
    }

    pub fn diff_composer(&self) -> Option<&DraftComposer> {
        self.composer().filter(|composer| composer.surface == ComposerSurface::Diff)
    }

    pub fn draft_marks(&self) -> Vec<ThreadAnchor> {
        self.located_comments()
            .filter(|(comment, location)| {
                location.first != location.line && comment.anchor_state != AnchorStateDto::Stale
            })
            .map(|(_, location)| location.anchor())
            .collect()
    }

    pub fn composer_mut(&mut self) -> Option<&mut DraftComposer> {
        self.composer.as_mut()
    }

    pub fn close_composer(&mut self) {
        if self.composer.as_ref().is_some_and(|composer| !composer.saving) {
            self.composer = None;
        }
    }

    pub fn saving(&self) -> bool {
        self.saving
    }

    pub fn begin_save(&mut self, base_oid: Option<String>, head_oid: String) -> Result<DraftSave> {
        let mut head_oid = head_oid;
        if let Some(reason) = self.save_refusal() {
            return Err(refused(reason));
        }
        let binding =
            self.binding.clone().ok_or_else(|| refused(copy::REVIEW_DRAFT_NOT_READY.as_str()))?;
        let edit = match (self.composer.as_mut(), self.inline.as_ref()) {
            (Some(composer), _) => {
                if composer.saving {
                    return Err(refused(copy::REVIEW_DRAFT_BUSY.as_str()));
                }
                composer.saving = true;
                head_oid.clone_from(&composer.head);
                DraftCommentEdit::Add(composer.target.clone(), composer.body.clone())
            }
            (None, Some(edit)) => {
                DraftCommentEdit::Replace { id: edit.id.clone(), body: edit.buffer.clone() }
            }
            (None, None) => return Err(refused(copy::REVIEW_DRAFT_NOTHING_TO_SAVE.as_str())),
        };
        self.start_mutation();
        self.saving = true;
        Ok(DraftSave { binding, base_oid, head_oid, anchor_base: AnchorBase::Draft, edit })
    }

    pub fn finish_save(&mut self, outcome: Result<ReviewDraftDto>) -> Result<Vec<String>> {
        self.busy = false;
        self.saving = false;
        if let Some(composer) = self.composer.as_mut() {
            composer.saving = false;
        }
        let draft = outcome?;
        self.composer = None;
        self.inline.take_if(|edit| {
            !draft
                .comments
                .iter()
                .any(|comment| comment.id == edit.id && comment.body != edit.buffer)
        });
        self.draft = Some(draft);
        let lost = self.prune_held_edits();
        self.locations.clear();
        self.locations = draft_locations(self.draft.as_ref()).inspect_err(|_| {
            self.phase = DraftPhase::Failed;
            self.inline = None;
        })?;
        Ok(lost)
    }

    pub fn begin_delete(&mut self, index: usize) -> Result<String> {
        if let Some(reason) = self.edit_refusal() {
            return Err(refused(reason));
        }
        if self.editing() {
            return Err(refused(copy::REVIEW_DRAFT_COMPOSER_OPEN.as_str()));
        }
        let id = self
            .draft
            .as_ref()
            .and_then(|draft| draft.comments.get(index))
            .ok_or_else(|| refused(copy::REVIEW_DRAFT_COMMENT_MISSING.as_str()))?
            .id
            .clone();
        self.start_mutation();
        Ok(id)
    }

    pub fn finish_delete(&mut self, id: &str, outcome: Result<bool>) -> Result<()> {
        self.busy = false;
        outcome?;
        let draft =
            self.draft.as_mut().ok_or_else(|| refused(copy::REVIEW_DRAFT_NOT_READY.as_str()))?;
        let index = draft
            .comments
            .iter()
            .position(|comment| comment.id == id)
            .ok_or_else(|| refused(copy::REVIEW_DRAFT_COMMENT_MISSING.as_str()))?;
        draft.comments.remove(index);
        self.locations.remove(index);
        self.held_edits.retain(|held| held.id != id);
        Ok(())
    }

    pub fn begin_submit(
        &mut self,
        request: &ProviderReviewSubmit,
        verdict: ReviewVerdict,
    ) -> SubmitRoute {
        if self.busy {
            return SubmitRoute::Refused(copy::REVIEW_DRAFT_BUSY.as_str());
        }
        let route = self.submit_route(request, verdict);
        if !matches!(route, SubmitRoute::Refused(_)) {
            self.start_mutation();
        }
        route
    }

    fn submit_route(&self, request: &ProviderReviewSubmit, verdict: ReviewVerdict) -> SubmitRoute {
        match self.phase {
            DraftPhase::Loading | DraftPhase::Failed => {
                return SubmitRoute::Refused(copy::REVIEW_DRAFT_NOT_READY.as_str());
            }
            DraftPhase::Unlinked => return SubmitRoute::Plain,
            DraftPhase::Ready => {}
        }
        let (binding, draft) = (self.binding.as_ref(), self.draft.as_ref());
        snapshot_route(binding, draft, request, verdict, &self.on_file)
    }
}

impl SubmitRoute {
    pub fn sent_rows(&self) -> Result<Vec<PendingRow>> {
        let Self::Draft(plan) = self else {
            return Ok(Vec::new());
        };
        let locations = draft_locations(Some(&plan.draft))?;
        let comments = plan.draft.comments.iter().zip(&locations);
        Ok(comments
            .map(|(comment, location)| {
                pending_row(comment, location, plan.on_file.contains(&comment.id))
            })
            .collect())
    }

    pub fn changed_drafts(&self, shown: &[PendingRow]) -> Result<Option<Vec<PendingRow>>> {
        if matches!(self, Self::Refused(_)) {
            return Ok(None);
        }
        let rows = self.sent_rows()?;
        Ok((rows != shown).then_some(rows))
    }
}

fn is_stale(comment: &DraftCommentDto) -> bool {
    comment.anchor_state == AnchorStateDto::Stale
}

fn pending_row(comment: &DraftCommentDto, location: &CommentTarget, on_file: bool) -> PendingRow {
    PendingRow {
        id: comment.id.clone(),
        location: copy::review_pending_location(&location.path, location.first, location.line),
        body: comment.body.clone(),
        stale: is_stale(comment),
        on_file,
    }
}

pub fn snapshot_route(
    binding: Option<&DraftBinding>,
    draft: Option<&ReviewDraftDto>,
    request: &ProviderReviewSubmit,
    verdict: ReviewVerdict,
    on_file: &HashSet<String>,
) -> SubmitRoute {
    let Some(draft) = draft else {
        return SubmitRoute::Plain;
    };
    if draft.state != OutboxState::Queued {
        return SubmitRoute::Refused(copy::REVIEW_DRAFT_LOCKED);
    }
    if draft.comments.is_empty() {
        return SubmitRoute::Plain;
    }
    if draft.head_oid != request.expected_head {
        return SubmitRoute::Refused(copy::REVIEW_DRAFT_HEAD_MOVED);
    }
    if draft.comments.iter().any(|comment| is_stale(comment) && !on_file.contains(&comment.id)) {
        return SubmitRoute::Refused(copy::REVIEW_DRAFT_STALE_UNDECIDED);
    }
    let Some(binding) = binding.cloned() else {
        return SubmitRoute::Refused(copy::REVIEW_DRAFT_NOT_READY.as_str());
    };
    SubmitRoute::Draft(Box::new(DraftSubmit {
        binding,
        draft: draft.clone(),
        repository: request.repository.clone(),
        number: request.number,
        verdict: verdict.draft_verdict(),
        body: request.body.clone(),
        head_oid: request.expected_head.clone(),
        on_file: on_file.iter().cloned().collect(),
    }))
}

pub fn line_in((start, end): (u32, u32), line: i64) -> bool {
    (i64::from(start)..=i64::from(end)).contains(&line)
}

fn draft_locations(draft: Option<&ReviewDraftDto>) -> Result<Vec<CommentTarget>> {
    draft
        .into_iter()
        .flat_map(|draft| &draft.comments)
        .map(|comment| {
            let (first, line) = draft_lines(comment.line_start, comment.line_end)?;
            Ok(CommentTarget { path: comment.path.clone(), side: comment.side, first, line })
        })
        .collect()
}
