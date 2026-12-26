use super::*;
use crate::model::{DraftCommentEdit, discard_capture};
use crate::views::repository::discard::{push_discard, push_restored, restore_discard_action};
use gitvane_core::review_drafts::AnchorBase;
use workspace_runtime::mutations::MutationOperation;

impl ReviewView {
    pub(super) fn range_gesture(&mut self, gesture: RangeGesture, cx: &mut Context<Self>) {
        if self.draft_saving() {
            return;
        }
        if gesture == RangeGesture::Clear {
            self.autoscroll_at = None;
            self.keep_draft_composer(cx);
            cx.notify();
        } else {
            let target = self.model.diff_mut().range_gesture(gesture);
            self.compose(target, ComposerSurface::Diff, cx);
        }
        self.sync_escape_watch(cx);
    }

    pub(super) fn card_range_gesture(&mut self, gesture: RangeGesture, cx: &mut Context<Self>) {
        if self.draft_saving() {
            return;
        }
        let source = CardLines { constellation: &self.constellation, hunks: &self.card_hunks };
        let target = self.card_range.apply(&source, gesture);
        self.compose(target, ComposerSurface::Dialog, cx);
        self.sync_escape_watch(cx);
    }

    pub(super) fn range_held(&self) -> bool {
        self.model.diff().range_held() || self.card_range.held()
    }

    pub(super) fn draft_saving(&self) -> bool {
        self.drafts.saving()
    }

    pub(super) fn refuse_open_edit(
        &mut self,
        summary: &'static str,
        cx: &mut Context<Self>,
    ) -> bool {
        let open = self.drafts.inline_open() || self.draft_saving();
        if open {
            let error = Error::Validation { reason: copy::REVIEW_DRAFT_COMPOSER_OPEN.to_owned() };
            self.report(summary, &error, cx);
        }
        open
    }

    pub(super) fn compose(
        &mut self,
        target: Option<CommentTarget>,
        surface: ComposerSurface,
        cx: &mut Context<Self>,
    ) {
        if target.is_some() && self.refuse_open_edit(copy::REVIEW_DRAFT_SAVE_FAILED, cx) {
            return;
        }
        let target = target.filter(|_| self.drafts.can_comment());
        if let (Some(target), Some(head)) = (target, self.current_head()) {
            self.drafts.compose(target, surface, head);
            self.held_composes.refill(self.drafts.composer_mut());
            self.model.form_mut().dismiss();
            self.drafts_changed();
        }
        cx.notify();
    }

    pub(super) fn card_notes(&self, unit: &WalkUnit) -> Vec<CardNote> {
        let Some(range) = unit.lines else {
            return Vec::new();
        };
        self.drafts.notes_on(&unit.path, range)
    }

    pub(super) fn card_threads(&self, unit: &WalkUnit) -> Vec<CardThread> {
        match unit.lines {
            Some(range) => self.model.threads_on(&unit.path, range),
            None => Vec::new(),
        }
    }

    pub(super) fn card_review(&self, unit: &WalkUnit) -> CardReview {
        CardReview {
            progress: self
                .model
                .marks_available()
                .then(|| self.model.marks().progress(&unit.nodes)),
            notes: self.card_notes(unit),
            threads: self.card_threads(unit),
            saving: self.saving_marks,
            range: self.card_range,
        }
    }

    fn revert_target(&self) -> Option<DiffTarget> {
        let request = self.model.request()?;
        let new_sha = request.head_oid.clone();
        Some(match self.model.shown_base() {
            Some(old_sha) => DiffTarget::TreeToTree { old_sha: old_sha.to_owned(), new_sha },
            None => DiffTarget::EmptyTreeToTree { new_sha },
        })
    }

