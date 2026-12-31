use gpui::Context;
use shared_errors::Result;

use super::{RepositoryState, RepositoryView, WriteQueue};
use crate::copy;
use crate::messages::push_note;
use crate::runtime::SavedGraphView;

impl RepositoryView {
    pub(super) fn open_with_graph_view(
        &mut self,
        saved: Result<SavedGraphView>,
        cx: &mut Context<Self>,
    ) {
        match saved {
            Ok(saved) => {
                self.open_summary_sent = saved.open_summary.clone();
                self.open_preview = saved.open_summary;
                if saved.pinned_ref.is_none() && !self.kind().history_only() {
                    self.load_history_preview(saved.seed_filter.clone(), cx);
                }
                if self.graph.pinned_ref().is_none() {
                    self.graph.pin(saved.pinned_ref, &[]);
                }
                if self.graph.seed_filter().is_none() {
                    self.graph.set_seed_filter(saved.seed_filter);
                }
            }
            Err(error) => {
                push_note(&self.messages, copy::GRAPH_VIEW_LOAD_FAILED, Some(error.to_string()), cx)
            }
        }
        self.reload(cx);
        self.restart_history(cx);
        if self.watch_settled {
            self.read_working_early(cx);
        }
    }

    pub(super) fn pin_graph(&mut self, reference: Option<String>, cx: &mut Context<Self>) {
        self.apply_pin(reference.clone(), cx);
        self.persist_pin(reference, cx);
    }

    pub(super) fn toggle_hidden_ref(&mut self, name: &str, cx: &mut Context<Self>) {
        self.graph.toggle_hidden(name);
        self.filter_changed(cx);
    }

    pub(super) fn toggle_solo_ref(&mut self, name: &str, cx: &mut Context<Self>) {
        self.graph.toggle_solo(name);
        self.filter_changed(cx);
    }

    pub(super) fn persist_pin(&mut self, reference: Option<String>, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        WriteQueue::spawn(
            &self.pin_save,
            reference,
            copy::PINNED_REF_SAVE_FAILED.as_str(),
            self.messages.clone(),
            move |reference| runtime.set_pinned_ref(path.clone(), reference),
            cx,
        );
    }

    pub(super) fn persist_seed_filter(&mut self, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        WriteQueue::spawn(
            &self.filter_save,
            self.graph.seed_filter(),
            copy::GRAPH_FILTER_SAVE_FAILED.as_str(),
            self.messages.clone(),
            move |filter| runtime.set_graph_seed_filter(path.clone(), filter),
            cx,
        );
    }

    fn filter_changed(&mut self, cx: &mut Context<Self>) {
        self.persist_seed_filter(cx);
        self.reload_history(cx);
        cx.notify();
    }

    fn apply_pin(&mut self, reference: Option<String>, cx: &mut Context<Self>) {
        let (moved, cleared) = match &self.state {
            RepositoryState::Ready(data) => {
                let moved = self.graph.pin(reference, &data.branches);
                let reconciled = self.graph.reconcile(&data.branches);
                (moved || reconciled.moved, reconciled.cleared)
            }
            _ => (self.graph.pin(reference, &[]), false),
        };
        if cleared {
            self.persist_pin(None, cx);
        }
        if moved {
            self.reload_history(cx);
        }
        cx.notify();
    }
}
