use crate::molecules::content_layout as layout;
use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, Keystroke, ScrollHandle, SharedString, Window, div, px, rems,
    rgb,
};

use super::explained_title::{explained_heading, noted_title};
use super::menu_row::{menu_highlight, menu_row};
use super::popover::{DropdownAlign, PanelWidth, dropdown_host, open_on_arrows};
use crate::atoms::{
    ActionHandler, BadgeTone, IconName, IconSize, TextInput, action_click, badge, chevron_action,
    press, press_if, reveal_row, scrolled_rows, section_title, virtual_list,
};
use crate::copy::About;
use crate::element_ids::{KEY_ENTER, KEY_SPACE, choice_id, select_trigger_selector};
use crate::model::{HighlightStep, MenuHighlight};
use crate::theme::{self, ThemeStyle};
use gpui_base::{h_flex, v_flex};

const LIST_FOCUS_SUFFIX: &str = "list-focus";
const LIST_CURSOR_SUFFIX: &str = "list-cursor";

pub struct RowHeading {
    pub label: SharedString,
    pub about: &'static About,
    pub name: Option<AnyElement>,
    pub badges: Vec<AnyElement>,
    pub leading: Option<AnyElement>,
    pub note: Option<SharedString>,
}

impl RowHeading {
    pub fn new(label: impl Into<SharedString>, about: &'static About) -> Self {
        Self {
            label: label.into(),
            about,
            name: None,
            badges: Vec::new(),
            leading: None,
            note: None,
        }
    }
}

pub fn settings_row_frame(
    selector: String,
    heading: RowHeading,
    details: impl IntoIterator<Item = AnyElement>,
    controls: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let name = match heading.name {
        Some(name) => name,
        None => section_title(heading.label.clone()).into_any_element(),
    };
    let title = noted_title(name, &selector, heading.label, heading.about, heading.note)
        .children(heading.badges);
    let details: Vec<AnyElement> = details.into_iter().collect();
    let detailed = !details.is_empty();
    let column = v_flex().flex_1().gap_1().min_w_0().child(title).children(details);
    let text = layout::inline(layout::LOOSE).min_w_0().children(heading.leading).child(column);
    h_flex()
        .debug_selector(move || selector.clone())
        .flex_wrap()
        .justify_between()
        .gap_x_4()
        .gap_y_2()
        .py_3()
        .min_h(rems(theme::SETTINGS_ROW_MIN_HEIGHT_REMS))
        .child(
            v_flex()
                .flex_grow(theme::SETTINGS_ROW_DETAIL_GROW)
                .when(detailed, |column| column.flex_basis(px(theme::SETTINGS_ROW_DETAIL_BASIS_PX)))
                .min_w_0()
                .child(text),
        )
        .child(layout::inline(layout::LOOSE).ml_auto().children(controls))
}

pub fn settings_select_row<A: Clone + 'static>(
    selector: &'static str,
    heading: RowHeading,
    select: (SharedString, SelectState, Vec<(SharedString, A)>),
    set_open: impl Fn(bool) -> A,
    details: impl IntoIterator<Item = AnyElement>,
    on_action: &ActionHandler<A>,
) -> Div {
    let (value, state, choices) = select;
    let control =
        select_control(selector, value, state, set_open, choices, DropdownAlign::End, on_action)
            .w(px(theme::SETTINGS_CONTROL_WIDTH_PX));
    settings_row_frame(selector.to_owned(), heading, details, [control.into_any_element()])
}

pub struct SettingRowMeta {
    pub label: SharedString,
    pub about: &'static About,
    pub tag: Option<Caption>,
    pub modified: bool,
    pub stacked: bool,
}

pub fn setting_row_frame(
    selector: String,
    meta: SettingRowMeta,
    control: AnyElement,
    reset: Option<AnyElement>,
) -> Div {
    let tag = meta.tag.map(|tag| badge(tag, BadgeTone::Neutral).into_any_element());
    let heading =
        RowHeading { badges: tag.into_iter().collect(), ..RowHeading::new(meta.label, meta.about) };
    let control = div().when(meta.stacked, |wide| wide.flex_1().min_w_0()).child(control);
    let column = layout::inline(layout::NORMAL).child(control).children(reset);
    let mut details: Vec<AnyElement> = Vec::new();
    let mut controls = Vec::new();
    if meta.stacked {
        details.push(column.w_full().min_w_0().justify_start().into_any_element());
    } else {
        controls.push(column.flex_shrink_0().into_any_element());
    }
    settings_row_frame(selector, heading, details, controls).when(meta.modified, |row| {
        row.ml(px(-theme::SPACE_8_PX))
            .pl(px(theme::SPACE_6_PX))
            .border_l_2()
            .border_color(rgb(theme::palette().accent))
    })
}

