use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, Div, FocusHandle, Pixels, Point, SharedString, Window, anchored, deferred,
    div, px,
};

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, SurfaceVariant, action_click, action_press, button,
    muted_text, secondary_button, section_title, surface, text_action,
};
use crate::copy;
use crate::element_ids::{
    CONTEXT_CONFIRMATION, CONTEXT_MENU_ID, CONTEXT_MENU_SCROLL_ID, CONTEXT_MENU_SELECTOR,
    CONTEXT_PROMPT_CANCEL_ID, CONTEXT_PROMPT_SELECTOR, CONTEXT_PROMPT_SUBMIT_ID, KEY_DOWN, KEY_END,
    KEY_ENTER, KEY_ESCAPE, KEY_HOME, KEY_UP, context_item_id, context_mainline_id,
};
use crate::model::{
    ConsequenceView, ContextAction, ContextCommand, ContextItem, ContextMenu, ContextTarget,
    HighlightStep, ManagementConfirmation, Picker,
};
use crate::molecules::{FocusTrap, menu_highlight, menu_row, menu_separator, reason_menu_row};
use crate::organisms::{consequence_confirmation, modal_frame};
use crate::shortcuts::{CancelDialog, DIALOG_CONTEXT};
use crate::theme;
use gpui_base::v_flex;

pub type ContextHandler = ActionHandler<ContextAction>;

pub struct ContextHost {
    menu: ContextMenu,
    position: Point<Pixels>,
    pub focus: FocusHandle,
    pub focus_pending: bool,
}

impl ContextHost {
    pub fn new(focus: FocusHandle) -> Self {
        Self {
            menu: ContextMenu::default(),
            position: Point::default(),
            focus,
            focus_pending: false,
        }
    }

    pub fn show(&mut self, target: ContextTarget, position: Point<Pixels>) {
        self.menu.open(target);
        self.position = position;
        self.focus_pending = true;
    }

    pub fn take_focus_pending(&mut self) -> bool {
        std::mem::take(&mut self.focus_pending)
    }
}

impl Deref for ContextHost {
    type Target = ContextMenu;

    fn deref(&self) -> &ContextMenu {
        &self.menu
    }
}

impl DerefMut for ContextHost {
    fn deref_mut(&mut self) -> &mut ContextMenu {
        &mut self.menu
    }
}

struct PickerEntry {
    id: SharedString,
    label: SharedString,
    danger: bool,
    action: ContextAction,
}

fn picker_entries(picker: Picker) -> (&'static str, Vec<PickerEntry>) {
    match picker {
        Picker::Mainline(parents) => (
            copy::MAINLINE_HEADING,
            (1u32..)
                .zip(parents)
                .map(|(number, label)| PickerEntry {
                    id: context_mainline_id(number),
                    label: SharedString::from(label.clone()),
                    danger: false,
                    action: ContextAction::ChooseMainline(number),
                })
                .collect(),
        ),
        Picker::ResetMode(modes) => (
            copy::RESET_MODE_HEADING,
            modes
                .iter()
                .map(|command| PickerEntry {
                    id: context_item_id(command.slug()),
                    label: SharedString::from(command.mode_label()),
                    danger: command.danger(),
                    action: ContextAction::Activate(*command),
                })
                .collect(),
        ),
    }
}

type MenuItems = [(ContextItem, Option<SharedString>)];

fn highlighted_action(host: &ContextHost, items: &MenuItems) -> Option<ContextAction> {
    let index = host.highlight()?;
    match host.picker() {
        Some(picker) => picker_entries(picker).1.get(index).map(|entry| entry.action),
        None => items
            .get(index)
            .map(|(item, _)| item)
            .filter(|item| item.enabled)
            .map(|item| ContextAction::Activate(item.command)),
    }
}

fn key_action(key: &str, enter: Option<ContextAction>) -> Option<ContextAction> {
    match key {
        KEY_DOWN => Some(ContextAction::Move(HighlightStep::Next)),
        KEY_UP => Some(ContextAction::Move(HighlightStep::Previous)),
        KEY_HOME => Some(ContextAction::Move(HighlightStep::First)),
        KEY_END => Some(ContextAction::Move(HighlightStep::Last)),
        KEY_ENTER => enter,
        KEY_ESCAPE => Some(ContextAction::Dismiss),
        _ => None,
    }
}

fn rows(host: &ContextHost, items: &MenuItems, on_action: &ContextHandler) -> Div {
    v_flex().children(items.iter().enumerate().flat_map(|(index, (item, shortcut))| {
        let separator = item.separated.then(menu_separator);
        let row = reason_menu_row(
            context_item_id(item.command.slug()),
            SharedString::from(item.label()),
            item.reason.map(SharedString::from),
            item.checked.then(|| SharedString::from(copy::MENU_CHECK_MARK)).or(shortcut.clone()),
            item.command.danger(),
            action_click(on_action, ContextAction::Activate(item.command)),
        );
        let row = menu_highlight(row, host.highlight() == Some(index));
        separator.into_iter().map(IntoElement::into_any_element).chain([row.into_any_element()])
    }))
}

fn picker_rows(picker: Picker, highlight: Option<usize>, on_action: &ContextHandler) -> Div {
    let (heading, entries) = picker_entries(picker);
    v_flex().child(section_title(heading)).children(entries.into_iter().enumerate().map(
        |(index, entry)| {
            menu_highlight(
                menu_row(
                    entry.id,
                    entry.label,
                    entry.danger,
                    action_press(on_action, entry.action),
                ),
                highlight == Some(index),
            )
        },
    ))
}

