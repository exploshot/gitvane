use gpui::prelude::*;
use gpui::{App, ElementId, Entity, SharedString, Window, div, px, relative, rgb};
use gpui_base::slider::SliderState;
use gpui_base::{Slider, SliderIndicator, SliderThumb, SliderTrack};

use crate::theme;

pub fn slider_state(
    key: impl Into<ElementId>,
    start: f32,
    max: f32,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SliderState> {
    window.use_keyed_state(key, cx, |_, _| {
        SliderState::new().min(0.0).max(max).step(1.0).default_value(start)
    })
}

pub fn slider_percent(state: &Entity<SliderState>, cx: &App) -> f32 {
    state.read(cx).value().end()
}

pub fn percent_slider(
    state: &Entity<SliderState>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Slider {
    let palette = theme::palette();
    let percentage = state.read(cx).percentage();
    let thumb = SliderThumb::new(state)
        .absolute()
        .top(px(-(theme::SLIDER_THUMB_PX - theme::SLIDER_TRACK_HEIGHT_PX) / 2.0))
        .left(relative(percentage.end))
        .ml(px(-theme::SLIDER_THUMB_PX / 2.0))
        .size(px(theme::SLIDER_THUMB_PX))
        .rounded_full()
        .bg(rgb(palette.accent));
    let fill = div()
        .absolute()
        .h_full()
        .left(relative(percentage.start))
        .right(relative(1.0 - percentage.end))
        .bg(rgb(palette.accent));
    let indicator = SliderIndicator::new(state)
        .relative()
        .w_full()
        .h(px(theme::SLIDER_TRACK_HEIGHT_PX))
        .rounded_full()
        .bg(rgb(palette.border))
        .child(fill)
        .child(thumb);
    Slider::new(state).accessibility_label(label).flex().items_center().w_full().child(
        SliderTrack::new(state)
            .flex()
            .items_center()
            .w_full()
            .h(px(theme::SLIDER_HIT_HEIGHT_PX))
            .child(indicator),
    )
}
