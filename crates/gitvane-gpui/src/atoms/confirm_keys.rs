use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ElementId, Window, div, px};

use crate::shortcuts::{
    CONFIRM_DIALOG_ID, CancelDialog, ConfirmDialog, DIALOG_CONTEXT, ShortcutRegistry,
};
use crate::theme;

pub type KeyAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ConfirmHint;

impl RenderOnce for ConfirmHint {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let chord = cx
            .try_global::<ShortcutRegistry>()
            .and_then(|registry| registry.chord_label(CONFIRM_DIALOG_ID));
        div().ml(px(theme::SPACE_8_PX)).text_size(px(theme::TYPE_CAPTION_PX)).children(chord)
    }
}

#[derive(IntoElement)]
pub struct ConfirmKeys {
    id: &'static str,
    confirm: Option<KeyAction>,
    cancel: KeyAction,
    panel: AnyElement,
}

impl ConfirmKeys {
    pub fn new(
        id: &'static str,
        confirm: Option<KeyAction>,
        cancel: KeyAction,
        panel: impl IntoElement,
    ) -> Self {
        Self { id, confirm, cancel, panel: panel.into_any_element() }
    }
}

impl RenderOnce for ConfirmKeys {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = window
            .use_keyed_state(ElementId::Name(self.id.into()), cx, |window, cx| {
                let handle = cx.focus_handle();
                window.focus(&handle, cx);
                handle
            })
            .read(cx)
            .clone();
        let Self { confirm, cancel, panel, .. } = self;
        div()
            .key_context(DIALOG_CONTEXT)
            .track_focus(&handle)
            .on_action(move |_: &CancelDialog, window, cx| cancel(window, cx))
            .when_some(confirm, |keys, confirm| {
                keys.on_action(move |_: &ConfirmDialog, window, cx| confirm(window, cx))
            })
            .child(panel)
    }
}
