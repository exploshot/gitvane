use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, ScrollHandle, SharedString, Window, div, px, rgb,
};

use super::menu_row::menu_row;
use super::popover::{DropdownAlign, dropdown_host, open_on_arrows};
use crate::atoms::{
    ActionHandler, BadgeTone, IconName, IconSize, TextInput, action_click, badge, chevron_action,
    muted_text, press, press_if, scrolled_rows, section_title, tab_reachable, virtual_list,
};
use crate::element_ids::{choice_id, select_trigger_selector};
use crate::theme;
use gpui_base::v_flex;

pub fn settings_row_frame(
    selector: String,
    details: impl IntoIterator<Item = AnyElement>,
    controls: impl IntoIterator<Item = AnyElement>,
) -> Div {
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_4()
        .gap_y_2()
        .py_3()
        .child(
            v_flex()
                .flex_grow(theme::SETTINGS_ROW_DETAIL_GROW)
                .flex_basis(px(theme::SETTINGS_ROW_DETAIL_BASIS_PX))
                .gap_1()
                .min_w_0()
                .children(details),
        )
        .child(layout::inline(layout::LOOSE).children(controls))
}

pub fn compact_toggle_row(
    selector: String,
    label: SharedString,
    help: SharedString,
    control: AnyElement,
) -> Div {
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .justify_between()
        .gap_x_4()
        .py_2()
        .child(v_flex().min_w_0().gap_1().child(section_title(label)).child(muted_text(help)))
        .child(control)
}

pub struct SettingRowMeta {
    pub label: SharedString,
    pub help: SharedString,
    pub tag: Option<&'static str>,
    pub modified: bool,
    pub stacked: bool,
}

pub fn setting_row_frame(
    selector: String,
    meta: SettingRowMeta,
    control: AnyElement,
    reset: Option<AnyElement>,
) -> Div {
    let title = layout::inline(layout::NORMAL)
        .child(section_title(meta.label))
        .children(meta.tag.map(|tag| badge(tag, BadgeTone::Neutral)));
    let column = layout::inline(layout::NORMAL).child(control).children(reset);
    let mut details = vec![title.into_any_element(), muted_text(meta.help).into_any_element()];
    let mut controls = Vec::new();
    if meta.stacked {
        details.push(column.w_full().min_w_0().justify_start().into_any_element());
    } else {
        controls.push(
            column
                .flex_shrink_0()
                .justify_end()
                .min_w(px(theme::SETTINGS_CONTROL_WIDTH_PX))
                .into_any_element(),
        );
    }
    let bar: Hsla =
        if meta.modified { rgb(theme::palette().accent).into() } else { gpui::transparent_black() };
    settings_row_frame(selector, details, controls).border_l_2().border_color(bar).pl_3()
}

pub fn label_actions_row(
    label: impl Into<SharedString>,
    actions: impl IntoIterator<Item = AnyElement>,
) -> Div {
    layout::inline(layout::LOOSE)
        .justify_between()
        .child(section_title(label))
        .child(layout::inline(layout::LOOSE).children(actions))
}

#[derive(Clone, Copy)]
pub struct SelectState {
    pub open: bool,
    pub enabled: bool,
}

#[derive(IntoElement)]
struct SelectChoices<A: Clone + 'static> {
    selector: &'static str,
    choices: Vec<(SharedString, A)>,
    on_action: ActionHandler<A>,
}

impl<A: Clone + 'static> RenderOnce for SelectChoices<A> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = window
            .use_keyed_state(
                (ElementId::from(self.selector), crate::element_ids::SCROLL_FRAME_SUFFIX),
                cx,
                |_, _| ScrollHandle::new(),
            )
            .read(cx)
            .clone();
        let total = self.choices.len();
        let visible = scrolled_rows(&handle, total, theme::GRAPH_MENU_ROW_HEIGHT_PX);
        let rows = self
            .choices
            .into_iter()
            .enumerate()
            .skip(visible.start)
            .take(visible.len())
            .map(|(index, (text, action))| {
                tab_reachable(menu_row(
                    choice_id(self.selector, index),
                    text,
                    false,
                    press(action_click(&self.on_action, action)),
                ))
                .into_any_element()
            })
            .collect();
        virtual_list(self.selector, &handle, total, visible, theme::GRAPH_MENU_ROW_HEIGHT_PX, rows)
            .h(px((total as f32 * theme::GRAPH_MENU_ROW_HEIGHT_PX)
                .min(theme::GRAPH_MENU_MAX_HEIGHT_PX)))
    }
}

