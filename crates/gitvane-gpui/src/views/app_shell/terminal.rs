use super::*;

use crate::views::bind;

pub(super) enum TerminalBusyAction {
    CloseTab(TerminalTabId),
    CloseRepositoryTabs(PathBuf),
    RestartTab(TerminalTabId),
}

pub(super) enum TerminalQuestion {
    Busy { action: TerminalBusyAction, programs: Vec<String> },
    Paste { id: TerminalTabId, request: TerminalPasteRequest },
}

pub(super) struct TerminalPanelState {
    tabs: TerminalTabs,
    views: HashMap<TerminalTabId, Entity<TerminalView>>,
    open: bool,
    height: f32,
    drag: Option<SplitDrag>,
    renaming: Option<(TerminalTabId, String)>,
    search_open: bool,
    search_query: String,
    search_evaluated: bool,
    bell: Vec<TerminalTabId>,
    question: Option<TerminalQuestion>,
    paste_scroll: ScrollHandle,
    descriptor_limit: Option<u64>,
    question_focus: DialogFocus,
    focused: bool,
    focus_wanted: bool,
    redacted: bool,
    ask_before_multiline_paste: bool,
    sessions_tracker: Option<Rc<RefCell<Vec<Session>>>>,
}

fn returns_focus(action: &TerminalPanelAction, renaming: bool) -> bool {
    match action {
        TerminalPanelAction::SelectTab(_) => !renaming,
        TerminalPanelAction::NewTab
        | TerminalPanelAction::SelectNextTab
        | TerminalPanelAction::SelectPreviousTab
        | TerminalPanelAction::CloseTab(_)
        | TerminalPanelAction::ConfirmCloseTab
        | TerminalPanelAction::CancelCloseTab
        | TerminalPanelAction::RestartTab(_)
        | TerminalPanelAction::CommitRename
        | TerminalPanelAction::CancelRename
        | TerminalPanelAction::CloseSearch
        | TerminalPanelAction::ConfirmPaste
        | TerminalPanelAction::CancelPaste => true,
        TerminalPanelAction::BeginRename(_)
        | TerminalPanelAction::RenameEdit(_)
        | TerminalPanelAction::ToggleSearch
        | TerminalPanelAction::SearchEdit(_)
        | TerminalPanelAction::SearchNext
        | TerminalPanelAction::SearchPrevious => false,
    }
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
            search_evaluated: false,
            bell: Vec::new(),
            question: None,
            paste_scroll: ScrollHandle::new(),
            descriptor_limit: None,
            question_focus: DialogFocus::new(cx),
            focused: false,
            focus_wanted: false,
            redacted: false,
            ask_before_multiline_paste: true,
            sessions_tracker: None,
        }
    }
}

impl AppShell {
    pub fn with_terminal_descriptor_limit(mut self, limit: Option<u64>) -> Self {
        self.terminal.descriptor_limit = limit;
        self
    }

    pub fn with_terminal_sessions_tracker(mut self, tracker: Rc<RefCell<Vec<Session>>>) -> Self {
        self.terminal.sessions_tracker = Some(tracker);
        self
    }

    pub fn with_terminal_ask_before_multiline_paste(mut self, ask: bool) -> Self {
        self.terminal.ask_before_multiline_paste = ask;
        self
    }

