use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Div, ElementId, SharedString, Window, div, px, rgb};

use crate::atoms::{BadgeTone, TooltipExt, compact_tab, pressable};
use crate::copy;
use crate::element_ids::CENTRE_BAR_SELECTOR;
use crate::theme;
use gpui_base::v_flex;

pub struct CentreTabView {
    pub id: &'static str,
    pub label: &'static str,
    pub count: Option<usize>,
    pub tone: Option<BadgeTone>,
    pub selected: bool,
}

#[derive(Clone, Copy)]
enum CountStyle {
    Plain,
    Pill,
}

fn count_cell(count: usize, color: u32, style: CountStyle) -> Div {
    let cell = div().text_color(rgb(color)).child(SharedString::from(count.to_string()));
    match style {
        CountStyle::Plain => cell,
        CountStyle::Pill => cell
            .px(px(theme::COUNT_BADGE_PADDING_X_PX))
            .border_1()
            .border_color(rgb(theme::palette().border))
            .rounded(px(theme::COUNT_BADGE_RADIUS_PX))
            .font_family(theme::MONO_FONT_FAMILY)
            .text_size(px(theme::COUNT_BADGE_TEXT_PX)),
    }
}

fn tab_element(
    tab: &CentreTabView,
    style: CountStyle,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id: ElementId = tab.id.into();
    let hint = match tab.count {
        Some(count) => copy::group_count(tab.label, count),
        None => tab.label.to_owned(),
    };
    let selector = tab.id;
    let label = div().child(SharedString::from(tab.label));
    let count_color = match tab.tone {
        Some(tone) => tone.color(),
        None => theme::palette().text_muted,
    };
    let count = tab.count.map(|count| count_cell(count, count_color, style));
    pressable(
        compact_tab(div().debug_selector(move || selector.to_owned()), tab.selected)
            .child(label)
            .children(count),
        id,
        true,
        on_click,
    )
    .hint(hint)
}

pub fn centre_tab(
    tab: &CentreTabView,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    tab_element(tab, CountStyle::Plain, on_click)
}

pub fn centre_tab_pilled(
    tab: &CentreTabView,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    tab_element(tab, CountStyle::Pill, on_click)
}

pub fn tab_track(tabs: Vec<AnyElement>) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .flex_none()
        .gap(px(theme::CENTRE_TABS_PADDING_PX))
        .p(px(theme::CENTRE_TABS_PADDING_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .rounded(px(theme::CENTRE_TABS_RADIUS_PX))
        .bg(rgb(palette.background))
        .children(tabs)
}

pub fn centre_bar(tabs: Vec<AnyElement>, actions: Vec<AnyElement>) -> Div {
    let palette = theme::palette();
    div()
        .debug_selector(|| CENTRE_BAR_SELECTOR.to_owned())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(theme::CENTRE_BAR_GAP_PX))
        .flex_none()
        .p(px(theme::CENTRE_BAR_PADDING_PX))
        .border_b_1()
        .border_color(rgb(palette.border))
        .children((!tabs.is_empty()).then(|| tab_track(tabs)))
        .child(
            div()
                .flex()
                .items_center()
                .flex_1()
                .justify_end()
                .gap(px(theme::CENTRE_BAR_GAP_PX))
                .min_w_0()
                .children(actions),
        )
}

pub fn labelled_action(control: impl IntoElement, label: &'static str) -> Div {
    v_flex().flex_none().items_center().child(control).child(
        div()
            .text_size(px(theme::TYPE_CAPTION_PX))
            .text_color(rgb(theme::palette().text_muted))
            .child(label),
    )
}
