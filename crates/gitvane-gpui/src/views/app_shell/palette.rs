use tokio::sync::mpsc::unbounded_channel;
use workspace_runtime::operational_settings::{app_settings, record_palette_use};

use super::*;
use crate::element_ids::KEY_ENTER;
use crate::jobs::{JobOutcome, discard, settle};
use crate::model::{
    FileListing, PaletteCommit, PaletteEntry, PaletteScope, PaletteSources, PaletteTarget,
    palette_entries, palette_files,
};
use crate::organisms::palette_child_index;
use crate::runtime::index_ready::forward_updates;

impl AppShell {
    pub(super) fn load_palette_uses(&mut self, store: &SqlStore, cx: &mut Context<Self>) {
        match app_settings(store) {
            Ok(settings) => self.palette.set_uses(settings.palette.uses),
            Err(error) => self.report(copy::PALETTE_USE_FAILED, error, cx),
        }
    }

    pub(super) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette.clear();
        self.palette_search = None;
        self.palette_ranking = None;
        if self.palette_input.is_none() {
            self.close_chrome_menus();
            if self.footer.read(cx).shortcuts_open() {
                self.footer.update(cx, |footer, cx| footer.toggle_shortcuts(window, cx));
            }
            self.palette_return_focus = window.focused(cx);
            let input =
                SearchInput::new(copy::PALETTE_PLACEHOLDER, window, cx, |shell, query, _, cx| {
                    shell.palette.set_query(query);
                    shell.search_palette(cx);
                    shell.reveal_palette_selection(cx);
                    cx.notify();
                });
            input.focus(window, cx);
            self.palette_input = Some(input);
            self.reveal_palette_selection(cx);
        } else {
            self.palette_input = None;
            match self.palette_return_focus.take() {
                Some(previous) => window.focus(&previous, cx),
                None => window.blur(cx),
            }
        }
        cx.notify();
    }

    pub fn palette_entries(&self, cx: &App) -> Vec<PaletteEntry> {
        let dashboard = self.dashboard.read(cx);
        let pull_requests: Vec<_> = dashboard
            .pull_request_panel()
            .into_iter()
            .flat_map(|panel| panel.read(cx).rows())
            .collect();
        let view = self.repository_view().map(|view| view.read(cx));
        let refs: Vec<_> = view.into_iter().flat_map(RepositoryView::palette_refs).collect();
        palette_entries(
            &PaletteSources {
                registry: cx.global::<ShortcutRegistry>(),
                repositories: &dashboard.model().rows,
                refs: &refs,
                pull_requests: &pull_requests,
                files: self.palette.files(),
                commits: self.palette.commits(),
                uses: self.palette.uses(),
                repository: view.and_then(RepositoryView::palette_repository),
            },
            self.palette.query(),
        )
    }

    fn search_palette(&mut self, cx: &mut Context<Self>) {
        self.palette_search = None;
        self.palette_ranking = None;
        let Some(view) = self.repository_view().cloned() else {
            return;
        };
        let query = self.palette.query().to_owned();
        let (scope, term) = PaletteScope::split(&query);
        if scope.searches_commits(term) {
            self.search_palette_commits(&view, term.to_owned(), cx);
        }
        if scope.searches_files(term) {
            match self.palette.listing() {
                FileListing::Unasked => self.list_palette_files(&view, cx),
                FileListing::Loading => {}
                FileListing::Ready(paths) => {
                    let paths = Arc::clone(paths);
                    self.rank_palette_files(paths, cx);
                }
            }
        }
    }

    fn search_palette_commits(
        &mut self,
        view: &Entity<RepositoryView>,
        term: String,
        cx: &mut Context<Self>,
    ) {
        let (updates, partial) = unbounded_channel();
        let Some((subscription, reading)) = view.read(cx).palette_commit_search(term, updates)
        else {
            return;
        };
        self.palette_search = Some(subscription);
        self.palette.begin_commits();
        let generation = self.palette.generation();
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
        commits: Vec<PaletteCommit>,
        cx: &mut Context<Self>,
    ) {
        self.fill_palette(cx, |palette| {
            palette.apply_commits(generation, commits);
        });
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
                    shell.palette.set_listing(session, FileListing::Unasked);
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
        let ranking = cx.background_spawn(async move { palette_files(&paths, &term) });
        self.palette_ranking = Some(cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let files = ranking.await;
            let Some(shell) = this.upgrade() else {
                return;
            };
            shell.update(cx, |shell, cx| {
                shell.fill_palette(cx, |palette| {
                    palette.apply_files(generation, files);
                });
            });
        }));
    }

    fn fill_palette(&mut self, cx: &mut Context<Self>, fill: impl FnOnce(&mut CommandPalette)) {
        let entries = self.palette_entries(cx);
        let held = self
            .palette
            .active(entries.len())
            .filter(|active| *active > 0)
            .and_then(|active| entries.get(active))
            .map(|entry| entry.key.clone());
        fill(&mut self.palette);
        if let Some(key) = held
            && let Some(position) =
                self.palette_entries(cx).iter().position(|entry| entry.key == key)
        {
            self.palette.hold(position);
        }
        cx.notify();
    }

    pub(super) fn run_target(
        &mut self,
        target: PaletteTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_palette(window, cx);
        if let Some(key) = target.use_key() {
            self.count_palette_use(key, cx);
        }
        match target {
            PaletteTarget::Command(id) => self.run_command(id, window, cx),
            PaletteTarget::Action(action) => self.run_action(action, cx),
            PaletteTarget::Repository(path) => {
                self.dashboard.update(cx, |dashboard, cx| dashboard.open_path(path, cx))
            }
            PaletteTarget::Ref(id) => self.show_in_repository(cx, |view, cx| view.select(&id, cx)),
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

    fn count_palette_use(&mut self, key: String, cx: &mut Context<Self>) {
        self.palette.count_use(&key);
        let Some(store) = self.store.clone() else {
            return;
        };
        let messages = self.messages.clone();
        let jobs = self.dashboard.read(cx).jobs().clone();
        let writing =
            cx.background_spawn(async move { record_palette_use(&store, &key).map(drop) });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_SAVING_SETTING, writing, cx).await;
            if let Err(error) = outcome
                && let Some(shell) = this.upgrade()
            {
                shell.update(cx, |shell, cx| shell.report(copy::PALETTE_USE_FAILED, error, cx));
            }
        })
        .detach();
    }

    pub(super) fn step_palette(&mut self, step: PaletteStep, cx: &mut Context<Self>) {
        let count = self.palette_entries(cx).len();
        self.palette.step(step, count);
        self.reveal_palette_selection(cx);
        cx.notify();
    }

    fn reveal_palette_selection(&self, cx: &App) {
        let entries = self.palette_entries(cx);
        let child = self
            .palette
            .active(entries.len())
            .and_then(|active| palette_child_index(&entries, active));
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
        let entries = self.palette_entries(cx);
        match event.keystroke.key.as_str() {
            KEY_ESCAPE => self.toggle_palette(window, cx),
            KEY_ENTER => {
                if let Some(entry) = self
                    .palette
                    .active(entries.len())
                    .and_then(|index| entries.get(index))
                    .filter(|entry| entry.disabled_reason.is_none())
                {
                    self.run_target(entry.target.clone(), window, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }
}
