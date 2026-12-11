use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px};

use super::switcher::{SwitcherChoice, choice_row};
use crate::atoms::{ActionHandler, IconName, IconSize, action_click, icon_sized};
use crate::theme;

pub struct FacetOptionItem<A> {
    pub id: SharedString,
    pub label: SharedString,
    pub leading: Option<AnyElement>,
    pub selected: bool,
    pub count: Option<usize>,
    pub on_click: A,
}

fn check_slot(selected: bool) -> Div {
    div().flex_none().w(px(IconSize::Chip.px())).children(
        selected.then(|| icon_sized(IconName::Check, IconSize::Chip, theme::palette().accent)),
    )
}

pub fn facet_option_row<A: Clone + 'static>(
    item: FacetOptionItem<A>,
    on_action: &ActionHandler<A>,
) -> AnyElement {
    let FacetOptionItem { id, label, leading, selected, count, on_click } = item;
    choice_row(SwitcherChoice {
        id,
        leading: Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(check_slot(selected))
                .children(leading)
                .into_any_element(),
        ),
        tooltip: label.clone(),
        title: label,
        detail: None,
        meta: count.map(|count| SharedString::from(count.to_string())),
        highlighted: false,
        on_click: Box::new(action_click(on_action, on_click)),
    })
}
