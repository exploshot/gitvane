use super::*;
use crate::messages::push_note;
use crate::model::QuitAgreement;
use crate::views::withdraw_install;

impl AppShell {
    pub(super) fn keeps_open_work(
        &mut self,
        index: usize,
        given_up: &[EntityId],
        cx: &mut Context<Self>,
    ) -> bool {
        self.keeps_guarded_work(index, given_up, cx)
            || self
                .tabs
                .get(index)
                .and_then(OpenRepository::view)
                .cloned()
                .is_some_and(|view| !view.update(cx, RepositoryView::guard_unsent_text))
    }

    fn keeps_guarded_work(
        &mut self,
        index: usize,
        given_up: &[EntityId],
        cx: &mut Context<Self>,
    ) -> bool {
        let view = self.tabs.get(index).and_then(OpenRepository::view).cloned();
        let review = self.tabs.get(index).and_then(OpenRepository::review).cloned();
        let refused = view.is_some_and(|view| {
            let agreed = given_up.contains(&view.entity_id());
            !view.update(cx, |view, cx| view.guard_conflicts_before_leaving(agreed, cx))
        }) || review.is_some_and(|review| {
            let agreed = given_up.contains(&review.entity_id());
            !review.update(cx, |review, cx| review.guard_unsent_text(agreed, cx))
        });
        if refused {
            self.select_tab(index, cx);
        }
        refused
    }

    fn drop_given_up_work(&mut self, given_up: &[EntityId], cx: &mut Context<Self>) {
        for open in self.tabs.tabs() {
            if let Some(view) = open.view().filter(|view| given_up.contains(&view.entity_id())) {
                view.update(cx, |view, cx| view.close_given_up_conflicts(cx));
            }
            if let Some(review) =
                open.review().filter(|review| given_up.contains(&review.entity_id()))
            {
                review.update(cx, |review, cx| review.drop_given_up_text(cx));
            }
        }
    }

    fn unsent_before_quit(&self, cx: &App) -> UnsavedWork {
        let views = || self.tabs.tabs().iter().filter_map(OpenRepository::view);
        let composing = self.drafts.borrow().holds_text_where(|path, composer| {
            let draft = composer.stored_draft();
            is_remote_path(path) || !draft.is_some_and(|draft| store::commit_draft_fits(&draft))
        }) || views().any(|view| view.read(cx).would_lose_commit_text());
        let issue = views()
            .any(|view| view.read(cx).issues.holds_comment_draft())
            .then_some(copy::REVIEW_UNSENT_ISSUE_COMMENT);
        let bars: Vec<_> = views().flat_map(|view| view.read(cx).bar_unsent_text()).collect();
        let panel = self.dashboard.read(cx).pull_request_panel();
        let panel = panel.into_iter().flat_map(|panel| panel.read(cx).unsent_text());
        let task = self
            .agents
            .as_ref()
            .is_some_and(|agents| agents.read(cx).holds_task_text())
            .then_some(copy::REVIEW_UNSENT_AGENT_TASK);
        let flow = self
            .agents
            .as_ref()
            .is_some_and(|agents| agents.read(cx).holds_flow_text())
            .then_some(copy::REVIEW_UNSENT_FLOW_TEXT);
        let lost = issue.into_iter().chain(task).chain(flow).chain(bars).chain(panel).collect();
        UnsavedWork::of_quit(composing, lost)
    }

