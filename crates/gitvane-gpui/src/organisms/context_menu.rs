use gpui::prelude::*;
use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, Div, FocusHandle, Pixels, Point, SharedString, anchored, deferred, div, px,
};

use crate::atoms::{
    ActionHandler, SurfaceVariant, action_button, action_click, section_title, surface, text_action,
};
use crate::copy;
use crate::element_ids::{
    CONTEXT_CONFIRMATION, CONTEXT_MENU_ID, CONTEXT_MENU_SELECTOR, CONTEXT_PROMPT_CANCEL_ID,
    CONTEXT_PROMPT_SELECTOR, CONTEXT_PROMPT_SUBMIT_ID, KEY_DOWN, KEY_END, KEY_ENTER, KEY_ESCAPE,
    KEY_HOME, KEY_UP, context_item_id, context_mainline_id,
};
use crate::model::{ContextAction, ContextItem, HighlightStep, ManagementConfirmation};
use crate::molecules::{menu_highlight, menu_row, menu_separator, reason_menu_row};
use crate::organisms::{discard_confirmation, modal_frame};
use crate::theme;

pub type ContextHandler = ActionHandler<ContextAction>;

pub struct ContextMenuView<'a> {
    pub items: &'a [(ContextItem, Option<SharedString>)],
    pub mainlines: Option<&'a [String]>,
    pub position: Point<Pixels>,
    pub highlight: Option<usize>,
    pub focus: &'a FocusHandle,
}

fn highlighted_action(props: &ContextMenuView) -> Option<ContextAction> {
    let index = props.highlight?;
    match props.mainlines {
        Some(parents) => (1u32..)
            .zip(parents)
            .nth(index)
            .map(|(number, _)| ContextAction::ChooseMainline(number)),
        None => props
            .items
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

fn rows(props: &ContextMenuView, on_action: &ContextHandler) -> Div {
    div().flex().flex_col().children(props.items.iter().enumerate().flat_map(
        |(index, (item, shortcut))| {
            let separator = item.separated.then(menu_separator);
            let row = reason_menu_row(
                context_item_id(item.command.slug()),
                SharedString::from(item.command.label()),
                item.reason.map(SharedString::from),
                shortcut.clone(),
                item.command.danger(),
                action_click(on_action, ContextAction::Activate(item.command)),
            );
            let row = menu_highlight(row, props.highlight == Some(index));
            separator.into_iter().map(IntoElement::into_any_element).chain([row.into_any_element()])
        },
    ))
}

fn mainline_rows(parents: &[String], highlight: Option<usize>, on_action: &ContextHandler) -> Div {
    div().flex().flex_col().child(section_title(copy::MAINLINE_HEADING)).children(
        (1u32..).zip(parents.iter().enumerate()).map(|(number, (index, label))| {
            menu_highlight(
                menu_row(
                    context_mainline_id(number),
                    SharedString::from(label.clone()),
                    true,
                    false,
                    action_click(on_action, ContextAction::ChooseMainline(number)),
                ),
                highlight == Some(index),
            )
        }),
    )
}

fn prompt(field: AnyElement, on_action: &ContextHandler) -> Div {
    div()
        .debug_selector(|| CONTEXT_PROMPT_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .child(field)
        .child(
            div()
                .flex()
                .gap_3()
                .child(action_button(
                    CONTEXT_PROMPT_SUBMIT_ID,
                    copy::PROMPT_SUBMIT,
                    true,
                    action_click(on_action, ContextAction::Submit),
                ))
                .child(text_action(
                    CONTEXT_PROMPT_CANCEL_ID,
                    copy::PROMPT_CANCEL,
                    true,
                    action_click(on_action, ContextAction::Cancel),
                )),
        )
}

pub fn context_menu(
    props: &ContextMenuView,
    prompt_field: Option<AnyElement>,
    on_action: &ContextHandler,
) -> AnyElement {
    let dismiss = Rc::clone(on_action);
    let navigable = prompt_field.is_none();
    let enter = highlighted_action(props);
    let keyed = Rc::clone(on_action);
    let body = match (prompt_field, props.mainlines) {
        (Some(field), _) => prompt(field, on_action),
        (None, Some(parents)) => mainline_rows(parents, props.highlight, on_action),
        (None, None) => rows(props, on_action),
    };
    deferred(
        anchored().position(props.position).anchor(Anchor::TopLeft).snap_to_window().child(
            surface(SurfaceVariant::Menu)
                .id(CONTEXT_MENU_ID)
                .debug_selector(|| CONTEXT_MENU_SELECTOR.to_owned())
                .occlude()
                .w(px(theme::CONTEXT_MENU_WIDTH_PX))
                .on_mouse_down_out(move |_, _, cx| dismiss(ContextAction::Dismiss, cx))
                .when(navigable, |menu| {
                    menu.track_focus(props.focus).on_key_down(move |event, _, cx| {
                        if let Some(action) = key_action(&event.keystroke.key, enter) {
                            keyed(action, cx);
                            cx.stop_propagation();
                        }
                    })
                })
                .child(body),
        ),
    )
    .with_priority(1)
    .into_any_element()
}

pub fn reword_modal(
    title: &'static str,
    field: AnyElement,
    on_action: &ContextHandler,
) -> AnyElement {
    deferred(modal_frame(
        surface(SurfaceVariant::Menu)
            .gap_2()
            .child(section_title(title))
            .child(prompt(field, on_action)),
    ))
    .with_priority(1)
    .into_any_element()
}

pub fn confirmation_modal(
    text: &ManagementConfirmation,
    focus: &FocusHandle,
    on_action: &ContextHandler,
) -> AnyElement {
    let confirm = Rc::clone(on_action);
    let cancel = Rc::clone(on_action);
    let escape = Rc::clone(on_action);
    let panel = discard_confirmation(
        CONTEXT_CONFIRMATION,
        text.title,
        &text.subject,
        text.warning,
        text.confirm,
        Box::new(move |_, _, cx| confirm(ContextAction::Confirm, cx)),
        Box::new(move |_, _, cx| cancel(ContextAction::Cancel, cx)),
    );
    deferred(modal_frame(panel).track_focus(focus).on_key_down(move |event, _, cx| {
        if event.keystroke.key == KEY_ESCAPE {
            escape(ContextAction::Dismiss, cx);
        }
    }))
    .with_priority(1)
    .into_any_element()
}
