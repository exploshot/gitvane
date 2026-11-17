use gpui::{AsyncApp, Context, WeakEntity};

use super::{RepositoryState, RepositoryView};
use crate::copy;

impl RepositoryView {
    pub(super) fn restore_pin(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.pinned_ref(self.path.clone());
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| match outcome {
                Ok(Some(reference)) if view.graph.pinned_ref().is_none() => {
                    view.apply_pin(Some(reference), cx)
                }
                Ok(_) => {}
                Err(error) => messages.update(cx, |messages, cx| {
                    messages.push(copy::PINNED_REF_LOAD_FAILED, Some(error.to_string()), cx)
                }),
            });
        })
        .detach();
    }

    pub(super) fn pin_graph(&mut self, reference: Option<String>, cx: &mut Context<Self>) {
        self.apply_pin(reference.clone(), cx);
        let writing = self.runtime.set_pinned_ref(self.path.clone(), reference);
        let messages = self.messages.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Err(error) = writing.await {
                messages.update(cx, |messages, cx| {
                    messages.push(copy::PINNED_REF_SAVE_FAILED, Some(error.to_string()), cx)
                });
            }
        })
        .detach();
    }

    fn apply_pin(&mut self, reference: Option<String>, cx: &mut Context<Self>) {
        let branches = match &self.state {
            RepositoryState::Ready(data) => data.branches.as_slice(),
            _ => &[],
        };
        if self.graph.pin(reference, branches) {
            self.scroll_anchor = self.first_visible_anchor();
            self.restart_history(cx);
        }
        cx.notify();
    }
}
