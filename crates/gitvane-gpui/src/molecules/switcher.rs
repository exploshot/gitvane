use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, FocusHandle, FontWeight, MouseDownEvent, Role, SharedString,
    Stateful, Window, div, px, rgb,
};

use crate::atoms::{
    ActionHandler, ClickHandler, FocusWire, IconName, IconSize, TooltipExt, action_press, control,
    control_chrome, count_badge, focus_ring, icon_sized, muted_text, named, pressable,
    section_title, toolbar_tab,
};
use crate::element_ids::{SWITCHER_EMPTY_SELECTOR, SWITCHER_ROWS_ID, SWITCHER_TITLE_SELECTOR};
use crate::molecules::{DropdownAlign, dropdown_host, menu_list, muted_row, tab_track};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

pub struct Segment {
    pub id: SharedString,
    pub label: SharedString,
    pub active: bool,
    pub focus: Option<FocusHandle>,
    pub on_click: Option<ClickHandler>,
}

pub struct Switcher {
    pub id: SharedString,
    pub glyph: Option<IconName>,
    pub label: Option<SharedString>,
    pub tooltip: SharedString,
    pub accent: bool,
    pub badge: Option<usize>,
}

pub struct SwitcherChoice {
    pub id: SharedString,
    pub leading: Option<AnyElement>,
    pub title: SharedString,
    pub detail: Option<SharedString>,
    pub tooltip: SharedString,
    pub meta: Option<SharedString>,
    pub highlighted: bool,
    pub on_click: ClickHandler,
}

pub struct SwitcherPanel {
    pub title: Option<&'static str>,
    pub search: Option<AnyElement>,
    pub rows: Vec<AnyElement>,
    pub highlighted: Option<usize>,
    pub empty: &'static str,
    pub footer: Vec<AnyElement>,
}

pub fn focus_segment(
    (ring, cx): FocusWire<'_>,
    id: SharedString,
    label: impl Into<SharedString>,
    active: bool,
    on_click: Option<ClickHandler>,
) -> Segment {
    Segment { focus: Some(ring.handle(&id, cx)), id, label: label.into(), active, on_click }
}

fn segment(segment: Segment) -> AnyElement {
    let Segment { id, label, active, focus, on_click } = segment;
    let selector = id.clone();
    let enabled = on_click.is_some();
    let tab = control_chrome(
        named(
            pressable(
                toolbar_tab(div().debug_selector(move || selector.to_string()), active)
                    .child(label.clone()),
                id,
                on_click,
            ),
            Role::Button,
            label,
        ),
        enabled && !active,
    );
    match focus {
        Some(focus) => focus_ring(tab, &focus).into_any_element(),
        None => tab.into_any_element(),
    }
}

pub fn segmented_control(segments: Vec<Segment>) -> Div {
    tab_track(segments.into_iter().map(segment).collect()).flex_wrap().max_w_full()
}

pub fn choice_segments<T: Copy + PartialEq, A: Clone + 'static>(
    choices: impl IntoIterator<Item = T>,
    current: T,
    id: fn(usize) -> SharedString,
    label: fn(T) -> &'static str,
    action: fn(T) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    segmented_control(
        choices
            .into_iter()
            .enumerate()
            .map(|(index, choice)| Segment {
                id: id(index),
                label: label(choice).into(),
                active: choice == current,
                focus: None,
                on_click: action_press(on_action, action(choice)),
            })
            .collect(),
    )
}

pub fn switcher_button(
    switcher: Switcher,
    focus: &FocusHandle,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let palette = theme::palette();
    let Switcher { id, glyph, label, tooltip, accent, badge } = switcher;
    let enabled = on_click.is_some();
    let selector = id.clone();
    let name = match &label {
        Some(label) => label.clone(),
        None => tooltip.clone(),
    };
    let color = if accent { palette.teal } else { palette.text };
    let button = control_chrome(
        named(
            pressable(
                layout::inline(px(theme::SPACE_4_PX))
                    .h(px(theme::sized(theme::CENTRE_TAB_HEIGHT_PX)))
                    .px(px(theme::SPACE_8_PX))
                    .rounded(px(theme::RADIUS_SM_PX))
                    .overflow_hidden()
                    .text_size(px(theme::sized(theme::TYPE_ROW_PRIMARY_PX)))
                    .text_color(rgb(color))
                    .when(!accent, |item| item.font_weight(FontWeight::SEMIBOLD))
                    .children(glyph.map(|glyph| icon_sized(glyph, IconSize::Branch, color)))
                    .children(label.map(|label| {
                        div()
                            .min_w_0()
                            .max_w(px(theme::SWITCHER_LABEL_MAX_WIDTH_PX))
                            .truncate()
                            .child(label)
                    }))
                    .children(badge.map(|count| count_badge(count.to_string())))
                    .child(icon_sized(IconName::ChevronDown, IconSize::Chip, palette.text_muted)),
                id,
                on_click,
            ),
            Role::Button,
            name,
        ),
        enabled,
    )
    .debug_selector(move || selector.to_string())
    .hint(tooltip);
    focus_ring(button, focus)
}

pub fn switcher_item_id(trigger_id: &SharedString, index: usize) -> SharedString {
    SharedString::from(format!("{trigger_id}-item-{index}"))
}

pub fn choice_row(choice: SwitcherChoice) -> AnyElement {
    let palette = theme::palette();
    let SwitcherChoice { id, leading, title, detail, tooltip, meta, highlighted, on_click } =
        choice;
    let selector = id.clone();
    let name = title.clone();
    let row = control(
        layout::inline(layout::NORMAL)
            .debug_selector(move || selector.to_string())
            .px_3()
            .py_1()
            .type_primary()
            .text_color(rgb(palette.text))
            .when(highlighted, |row| row.bg(palette.accent_bg.rgba()))
            .children(leading)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(title))
                    .children(detail.map(|detail| {
                        div()
                            .truncate()
                            .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                            .text_color(rgb(palette.text_muted))
                            .child(detail)
                    })),
            )
            .children(meta.map(muted_text)),
        id,
        Role::Button,
        name,
        Some(on_click),
    );
    row.hint(tooltip).into_any_element()
}

pub fn switcher_panel(panel: SwitcherPanel) -> AnyElement {
    let SwitcherPanel { title, search, rows, highlighted, empty, footer } = panel;
    let body = if rows.is_empty() {
        vec![
            div()
                .debug_selector(|| SWITCHER_EMPTY_SELECTOR.to_owned())
                .child(muted_row(empty).px_3().py_1())
                .into_any_element(),
        ]
    } else {
        rows
    };
    v_flex()
        .p(px(theme::MENU_PADDING_PX))
        .children(title.map(|title| {
            div()
                .debug_selector(|| SWITCHER_TITLE_SELECTOR.to_owned())
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(rgb(theme::palette().border))
                .child(section_title(title))
        }))
        .children(search.map(|field| div().px_2().py_1().child(field)))
        .child(menu_list(SWITCHER_ROWS_ID, body, highlighted))
        .children((!footer.is_empty()).then(|| {
            v_flex()
                .mt_1()
                .pt_1()
                .border_t_1()
                .border_color(rgb(theme::palette().border))
                .children(footer)
        }))
        .into_any_element()
}

pub fn switcher_dropdown(
    id: impl Into<ElementId>,
    trigger: Stateful<Div>,
    panel: Option<SwitcherPanel>,
    align: DropdownAlign,
    width_px: f32,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    dropdown_host(id, trigger, panel.map(switcher_panel), width_px, align, on_dismiss)
}
