use super::*;
use crate::model::{AccountAction, IntegrationKind};
use texts::Caption;

impl AppShell {
    pub(super) fn open_repository_picker(&mut self, cx: &mut Context<Self>) {
        if self.repository_opening(cx) {
            return;
        }
        self.dashboard.update(cx, |dashboard, cx| dashboard.pick_and_open(cx));
    }

    pub(super) fn chrome_action(&mut self, action: ChromeAction, cx: &mut Context<Self>) {
        let tab_drag_owns_pointer = self.tab_drag.as_ref().is_some_and(TabDrag::owns_pointer);
        if tab_drag_owns_pointer
            && matches!(action, ChromeAction::SelectTab(_) | ChromeAction::CloseTab(_))
        {
            return;
        }
        if matches!(action, ChromeAction::SelectTab(_) | ChromeAction::Select(_)) {
            self.tab_scroll.reveal_active_again();
        }
        let was_open = std::mem::take(&mut self.tab_menu_open);
        let source_was_open = std::mem::take(&mut self.source_menu_open);
        let account_was_open = std::mem::take(&mut self.account_menu_open);
        match action {
            ChromeAction::Select(ShellPage::Settings) => {
                self.run_action(PaletteAction::Settings, cx)
            }
            ChromeAction::Select(page) => self.select_page(page, cx),
            ChromeAction::SelectTab(index) => self.select_tab(index, cx),
            ChromeAction::CloseTab(index) => self.close_tab(index, cx),
            ChromeAction::Back => self.travel(ShellHistory::back, cx),
            ChromeAction::Forward => self.travel(ShellHistory::forward, cx),
            ChromeAction::OpenRepository => self.open_repository_picker(cx),
            ChromeAction::ToggleTabMenu => self.tab_menu_open = !was_open,
            ChromeAction::DismissTabMenu
            | ChromeAction::DismissSourceMenu
            | ChromeAction::DismissAccountMenu => {}
            ChromeAction::ToggleAccountMenu => self.account_menu_open = !account_was_open,
            ChromeAction::ManageAccounts => {
                self.open_settings(SettingsDestination::Managed(ManagedPage::GitAccounts), cx)
            }
            ChromeAction::ToggleSourceMenu => self.source_menu_open = !source_was_open,
            ChromeAction::OpenRemoteConnect => self.open_source_dialog(SourceKind::Remote, cx),
            ChromeAction::OpenClone => self.open_source_dialog(SourceKind::Clone, cx),
            ChromeAction::OpenForgeClone => self.open_forge_clone(None, cx),
            ChromeAction::OpenFeedback => {
                self.feedback.update(cx, |feedback, cx| feedback.show(cx))
            }
        }
        cx.notify();
    }

    pub(super) fn close_chrome_menus(&mut self) -> bool {
        let was_open = self.tab_menu_open || self.source_menu_open || self.account_menu_open;
        self.tab_menu_open = false;
        self.source_menu_open = false;
        self.account_menu_open = false;
        was_open
    }

    pub(super) fn open_source_dialog(&mut self, kind: SourceKind, cx: &mut Context<Self>) {
        self.park_clone_address();
        self.return_to_clone = false;
        self.sessions_error_reported = false;
        let mut seed = None;
        if kind == SourceKind::Remote {
            let scan = self.dashboard.read(cx).last_remote_recent();
            seed = scan.target;
            for (path, error) in scan.malformed {
                self.report_remote_recent(path, error.to_string(), cx);
            }
        }
        let mut form = SourceForm::new(kind);
        if let Some(recent) = &seed {
            form.preselect(recent);
        }
        if kind == SourceKind::Clone {
            form.set_text(SourceField::Url, std::mem::take(&mut self.clone_address));
            match default_clone_folder(self.last_clone_folder.as_deref()) {
                Ok(folder) => form.set_text(SourceField::Destination, folder),
                Err(error) => self.report(copy::CLONE_TITLE.as_str(), error, cx),
            }
        }
        self.source_dialog = Some(form);
        self.focus_source = true;
        if kind == SourceKind::Remote {
            self.load_hosts(cx);
            self.resolve_ssh_user(cx);
        }
    }

