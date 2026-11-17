use std::rc::Rc;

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
        self.persist_pin(reference, cx);
    }

    pub(super) fn persist_pin(&mut self, reference: Option<String>, cx: &mut Context<Self>) {
        let Some(write) = self.pin_save.borrow_mut().submit(reference) else {
            return;
        };
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let messages = self.messages.clone();
        let save = Rc::clone(&self.pin_save);
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut write = write;
            loop {
                if let Err(error) = runtime.set_pinned_ref(path.clone(), write).await {
                    messages.update(cx, |messages, cx| {
                        messages.push(copy::PINNED_REF_SAVE_FAILED, Some(error.to_string()), cx)
                    });
                }
                let next = save.borrow_mut().next();
                match next {
                    Some(next) => write = next,
                    None => return,
                }
            }
        })
        .detach();
    }

    fn apply_pin(&mut self, reference: Option<String>, cx: &mut Context<Self>) {
        let (moved, cleared) = match &self.state {
            RepositoryState::Ready(data) => {
                let moved = self.graph.pin(reference, &data.branches);
                let reconciled = self.graph.reconcile_pin(&data.branches);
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
