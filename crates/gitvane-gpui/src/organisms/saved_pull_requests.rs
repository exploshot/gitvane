use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, muted_text, text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    PR_FILTER_APPLY_ID, PR_FILTER_CLEAR_ID, PR_FILTER_DRAFTS_ID, PR_FILTER_POPOVER_SELECTOR,
    PR_FILTER_SAVE_VIEW_ID, SAVED_ADD_CLAUSE_ID, SAVED_CLAUSE_FIELD_PART, SAVED_CLAUSE_NEGATE_PART,
    SAVED_CLAUSE_REMOVE_PART, SAVED_CLAUSE_VALUE_PART, SAVED_DELETE_CONFIRMATION,
    SAVED_EDITOR_CANCEL_ID, SAVED_EDITOR_SAVE_ID, SAVED_EDITOR_SELECTOR, SAVED_FILTER_NAME_ID,
    SAVED_MATCH_ALL_ID, SAVED_MATCH_ANY_ID, SAVED_MODE_BUILDER_ID, SAVED_MODE_RAW_ID,
    SAVED_NAMING_CANCEL_ID, SAVED_NAMING_SELECTOR, SAVED_NAMING_SUBMIT_ID, SAVED_PANEL_SELECTOR,
    SAVED_PREVIEW_ID, SAVED_RAW_ID, SAVED_VIEW_NAME_ID, saved_clause_id, saved_clause_option_id,
    saved_invalid_clause_id,
};
use crate::model::{
    Clause, ClauseField, InvalidClause, InvalidLabel, SavedAction, SavedField, SavedPullRequests,
    ViewEditor,
};
use crate::molecules::{
    DropdownAlign, FIELD_MIN_HEIGHT_PX, dropdown_host, labeled_input, menu_row, mode_pill,
};
use crate::organisms::discard_confirmation;
use crate::theme;

const RAW_MIN_HEIGHT_PX: f32 = 72.0;
const CLAUSE_MENU_WIDTH_PX: f32 = 220.0;
const INVALID_CLAUSE_PART: &str = "remove";
const INVALID_CLAUSE_REPAIR_PART: &str = "repair";
const INVALID_CLAUSE_VALUE_PART: &str = "value";
const FILTER_POPOVER_MIN_HEIGHT_PX: f32 = 420.0;

pub type SavedHandler = ActionHandler<SavedAction>;

fn tagged(button: Stateful<Div>, id: &str) -> Stateful<Div> {
    let selector = id.to_owned();
    button.debug_selector(move || selector)
}

fn link(
    id: impl Into<SharedString>,
    label: &'static str,
    enabled: bool,
    action: SavedAction,
    on_action: &SavedHandler,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    text_action(id, label, enabled, action_click(on_action, action))
}

type Pill = (&'static str, &'static str, bool, SavedAction);

fn pills(options: [Pill; 2], on_action: &SavedHandler) -> Div {
    div().flex().gap_2().children(options.into_iter().map(|(id, label, selected, action)| {
        tagged(mode_pill(id, label, selected, action_click(on_action, action)), id)
    }))
}

fn button_row(buttons: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div().flex().gap_2().children(buttons)
}

fn field(
    id: impl Into<SharedString>,
    label: &'static str,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    min_height_px: f32,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Div {
    let id: SharedString = id.into();
    let selector = id.to_string();
    labeled_input(id, label, text, placeholder, focused, min_height_px, on_click)
        .debug_selector(move || selector)
}

fn naming_prompt(text: &str, focused: bool, on_action: &SavedHandler) -> Div {
    div()
        .debug_selector(|| SAVED_NAMING_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .child(field(
            SAVED_FILTER_NAME_ID,
            copy::SAVED_NAME_LABEL,
            text,
            copy::SAVED_NAME_PLACEHOLDER,
            focused,
            FIELD_MIN_HEIGHT_PX,
            action_click(on_action, SavedAction::Focus(SavedField::FilterName)),
        ))
        .child(button_row([
            button(
                ButtonKind::Secondary,
                SAVED_NAMING_SUBMIT_ID,
                copy::SAVED_SAVE,
                true,
                action_click(on_action, SavedAction::SubmitNaming),
            ),
            button(
                ButtonKind::Secondary,
                SAVED_NAMING_CANCEL_ID,
                copy::SAVED_CANCEL,
                true,
                action_click(on_action, SavedAction::CancelNaming),
            ),
        ]))
}

fn clause_menu(index: usize, on_action: &SavedHandler) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .children(ClauseField::ORDERED.into_iter().map(|option| {
            let id = saved_clause_option_id(index, option.label());
            let selector = id.to_string();
            tagged(
                menu_row(
                    id,
                    option.label(),
                    true,
                    false,
                    action_click(on_action, SavedAction::PickField(index, option)),
                ),
                &selector,
            )
        }))
        .into_any_element()
}