fn prompt(field: AnyElement, on_action: &ContextHandler) -> Div {
    layout::column(layout::NORMAL)
        .debug_selector(|| CONTEXT_PROMPT_SELECTOR.to_owned())
        .p_2()
        .child(field)
        .child(
            layout::row(layout::LOOSE)
                .child(secondary_button(
                    CONTEXT_PROMPT_SUBMIT_ID,
                    copy::PROMPT_SUBMIT,
                    action_click(on_action, ContextAction::Submit),
                ))
                .child(text_action(
                    CONTEXT_PROMPT_CANCEL_ID,
                    copy::CANCEL,
                    action_press(on_action, ContextAction::Cancel),
                )),
        )
}

pub fn context_menu(
    host: &ContextHost,
    items: &MenuItems,
    window: &Window,
    prompt_field: Option<AnyElement>,
    on_action: &ContextHandler,
) -> AnyElement {
    let dismiss = Rc::clone(on_action);
    let navigable = prompt_field.is_none();
    let enter = highlighted_action(host, items);
    let keyed = Rc::clone(on_action);
    let body = match (prompt_field, host.picker()) {
        (Some(field), _) => prompt(field, on_action),
        (None, Some(picker)) => picker_rows(picker, host.highlight(), on_action),
        (None, None) => rows(host, items, on_action),
    };
    deferred(
        anchored().position(host.position).anchor(Anchor::TopLeft).switch_vertically().child(
            surface(SurfaceVariant::Menu)
                .id(CONTEXT_MENU_ID)
                .debug_selector(|| CONTEXT_MENU_SELECTOR.to_owned())
                .occlude()
                .w(px(theme::CONTEXT_MENU_WIDTH_PX))
                .on_mouse_down_out(move |_, _, cx| dismiss(ContextAction::Dismiss, cx))
                .when(navigable, |menu| {
                    menu.trap_focus(&host.focus).on_key_down(move |event, _, cx| {
                        if let Some(action) = key_action(&event.keystroke.key, enter) {
                            keyed(action, cx);
                            cx.stop_propagation();
                        }
                    })
                })
                .child(
                    div()
                        .max_h(window.viewport_size().height - px(theme::SPACE_12_PX * 2.0))
                        .scroll_y_fit(CONTEXT_MENU_SCROLL_ID)
                        .child(body),
                ),
        ),
    )
    .with_priority(1)
    .into_any_element()
}

fn revert_action(on_action: &ContextHandler) -> gpui::Stateful<Div> {
    button(
        ButtonKind::Primary,
        crate::element_ids::CONTEXT_REVERT_INSTEAD_ID,
        copy::MENU_REVERT,
        action_press(on_action, ContextAction::Activate(ContextCommand::Revert)),
    )
}

pub fn reword_modal(
    title: &'static str,
    field: AnyElement,
    consequence: &ConsequenceView,
    reserve_warning: bool,
    on_action: &ContextHandler,
) -> AnyElement {
    let panel = surface(SurfaceVariant::Menu).gap_2().child(section_title(title));
    let panel = if reserve_warning {
        panel
            .child(super::discard_confirmation::warning_slot(
                CONTEXT_PROMPT_SELECTOR,
                consequence.lines.iter().cloned().map(|line| muted_text(line).into_any_element()),
            ))
            .child(
                div()
                    .h(px(theme::BUTTON_H_PX))
                    .children(consequence.prefer_revert.then(|| revert_action(on_action))),
            )
    } else {
        panel
    };
    deferred(modal_frame(panel.child(prompt(field, on_action)))).with_priority(1).into_any_element()
}

pub fn confirmation_modal(
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    reserve_warning: bool,
    focus: &FocusHandle,
    on_action: &ContextHandler,
) -> AnyElement {
    let confirm = Rc::clone(on_action);
    let cancel = Rc::clone(on_action);
    let escape = Rc::clone(on_action);
    let prefer_revert = consequence.prefer_revert;
    let action = if prefer_revert {
        ContextAction::Activate(ContextCommand::Revert)
    } else {
        ContextAction::Confirm
    };
    let text = ManagementConfirmation {
        confirm: if prefer_revert { copy::MENU_REVERT } else { text.confirm },
        ..text.clone()
    };
    let panel = consequence_confirmation(
        CONTEXT_CONFIRMATION,
        &text,
        consequence,
        reserve_warning,
        Box::new(move |_, _, cx| confirm(action, cx)),
        Box::new(move |_, _, cx| cancel(ContextAction::Cancel, cx)),
    );
    let frame = if prefer_revert {
        div()
            .child(div().h(px(theme::BUTTON_H_PX)).child(secondary_button(
                crate::element_ids::CONTEXT_REWRITE_ANYWAY_ID,
                copy::REWRITE_ANYWAY,
                action_click(on_action, ContextAction::Confirm),
            )))
            .child(panel)
    } else {
        div().child(panel)
    };
    deferred(
        modal_frame(frame)
            .trap_focus(focus)
            .key_context(DIALOG_CONTEXT)
            .on_action(move |_: &CancelDialog, _, cx| escape(ContextAction::Dismiss, cx)),
    )
    .with_priority(1)
    .into_any_element()
}