    pub(super) fn sync_terminal_sessions_tracker(&mut self) {
        let Some(tracker) = &self.terminal.sessions_tracker else {
            return;
        };
        *tracker.borrow_mut() = self.terminal.tabs.drain_sessions();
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
            return Some(copy::TERMINAL_UNAVAILABLE_NO_REPOSITORY.as_str());
        };
        if path.to_str().is_some_and(is_remote_endpoint) {
            return Some(copy::TERMINAL_UNAVAILABLE_REMOTE.as_str());
        }
        (!self.agent_folders.allows_terminal(path))
            .then_some(copy::TERMINAL_UNAVAILABLE_AGENT_FOLDER.as_str())
    }

    fn terminal_agent_notice(&self) -> Option<&'static str> {
        let tab = self.terminal.tabs.active()?;
        match tab.kind() {
            TerminalTabKind::Machine => return Some(copy::TERMINAL_VM_SHARED_NOTICE.as_str()),
            TerminalTabKind::Watch => return Some(copy::TERMINAL_WATCH_NOTICE.as_str()),
            TerminalTabKind::Shell => {}
        }
        let directory = tab.directory();
        let matches_active_repository = self.terminal_host_agent.as_deref() == Some(directory);
        let matches_elsewhere =
            directory.to_str().is_some_and(|path| self.notices.host_running(path));
        if matches_active_repository || matches_elsewhere {
            return Some(copy::TERMINAL_AGENT_RUN_NOTICE.as_str());
        }
        self.agent_folders
            .is_working(directory)
            .then_some(copy::TERMINAL_AGENT_FOLDER_NOTICE.as_str())
    }

    pub(super) fn terminal_panel_open(&self) -> bool {
        self.terminal.open
    }

    pub(super) fn terminal_busy(&self) -> bool {
        self.terminal.tabs.iter().any(TerminalTab::is_busy)
    }

    pub(super) fn running_terminal_programs(&self) -> Vec<String> {
        self.terminal.tabs.iter().filter_map(TerminalTab::running_program_label).collect()
    }

    pub(super) fn terminal_question_focus(&self) -> &FocusHandle {
        &self.terminal.question_focus.trap
    }

    pub(super) fn close_all_terminal_tabs(&mut self, cx: &mut Context<Self>) {
        let closing: Vec<TerminalTabId> = self.terminal.tabs.iter().map(TerminalTab::id).collect();
        for id in closing {
            self.close_terminal_tab(id, cx);
        }
    }

    pub(super) fn dismiss_terminal_question(&mut self) {
        self.terminal.question = None;
    }

    pub(super) fn repository_terminals_busy(&self, path: &Path) -> bool {
        !self.running_programs(&self.repository_terminal_tab_ids(path)).is_empty()
    }

    pub(super) fn sync_terminal_footer(&self, cx: &mut Context<Self>) {
        if let Some(view) = self.repository_view() {
            let tabs = self.terminal.tabs.iter();
            let asking = view.read(cx).asks_removal();
            let folders = tabs
                .map(|tab| TerminalFolder {
                    path: tab.directory().to_path_buf(),
                    programs: asking
                        .then(|| tab.running_program_label())
                        .flatten()
                        .into_iter()
                        .collect(),
                })
                .collect();
            let agents = self.agent_folders.clone();
            view.update(cx, |view, _| view.set_terminal_folders(folders, agents));
        }
        if let Some(agents) = &self.agents {
            let writers = self.terminal.tabs.writers();
            agents.update(cx, |agents, cx| agents.set_terminal_writers(writers, cx));
        }
        let has_tabs = !self.terminal.tabs.is_empty();
        let unavailable = self.terminal_unavailable_reason();
        let summary = TerminalFooterSummary {
            tab_count: self.terminal.tabs.len(),
            disabled_reason: if has_tabs { None } else { unavailable },
        };
        self.footer.update(cx, |footer, cx| footer.set_terminal_summary(Some(summary), cx));
    }

    pub(super) fn set_terminal_redacted(&mut self, redacted: bool, cx: &mut Context<Self>) {
        self.terminal.redacted = redacted;
        for view in self.terminal.views.values() {
            view.update(cx, |view, cx| view.set_redacted(redacted, cx));
        }
    }

    pub(super) fn set_terminal_ask_before_multiline_paste(
        &mut self,
        ask: bool,
        cx: &mut Context<Self>,
    ) {
        self.terminal.ask_before_multiline_paste = ask;
        for view in self.terminal.views.values() {
            view.update(cx, |view, _| view.set_ask_before_multiline_paste(ask));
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

    pub(super) fn refresh_terminal_font_size(&self, cx: &mut Context<Self>) {
        let font_size_px = theme::palette().font_size_px;
        for view in self.terminal.views.values() {
            view.update(cx, |view, cx| view.set_font_size(font_size_px, cx));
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
        if self.terminal.question.is_some() {
            return;
        }
        if !self.terminal.open {
            self.open_terminal(window, cx);
            return;
        }
        if self.terminal_has_focus(window, cx) {
            window.focus(&self.root_focus, cx);
        } else {
            self.focus_terminal(window, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_terminal_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal.question.is_some() {
            return;
        }
        if self.terminal.open {
            self.terminal.open = false;
            window.focus(&self.root_focus, cx);
            cx.notify();
        } else {
            self.open_terminal(window, cx);
        }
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
        if let Some(reason) = self.terminal_unavailable_reason() {
            self.report(reason, Error::Validation { reason: reason.to_owned() }, cx);
            return;
        }
        let directory = path.to_path_buf();
        self.spawn_terminal_in(directory, cx);
    }

    pub(super) fn open_terminal_at(
        &mut self,
        repository: &Path,
        directory: PathBuf,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.terminal.question.is_some() {
            return;
        }
        let existing = self.terminal.tabs.in_directory(&directory);
        let refusal = if repository.to_str().is_some_and(is_remote_endpoint) {
            Some(copy::TERMINAL_UNAVAILABLE_REMOTE)
        } else if self.agent_folders.access(&directory).is_none() {
            Some(copy::TERMINAL_UNAVAILABLE_AGENT_FOLDER)
        } else {
            (existing.is_none() && self.terminal.tabs.is_full()).then_some(copy::TERMINAL_TABS_FULL)
        };
        if let Some(reason) = refusal {
            self.report(reason, Error::Validation { reason: reason.to_owned() }, cx);
            return;
        }
        match existing {
            Some(id) => self.terminal.tabs.activate(id),
            None => {
                if let Some(id) = self.spawn_terminal_in(directory, cx)
                    && let Some(name) = name
                {
                    self.terminal.tabs.rename(id, name);
                }
            }
        }
        self.show_terminal_panel(cx);
    }

    pub(super) fn show_attached_terminal(
        &mut self,
        session: Session,
        (name, kind): (String, TerminalTabKind),
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.terminal.tabs.attach(session, name, kind) else {
            let reason = copy::TERMINAL_TABS_FULL;
            self.report(reason, Error::Validation { reason: reason.to_owned() }, cx);
            return;
        };
        self.create_terminal_view(id, cx);
        self.show_terminal_panel(cx);
    }

    fn show_terminal_panel(&mut self, cx: &mut Context<Self>) {
        self.terminal.open = true;
        self.terminal.focus_wanted = true;
        if self.navigation.page() != ShellPage::Workspace {
            self.select_page(ShellPage::Workspace, cx);
        }
        self.sync_terminal_visibility(cx);
        cx.notify();
    }

    fn spawn_terminal_in(
        &mut self,
        directory: PathBuf,
        cx: &mut Context<Self>,
    ) -> Option<TerminalTabId> {
        let Some(agent_folder) = self.agent_folders.access(&directory) else {
            let reason = copy::TERMINAL_UNAVAILABLE_AGENT_FOLDER;
            self.report(reason, Error::Validation { reason: reason.to_owned() }, cx);
            return None;
        };
        let request = TerminalOpenRequest {
            agent_folder,
            directory,
            size: GridSize {
                columns: theme::TERMINAL_INITIAL_COLUMNS,
                rows: theme::TERMINAL_INITIAL_ROWS,
                cell_width: theme::TERMINAL_INITIAL_CELL_WIDTH_PX,
                cell_height: theme::TERMINAL_INITIAL_CELL_HEIGHT_PX,
            },
            descriptor_limit: self.terminal.descriptor_limit,
            environment: shared_types::child_environment::inherited(),
            shell: None,
        };
        let id = self.terminal.tabs.open(request)?;
        self.report_terminal_start(id, cx);
        self.create_terminal_view(id, cx);
        Some(id)
    }

    fn report_terminal_start(&mut self, id: TerminalTabId, cx: &mut Context<Self>) {
        if let Some(TerminalTabStatus::FailedToStart(reason)) =
            self.terminal.tabs.tab(id).map(TerminalTab::status)
        {
            let reason = *reason;
            self.report(reason, Error::Validation { reason: reason.to_owned() }, cx);
        }
    }

    fn create_terminal_view(&mut self, id: TerminalTabId, cx: &mut Context<Self>) {
        let Some(tab) = self.terminal.tabs.tab(id) else {
            return;
        };
        let Some(session) = tab.session().cloned() else {
            return;
        };
        let font_size_px = theme::palette().font_size_px;
        let view = cx.new(|cx| TerminalView::new(id, session, font_size_px, cx));
        self.apply_terminal_palette(&view, cx);
        let ask_before_multiline_paste = self.terminal.ask_before_multiline_paste;
        view.update(cx, |view, _| view.set_ask_before_multiline_paste(ask_before_multiline_paste));
        cx.subscribe(&view, move |this, _, event: &TerminalViewEvent, cx| {
            this.handle_terminal_event(id, event, cx)
        })
        .detach();
        self.terminal.views.insert(id, view);
        self.sync_terminal_visibility(cx);
        cx.notify();
    }

    fn sync_terminal_visibility(&self, cx: &mut Context<Self>) {
        let active = self.terminal.tabs.active_id();
        for (&id, view) in self.terminal.views.iter() {
            view.update(cx, |view, cx| view.set_visible(Some(id) == active, cx));
        }
    }

    fn close_terminal_tab(&mut self, id: TerminalTabId, cx: &mut Context<Self>) {
        self.forget_pending_dialogs_for(id);
        self.terminal.focus_wanted |= self.terminal.focused;
        self.terminal.tabs.close(id);
        self.terminal.views.remove(&id);
        self.terminal.bell.retain(|bell_id| *bell_id != id);
        if self.terminal.tabs.is_empty() {
            self.terminal.open = false;
        }
        self.sync_terminal_visibility(cx);
        cx.notify();
    }

    fn repository_terminal_tab_ids(&self, path: &Path) -> Vec<TerminalTabId> {
        self.terminal
            .tabs
            .iter()
            .filter(|tab| tab.directory() == path)
            .map(TerminalTab::id)
            .collect()
    }

    fn running_programs(&self, ids: &[TerminalTabId]) -> Vec<String> {
        ids.iter()
            .filter_map(|id| self.terminal.tabs.tab(*id))
            .filter_map(TerminalTab::running_program_label)
            .collect()
    }

    fn ask(&mut self, question: TerminalQuestion, cx: &mut Context<Self>) {
        if self.terminal.question.is_none() {
            self.terminal.question = Some(question);
            cx.notify();
        }
    }

    fn request_busy_confirmation(
        &mut self,
        action: TerminalBusyAction,
        ids: &[TerminalTabId],
        cx: &mut Context<Self>,
    ) -> bool {
        let programs = self.running_programs(ids);
        if programs.is_empty() {
            return false;
        }
        self.ask(TerminalQuestion::Busy { action, programs }, cx);
        true
    }

    pub(super) fn repository_terminal_tabs_busy_or_confirm(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> bool {
        let ids = self.repository_terminal_tab_ids(path);
        if ids.is_empty() {
            return false;
        }
        self.request_busy_confirmation(
            TerminalBusyAction::CloseRepositoryTabs(path.to_path_buf()),
            &ids,
            cx,
        )
    }

    pub(super) fn close_terminal_tabs_for_repository(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        let closing = self.repository_terminal_tab_ids(path);
        for id in closing {
            self.forget_pending_dialogs_for(id);
            self.terminal.tabs.close(id);
            self.terminal.views.remove(&id);
            self.terminal.bell.retain(|bell_id| *bell_id != id);
        }
        if self.terminal.tabs.is_empty() {
            self.terminal.open = false;
        }
        self.sync_terminal_visibility(cx);
    }

    fn handle_terminal_event(
        &mut self,
        id: TerminalTabId,
        event: &TerminalViewEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalViewEvent::Bell => {
                if self.terminal.tabs.active_id() != Some(id) && !self.terminal.bell.contains(&id) {
                    self.terminal.bell.push(id);
                    cx.notify();
                }
            }
            TerminalViewEvent::Ended => {
                self.terminal.tabs.poll(id);
                let Some(&TerminalTabStatus::Ended(reason)) =
                    self.terminal.tabs.tab(id).map(TerminalTab::status)
                else {
                    return;
                };
                if matches!(reason, TerminalEndReason::Failed { .. }) {
                    let message = reason.message();
                    self.report(message.clone(), Error::Validation { reason: message }, cx);
                }
                if reason.closes_tab() {
                    self.close_terminal_tab(id, cx);
                } else {
                    cx.notify();
                }
            }
            TerminalViewEvent::LinkActivated(link, directory) => {
                self.open_terminal_link(id, link.clone(), directory, cx)
            }
            TerminalViewEvent::PasteNeedsConfirmation(request) => {
                self.ask(TerminalQuestion::Paste { id, request: request.clone() }, cx);
            }
            TerminalViewEvent::InputRejected(error) => {
                let key = MessageKey::bare(
                    format!("terminal-input-{id}"),
                    MessageKind::TerminalInputRejected,
                );
                let detail = match error.validation_reason() {
                    Some(reason) => Some(reason.to_owned()),
                    None if matches!(error, Error::Terminal { .. }) => {
                        Some(copy::terminal_error_message(error).to_owned())
                    }
                    None => None,
                };
                self.messages.update(cx, |messages, cx| {
                    messages.push_keyed(key, copy::TERMINAL_INPUT_REJECTED, detail, cx)
                });
            }
            TerminalViewEvent::PanelAction(action) => self.terminal_action(action.clone(), cx),
        }
    }

    fn open_terminal_link(
        &mut self,
        id: TerminalTabId,
        link: TerminalLinkKind,
        shell_directory: &Path,
        cx: &mut Context<Self>,
    ) {
        match link {
            TerminalLinkKind::WebAddress(url) => {
                if is_browsable(&url) {
                    cx.open_url(&url);
                }
            }
            other => {
                let Some(repository) =
                    self.terminal.tabs.tab(id).map(|tab| tab.directory().to_path_buf())
                else {
                    return;
                };
                let shell_directory = shell_directory.to_path_buf();
                let opened = repository.clone();
                let follow = move |shell: &mut Self, cx: &mut Context<Self>| {
                    let tab = shell.tabs.index_of_path(&opened).and_then(|i| shell.tabs.get(i));
                    if let Some(view) = tab.and_then(OpenRepository::view).cloned() {
                        view.update(cx, |view, cx| {
                            view.open_terminal_link(other, &shell_directory, cx)
                        });
                    }
                };
                match self.tabs.index_of_path(&repository) {
                    Some(index) => {
                        self.select_tab(index, cx);
                        follow(self, cx);
                    }
                    None => self.open_checked_repository(repository, cx, follow),
                }
            }
        }
    }

    pub(super) fn terminal_action(&mut self, action: TerminalPanelAction, cx: &mut Context<Self>) {
        self.terminal.focus_wanted |= returns_focus(&action, self.terminal.renaming.is_some());
        match action {
            TerminalPanelAction::NewTab => self.spawn_terminal_tab(cx),
            TerminalPanelAction::SelectTab(id) => {
                self.terminal.tabs.activate(id);
                self.terminal.bell.retain(|bell_id| *bell_id != id);
            }
            TerminalPanelAction::SelectNextTab => {
                self.terminal.tabs.next();
                if let Some(id) = self.terminal.tabs.active_id() {
                    self.terminal.bell.retain(|bell_id| *bell_id != id);
                }
            }
            TerminalPanelAction::SelectPreviousTab => {
                self.terminal.tabs.previous();
                if let Some(id) = self.terminal.tabs.active_id() {
                    self.terminal.bell.retain(|bell_id| *bell_id != id);
                }
            }
            TerminalPanelAction::CloseTab(id) => {
                if !self.request_busy_confirmation(TerminalBusyAction::CloseTab(id), &[id], cx) {
                    self.close_terminal_tab(id, cx);
                }
            }
            TerminalPanelAction::ConfirmCloseTab => {
                if let Some(TerminalQuestion::Busy { action, .. }) = self.terminal.question.take() {
                    self.execute_busy_action(action, cx);
                }
            }
            TerminalPanelAction::CancelCloseTab | TerminalPanelAction::CancelPaste => {
                self.terminal.question = None
            }
            TerminalPanelAction::RestartTab(id) => {
                if !self.request_busy_confirmation(TerminalBusyAction::RestartTab(id), &[id], cx) {
                    self.restart_terminal_tab(id, cx);
                }
            }
            TerminalPanelAction::BeginRename(id) => {
                if let Some(tab) = self.terminal.tabs.tab(id) {
                    self.terminal.renaming = Some((id, tab.name()));
                }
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
                if let Some(TerminalQuestion::Paste { id, request }) = self.terminal.question.take()
                    && let Some(view) = self.terminal.views.get(&id).cloned()
                {
                    view.update(cx, |view, cx| view.confirm_paste(&request.text, cx));
                }
            }
        }
        self.sync_terminal_visibility(cx);
        cx.notify();
    }

    fn restart_terminal_tab(&mut self, id: TerminalTabId, cx: &mut Context<Self>) {
        let Some(tab) =
            self.terminal.tabs.tab(id).filter(|tab| tab.kind() == TerminalTabKind::Shell)
        else {
            return;
        };
        let Some(agent_folder) = self.agent_folders.access(tab.directory()) else {
            let reason = copy::TERMINAL_UNAVAILABLE_AGENT_FOLDER;
            self.report(reason, Error::Validation { reason: reason.to_owned() }, cx);
            return;
        };
        let request = TerminalOpenRequest {
            agent_folder,
            directory: tab.directory().to_path_buf(),
            size: GridSize {
                columns: theme::TERMINAL_INITIAL_COLUMNS,
                rows: theme::TERMINAL_INITIAL_ROWS,
                cell_width: theme::TERMINAL_INITIAL_CELL_WIDTH_PX,
                cell_height: theme::TERMINAL_INITIAL_CELL_HEIGHT_PX,
            },
            descriptor_limit: self.terminal.descriptor_limit,
            environment: shared_types::child_environment::inherited(),
            shell: None,
        };
        self.terminal.tabs.restart(id, request);
        self.terminal.views.remove(&id);
        self.forget_pending_dialogs_for(id);
        self.report_terminal_start(id, cx);
        self.create_terminal_view(id, cx);
    }

    fn execute_busy_action(&mut self, action: TerminalBusyAction, cx: &mut Context<Self>) {
        match action {
            TerminalBusyAction::CloseTab(id) => self.close_terminal_tab(id, cx),
            TerminalBusyAction::CloseRepositoryTabs(path) => {
                self.close_terminal_tabs_for_repository(&path, cx);
                if let Some(index) = self.tabs.index_of_path(&path) {
                    self.close_tab_confirmed(index, cx);
                }
            }
            TerminalBusyAction::RestartTab(id) => self.restart_terminal_tab(id, cx),
        }
    }

    fn forget_pending_dialogs_for(&mut self, id: TerminalTabId) {
        self.terminal.renaming.take_if(|(target, _)| *target == id);
        let stale = match &self.terminal.question {
            Some(TerminalQuestion::Busy {
                action:
                    TerminalBusyAction::CloseTab(target) | TerminalBusyAction::RestartTab(target),
                ..
            })
            | Some(TerminalQuestion::Paste { id: target, .. }) => *target == id,
            Some(TerminalQuestion::Busy {
                action: TerminalBusyAction::CloseRepositoryTabs(path),
                ..
            }) => self.terminal.tabs.tab(id).is_some_and(|tab| tab.directory() == path),
            None => false,
        };
        if stale {
            self.terminal.question = None;
        }
    }

    fn clear_active_terminal_search(&mut self, cx: &mut Context<Self>) {
        self.terminal.search_evaluated = false;
        if let Some(view) =
            self.terminal.tabs.active_id().and_then(|id| self.terminal.views.get(&id))
        {
            view.update(cx, |view, cx| view.clear_search(cx));
        }
    }

    fn step_terminal_search(&mut self, direction: FindDirection, cx: &mut Context<Self>) {
        if self.terminal.search_query.is_empty() {
            return;
        }
        if let Some(view) =
            self.terminal.tabs.active_id().and_then(|id| self.terminal.views.get(&id))
        {
            let query = self.terminal.search_query.clone();
            view.update(cx, |view, cx| view.step_search(&query, direction, cx));
            self.terminal.search_evaluated = true;
        }
    }

    fn terminal_split_handle(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let active = self.terminal.drag.is_some();
        split_pane_handle(
            TERMINAL_RESIZE_HANDLE_ID,
            active,
            SplitSide::Terminal.axis(),
            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                let origin = SplitSide::Terminal.pointer(event.position);
                let shown = this.terminal_panel_height(window);
                this.terminal.drag = Some(SplitDrag::begin(SplitSide::Terminal, origin, shown));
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
        bind(&cx.entity(), Self::terminal_action)
    }

    fn terminal_panel_height(&self, window: &Window) -> f32 {
        let stage_max =
            f32::from(window.viewport_size().height) * theme::TERMINAL_PANEL_MAX_STAGE_FRACTION;
        self.terminal.height.min(stage_max)
    }

    pub(super) fn terminal_panel(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.terminal.open || self.navigation.page() != ShellPage::Workspace {
            return None;
        }
        let height = self.terminal_panel_height(window);
        if self.terminal.redacted {
            return Some(
                div()
                    .debug_selector(|| TERMINAL_PANEL_SELECTOR.to_owned())
                    .flex_none()
                    .w_full()
                    .h(px(height))
                    .bg(rgb(theme::palette().panel_background))
                    .into_any_element(),
            );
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
        let match_summary = (self.terminal.search_evaluated
            && !self.terminal.search_query.is_empty())
        .then(|| active_view.as_ref().and_then(|view| view.read(cx).search_summary()))
        .flatten();
        let has_match = self.terminal.search_query.is_empty()
            || !self.terminal.search_evaluated
            || match_summary.is_none_or(|(_, total)| total > 0);
        let search_bar = self.terminal.search_open.then(|| {
            terminal_search_bar(&self.terminal.search_query, has_match, match_summary, &on_action)
                .into_any_element()
        });
        let body = match active_view {
            Some(view) => view.into_any_element(),
            None => div().size_full().into_any_element(),
        };
        Some(
            div()
                .debug_selector(|| TERMINAL_PANEL_SELECTOR.to_owned())
                .flex()
                .flex_col()
                .flex_none()
                .w_full()
                .h(px(height))
                .bg(rgb(theme::palette().panel_background))
                .child(self.terminal_split_handle(cx))
                .child(terminal_tab_bar(
                    &self.terminal.tabs,
                    &self.terminal.bell,
                    self.terminal.renaming.as_ref(),
                    search_bar,
                    self.terminal_agent_notice(),
                    &on_action,
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .child(div().flex_1().min_h_0().child(body))
                        .children(active_tab_end_message),
                )
                .into_any_element(),
        )
    }

    pub(super) fn follow_terminal_questions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let asking = self.terminal.question.is_some() || self.asking_before_quit;
        self.terminal.question_focus.follow_inside(asking, window, cx);
        if !asking && std::mem::take(&mut self.terminal.focus_wanted) && self.terminal.open {
            self.focus_terminal(window, cx);
        }
        self.terminal.focused = self.terminal_has_focus(window, cx);
    }

    pub(super) fn terminal_question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        match self.terminal.question.as_ref()? {
            TerminalQuestion::Busy { action, programs } => self.busy_question(action, programs, cx),
            TerminalQuestion::Paste { request, .. } => Some(terminal_paste_confirmation(
                &request.preview,
                &self.terminal.paste_scroll,
                &self.terminal.question_focus.trap,
                &self.terminal_action_handler(cx),
            )),
        }
    }

    fn unsent_bar_text(&self, path: &Path, cx: &App) -> Vec<::texts::Text> {
        self.tabs
            .index_of_path(path)
            .and_then(|index| self.tabs.get(index))
            .and_then(OpenRepository::view)
            .map(|view| view.read(cx).bar_unsent_text())
            .into_iter()
            .flatten()
            .collect()
    }

    fn busy_question(
        &self,
        action: &TerminalBusyAction,
        programs: &[String],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let subject = match action {
            TerminalBusyAction::CloseTab(id) | TerminalBusyAction::RestartTab(id) => {
                self.terminal.tabs.tab(*id).map(TerminalTab::name)?
            }
            TerminalBusyAction::CloseRepositoryTabs(path) => path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
        };
        let (title, confirm_label) = match action {
            TerminalBusyAction::RestartTab(_) => {
                (copy::TERMINAL_RESTART.as_str(), copy::TERMINAL_RESTART.as_str())
            }
            TerminalBusyAction::CloseTab(_) | TerminalBusyAction::CloseRepositoryTabs(_) => {
                (copy::TERMINAL_CLOSE_TAB.as_str(), copy::TERMINAL_CLOSE_TAB_CONFIRM.as_str())
            }
        };
        let unsent = match action {
            TerminalBusyAction::CloseRepositoryTabs(path) => self.unsent_bar_text(path, cx),
            TerminalBusyAction::CloseTab(_) | TerminalBusyAction::RestartTab(_) => Vec::new(),
        };
        let warning = if unsent.is_empty() {
            copy::TERMINAL_CLOSE_TAB_WARNING
        } else {
            copy::TERMINAL_CLOSE_AND_DISCARD_WARNING
        };
        let lines: Vec<String> = programs
            .iter()
            .cloned()
            .chain(unsent.into_iter().map(::texts::Text::to_owned))
            .collect();
        Some(terminal_busy_confirmation(
            (title, warning.as_str(), confirm_label),
            &subject,
            &lines,
            &self.terminal.question_focus.trap,
            &self.terminal_action_handler(cx),
        ))
    }
}
