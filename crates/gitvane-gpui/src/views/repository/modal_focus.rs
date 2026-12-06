use gpui::{App, FocusHandle, ScrollHandle, Window, point, px};

pub(super) struct ModalFocus {
    pub(super) focus: FocusHandle,
    pub(super) scroll: ScrollHandle,
    focus_pending: bool,
}

impl ModalFocus {
    pub(super) fn new(cx: &mut App) -> Self {
        Self { focus: cx.focus_handle(), scroll: ScrollHandle::new(), focus_pending: false }
    }

    pub(super) fn rewind(&self) {
        self.scroll.set_offset(point(px(0.0), px(0.0)));
    }

    pub(super) fn open(&mut self) {
        self.rewind();
        self.focus_pending = true;
    }

    pub(super) fn take_focus(&mut self, window: &mut Window, cx: &mut App) {
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus, cx);
        }
    }
}
