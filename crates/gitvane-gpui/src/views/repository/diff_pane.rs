use gpui::{AsyncApp, Context, WeakEntity, Window};

use super::RepositoryView;
use crate::copy;
use crate::model::CentreTab;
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
                Ok(Some(layout)) if !view.diff_pane_touched => {
                    view.diff_closed = layout.diff_closed;
                    view.diff_height = (layout.diff_height as f32)
                        .clamp(theme::DIFF_MIN_HEIGHT_PX, theme::DIFF_MAX_HEIGHT_PX);
                    view.diff_height_saved = view.diff_height;
                    cx.notify();
                }
                Ok(_) => {}
                Err(error) => messages.update(cx, |messages, cx| {
                    messages.push(copy::PANE_LAYOUT_LOAD_FAILED, Some(error.to_string()), cx)
                }),
            });
        })
        .detach();
    }

    pub(super) fn persist_diff_pane(&mut self, cx: &mut Context<Self>) {
        if self.diff_pane_saving {
            self.diff_pane_save_queued = true;
            return;
        }
        self.diff_pane_saving = true;
        self.diff_height_saved = self.diff_height;
        let saving = self.runtime.set_diff_pane(
            self.path.clone(),
            self.diff_height.round() as u32,
            self.diff_closed,
        );
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = saving.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                view.diff_pane_saving = false;
                if let Err(error) = outcome {
                    view.messages.update(cx, |messages, cx| {
                        messages.push(copy::PANE_LAYOUT_SAVE_FAILED, Some(error.to_string()), cx)
                    });
                }
                if std::mem::take(&mut view.diff_pane_save_queued) {
                    view.persist_diff_pane(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn close_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.diff_close_focus.is_focused(window) {
            let target = match self.centre_tab {
                CentreTab::Changes => &self.working_focus,
                CentreTab::Commits => &self.rows_focus,
            };
            window.focus(target, cx);
        }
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
        self.diff_pane_touched = true;
        self.persist_diff_pane(cx);
        cx.notify();
    }
}
