use gpui::{AsyncApp, Context, WeakEntity};

use super::RepositoryView;
use crate::copy;
use crate::messages::deliver_from_task;
use crate::theme;

impl RepositoryView {
    pub(super) fn restore_diff_pane(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.pane_layout(self.path.clone());
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| match outcome {
                Ok(Some(layout)) => {
                    view.diff_closed = layout.diff_closed;
                    view.diff_height = (layout.diff_height as f32)
                        .clamp(theme::DIFF_MIN_HEIGHT_PX, theme::DIFF_MAX_HEIGHT_PX);
                    cx.notify();
                }
                Ok(None) => {}
                Err(error) => messages.update(cx, |messages, cx| {
                    messages.push(copy::PANE_LAYOUT_LOAD_FAILED, Some(error.to_string()), cx)
                }),
            });
        })
        .detach();
    }

    pub(super) fn persist_diff_pane(&mut self, cx: &mut Context<Self>) {
        let saving = self.runtime.set_diff_pane(
            self.path.clone(),
            self.diff_height.round() as u32,
            self.diff_closed,
        );
        let messages = self.messages.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Err(error) = saving.await {
                deliver_from_task(
                    &messages,
                    copy::PANE_LAYOUT_SAVE_FAILED,
                    Some(error.to_string()),
                    cx,
                );
            }
        })
        .detach();
    }

    pub(super) fn close_diff(&mut self, cx: &mut Context<Self>) {
        self.diff_focused = false;
        self.drag = None;
        self.set_diff_closed(true, cx);
    }

    pub(super) fn open_diff(&mut self, cx: &mut Context<Self>) {
        self.set_diff_closed(false, cx);
    }

    fn set_diff_closed(&mut self, closed: bool, cx: &mut Context<Self>) {
        if self.diff_closed == closed {
            return;
        }
        self.diff_closed = closed;
        self.persist_diff_pane(cx);
        cx.notify();
    }

    pub fn diff_closed(&self) -> bool {
        self.diff_closed
    }
}
