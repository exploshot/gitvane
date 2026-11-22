use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{ActionHandler, action_click, compact_tab, pressable};

pub struct Segment<A> {
    pub id: SharedString,
    pub label: SharedString,
    pub selected: bool,
    pub enabled: bool,
    pub action: A,
}

pub fn segmented_control<A: Clone + 'static>(
    segments: Vec<Segment<A>>,
    on_action: &ActionHandler<A>,
) -> Div {
    div().flex().items_center().gap_1().children(segments.into_iter().map(|segment| {
        compact_tab(
            pressable(
                div().child(segment.label),
                segment.id,
                segment.enabled,
                action_click(on_action, segment.action),
            ),
            segment.selected,
        )
    }))
}
