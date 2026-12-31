use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;

use gpui::{AnyElement, App, Context, Entity, FocusHandle, ScrollHandle};
use review_analysis::line_naming;
use shared_errors::Result;
use shared_types::{FitTarget, LocalChange};

use super::RepositoryView;
use super::modal_focus::ModalFocus;
use crate::copy;
use crate::managed::ManagedBackend;
use crate::messages::MessageCentre;
use crate::model::{Constellation, FitAsk};
use crate::organisms::{CanvasAction, LocalFitBody, LocalFitModal, local_fit_modal};
use crate::runtime::local_path;
use crate::views::bind;
use crate::views::fit_host::FitHost;

struct LocalFitFound {
    constellation: Option<Box<Constellation>>,
    base_oid: String,
    head_oid: String,
    texts: HashMap<String, String>,
}

struct LocalFitShown {
    change: LocalChange,
    found: Option<LocalFitFound>,
    ask: FitAsk,
}

pub(super) struct LocalFitState {
    shown: Option<LocalFitShown>,
    pub(super) modal: ModalFocus,
    scroll: ScrollHandle,
    generation: u64,
    consent_focus: FocusHandle,
    consent_scroll: ScrollHandle,
}

impl LocalFitState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            shown: None,
            modal: ModalFocus::new(cx),
            scroll: ScrollHandle::new(),
            generation: 0,
            consent_focus: cx.focus_handle(),
            consent_scroll: ScrollHandle::new(),
        }
    }
}

impl RepositoryView {
    pub(super) fn local_fit_open(&self) -> bool {
        self.local_fit.shown.is_some()
    }

    pub(super) fn open_local_fit(&mut self, change: LocalChange, cx: &mut Context<Self>) {
        if let Err(error) = local_path(&self.path) {
            self.report_operation_error(copy::FIT_FAILED, &error, cx);
            return;
        }
        self.local_fit.generation += 1;
        let generation = self.local_fit.generation;
        self.local_fit.shown = Some(LocalFitShown { change, found: None, ask: FitAsk::default() });
        self.local_fit.scroll = ScrollHandle::new();
        self.local_fit.modal.open();
        let reading = self.runtime.local_fit(self.path.clone(), change);
        self.spawn_tracked(copy::FIT_LOADING.as_str(), reading, cx, move |view, outcome, cx| {
            if view.local_fit.generation != generation {
                return;
            }
            match (outcome, &mut view.local_fit.shown) {
                (Ok(analysis), Some(shown)) => {
                    shown.ask = FitAsk::new(analysis.head_oid.clone());
                    shown.found = Some(LocalFitFound {
                        constellation: Constellation::build(&analysis.pages).map(Box::new),
                        base_oid: analysis.base_oid,
                        head_oid: analysis.head_oid,
                        texts: analysis.texts,
                    });
                    view.load_saved_fit(cx);
                }
                (Ok(_), None) => {}
                (Err(error), _) => {
                    view.local_fit.shown = None;
                    view.report_operation_error(copy::FIT_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    fn local_fit_canvas(&mut self, action: CanvasAction, cx: &mut Context<Self>) {
        let (unit, name) = match action {
            CanvasAction::OpenFile(unit) => (unit, None),
            CanvasAction::OpenUse { unit, name } => (unit, name),
            _ => return,
        };
        let Some(found) = self.local_fit.shown.as_ref().and_then(|shown| shown.found.as_ref())
        else {
            return;
        };
        let Some(node) = found.constellation.as_ref().and_then(|all| all.nodes().get(unit)) else {
            return;
        };
        let used = name.zip(node.lines).and_then(|(name, (first, last))| {
            let numbered = (1u32..).zip(found.texts.get(&node.path)?.lines());
            line_naming(numbered.filter(|(line, _)| (first..=last).contains(line)), &name)
        });
        let line = used.or(node.lines.map(|(first, _)| first));
        let path = node.path.clone();
        self.open_local_place(path, line, cx);
    }

    fn open_local_place(&mut self, path: String, line: Option<u32>, cx: &mut Context<Self>) {
        let Some(shown) = self.local_fit.shown.take() else {
            return;
        };
        let Some(mut found) = shown.found else {
            return;
        };
        let line = line.and_then(|line| usize::try_from(line).ok());
        let committed = match shown.change {
            LocalChange::Unfinished => found.base_oid,
            LocalChange::Branch => found.head_oid,
        };
        match found.texts.remove(&path).filter(|_| shown.change == LocalChange::Unfinished) {
            Some(text) => {
                self.open_held_file(copy::FIT_WORKING_FOLDER.as_str(), path, line, text, cx)
            }
            None => self.open_revision_file_at_line(committed, path, line, cx),
        }
    }

    pub(super) fn local_fit_consent_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.fit_consent(&self.local_fit.consent_focus, &self.local_fit.consent_scroll, cx)
    }

    pub(super) fn local_fit_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shown = self.local_fit.shown.as_ref()?;
        let title = match shown.change {
            LocalChange::Unfinished => copy::PALETTE_ACTION_FIT_UNFINISHED,
            LocalChange::Branch => copy::PALETTE_ACTION_FIT_BRANCH,
        };
        let body = match &shown.found {
            None => LocalFitBody::Loading,
            Some(LocalFitFound { constellation: Some(all), .. }) => LocalFitBody::Ready(all),
            Some(_) => LocalFitBody::Empty,
        };
        let help = self.fit_panel(self.ai_help_offered());
        let entity = cx.entity();
        Some(local_fit_modal(
            LocalFitModal {
                title: title.as_str(),
                body,
                help,
                scroll: &self.local_fit.scroll,
                focus: &self.local_fit.modal.focus,
            },
            &bind(&entity, Self::local_fit_canvas),
            &bind(&entity, Self::fit_action),
        ))
    }
}

impl FitHost for RepositoryView {
    fn fit_ask(&self) -> Option<&FitAsk> {
        self.local_fit.shown.as_ref().map(|shown| &shown.ask)
    }

    fn fit_ask_mut(&mut self) -> Option<&mut FitAsk> {
        self.local_fit.shown.as_mut().map(|shown| &mut shown.ask)
    }

    fn fit_backend(&self, _: &App) -> Option<ManagedBackend> {
        self.managed_backend()
    }

    fn fit_change(&self) -> Option<(PathBuf, FitTarget)> {
        let change = self.local_fit.shown.as_ref()?.change;
        Some((self.path.clone(), FitTarget::Local(change)))
    }

    fn fit_messages(&self) -> Entity<MessageCentre> {
        self.messages.clone()
    }

    fn fit_spawn<T: 'static>(
        &self,
        label: Option<&'static str>,
        work: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
    ) {
        self.spawn_tracked(label, work, cx, apply);
    }

    fn fit_close(&mut self) {
        self.local_fit.shown = None;
    }

    fn open_fit_place(&mut self, path: String, line: u32, cx: &mut Context<Self>) {
        self.open_local_place(path, Some(line), cx);
    }
}
