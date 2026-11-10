use gpui::prelude::*;
use gpui::rgb;

use crate::theme;

pub fn tab_pill<E: Styled>(element: E, selected: bool) -> E {
    element
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(if selected {
            theme::palette().text_muted
        } else {
            theme::palette().border
        }))
        .bg(rgb(if selected { theme::palette().surface_raised } else { theme::palette().surface }))
}
