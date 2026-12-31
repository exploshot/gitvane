use tokio::sync::mpsc::unbounded_channel;

use super::*;
use crate::element_ids::KEY_ENTER;
use crate::jobs::{JobOutcome, discard, settle};
use crate::model::{
    FileListing, FileRanking, PaletteEntry, PaletteRepository, PaletteScope, PaletteSources,
    PaletteTarget, palette_entries,
};
use crate::organisms::palette_child_index;
use crate::runtime::index_ready::forward_updates;

impl AppShell {
    pub(super) fn load_palette_uses(&mut self, store: &SqlStore, cx: &mut Context<Self>) {
        match get_workspace_session(store) {
            Ok(Some(session)) => self.palette.merge_uses(session.palette_uses),
            Ok(None) => {}
            Err(error) => self.report(copy::PALETTE_USE_FAILED, error, cx),
        }
    }

    pub(super) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette.clear();
        self.stop_palette_search();
        self.palette_watch.clear();
        if self.palette_input.is_none() {
            self.close_chrome_menus();
            if self.footer.read(cx).shortcuts_open() {
                self.footer.update(cx, |footer, cx| footer.toggle_shortcuts(window, cx));
            }
            self.palette_return_focus = window.focused(cx);
            let input = SearchInput::new(
                copy::PALETTE_PLACEHOLDER.as_str(),
                window,
                cx,
                |shell, query, _, cx| {
                    shell.palette.set_query(query);
                    shell.refresh_palette(cx);
                    shell.search_palette(cx);
                    shell.reveal_palette_selection();
                },
            );
            input.focus(window, cx);
            self.palette_input = Some(input);
            self.watch_palette_sources(cx);
            self.refresh_palette(cx);
            self.reveal_palette_selection();
        } else {
            self.palette_input = None;
            match self.palette_return_focus.take() {
                Some(previous) => window.focus(&previous, cx),
                None => window.blur(cx),
            }
        }
        cx.notify();
    }

    fn watch_palette_sources(&mut self, cx: &mut Context<Self>) {
        let mut watch =
            vec![cx.observe(&self.dashboard, |shell, _, cx| shell.palette_data_changed(cx))];
        if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
            watch.push(cx.observe(&panel, |shell, _, cx| shell.palette_data_changed(cx)));
        }
        if let Some(view) = self.repository_view().cloned() {
            let mut seen = view.read(cx).palette_data_revision();
            watch.push(cx.observe(&view, move |shell, view, cx| {
                let revision = view.read(cx).palette_data_revision();
                if std::mem::replace(&mut seen, revision) != revision {
                    shell.palette_data_changed(cx);
                }
            }));
        }
        self.palette_watch = watch;
    }

    fn palette_data_changed(&mut self, cx: &mut Context<Self>) {
        let was_loading = self.palette.repository() == Some(PaletteRepository::Loading);
        self.refresh_palette(cx);
        if was_loading && self.palette.repository() != Some(PaletteRepository::Loading) {
            self.search_palette(cx);
        }
    }

    fn refresh_palette(&mut self, cx: &mut Context<Self>) {
        let (entries, repository) = self.ranked_palette(cx);
        self.palette.set_entries(entries, repository);
        cx.notify();
    }

    fn ranked_palette(&self, cx: &App) -> (Vec<PaletteEntry>, Option<PaletteRepository>) {
        let dashboard = self.dashboard.read(cx);
        let pull_requests: Vec<_> = dashboard
            .pull_request_panel()
            .into_iter()
            .flat_map(|panel| panel.read(cx).row_refs())
            .collect();
        let view = self.repository_view().map(|view| view.read(cx));
        let refs: Vec<_> = view.into_iter().flat_map(RepositoryView::palette_refs).collect();
        let repository = view.and_then(RepositoryView::palette_repository);
        let entries = palette_entries(
            &PaletteSources {
                registry: cx.global::<ShortcutRegistry>(),
                repositories: &dashboard.model().rows,
                refs: &refs,
                refs_repository: self.tabs.active().and_then(OpenRepository::path),
                pull_requests: &pull_requests,
                files: self.palette.files(),
                commits: self.palette.commits(),
                uses: self.palette.uses(),
                repository,
            },
            self.palette.query(),
        );
        (entries, repository)
    }

    fn stop_palette_search(&mut self) {
        self.palette_debounce = None;
        self.palette_search = None;
        self.palette_ranking = None;
    }

    fn search_palette(&mut self, cx: &mut Context<Self>) {
        self.stop_palette_search();
        let Some(view) = self.repository_view().cloned() else {
            return;
        };
        let query = self.palette.query().to_owned();
        let (scope, term) = PaletteScope::split(&query);
        if scope.searches_commits(term) {
            self.schedule_palette_commits(&view, term.to_owned(), cx);
        }
        if scope.searches_files(term) {
            match self.palette.listing() {
                FileListing::Unasked => self.list_palette_files(&view, cx),
                FileListing::Loading | FileListing::Failed => {}
                FileListing::Ready(paths) => {
                    let paths = Arc::clone(paths);
                    self.rank_palette_files(paths, cx);
                }
            }
        }
    }

    fn schedule_palette_commits(
        &mut self,
        view: &Entity<RepositoryView>,
        term: String,
        cx: &mut Context<Self>,
    ) {
        self.palette.begin_commits();
        let view = view.downgrade();
        self.palette_debounce = Some(cx.spawn(async move |this: WeakEntity<Self>, cx| {
            cx.background_executor().timer(theme::PALETTE_SEARCH_DELAY).await;
            if let (Some(shell), Some(view)) = (this.upgrade(), view.upgrade()) {
                shell.update(cx, |shell, cx| shell.search_palette_commits(&view, term, cx));
            }
        }));
    }

    fn search_palette_commits(
        &mut self,
        view: &Entity<RepositoryView>,
        term: String,
        cx: &mut Context<Self>,
    ) {
        let generation = self.palette.generation();
        let (updates, partial) = unbounded_channel();
        let Some((subscription, reading)) = view.read(cx).palette_commit_search(term, updates)
        else {
            self.palette.finish_commits(generation);
            cx.notify();
            return;
        };
        self.palette_search = Some(subscription);
        let messages = self.messages.clone();
        let jobs = self.dashboard.read(cx).jobs().clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let id = jobs.update(cx, |jobs, cx| jobs.start_routine(copy::JOB_PALETTE_SEARCH, cx));
            let outcome = forward_updates(reading, partial, |commits| {
                this.update(cx, |shell, cx| shell.show_palette_commits(generation, commits, cx))
                    .map_err(|_| Error::HistoryIndexCancelled)
            })
            .await;
            match &outcome {
                Err(Error::HistoryIndexCancelled) => discard(&jobs, &messages, id, cx),
                Err(_) => settle(&jobs, &messages, id, JobOutcome::Failed, cx),
                Ok(_) => settle(&jobs, &messages, id, JobOutcome::Finished, cx),
            }
            let Some(shell) = this.upgrade() else {
                return;
            };
            shell.update(cx, |shell, cx| match outcome {
                Ok(commits) => {
                    shell.palette.finish_commits(generation);
                    shell.show_palette_commits(generation, commits, cx);
                }
                Err(Error::HistoryIndexCancelled) => {}
                Err(error) => {
                    shell.palette.finish_commits(generation);
                    shell.report(copy::PALETTE_SEARCH_FAILED, error, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn show_palette_commits(
        &mut self,
        generation: u64,
        commits: Vec<PaletteEntry>,
        cx: &mut Context<Self>,
    ) {
        if self.palette.apply_commits(generation, commits) {
            self.refresh_palette(cx);
        }
    }

    fn list_palette_files(&mut self, view: &Entity<RepositoryView>, cx: &mut Context<Self>) {
        let Some(listing) = view.read(cx).palette_file_listing() else {
            return;
        };
        let session = self.palette.session();
        self.palette.set_listing(session, FileListing::Loading);
        let messages = self.messages.clone();
        let jobs = self.dashboard.read(cx).jobs().clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_PALETTE_FILES, listing, cx).await;
            let Some(shell) = this.upgrade() else {
                return;
            };
            shell.update(cx, |shell, cx| match outcome {
                Ok(paths) => {
                    let paths: Arc<[String]> = paths.into();
                    let ready = FileListing::Ready(Arc::clone(&paths));
                    if shell.palette.set_listing(session, ready) {
                        shell.rank_palette_files(paths, cx);
                    }
                }
                Err(error) => {
                    shell.palette.set_listing(session, FileListing::Failed);
                    shell.report(copy::PALETTE_SEARCH_FAILED, error, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn rank_palette_files(&mut self, paths: Arc<[String]>, cx: &mut Context<Self>) {
        let (scope, term) = PaletteScope::split(self.palette.query());
        if !scope.searches_files(term) {
            return;
        }
        let term = term.to_owned();
        let generation = self.palette.generation();
        self.palette_ranking = Some(cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let ranking = cx.background_spawn(async move {
                let mut ranking = FileRanking::new(&term);
                for chunk in paths.chunks(theme::PALETTE_FILE_CHUNK) {
                    ranking.take(chunk);
                    if ranking.is_full() {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
                ranking.hits()
            });
            let files = ranking.await;
            if let Some(shell) = this.upgrade() {
                shell.update(cx, |shell, cx| {
                    if shell.palette.apply_files(generation, files) {
                        shell.refresh_palette(cx);
                    }
                });
            }
        }));
    }

    pub(super) fn run_target(
        &mut self,
        target: PaletteTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_palette(window, cx);
        if let Some(key) = target.use_key() {
            self.palette.count_use(&key);
            self.persist_tabs(cx);
        }
        match target {
            PaletteTarget::Command(id) => self.run_command(id, window, cx),
            PaletteTarget::Action(action) => self.run_action(action, cx),
            PaletteTarget::Repository(path) => {
                self.dashboard.update(cx, |dashboard, cx| dashboard.open_path(path, cx))
            }
            PaletteTarget::Ref { id, .. } => {
                self.show_in_repository(cx, |view, cx| view.select(&id, cx))
            }
            PaletteTarget::PullRequest(row) => {
                if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
                    panel.update(cx, |panel, cx| panel.open_row(&row, cx));
                }
            }
            PaletteTarget::File(path) => {
                self.show_in_repository(cx, |view, cx| view.open_palette_file(path, cx))
            }
            PaletteTarget::Commit(sha) => {
                self.show_in_repository(cx, |view, cx| view.open_palette_commit(&sha, cx))
            }
            PaletteTarget::HistorySearch(term) => {
                self.show_in_repository(cx, |view, cx| view.find_in_history(term, cx))
            }
        }
    }

    fn show_in_repository(
        &mut self,
        cx: &mut Context<Self>,
        show: impl FnOnce(&mut RepositoryView, &mut Context<RepositoryView>),
    ) {
        if let Some(view) = self.repository_view() {
            view.update(cx, show);
            self.select_page(ShellPage::Workspace, cx);
        }
    }

    pub(super) fn step_palette(&mut self, step: HighlightStep, cx: &mut Context<Self>) {
        self.palette.step(step, self.palette.entries().len());
        self.reveal_palette_selection();
        cx.notify();
    }

    fn reveal_palette_selection(&self) {
        let entries = self.palette.entries();
        let child = self
            .palette
            .active(entries.len())
            .and_then(|active| palette_child_index(entries, active));
        if let Some(child) = child {
            self.palette_scroll.scroll_to_item(child);
        }
    }

    pub(super) fn palette_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            KEY_ESCAPE => self.toggle_palette(window, cx),
            KEY_ENTER => {
                let target = self
                    .palette
                    .active_entry()
                    .filter(|entry| entry.disabled_reason.is_none())
                    .map(|entry| entry.target.clone());
                if let Some(target) = target {
                    self.run_target(target, window, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }
}