    pub(super) fn quit_question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.asking_before_quit.then(|| {
            leaving_confirmation(
                self.unsent_before_quit(cx).names(),
                &self.running_terminal_programs(),
                self.terminal_question_focus(),
                Box::new(cx.listener(|shell, _: &ClickEvent, _, cx| shell.discard_and_quit(cx))),
                Box::new(cx.listener(|shell, _: &ClickEvent, _, cx| {
                    shell.asking_before_quit = false;
                    shell.leaving = None;
                    withdraw_install(cx);
                    cx.notify();
                })),
            )
        })
    }

    fn discard_and_quit(&mut self, cx: &mut Context<Self>) {
        self.asking_before_quit = false;
        cx.default_global::<QuitAgreement>().give();
        self.close_all_terminal_tabs(cx);
        self.drafts.borrow_mut().clear();
        let views: Vec<_> =
            self.tabs.tabs().iter().filter_map(OpenRepository::view).cloned().collect();
        for view in views {
            view.update(cx, |view, _| {
                view.discard_typed_text();
                view.discard_bar_text();
            });
        }
        if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
            panel.update(cx, |panel, _| panel.discard_unsent_text());
        }
        if let Some(agents) = self.agents.clone() {
            agents.update(cx, |agents, _| agents.discard_task_text());
        }
        self.resume_leaving(None, cx);
        cx.notify();
    }

    fn quit_refused(&mut self, given_up: Vec<EntityId>, cx: &mut Context<Self>) -> bool {
        let open = self.tabs.tabs().len();
        let mut refused = (0..open).any(|index| self.keeps_guarded_work(index, &given_up, cx));
        if !refused {
            let asks = cx.default_global::<QuitAgreement>().asks();
            self.asking_before_quit =
                asks && (!self.unsent_before_quit(cx).is_empty() || self.terminal_busy());
            refused = self.asking_before_quit;
            if refused {
                self.dismiss_terminal_question();
            }
            cx.notify();
        }
        if refused {
            cx.default_global::<QuitAgreement>().withdraw();
            self.leaving = Some(PendingLeave { target: Leaving::Quit, given_up });
        } else {
            self.drop_given_up_work(&given_up, cx);
        }
        refused
    }

    pub(super) fn ask_before_termination(cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        cx.on_should_terminate(move |cx| {
            if cx.default_global::<QuitAgreement>().ending() {
                return true;
            }
            let answer = shell.update(cx, |shell, cx| shell.quit_refused(Vec::new(), cx));
            let refused = matches!(answer, Ok(true));
            if refused {
                cx.activate(true);
            }
            !refused
        });
    }

    pub(super) fn quit_or_ask(&mut self, cx: &mut Context<Self>) {
        if self.quit_refused(Vec::new(), cx) {
            return;
        }
        cx.propagate();
    }

    pub(super) fn resume_leaving(&mut self, yes: Option<EntityId>, cx: &mut Context<Self>) {
        let Some(PendingLeave { target, mut given_up }) = self.leaving.take() else {
            return;
        };
        given_up.extend(yes);
        match target {
            Leaving::Tab(key) => self.close_tab_for(&key, given_up, cx),
            Leaving::Review(key) => self.close_review_leaving(&key, given_up, cx),
            Leaving::Step(from, target) => self.step_review_leaving(&from, *target, given_up, cx),
            Leaving::Quit => {
                if !self.quit_refused(given_up, cx) {
                    cx.defer(|cx| cx.dispatch_action(&quit::QuitApplication));
                }
            }
        }
    }

    pub(super) fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.close_tab_leaving(index, Vec::new(), cx);
    }

    fn close_tab_leaving(&mut self, index: usize, given_up: Vec<EntityId>, cx: &mut Context<Self>) {
        let busy_path = self
            .tabs
            .get(index)
            .and_then(OpenRepository::path)
            .filter(|path| self.repository_terminals_busy(path))
            .map(Path::to_path_buf);
        let refused = match busy_path {
            Some(_) => self.keeps_guarded_work(index, &given_up, cx),
            None => self.keeps_open_work(index, &given_up, cx),
        };
        if refused {
            self.leaving = self
                .tabs
                .get(index)
                .map(|open| PendingLeave { target: Leaving::Tab(open.key()), given_up });
            return;
        }
        if let Some(path) = busy_path
            && self.repository_terminal_tabs_busy_or_confirm(&path, cx)
        {
            return;
        }
        self.close_tab_confirmed(index, cx);
    }

    pub(super) fn active_tab_key(&self) -> Option<TabKey> {
        let index = self.tabs.active_index()?;
        self.tabs.get(index).map(OpenRepository::key)
    }

    pub(super) fn reactivate(&mut self, key: Option<TabKey>, cx: &mut Context<Self>) {
        if let Some(index) = key.and_then(|key| self.tabs.index_of(&key))
            && self.tabs.activate(index)
        {
            self.tab_changed(cx);
        }
    }

    pub(super) fn close_tab_confirmed(&mut self, index: usize, cx: &mut Context<Self>) {
        self.retire_tab_messages(index, cx);
        let Some(closed) = self.tabs.close(index) else {
            return;
        };
        let key = closed.key();
        self.review_origins.remove(&key);
        if let TabKey::Repository(path) = &key {
            self.drop_lfs_questions(path, cx);
        }
        self.foreign_active = None;
        if let Some(path) = closed.path() {
            self.close_terminal_tabs_for_repository(path, cx);
            self.end_waiting_requests(path, &closed.label, cx);
        }
        if self.tabs.is_empty() {
            self.history.forget(ShellPage::Workspace);
            self.history.record(ShellPage::Dashboard);
            self.navigation.reveal(ShellPage::Dashboard);
            self.sync_dashboard_refresh(cx);
        }
        self.tab_changed(cx);
    }

    pub(super) fn move_active_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.navigation.page() != ShellPage::Workspace {
            return;
        }
        if self.tabs.move_active(delta) {
            self.tab_changed(cx);
        }
    }

    pub(super) fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        if self.navigation.page() != ShellPage::Workspace {
            return;
        }
        if let Some(index) = self.tabs.active_index() {
            self.close_tab(index, cx);
        }
    }

    pub(super) fn repository_opening(&self, cx: &Context<Self>) -> bool {
        self.dashboard.read(cx).is_opening()
    }

    pub(super) fn remove_unavailable(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let shell = cx.entity().downgrade();
        self.dashboard.update(cx, |dashboard, cx| {
            dashboard.remove_recent_then(
                path.display().to_string(),
                move |cx| {
                    if let Some(shell) = shell.upgrade() {
                        shell.update(cx, |shell, cx| {
                            shell.close_tab_for(&TabKey::Repository(path), Vec::new(), cx)
                        });
                    }
                },
                cx,
            )
        });
    }

    pub(super) fn close_tab_for(
        &mut self,
        key: &TabKey,
        given_up: Vec<EntityId>,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.tabs.index_of(key) {
            self.close_tab_leaving(index, given_up, cx);
        }
    }

    fn tab_of_view(&self, view: EntityId) -> Option<usize> {
        self.tabs
            .tabs()
            .iter()
            .position(|open| open.view().is_some_and(|candidate| candidate.entity_id() == view))
    }

    pub(super) fn close_view(&mut self, view: EntityId, cx: &mut Context<Self>) {
        if let Some(index) = self.tab_of_view(view) {
            self.close_tab(index, cx);
        }
    }

    pub(super) fn show_repository(
        &mut self,
        repository: &Entity<RepositoryView>,
        cx: &mut Context<Self>,
    ) {
        let shown = self.tabs.tabs().iter().position(|tab| tab.view() == Some(repository));
        if let Some(index) = shown {
            self.select_tab(index, cx);
        }
    }

    pub(super) fn select_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.tabs.activate(index) {
            self.foreign_active = None;
            self.select_page(ShellPage::Workspace, cx);
            self.tab_changed(cx);
        }
    }

    pub(super) fn dismiss_ticket_cards(&self, cx: &mut Context<Self>) {
        for view in self.open_repository_views() {
            view.update(cx, |view, cx| {
                view.dismiss_ticket_card(cx);
                view.leave_graph_hover(cx);
            });
        }
        for review in self.tabs.tabs().iter().filter_map(OpenRepository::review) {
            review.update(cx, |review, _| review.release_escape_watch());
        }
    }

    fn attach_reviews(&self, cx: &mut Context<Self>) {
        let repositories = self.open_repository_views();
        for review in self.tabs.tabs().iter().filter_map(OpenRepository::review) {
            let linked = review.read(cx).unattached_target().and_then(|target| {
                repositories.iter().find(|view| view.read(cx).is_linked_to_target(target))
            });
            if let Some(repository) = linked.cloned() {
                review.update(cx, |review, cx| review.attach_repository(repository, cx));
            }
        }
    }

    pub(super) fn tab_changed(&mut self, cx: &mut Context<Self>) {
        self.dismiss_ticket_cards(cx);
        self.attach_reviews(cx);
        self.show_tabs(cx);
        self.persist_tabs(cx);
        self.abandon_closed_reconnects(cx);
    }

    fn end_waiting_requests(&self, path: &Path, label: &str, cx: &mut Context<Self>) {
        let Some(remote) = self.remote_runtime() else { return };
        let Some(endpoint) = path.to_str() else { return };
        let (summary, detail) = match remote.end_waiting(endpoint) {
            Ok(true) => (copy::outcome_unknown(label), None),
            Ok(false) => return,
            Err(error) => (copy::outcome_unknown(label), Some(error.to_string())),
        };
        push_note(&self.messages, summary, detail, cx);
    }

    pub(super) fn has_tab_on_host(&self, lost: &str) -> bool {
        self.tabs
            .tabs()
            .iter()
            .filter_map(OpenRepository::path)
            .any(|open| crate::model::shares_remote_host(lost, open))
    }

    fn abandon_closed_reconnects(&self, cx: &mut Context<Self>) {
        let Some(remote) = self.remote_runtime() else { return };
        let abandoned = remote.reconnection().abandon_unless(|lost| self.has_tab_on_host(lost));
        for session in abandoned {
            let key = MessageKey::bare(session, MessageKind::RemoteConnectionLost);
            self.messages.update(cx, |messages, cx| messages.dismiss_key(&key, cx));
        }
    }

    fn report_host_lookups(&mut self, cx: &mut Context<Self>) {
        let remote = self.remote_runtime();
        let mut lookups: Vec<(String, Option<String>)> = Vec::new();
        for open in self.tabs.tabs() {
            tab_status(open, remote.as_deref(), &self.remote_health, |endpoint, host| {
                let failure = host
                    .as_ref()
                    .err()
                    .filter(|error| !matches!(error, Error::RemoteSessionUnavailable))
                    .map(ToString::to_string);
                lookups.push((endpoint.to_owned(), failure));
            });
        }
        for (endpoint, failure) in lookups {
            match failure {
                Some(detail) if self.host_lookup_reports.first_report(&endpoint, &detail) => {
                    push_note(&self.messages, copy::TAB_HOST_LOOKUP_FAILED, Some(detail), cx);
                }
                Some(_) => {}
                None => self.host_lookup_reports.recovered(&endpoint),
            }
        }
    }

    fn show_tabs(&mut self, cx: &mut Context<Self>) {
        self.tab_drag = None;
        self.last_repository = self.shown_repository().map(|(_, path)| path.to_path_buf());
        let open = self.repository_tabs().map(|(_, path)| path.to_path_buf()).collect();
        self.dashboard.update(cx, |dashboard, cx| dashboard.set_open_tabs(open, cx));
        self.build_active_view(cx);
        self.sync_agent_repositories(cx);
        self.report_host_lookups(cx);
        self.refresh_settings_target(cx);
        self.sync_space_repository(cx);
        self.show_page(cx);
    }

    pub(super) fn review_origin(&self, key: &TabKey) -> Option<ReviewOrigin> {
        if self.navigation.page() != ShellPage::Workspace {
            return Some(ReviewOrigin::Page(self.navigation.page()));
        }
        let active = self.tabs.active().map(TabEntry::key).filter(|active| active != key)?;
        Some(ReviewOrigin::Tab(active))
    }

    pub(super) fn repository_tabs(&self) -> impl Iterator<Item = (&OpenRepository, &Path)> {
        self.tabs.tabs().iter().filter_map(|tab| tab.path().map(|path| (tab, path)))
    }

    pub(super) fn shown_repository(&self) -> Option<(&OpenRepository, &Path)> {
        let last = self.last_repository.as_deref();
        let active = self.tabs.active().and_then(|open| open.path().map(|path| (open, path)));
        active.or_else(|| self.repository_tabs().find(|(_, path)| Some(*path) == last))
    }

    pub(super) fn sync_space_repository(&mut self, cx: &mut Context<Self>) {
        let Some(spaces) = &self.spaces else {
            return;
        };
        let viewed = self
            .shown_repository()
            .filter(|(open, _)| open.view().is_some() && !open.history_only(cx));
        let open = viewed.and_then(|(_, path)| path.to_str());
        let open = open.filter(|path| !is_remote_endpoint(path)).map(str::to_owned);
        spaces.update(cx, |spaces, cx| spaces.set_open_repository(open, cx));
    }

    pub(super) fn sync_agent_repositories(&mut self, cx: &mut Context<Self>) {
        let Some(agents) = &self.agents else {
            return;
        };
        let choices = self
            .repository_tabs()
            .filter(|(tab, _)| !tab.history_only(cx))
            .map(|(tab, path)| RepositoryChoice {
                path: path.to_path_buf(),
                label: tab.label.to_string(),
            })
            .collect();
        let shown = self.shown_repository().filter(|(tab, _)| !tab.history_only(cx));
        let active = shown.map(|(_, path)| path.to_path_buf());
        agents.update(cx, |view, cx| view.set_repositories(choices, active.as_deref(), cx));
    }

    fn build_active_view(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.repository_runtime.clone() else {
            return;
        };
        let Some(TabBody::Repository { path, content: TabContent::Deferred }) =
            self.tabs.active().map(|open| &open.body)
        else {
            return;
        };
        let path = path.clone();
        let display = match repository_display(&path, runtime.remote().map(|remote| &**remote)) {
            Ok(display) => display,
            Err(error) => return self.report(copy::OPEN_FAILED, error, cx),
        };
        let view = self.build_view(runtime, path, display, cx);
        if let Some(TabBody::Repository { content, .. }) =
            self.tabs.active_mut().map(|open| &mut open.body)
        {
            *content = TabContent::Open(view);
        }
    }

    pub(super) fn sync_footer_review(&self, cx: &mut Context<Self>) {
        let label = match self.navigation.page() {
            ShellPage::Workspace => self.tabs.active().and_then(|open| match open.review() {
                Some(_) => Some(open.label.clone()),
                None => open.view().and_then(|view| view.read(cx).review_label()),
            }),
            ShellPage::Dashboard
            | ShellPage::PullRequests
            | ShellPage::Agents
            | ShellPage::Settings => None,
        };
        let repository = match self.navigation.page() {
            ShellPage::Workspace => self
                .tabs
                .active()
                .and_then(OpenRepository::view)
                .map(|view| view.read(cx).footer_label()),
            _ => None,
        };
        let branch = self
            .tabs
            .active()
            .and_then(OpenRepository::view)
            .and_then(|view| view.read(cx).footer_branch(cx));
        self.footer.update(cx, |footer, cx| {
            footer.set_branch(branch, cx);
            footer.set_review_label(label, cx);
            footer.set_repository(repository, cx);
        });
    }

    pub(super) fn push_tab(&mut self, body: TabBody, label: SharedString) -> Result<(), Error> {
        let surface = WORKSPACE_TAB_SURFACE.to_owned();
        self.fresh_tab_id()
            .map(|id| self.tabs.open(OpenRepository { body, reconnect: None, label, id, surface }))
    }

    fn fresh_tab_id(&self) -> Result<String, Error> {
        let highest = self
            .tabs
            .tabs()
            .iter()
            .map(|open| open.id.as_str())
            .chain(self.foreign.iter().map(|(_, tab)| tab.id.as_str()))
            .filter_map(|id| id.strip_prefix(TAB_ID_PREFIX)?.parse::<u64>().ok())
            .fold(0, u64::max);
        let next = highest
            .checked_add(1)
            .ok_or_else(|| Error::Validation { reason: copy::TAB_ID_EXHAUSTED.to_owned() })?;
        Ok(format!("{TAB_ID_PREFIX}{next}"))
    }

    fn session_snapshot(&self) -> Result<WorkspaceSession, Error> {
        let mut tabs = self
            .repository_tabs()
            .map(|(open, path)| {
                Ok(WorkspaceTab {
                    id: open.id.clone(),
                    title: open.label.to_string(),
                    repository_path: Some(match &open.reconnect {
                        Some(reconnect) => reconnect.clone(),
                        None => path_text(path)?.to_owned(),
                    }),
                    surface: open.surface.clone(),
                    review: None,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let shown_active = self.shown_repository().map(|(open, _)| open.id.clone());
        for (position, tab) in &self.foreign {
            tabs.insert((*position).min(tabs.len()), tab.clone());
        }
        let shown_active = shown_active.filter(|_| !self.on_dashboard());
        let active_tab_id = self.foreign_active.clone().or(shown_active);
        Ok(WorkspaceSession { tabs, active_tab_id, palette_uses: self.palette.uses().clone() })
    }

    fn on_dashboard(&self) -> bool {
        self.navigation.underlying() == ShellPage::Dashboard
    }

    pub(super) fn persist_shown_page(&mut self, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() && self.on_dashboard() != self.saved_on_dashboard {
            self.persist_tabs(cx);
        }
    }

    pub(super) fn persist_tabs(&mut self, cx: &mut Context<Self>) {
        self.saved_on_dashboard = self.on_dashboard();
        let Some(store) = self.store.clone() else {
            return;
        };
        let session = match self.session_snapshot() {
            Ok(session) => session,
            Err(error) => return self.report_session_failure(error, cx),
        };
        if self.saved_session.as_ref() == Some(&session) {
            return;
        }
        self.saved_session = Some(session.clone());
        if let Err(error) = self.session_writer.queue(session) {
            return self.report_session_failure(error, cx);
        }
        let writer = Arc::clone(&self.session_writer);
        let writing = cx.background_executor().spawn(async move { writer.write(&store) });
        cx.spawn(async move |shell: WeakEntity<Self>, cx: &mut AsyncApp| {
            let written = writing.await;
            let Some(shell) = shell.upgrade() else { return };
            shell.update(cx, |shell, cx| match written {
                Ok(uses) => {
                    shell.palette.merge_uses(uses);
                    shell.session_save_failed = false;
                }
                Err(error) => {
                    shell.saved_session = None;
                    shell.report_session_failure(error, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn write_session_before_quit(&self) {
        let Some(store) = &self.store else { return };
        if let Err(error) = self.session_writer.write(store) {
            tracing::warn!(%error, "{}", copy::TAB_SESSION_SAVE_FAILED);
        }
    }

    fn report_session_failure(&mut self, error: Error, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.session_save_failed, true) {
            self.report(copy::TAB_SESSION_SAVE_FAILED, error, cx);
        }
    }

    pub fn restore_tabs(&mut self, cx: &mut Context<Self>) {
        let (Some(store), Some(runtime)) = (self.store.clone(), self.repository_runtime.clone())
        else {
            return;
        };
        let restore = app_settings(&store)
            .map(|settings| settings.general.restore_session_on_launch)
            .and_then(|enabled| if enabled { get_workspace_session(&store) } else { Ok(None) });
        match restore {
            Ok(Some(session)) => self.adopt_session(session, cx),
            Ok(None) => {}
            Err(error) => self.report(copy::TAB_SESSION_RESTORE_FAILED, error, cx),
        }
        self.restore_grants(runtime, cx);
    }

    fn restore_grants(&mut self, runtime: RepositoryRuntime, cx: &mut Context<Self>) {
        let jobs = self.dashboard.read(cx).jobs().clone();
        let restoring = runtime.restore_grants();
        spawn_tracked_with(
            jobs,
            self.messages.clone(),
            Some(copy::JOB_RESTORING_ACCESS),
            JobTracking::finished(),
            restoring,
            cx,
            move |shell, outcome, cx| shell.grants_restored(&runtime, outcome, cx),
        );
    }

    fn take_over_left_runs(&mut self, runtime: &RepositoryRuntime, cx: &mut Context<Self>) {
        spawn_tracked_with(
            self.dashboard.read(cx).jobs().clone(),
            self.messages.clone(),
            None,
            JobTracking::finished(),
            runtime.take_over_left_behind_runs(),
            cx,
            |shell, outcome, cx| {
                if let Err(error) = outcome {
                    shell.report(copy::LEFT_RUNS_NOT_CHECKED, error, cx);
                }
            },
        );
    }

    fn grants_restored(
        &mut self,
        runtime: &RepositoryRuntime,
        outcome: Result<(), Error>,
        cx: &mut Context<Self>,
    ) {
        let granted = match outcome {
            Ok(()) => {
                self.take_over_left_runs(runtime, cx);
                true
            }
            Err(error) => {
                self.report(copy::GRANT_RESTORE_FAILED, error, cx);
                false
            }
        };
        let mut failures = Vec::new();
        for open in self.tabs.iter_mut() {
            if let TabBody::Repository { path, content } = &mut open.body
                && matches!(content, TabContent::Restoring)
            {
                *content = match granted.then(|| runtime.common_directory(path)) {
                    Some(Ok(_)) => TabContent::Deferred,
                    Some(Err(error)) => {
                        failures.push(format!("{}: {error}", path.display()));
                        TabContent::Unavailable(unavailable_reason(&error), None)
                    }
                    None => TabContent::Unavailable(None, None),
                };
            }
        }
        if !failures.is_empty() {
            self.report_lines(copy::TAB_RESTORE_UNAVAILABLE, &failures, cx);
        }
        self.show_tabs(cx);
    }

    fn adopt_session(&mut self, session: WorkspaceSession, cx: &mut Context<Self>) {
        let WorkspaceSession { tabs, active_tab_id, .. } = session;
        let active_id = match active_tab_id {
            Some(id) if tabs.iter().any(|tab| tab.id == id) => Some(id),
            Some(_) => tabs.first().map(|tab| tab.id.clone()),
            None => None,
        };
        let mut active_shown = None;
        let mut refused = Vec::new();
        let remote = self.remote_runtime();
        for (position, tab) in tabs.into_iter().enumerate() {
            let shown = match shown_repository(&tab, remote.as_deref()) {
                Ok(shown) => shown,
                Err(error) => {
                    refused.push(format!("{}: {error}", tab.id));
                    None
                }
            };
            match shown.filter(|(path, _)| self.tabs.index_of_path(path).is_none()) {
                Some((path, label)) => {
                    if active_id.as_deref() == Some(tab.id.as_str()) {
                        active_shown = Some(self.tabs.len());
                    }
                    self.tabs.open(OpenRepository {
                        body: TabBody::Repository { path, content: TabContent::Restoring },
                        reconnect: None,
                        label,
                        id: tab.id,
                        surface: tab.surface,
                    });
                }
                None => self.foreign.push((position, tab)),
            }
        }
        match active_shown {
            Some(index) => {
                self.tabs.activate(index);
                self.navigation.reveal(ShellPage::Workspace);
                self.history.record(ShellPage::Workspace);
            }
            None => {
                self.tabs.activate(0);
                self.foreign_active = active_id;
                self.navigation.reveal(ShellPage::Dashboard);
                self.saved_on_dashboard = true;
            }
        }
        if !refused.is_empty() {
            self.report_lines(copy::TAB_RESTORE_UNSUPPORTED, &refused, cx);
        }
        self.show_tabs(cx);
    }

    pub(super) fn begin_tab_drag(&mut self, index: usize, event: &MouseDownEvent) {
        self.tab_pointer = (f32::from(event.position.x), f32::from(event.position.y));
        let rects: Vec<TabRect<usize>> = self
            .tab_scroll
            .tab_rects()
            .iter()
            .enumerate()
            .map(|(key, bounds)| TabRect {
                key,
                left: f32::from(bounds.origin.x),
                width: f32::from(bounds.size.width),
            })
            .collect();
        self.tab_drag = (rects.len() == self.tabs.len() && index < rects.len()).then(|| {
            TabDrag::begin(
                index,
                f32::from(event.position.x) - self.tab_scroll.offset_x(),
                f32::from(event.position.y),
                rects,
                theme::SPACE_8_PX,
            )
        });
    }

    pub(super) fn cancel_tab_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.tab_drag.as_mut() {
            drag.cancel();
            cx.notify();
        }
    }
}

#[derive(Default)]
pub(super) struct SessionWriter {
    pending: Mutex<Option<WorkspaceSession>>,
    writing: Mutex<()>,
}

fn session_queue_failed<T>(_: T) -> Error {
    Error::Validation { reason: copy::TAB_SESSION_SAVE_FAILED.to_owned() }
}

impl SessionWriter {
    fn queue(&self, session: WorkspaceSession) -> Result<(), Error> {
        *self.pending.lock().map_err(session_queue_failed)? = Some(session);
        Ok(())
    }

    fn write(&self, store: &SqlStore) -> Result<BTreeMap<String, u32>, Error> {
        let _writing = self.writing.lock().map_err(session_queue_failed)?;
        let queued = self.pending.lock().map_err(session_queue_failed)?.take();
        let Some(mut session) = queued else {
            return Ok(BTreeMap::new());
        };
        if let Some(stored) = get_workspace_session(store)? {
            let mut palette = CommandPalette::default();
            palette.merge_uses(std::mem::take(&mut session.palette_uses));
            palette.merge_uses(stored.palette_uses);
            session.palette_uses = palette.uses().clone();
        }
        put_workspace_session(store, &session)?;
        Ok(session.palette_uses)
    }
}
