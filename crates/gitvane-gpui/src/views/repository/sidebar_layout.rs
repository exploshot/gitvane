use gpui::{AsyncApp, Context, Pixels, Point, WeakEntity};

use super::operations::push_note;
use super::{RepositoryView, WriteQueue};
use crate::copy;
use crate::model::{ContextTarget, RefSectionKind, SidebarLayout};

impl RepositoryView {
    pub(super) fn restore_sidebar_layout(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.explorer_sections(self.path.clone());
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| match outcome {
                Ok(Some(saved)) => {
                    view.sidebar_layout = SidebarLayout::restore(&saved);
                    cx.notify();
                }
                Ok(None) => {}
                Err(error) => push_note(
                    &messages,
                    copy::SIDEBAR_LAYOUT_LOAD_FAILED,
                    Some(error.to_string()),
                    cx,
                ),
            });
        })
        .detach();
    }

    pub(super) fn move_section(
        &mut self,
        dragged: RefSectionKind,
        target: RefSectionKind,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_layout.move_to(dragged, target) {
            self.sidebar_layout_changed(cx);
        }
    }

    pub(super) fn toggle_section_visibility(
        &mut self,
        kind: RefSectionKind,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_layout.toggle(kind) {
            self.sidebar_layout_changed(cx);
        }
    }

    pub(super) fn open_sections_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let target = ContextTarget::Sections(self.sidebar_layout.clone());
        self.open_context_menu(Ok(target), position, cx);
    }

    fn sidebar_layout_changed(&mut self, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        WriteQueue::spawn(
            &self.sidebar_layout_save,
            self.sidebar_layout.clone(),
            copy::SIDEBAR_LAYOUT_SAVE_FAILED,
            self.messages.clone(),
            move |layout| runtime.set_explorer_sections(path.clone(), layout.edits()),
            cx,
        );
        cx.notify();
    }
}
