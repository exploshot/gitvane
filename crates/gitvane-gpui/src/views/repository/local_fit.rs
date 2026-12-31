use std::collections::HashMap;

use gpui::{AnyElement, App, Context, ScrollHandle};
use review_analysis::line_naming;
use shared_types::LocalChange;

use super::RepositoryView;
use super::modal_focus::ModalFocus;
use crate::copy;
use crate::model::Constellation;
use crate::organisms::{CanvasAction, LocalFitBody, local_fit_modal};
use crate::runtime::local_path;
use crate::views::bind;

struct LocalFitFound {
    constellation: Option<Box<Constellation>>,
    head_oid: String,
    texts: HashMap<String, String>,
}

struct LocalFitShown {
    change: LocalChange,
    found: Option<LocalFitFound>,
}

pub(super) struct LocalFitState {
    shown: Option<LocalFitShown>,
    pub(super) modal: ModalFocus,
    scroll: ScrollHandle,
    generation: u64,
}

impl LocalFitState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self { shown: None, modal: ModalFocus::new(cx), scroll: ScrollHandle::new(), generation: 0 }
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
        self.local_fit.shown = Some(LocalFitShown { change, found: None });
        self.local_fit.scroll = ScrollHandle::new();
        self.local_fit.modal.open();
        let reading = self.runtime.local_fit(self.path.clone(), change);
        self.spawn_tracked(copy::FIT_LOADING, reading, cx, move |view, outcome, cx| {
            if view.local_fit.generation != generation {
                return;
            }
            match (outcome, &mut view.local_fit.shown) {
                (Ok(analysis), Some(shown)) => {
                    shown.found = Some(LocalFitFound {
                        constellation: Constellation::build(&analysis.pages).map(Box::new),
                        head_oid: analysis.head_oid,
                        texts: analysis.texts,
                    });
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
        let (revision, path) = (found.head_oid.clone(), node.path.clone());
        self.local_fit.shown = None;
        let line = line.and_then(|line| usize::try_from(line).ok());
        self.open_revision_file_at_line(revision, path, line, cx);
    }

    fn close_local_fit(&mut self, (): (), cx: &mut Context<Self>) {
        self.local_fit.shown = None;
        cx.notify();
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
        let entity = cx.entity();
        Some(local_fit_modal(
            title,
            body,
            &self.local_fit.scroll,
            &self.local_fit.modal.focus,
            &bind(&entity, Self::local_fit_canvas),
            &bind(&entity, Self::close_local_fit),
        ))
    }
}
