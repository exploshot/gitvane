use super::*;

pub(super) struct TerminalPanelState {
    tabs: TerminalTabs,
    views: HashMap<TerminalTabId, Entity<TerminalView>>,
    open: bool,
    height: f32,
    drag: Option<SplitDrag>,
    renaming: Option<(TerminalTabId, String)>,
    search_open: bool,
    search_query: String,
    bell: Vec<TerminalTabId>,
    pending_close: Option<TerminalTabId>,
    pending_paste: Option<(TerminalTabId, TerminalPasteRequest)>,
    quit_confirm: bool,
    descriptor_limit: Option<u64>,
    modal_focus: FocusHandle,
}

impl TerminalPanelState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            tabs: TerminalTabs::new(),
            views: HashMap::new(),
            open: false,
            height: theme::TERMINAL_PANEL_DEFAULT_PX,
            drag: None,
            renaming: None,
            search_open: false,
            search_query: String::new(),
            bell: Vec::new(),
            pending_close: None,
            pending_paste: None,
            quit_confirm: false,
            descriptor_limit: None,
            modal_focus: cx.focus_handle(),
        }
    }
}

impl AppShell {
    pub fn with_terminal_descriptor_limit(mut self, limit: Option<u64>) -> Self {
        self.terminal.descriptor_limit = limit;
        self
    }

