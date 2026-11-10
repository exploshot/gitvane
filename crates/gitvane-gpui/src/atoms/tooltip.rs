use gpui::prelude::*;
use gpui::{AnyView, App, SharedString, Window, div, rgb};

use crate::theme;

struct TextTooltip(SharedString);

impl Render for TextTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::palette().border))
            .bg(rgb(theme::palette().surface_raised))
            .text_xs()
            .child(self.0.clone())
    }
}

pub fn text_tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| TextTooltip(text.clone())).into()
}
