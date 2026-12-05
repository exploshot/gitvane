use gpui::{AsyncApp, Context, Pixels, Point, WeakEntity};

use super::operations::push_note;
use super::{RepositoryView, WriteQueue};
use crate::copy;
use crate::model::{
    ARRANGEABLE_SECTIONS, ContextTarget, RefSectionKind, SidebarEdit, SidebarLayout,
};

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
                Ok(saved) => {
                    let edits = view.sidebar_layout_pending.take().unwrap_or_default();
                    let edited = !edits.is_empty();
                    if let Some(saved) = saved {
                        view.sidebar_layout = SidebarLayout::restore(&saved);
                        for edit in edits {
                            view.sidebar_layout.apply(edit);
                        }
                    }
                    if !view.sync_present_sections(cx) && edited {
                        view.sidebar_layout_changed(cx);
                    } else {
                        cx.notify();
                    }
                }
                Err(error) => {
                    view.sidebar_layout_pending = None;
                    push_note(
                        &messages,
                        copy::SIDEBAR_LAYOUT_LOAD_FAILED,
                        Some(error.to_string()),
                        cx,
                    )
                }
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
        self.edit_sidebar_layout(SidebarEdit::Move { dragged, target }, cx);
    }

    pub(super) fn toggle_section_visibility(
        &mut self,
        kind: RefSectionKind,
        cx: &mut Context<Self>,
    ) {
        self.sync_present_sections(cx);
        self.edit_sidebar_layout(SidebarEdit::Toggle(kind), cx);
    }

    fn edit_sidebar_layout(&mut self, edit: SidebarEdit, cx: &mut Context<Self>) {
        if self.sidebar_layout.apply(edit) {
            if let Some(pending) = &mut self.sidebar_layout_pending {
                pending.push(edit);
            }
            self.sidebar_layout_changed(cx);
        }
    }

    pub(super) fn open_sections_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.sync_present_sections(cx);
        let target = ContextTarget::Sections(self.sidebar_layout.clone());
        self.open_context_menu(Ok(target), position, cx);
    }

    pub(super) fn sync_present_sections(&mut self, cx: &mut Context<Self>) -> bool {
        let has_saved_views = self.saved_views.iter().any(|view| !view.rejected);
        let present = ARRANGEABLE_SECTIONS
            .iter()
            .filter(|kind| **kind != RefSectionKind::PullRequests || has_saved_views)
            .copied()
            .collect();
        let unhid = self.sidebar_layout.present(present);
        if unhid {
            self.sidebar_layout_changed(cx);
        }
        unhid
    }

    fn sidebar_layout_changed(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_layout_pending.is_some() {
            cx.notify();
            return;
        }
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
