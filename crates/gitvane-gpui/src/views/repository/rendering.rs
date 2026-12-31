use super::*;
use crate::views::pull_request_text::pull_request_text_view;

impl Render for RepositoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        report_syntax_failures(&self.messages, cx);
        let text_editor = pull_request_text_view(self, window, cx);
        self.prepare_ci(window, cx);
        let render_started = Instant::now();
        if self.dependency_config_focus_pending {
            self.dependency_config_focus_pending = false;
            window.focus(&self.dependency_config_focus, cx);
        }
        if self.switch_dialog_focus_pending {
            self.switch_dialog_focus_pending = false;
            window.focus(&self.switch_dialog_focus, cx);
        }
        self.follow_modal_focus(window, cx);
        self.sync_searches(window, cx);
        self.sync_source_editor(window, cx);
        self.observe_issue_activation(window, cx);
        if matches!(self.state, RepositoryState::Ready(_)) {
            self.keep_selection_in_view();
            self.graph_columns.set_lane_count(self.graph.lane_count());
            self.graph_columns.set_available(
                crate::views::stage_width(window)
                    - self.sidebar.rendered_width()
                    - self.inspector.rendered_width(),
            );
            self.open_probe.mark(REPOSITORY_FIRST_RENDER_EVENT);
            if !self.graph.is_empty() {
                self.open_probe.rows_rendered();
            }
            if !self.graph.in_flight() && self.revealing.is_none() {
                self.sync_history_job(cx);
            }
        }
        let width = f32::from(window.viewport_size().width);
        let compact = ToolbarSpace::new(width, true).compact();
        self.open_row_menu = self.open_row_menu.filter(|id| compact || *id != VIEW_MENU_ID);
        let body = match &self.state {
            RepositoryState::Ready(_) => self.ready(window, cx),
            RepositoryState::Loading => repository_loading_body(self.open_preview_summary()),
            RepositoryState::Failed(detail) => self.recovery_body(
                Some(RecoveryNotice {
                    line: copy::REPOSITORY_LOAD_FAILED.as_str(),
                    detail: Some(detail.clone().into()),
                }),
                REPOSITORY_FAILED_SELECTOR,
                cx,
            ),
            RepositoryState::Unavailable(reason) => self.recovery_body(
                Some(RecoveryNotice {
                    line: copy::REPOSITORY_UNAVAILABLE.as_str(),
                    detail: Some(unavailable_line(*reason).into()),
                }),
                REPOSITORY_UNAVAILABLE_SELECTOR,
                cx,
            ),
            RepositoryState::Remote => self.remote_body(cx),
        };
        self.composer_focus = None;
        self.settle_context_focus(window, cx);
        let surface_open = self.surface_open();
        if surface_open && !self.surface_was_open && !self.page_open() {
            window.focus(&self.root_focus, cx);
        }
        self.surface_was_open = surface_open;
        self.preview_host.update(cx, |host, cx| host.take_focus(window, &self.root_focus, cx));
        self.discards_modal.take_focus(window, cx);
        self.split.take_focus(window, cx);
        self.local_review_send.take_focus(window, cx);
        if matches!(self.subview, RepositorySubview::Stacks) {
            self.sync_agent_marks(cx);
        }
        self.code_notes.modal.take_focus(window, cx);
        self.local_fit.modal.take_focus(window, cx);
        self.discard_prompt_modal.take_focus(window, cx);
        self.conflicts_leave.take_focus(window, cx);
        self.submodule_modal.take_focus(window, cx);
        self.revision_browser.take_focus(window, cx);
        self.rebase_modal.take_focus(window, cx);
        self.integration_modal.take_focus(window, cx);
        if self.operations.dialog.is_none()
            && self.integration_modal.focus.contains_focused(window, cx)
        {
            window.focus(&self.root_focus, cx);
        }
        self.pull_request_naming.follow_inside(
            self.repository_pull_requests.view_naming().is_some(),
            window,
            cx,
        );
        self.local_pull_request_modal.take_focus(window, cx);
        if !self.repository_pull_requests.local_form.is_open()
            && self.local_pull_request_modal.focus.contains_focused(window, cx)
        {
            window.focus(&self.pull_requests_focus, cx);
        }
        self.new_pull_request_modal.take_focus(window, cx);
        if self.new_pull_request.shown().is_none()
            && self.new_pull_request_modal.focus.contains_focused(window, cx)
        {
            window.focus(&self.root_focus, cx);
        }
        self.undo_modal.take_focus(window, cx);
        if self.undo.confirmation.is_none() && self.undo_modal.focus.contains_focused(window, cx) {
            window.focus(&self.root_focus, cx);
        }
        self.rejected_push.modal.take_focus(window, cx);
        self.bisect_preview_modal.take_focus(window, cx);
        self.bisect_result_modal.take_focus(window, cx);
        self.bisect_stop_modal.take_focus(window, cx);
        self.bisect_run_modal.take_focus(window, cx);
        let branch_form_open = self.management.branch_form_open();
        if branch_form_open != self.branch_blur.is_some() {
            if branch_form_open {
                self.branch_blur =
                    Some(cx.on_focus_out(&self.management_focus, window, |this, _, _, cx| {
                        this.management.close_branch_form();
                        cx.notify();
                    }));
            } else {
                self.branch_blur = None;
                if self.management_focus.contains_focused(window, cx) {
                    window.focus(&self.root_focus, cx);
                }
            }
        }
        self.ref_blur.get_or_insert_with(|| {
            cx.on_focus_out(&self.ref_focus, window, |this, _, _, cx| {
                this.history_deps_mut().set_ref_menu(None);
                cx.notify();
            })
        });
        let entity = cx.entity();
        let (on_issue, _) = self.card_actions(&entity);
        let issue_card = self.issue_card_host(&entity, &on_issue);
        let account_modal = self.account_modal(window, cx);
        let lfs_consent = self.lfs_consent.as_mut().map(|question| question.render(window, cx));
        let lfs_push = self.lfs_push_consent.as_mut().map(|question| question.render(window, cx));
        let view = div()
            .key_context(self.key_context(window, cx))
            .track_focus(&self.root_focus)
            .on_action(cx.listener(|this, _: &crate::shortcuts::UndoRepository, _, cx| {
                this.start_undo(false, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::shortcuts::RedoRepository, _, cx| {
                this.start_undo(true, cx)
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.preview_host.read(cx).is_modal_open() {
                    return;
                }
                let handled = if event.keystroke.key == KEY_ESCAPE {
                    this.close_topmost_surface(cx)
                } else {
                    this.switcher_key(&event.keystroke, window, cx)
                        || this.worktrees_key(&event.keystroke, window, cx)
                };
                if handled {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if !this.preview_host.read(cx).is_modal_open() {
                    this.step_list(HighlightStep::Previous, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if !this.preview_host.read(cx).is_modal_open() {
                    this.step_list(HighlightStep::Next, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveHome, window, cx| {
                if !this.preview_host.read(cx).is_modal_open() {
                    this.step_list(HighlightStep::First, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveEnd, window, cx| {
                if !this.preview_host.read(cx).is_modal_open() {
                    this.step_list(HighlightStep::Last, window, cx);
                }
            }))
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                this.dismiss_context_on_scroll(cx);
                this.dismiss_ticket_card(cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            .gap(px(theme::ISLAND_GAP_PX))
            .bg(rgb(theme::palette().background))
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag_to(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_drag(cx)),
            )
            .child(self.toolbar(width, cx))
            .child(body)
            .children(self.panel_modal(cx))
            .children(self.compare_modal(cx))
            .children(self.bisect_preview_modal(cx))
            .children(self.bisect_result_modal(cx))
            .children(self.bisect_stop_modal(cx))
            .children(self.bisect_run_modal(cx))
            .children(self.pull_request_naming_modal(cx))
            .children(self.local_pull_request_form_modal(cx))
            .children(self.new_pull_request_view(cx))
            .children(text_editor)
            .children(self.git_undo_modal(cx))
            .children(self.rejected_push_modal(cx))
            .children(self.discard_modal(cx))
            .children(self.commit_suggestion_consent_modal(cx))
            .children(self.explain_consent_modal(cx))
            .children(self.code_meaning_consent_modal(cx))
            .children(self.explain_result_modal(cx))
            .children(self.dependency_config_modal(cx))
            .children(self.dependency_fix_modal(cx))
            .children(self.switch_dialog_modal(cx))
            .children(self.ci_overlays(cx))
            .children(self.preview_host.read(cx).preview_modal(
                &super::super::pull_request_preview::PullRequestPreviewHost::handler(
                    &self.preview_host,
                ),
            ))
            .children(self.preview_host.read(cx).preview_form(
                &super::super::pull_request_preview::PullRequestPreviewHost::handler(
                    &self.preview_host,
                ),
            ))
            .children(self.workers_modal(cx))
            .children(self.management_modal(cx))
            .children(self.discards_modal(cx))
            .children(self.split_changes_modal(cx))
            .children(self.split_consent_modal(cx))
            .children(self.local_review_send_dialog(cx))
            .children(self.discards_delete_modal(cx))
            .children(self.code_notes_modal(cx))
            .children(self.local_fit_modal(cx))
            .children(self.local_fit_consent_modal(cx))
            .children(self.code_note_confirmation_modal(cx))
            .children(self.issue_branch_modal(cx))
            .children(self.discard_prompt_modal(cx))
            .children(self.conflicts_leave_modal(cx))
            .children(self.unsent_modal(cx))
            .children(self.submodule_modal(cx))
            .children(self.submodule_form(cx))
            .children(self.revision_browser_modal(cx))
            .children(self.context_panel(window, cx))
            .children(account_modal)
            .children(issue_card)
            .children(lfs_consent)
            .children(lfs_push);
        if let Some(clock) = self.open_probe.first_page_clock() {
            clock.emit_render(render_started.elapsed());
        }
        view
    }
}