    pub(super) fn open_forge_clone(&mut self, wizard: Option<WizardStep>, cx: &mut Context<Self>) {
        let Some(runtime) = self.repository_runtime.clone() else {
            let error = Error::Validation { reason: copy::FORGE_RUNTIME_UNAVAILABLE.to_owned() };
            return self.report(copy::FORGE_TITLE, error, cx);
        };
        let folder = match default_clone_folder(self.last_clone_folder.as_deref()) {
            Ok(folder) => folder,
            Err(error) => return self.report(copy::FORGE_TITLE, error, cx),
        };
        let jobs = self.dashboard.read(cx).jobs().clone();
        let messages = self.messages.clone();
        let view = cx.new(|cx| ForgeCloneView::new(runtime, jobs, messages, wizard, folder, cx));
        cx.subscribe(&view, |this, _, event: &ForgeCloneEvent, cx| match event {
            ForgeCloneEvent::Close => this.forge_clone = None,
            ForgeCloneEvent::ConnectAccount => {
                this.forge_clone = None;
                this.open_settings(SettingsDestination::Managed(ManagedPage::GitAccounts), cx);
                if let Some(settings) = this.settings.clone() {
                    let connect = AccountAction::PickKind(IntegrationKind::GitHub);
                    settings.update(cx, |settings, cx| settings.account_action(connect, cx));
                }
            }
            ForgeCloneEvent::CloneByAddress => {
                this.forge_clone = None;
                this.open_source_dialog(SourceKind::Clone, cx)
            }
            ForgeCloneEvent::OpenFolder => {
                this.forge_clone = None;
                this.open_repository_picker(cx)
            }
            ForgeCloneEvent::FolderChosen(folder) => this.remember_clone_folder(folder.clone(), cx),
            ForgeCloneEvent::Clone { requests, account } => {
                for request in requests {
                    this.dashboard.update(cx, |dashboard, cx| {
                        dashboard.clone_repository(request.clone(), account.clone(), cx)
                    });
                }
            }
        })
        .detach();
        self.forge_clone = Some(view);
        cx.notify();
    }

    pub(super) fn first_run_wizard(&mut self, runtime: &RepositoryRuntime, cx: &mut Context<Self>) {
        let accounts = runtime.provider_accounts();
        let jobs = self.dashboard.read(cx).jobs().clone();
        spawn_tracked_with(
            jobs,
            self.messages.clone(),
            Some(copy::JOB_LOADING_ACCOUNTS.as_str()),
            JobTracking::routine(),
            accounts,
            cx,
            |this, outcome, cx| {
                this.first_run = match outcome {
                    Ok(loaded) => {
                        let unconnected =
                            loaded.accounts.is_empty() && loaded.unavailable.is_empty();
                        for failure in loaded.unavailable {
                            this.report(copy::ACCOUNTS_LOAD_FAILED, failure.error, cx);
                        }
                        if unconnected { FirstRun::AwaitingRecents } else { FirstRun::Done }
                    }
                    Err(error) => {
                        this.report(copy::ACCOUNTS_LOAD_FAILED, error, cx);
                        FirstRun::Done
                    }
                };
                this.settle_first_run(cx);
            },
        );
    }

    pub(super) fn settle_first_run(&mut self, cx: &mut Context<Self>) {
        let dashboard = self.dashboard.read(cx);
        if self.first_run != FirstRun::AwaitingRecents || !dashboard.recents_settled() {
            return;
        }
        self.first_run = FirstRun::Done;
        if dashboard.every_recent().is_empty() {
            self.offer_setup(cx);
        }
    }

    fn offer_setup(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = self.stored_settings(cx) else {
            return;
        };
        let Some(store) = self.store.clone().filter(|_| !settings.setup_offered) else {
            return;
        };
        self.open_forge_clone(Some(WizardStep::Welcome), cx);
        if self.forge_clone.is_none() {
            return;
        }
        let write = cx.background_spawn(async move {
            update_app_settings(&store, |settings| {
                settings.setup_offered = true;
                Ok(())
            })
        });
        spawn_tracked_with(
            self.dashboard.read(cx).jobs().clone(),
            self.messages.clone(),
            Some(copy::JOB_SAVING_SETTING.as_str()),
            JobTracking::routine(),
            write,
            cx,
            |shell, outcome, cx| {
                if let Err(error) = outcome {
                    shell.report(copy::SETTINGS_WRITE_FAILED, error, cx);
                }
            },
        );
    }

