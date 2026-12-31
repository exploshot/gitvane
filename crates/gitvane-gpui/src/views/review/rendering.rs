use super::*;
use crate::messages::push_failure;
use crate::model::TextTarget;
use crate::organisms::fit_help;
use crate::organisms::modal_around;
use crate::views::bind;
use crate::views::fit_host::FitHost;
use crate::views::pull_request_text::{edit_text_click, pull_request_text_view};
use shared_types::provider::ProviderKind;

impl Render for ReviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        report_syntax_failures(&self.messages, cx);
        self.stack_focus.follow(self.stack_open, window, cx);
        let text_editor = pull_request_text_view(self, window, cx);
        let visible = self.visible_files();
        self.model.protect_files(visible);
        let check_log_find = self.prepare_check_log(window, cx);
        let entity = cx.entity();
        let on_action: ReviewHandler = bind(&entity, Self::handle);
        let on_layout: LayoutAction = {
            let entity = entity.clone();
            Rc::new(move |layout: DiffLayout, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.shown_diff_mut().set_layout(layout);
                    cx.notify();
                })
            })
        };
        let on_focus: FocusAction = {
            let entity = entity.clone();
            Rc::new(move |cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.diff_focused = !view.diff_focused;
                    cx.notify();
                })
            })
        };
        let on_close: CloseAction = {
            let entity = entity.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    if view.draft_saving() {
                        return;
                    }
                    if view.commits.shown().is_some() {
                        view.show_all_changes(cx);
                        return;
                    }
                    view.keep_draft_composer(cx);
                    view.pending_jump = None;
                    view.model.deselect();
                    cx.notify();
                })
            })
        };
        let hunk_action = self.revert_action(cx);
        let on_fold: GapAction = {
            let entity = entity.clone();
            Rc::new(move |file, hunk, intent, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.shown_diff_mut().fold(file, hunk, intent);
                    view.load_table(file, intent, view.shown_slot(), cx);
                    cx.notify();
                })
            })
        };
        let no_less: FocusAction = Rc::new(|_| {});
        let on_hunk_step: HunkStepAction = {
            let entity = entity.clone();
            Rc::new(move |forward: bool, cx: &mut App| {
                entity.update(cx, |view, cx| view.step_hunk(forward, cx))
            })
        };
        let on_range: RangeAction = bind(&entity, Self::range_gesture);
        let on_mark: FocusAction = {
            let entity = entity.clone();
            Rc::new(move |cx: &mut App| entity.update(cx, |view, cx| view.toggle_reviewed(cx)))
        };
        let on_wrap: FocusAction = {
            let entity = entity.clone();
            Rc::new(move |cx: &mut App| {
                entity.update(cx, |view, cx| {
                    let width = flow_width_px(&view.scroll);
                    let before = view.shown_diff().row_heights(width);
                    view.shown_diff_mut().toggle_wrap();
                    let after = view.shown_diff().row_heights(width);
                    keep_top(&view.scroll, &before, &after);
                    cx.notify();
                })
            })
        };
        let on_commit_run: RunOpen = {
            let entity = entity.clone();
            Rc::new(move |run, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.handle(ReviewAction::Runs(ReviewRunsIntent::Open(run)), cx)
                })
            })
        };
        let on_thread: ThreadAction = {
            let entity = entity.clone();
            Rc::new(move |intent: ThreadIntent, cx: &mut App| {
                entity.update(cx, |view, cx| view.thread_intent(intent, cx))
            })
        };
        let composer: Option<ComposerBuilder> = self.drafts.diff_composer().map(|composer| {
            let on_action = on_action.clone();
            let title = composer.title().to_owned();
            let body = composer.body.to_owned();
            let blocked = composer.block();
            let busy = composer.saving();
            let new_side = composer.target().side == DiffSide::New;
            Rc::new(move || {
                layout::column(layout::COMPACT)
                    .px(px(theme::SPACE_16_PX))
                    .child(muted_text(title.clone()))
                    .child(draft_editor(
                        DraftEditor {
                            field: REVIEW_COMPOSER_FIELD_ID.into(),
                            save_id: REVIEW_COMPOSER_SAVE_ID.into(),
                            cancel_id: REVIEW_COMPOSER_CANCEL_ID.into(),
                            placeholder: copy::REVIEW_DRAFT_PLACEHOLDER.into(),
                            save_label: if busy {
                                copy::REVIEW_DRAFT_SAVING.into()
                            } else {
                                copy::REVIEW_DRAFT_SAVE.into()
                            },
                            cancel_label: copy::CANCEL.into(),
                            buffer: &body,
                            height_px: theme::REVIEW_BODY_MIN_HEIGHT_PX,
                            blocked: blocked.map(Into::into),
                            busy,
                            readonly: busy,
                            autofocus: true,
                            type_text: ReviewAction::TypeBody,
                            save: ReviewAction::SaveDraftComment,
                            cancel: ReviewAction::CancelDraftComment,
                            dismiss: Some(ReviewAction::DismissDraftComment),
                            extra: Some(DraftEditorExtra {
                                id: REVIEW_COMPOSER_NOW_ID.into(),
                                label: copy::REVIEW_COMMENT_NOW.into(),
                                action: ReviewAction::CommentNow,
                            }),
                        },
                        &on_action,
                    ))
                    .child(button(
                        ButtonKind::Secondary,
                        REVIEW_COMPOSER_SUGGEST_ID,
                        copy::REVIEW_DRAFT_INSERT_SUGGESTION,
                        action_press_if(
                            !busy && new_side,
                            &on_action,
                            ReviewAction::InsertSuggestion,
                        ),
                    ))
                    .into_any_element()
            }) as ComposerBuilder
        });
        let on_dependency_token = dependency_token_hover(
            |view: &mut Self, token| view.dependencies.pointer(token),
            |view: &mut Self| &mut view.dependency_card,
            |_, cx| cx.notify(),
            cx,
        );
        let dependency_card = self.dependency_card_host(cx);
        let on_blame: FocusAction = {
            let entity = entity.clone();
            Rc::new(move |cx: &mut App| entity.update(cx, |view, cx| view.toggle_blame(cx)))
        };
        let on_blame_hover = Self::blame_hover_action(&entity);
        let slot = self.shown_slot();
        let on_lfs_download: LfsDownloadAction = {
            let entity = entity.clone();
            Rc::new(move |target: LfsDownloadTarget, cx: &mut App| {
                entity.update(cx, |view, cx| view.start_lfs_download(slot, target, cx));
            })
        };
        let picture_of = |email: &str| self.model.picture_of(email);
        let head = self.model.blame_target().map(|target| target.revision);
        let blame_card = self.blame_card_host(cx);
        let ticketed = self.repository.as_ref().and_then(WeakEntity::upgrade).map(|repository| {
            let (prefixes, provider_path) = repository.read(cx).shared_issue_binding();
            let on_open = Self::ticket_open(&repository, &entity);
            let on_hover = RepositoryView::ticket_hover(&repository);
            (repository, prefixes, provider_path, on_open, on_hover)
        });
        let tickets = ticketed.as_ref().map(|(_, prefixes, provider_path, on_open, on_hover)| {
            let binding = ReferenceBinding { prefixes, provider_path: provider_path.as_deref() };
            TicketLinks { binding, on_open, on_hover }
        });
        let title_links = ticketed.as_ref().map(|(repository, _, _, on_open, _)| TitleLinks {
            on_open: Rc::clone(on_open),
            ..repository.read(cx).title_links(repository)
        });
        let ticket_card = ticketed.as_ref().and_then(|(repository, _, _, on_open, _)| {
            repository.read(cx).issue_card_host(repository, on_open)
        });
        let shown_review = self.notes.as_ref().filter(|notes| notes.shown());
        let note_rows = match shown_review.and_then(|notes| notes.review.as_ref()) {
            Some(review) => note_markers(review, self.model.head_oid()),
            None => Vec::new(),
        };
        let on_open_notes: FocusAction = {
            let entity = entity.clone();
            Rc::new(move |cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.model.side_tab = ReviewSideTab::Analysis;
                    cx.notify();
                })
            })
        };
        let on_note: ActionHandler<NoteAction> = bind(&entity, Self::note_action);
        let own = self.commits.shown().is_none();
        let diff = diff_viewer(
            &DiffViewer {
                tickets,
                model: self.shown_diff(),
                scroll: &self.scroll,
                hunk_action: hunk_action.as_ref().filter(|_| own),
                line_action: None,
                range_action: (own
                    && self.drafts.can_comment()
                    && self.drafts.composer().is_none())
                .then_some(&on_range),
                composer: composer.as_ref().filter(|_| own),
                focused: self.diff_focused,
                on_focus: &on_focus,
                on_close: &on_close,
                close_focus: &self.close_focus,
                on_edit: None,
                tools: None,
                blame: head.as_deref().filter(|_| own).map(|revision| BlameTools {
                    revision,
                    on_blame: self.linked.is_some().then_some(&on_blame),
                    on_blame_hover: &on_blame_hover,
                    blame_highlight: self.blame_card.hovered(),
                    blame: &self.blame,
                    picture_of: &picture_of,
                }),
                on_context: &on_fold,
                on_less_all: &no_less,
                on_hunk_step: &on_hunk_step,
                on_wrap: &on_wrap,
                dependencies: own.then_some(DependencyLens {
                    model: &self.dependencies,
                    on_token: &on_dependency_token,
                }),
                agent_markers: (own && !note_rows.is_empty()).then_some(AgentMarkers {
                    suggestions: &note_rows,
                    on_open: &on_open_notes,
                    label: None,
                }),
                notes: None,
                on_thread: Some(&on_thread),
                review_mark: self.model.selected().filter(|_| own).map(|_| ReviewMarkControl {
                    on: self.model.selected_reviewed() == Some(true),
                    available: self.model.selected_reviewed().is_some(),
                    saving: self.saving_marks,
                    on_toggle: &on_mark,
                }),
                relation: None,
                on_lfs_download: &on_lfs_download,
            },
            &on_layout,
        );
        let header = self.model.header();
        let target = self.model.target();
        let verdicts = ReviewVerdict::ALL
            .map(|verdict| VerdictControl { verdict, blocked: self.model.verdict_block(verdict) });
        let pending_edit = self.drafts.inline_edit().map(|(index, buffer, blocked)| PendingEdit {
            index,
            buffer,
            blocked,
        });
        let group_files: Vec<GroupFile<'_>> = self
            .analysis
            .iter()
            .flat_map(|analysis| analysis.selected_paths())
            .map(|path| self.model.group_file(path))
            .collect();
        let pending_rows = self.drafts.rows();
        let form = &self.model.form;
        let dialog_composer = self.drafts.dialog_composer();
        let dialog_props = match (&self.thread_compose, dialog_composer, form.verdict()) {
            (Some(compose), _, _) => Some(ReviewSubmitDialog {
                title: compose.title().as_str(),
                placeholder: copy::THREAD_COMPOSE_PLACEHOLDER.into(),
                confirm_label: compose.confirm_label().into(),
                busy_label: copy::THREAD_COMPOSE_BUSY.into(),
                confirm: ReviewAction::SubmitThreadCompose,
                cancel: ReviewAction::CancelThreadCompose,
                dismiss: ReviewAction::DismissReviewDialog,
                type_text: ReviewAction::TypeBody,
                body: compose.body(),
                submitting: compose.saving(),
                blocked: compose.block().map(Into::into),
                note: None,
            }),
            (None, Some(composer), _) => Some(ReviewSubmitDialog {
                title: composer.title(),
                placeholder: copy::REVIEW_DRAFT_PLACEHOLDER.into(),
                confirm_label: copy::REVIEW_DRAFT_SAVE.into(),
                busy_label: copy::REVIEW_DRAFT_SAVING.into(),
                confirm: ReviewAction::SaveDraftComment,
                cancel: ReviewAction::CancelDraftComment,
                dismiss: ReviewAction::DismissReviewDialog,
                type_text: ReviewAction::TypeBody,
                body: &composer.body,
                submitting: composer.saving(),
                blocked: composer.block().map(Into::into),
                note: None,
            }),
            (None, None, Some(verdict)) => Some(ReviewSubmitDialog {
                title: verdict.dialog_title(),
                placeholder: copy::REVIEW_BODY_PLACEHOLDER.into(),
                confirm_label: if form.waiting {
                    copy::REVIEW_SUBMIT_SECOND.into()
                } else {
                    copy::REVIEW_SUBMIT_CONFIRM.into()
                },
                busy_label: copy::REVIEW_SUBMIT_CONFIRM.into(),
                confirm: ReviewAction::SubmitReview,
                cancel: ReviewAction::CancelSubmit,
                dismiss: ReviewAction::DismissReviewDialog,
                type_text: ReviewAction::TypeBody,
                body: &form.body,
                submitting: false,
                blocked: form.block().or_else(|| self.model.verdict_block(verdict)).map(Into::into),
                note: form.waiting.then_some(copy::REVIEW_WAITING.into()),
            }),
            (None, None, None) => None,
        };
        let listed: &[PendingRow] = match (&self.thread_compose, dialog_composer) {
            (None, None) => &pending_rows,
            _ => &[],
        };
        let dialog = dialog_props.map(|props| {
            review_submit_dialog(
                &props,
                listed,
                &self.submit_scroll,
                &self.submit_focus,
                cx.listener(|this, event: &KeyDownEvent, _, cx| this.submit_key(event, cx)),
                &on_action,
            )
        });
        let on_preview_hover = Self::preview_card_hover(cx);
        let lfs_consent = self.lfs_consent.as_mut().map(|question| question.render(window, cx));
        let install_dialog = self.install_confirm.then(|| {
            modal_around(discard_confirmation(
                REVIEW_PREVIEW_INSTALL_CONFIRMATION,
                copy::REVIEW_PREVIEW_INSTALL.as_str(),
                copy::REVIEW_PREVIEW_INSTALL_SUBJECT.as_str(),
                copy::REVIEW_PREVIEW_INSTALL_WARNING.as_str(),
                copy::REVIEW_PREVIEW_INSTALL.as_str(),
                Box::new(action_click(&on_action, ReviewAction::ConfirmInstallPreviewRuntime)),
                Box::new(action_click(&on_action, ReviewAction::CancelInstallPreviewRuntime)),
            ))
            .show()
        });
        let unsent_dialog = self.confirming_discard.then(|| {
            unsent_confirmation(
                self.unsaved().names(),
                Box::new(action_click(&on_action, ReviewAction::DiscardUnsentText)),
                Box::new(action_click(&on_action, ReviewAction::KeepUnsentText)),
            )
        });
        let preview_card = self.preview_card_host(cx);
        let check_log_dialog = self.check_log.detail.0.as_ref().map(|(check, log)| {
            let mut subject = LogSubject::from(check);
            subject.rerunnable &= self.model.target().provider_kind != Some(ProviderKind::Forgejo);
            check_log_modal(
                &CheckLogModal {
                    subject: &subject,
                    log: log.as_ref(),
                    rerun: RerunUi {
                        in_flight: check
                            .job_id
                            .as_deref()
                            .is_some_and(|id| self.model.rerun_in_flight(id)),
                        confirming: self.model.rerun_confirming(),
                    },
                    focus: &self.check_log.focus,
                    find: &check_log_find,
                    scroll: &self.check_log.scroll,
                },
                &on_action,
            )
        });
        let host = self
            .repository
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .map(|repository| repository.read(cx).preview_host.clone());
        let (dock, preview_dialogs) = host
            .as_ref()
            .and_then(|host| {
                host.update(cx, |host, cx| host.take_focus(window, &self.close_focus, cx));
                let on_preview =
                    super::super::pull_request_preview::PullRequestPreviewHost::handler(host);
                let host = host.read(cx);
                Some((
                    (host.preview_dock(self.model.target().number)?, on_preview.clone()),
                    (host.preview_modal(&on_preview), host.preview_form(&on_preview)),
                ))
            })
            .unzip();
        let on_bar: RepositoryPullRequestsHandler = {
            let entity = entity.clone();
            let messages = self.messages.clone();
            Rc::new(move |action, cx: &mut App| match action {
                RepositoryPullRequestsAction::Bar(bar) => {
                    entity.update(cx, |view, cx| view.pull_request_bar_action(*bar, cx))
                }
                RepositoryPullRequestsAction::Show(number) => entity.update(cx, |view, cx| {
                    if let Some(index) = view.stack.position_of(number) {
                        view.handle(ReviewAction::OpenStackLayer(index), cx)
                    }
                }),
                RepositoryPullRequestsAction::Comparison(_)
                | RepositoryPullRequestsAction::Sync
                | RepositoryPullRequestsAction::ContinueSearch
                | RepositoryPullRequestsAction::Select(_)
                | RepositoryPullRequestsAction::PlanStack
                | RepositoryPullRequestsAction::ToggleMark(_)
                | RepositoryPullRequestsAction::ToggleStack(_)
                | RepositoryPullRequestsAction::TakeMarkedOffline
                | RepositoryPullRequestsAction::TakeRepositoryOffline
                | RepositoryPullRequestsAction::AskReleaseRepositoryOffline
                | RepositoryPullRequestsAction::CancelReleaseRepositoryOffline
                | RepositoryPullRequestsAction::ReleaseRepositoryOffline
                | RepositoryPullRequestsAction::RefreshCi
                | RepositoryPullRequestsAction::EditLocal(..)
                | RepositoryPullRequestsAction::SetStateFilter(_)
                | RepositoryPullRequestsAction::StartViewNaming
                | RepositoryPullRequestsAction::EditViewName(_)
                | RepositoryPullRequestsAction::SubmitViewName
                | RepositoryPullRequestsAction::CancelViewName
                | RepositoryPullRequestsAction::RemoveView(_)
                | RepositoryPullRequestsAction::StartLocal
                | RepositoryPullRequestsAction::EscapeLocal
                | RepositoryPullRequestsAction::CreateLocal
                | RepositoryPullRequestsAction::CancelLocal
                | RepositoryPullRequestsAction::SetLocalMenu(_)
                | RepositoryPullRequestsAction::PickLocal(..)
                | RepositoryPullRequestsAction::OpenLocal(_)
                | RepositoryPullRequestsAction::PickSuggestion(_)
                | RepositoryPullRequestsAction::CloseSuggestions
                | RepositoryPullRequestsAction::ReplaceToken { .. }
                | RepositoryPullRequestsAction::SetQuery(_)
                | RepositoryPullRequestsAction::SelectView(..)
                | RepositoryPullRequestsAction::SetFacetMenu(_)
                | RepositoryPullRequestsAction::ToggleFacet(..)
                | RepositoryPullRequestsAction::Preview(..)
                | RepositoryPullRequestsAction::OpenDeployedPreview(_) => {
                    let error =
                        Error::Validation { reason: copy::REVIEW_ACTION_UNHANDLED.to_owned() };
                    push_failure(&messages, copy::REVIEW_ACTION_UNHANDLED, &error, cx)
                }
            })
        };
        let on_edit_text = self.model.pull_request_row().and_then(|row| {
            let target = TextTarget {
                repository: ReviewTarget::from_row(row).repository().ok()?,
                number: row.number,
            };
            let access = |view: &Self| view.runtime.pull_request_text_access();
            Some(edit_text_click(access, target, cx))
        });
        let overview = match self.model.pull_request_row() {
            Some(row) => pull_request_detail(
                &PullRequestDetail {
                    placement: DetailPlacement::Pane,
                    stack: &self.stack,
                    confirmation: self.bar.confirmation(row),
                    row,
                    ci: None,
                    preview_unavailable: None,
                    deployed: None,
                    preview: None,
                    comparison: None,
                    conversation: None,
                    issues: &[],
                    on_issue: None,
                    links: title_links.as_ref(),
                    on_edit_text: on_edit_text.as_ref(),
                    bar: PullRequestBarView {
                        review_open: true,
                        ..self.bar.view_for(row, self.linked.is_some())
                    },
                    outbox: None,
                },
                &on_bar,
            ),
            None => pull_request_detail_loading(),
        };
        let pending_controls = self.drafts.controls();
        let canvas_size = self.canvas_bounds.get();
        self.constellation.settle((canvas_size.width, canvas_size.height));
        let on_canvas: CanvasHandler = bind(&entity, Self::canvas_action);
        let (level, selected) = (self.constellation.level(), self.constellation.selected());
        let mut held = std::mem::take(&mut self.card_hunks);
        let source_revision = self.model.diff.source_revision();
        let (card_rows, hunks): (HashMap<usize, CardRows>, HashMap<usize, CardHunk>) = self
            .constellation
            .constellation()
            .map(|constellation| {
                constellation
                    .nodes()
                    .iter()
                    .enumerate()
                    .filter(|(unit, _)| constellation.detailed(*unit, level, selected))
                    .filter_map(|(unit, node)| {
                        let lines = self.model.hunk_lines(&node.path, node.lines)?;
                        let notes = self.card_notes(node);
                        let threads = self.card_threads(node);
                        let anchors: Vec<i64> = notes
                            .iter()
                            .map(|note| note.line)
                            .chain(threads.iter().map(|thread| thread.line))
                            .collect();
                        let first_note_row = first_note_row(&lines, &anchors);
                        let thread_rows: usize =
                            threads.iter().map(|thread| thread.block.rows).sum();
                        let rows = CardRows {
                            lines: lines.len(),
                            notes: notes.len() + thread_rows,
                            reviewed: self.model.marks_available()
                                && self.model.marks().progress(&node.nodes).complete(),
                            first_note_row,
                        };
                        let hunk = match held.remove(&unit) {
                            Some(hunk)
                                if hunk.path == node.path
                                    && hunk.lines == lines
                                    && hunk.source_revision == source_revision =>
                            {
                                hunk
                            }
                            _ => CardHunk::new(&node.path, lines, &self.model.diff),
                        };
                        Some(((unit, rows), (unit, hunk)))
                    })
                    .collect::<Vec<_>>()
            })
            .into_iter()
            .flatten()
            .unzip();
        self.constellation.set_card_rows(card_rows);
        self.card_hunks = hunks;
        let listing = self.listing();
        let commits_unsynced = self.commits.answered() || self.snapshot_key.is_none();
        let fitted = (self.mode == ReviewMode::Fit)
            .then(|| self.constellation.constellation())
            .flatten()
            .map(|constellation| {
                let list = ReviewFitList {
                    constellation,
                    selected: self.constellation.selected(),
                    scroll: &self.fit_scroll,
                };
                let offered = self
                    .repository
                    .as_ref()
                    .and_then(WeakEntity::upgrade)
                    .is_some_and(|repository| repository.read(cx).ai_help_offered());
                let help = fit_help(&self.fit_panel(offered), &bind(&entity, Self::fit_action));
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(review_fit_list(&list, &on_canvas).flex_1())
                    .child(help)
            });
        let fit_consent = self.fit_consent(&self.fit_consent_focus, &self.fit_consent_scroll, cx);
        let canvas = (self.mode != ReviewMode::Files && fitted.is_none()).then(|| {
            node_canvas(
                &NodeCanvas {
                    session: &self.constellation,
                    bounds: &self.canvas_bounds,
                    focus: &self.canvas_focus,
                    hunks: &|unit: usize| self.card_hunks.get(&unit),
                    review: &|unit: &WalkUnit| self.card_review(unit),
                    commenting: self.drafts.can_comment(),
                    tickets,
                },
                &on_canvas,
            )
        });
        let canvas = fitted.or(canvas);
        let issue_entries = self.model.issue_menu_entries();
        let issue_keys = self.model.issue_keys();
        let (step_selected, step_count) = self.constellation.step_position();
        let dragging = self.drag.is_some();
        let (tree_width, tree_collapsed, side_width, preview_width) = {
            let panes = self.panes.read(cx);
            let available = crate::views::stage_width(window);
            let preview = panes.preview_width(available);
            let docked = if dock.is_some() { preview + theme::SPLIT_HIT_PX } else { 0.0 };
            (
                panes.tree().rendered_width(),
                panes.tree().is_collapsed(),
                panes.side_width(available - docked),
                preview,
            )
        };
        let registry = cx.global::<ShortcutRegistry>();
        let list_hints = (
            registry
                .hint(copy::REVIEW_LIST_PREVIOUS_HINT.as_str(), REVIEW_PREVIOUS_PULL_REQUEST_ID),
            registry.hint(copy::REVIEW_LIST_NEXT_HINT.as_str(), REVIEW_NEXT_PULL_REQUEST_ID),
        );
        let handle = |id: &'static str, side: SplitSide, width: f32| {
            split_pane_handle(
                id,
                dragging,
                side.axis(),
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.begin_drag(side, width, event, cx)
                }),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.panes.update(cx, |panes, _| panes.reset(side));
                    this.save_panes(cx);
                    cx.notify();
                }),
            )
        };
        let tree_handle = handle(REVIEW_TREE_HANDLE_ID, SplitSide::ReviewTree, tree_width);
        let side_handle = handle(REVIEW_SIDE_HANDLE_ID, SplitSide::ReviewSide, side_width);
        let preview = dock.map(|(dock, on_preview)| {
            div()
                .flex()
                .flex_none()
                .min_h_0()
                .child(handle(REVIEW_PREVIEW_HANDLE_ID, SplitSide::ReviewPreview, preview_width))
                .child(review_preview_dock(&dock, preview_width, &on_preview))
        });
        review_workspace(
            &ReviewWorkspace {
                header: header.as_ref(),
                title: SharedString::from(target.tab_title()),
                links: title_links.as_ref(),
                repository: &target.full_path,
                state: target.state.as_ref(),
                availability: self.model.availability(),
                loading: self.loading,
                overflow_open: self.overflow_open,
                verdict_menu_open: self.verdict_menu_open,
                stack: self.stack.layers(),
                stack_designation: target.stack_designation.as_deref(),
                list: target.list_position(),
                issue_entries: &issue_entries,
                tree_width,
                tree_collapsed,
                list_hints,
                side_width,
                rows: listing.rows,
                file_count: listing.file_count,
                changed_total: self.model.changed_file_total(),
                files_empty: self.model.files_empty(),
                selected: listing.selected,
                mode: self.mode,
                step_selected,
                step_count,
                tree_scroll: &self.tree_scroll,
                tree_scoped: self.model.scoped(),
                marks_available: self.model.marks_available(),
                notice: self.model.file_notice(self.linked.is_some()),
                preview_block: self
                    .linked
                    .is_none()
                    .then_some(copy::REVIEW_PREVIEW_UNLINKED.as_str()),
                preview_hover: matches!(
                    self.preview_runtime,
                    PreviewRuntimeState::Installing
                        | PreviewRuntimeState::Blocked(_)
                        | PreviewRuntimeState::ProbeFailed
                )
                .then_some(&on_preview_hover),
                patch_block: self
                    .linked
                    .is_none()
                    .then_some(copy::REVIEW_PATCH_UNLINKED.as_str())
                    .or(self.model.patch_block()),
                blocked: self.blocked,
                issues: &issue_keys,
                on_issue: ticketed.as_ref().map(|(_, _, _, on_open, _)| on_open),
                link_available: self.repository_unlinked(),
                analysis_busy: self.constellation.loading(),
                verdicts: &verdicts,
                side: ReviewSide {
                    tab: self.model.side_tab,
                    threads: self.model.threads(),
                    thread_ui: self.model.diff.thread_ui(),
                    list: &self.side_list,
                    threads_status: self.model.threads_status(),
                    pending_review: self.model.pending_review(),
                    confirming_pending_delete: self.confirming_pending_delete,
                    pending_busy: self.threads_writing.contains(&WriteKey::Pending),
                    pending_stale: self.model.pending_review_stale(),
                    checks: self.model.checks(),
                    checks_empty: self.model.checks_empty(),
                    check_runs: self.model.check_runs(),
                    now_seconds: chrono::Utc::now().timestamp(),
                    ci: self.ci.as_ref(),
                    pending: &pending_rows,
                    pending_phase: self.drafts.phase(),
                    pending_controls,
                    pending_edit,
                    analysis: self.analysis.as_ref(),
                    group_files: &group_files,
                    selected_file: self.model.selected(),
                    analysis_state: self.constellation.state(),
                    ownership: self.ownership.rows(),
                    runs: &self.agent_runs,
                    commits: CommitList {
                        unsynced: commits_unsynced,
                        listed: self.commits.listed(),
                        shown: self.commits.shown().map(|shown| shown.request.sha.as_str()),
                        head: self.model.head_oid(),
                        checks: self.model.checks(),
                        marks: &self.commits.marks,
                        open_run: on_commit_run.clone(),
                        scroll: &self.commit_scroll,
                        focus: &self.commit_focus,
                        cursor: self.commits.cursor(),
                        now_seconds: chrono::Utc::now().timestamp(),
                    },
                    notes: shown_review.map(|notes| ReviewNotes {
                        review: notes.review.as_ref(),
                        shown_head: self.model.head_oid(),
                        on_note: &on_note,
                        review_again: notes.can_review_again(),
                    }),
                },
            },
            diff,
            ReviewGutters { tree: tree_handle, side: side_handle },
            canvas,
            preview,
            overview,
            &on_action,
        )
        .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| this.dismiss_ticket(cx)))
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag_to(event, cx)))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, event: &MouseUpEvent, _, cx| {
                this.end_drag(cx);
                this.finish_pointer(event.position, cx);
            }),
        )
        .children(self.range_held().then(|| Self::gesture_tracker(entity.clone())))
        .children(dialog)
        .children(install_dialog)
        .children(unsent_dialog)
        .children(text_editor)
        .children(lfs_consent)
        .children(self.stack_open.then(|| stack_modal(&self.stack, &on_action)))
        .children(preview_card)
        .children(dependency_card)
        .children(blame_card)
        .children(fit_consent)
        .children(ticket_card)
        .children(check_log_dialog)
        .children(preview_dialogs.into_iter().flat_map(|(modal, form)| [modal, form]).flatten())
    }
}