pub fn choice_list<A: Clone + 'static>(
    selector: &'static str,
    choices: Vec<(SharedString, A)>,
    on_action: &ActionHandler<A>,
) -> AnyElement {
    SelectChoices { selector, choices, on_action: Rc::clone(on_action) }.into_any_element()
}

pub fn select_row<A: Clone + 'static>(
    selector: &'static str,
    label: &'static str,
    value: impl Into<SharedString>,
    state: SelectState,
    set_open: impl Fn(bool) -> A,
    choices: Vec<(impl Into<SharedString>, A)>,
    on_action: &ActionHandler<A>,
) -> Div {
    settings_row_frame(
        selector.to_owned(),
        [section_title(label).into_any_element()],
        [select_control(selector, value, state, set_open, choices, on_action).into_any_element()],
    )
}

pub fn select_control<A: Clone + 'static>(
    selector: &'static str,
    value: impl Into<SharedString>,
    state: SelectState,
    set_open: impl Fn(bool) -> A,
    choices: Vec<(impl Into<SharedString>, A)>,
    on_action: &ActionHandler<A>,
) -> Div {
    let SelectState { open, enabled } = state;
    let panel = (open && enabled).then(|| {
        let choices = choices.into_iter().map(|(text, action)| (text.into(), action)).collect();
        choice_list(selector, choices, on_action)
    });
    let dismiss = Rc::clone(on_action);
    let close = set_open(false);
    let trigger_selector = select_trigger_selector(selector);
    let trigger = chevron_action(
        selector,
        value,
        (IconName::ChevronDown, IconSize::Chip, false),
        press_if(enabled, action_click(on_action, set_open(!open))),
    )
    .debug_selector(move || trigger_selector);
    let trigger = if enabled {
        let opener = Rc::clone(on_action);
        let opened = set_open(true);
        open_on_arrows(trigger, move |cx| opener(opened.clone(), cx))
    } else {
        trigger
    };
<<<<<<< HEAD
    settings_row_frame(
        selector.to_owned(),
        [section_title(label).into_any_element()],
        [dropdown_host(
            selector,
            trigger,
            panel,
            theme::SETTINGS_CONTROL_WIDTH_PX,
            DropdownAlign::Start,
            move |_, _, cx| dismiss(close.clone(), cx),
        )
        .w(px(theme::SETTINGS_CONTROL_WIDTH_PX))
        .into_any_element()],
||||||| 467836eb11
    settings_row_frame(
        selector.to_owned(),
        [section_title(label).into_any_element()],
        [dropdown_host(
            selector,
            trigger,
            panel,
            theme::MENU_WIDTH_PX,
            DropdownAlign::End,
            move |_, _, cx| dismiss(close.clone(), cx),
        )
        .w(px(theme::SETTINGS_CONTROL_WIDTH_PX))
        .into_any_element()],
=======
    dropdown_host(
        selector,
        trigger,
        panel,
        theme::MENU_WIDTH_PX,
        DropdownAlign::End,
        move |_, _, cx| dismiss(close.clone(), cx),
>>>>>>> feat/4373-dropdown
    )
    .w(px(theme::SETTINGS_CONTROL_WIDTH_PX))
}

pub fn field_row(id: SharedString, label: &'static str, input: TextInput) -> Div {
    let selector = id.to_string();
    div()
        .debug_selector(move || selector)
        .min_w_0()
        .child(layout::column(layout::COMPACT).child(section_title(label)).child(input))
}

pub fn labeled_input(label: &'static str, input: impl IntoElement) -> Div {
    layout::column(layout::COMPACT).child(section_title(label)).child(input)
}
