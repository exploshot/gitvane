use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ElementId, FocusHandle, Window, div, px};

use crate::shortcuts::{
    CONFIRM_DIALOG_ID, CancelDialog, ConfirmDialog, DIALOG_CONTEXT, ShortcutRegistry,
};
use crate::theme;

pub type KeyAction = Rc<dyn Fn(&mut Window, &mut App)>;
type ConfirmationPanel = Box<dyn FnOnce(&FocusHandle) -> AnyElement>;

#[derive(IntoElement)]
pub struct ConfirmHint;

impl RenderOnce for ConfirmHint {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let chord = cx
            .try_global::<ShortcutRegistry>()
            .and_then(|registry| registry.chord_label(CONFIRM_DIALOG_ID));
        div()
            .ml(px(theme::SPACE_8_PX))
            .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
            .children(chord)
    }
}

#[derive(IntoElement)]
pub struct ConfirmKeys {
    id: &'static str,
    confirm: Option<KeyAction>,
    cancel: KeyAction,
    panel: ConfirmationPanel,
}

impl ConfirmKeys {
    pub fn new(
        id: &'static str,
        confirm: Option<KeyAction>,
        cancel: KeyAction,
        panel: impl FnOnce(&FocusHandle) -> AnyElement + 'static,
    ) -> Self {
        Self { id, confirm, cancel, panel: Box::new(panel) }
    }
}

impl RenderOnce for ConfirmKeys {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = window
            .use_keyed_state(ElementId::Name(self.id.into()), cx, |window, cx| {
                let handle = cx.focus_handle().tab_stop(true);
                window.focus(&handle, cx);
                handle
            })
            .read(cx)
            .clone();
        let Self { id, confirm, cancel, panel } = self;
        div()
            .id(id)
            .focusable()
            .key_context(DIALOG_CONTEXT)
            .on_action(move |_: &CancelDialog, window, cx| cancel(window, cx))
            .when_some(confirm, |keys, confirm| {
                keys.on_action(move |_: &ConfirmDialog, window, cx| confirm(window, cx))
            })
            .child(panel(&handle))
    }
}
