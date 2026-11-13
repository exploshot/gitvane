use std::rc::Rc;

use gpui::{AsyncApp, Context, WeakEntity, Window};

use super::RepositoryView;
use crate::copy;
use crate::model::CentreTab;
use crate::theme;

#[derive(Clone, Copy)]
pub(super) struct DiffPaneWrite {
    height: u32,
    closed: bool,
}

#[derive(Clone, Copy, Default)]
pub(super) struct DiffPaneSave {
    saving: bool,
    queued: Option<DiffPaneWrite>,
}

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
        self.diff_height_saved = self.diff_height;
        let write =
            DiffPaneWrite { height: self.diff_height.round() as u32, closed: self.diff_closed };
        let state = self.diff_pane_save.get();
        if state.saving {
            self.diff_pane_save.set(DiffPaneSave { queued: Some(write), ..state });
            return;
        }
        self.diff_pane_save.set(DiffPaneSave { saving: true, queued: None });
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let messages = self.messages.clone();
        let save = Rc::clone(&self.diff_pane_save);
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut write = write;
            loop {
                let outcome = runtime.set_diff_pane(path.clone(), write.height, write.closed).await;
                if let Err(error) = outcome {
                    messages.update(cx, |messages, cx| {
                        messages.push(copy::PANE_LAYOUT_SAVE_FAILED, Some(error.to_string()), cx)
                    });
                }
                match save.get().queued {
                    Some(next) => {
                        save.set(DiffPaneSave { saving: true, queued: None });
                        write = next;
                    }
                    None => {
                        save.set(DiffPaneSave::default());
                        return;
                    }
                }
            }
        })
        .detach();
    }

    pub(super) fn close_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.centre_tab {
            CentreTab::Changes => &self.working_focus,
            CentreTab::Commits => &self.rows_focus,
        };
        window.focus(target, cx);
        self.diff_focused = false;
        self.drag = None;
        self.set_diff_closed(true, cx);
    }

    pub(super) fn open_diff(&mut self, cx: &mut Context<Self>) {
        self.set_diff_closed(false, cx);
    }

    fn set_diff_closed(&mut self, closed: bool, cx: &mut Context<Self>) {
        self.diff_pane_touched = true;
        if self.diff_closed == closed {
            return;
        }
        self.diff_closed = closed;
        self.dismiss_dependency_card();
        self.persist_diff_pane(cx);
        cx.notify();
    }
}
