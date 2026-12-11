use gpui::{AsyncApp, Context, WeakEntity};
use shared_types::GraphSeedFilter;

use super::operations::push_note;
use super::{RepositoryState, RepositoryView, WriteQueue};
use crate::copy;

impl RepositoryView {
    pub(super) fn restore_graph_view(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.graph_view(self.path.clone());
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| match outcome {
                Ok(saved) => {
                    if saved.pinned_ref.is_none() {
                        view.load_history_preview(saved.seed_filter.clone(), cx);
                    }
                    if view.graph.pinned_ref().is_none()
                        && let Some(reference) = saved.pinned_ref
                    {
                        view.apply_pin(Some(reference), cx);
                    }
                    if view.graph.seed_filter().is_none() {
                        view.apply_seed_filter(saved.seed_filter, cx);
                    }
                }
                Err(error) => {
                    push_note(&messages, copy::GRAPH_VIEW_LOAD_FAILED, Some(error.to_string()), cx)
                }
            });
        })
        .detach();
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
            copy::PINNED_REF_SAVE_FAILED,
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
            copy::GRAPH_FILTER_SAVE_FAILED,
            self.messages.clone(),
            move |filter| runtime.set_graph_seed_filter(path.clone(), filter),
            cx,
        );
    }

    fn filter_changed(&mut self, cx: &mut Context<Self>) {
        self.persist_seed_filter(cx);
        self.scroll_anchor = self.first_visible_anchor();
        self.restart_history(cx);
        cx.notify();
    }

    fn apply_seed_filter(&mut self, filter: Option<GraphSeedFilter>, cx: &mut Context<Self>) {
        let mut changed = self.graph.set_seed_filter(filter);
        if let RepositoryState::Ready(data) = &self.state
            && self.graph.reconcile(&data.branches).filter_dropped
        {
            self.persist_seed_filter(cx);
            changed = true;
        }
        if changed {
            self.scroll_anchor = self.first_visible_anchor();
            self.restart_history(cx);
        }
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
            self.scroll_anchor = self.first_visible_anchor();
            self.restart_history(cx);
        }
        cx.notify();
    }
}