    fn remember_clone_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        self.last_clone_folder = Some(folder.clone());
        let Some(store) = self.store.clone() else {
            return;
        };
        let write = cx.background_spawn(async move {
            update_app_settings(&store, |settings| {
                settings.clone_folder = Some(folder);
                Ok(())
            })
        });
        spawn_tracked_with(
            self.dashboard.read(cx).jobs().clone(),
            self.messages.clone(),
            Some(copy::JOB_SAVING_SETTING.as_str()),
            JobTracking::routine(),
            write,
            cx,
            |shell, outcome, cx| {
                if let Err(error) = outcome {
                    shell.report(copy::SETTINGS_WRITE_FAILED, error, cx);
                }
            },
        );
    }

    fn refresh_remote_endpoint(&mut self, preferred: Option<&str>, cx: &mut Context<Self>) {
        let Some(remote) = self.remote_runtime() else {
            if !std::mem::replace(&mut self.sessions_error_reported, true) {
                self.report(copy::REMOTE_SESSIONS_FAILED, Error::RemoteSessionUnavailable, cx);
            }
            return;
        };
        match (remote.sessions_provider())() {
            Ok((sessions, _)) => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.set_remote_endpoints(
                        sessions.live_endpoints.into_iter().collect(),
                        preferred,
                    );
                }
            }
            Err(error) => self.report(copy::REMOTE_SESSIONS_FAILED, error, cx),
        }
    }

    fn park_clone_address(&mut self) {
        if let Some(form) = self.source_dialog.as_ref()
            && form.kind() == SourceKind::Clone
        {
            self.clone_address = without_credentials(form.text(SourceField::Url));
        }
    }

    fn cancel_source_dialog(&mut self) {
        self.source_dialog = None;
        self.return_to_clone = false;
    }

    pub(super) fn close_source_dialog(&mut self) {
        self.park_clone_address();
        self.source_dialog = None;
        self.return_to_clone = false;
    }

    fn connect_remote_from_clone(&mut self, cx: &mut Context<Self>) {
        self.open_source_dialog(SourceKind::Remote, cx);
        self.return_to_clone = true;
    }

    pub(super) fn return_to_clone_dialog(&mut self, connected: &Path, cx: &mut Context<Self>) {
        self.open_source_dialog(SourceKind::Clone, cx);
        if let Some(form) = self.source_dialog.as_mut() {
            form.select_target(CloneTarget::Remote);
        }
        self.refresh_remote_endpoint(connected.to_str(), cx);
    }

    fn start_remote_clone(
        &mut self,
        endpoint: String,
        request: RemoteCloneRequest,
        cx: &mut Context<Self>,
    ) -> Result<(), Error> {
        let remote = self.remote_runtime().ok_or(Error::RemoteSessionUnavailable)?;
        self.dashboard
            .update(cx, |dashboard, cx| dashboard.clone_remote(remote, endpoint, request, cx));
        Ok(())
    }

    pub(super) fn remote_runtime(&self) -> Option<Arc<RemoteRuntime>> {
        self.repository_runtime.as_ref().and_then(RepositoryRuntime::remote).cloned()
    }

    fn spawn_remote_job<T: 'static>(
        &self,
        label: &'static str,
        failure: impl Into<Caption>,
        work: impl Future<Output = Result<T, Error>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let failure: Caption = failure.into();
        let messages = self.messages.clone();
        let jobs = self.dashboard.read(cx).jobs().clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            match track(&jobs, &messages, label, work, cx).await {
                Ok(value) => {
                    if let Some(shell) = this.upgrade() {
                        shell.update(cx, |shell, cx| apply(shell, value, cx));
                    }
                }
                Err(error) => deliver_from_task(&messages, failure, Some(error.to_string()), cx),
            }
        })
        .detach();
    }

    fn load_hosts(&mut self, cx: &mut Context<Self>) {
        let Some(remote) = self.remote_runtime() else {
            return;
        };
        let listing = remote.ssh_config_hosts();
        self.spawn_remote_job(
            copy::JOB_LISTING_HOSTS.as_str(),
            copy::REMOTE_HOSTS_FAILED,
            listing,
            cx,
            |shell, listed, cx| shell.hosts_listed(listed.hosts, cx),
        );
    }

    fn hosts_listed(&mut self, hosts: Vec<SshConfigHost>, cx: &mut Context<Self>) {
        if let Some(form) =
            self.source_dialog.as_mut().filter(|form| form.kind() == SourceKind::Remote)
        {
            form.set_hosts(hosts);
        }
        cx.notify();
    }

    fn list_directory(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(form) = self.source_dialog.as_mut() else {
            return;
        };
        let request = form.directory_request(&path);
        let generation = form.begin_listing();
        self.fetch_listing(generation, request, cx);
    }

    fn complete_path(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.source_dialog.as_mut() else {
            return;
        };
        let Some((generation, parent)) = form.begin_completion() else {
            return;
        };
        let request = form.directory_request(&parent);
        self.fetch_listing(generation, request, cx);
        cx.notify();
    }

    fn schedule_completion(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(theme::REMOTE_COMPLETION_DEBOUNCE).await;
            if let Some(shell) = this.upgrade() {
                shell.update(cx, |shell, cx| shell.complete_path(cx));
            }
        })
        .detach();
    }

    fn fetch_listing(
        &mut self,
        generation: u64,
        request: Result<RemoteDirectoryRequest, Error>,
        cx: &mut Context<Self>,
    ) {
        let remote = self.remote_runtime().ok_or(Error::RemoteSessionUnavailable);
        let listing = match (request, remote) {
            (Ok(request), Ok(remote)) => remote.list_directory(request),
            (Err(error), _) | (_, Err(error)) => {
                self.report(copy::REMOTE_DIRECTORY_FAILED, error, cx);
                return;
            }
        };
        self.spawn_remote_job(
            copy::JOB_LISTING_DIRECTORY.as_str(),
            copy::REMOTE_DIRECTORY_FAILED,
            listing,
            cx,
            move |shell, listed, cx| shell.directory_listed(generation, listed, cx),
        );
    }

    fn directory_listed(
        &mut self,
        generation: u64,
        listing: RemoteDirectoryListing,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) =
            self.source_dialog.as_mut().filter(|form| form.step() != RemoteStep::Hosts)
        {
            form.listed(generation, listing);
        }
        cx.notify();
    }

    fn list_current_directory(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.source_dialog.as_ref().map(|form| form.listing_path().to_owned()) {
            self.list_directory(path, cx);
        }
    }

    fn select_host(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.source_dialog.as_mut().is_some_and(|form| form.select_host(index)) {
            self.list_current_directory(cx);
            self.resolve_ssh_user(cx);
        }
    }

    fn resolve_ssh_user(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self
            .source_dialog
            .as_ref()
            .filter(|form| form.kind() == SourceKind::Remote && form.step() == RemoteStep::Details)
        else {
            return;
        };
        let requested = form.ssh_target();
        let Some(remote) = self.remote_runtime() else {
            return;
        };
        let target = match requested {
            Ok(target) => target,
            Err(error) => {
                self.report(copy::REMOTE_USER_FAILED, error, cx);
                return;
            }
        };
        let resolving = remote.effective_ssh_user(target.clone());
        self.spawn_remote_job(
            copy::JOB_RESOLVING_SSH_USER.as_str(),
            copy::REMOTE_USER_FAILED,
            resolving,
            cx,
            move |shell, user, cx| {
                if let Some(form) = shell.source_dialog.as_mut() {
                    form.resolved_user(&target, user);
                }
                cx.notify();
            },
        );
    }

    fn source_enter(&mut self, cx: &mut Context<Self>) {
        let choosing_host = self.source_dialog.as_ref().is_some_and(|form| {
            form.kind() == SourceKind::Remote && form.step() == RemoteStep::Hosts
        });
        let awaiting_connection =
            self.source_dialog.as_ref().is_some_and(SourceForm::awaiting_connection);
        if choosing_host {
            self.select_host(0, cx);
        } else if awaiting_connection {
            self.connect_remote_from_clone(cx);
        } else {
            self.submit_source(cx);
        }
    }

    pub(super) fn source_action(&mut self, action: SourceDialogAction, cx: &mut Context<Self>) {
        match action {
            SourceDialogAction::Type(field, text) => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.set_text(field, text);
                    if field == SourceField::Path && form.kind() == SourceKind::Remote {
                        self.schedule_completion(cx);
                    }
                }
            }
            SourceDialogAction::Browse => self.browse_clone_destination(cx),
            SourceDialogAction::BrowseForge => {
                self.close_source_dialog();
                self.open_forge_clone(None, cx)
            }
            SourceDialogAction::SelectDepth(depth) => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.select_depth(depth);
                }
            }
            SourceDialogAction::Submit => self.submit_source(cx),
            SourceDialogAction::Enter => self.source_enter(cx),
            SourceDialogAction::Cancel => self.cancel_source_dialog(),
            SourceDialogAction::SelectHost(index) => self.select_host(index, cx),
            SourceDialogAction::EnterManual => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.enter_manual();
                }
            }
            SourceDialogAction::BackToHosts => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.back_to_hosts();
                }
            }
            SourceDialogAction::SelectTarget(target) => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.select_target(target);
                }
                if target == CloneTarget::Remote {
                    self.refresh_remote_endpoint(None, cx);
                }
            }
            SourceDialogAction::ConnectRemote => self.connect_remote_from_clone(cx),
            SourceDialogAction::SelectSession(index) => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.select_session(index);
                }
            }
            SourceDialogAction::ListDirectory => self.list_current_directory(cx),
            SourceDialogAction::OpenDirectory(index) => {
                let child = self.source_dialog.as_mut().and_then(|form| form.open_directory(index));
                if let Some(child) = child {
                    self.list_directory(child, cx);
                }
            }
            SourceDialogAction::ParentDirectory => {
                let parent = self.source_dialog.as_ref().and_then(SourceForm::parent_path);
                if let Some(parent) = parent {
                    self.list_directory(parent, cx);
                }
            }
        }
        cx.notify();
    }

    fn submit_source(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.source_dialog.as_mut() else {
            return;
        };
        let submitted = match form.kind() {
            SourceKind::Clone => {
                let target = form.target();
                let endpoint = form.remote_endpoint().map(str::to_owned);
                let folder = form.text(SourceField::Destination).to_owned();
                form.clone_request()
                    .and_then(|request| match (target, endpoint) {
                        (CloneTarget::Local, _) => {
                            self.remember_clone_folder(folder, cx);
                            self.dashboard.update(cx, |dashboard, cx| {
                                dashboard.clone_repository(request, None, cx)
                            });
                            Ok(())
                        }
                        (CloneTarget::Remote, Some(endpoint)) => {
                            self.start_remote_clone(endpoint, request, cx)
                        }
                        (CloneTarget::Remote, None) => Err(Error::RemoteSessionUnavailable),
                    })
                    .map_err(|error| (copy::CLONE_START_FAILED, error))
            }
            SourceKind::Remote => form
                .validated_remote_uri()
                .map(|uri| {
                    self.dashboard.update(cx, |dashboard, cx| dashboard.reopen_remote(uri, cx))
                })
                .map_err(|error| (copy::REMOTE_CONNECT_FAILED, error)),
        };
        match submitted {
            Ok(()) => self.source_dialog = None,
            Err((summary, error)) => self.report(summary, error, cx),
        }
    }

    fn browse_clone_destination(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(directory_options(copy::CLONE_BROWSE_PROMPT.as_str()));
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let paths = picked_paths(picked, &messages, cx).await;
            if let Some(shell) = this.upgrade() {
                shell.update(cx, |shell, cx| shell.browsed(paths, cx));
            }
        })
        .detach();
    }

    fn browsed(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let (Some(parent), Some(form)) = (paths.first(), self.source_dialog.as_mut()) {
            form.browsed(parent);
        }
        cx.notify();
    }
}
