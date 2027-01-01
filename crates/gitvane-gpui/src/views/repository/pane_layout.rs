use super::*;
use crate::organisms::{ChoiceAction, LineMenuAction, LineNotes};
use crate::views::bind;
use gpui_component::scroll::Scrollable;
use texts::Caption;

impl RepositoryView {
    fn centre_bar(&self, find_panel: Div, cx: &mut Context<Self>) -> Div {
        let compare_form = menu_row(
            HISTORY_COMPARE_FORM_MENU_ID,
            copy::COMPARE_FORM_ACTION,
            false,
            press(cx.listener(|this, _: &ClickEvent, _, cx| this.open_compare_form(cx))),
        );
        let browse =
            self.graph_selected.as_ref().filter(|_| self.shown_stash.is_none()).map(|_| {
                menu_row(
                    REVISION_BROWSER_MENU_ID,
                    copy::REVISION_BROWSER_ACTION,
                    false,
                    press(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.open_revision_browser(cx)),
                    ),
                )
            });
        let refused = self.refused(WriteAction::Rebase);
        let purge = reason_menu_row(
            HISTORY_PURGE_MENU_ID,
            copy::COMMON_REMOVE_FROM_HISTORY,
            refused.clone(),
            None,
            false,
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.history_menu_open = false;
                this.open_history_purge(None, cx);
                cx.notify();
            }),
        );
        let bisect = reason_menu_row(
            HISTORY_BISECT_MENU_ID,
            copy::BISECT_HISTORY_MENU_ACTION,
            refused,
            None,
            false,
            cx.listener(|this, _: &ClickEvent, _, cx| this.open_bisect_from_history(cx)),
        );
        let panel = self.history_menu_open.then(|| {
            v_flex()
                .child(compare_form)
                .children(browse)
                .child(purge)
                .child(bisect)
                .into_any_element()
        });
        let toggle = |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
            this.toggle_history_menu(cx)
        };
        let trigger = icon_button(
            HISTORY_ACTIONS_ID,
            IconName::Ellipsis,
            copy::HISTORY_ACTIONS,
            IconButtonKind::Toggle { pressed: self.history_menu_open },
            press(cx.listener(toggle)),
        );
        let menu = dropdown_host(
            HISTORY_ACTIONS_ID,
            open_on_arrows(trigger, self.history_menu_open, cx.listener(toggle)),
            panel,
            theme::HISTORY_MENU_WIDTH_PX,
            DropdownAlign::End,
            cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_history_menu(cx)),
        );
        let compare = self.compare_order().map(|_| {
            secondary_button(
                HISTORY_COMPARE_ID,
                copy::COMMON_COMPARE,
                cx.listener(|this, _: &ClickEvent, _, cx| this.compare_selected(cx)),
            )
            .into_any_element()
        });
        let actions = match self.kind().history_only() {
            true => Vec::new(),
            false => [menu.into_any_element()].into_iter().chain(compare).collect(),
        };
        centre_bar(vec![find_panel.flex_1().min_w_0().into_any_element()], actions)
    }

    fn set_layout(&mut self, layout: DiffLayout, cx: &mut Context<Self>) {
        self.shown_diff_mut().set_layout(layout);
        cx.notify();
    }

    pub(super) fn split_handle(
        &self,
        id: &'static str,
        side: SplitSide,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let active = self.drag.is_some_and(|drag| drag.side() == side);
        split_pane_handle(
            id,
            active,
            side.axis(),
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.begin_drag(side, event, window, cx)
            }),
            cx.listener(move |this, _: &ClickEvent, _, cx| this.reset_split(side, cx)),
        )
    }

    fn reset_split(&mut self, side: SplitSide, cx: &mut Context<Self>) {
        let default = SplitLayout::new(side);
        match side {
            SplitSide::Sidebar => self.sidebar = default,
            SplitSide::Inspector => self.inspector = default,
            SplitSide::PullRequest => self.pull_request_detail = default,
            SplitSide::Diff => self.diff_height = side.default_size(),
            SplitSide::ReviewTree | SplitSide::ReviewSide | SplitSide::ReviewPreview => {
                self.review_panes.reset(side)
            }
            SplitSide::CommitDock => {
                self.commit_dock = default;
                self.diff_pane_touched = true;
                self.persist_pane_layout(cx);
            }
            SplitSide::Terminal => {}
        }
        cx.notify();
    }

    fn begin_drag(
        &mut self,
        side: SplitSide,
        event: &MouseDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let size = match side {
            SplitSide::Sidebar => self.sidebar.width,
            SplitSide::Inspector => self.inspector.width,
            SplitSide::PullRequest => self.pull_request_detail.width,
            SplitSide::Diff => self.diff_height,
            SplitSide::CommitDock => self.commit_dock.width,
            SplitSide::ReviewSide => {
                self.review_panes.side_width(crate::views::stage_width(window))
            }
            SplitSide::ReviewTree | SplitSide::ReviewPreview => {
                self.review_panes.layout(side).width
            }
            SplitSide::Terminal => side.default_size(),
        };
        self.drag = Some(SplitDrag::begin(side, side.pointer(event.position), size));
        cx.notify();
    }

    fn column_gesture(
        &mut self,
        column: GraphColumn,
        gesture: ColumnGesture,
        cx: &mut Context<Self>,
    ) {
        match gesture {
            ColumnGesture::Begin(pointer_x) => self.graph_columns.begin(column, pointer_x),
            ColumnGesture::Reset => self.graph_columns.reset(column),
        }
        cx.notify();
    }

    pub(super) fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.graph_columns.dragging().is_some() {
            if event.pressed_button == Some(MouseButton::Left) {
                self.graph_columns.drag_to(f32::from(event.position.x));
            } else {
                self.graph_columns.end();
            }
            cx.notify();
            return;
        }
        let Some(drag) = self.drag else {
            return;
        };
        if event.pressed_button == Some(MouseButton::Left) {
            let pointer = drag.side().pointer(event.position);
            let size = drag.size_at(pointer);
            let mut held = true;
            match drag.side() {
                SplitSide::Sidebar => self.sidebar.width = size,
                SplitSide::Inspector => self.inspector.width = size,
                SplitSide::PullRequest => self.pull_request_detail.width = size,
                SplitSide::Diff => self.diff_height = size,
                side @ (SplitSide::ReviewTree
                | SplitSide::ReviewSide
                | SplitSide::ReviewPreview) => self.review_panes.layout_mut(side).width = size,
                SplitSide::CommitDock => held = self.commit_dock.follow_folding(drag, pointer),
                SplitSide::Terminal => {}
            }
            self.diff_pane_touched = true;
            if !held {
                self.end_drag(cx);
            }
        } else {
            self.drag = None;
        }
        cx.notify();
    }

    pub(super) fn end_drag(&mut self, cx: &mut Context<Self>) {
        self.graph_columns.end();
        if self.drag.take().is_some() {
            if self.pane_layout_changed() {
                self.persist_pane_layout(cx);
            }
            cx.notify();
        }
    }

    pub(super) fn diff_surface(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let on_layout: LayoutAction = bind(&entity, Self::set_layout);
        let on_focus = Self::view_action(&entity, Self::toggle_focus);
        let on_close: CloseAction = {
            let entity = entity.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                entity.update(cx, |view, cx| view.close_diff(window, cx))
            })
        };
        let history = self.shown_slot() == DiffSlot::History;
        let git_reads = !self.kind().history_only();
        let hunk_action = (history && git_reads).then(|| self.hunk_action(cx)).flatten();
        let line_action = history.then(|| self.line_action(cx)).flatten();
        let revision_file = self.revision_file();
        let on_edit =
            (history && git_reads).then(|| self.edit_action(revision_file.is_some(), cx)).flatten();
        let on_context: GapAction = {
            let entity = entity.clone();
            Rc::new(move |file: usize, gap: usize, intent: ContextIntent, cx: &mut App| {
                entity.update(cx, |view, cx| view.context_intent(file, gap, intent, cx));
            })
        };
        let on_lfs_download: LfsDownloadAction = {
            let entity = entity.clone();
            let slot = self.shown_slot();
            Rc::new(move |target: LfsDownloadTarget, cx: &mut App| {
                entity.update(cx, |view, cx| view.start_lfs_download(slot, target, cx));
            })
        };
        let revision_tools = history && !self.comparing() && revision_file.is_some();
        let (file_path, revision) = revision_file.unzip();
        let on_mode: ModeAction = bind(&entity, Self::set_diff_mode);
        let on_history = Self::view_action(&entity, Self::toggle_history);
        let on_blame = Self::view_action(&entity, Self::toggle_blame);
        let on_switch_basis = Self::view_action(&entity, Self::switch_compare_basis);
        let on_blame_hover = Self::blame_hover_action(&entity);
        let picture_of = |email: &str| self.graph.picture_of(email);
        let blame_card = self.blame_card_host(cx);
        let on_navigate = bind(&entity, Self::detail_intent);
        let on_whitespace = Self::view_action(&entity, Self::toggle_whitespace);
        let on_wrap = Self::view_action(&entity, Self::toggle_wrap);
        let on_less_all = Self::view_action(&entity, Self::less_all_context);
        let on_token = self.dependency_token_hover(cx);
        let on_open_agent_tab = Self::view_action(&entity, |view, cx| {
            view.local_review_action(LocalReviewAction::SelectTab(LocalReviewTab::Agent), cx)
        });
        let dependency_card = self.dependency_card_host(cx);
        let (on_issue, _) = self.card_actions(&entity);
        let on_ticket = Self::ticket_hover(&entity);
        let on_hunk_step: HunkStepAction = bind(&entity, Self::step_diff_hunk);
        let on_notes: ChoiceAction<String> = {
            let entity = entity.clone();
            Rc::new(move |path: String, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.open_code_notes(view.notes_checkout(), path, None, cx)
                })
            })
        };
        let on_line_menu: LineMenuAction = {
            let entity = entity.clone();
            Rc::new(move |file: usize, line: u32, position: Point<Pixels>, cx: &mut App| {
                entity.update(cx, |view, cx| view.open_diff_line_menu(file, line, position, cx))
            })
        };
        let viewer = DiffViewer {
            model: self.shown_diff(),
            scroll: &self.diff_scroll,
            hunk_action: hunk_action.as_ref(),
            line_action: line_action.as_ref(),
            range_action: None,
            composer: None,
            focused: self.diff_pane.is_expanded(),
            on_focus: &on_focus,
            on_close: &on_close,
            close_focus: &self.diff_close_focus,
            on_edit: on_edit.as_ref(),
            tools: file_path.as_deref().zip(revision.as_deref()).filter(|_| revision_tools).map(
                |(path, _)| DiffTools {
                    file: FileText { path, content: &self.file_content },
                    on_mode: &on_mode,
                    on_history: git_reads.then_some(&on_history),
                    inspection: &self.detail.inspection,
                    inspection_scroll: &self.inspection_scroll,
                    on_navigate: &on_navigate,
                    on_whitespace: git_reads.then_some(&on_whitespace),
                },
            ),
            blame: revision.as_deref().filter(|_| revision_tools && git_reads).map(|revision| {
                BlameTools {
                    revision,
                    on_blame: Some(&on_blame),
                    on_blame_hover: &on_blame_hover,
                    blame_highlight: self.blame_card.hovered(),
                    blame: &self.detail.blame,
                    picture_of: &picture_of,
                }
            }),
            on_context: &on_context,
            on_less_all: &on_less_all,
            on_hunk_step: &on_hunk_step,
            on_wrap: &on_wrap,
            dependencies: Some(DependencyLens {
                model: self.dependencies_in(self.shown_slot()),
                on_token: &on_token,
            }),
            agent_markers: (self.shown_slot() == DiffSlot::Review).then_some(AgentMarkers {
                suggestions: self.local_review.pending_suggestions(),
                on_open: &on_open_agent_tab,
                label: Some(copy::DIFF_AGENT_MARKER_LABEL),
            }),
            notes: (self.shown_slot() == DiffSlot::History).then_some(LineNotes {
                model: &self.code_notes.model,
                on_open: &on_notes,
                on_menu: &on_line_menu,
            }),
            on_thread: None,
            tickets: Some(TicketLinks {
                binding: self.settings.issue_binding(),
                on_open: &on_issue,
                on_hover: &on_ticket,
            }),
            review_mark: None,
            relation: self
                .range_files()
                .filter(|_| self.shown_slot() == DiffSlot::History)
                .and_then(|range| Some((range.old_is_ancestor()?, range.basis()?)))
                .map(|(ancestor, basis)| match ancestor {
                    true => Relation { label: copy::COMPARE_OLD_IS_ANCESTOR, switch: None },
                    false => Relation {
                        label: basis.label(),
                        switch: basis.other().map(|other| (other.label(), &on_switch_basis)),
                    },
                }),
            on_lfs_download: &on_lfs_download,
        };
        let diff = diff_viewer(&viewer, &on_layout)
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                if this.dependency_card.open().is_some() {
                    this.dismiss_dependency_card();
                    cx.notify();
                }
            }))
            .children(dependency_card)
            .children(blame_card);
        let surface = match self.source.path() {
            Some(path) if history && self.source.phase() != SourcePhase::Closed => {
                let on_save = Self::view_action(&entity, Self::save_source);
                let on_cancel = Self::view_action(&entity, Self::cancel_source);
                let on_reload = Self::view_action(&entity, Self::open_source);
                source_editor(SourceEditor {
                    path,
                    input: self.source_input(),
                    dirty: self.source.dirty(),
                    saving: self.source.phase() == SourcePhase::Saving,
                    stale: self.source.stale(),
                    actions: Some(SourceActions {
                        on_save: &on_save,
                        on_cancel: &on_cancel,
                        on_reload: &on_reload,
                    }),
                })
            }
            _ => {
                let listed =
                    self.range_files().is_some() || self.diff.status() == DiffStatus::Ready;
                let files = (history && self.comparing()).then(|| {
                    v_flex()
                        .flex_none()
                        .h(px(theme::SOURCE_LIST_MAX_HEIGHT_PX))
                        .children(listed.then(|| self.diff_file_list(cx).flex_1().min_h_0()))
                });
                let detail_pane = self.dependency_detail_pane(cx);
                if files.is_none() && detail_pane.is_none() {
                    diff
                } else {
                    v_flex().flex_1().min_h_0().children(files).child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .child(diff.flex_1().min_w_0())
                            .children(detail_pane),
                    )
                }
            }
        };
        surface.track_focus(&self.diff_focus)
    }

    pub(super) fn shows_working_column(&self) -> bool {
        self.graph_selected.is_none() && self.shown_stash.is_none() && !self.kind().history_only()
    }

    pub fn right_controls_width_px(&self) -> f32 {
        if self.subview == RepositorySubview::History && self.shows_working_column() {
            self.inspector.rendered_width()
        } else {
            0.0
        }
    }

    fn toggle_focus(&mut self, cx: &mut Context<Self>) {
        self.diff_pane.toggle_expanded();
        self.drag = None;
        cx.notify();
    }

    pub fn subview(&self) -> RepositorySubview {
        self.subview
    }

    pub fn diff_paths(&self) -> Vec<String> {
        self.diff.new_paths()
    }

    pub fn show_subview(&mut self, subview: RepositorySubview, cx: &mut Context<Self>) {
        self.open_row_menu = None;
        if subview == RepositorySubview::History && self.shown_stash.is_some() {
            self.leave_stash();
            cx.notify();
        }
        if subview == self.subview {
            if self.overlay_open() || self.management.branch_form_open() {
                self.close_panels(cx);
                cx.notify();
            }
            return;
        }
        let action = (subview == RepositorySubview::Stacks).then_some(WriteAction::Stack);
        let refused = self.kind().history_only() && subview != RepositorySubview::History
            || self.kind().refusal_for(action).is_some();
        if refused || !self.close_panels(cx) {
            return;
        }
        self.close_subviews();
        self.repository_pull_requests.cancel_view_naming();
        self.issues.clear_request();
        self.refresh_coupling(cx);
        self.dependencies_mut(DiffSlot::History).dismiss_detail();
        self.subview = subview;
        self.leave_graph_hover(cx);
        match subview {
            RepositorySubview::History => {}
            RepositorySubview::PullRequests => self.show_repository_pull_requests(cx),
            RepositorySubview::Stacks => self.load_stacks(None, cx),
            RepositorySubview::Issues => self.refresh_issues(cx),
            RepositorySubview::Insights => {
                self.insights.open();
                self.load_insights(cx);
                self.load_branch_ci(cx);
            }
            RepositorySubview::Ci => self.show_ci(cx),
            RepositorySubview::Dependencies => self.load_dependency_inventory(cx),
            RepositorySubview::Agents => {}
        }
        cx.emit(RepositoryEvent::SubviewChanged);
        cx.notify();
    }

    fn segment(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        on_click: ClickHandler,
        cx: &mut Context<Self>,
    ) -> Segment {
        Segment {
            id: id.into(),
            label: label.into(),
            active,
            focus: Some(self.toolbar_focus.handle(&id.into(), cx)),
            on_click: matches!(self.state, RepositoryState::Ready(_)).then_some(on_click),
            reason: None,
        }
    }

    fn subview_segment(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        subview: RepositorySubview,
        cx: &mut Context<Self>,
    ) -> Segment {
        let on_click = Box::new(
            cx.listener(move |this, _: &ClickEvent, _, cx| this.show_subview(subview, cx)),
        );
        self.segment(
            id,
            label,
            self.subview == subview && self.settings.tab().is_none(),
            on_click,
            cx,
        )
    }

    fn view_segments(&self, cx: &mut Context<Self>) -> Vec<Segment> {
        let agents = self.agents.as_ref().map(|agents| {
            let needs_you = agents.read(cx).repository_needs_you_count();
            let label = copy::agents_tab(needs_you);
            self.subview_segment(AGENTS_OPEN_ID, label, RepositorySubview::Agents, cx)
        });
        let mut segments = vec![
            self.subview_segment(
                VIEW_HISTORY_ID,
                copy::COMMON_HISTORY,
                RepositorySubview::History,
                cx,
            ),
            self.subview_segment(
                REPO_PR_OPEN_ID,
                copy::VIEW_PRS,
                RepositorySubview::PullRequests,
                cx,
            ),
            self.subview_segment(
                STACK_TOGGLE_ID,
                copy::COMMON_STACKS,
                RepositorySubview::Stacks,
                cx,
            ),
            self.subview_segment(CI_OPEN_ID, copy::COMMON_CI, RepositorySubview::Ci, cx),
            self.subview_segment(
                ISSUES_BUTTON_ID,
                copy::COMMON_ISSUES,
                RepositorySubview::Issues,
                cx,
            ),
            self.subview_segment(
                INSIGHTS_OPEN_ID,
                copy::INSIGHTS_OPEN,
                RepositorySubview::Insights,
                cx,
            ),
            self.subview_segment(
                DEPENDENCIES_OPEN_ID,
                copy::COMMON_DEPENDENCIES,
                RepositorySubview::Dependencies,
                cx,
            ),
        ];
        segments.extend(agents);
        if let Some(reason) = self.refused(WriteAction::Stack) {
            for segment in
                segments.iter_mut().filter(|segment| segment.id.as_ref() == STACK_TOGGLE_ID)
            {
                segment.on_click = None;
                segment.reason = Some(reason.clone());
            }
        }
        if self.kind().history_only() {
            segments.truncate(1);
        }
        segments
    }

    pub(super) fn toggle_row_menu(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.switcher_menu = None;
        self.toolbar_menu = None;
        self.commands.close();
        self.management.close_branch_form();
        self.open_row_menu = (self.open_row_menu != Some(id)).then_some(id);
        cx.notify();
    }

    pub(super) fn dismiss_row_menu(&mut self, cx: &mut Context<Self>) {
        self.open_row_menu = None;
        cx.notify();
    }

    pub(super) fn row_menu(
        &self,
        trigger_id: &'static str,
        tooltip: impl Into<Caption>,
        items: Vec<OverflowItem>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let tooltip: Caption = tooltip.into();
        overflow_menu(
            OverflowMenu {
                trigger_id,
                tooltip,
                items,
                open: self.open_row_menu == Some(trigger_id),
                focus: Some(self.toolbar_focus.handle(&trigger_id.into(), cx)),
            },
            Box::new(
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_row_menu(trigger_id, cx)
                }),
            ),
            cx.listener(|this, _: &MouseDownEvent, _, cx| this.dismiss_row_menu(cx)),
        )
    }

    fn view_tabs(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let segments = self.view_segments(cx);
        if !compact || self.kind().history_only() {
            return segmented_control(segments);
        }
        let (active, rest) = segments.into_iter().partition::<Vec<_>, _>(|segment| segment.active);
        let items = rest
            .into_iter()
            .filter_map(|Segment { id, label, on_click, .. }| {
                on_click.map(|on_click| OverflowItem {
                    id: view_menu_item_id(&id),
                    label,
                    selected: None,
                    on_click,
                })
            })
            .collect();
        let menu = self.row_menu(VIEW_MENU_ID, copy::VIEW_MENU, items, cx);
        layout::inline(px(theme::SPACE_8_PX))
            .children((!active.is_empty()).then(|| segmented_control(active)))
            .children(menu)
    }

    pub fn parent_identity(&self) -> (PathBuf, SharedString) {
        (self.path.clone(), self.repository_label.clone())
    }

    pub fn set_parent(&mut self, parent: (PathBuf, SharedString)) {
        self.parent = Some(parent);
    }

    fn parent_link(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (path, label) = self.parent.as_ref()?;
        let target = path.clone();
        let name = label.clone();
        Some(
            div()
                .debug_selector(|| BACK_TO_PARENT_ID.to_owned())
                .flex_shrink_0()
                .child(text_action(
                    BACK_TO_PARENT_ID,
                    copy::back_to_parent(&name),
                    press(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(RepositoryEvent::Open(target.clone()))
                    })),
                ))
                .into_any_element(),
        )
    }

    pub(super) fn toolbar(&self, width_px: f32, cx: &mut Context<Self>) -> Div {
        let state = self.state_item(ToolbarSpace::new(width_px, true), cx);
        let space = ToolbarSpace::new(width_px, state.is_some());
        let enabled = matches!(self.state, RepositoryState::Ready(_));
        let repository_panel = self
            .switcher_open(SwitcherMenu::Repository)
            .then(|| self.switcher_panel(SwitcherMenu::Repository, cx));
        let history_only = self.kind().history_only();
        let refused = self.kind().refusal(WriteAction::Branch);
        let repository = self.switcher_trigger(
            (SwitcherMenu::Repository, true),
            Switcher {
                id: REPOSITORY_SWITCHER_ID.into(),
                glyph: None,
                label: Some(self.repository_label.clone()),
                tooltip: match (self.remote_host.as_deref(), self.shows_path()) {
                    (Some(location), _) => {
                        copy::repository_switcher_tooltip(&self.repository_label, location)
                    }
                    (None, true) => copy::repository_switcher_tooltip(
                        &self.repository_label,
                        &self.path.to_string_lossy(),
                    ),
                    (None, false) => self.repository_label.to_string(),
                }
                .into(),
                accent: false,
                badge: None,
            },
            repository_panel,
            DropdownAlign::Start,
            theme::GRAPH_MENU_WIDTH_PX,
            cx,
        );
        let branch_label = match &self.state {
            RepositoryState::Ready(data) => match data.current_branch() {
                Some(name) => SharedString::from(name.to_owned()),
                None => match self.working.unborn_label() {
                    Some(label) => SharedString::from(label),
                    None => SharedString::from(copy::COMMON_DETACHED),
                },
            },
            _ => SharedString::from(copy::COMMON_BRANCHES),
        };
        let branch_tooltip = copy::branch_switcher_tooltip(&branch_label);
        let branch_name = branch_label.clone();
        let branch_panel = self
            .switcher_open(SwitcherMenu::Branch)
            .then(|| self.switcher_panel(SwitcherMenu::Branch, cx));
        let branch = self.switcher_trigger(
            (SwitcherMenu::Branch, enabled && refused.is_none() && !self.ref_actions_pending()),
            Switcher {
                id: BRANCH_SWITCHER_ID.into(),
                glyph: Some(IconName::GitBranch),
                label: Some(branch_label),
                tooltip: match refused {
                    Some(reason) => reason.into(),
                    None => branch_tooltip.into(),
                },
                accent: true,
                badge: None,
            },
            branch_panel,
            DropdownAlign::Start,
            theme::GRAPH_MENU_WIDTH_PX,
            cx,
        );
        let undo = (!history_only && (state.is_none() || space.command_text())).then(|| {
            crate::organisms::undo_controls(
                &self.undo,
                self.undo_unavailable_reason().map(|text| text.as_str()),
                &self.operation_handler(cx),
            )
        });
        let start = h_flex()
            .flex_shrink_1()
            .gap(px(theme::SPACE_8_PX))
            .min_w_0()
            .children(self.parent_link(cx))
            .child(shrinking(repository, &self.repository_label, space))
            .children((!history_only).then(|| shrinking(branch, &branch_name, space)))
            .child(toolbar_divider())
            .child(self.view_tabs(space.compact(), cx).flex_shrink_0())
            .children(undo)
            .children(state);
        surface(SurfaceVariant::Island)
            .debug_selector(|| REPOSITORY_TOOLBAR_SELECTOR.to_owned())
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(theme::SPACE_8_PX))
            .px(px(theme::SPACE_8_PX))
            .h(px(theme::sized(theme::CONTROL_H_LG_PX)))
            .flex_shrink_0()
            .child(start)
            .child(self.toolbar_actions(space, cx))
    }

    fn history_columns(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let found = self.graph.find_hits(self.find.query());
        let scope = self.code_search.scope();
        let files = self.code_search.files().len();
        let find_counter: SharedString = match scope {
            FindScope::Commits if !self.find.query().is_empty() => {
                copy::find_counter(self.find_position(&found), found.len()).into()
            }
            FindScope::Files if files > 0 => {
                copy::find_counter(Some(self.code_search.selected()), files).into()
            }
            FindScope::Commits | FindScope::Files | FindScope::History | FindScope::Filtered => {
                SharedString::default()
            }
        };
        let stepping = match scope {
            FindScope::Commits => !found.is_empty(),
            FindScope::Files => files > 0,
            FindScope::History | FindScope::Filtered => false,
        };
        let on_find_key = cx.listener(|this, event: &KeyDownEvent, window, cx| {
            match find_key(&event.keystroke) {
                Some(FindKey::Close) => {
                    cx.stop_propagation();
                    this.clear_find(window, cx)
                }
                Some(FindKey::Step(forward)) => {
                    cx.stop_propagation();
                    match this.code_search.scope() {
                        FindScope::Commits => this.step_find(forward, cx),
                        FindScope::Files => this.submit_file_search(cx),
                        FindScope::History => this.run_code_search(cx),
                        FindScope::Filtered => this.run_filtered_history(cx),
                    }
                }
                None if this.code_search.scope() == FindScope::Files => {
                    let forward = match event.keystroke.key.as_str() {
                        KEY_DOWN => true,
                        KEY_UP => false,
                        _ => return,
                    };
                    cx.stop_propagation();
                    this.step_results(forward, cx)
                }
                None => {}
            }
        });
        let find_panel = {
            find_bar(
                |trailing| {
                    self.search_field_with(GRAPH_FIND_ID, |state| {
                        adorned_input_field(state, trailing)
                    })
                    .on_key_down(on_find_key)
                },
                layout::inline(layout::COMPACT)
                    .child(
                        mode_pill(
                            COMMIT_SEARCH_SCOPE_ID,
                            copy::COMMON_COMMITS,
                            scope == FindScope::Commits,
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.select_find_scope(FindScope::Commits, cx)
                            }),
                        )
                        .hint(copy::HISTORY_FIND_PLACEHOLDER),
                    )
                    .when(!self.kind().history_only(), |pills| {
                        pills
                            .child(
                                mode_pill(
                                    CODE_SEARCH_FILES_SCOPE_ID,
                                    copy::CODE_SEARCH_FILES_SCOPE,
                                    scope == FindScope::Files,
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.select_find_scope(FindScope::Files, cx)
                                    }),
                                )
                                .hint(copy::CODE_SEARCH_FILES_PLACEHOLDER),
                            )
                            .child(
                                mode_pill(
                                    CODE_SEARCH_SCOPE_ID,
                                    copy::CODE_SEARCH_SCOPE,
                                    scope == FindScope::History,
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.select_find_scope(FindScope::History, cx)
                                    }),
                                )
                                .hint(copy::CODE_SEARCH_PLACEHOLDER),
                            )
                            .child(
                                mode_pill(
                                    COMMIT_FILTER_SCOPE_ID,
                                    copy::COMMIT_FILTER_SCOPE,
                                    scope == FindScope::Filtered,
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.select_find_scope(FindScope::Filtered, cx)
                                    }),
                                )
                                .hint(copy::FILTER_SEARCH_PLACEHOLDER),
                            )
                    }),
                find_counter,
                stepping,
                FindBarHandlers {
                    previous: Box::new(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.step_results(false, cx)),
                    ),
                    next: Box::new(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.step_results(true, cx)),
                    ),
                    close: Box::new(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.clear_find(window, cx)),
                    ),
                },
            )
        };
        let code_reveal: CodeSearchReveal = {
            let entity = entity.clone();
            Rc::new(move |sha: &str, cx: &mut App| {
                entity.update(cx, |view, cx| view.reveal_commit(sha, cx))
            })
        };
        let code_open: CodeSearchOpen = {
            let entity = entity.clone();
            Rc::new(move |position: usize, cx: &mut App| {
                entity.update(cx, |view, cx| view.open_file_match(position, cx))
            })
        };
        let code_panel = self.code_search.shows_results().then(|| {
            code_search_panel(&self.code_search, &code_reveal, &code_open, &self.file_hits_scroll)
                .into_any_element()
        });
        let found_overlay = dropdown_host(
            CODE_SEARCH_OVERLAY_ID,
            div().w_full(),
            code_panel,
            PanelWidth::Trigger,
            DropdownAlign::Start,
            |_, _, _| {},
        )
        .w_full();
        let body = v_flex().flex_1().min_w_0().min_h_0().child(found_overlay).child(
            self.history_scopes
                .rows
                .clone()
                .cached(StyleRefinement::default().flex_1().min_h_0().w_full()),
        );
        let bar = self.centre_bar(find_panel, cx);
        let handle = (!self.sidebar.is_collapsed())
            .then(|| self.split_handle(SPLIT_HANDLE_ID, SplitSide::Sidebar, cx));
        let expanded = self.diff_pane.is_expanded();
        let diff = self.shown_diff();
        let diff_pane_empty = (diff.status() == DiffStatus::Idle
            || (diff.reloads_in_place() && diff.status() == DiffStatus::Ready && diff.is_empty()))
            && self.source.path().is_none();
        let dock = if self.diff_pane.is_closed() || (!expanded && diff_pane_empty) {
            DiffDock::Closed
        } else if expanded {
            DiffDock::Focused
        } else {
            DiffDock::Docked(self.diff_height)
        };
        let inspector_handle = (!self.inspector.is_collapsed())
            .then(|| self.split_handle(INSPECTOR_SPLIT_HANDLE_ID, SplitSide::Inspector, cx));
        let sidebar = self
            .history_scopes
            .sidebar
            .clone()
            .map(|sidebar| sidebar.cached(Self::pane_style(self.sidebar.rendered_width())));
        let detail: Option<AnyView> = if self.shows_working_column() {
            Some(self.history_scopes.working.clone().into())
        } else {
            self.history_scopes.detail.clone().map(Into::into)
        };
        let detail =
            detail.map(|view| view.cached(Self::pane_style(self.inspector.rendered_width())));
        let layout = div().flex().flex_1().min_h_0().children(sidebar).child(split_gutter(handle));
        match &self.shown_stash {
            Some(preview) => layout.child(self.stash_centre(preview, cx)),
            None => layout
                .child(self.workbench(bar, body, dock, cx))
                .child(split_gutter(inspector_handle))
                .children(detail),
        }
    }

    pub(super) fn issues_inputs(&self) -> IssuesInputs {
        IssuesInputs {
            revisions: [self.issues.mutations(), self.triage.mutations()],
            card: (self.issue_card.open().map(str::to_owned), self.issue_card.anchor()),
            data_revision: self.data_revision,
            subview: self.subview,
            scroll: scroll_bits(&self.issues_scroll),
            clock: relative_bucket(SystemTime::now()),
        }
    }

    pub(super) fn dependencies_inputs(&self) -> DependenciesInputs {
        DependenciesInputs {
            revision: self.dependencies[DiffSlot::History as usize].mutations(),
            subview: self.subview,
            clock: relative_bucket(SystemTime::now()),
        }
    }

    pub(super) fn history_rows(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.cover_graph();
        self.page_history(cx);
        let entity = cx.entity();
        let found = self.graph.find_hits(self.find.query());
        let on_commit: CommitSelect = {
            let entity = entity.clone();
            Rc::new(
                move |sha: &str, parents: &[String], gesture: SelectionGesture, cx: &mut App| {
                    entity.update(cx, |view, cx| {
                        view.choose_commit(sha, parents.to_vec(), gesture, cx)
                    });
                },
            )
        };
        let on_menu: CommitAction = {
            let entity = entity.clone();
            Rc::new(move |sha: &str, cx: &mut App| {
                entity.update(cx, |view, cx| view.toggle_menu(sha, cx));
            })
        };
        let on_branch_hover: CardHover = Self::hover_action(&entity, Self::hover_branch_card);
        let on_commit_focus: CommitFocus = {
            let entity = entity.clone();
            Rc::new(move |sha: &str, entered: bool, cx: &mut App| {
                entity.update(cx, |view, cx| view.hover_commit(sha, entered, cx));
            })
        };
        let on_commit_reorder: CommitReorder = {
            let entity = entity.clone();
            Rc::new(move |source: &str, target: &str, cx: &mut App| {
                entity.update(cx, |view, cx| view.reorder_commits(source, target, cx));
            })
        };
        let on_ref_act: RefAct = {
            let entity = entity.clone();
            Rc::new(move |entry: &GraphRefView, cx: &mut App| {
                entity.update(cx, |view, cx| view.ref_action(entry, cx));
            })
        };
        let on_uncommitted: UncommittedSelect = {
            let entity = entity.clone();
            Rc::new(move |path: &str, cx: &mut App| {
                entity.update(cx, |view, cx| view.select_worktree(path, cx));
            })
        };
        let on_open_worktree: WorktreeOpen = {
            let entity = entity.clone();
            Rc::new(move |path: &str, cx: &mut App| {
                entity.update(cx, |_, cx| cx.emit(RepositoryEvent::Open(PathBuf::from(path))));
            })
        };
        let on_column: ColumnGestureHandler = {
            let entity = entity.clone();
            Rc::new(move |column: GraphColumn, gesture: ColumnGesture, cx: &mut App| {
                entity.update(cx, |view, cx| view.column_gesture(column, gesture, cx));
            })
        };
        let on_commit_context: ContextRequest = {
            let entity = entity.clone();
            Rc::new(move |sha: &str, position: Point<Pixels>, cx: &mut App| {
                entity.update(cx, |view, cx| view.open_commit_menu(sha, position, cx));
            })
        };
        let card = self.commit_card_view();
        let branch = self.branch_card_view();
        let (on_issue, on_issue_hover) = self.card_actions(&entity);
        let on_card_hover: CardHover = Self::hover_action(&entity, Self::hover_commit_card);
        let on_card_dismiss: DismissHandler = Self::view_action(&entity, Self::dismiss_commit_card);
        let branch_edit = self.draft_edit_handler(cx);
        let branch_action = bind(&cx.entity(), Self::management_action);
        let on_insights_toggle: InsightsToggleAction =
            Self::view_action(&entity, Self::toggle_insights);
        let on_insight_pick: BinPick = bind(&entity, Self::pick_insight_bin);
        let on_insight_clear: InsightsClear = Self::view_action(&entity, Self::clear_insights);
        let on_heat_metric: ActionHandler<Option<GraphHeatMetric>> =
            bind(&entity, Self::select_heat_metric);
        let insights = Some(GraphInsightsProps {
            state: &self.graph_insights,
            on_toggle: &on_insights_toggle,
            on_pick: &on_insight_pick,
            on_clear: &on_insight_clear,
            heat: &self.graph_heat,
            on_metric: &on_heat_metric,
        });
        let branch_drop = self.branch_drop_wiring(&entity);
        let on_agent_run: RunOpen = Self::view_run(&entity);
        let branch_target = self.management.branch_form_sha();
        let on_command: CommandHandler = bind(&entity, Self::command_action);
        let history = commit_graph(
            &CommitGraph {
                covered_px: self.graph_covered_px,
                model: &self.graph,
                found: &found,
                scroll: &self.graph_scroll,
                selected: self.graph_selected.as_deref(),
                members: &self.graph_members,
                columns: &self.graph_columns,
                now: epoch_seconds(SystemTime::now()),
                menu: self.graph_menu.as_deref(),
                menu_highlight: self.graph_menu_highlight.index(),
                hover: self.graph_hover.shown(),
                card: card.as_ref(),
                branch_card: branch.as_ref(),
                branch_anchor: self.branch_card.anchor(),
                card_anchor: self.card.anchor(),
                card_pinned: self.card.pinned(),
                issue_card_open: self.pill_card.open().is_some(),
                cursor: self
                    .rows_focus
                    .is_focused(window)
                    .then_some(self.card.cursor.as_deref())
                    .flatten(),
                uncommitted_selected: self.selected_worktree(),
                open_pending: self.ref_actions_pending(),
                issue_binding: self.settings.issue_binding(),
                insights,
                heat: &self.graph_heat,
                reorder: self.history_reorder.gate(reorder_block(&self.operations)),
                branch_draft: branch_target.map(|sha| {
                    let draft = BranchNameDraft {
                        name: &self.management.drafts()[PRIMARY_FIELD],
                        focus: &self.management_focus,
                        on_edit: &branch_edit,
                        on_action: &branch_action,
                    };
                    (sha, draft)
                }),
                bisect: self.bisect_marks(),
                agent_marks: &self.agent_marks,
                shallow: self.shallow,
            },
            &CommitGraphHandlers {
                on_command: &on_command,
                on_select: &on_commit,
                on_menu: &on_menu,
                on_uncommitted: &on_uncommitted,
                on_open_worktree: &on_open_worktree,
                on_column: &on_column,
                on_context: &on_commit_context,
                on_branch: &on_branch_hover,
                on_card: &on_card_hover,
                on_card_dismiss: &on_card_dismiss,
                on_issue: &on_issue,
                on_issue_hover: &on_issue_hover,
                on_act: &on_ref_act,
                on_focus: &on_commit_focus,
                on_reorder: &on_commit_reorder,
                branch_drop: &branch_drop,
                on_agent_run: &on_agent_run,
            },
        );
        let rows = commit_rows_scope(history, &self.rows_focus)
            .id(HISTORY_ROWS_SCOPE_ID)
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !*over {
                    this.settle_hover(None, cx)
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.rows_focus, cx)
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !this.management_focus.contains_focused(window, cx) {
                    this.graph_key(event, cx)
                }
            }))
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| this.dismiss_commit_card(cx)));
        Some(rows.size_full().into_any_element())
    }

    pub(super) fn diff_scope(
        &mut self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(self.diff_surface(cx).size_full().into_any_element())
    }

    fn page_history(&mut self, cx: &mut Context<Self>) {
        let window = scrolled_rows(
            &self.graph_scroll,
            self.graph.display_len(),
            theme::sized(theme::COMMIT_ROW_HEIGHT_PX),
        );
        let viewport = viewport_rows(&self.graph_scroll, theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
        let settled = self.revealing.is_none();
        if self.graph.wants_more(window.end, viewport, self.find.query(), settled) {
            self.load_page(cx);
        } else if settled && self.graph.wants_before(window.start, viewport, self.find.query()) {
            self.load_before(cx);
        }
        self.sync_graph_heat(window, cx);
        self.sync_agent_marks(cx);
    }

    pub(super) fn issues_scope(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.load_more_issues_when_scrolled(cx);
        self.apply_ready_issue_scroll_restore();
        let RepositoryState::Ready(data) = &self.state else {
            return Some(Empty.into_any_element());
        };
        let width = crate::views::stage_width(window) - self.sidebar.rendered_width();
        let panel = self.issues_panel(&data.branches, width, cx).flex_1().min_h_0();
        Some(Self::fixed_subview_body(self.subview, panel).size_full().into_any_element())
    }

    pub(super) fn pull_requests_scope(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.load_more_pull_requests_when_scrolled(cx);
        let RepositoryState::Ready(_) = &self.state else {
            return Some(Empty.into_any_element());
        };
        let width = crate::views::stage_width(window);
        Some(self.pull_requests_surface(width, cx).into_any_element())
    }

    pub(super) fn pull_request_detail_scope(
        &mut self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(self.pull_request_detail_surface(cx).into_any_element())
    }

    pub(super) fn dependencies_scope(
        &mut self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = self.dependencies_panel(cx);
        Some(Self::fixed_subview_body(self.subview, panel).size_full().into_any_element())
    }

    pub(super) fn subview_body(subview: RepositorySubview, panel: Div) -> Scrollable<Div> {
        v_flex()
            .debug_selector(|| REPOSITORY_SUBVIEW_ID.to_owned())
            .flex_1()
            .min_h_0()
            .scroll_y((REPOSITORY_SUBVIEW_ID, subview as usize))
            .child(panel.flex_1())
    }

    pub(super) fn fixed_subview_body(subview: RepositorySubview, panel: Div) -> Stateful<Div> {
        v_flex()
            .id((REPOSITORY_SUBVIEW_ID, subview as usize))
            .debug_selector(|| REPOSITORY_SUBVIEW_ID.to_owned())
            .flex_1()
            .min_h_0()
            .child(panel)
    }

    pub(super) fn ready(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let content = match self.overlay_stack(cx) {
            Some(overlay) => overlay,
            None => match self.subview {
                RepositorySubview::History => self.history_columns(cx).into_any_element(),
                RepositorySubview::PullRequests => {
                    self.history_scopes.pull_requests.clone().into_any_element()
                }
                RepositorySubview::Stacks => {
                    Self::fixed_subview_body(self.subview, self.stack_panel(cx)).into_any_element()
                }
                RepositorySubview::Issues => {
                    self.history_scopes.issues.clone().cached(fill_style()).into_any_element()
                }
                RepositorySubview::Insights => {
                    Self::fixed_subview_body(self.subview, self.insights_panel(window, cx))
                        .into_any_element()
                }
                RepositorySubview::Ci => {
                    Self::fixed_subview_body(self.subview, self.ci_panel(cx)).into_any_element()
                }
                RepositorySubview::Dependencies => {
                    self.history_scopes.dependencies.clone().cached(fill_style()).into_any_element()
                }
                RepositorySubview::Agents => {
                    v_flex().flex_1().min_h_0().children(self.agents.clone()).into_any_element()
                }
            },
        };
        v_flex().flex_1().min_h_0().gap(px(theme::ISLAND_GAP_PX)).child(content)
    }
}

fn shrinking(switcher: Div, name: &str, space: ToolbarSpace) -> Div {
    let (floor_px, from_chars) = space.switcher_floor();
    if name.chars().count() > from_chars {
        switcher.flex_shrink(theme::SWITCHER_SHRINK_FIRST).min_w(px(floor_px))
    } else {
        switcher.flex_shrink_0()
    }
}