    fn revert_hunk(&mut self, file: usize, hunk: Option<usize>, cx: &mut Context<Self>) {
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            return;
        };
        let operation = self
            .revert_target()
            .and_then(|target| self.model.diff().revert_change_operation(&target, file, hunk));
        let Some(operation) = operation else {
            return;
        };
        let (job, failure) = if hunk.is_some() {
            (copy::JOB_REVERTING_HUNK, copy::HUNK_REVERT_FAILED)
        } else {
            (copy::JOB_REVERTING_FILE, copy::FILE_REVERT_FAILED)
        };
        let reverting = self.runtime.mutate_all(path.clone(), vec![operation]);
        self.spawn_tracked(job, reverting, cx, move |view, outcome, cx| match outcome {
            Ok(results) => {
                if let Some(capture) = discard_capture(&results) {
                    let action = capture.discard_id.clone().map(|id| {
                        let (messages, jobs) = (view.messages.clone(), view.jobs.clone());
                        restore_discard_action(messages, jobs, id, path, Self::restore_discard, cx)
                    });
                    let summary = copy::FILE_REVERTED_MESSAGE.to_owned();
                    push_discard(&view.messages, summary, &capture, action, cx);
                }
            }
            Err(error) => view.report(failure, &error, cx),
        });
    }

    fn restore_discard(&mut self, id: String, path: PathBuf, cx: &mut Context<Self>) {
        let restoring =
            self.runtime.mutate_all(path, vec![MutationOperation::RestoreDiscard { id }]);
        self.spawn_tracked(copy::JOB_RESTORING_DISCARD, restoring, cx, |view, outcome, cx| {
            match outcome {
                Ok(results) => {
                    push_restored(&view.messages, results, cx);
                }
                Err(error) => view.report(copy::RESTORE_DISCARD_FAILED, &error, cx),
            }
        });
    }

    pub(super) fn revert_action(&self, cx: &mut Context<Self>) -> Option<HunkAction> {
        let entity = cx.entity();
        (self.linked.is_some() && self.revert_target().is_some())
            .then(|| revert_hunk_action(entity, Self::revert_hunk))
    }

    pub(super) fn save_draft_comment(&mut self, announce: bool, cx: &mut Context<Self>) {
        let Some(head) = self.current_head() else {
            return self.save_failed();
        };
        let base = self.model.request().and_then(|request| request.base_oid.clone());
        let mut save = match self.drafts.begin_save(base, head) {
            Ok(save) => save,
            Err(error) => {
                self.save_failed();
                return self.report(copy::REVIEW_DRAFT_SAVE_FAILED, &error, cx);
            }
        };
        if let DraftCommentEdit::Add(target, _) = &save.edit
            && let Some(merge_base) = self.model.merge_base_of(&target.path)
        {
            save.anchor_base = AnchorBase::Shown(merge_base.to_owned());
        }
        let saving =
            self.runtime.save_review_draft_comment(self.model.target().workspace_review(), save);
        self.spawn_tracked(copy::JOB_SAVING_REVIEW_DRAFT, saving, cx, move |view, outcome, cx| {
            let added = view.drafts.composer().is_some();
            let resave = match view.drafts.finish_save(outcome) {
                Ok(lost) => {
                    view.report_lost_edits(lost, cx);
                    if announce {
                        view.messages.update(cx, |messages, cx| {
                            messages.push(copy::REVIEW_DRAFT_KEPT, None, cx)
                        });
                    }
                    if added {
                        view.model.diff_mut().clear_range();
                        view.card_range.clear();
                    }
                    view.drafts.inline_open()
                }
                Err(error) => {
                    view.save_failed();
                    view.report(copy::REVIEW_DRAFT_SAVE_FAILED, &error, cx);
                    false
                }
            };
            view.drafts_changed();
            view.reload_drafts_if_pending(cx);
            if resave {
                view.save_draft_comment(announce, cx);
            } else if std::mem::take(&mut view.leaving) {
                cx.emit(ReviewEvent::Cleared);
            }
        });
    }

    fn save_failed(&mut self) {
        self.confirming_discard |= std::mem::take(&mut self.leaving);
    }

    pub(super) fn delete_draft_comment(&mut self, index: usize, cx: &mut Context<Self>) {
        let id = match self.drafts.begin_delete(index) {
            Ok(id) => id,
            Err(error) => return self.report(copy::REVIEW_DRAFT_DELETE_FAILED, &error, cx),
        };
        let deleting = self.runtime.delete_review_draft_comment(id.clone());
        self.spawn_tracked(
            copy::JOB_DELETING_REVIEW_DRAFT,
            deleting,
            cx,
            move |view, outcome, cx| {
                if let Err(error) = view.drafts.finish_delete(&id, outcome) {
                    view.report(copy::REVIEW_DRAFT_DELETE_FAILED, &error, cx);
                }
                view.drafts_changed();
                view.reload_drafts_if_pending(cx);
            },
        );
    }

    pub(super) fn recover_draft(&mut self, action: DraftRecoveryAction, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_DRAFT_RECOVERY_FAILED, cx) else {
            return;
        };
        let number = self.model.target().number;
        let request = match self.drafts.begin_recovery(action, repository, number) {
            Ok(Some(request)) => request,
            Ok(None) => return,
            Err(error) => return self.report(copy::REVIEW_DRAFT_RECOVERY_FAILED, &error, cx),
        };
        let recovering = self.runtime.recover_review_draft(request);
        self.spawn_tracked(
            copy::JOB_RECOVERING_REVIEW_DRAFT,
            recovering,
            cx,
            |view, outcome, cx| {
                view.drafts.finish_operation();
                match outcome {
                    Ok(Some(detail)) => view.messages.update(cx, |messages, cx| {
                        messages.push_lines(
                            MessageSeverity::Info,
                            copy::REVIEW_DRAFT_RECONCILED,
                            &[detail],
                            cx,
                        )
                    }),
                    Ok(None) => {}
                    Err(error) => view.report(copy::REVIEW_DRAFT_RECOVERY_FAILED, &error, cx),
                }
                view.reload_drafts_if_pending(cx);
            },
        );
    }

    pub(super) fn drafts_changed(&mut self) {
        let optional = self.drafts.count() > 0;
        self.model.form_mut().set_summary_optional(optional);
        self.model.diff_mut().set_draft_marks(self.drafts.draft_marks());
        let anchor = self.drafts.diff_composer().map(DraftComposer::anchor);
        self.model.diff_mut().set_composer(anchor);
    }

    pub(super) fn cancel_draft_composer(&mut self, cx: &mut Context<Self>) {
        self.drafts.close_composer();
        if self.drafts.composer().is_none() {
            self.model.diff_mut().clear_range();
            self.card_range.clear();
        }
        self.drafts_changed();
        self.sync_escape_watch(cx);
    }

    pub(super) fn keep_draft_composer(&mut self, cx: &mut Context<Self>) {
        if self.drafts.unsent_comment() {
            self.save_draft_comment(true, cx);
        } else {
            self.cancel_draft_composer(cx);
        }
    }

    pub(super) fn unsaved(&self) -> UnsavedWork {
        let mut work = UnsavedWork::of_review(
            &self.drafts,
            self.current_head().is_some(),
            self.thread_compose.as_ref(),
            self.model.form(),
            &self.bar,
        );
        work.hold(self.held_composes.titles());
        let text = self.text_editor.holds_text().then_some(copy::REVIEW_UNSENT_PULL_REQUEST_TEXT);
        work.hold(text);
        work
    }

    pub(crate) fn typed_texts(&self) -> Vec<String> {
        let mut texts: Vec<String> = self
            .drafts
            .typed_texts()
            .chain(self.thread_compose.iter().map(ThreadCompose::body))
            .chain(self.held_composes.bodies())
            .chain([self.model.form().body()])
            .chain(self.bar.typed_texts())
            .chain(self.text_editor.typed_texts())
            .map(str::to_owned)
            .collect();
        texts.sort_unstable();
        texts
    }

    pub(crate) fn guard_unsent_text(&mut self, given_up: bool, cx: &mut Context<Self>) -> bool {
        let work = self.unsaved();
        if work.is_empty() || given_up && self.given_up_texts == self.typed_texts() {
            return true;
        }
        if work.saveable() {
            self.leaving = true;
            if !self.drafts.saving() {
                self.save_draft_comment(true, cx);
            }
        } else {
            self.confirming_discard = true;
        }
        cx.notify();
        false
    }

    pub(crate) fn drop_given_up_text(&mut self, cx: &mut Context<Self>) {
        self.thread_compose = None;
        self.text_editor.discard();
        self.held_composes.clear();
        self.model.form_mut().close();
        self.bar.discard_unsent_text();
        self.drafts.drop_unsaved_text();
        self.cancel_draft_composer(cx);
    }

    pub(super) fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(verdict) = self.model.form().verdict() else {
            return self.report(
                copy::REVIEW_SUBMIT_FAILED,
                &refused(copy::REVIEW_VERDICT_REQUIRED),
                cx,
            );
        };
        let Some(repository) = self.repository(copy::REVIEW_SUBMIT_FAILED, cx) else {
            return;
        };
        let synced_repository = repository.clone();
        let request = match self.model.begin_submit(repository) {
            Ok(request) => request,
            Err(error) => return self.report(copy::REVIEW_SUBMIT_FAILED, &error, cx),
        };
        let unsent = UnsentReview {
            verdict,
            body: request.body.clone(),
            head: request.expected_head.clone(),
        };
        match self.drafts.begin_submit(&request, verdict) {
            SubmitRoute::Draft(plan) => {
                let submitting = self.runtime.submit_review_draft(*plan);
                self.track_submission(submitting, verdict, Some(unsent), cx);
            }
            SubmitRoute::Plain => self.queue_review(request, synced_repository, unsent, cx),
            SubmitRoute::Refused(reason) => {
                self.restore_review(unsent, false, cx);
                let error = Error::Validation { reason: reason.to_owned() };
                self.report(copy::REVIEW_SUBMIT_FAILED, &error, cx);
            }
        }
        cx.emit(ReviewEvent::OfflineStateChanged);
    }

    fn queue_review(
        &mut self,
        request: ProviderReviewSubmit,
        repository: ProviderRepository,
        unsent: UnsentReview,
        cx: &mut Context<Self>,
    ) {
        let queueing = self.runtime.queue_provider_review(request);
        self.spawn_tracked(None, queueing, cx, move |view, outcome, cx| match outcome {
            Ok((pull_request_id, key)) => {
                cx.emit(ReviewEvent::OfflineStateChanged);
                let queued = QueuedReview { pull_request_id, key, verdict: unsent.verdict };
                view.deliver_review(repository, queued, true, cx);
            }
            Err(error) => {
                view.drafts.finish_operation();
                view.restore_review(unsent, false, cx);
                view.report(copy::REVIEW_SUBMIT_FAILED, &error, cx);
                cx.emit(ReviewEvent::OfflineStateChanged);
            }
        });
    }

    pub(super) fn send_queued_review(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_SUBMIT_FAILED, cx) else {
            return;
        };
        if let Some(queued) = self.model.form_mut().start_sending() {
            self.deliver_review(repository, queued, false, cx);
        }
    }

    fn deliver_review(
        &mut self,
        repository: ProviderRepository,
        queued: QueuedReview,
        submitted: bool,
        cx: &mut Context<Self>,
    ) {
        let number = self.model.target().number;
        let delivering = self.runtime.deliver_queued_review(repository, queued.clone(), number);
        self.spawn_tracked(
            copy::JOB_SUBMITTING_REVIEW,
            delivering,
            cx,
            move |view, outcome, cx| {
                if submitted {
                    view.drafts.finish_operation();
                }
                view.settle_review(queued, outcome, cx);
                view.reload_drafts_if_pending(cx);
                cx.emit(ReviewEvent::OfflineStateChanged);
            },
        );
    }

    fn settle_review(
        &mut self,
        queued: QueuedReview,
        outcome: shared_errors::Result<DeliveredReview>,
        cx: &mut Context<Self>,
    ) {
        let (delivery, failure) = match outcome {
            Ok(delivered) => (delivered.delivery, delivered.failure),
            Err(error) => (ReviewDelivery::Waiting, Some(error)),
        };
        match delivery {
            ReviewDelivery::Sent => {
                self.release_sent();
                cx.emit(ReviewEvent::Submitted {
                    target: self.model.target().clone(),
                    verdict: queued.verdict,
                });
            }
            ReviewDelivery::Returned(entry) => {
                let reason = entry.state.to_string();
                self.report(copy::REVIEW_SUBMIT_FAILED, &Error::Validation { reason }, cx);
                self.restore_entry(*entry, queued.verdict, cx);
            }
            ReviewDelivery::Waiting => {
                self.model.form_mut().wait(queued);
                let held = Error::Validation { reason: copy::OUTBOX_REPLAY_HELD.to_owned() };
                match &failure {
                    Some(failure) => self.report(copy::REVIEW_SUBMIT_FAILED, failure, cx),
                    None => self.report(copy::REVIEW_SUBMIT_FAILED, &held, cx),
                }
            }
        }
    }

    pub(super) fn take_back_review(&mut self, cx: &mut Context<Self>) {
        let Some(queued) = self.model.form_mut().start_sending() else {
            return;
        };
        let withdrawing = self.runtime.withdraw_queued_review(queued.clone());
        self.spawn_tracked(None, withdrawing, cx, move |view, outcome, cx| {
            match outcome {
                Ok(Some(entry)) => {
                    if entry.state != OutboxState::Queued {
                        view.note(copy::REVIEW_MAY_HAVE_ARRIVED, MessageSeverity::Warning, cx);
                    }
                    view.restore_entry(entry, queued.verdict, cx);
                }
                Ok(None) => {
                    view.release_sent();
                    view.note(copy::REVIEW_ALREADY_SENT, MessageSeverity::Info, cx);
                }
                Err(error) => {
                    view.model.form_mut().wait(queued);
                    view.report(copy::REVIEW_SUBMIT_FAILED, &error, cx);
                }
            }
            cx.emit(ReviewEvent::OfflineStateChanged);
            cx.notify();
        });
    }

    fn release_sent(&mut self) {
        let form = self.model.form_mut();
        if form.waiting().is_some() {
            form.release();
            form.dismiss();
        }
    }

    fn restore_entry(
        &mut self,
        entry: OutboxEntry,
        verdict: ReviewVerdict,
        cx: &mut Context<Self>,
    ) {
        let rewritten = matches!(
            entry.state,
            OutboxState::Conflict(
                OutboxConflictReason::HeadMoved | OutboxConflictReason::ForcePushed
            )
        );
        match entry.operation {
            OutboxOperation::Review(submit) => {
                let head = entry.expected_head;
                let unsent = UnsentReview { verdict, body: submit.body, head };
                self.restore_review(unsent, rewritten, cx);
                if rewritten {
                    self.refresh(cx);
                }
            }
            _ => {
                let reason = copy::OUTBOX_RESULT_UNEXPECTED.to_owned();
                self.report(copy::REVIEW_SUBMIT_FAILED, &Error::Validation { reason }, cx);
            }
        }
    }

    fn note(&mut self, text: &'static str, severity: MessageSeverity, cx: &mut Context<Self>) {
        self.messages
            .update(cx, |messages, cx| messages.push_severity(severity, text, None, None, cx));
    }

    fn track_submission(
        &mut self,
        submitting: RuntimeFuture<bool>,
        verdict: ReviewVerdict,
        unsent: Option<UnsentReview>,
        cx: &mut Context<Self>,
    ) {
        self.spawn_tracked(
            copy::JOB_SUBMITTING_REVIEW,
            submitting,
            cx,
            move |view, outcome, cx| {
                let outcome = outcome.and_then(|confirmed| {
                    if confirmed {
                        Ok(())
                    } else {
                        Err(Error::Validation {
                            reason: copy::REVIEW_SUBMIT_UNCONFIRMED.to_owned(),
                        })
                    }
                });
                view.drafts.finish_operation();
                match outcome {
                    Ok(()) => {
                        cx.emit(ReviewEvent::Submitted {
                            target: view.model.target().clone(),
                            verdict,
                        });
                    }
                    Err(error) => {
                        view.report(copy::REVIEW_SUBMIT_FAILED, &error, cx);
                        if let Some(unsent) = unsent {
                            view.restore_review(unsent, false, cx);
                        }
                        if let Some(line) =
                            view.model.local_comment_refusal(&error, &view.drafts.comment_paths())
                        {
                            let summary = copy::REVIEW_DIAGNOSTICS;
                            view.report_diagnostics(REVIEW_DIAGNOSTICS_GROUP, summary, &[line], cx);
                        }
                        view.reload_drafts_if_pending(cx);
                        cx.emit(ReviewEvent::OfflineStateChanged);
                    }
                }
            },
        );
    }

    fn restore_review(&mut self, unsent: UnsentReview, rewritten: bool, cx: &mut Context<Self>) {
        let moved = rewritten || self.current_head().is_some_and(|head| head != unsent.head);
        self.model.form_mut().give_back(unsent.verdict, unsent.head, unsent.body, moved);
        if moved {
            self.note(copy::REVIEW_OLDER_HEAD, MessageSeverity::Warning, cx);
        }
    }

    pub(super) fn submit_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.key != KEY_ESCAPE
            || (self.thread_compose.is_none()
                && self.drafts.dialog_composer().is_some_and(DraftComposer::saving))
        {
            return;
        }
        self.dismiss_review_dialog(cx);
        cx.notify();
    }

    pub(super) fn dismiss_review_dialog(&mut self, cx: &mut Context<Self>) {
        if self.thread_compose.is_some() {
            if let Some(compose) = self.thread_compose.take_if(|compose| !compose.saving()) {
                self.held_composes.keep(compose);
            }
        } else if self.drafts.dialog_composer().is_some() {
            self.dismiss_draft_composer(cx);
        } else {
            self.model.form_mut().dismiss();
        }
    }

    pub(super) fn dismiss_draft_composer(&mut self, cx: &mut Context<Self>) {
        self.drafts.hold_composer();
        self.cancel_draft_composer(cx);
    }

    pub(super) fn type_body(&mut self, body: String) {
        if let Some(compose) = self.thread_compose.as_mut() {
            compose.set_body(body);
        } else if let Some(composer) = self.drafts.composer_mut() {
            if !composer.saving() {
                composer.set_body(body);
            }
        } else {
            self.model.form_mut().set_body(body);
        }
    }

    pub(super) fn insert_suggestion(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.drafts.diff_composer().map(|composer| composer.target().clone())
        else {
            return;
        };
        let lines = (target.side == DiffSide::New)
            .then(|| self.model.diff().new_side_lines(&target.path, target.first, target.line))
            .flatten();
        match (lines, self.drafts.composer_mut()) {
            (Some(lines), Some(composer)) => composer.append_suggestion(&lines),
            _ => {
                let error = Error::Validation {
                    reason: copy::REVIEW_DRAFT_SUGGESTION_UNAVAILABLE.to_owned(),
                };
                self.report(copy::SUGGESTION_AUTHOR_FAILED, &error, cx);
            }
        }
    }

    pub(super) fn apply_suggestion(&mut self, at: CommentRef, cx: &mut Context<Self>) {
        let Some(checkout) = self.drafts.checkout_path().map(PathBuf::from) else {
            let error = Error::Validation { reason: copy::SUGGESTION_APPLY_UNLINKED.to_owned() };
            self.report(copy::SUGGESTION_APPLY_FAILED, &error, cx);
            return;
        };
        let request = match self.model.suggestion_request(at, self.current_head()) {
            Ok(request) => request,
            Err(error) => {
                self.report(copy::SUGGESTION_APPLY_FAILED, &error, cx);
                return;
            }
        };
        let applying = self.runtime.apply_suggestion(checkout, request);
        self.spawn_tracked(copy::JOB_APPLYING_SUGGESTION, applying, cx, |view, outcome, cx| {
            if let Err(error) = outcome {
                view.report(copy::SUGGESTION_APPLY_FAILED, &error, cx);
            }
            cx.notify();
        });
    }

    pub(super) fn open_thread_compose(
        &mut self,
        target: shared_errors::Result<(ThreadComposeKind, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.thread_compose.as_ref().is_some_and(ThreadCompose::saving) {
            return;
        }
        match target {
            Ok((kind, body)) => {
                if let Some(previous) = self.thread_compose.take() {
                    self.held_composes.keep(previous);
                }
                self.thread_compose = Some(self.held_composes.resume(kind, body));
            }
            Err(error) => self.report(copy::THREAD_WRITE_FAILED, &error, cx),
        }
    }

    pub(super) fn comment_now(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = self.drafts.diff_composer() else {
            return;
        };
        if composer.saving() || composer.block().is_some() {
            return;
        }
        if self.thread_compose.is_some() {
            let error = Error::Validation { reason: copy::THREAD_COMPOSE_OPEN.to_owned() };
            self.report(copy::THREAD_WRITE_FAILED, &error, cx);
            return;
        }
        let mut compose = ThreadCompose::new(composer.thread_kind(), String::new());
        compose.set_body(composer.body().to_owned());
        self.cancel_draft_composer(cx);
        compose.begin_saving();
        let write = compose.write();
        self.thread_compose = Some(compose);
        self.write_thread(write, cx);
    }

    pub(super) fn submit_thread_compose(&mut self, cx: &mut Context<Self>) {
        let Some(compose) = self.thread_compose.as_mut() else {
            return;
        };
        if compose.saving() || compose.block().is_some() {
            return;
        }
        let write = compose.write();
        compose.begin_saving();
        self.write_thread(write, cx);
    }

    pub(super) fn write_thread(&mut self, write: ThreadWrite, cx: &mut Context<Self>) {
        let owns_compose = write.is_compose();
        let key = match self.model.write_key(&write) {
            Ok(key) => key,
            Err(error) => {
                self.finish_thread_write(None, owns_compose, false);
                self.report(copy::THREAD_WRITE_FAILED, &error, cx);
                return;
            }
        };
        let Some(repository) = self.repository(copy::THREAD_WRITE_FAILED, cx) else {
            self.finish_thread_write(None, owns_compose, false);
            return;
        };
        if key.as_ref().is_some_and(|key| self.threads_writing.contains(key)) {
            self.finish_thread_write(None, owns_compose, false);
            let error = Error::Validation { reason: copy::THREAD_WRITE_BUSY.to_owned() };
            self.report(copy::THREAD_WRITE_FAILED, &error, cx);
            return;
        }
        let request = match self.model.comment_write(&write, repository, self.current_head()) {
            Ok(request) => request,
            Err(error) => {
                self.finish_thread_write(None, owns_compose, false);
                self.report(copy::THREAD_WRITE_FAILED, &error, cx);
                return;
            }
        };
        self.model.diff_mut().dismiss_prompt();
        self.threads_writing.extend(key.clone());
        let writing = self.runtime.write_provider_review_comment(request);
        self.spawn_tracked(
            copy::JOB_WRITING_REVIEW_COMMENT,
            writing,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok(receipt) if receipt.confirmed => {
                        view.finish_thread_write(key.clone(), owns_compose, true);
                        let generation = view.model.generation();
                        view.load_comments(generation, cx);
                    }
                    Ok(_) => {
                        view.finish_thread_write(key.clone(), owns_compose, false);
                        let error =
                            Error::Validation { reason: copy::THREAD_WRITE_UNCONFIRMED.to_owned() };
                        view.report(copy::THREAD_WRITE_FAILED, &error, cx);
                    }
                    Err(error) => {
                        view.finish_thread_write(key.clone(), owns_compose, false);
                        view.report(copy::THREAD_WRITE_FAILED, &error, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    pub(super) fn bridge_comment_to_agent(&mut self, at: CommentRef, cx: &mut Context<Self>) {
        let comment = match self.model.agent_bridge_fields(at) {
            Ok(fields) => fields,
            Err(error) => return self.report(copy::REVIEW_AGENT_BRIDGE_FAILED, &error, cx),
        };
        let target = self.linked.as_ref().map(|linked| linked.path.clone());
        let comment_id = comment.1.clone();
        let review = self.model.target().clone();
        let key = review.key();
        let bridging = self.runtime.bridge_review_comment(
            target,
            workspace_runtime::agent_bus::ReviewedPullRequest {
                connection_id: review.connection_id,
                repository_remote_id: review.remote_id,
                provider_kind: review.provider_kind,
                number: review.number,
            },
            comment,
        );
        self.spawn_tracked(
            copy::JOB_BRIDGING_REVIEW_COMMENT,
            bridging,
            cx,
            move |view, outcome, cx| match outcome {
                Ok((bridge, reason)) => {
                    use workspace_runtime::agent_bus::ReviewBridgeOutcome;
                    let status = ReviewBridgeOutcome::from_bridge(&bridge);
                    let text = match (status, reason) {
                        (ReviewBridgeOutcome::SavedOnly, Some(reason)) => reason,
                        (status, _) => status.text().to_owned(),
                    };
                    if view.model.target().key() == key {
                        view.model.diff_mut().bridge_comment(comment_id, bridge);
                    }
                    view.messages.update(cx, |messages, cx| {
                        messages.push_severity(MessageSeverity::Info, text, None, None, cx)
                    });
                    cx.notify();
                }
                Err(error) => view.report(copy::REVIEW_AGENT_BRIDGE_FAILED, &error, cx),
            },
        );
    }

    pub(super) fn cancel_thread_compose(&mut self) {
        if self.thread_compose.as_ref().is_some_and(|compose| !compose.saving()) {
            self.thread_compose = None;
        }
    }

    fn finish_thread_write(&mut self, key: Option<WriteKey>, owns_compose: bool, confirmed: bool) {
        if let Some(key) = key {
            self.threads_writing.remove(&key);
        }
        if !owns_compose {
            return;
        }
        if confirmed {
            self.thread_compose = None;
        } else if let Some(compose) = self.thread_compose.as_mut() {
            compose.end_saving();
        }
    }
}
