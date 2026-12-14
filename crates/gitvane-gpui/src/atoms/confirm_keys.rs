use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ElementId, Keystroke, SharedString, Window, div};

use crate::copy;
use crate::element_ids::{KEY_ENTER, KEY_ESCAPE};
use crate::shortcuts::{Chord, Platform};

pub type KeyAction = Rc<dyn Fn(&mut Window, &mut App)>;

fn primary_chord() -> Chord {
    Chord { primary: true, alt: false, shift: false, key: SharedString::new_static(KEY_ENTER) }
}

pub fn confirm_label(label: &'static str) -> SharedString {
    [label, &primary_chord().label(Platform::current())].join(copy::CONFIRM_HINT_SEPARATOR).into()
}

pub fn is_confirm_chord(keystroke: &Keystroke) -> bool {
    Chord::from_keystroke(keystroke, Platform::current())
        .is_ok_and(|chord| chord == primary_chord())
}

fn is_plain_enter(keystroke: &Keystroke) -> bool {
    Chord::from_keystroke(keystroke, Platform::current())
        .is_ok_and(|chord| chord == Chord { primary: false, ..primary_chord() })
}

#[derive(IntoElement)]
pub struct ConfirmKeys {
    id: &'static str,
    confirm: Option<KeyAction>,
    cancel: KeyAction,
}

impl ConfirmKeys {
    pub fn new(id: &'static str, confirm: Option<KeyAction>, cancel: KeyAction) -> Self {
        Self { id, confirm, cancel }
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
        let Self { confirm, cancel, .. } = self;
        div().track_focus(&handle).on_key_down(move |event, window, cx| {
            let keystroke = &event.keystroke;
            if keystroke.key == KEY_ESCAPE {
                cancel(window, cx);
            } else if let Some(confirm) = &confirm
                && (is_confirm_chord(keystroke) || is_plain_enter(keystroke))
            {
                confirm(window, cx);
            } else {
                return;
            }
            cx.stop_propagation();
        })
    }
}
