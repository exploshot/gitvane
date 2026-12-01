use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, Role, SharedString, div, px, rgb};

use super::switcher::{SwitcherChoice, SwitcherPanel, choice_row, switcher_dropdown};
use crate::atoms::{
    ActionHandler, IconName, IconSize, action_click, control_chrome, count_badge, icon_sized,
    named, pressable,
};
use crate::molecules::DropdownAlign;
use crate::theme;

pub struct FacetOptionItem<A> {
    pub id: SharedString,
    pub label: SharedString,
    pub leading: Option<AnyElement>,
    pub selected: bool,
    pub count: Option<usize>,
    pub on_click: A,
}

pub struct FacetDropdown<A> {
    pub id: SharedString,
    pub label: SharedString,
    pub title: &'static str,
    pub badge: Option<usize>,
    pub open: bool,
    pub filter: Option<AnyElement>,
    pub options: Vec<FacetOptionItem<A>>,
    pub empty: &'static str,
    pub open_action: A,
    pub close_action: A,
}

fn check_slot(selected: bool) -> Div {
    div().flex_none().w(px(IconSize::Chip.px())).children(
        selected.then(|| icon_sized(IconName::Check, IconSize::Chip, theme::palette().accent)),
    )
}

fn option_row<A: Clone + 'static>(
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
        highlighted: selected,
        on_click: Box::new(action_click(on_action, on_click)),
    })
}

pub fn facet_dropdown<A: Clone + 'static>(
    facet: FacetDropdown<A>,
    on_action: &ActionHandler<A>,
) -> Div {
    let FacetDropdown {
        id,
        label,
        title,
        badge,
        open,
        filter,
        options,
        empty,
        open_action,
        close_action,
    } = facet;
    let palette = theme::palette();
    let toggle = if open { close_action.clone() } else { open_action };
    let trigger = control_chrome(
        named(
            pressable(
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::CONTROL_BUTTON_GAP_PX))
                    .h(px(theme::CENTRE_TAB_HEIGHT_PX))
                    .px(px(theme::CONTROL_BUTTON_PADDING_X_PX))
                    .rounded(px(theme::CONTROL_BUTTON_RADIUS_PX))
                    .text_size(px(theme::TOOLBAR_TEXT_PX))
                    .text_color(rgb(palette.text))
                    .child(label.clone())
                    .children(badge.map(|count| count_badge(count.to_string())))
                    .child(icon_sized(IconName::ChevronDown, IconSize::Chip, palette.text_muted)),
                id.clone(),
                true,
                action_click(on_action, toggle),
            ),
            Role::Button,
            label,
        ),
        true,
    );
    let panel = open.then(|| SwitcherPanel {
        title,
        search: filter,
        rows: options.into_iter().map(|item| option_row(item, on_action)).collect(),
        empty,
        footer: Vec::new(),
    });
    let dismiss = Rc::clone(on_action);
    switcher_dropdown(
        id,
        trigger,
        panel,
        DropdownAlign::Start,
        theme::MENU_WIDTH_PX,
        move |_, _, cx| dismiss(close_action.clone(), cx),
    )
}