fn clause_row(
    index: usize,
    clause: &Clause,
    editor: &ViewEditor,
    focused: bool,
    on_action: &SavedHandler,
) -> Div {
    let negate_id = saved_clause_id(index, SAVED_CLAUSE_NEGATE_PART);
    let value_id = saved_clause_id(index, SAVED_CLAUSE_VALUE_PART);
    let menu = (editor.menu == Some(index)).then(|| clause_menu(index, on_action));
    let dismiss = Rc::clone(on_action);
    let trigger = button(
        ButtonKind::Secondary,
        saved_clause_id(index, SAVED_CLAUSE_FIELD_PART),
        clause.field.label(),
        true,
        action_click(on_action, SavedAction::OpenMenu(index)),
    );
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(dropdown_host(
            trigger,
            menu,
            CLAUSE_MENU_WIDTH_PX,
            DropdownAlign::Start,
            move |_, _, cx| dismiss(SavedAction::CloseMenu, cx),
        ))
        .child(muted_text(copy::SAVED_NEGATE))
        .child(tagged(
            toggle(
                negate_id.clone(),
                clause.negated,
                true,
                action_click(on_action, SavedAction::ToggleNegated(index)),
            ),
            &negate_id,
        ))
        .child(
            div().flex_1().child(tagged(
                text_input(
                    value_id.clone(),
                    &clause.value,
                    clause.field.placeholder(),
                    focused,
                    FIELD_MIN_HEIGHT_PX,
                )
                .on_click(action_click(
                    on_action,
                    SavedAction::Focus(SavedField::ClauseValue(index)),
                )),
                &value_id,
            )),
        )
        .child(link(
            saved_clause_id(index, SAVED_CLAUSE_REMOVE_PART),
            copy::SAVED_REMOVE_CLAUSE,
            true,
            SavedAction::RemoveClause(index),
            on_action,
        ))
}

fn builder(saved: &SavedPullRequests, editor: &ViewEditor, on_action: &SavedHandler) -> Div {
    let combine = (editor.clauses.len() > 1).then(|| {
        pills(
            [
                (
                    SAVED_MATCH_ALL_ID,
                    copy::SAVED_MATCH_ALL,
                    !editor.any,
                    SavedAction::SetAny(false),
                ),
                (SAVED_MATCH_ANY_ID, copy::SAVED_MATCH_ANY, editor.any, SavedAction::SetAny(true)),
            ],
            on_action,
        )
    });
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(combine)
        .children(editor.clauses.iter().enumerate().map(|(index, clause)| {
            let focused = saved.focused() == Some(SavedField::ClauseValue(index));
            clause_row(index, clause, editor, focused, on_action)
        }))
        .child(link(
            SAVED_ADD_CLAUSE_ID,
            copy::SAVED_ADD_CLAUSE,
            true,
            SavedAction::AddClause,
            on_action,
        ))
}

fn invalid_clause_row(
    index: usize,
    clause: &InvalidClause,
    focused: bool,
    on_action: &SavedHandler,
) -> Div {
    let label = match &clause.label {
        InvalidLabel::Field(name) => name.as_str(),
        InvalidLabel::Unnamed => copy::SAVED_INVALID_CLAUSE,
    };
    let value_id = saved_invalid_clause_id(index, INVALID_CLAUSE_VALUE_PART);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().child(muted_text(label.to_owned())))
                .child(link(
                    saved_invalid_clause_id(index, INVALID_CLAUSE_REPAIR_PART),
                    copy::SAVED_REPAIR_INVALID,
                    true,
                    SavedAction::RepairInvalid(index),
                    on_action,
                ))
                .child(link(
                    saved_invalid_clause_id(index, INVALID_CLAUSE_PART),
                    copy::SAVED_REMOVE_INVALID,
                    true,
                    SavedAction::RemoveInvalid(index),
                    on_action,
                )),
        )
        .child(tagged(
            text_input(
                value_id.clone(),
                &clause.json,
                copy::SAVED_RAW_PLACEHOLDER,
                focused,
                FIELD_MIN_HEIGHT_PX,
            )
            .on_click(action_click(
                on_action,
                SavedAction::Focus(SavedField::InvalidClause(index)),
            )),
            &value_id,
        ))
}