pub fn label_actions_row(
    selector: SharedString,
    label: impl Into<SharedString>,
    about: &'static About,
    actions: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let heading = RowHeading::new(label, about);
    settings_row_frame(selector.to_string(), heading, None, actions)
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
        let id = ElementId::from(self.selector);
        let list = window
            .use_keyed_state((id.clone(), LIST_FOCUS_SUFFIX), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let cursor =
            window.use_keyed_state((id, LIST_CURSOR_SUFFIX), cx, |_, _| MenuHighlight::default());
        let enabled = vec![true; total];
        let index = cursor.update(cx, |cursor, _| {
            cursor.seed(&enabled);
            cursor.index()
        });
        let highlighted = index.filter(|_| list.is_focused(window));
        let actions: Vec<A> = self.choices.iter().map(|(_, action)| action.clone()).collect();
        let on_key = Rc::clone(&self.on_action);
        let labels: Vec<SharedString> =
            self.choices.iter().map(|(label, _)| label.clone()).collect();
        let (scroll, focused) = (handle.clone(), list.clone());
        let rows = self
            .choices
            .into_iter()
            .enumerate()
            .skip(visible.start)
            .take(visible.len())
            .map(|(index, (text, action))| {
                let row = menu_row(
                    choice_id(self.selector, index),
                    text,
                    false,
                    press(action_click(&self.on_action, action)),
                );
                menu_highlight(row, highlighted == Some(index)).into_any_element()
            })
            .collect();
        let list_view = virtual_list(
            self.selector,
            &handle,
            total,
            visible,
            theme::GRAPH_MENU_ROW_HEIGHT_PX,
            rows,
        )
        .h(px(
            (total as f32 * theme::GRAPH_MENU_ROW_HEIGHT_PX).min(theme::GRAPH_MENU_MAX_HEIGHT_PX)
        ));
        div()
            .track_focus(&list)
            .on_key_down(move |event, window, cx| {
                let pressed = event.keystroke.key.as_str();
                let step = HighlightStep::from_key(pressed);
                let typed = typed_letter(&event.keystroke);
                if step.is_some() || typed.is_some() {
                    let landed = cursor.update(cx, |cursor, cx| {
                        step.iter().for_each(|step| cursor.step(*step, &enabled));
                        typed.iter().for_each(|typed| {
                            cursor.jump(*typed, &labels);
                        });
                        cx.notify();
                        cursor.index()
                    });
                    landed.iter().for_each(|index| {
                        reveal_row(&scroll, *index, theme::GRAPH_MENU_ROW_HEIGHT_PX)
                    });
                    cx.stop_propagation();
                } else if matches!(pressed, KEY_ENTER | KEY_SPACE) && focused.is_focused(window) {
                    let index = cursor.read(cx).index();
                    if let Some(action) = index.and_then(|index| actions.get(index)) {
                        on_key(action.clone(), cx);
                    }
                }
            })
            .child(list_view)
    }
}

fn typed_letter(keystroke: &Keystroke) -> Option<char> {
    let held = keystroke.modifiers;
    if held.control || held.platform || held.alt {
        return None;
    }
    keystroke.key_char.as_ref()?.chars().next().filter(|typed| typed.is_alphanumeric())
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
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    state: SelectState,
    set_open: impl Fn(bool) -> A,
    choices: Vec<(impl Into<SharedString>, A)>,
    on_action: &ActionHandler<A>,
) -> Div {
    let control =
        select_control(selector, value, state, set_open, choices, DropdownAlign::Start, on_action)
            .w_full();
    labeled_input(label, control).debug_selector(move || selector.to_owned())
}

pub fn select_control<A: Clone + 'static>(
    selector: &'static str,
    value: impl Into<SharedString>,
    state: SelectState,
    set_open: impl Fn(bool) -> A,
    choices: Vec<(impl Into<SharedString>, A)>,
    align: DropdownAlign,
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
    .justify_between()
    .px_2()
    .py_1()
    .radius_md()
    .border_1()
    .border_color(rgb(theme::palette().control_border))
    .debug_selector(move || trigger_selector);
    let opener = action_click(on_action, set_open(true));
    let trigger = trigger.when(enabled, |trigger| open_on_arrows(trigger, open, opener));
    dropdown_host(selector, trigger, panel, PanelWidth::Trigger, align, move |_, _, cx| {
        dismiss(close.clone(), cx)
    })
}

pub fn explained_select_row<A: Clone + 'static>(
    selector: &'static str,
    heading: RowHeading,
    value: impl Into<SharedString>,
    state: SelectState,
    set_open: impl Fn(bool) -> A,
    choices: Vec<(impl Into<SharedString>, A)>,
    on_action: &ActionHandler<A>,
) -> Div {
    let control =
        select_control(selector, value, state, set_open, choices, DropdownAlign::Start, on_action)
            .w_full();
    layout::column(layout::COMPACT)
        .child(explained_heading(selector, heading.label, heading.about))
        .child(control)
        .debug_selector(move || selector.to_owned())
}

pub fn field_row(id: SharedString, label: impl Into<SharedString>, input: TextInput) -> Div {
    let selector = id.to_string();
    div()
        .debug_selector(move || selector)
        .min_w_0()
        .child(layout::column(layout::COMPACT).child(section_title(label)).child(input))
}

pub fn labeled_input(label: impl Into<SharedString>, input: impl IntoElement) -> Div {
    layout::column(layout::COMPACT).child(section_title(label)).child(input)
}
