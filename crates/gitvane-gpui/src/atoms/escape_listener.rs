use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Canvas, KeyDownEvent, canvas};

use crate::element_ids::KEY_ESCAPE;

pub fn escape_listener(on_escape: Rc<dyn Fn(&mut App)>) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let on_escape = Rc::clone(&on_escape);
            window.on_key_event(move |event: &KeyDownEvent, phase, _, cx| {
                if phase.bubble() && event.keystroke.key == KEY_ESCAPE {
                    on_escape(cx);
                    cx.stop_propagation();
                }
            })
        },
    )
}
