use gpui::prelude::*;
use gpui::{
    AnimationExt, AnyElement, App, Div, ElementId, IntoElement, SpringAnimation, SpringConfig,
    Window,
};

use crate::theme;

pub fn reveal_spring<E: IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    revealed: bool,
    apply: impl FnOnce(E, f32) -> E + 'static,
) -> AnyElement {
    let target = if revealed { 1.0_f32 } else { 0.0 };
    let config = SpringConfig::new(
        theme::REVEAL_SPRING_STIFFNESS,
        theme::REVEAL_SPRING_DAMPING,
        theme::REVEAL_SPRING_MASS,
    );
    element.with_spring(id, SpringAnimation::new(config).to(target), apply).into_any_element()
}

#[derive(IntoElement)]
pub struct HoverReveal {
    id: ElementId,
    element: Div,
    group: &'static str,
    revealed: bool,
}

impl RenderOnce for HoverReveal {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, element, group, revealed } = self;
        let focus = window.use_keyed_state(id, cx, |_, cx| cx.focus_handle()).read(cx).clone();
        let revealed = revealed || focus.contains_focused(window, cx);
        element
            .track_focus(&focus)
            .opacity(theme::REVEAL_HIDDEN_OPACITY)
            .group_hover(group, |shown| shown.opacity(theme::REVEAL_VISIBLE_OPACITY))
            .when(revealed, |shown| shown.opacity(theme::REVEAL_VISIBLE_OPACITY))
    }
}

pub fn hover_reveal(
    id: impl Into<ElementId>,
    element: Div,
    group: &'static str,
    revealed: bool,
) -> HoverReveal {
    HoverReveal { id: id.into(), element, group, revealed }
}