    pub(super) fn load_terminal_panel_height(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.repository_runtime.clone() else {
            return;
        };
        let loading = runtime.terminal_panel_height();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            if let Some(shell) = this.upgrade() {
                shell.update(cx, move |shell, cx| shell.apply_terminal_panel_height(outcome, cx));
            }
        })
        .detach();
    }

    fn apply_terminal_panel_height(
        &mut self,
        outcome: Result<Option<f32>, Error>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(Some(height)) => {
                let (min, max) = SplitSide::Terminal.bounds();
                self.terminal.height = height.clamp(min, max);
                cx.notify();
            }
            Ok(None) => {}
            Err(error) => self.report(copy::TERMINAL_PANEL_HEIGHT_LOAD_FAILED, error, cx),
        }
    }

    fn persist_terminal_panel_height(&self, cx: &mut Context<Self>) {
        let Some(runtime) = self.repository_runtime.clone() else {
            return;
        };
        let height = self.terminal.height;
        let saving = runtime.save_terminal_panel_height(height);
        let messages = self.messages.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Err(error) = saving.await {
                deliver_from_task(
                    &messages,
                    copy::TERMINAL_PANEL_HEIGHT_SAVE_FAILED,
                    Some(error.to_string()),
                    cx,
                );
            }
        })
        .detach();
    }

    fn terminal_unavailable_reason(&self) -> Option<&'static str> {
        let Some((_, path)) = self.shown_repository() else {
            return Some(copy::TERMINAL_UNAVAILABLE_NO_REPOSITORY);
        };
        if path.to_str().is_some_and(is_remote_endpoint) {
            return Some(copy::TERMINAL_UNAVAILABLE_REMOTE);
        }
        if path.components().any(|component| {
            component.as_os_str() == std::ffi::OsStr::new(git_engine::AGENT_WORKTREE_DIRECTORY)
        }) {
            return Some(copy::TERMINAL_UNAVAILABLE_AGENT_WORKTREE);
        }
        None
    }

    pub(super) fn terminal_busy(&self) -> bool {
        self.terminal.tabs.iter().any(TerminalTab::is_busy)
    }

    pub(super) fn request_terminal_quit_confirmation(&mut self, cx: &mut Context<Self>) {
        self.terminal.quit_confirm = true;
        cx.notify();
    }

    pub(super) fn sync_terminal_footer(&self, cx: &mut Context<Self>) {
        let has_tabs = !self.terminal.tabs.is_empty();
        let unavailable = self.terminal_unavailable_reason();
        let summary = (has_tabs || unavailable.is_none()).then(|| TerminalFooterSummary {
            tab_count: self.terminal.tabs.len(),
            disabled_reason: if has_tabs { None } else { unavailable },
        });
        self.footer.update(cx, |footer, cx| footer.set_terminal_summary(summary, cx));
    }

    pub(super) fn set_terminal_redacted(&self, redacted: bool, cx: &mut Context<Self>) {
        for view in self.terminal.views.values() {
            view.update(cx, |view, cx| view.set_redacted(redacted, cx));
        }
    }

    fn engine_palette(palette: &crate::theme::Palette) -> TerminalPalette {
        let colors = terminal_palette_colors(palette);
        TerminalPalette {
            foreground: colors.foreground,
            background: colors.background,
            cursor: colors.cursor,
            colors: colors.ansi,
        }
    }

    pub(super) fn refresh_terminal_palette(&self, cx: &mut Context<Self>) {
        let palette = Self::engine_palette(&theme::palette());
        for view in self.terminal.views.values() {
            view.read(cx).session().set_palette(palette);
        }
    }

    fn apply_terminal_palette(&self, view: &Entity<TerminalView>, cx: &App) {
        view.read(cx).session().set_palette(Self::engine_palette(&theme::palette()));
    }

    fn terminal_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.terminal
            .tabs
            .active_id()
            .and_then(|id| self.terminal.views.get(&id))
            .is_some_and(|view| view.read(cx).focus_handle(cx).is_focused(window))
    }

    fn focus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.terminal.tabs.active_id() else {
            return;
        };
        self.terminal.bell.retain(|bell_id| *bell_id != id);
        if let Some(view) = self.terminal.views.get(&id) {
            let handle = view.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
    }

    pub(super) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.terminal.open {
            self.open_terminal(window, cx);
            return;
        }
        if self.terminal_has_focus(window, cx) {
            self.terminal.open = false;
            window.focus(&self.root_focus, cx);
        } else {
            self.focus_terminal(window, cx);
        }
        cx.notify();
    }

    fn open_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal.tabs.is_empty() {
            if self.terminal_unavailable_reason().is_some() {
                return;
            }
            self.spawn_terminal_tab(cx);
        }
        self.terminal.open = true;
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn spawn_terminal_tab(&mut self, cx: &mut Context<Self>) {
        let Some((_, path)) = self.shown_repository() else {
            return;
        };
        let request = TerminalOpenRequest {
            directory: path.to_path_buf(),
            size: GridSize {
                columns: theme::TERMINAL_INITIAL_COLUMNS,
                rows: theme::TERMINAL_INITIAL_ROWS,
                cell_width: theme::TERMINAL_INITIAL_CELL_WIDTH_PX,
                cell_height: theme::TERMINAL_INITIAL_CELL_HEIGHT_PX,
            },
            descriptor_limit: self.terminal.descriptor_limit,
            environment: std::env::vars_os().collect(),
        };
        let Some(id) = self.terminal.tabs.open(request) else {
            return;
        };
        self.create_terminal_view(id, cx);
    }

    fn create_terminal_view(&mut self, id: TerminalTabId, cx: &mut Context<Self>) {
        let Some(session) = self.terminal.tabs.tab(id).and_then(TerminalTab::session).cloned()
        else {
            return;
        };
        let font_size_px = theme::palette().font_size_px;
        let view = cx.new(|cx| TerminalView::new(id, session, font_size_px, cx));
        self.apply_terminal_palette(&view, cx);
        cx.subscribe(&view, move |this, _, event: &TerminalViewEvent, cx| {
            this.handle_terminal_event(id, event, cx)
        })
        .detach();
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        self.terminal.views.insert(id, view);
        cx.notify();
    }

    fn close_terminal_tab(&mut self, id: TerminalTabId, cx: &mut Context<Self>) {
        self.terminal.tabs.close(id);
        self.terminal.views.remove(&id);
        self.terminal.bell.retain(|bell_id| *bell_id != id);
        if self.terminal.tabs.is_empty() {
            self.terminal.open = false;
        }
        cx.notify();
    }

    pub(super) fn close_terminal_tabs_for_repository(&mut self, path: &Path) {
        let closing: Vec<TerminalTabId> = self
            .terminal
            .tabs
            .iter()
            .filter(|tab| tab.directory().starts_with(path))
            .map(TerminalTab::id)
            .collect();
        for id in closing {
            self.terminal.tabs.close(id);
            self.terminal.views.remove(&id);
            self.terminal.bell.retain(|bell_id| *bell_id != id);
        }
        if self.terminal.tabs.is_empty() {
            self.terminal.open = false;
        }
    }

    fn handle_terminal_event(
        &mut self,
        id: TerminalTabId,
        event: &TerminalViewEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalViewEvent::Bell => {
                if !self.terminal.bell.contains(&id) {
                    self.terminal.bell.push(id);
                }
                cx.notify();
            }
            TerminalViewEvent::Ended(reason) => {
                let _ = self.terminal.tabs.poll(id);
                if reason.closes_tab() {
                    self.close_terminal_tab(id, cx);
                } else {
                    cx.notify();
                }
            }
            TerminalViewEvent::LinkActivated(link) => self.open_terminal_link(link.clone(), cx),
            TerminalViewEvent::PasteNeedsConfirmation(request) => {
                self.terminal.pending_paste = Some((id, request.clone()));
                cx.notify();
            }
            TerminalViewEvent::InputRejected(error) => {
                self.report(copy::TERMINAL_INPUT_REJECTED, error.clone(), cx);
            }
        }
    }

    fn open_terminal_link(&mut self, link: TerminalLinkKind, cx: &mut Context<Self>) {
        match link {
            TerminalLinkKind::WebAddress(url) => {
                if is_browsable(&url) {
                    cx.open_url(&url);
                }
            }
            other => {
                let Some(view) = self.open_repository_views().into_iter().next() else {
                    self.report(
                        copy::TERMINAL_LINK_REPOSITORY_CLOSED,
                        Error::Validation {
                            reason: copy::TERMINAL_LINK_REPOSITORY_CLOSED.to_owned(),
                        },
                        cx,
                    );
                    return;
                };
                view.update(cx, |view, cx| view.open_terminal_link(other, cx));
            }
        }
    }

    pub(super) fn terminal_action(&mut self, action: TerminalPanelAction, cx: &mut Context<Self>) {
        match action {
            TerminalPanelAction::NewTab => self.spawn_terminal_tab(cx),
            TerminalPanelAction::SelectTab(id) => {
                self.terminal.tabs.activate(id);
                self.terminal.bell.retain(|bell_id| *bell_id != id);
            }
            TerminalPanelAction::CloseTab(id) => {
                let busy = self.terminal.tabs.tab(id).is_some_and(TerminalTab::is_busy);
                if busy {
                    self.terminal.pending_close = Some(id);
                } else {
                    self.close_terminal_tab(id, cx);
                }
            }
            TerminalPanelAction::ConfirmCloseTab => {
                if let Some(id) = self.terminal.pending_close.take() {
                    self.close_terminal_tab(id, cx);
                }
            }
            TerminalPanelAction::CancelCloseTab => self.terminal.pending_close = None,
            TerminalPanelAction::RestartTab(id) => self.restart_terminal_tab(id, cx),
            TerminalPanelAction::BeginRename(id) => {
                let name = match self.terminal.tabs.tab(id) {
                    Some(tab) => tab.name(),
                    None => String::new(),
                };
                self.terminal.renaming = Some((id, name));
            }
            TerminalPanelAction::RenameEdit(text) => {
                if let Some((_, current)) = &mut self.terminal.renaming {
                    *current = text;
                }
            }
            TerminalPanelAction::CommitRename => {
                if let Some((id, name)) = self.terminal.renaming.take() {
                    self.terminal.tabs.rename(id, name);
                }
            }
            TerminalPanelAction::CancelRename => self.terminal.renaming = None,
            TerminalPanelAction::ToggleSearch => {
                self.terminal.search_open = !self.terminal.search_open;
                self.clear_active_terminal_search(cx);
            }
            TerminalPanelAction::SearchEdit(query) => {
                self.terminal.search_query = query;
                self.clear_active_terminal_search(cx);
            }
            TerminalPanelAction::SearchNext => {
                self.step_terminal_search(FindDirection::Forward, cx)
            }
            TerminalPanelAction::SearchPrevious => {
                self.step_terminal_search(FindDirection::Backward, cx)
            }
            TerminalPanelAction::CloseSearch => {
                self.terminal.search_open = false;
                self.terminal.search_query.clear();
                self.clear_active_terminal_search(cx);
            }
            TerminalPanelAction::ConfirmPaste => {
                if let Some((id, request)) = self.terminal.pending_paste.take()
                    && let Some(view) = self.terminal.views.get(&id).cloned()
                {
                    view.update(cx, |view, cx| view.confirm_paste(&request.text, cx));
                }
            }
            TerminalPanelAction::CancelPaste => self.terminal.pending_paste = None,
        }
        cx.notify();
    }

    fn restart_terminal_tab(&mut self, id: TerminalTabId, cx: &mut Context<Self>) {
        let Some(tab) = self.terminal.tabs.tab(id) else {
            return;
        };
        let request = TerminalOpenRequest {
            directory: tab.directory().to_path_buf(),
            size: GridSize {
                columns: theme::TERMINAL_INITIAL_COLUMNS,
                rows: theme::TERMINAL_INITIAL_ROWS,
                cell_width: theme::TERMINAL_INITIAL_CELL_WIDTH_PX,
                cell_height: theme::TERMINAL_INITIAL_CELL_HEIGHT_PX,
            },
            descriptor_limit: self.terminal.descriptor_limit,
            environment: std::env::vars_os().collect(),
        };
        self.terminal.tabs.restart(id, request);
        self.terminal.views.remove(&id);
        self.create_terminal_view(id, cx);
    }

    fn clear_active_terminal_search(&self, cx: &mut Context<Self>) {
        if let Some(view) =
            self.terminal.tabs.active_id().and_then(|id| self.terminal.views.get(&id))
        {
            view.update(cx, |view, cx| view.clear_search(cx));
        }
    }

    fn step_terminal_search(&self, direction: FindDirection, cx: &mut Context<Self>) {
        if self.terminal.search_query.is_empty() {
            return;
        }
        if let Some(view) =
            self.terminal.tabs.active_id().and_then(|id| self.terminal.views.get(&id))
        {
            let query = self.terminal.search_query.clone();
            view.update(cx, |view, cx| view.step_search(&query, direction, cx));
        }
    }

    fn terminal_split_handle(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let active = self.terminal.drag.is_some();
        split_pane_handle(
            TERMINAL_RESIZE_HANDLE_ID,
            active,
            SplitSide::Terminal.axis(),
            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                let origin = SplitSide::Terminal.pointer(event.position);
                this.terminal.drag =
                    Some(SplitDrag::begin(SplitSide::Terminal, origin, this.terminal.height));
                cx.notify();
            }),
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.terminal.height = SplitSide::Terminal.default_size();
                this.persist_terminal_panel_height(cx);
            }),
        )
    }

    pub(super) fn terminal_drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.terminal.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.terminal.drag = None;
            return;
        }
        self.terminal.height = drag.size_at(drag.side().pointer(event.position));
        cx.notify();
    }

    pub(super) fn terminal_drag_end(&mut self, cx: &mut Context<Self>) {
        if self.terminal.drag.take().is_some() {
            self.persist_terminal_panel_height(cx);
        }
    }

    fn terminal_action_handler(
        &self,
        cx: &mut Context<Self>,
    ) -> ActionHandler<TerminalPanelAction> {
        let shell = cx.entity();
        Rc::new(move |action, cx| shell.update(cx, |shell, cx| shell.terminal_action(action, cx)))
    }

    pub(super) fn terminal_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.terminal.open {
            return None;
        }
        let on_action = self.terminal_action_handler(cx);
        let active_view =
            self.terminal.tabs.active_id().and_then(|id| self.terminal.views.get(&id)).cloned();
        let active_tab_end_message = self
            .terminal
            .tabs
            .active()
            .and_then(|tab| terminal_end_message(tab, &on_action))
            .map(|element| element.into_any_element());
        let search_bar = self.terminal.search_open.then(|| {
            terminal_search_bar(&self.terminal.search_query, true, &on_action).into_any_element()
        });
        let body = match active_view {
            Some(view) => view.into_any_element(),
            None => div().size_full().into_any_element(),
        };
        let close_confirmation = self.terminal.pending_close.and_then(|id| {
            let name = self.terminal.tabs.tab(id)?.name();
            Some(terminal_close_tab_confirmation(&name, &self.terminal.modal_focus, &on_action))
        });
        let paste_confirmation = self.terminal.pending_paste.as_ref().map(|(_, request)| {
            terminal_paste_confirmation(&request.preview, &self.terminal.modal_focus, &on_action)
        });
        Some(
            div()
                .debug_selector(|| TERMINAL_PANEL_SELECTOR.to_owned())
                .flex()
                .flex_col()
                .flex_none()
                .w_full()
                .h(px(self.terminal.height))
                .bg(rgb(theme::palette().panel_background))
                .child(self.terminal_split_handle(cx))
                .child(terminal_tab_bar(
                    &self.terminal.tabs,
                    &self.terminal.bell,
                    self.terminal.renaming.as_ref(),
                    self.terminal.search_open,
                    &on_action,
                ))
                .children(search_bar)
                .child(div().flex_1().min_h_0().child(body))
                .children(active_tab_end_message)
                .children(close_confirmation)
                .children(paste_confirmation)
                .into_any_element(),
        )
    }

    pub(super) fn terminal_quit_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.terminal.quit_confirm {
            return None;
        }
        let confirm_shell = cx.entity();
        let cancel_shell = cx.entity();
        let escape_shell = cx.entity();
        let body = discard_confirmation(
            TERMINAL_QUIT_CONFIRMATION,
            copy::TERMINAL_QUIT_TITLE,
            "",
            copy::TERMINAL_QUIT_WARNING,
            copy::TERMINAL_QUIT_CONFIRM,
            Box::new(move |_: &ClickEvent, window, cx| {
                confirm_shell.update(cx, |shell, cx| shell.confirm_terminal_quit(window, cx))
            }),
            Box::new(move |_: &ClickEvent, _, cx| {
                cancel_shell.update(cx, |shell, cx| shell.cancel_terminal_quit(cx))
            }),
        );
        Some(modal_shell(
            &ModalShell {
                selector: TERMINAL_QUIT_CONFIRMATION.selector,
                width_px: theme::CONFIRM_MODAL_WIDTH_PX,
                height_px: theme::TERMINAL_QUIT_CONFIRMATION_HEIGHT_PX,
                focus: &self.terminal.modal_focus,
            },
            ModalSections { header: div(), toolbar: div(), body, footer: div() },
            move |_: &KeyDownEvent, _: &mut Window, cx: &mut App| {
                escape_shell.update(cx, |shell, cx| shell.cancel_terminal_quit(cx))
            },
        ))
    }

    fn confirm_terminal_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let closing: Vec<TerminalTabId> = self.terminal.tabs.iter().map(TerminalTab::id).collect();
        for id in closing {
            self.close_terminal_tab(id, cx);
        }
        self.terminal.quit_confirm = false;
        window.dispatch_action(Box::new(quit::QuitApplication), cx);
    }

    fn cancel_terminal_quit(&mut self, cx: &mut Context<Self>) {
        self.terminal.quit_confirm = false;
        cx.notify();
    }
}
