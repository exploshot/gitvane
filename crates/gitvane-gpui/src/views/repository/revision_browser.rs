use gpui::{AnyElement, Context};

use super::modal_focus::ModalFocus;
use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::model::{BrowserRow, FileState, RevisionBrowserAction, RevisionBrowserModel, short_oid};
use crate::organisms::{RevisionBrowser, RevisionBrowserHandler, revision_browser};
use crate::views::bind;

pub(super) struct RevisionBrowserState {
    model: RevisionBrowserModel,
    modal: ModalFocus,
}

impl RevisionBrowserState {
    pub(super) fn new(cx: &mut gpui::App) -> Self {
        Self { model: RevisionBrowserModel::default(), modal: ModalFocus::new(cx) }
    }

    pub(super) fn take_focus(&mut self, window: &mut gpui::Window, cx: &mut gpui::App) {
        self.modal.take_focus(window, cx);
    }

    pub(super) fn is_open(&self) -> bool {
        self.model.is_open()
    }

    pub(super) fn close(&mut self) {
        self.model.close();
    }
}

impl RepositoryView {
    pub(super) fn revision_browser_open(&self) -> bool {
        self.revision_browser.is_open() && matches!(self.state, RepositoryState::Ready(_))
    }

    pub(super) fn open_revision_browser(&mut self, cx: &mut Context<Self>) {
        self.history_menu_open = false;
        let Some(revision) = self.graph_selected.clone().filter(|_| self.shown_stash.is_none())
        else {
            return;
        };
        self.open_revision_at(revision, cx);
    }

    fn open_revision_at(&mut self, revision: String, cx: &mut Context<Self>) {
        let generation = self.revision_browser.model.open(revision.clone());
        self.revision_browser.modal.open();
        let listing = self.runtime.list_tree(self.path.clone(), revision);
        self.spawn_tracked(
            copy::JOB_LISTING_TREE.as_str(),
            listing,
            cx,
            move |view, outcome, cx| {
                if let Some(error) = view.revision_browser.model.apply_tree(generation, outcome) {
                    view.report_read_error(copy::TREE_LIST_FAILED, &error, cx);
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(super) fn open_revision_file_at_line(
        &mut self,
        revision: String,
        path: String,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.open_revision_at(revision.clone(), cx);
        let row = BrowserRow { path, line, text: None };
        self.load_revision_file(row, revision, cx);
    }

    pub(super) fn open_held_file(
        &mut self,
        source: &'static str,
        path: String,
        line: Option<usize>,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let listing = self.revision_browser.model.open(source.to_owned());
        self.revision_browser.modal.open();
        self.revision_browser.model.apply_tree(listing, Ok(Vec::new()));
        let state = FileState::read(&path, text.into_bytes());
        let row = BrowserRow { path, line, text: None };
        let generation = self.revision_browser.model.open_file(&row);
        self.revision_browser.model.apply_file(generation, Ok(state));
        cx.notify();
    }

    fn revision_browser_action(&mut self, action: RevisionBrowserAction, cx: &mut Context<Self>) {
        match action {
            RevisionBrowserAction::Query(query) => self.revision_browser.model.set_query(query),
            RevisionBrowserAction::Search => self.search_revision_contents(cx),
            RevisionBrowserAction::Open(position) => self.open_revision_file(position, cx),
            RevisionBrowserAction::Back => self.revision_browser.model.close_file(),
            RevisionBrowserAction::Close => self.revision_browser.close(),
        }
        cx.notify();
    }

    fn search_revision_contents(&mut self, cx: &mut Context<Self>) {
        let Some(revision) = self.revision_browser.model.revision().map(str::to_owned) else {
            return;
        };
        let Some((generation, pattern)) = self.revision_browser.model.begin_search() else {
            return;
        };
        let searching = self.runtime.grep_tree(self.path.clone(), revision, pattern);
        self.spawn_tracked(
            copy::JOB_GREP_TREE.as_str(),
            searching,
            cx,
            move |view, outcome, cx| {
                if let Some(error) = view.revision_browser.model.apply_search(generation, outcome) {
                    view.report_read_error(copy::GREP_TREE_FAILED, &error, cx);
                }
                cx.notify();
            },
        );
    }

    fn open_revision_file(&mut self, position: usize, cx: &mut Context<Self>) {
        let Some(revision) = self.revision_browser.model.revision().map(str::to_owned) else {
            return;
        };
        let Some(row) = self.revision_browser.model.row(position) else {
            return;
        };
        self.load_revision_file(row, revision, cx);
    }

    fn load_revision_file(&mut self, row: BrowserRow, revision: String, cx: &mut Context<Self>) {
        let generation = self.revision_browser.model.open_file(&row);
        let loading = self.runtime.file_at_revision(self.path.clone(), row.path, revision);
        self.spawn_tracked(
            copy::JOB_LOADING_FILE_VIEW.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                if let Some(error) = view.revision_browser.model.apply_file(generation, outcome) {
                    view.report_read_error(copy::FILE_VIEW_FAILED, &error, cx);
                }
                cx.notify();
            },
        );
    }

    pub(super) fn revision_browser_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.revision_browser_open() {
            return None;
        }
        let revision = self.revision_browser.model.revision()?;
        let on_action: RevisionBrowserHandler = bind(&cx.entity(), Self::revision_browser_action);
        Some(revision_browser(
            &RevisionBrowser {
                model: &self.revision_browser.model,
                short_revision: &short_oid(revision),
                focus: &self.revision_browser.modal.focus,
                scroll: &self.revision_browser.modal.scroll,
            },
            &on_action,
        ))
    }
}
