use gpui::{App, FocusHandle, ScrollHandle, Window, point, px};

pub(crate) struct ModalFocus {
    pub(crate) focus: FocusHandle,
    pub(crate) scroll: ScrollHandle,
    focus_pending: bool,
}

impl ModalFocus {
    pub(crate) fn new(cx: &mut App) -> Self {
        Self { focus: cx.focus_handle(), scroll: ScrollHandle::new(), focus_pending: false }
    }

    pub(crate) fn rewind(&self) {
        self.scroll.set_offset(point(px(0.0), px(0.0)));
    }

    pub(crate) fn open(&mut self) {
        self.rewind();
        self.focus_pending = true;
    }

    pub(crate) fn take_focus(&mut self, window: &mut Window, cx: &mut App) {
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus, cx);
        }
    }
}