fn view_editor(saved: &SavedPullRequests, editor: &ViewEditor, on_action: &SavedHandler) -> Div {
    let raw = editor.raw.as_deref();
    let query = match raw {
        Some(text) => div()
            .child(field(
                SAVED_RAW_ID,
                copy::SAVED_RAW_LABEL,
                text,
                copy::SAVED_RAW_PLACEHOLDER,
                saved.focused() == Some(SavedField::Raw),
                RAW_MIN_HEIGHT_PX,
                action_click(on_action, SavedAction::Focus(SavedField::Raw)),
            ))
            .child(muted_text(copy::SAVED_RAW_HELP)),
        None => builder(saved, editor, on_action),
    };
    let preview = editor
        .current_preview()
        .map(|found| muted_text(copy::saved_preview(found.matched, found.truncated)));
    div()
        .debug_selector(|| SAVED_EDITOR_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(field(
            SAVED_VIEW_NAME_ID,
            copy::SAVED_NAME_LABEL,
            &editor.name,
            copy::SAVED_NAME_PLACEHOLDER,
            saved.focused() == Some(SavedField::ViewName),
            FIELD_MIN_HEIGHT_PX,
            action_click(on_action, SavedAction::Focus(SavedField::ViewName)),
        ))
        .child(pills(
            [
                (
                    SAVED_MODE_BUILDER_ID,
                    copy::SAVED_MODE_BUILDER,
                    raw.is_none(),
                    SavedAction::SetRaw(false),
                ),
                (SAVED_MODE_RAW_ID, copy::SAVED_MODE_RAW, raw.is_some(), SavedAction::SetRaw(true)),
            ],
            on_action,
        ))
        .children(editor.invalid.iter().enumerate().map(|(index, clause)| {
            let focused = saved.focused() == Some(SavedField::InvalidClause(index));
            invalid_clause_row(index, clause, focused, on_action)
        }))
        .child(query)
        .children(preview)
        .child(button_row([
            button(
                ButtonKind::Secondary,
                SAVED_PREVIEW_ID,
                copy::SAVED_PREVIEW,
                true,
                action_click(on_action, SavedAction::Preview),
            ),
            button(
                ButtonKind::Secondary,
                SAVED_EDITOR_SAVE_ID,
                copy::SAVED_SAVE,
                editor.can_save(),
                action_click(on_action, SavedAction::SaveView),
            ),
            button(
                ButtonKind::Secondary,
                SAVED_EDITOR_CANCEL_ID,
                copy::SAVED_CANCEL,
                true,
                action_click(on_action, SavedAction::CancelEditor),
            ),
        ]))
}

pub fn filter_popover(
    saved: &SavedPullRequests,
    filtered: bool,
    on_action: &SavedHandler,
) -> Option<AnyElement> {
    saved.draft().map(|draft| {
        div()
            .debug_selector(|| PR_FILTER_POPOVER_SELECTOR.to_owned())
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .min_h(px(FILTER_POPOVER_MIN_HEIGHT_PX))
            .child(builder(saved, draft, on_action))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(tagged(
                        toggle(
                            PR_FILTER_DRAFTS_ID,
                            saved.draft_includes_drafts(),
                            true,
                            action_click(on_action, SavedAction::ToggleDrafts),
                        ),
                        PR_FILTER_DRAFTS_ID,
                    ))
                    .child(muted_text(copy::SAVED_INCLUDE_DRAFTS)),
            )
            .child(button_row([
                button(
                    ButtonKind::Secondary,
                    PR_FILTER_APPLY_ID,
                    copy::SAVED_APPLY,
                    true,
                    action_click(on_action, SavedAction::ApplyFilter),
                ),
                button(
                    ButtonKind::Secondary,
                    PR_FILTER_SAVE_VIEW_ID,
                    copy::PR_SAVE_AS_VIEW,
                    filtered,
                    action_click(on_action, SavedAction::SaveFilterAsView),
                ),
                button(
                    ButtonKind::Secondary,
                    PR_FILTER_CLEAR_ID,
                    copy::SAVED_CLEAR_FILTER,
                    filtered,
                    action_click(on_action, SavedAction::ClearFilter),
                ),
            ]))
            .into_any_element()
    })
}

pub fn saved_forms(saved: &SavedPullRequests, on_action: &SavedHandler) -> Option<Div> {
    let confirmation = saved.confirming().and_then(|(kind, id)| {
        saved.row_name(*kind, id).map(|subject| {
            discard_confirmation(
                SAVED_DELETE_CONFIRMATION,
                copy::SAVED_DELETE_TITLE,
                &subject,
                copy::SAVED_DELETE_WARNING,
                copy::SAVED_DELETE,
                Box::new(action_click(on_action, SavedAction::ConfirmDelete)),
                Box::new(action_click(on_action, SavedAction::CancelDelete)),
            )
        })
    });
    let naming = saved.naming().map(|text| {
        naming_prompt(text, saved.focused() == Some(SavedField::FilterName), on_action)
    });
    let editor = saved.editor().map(|editor| view_editor(saved, editor, on_action));
    (naming.is_some() || editor.is_some() || confirmation.is_some()).then(|| {
        div()
            .debug_selector(|| SAVED_PANEL_SELECTOR.to_owned())
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .children(naming)
            .children(editor)
            .children(confirmation)
    })
}
