use gpui::{AsyncApp, Context, WeakEntity, Window};
use shared_types::RepositoryPaneLayout;

use super::operations::push_note;
use super::{RepositoryView, WriteQueue};
use crate::copy;
use crate::theme;

impl RepositoryView {
    pub(super) fn restore_pane_layout(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.pane_layout(self.path.clone());
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| match outcome {
                Ok(Some(layout)) if !view.diff_pane_touched => {
                    view.diff_pane.set_closed(layout.diff_closed);
                    view.sidebar.set_width(
                        (layout.explorer_width as f32)
                            .clamp(theme::PANE_NAV_MIN_PX, theme::PANE_NAV_MAX_PX),
                    );
                    view.inspector.set_width(
                        (layout.inspector_width as f32)
                            .clamp(theme::PANE_ASIDE_MIN_PX, theme::PANE_ASIDE_MAX_PX),
                    );
                    view.diff_height = (layout.diff_height as f32)
                        .clamp(theme::DIFF_MIN_HEIGHT_PX, theme::DIFF_MAX_HEIGHT_PX);
                    view.diff_height_saved = view.diff_height;
                    view.sidebar_width_saved = view.sidebar.width();
                    view.inspector_width_saved = view.inspector.width();
                    cx.notify();
                }
                Ok(_) => {}
                Err(error) => {
                    push_note(&messages, copy::PANE_LAYOUT_LOAD_FAILED, Some(error.to_string()), cx)
                }
            });
        })
        .detach();
    }

    pub(super) fn pane_layout_changed(&self) -> bool {
        self.diff_height != self.diff_height_saved
            || self.sidebar.width() != self.sidebar_width_saved
            || self.inspector.width() != self.inspector_width_saved
    }

    pub(super) fn persist_pane_layout(&mut self, cx: &mut Context<Self>) {
        self.diff_height_saved = self.diff_height;
        self.sidebar_width_saved = self.sidebar.width();
        self.inspector_width_saved = self.inspector.width();
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let layout = RepositoryPaneLayout {
            explorer_width: self.sidebar.width().round() as u32,
            inspector_width: self.inspector.width().round() as u32,
            diff_height: self.diff_height.round() as u32,
            diff_closed: self.diff_pane.is_closed(),
            ..Default::default()
        };
        WriteQueue::spawn(
            &self.diff_pane_save,
            layout,
            copy::PANE_LAYOUT_SAVE_FAILED,
            self.messages.clone(),
            move |layout| runtime.set_pane_layout(path.clone(), layout),
            cx,
        );
    }

    pub(super) fn close_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.diff_focus.contains_focused(window, cx) {
            let focus = if self.subview == super::RepositorySubview::History
                && self.shown_stash.is_none()
                && (self.shows_working_column() || self.history_scopes.detail.is_some())
            {
                &self.files_focus
            } else {
                &self.root_focus
            };
            window.focus(focus, cx);
        }
        self.drag = None;
        self.set_diff_closed(true, cx);
    }

    pub(super) fn open_diff(&mut self, cx: &mut Context<Self>) {
        self.set_diff_closed(false, cx);
    }

    fn set_diff_closed(&mut self, closed: bool, cx: &mut Context<Self>) {
        self.diff_pane_touched = true;
        if !self.diff_pane.set_closed(closed) {
            return;
        }
        self.dismiss_dependency_card();
        self.persist_pane_layout(cx);
        cx.notify();
    }
}
