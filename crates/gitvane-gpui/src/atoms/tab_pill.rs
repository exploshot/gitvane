use gpui::prelude::*;
use gpui::rgb;

use crate::theme;

pub fn tab_pill<E: Styled>(element: E, selected: bool) -> E {
    element
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(if selected { theme::TEXT_MUTED } else { theme::BORDER }))
        .bg(rgb(if selected { theme::SURFACE_RAISED } else { theme::SURFACE }))
}
