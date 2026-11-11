use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, FocusHandle, FontWeight, MouseDownEvent, SharedString, Stateful, Window,
    div, px, rgb,
};

use crate::atoms::{
    ClickHandler, IconName, IconSize, compact_tab, control_chrome, focus_ring, icon_sized,
    pressable, text_tooltip,
};
use crate::element_ids::segment_selected_selector;
use crate::molecules::{DropdownAlign, dropdown_host, menu_row, muted_row, tab_track};
use crate::theme;

pub struct Segment {
    pub id: SharedString,
    pub label: &'static str,
    pub active: bool,
    pub enabled: bool,
    pub focus: FocusHandle,
    pub on_click: ClickHandler,
}

pub struct Switcher {
    pub id: SharedString,
    pub glyph: Option<IconName>,
    pub label: Option<SharedString>,
    pub tooltip: SharedString,
    pub accent: bool,
    pub enabled: bool,
}

pub struct SwitcherChoice {
    pub label: SharedString,
    pub current: bool,
    pub on_click: ClickHandler,
}

pub struct SwitcherPanel {
    pub choices: Vec<SwitcherChoice>,
    pub empty: &'static str,
}

fn segment(segment: Segment) -> AnyElement {
    let Segment { id, label, active, enabled, focus, on_click } = segment;
    let selector = id.clone();
    let marker = segment_selected_selector(&id);
    let tab = control_chrome(
        pressable(
            compact_tab(div().debug_selector(move || selector.to_string()), active)
                .child(label)
                .children(
                    active
                        .then(|| div().absolute().size_0().debug_selector(move || marker.clone())),
                ),
            id,
            enabled,
            on_click,
        ),
        enabled && !active,
    );
    focus_ring(tab, &focus).into_any_element()
}

pub fn segmented_control(segments: Vec<Segment>) -> Div {
    tab_track(segments.into_iter().map(segment).collect())
}

pub fn switcher_button(
    switcher: Switcher,
    focus: &FocusHandle,
    on_click: ClickHandler,
) -> Stateful<Div> {
    let palette = theme::palette();
    let Switcher { id, glyph, label, tooltip, accent, enabled } = switcher;
    let selector = id.clone();
    let color = if accent { palette.teal } else { palette.text };
    let button = control_chrome(
        pressable(
            div()
                .flex()
                .items_center()
                .gap(px(theme::CONTROL_BUTTON_GAP_PX))
                .h(px(theme::CENTRE_TAB_HEIGHT_PX))
                .px(px(theme::CONTROL_BUTTON_PADDING_X_PX))
                .rounded(px(theme::CONTROL_BUTTON_RADIUS_PX))
                .text_sm()
                .text_color(rgb(color))
                .when(!accent, |item| item.font_weight(FontWeight::SEMIBOLD))
                .children(glyph.map(|glyph| icon_sized(glyph, IconSize::Branch, color)))
                .children(label.map(|label| {
                    div().max_w(px(theme::SWITCHER_LABEL_MAX_WIDTH_PX)).truncate().child(label)
                }))
                .child(icon_sized(IconName::ChevronDown, IconSize::Chip, palette.text_muted)),
            id,
            enabled,
            on_click,
        ),
        enabled,
    )
    .debug_selector(move || selector.to_string())
    .tooltip(text_tooltip(tooltip));
    focus_ring(button, focus)
}

fn choice_row(trigger_id: &SharedString, index: usize, choice: SwitcherChoice) -> Div {
    let id = switcher_item_id(trigger_id, index);
    let SwitcherChoice { label, current, on_click } = choice;
    div()
        .flex()
        .items_center()
        .justify_between()
        .debug_selector({
            let id = id.clone();
            move || id.to_string()
        })
        .child(div().flex_1().child(menu_row(id, label, true, false, on_click)))
        .children(
            current.then(|| {
                icon_sized(IconName::Check, IconSize::Tiny, theme::palette().accent).mr_2()
            }),
        )
}

pub fn switcher_item_id(trigger_id: &SharedString, index: usize) -> SharedString {
    SharedString::from(format!("{trigger_id}-item-{index}"))
}

fn panel_element(trigger_id: &SharedString, panel: SwitcherPanel) -> AnyElement {
    let SwitcherPanel { choices, empty } = panel;
    let body = if choices.is_empty() {
        vec![muted_row(empty).px_3().py_1()]
    } else {
        choices
            .into_iter()
            .enumerate()
            .map(|(index, choice)| choice_row(trigger_id, index, choice))
            .collect()
    };
    div().flex().flex_col().p(px(theme::MENU_PADDING_PX)).children(body).into_any_element()
}

pub fn switcher_dropdown(
    trigger_id: &SharedString,
    trigger: Stateful<Div>,
    panel: Option<SwitcherPanel>,
    align: DropdownAlign,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    dropdown_host(
        trigger,
        panel.map(|panel| panel_element(trigger_id, panel)),
        theme::TOOLBAR_MENU_WIDTH_PX,
        align,
        on_dismiss,
    )
}
