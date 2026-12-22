use gpui::prelude::*;
use std::rc::Rc;

use gpui::{App, ElementId, Entity, SharedString, Window, div, px, relative, rgb};
use gpui_base::slider::{SliderEvent, SliderState};
use gpui_base::{Slider, SliderIndicator, SliderThumb, SliderTrack};

use crate::theme;

#[derive(Clone, Copy)]
pub struct SliderRange {
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

pub type SliderChange = Rc<dyn Fn(f32, &mut App)>;

pub fn slider_state(
    key: impl Into<ElementId>,
    range: SliderRange,
    start: f32,
    on_change: Option<SliderChange>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SliderState> {
    keyed_slider(key, range, start, on_change, false, window, cx)
}

pub fn released_slider_state(
    key: impl Into<ElementId>,
    range: SliderRange,
    start: f32,
    on_release: SliderChange,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SliderState> {
    keyed_slider(key, range, start, Some(on_release), true, window, cx)
}

fn keyed_slider(
    key: impl Into<ElementId>,
    range: SliderRange,
    start: f32,
    on_change: Option<SliderChange>,
    on_release: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SliderState> {
    window.use_keyed_state(key, cx, |_, cx| {
        if let Some(on_change) = on_change {
            cx.subscribe_self(move |_, event: &SliderEvent, cx| {
                let value = match event {
                    SliderEvent::Release(value) if on_release => value,
                    SliderEvent::Change(value) if !on_release => value,
                    SliderEvent::Release(_) | SliderEvent::Change(_) => return,
                };
                let steps = ((value.end() - range.min) / range.step).round();
                on_change((range.min + steps * range.step).clamp(range.min, range.max), cx);
            })
            .detach();
        }
        SliderState::new().max(range.max).min(range.min).step(range.step).default_value(start)
    })
}

pub fn slider_value(state: &Entity<SliderState>, cx: &App) -> f32 {
    state.read(cx).value().end()
}

pub fn sync_slider(state: &Entity<SliderState>, value: f32, window: &mut Window, cx: &mut App) {
    if slider_value(state, cx) != value {
        state.update(cx, |state, cx| state.set_value(value, window, cx));
    }
}

pub fn value_slider(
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
