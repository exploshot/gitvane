use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, SharedString, Stateful, div, px};

use crate::atoms::{
    ActionHandler, ButtonKind, TextInput, action_click, button, edit_action, muted_text, press,
    press_if, scroll_column, secondary_button, text_action, text_input, toggle,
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
    DropdownAlign, FocusTrap, dropdown_host, labeled_input, menu_row, mode_pill, open_on_arrows,
};
use crate::organisms::{
    ModalSections, ModalShell, NamePromptIds, discard_confirmation, modal_bar, modal_footer,
    modal_shell, name_prompt, scrim_modal,
};
use crate::theme;
use gpui_base::v_flex;

const CLAUSE_MENU_WIDTH_PX: f32 = 220.0;
const SAVED_NAMING_IDS: NamePromptIds = NamePromptIds {
    title: copy::SAVED_FILTER_TITLE,
    selector: SAVED_NAMING_SELECTOR,
    input: SAVED_FILTER_NAME_ID,
    submit: SAVED_NAMING_SUBMIT_ID,
    cancel: SAVED_NAMING_CANCEL_ID,
};
const INVALID_CLAUSE_PART: &str = "remove";
const INVALID_CLAUSE_REPAIR_PART: &str = "repair";
const INVALID_CLAUSE_VALUE_PART: &str = "value";
const FILTER_POPOVER_MIN_HEIGHT_PX: f32 = 420.0;

pub type SavedHandler = ActionHandler<SavedAction>;

fn tagged(button: Stateful<Div>, id: &str) -> Stateful<Div> {
    let selector = id.to_owned();
    button.debug_selector(move || selector)
}

fn tagged_input(input: TextInput, id: &str) -> Div {
    let selector = id.to_owned();
    div().w_full().debug_selector(move || selector).child(input)
}

fn link(
    id: impl Into<SharedString>,
    label: &'static str,
    enabled: bool,
    action: SavedAction,
    on_action: &SavedHandler,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    text_action(id, label, press_if(enabled, action_click(on_action, action)))
}

type Pill = (&'static str, &'static str, bool, SavedAction);

fn pills(options: [Pill; 2], on_action: &SavedHandler) -> Div {
    layout::row(layout::NORMAL).children(options.into_iter().map(
        |(id, label, selected, action)| {
            tagged(mode_pill(id, label, selected, action_click(on_action, action)), id)
        },
    ))
}

fn button_row(buttons: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    layout::row(layout::NORMAL).children(buttons)
}

fn field(
    id: &'static str,
    label: &'static str,
    field: SavedField,
    text: &str,
    placeholder: &'static str,
    on_action: &SavedHandler,
) -> Div {
    let input = text_input(
        id,
        text,
        placeholder,
        edit_action(on_action, move |text| SavedAction::Type(field, text)),
    );
    let input = input.autofocus(field == SavedField::ViewName);
    labeled_input(label, input).debug_selector(move || id.to_owned())
}

fn clause_menu(index: usize, on_action: &SavedHandler) -> AnyElement {
    v_flex()
        .children(ClauseField::ORDERED.into_iter().map(|option| {
            let id = saved_clause_option_id(index, option.label());
            let selector = id.to_string();
            tagged(
                menu_row(
                    id,
                    option.label(),
                    false,
                    press(action_click(on_action, SavedAction::PickField(index, option))),
                ),
                &selector,
            )
        }))
        .into_any_element()
}

fn clause_row(index: usize, clause: &Clause, editor: &ViewEditor, on_action: &SavedHandler) -> Div {
    let negate_id = saved_clause_id(index, SAVED_CLAUSE_NEGATE_PART);
    let value_id = saved_clause_id(index, SAVED_CLAUSE_VALUE_PART);
    let menu = (editor.menu == Some(index)).then(|| clause_menu(index, on_action));
    let dismiss = Rc::clone(on_action);
    let trigger = secondary_button(
        saved_clause_id(index, SAVED_CLAUSE_FIELD_PART),
        clause.field.label(),
        action_click(on_action, SavedAction::OpenMenu(index)),
    );
    let opener = action_click(on_action, SavedAction::OpenMenu(index));
    let trigger = open_on_arrows(trigger, menu.is_some(), opener);
    layout::inline(layout::NORMAL)
        .child(dropdown_host(
            saved_clause_id(index, SAVED_CLAUSE_FIELD_PART),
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
                press(action_click(on_action, SavedAction::ToggleNegated(index))),
            ),
            &negate_id,
        ))
        .child(div().flex_1().child(tagged_input(
            text_input(
                value_id.clone(),
                &clause.value,
                clause.field.placeholder(),
                edit_action(on_action, move |text| {
                    SavedAction::Type(SavedField::ClauseValue(index), text)
                }),
            ),
            &value_id,
        )))
        .child(link(
            saved_clause_id(index, SAVED_CLAUSE_REMOVE_PART),
            copy::SAVED_REMOVE_CLAUSE,
            true,
            SavedAction::RemoveClause(index),
            on_action,
        ))
}

fn builder(editor: &ViewEditor, on_action: &SavedHandler) -> Div {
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
    layout::column(layout::NORMAL)
        .children(combine)
        .children(
            editor
                .clauses
                .iter()
                .enumerate()
                .map(|(index, clause)| clause_row(index, clause, editor, on_action)),
        )
        .child(link(
            SAVED_ADD_CLAUSE_ID,
            copy::SAVED_ADD_CLAUSE,
            true,
            SavedAction::AddClause,
            on_action,
        ))
}

fn invalid_clause_row(index: usize, clause: &InvalidClause, on_action: &SavedHandler) -> Div {
    let label = match &clause.label {
        InvalidLabel::Field(name) => name.as_str(),
        InvalidLabel::Unnamed => copy::SAVED_INVALID_CLAUSE,
    };
    let value_id = saved_invalid_clause_id(index, INVALID_CLAUSE_VALUE_PART);
    layout::column(layout::COMPACT)
        .child(
            layout::inline(layout::NORMAL)
                .justify_between()
                .child(layout::flexible().truncate().child(muted_text(label.to_owned())))
                .child(link(
                    saved_invalid_clause_id(index, INVALID_CLAUSE_REPAIR_PART),
                    copy::SAVED_REPAIR_INVALID,
                    true,
                    SavedAction::RepairInvalid(index),
                    on_action,
                ))
                .child(link(
                    saved_invalid_clause_id(index, INVALID_CLAUSE_PART),
                    copy::SAVED_REMOVE_CLAUSE,
                    true,
                    SavedAction::RemoveInvalid(index),
                    on_action,
                )),
        )
        .child(tagged_input(
            text_input(
                value_id.clone(),
                &clause.json,
                copy::SAVED_RAW_PLACEHOLDER,
                edit_action(on_action, move |text| {
                    SavedAction::Type(SavedField::InvalidClause(index), text)
                }),
            ),
            &value_id,
        ))
}

fn view_editor(
    editor: &ViewEditor,
    title: &'static str,
    focus: &FocusHandle,
    on_action: &SavedHandler,
) -> AnyElement {
    let raw = editor.raw.as_deref();
    let query = match raw {
        Some(text) => div()
            .child(field(
                SAVED_RAW_ID,
                copy::SAVED_RAW_LABEL,
                SavedField::Raw,
                text,
                copy::SAVED_RAW_PLACEHOLDER,
                on_action,
            ))
            .child(muted_text(copy::SAVED_RAW_HELP)),
        None => builder(editor, on_action),
    };
    let preview = editor
        .current_preview()
        .map(|found| muted_text(copy::saved_preview(found.matched, found.truncated)));
    let body = v_flex().flex_1().min_h_0().child(
        scroll_column(SAVED_EDITOR_SELECTOR)
            .p_3()
            .gap_2()
            .child(field(
                SAVED_VIEW_NAME_ID,
                copy::SAVED_NAME_LABEL,
                SavedField::ViewName,
                &editor.name,
                copy::SAVED_NAME_PLACEHOLDER,
                on_action,
            ))
            .child(pills(
                [
                    (
                        SAVED_MODE_BUILDER_ID,
                        copy::SAVED_MODE_BUILDER,
                        raw.is_none(),
                        SavedAction::SetRaw(false),
                    ),
                    (
                        SAVED_MODE_RAW_ID,
                        copy::SAVED_MODE_RAW,
                        raw.is_some(),
                        SavedAction::SetRaw(true),
                    ),
                ],
                on_action,
            ))
            .children(
                editor
                    .invalid
                    .iter()
                    .enumerate()
                    .map(|(index, clause)| invalid_clause_row(index, clause, on_action)),
            )
            .child(query),
    );
    let close = Rc::clone(on_action);
    modal_shell(
        &ModalShell {
            selector: SAVED_EDITOR_SELECTOR,
            width_px: theme::SAVED_EDITOR_WIDTH_PX,
            height_px: theme::SAVED_EDITOR_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: modal_bar().flex_none().child(title),
            toolbar: div(),
            body,
            footer: v_flex()
                .flex_none()
                .child(div().h(px(theme::SAVED_PREVIEW_HEIGHT_PX)).px_3().children(preview))
                .child(modal_footer().children([
                    secondary_button(
                        SAVED_PREVIEW_ID,
                        copy::SAVED_PREVIEW,
                        action_click(on_action, SavedAction::Preview),
                    ),
                    button(
                        ButtonKind::Secondary,
                        SAVED_EDITOR_SAVE_ID,
                        copy::SAVED_SAVE,
                        press_if(editor.can_save(), action_click(on_action, SavedAction::SaveView)),
                    ),
                    secondary_button(
                        SAVED_EDITOR_CANCEL_ID,
                        copy::CANCEL,
                        action_click(on_action, SavedAction::CancelEditor),
                    ),
                ])),
        },
        move |_, _, cx| close(SavedAction::CancelEditor, cx),
    )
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
            .child(builder(draft, on_action))
            .child(
                layout::inline(layout::NORMAL)
                    .child(tagged(
                        toggle(
                            PR_FILTER_DRAFTS_ID,
                            saved.draft_includes_drafts(),
                            press(action_click(on_action, SavedAction::ToggleDrafts)),
                        ),
                        PR_FILTER_DRAFTS_ID,
                    ))
                    .child(muted_text(copy::SAVED_INCLUDE_DRAFTS)),
            )
            .child(button_row([
                secondary_button(
                    PR_FILTER_APPLY_ID,
                    copy::SAVED_APPLY,
                    action_click(on_action, SavedAction::ApplyFilter),
                ),
                button(
                    ButtonKind::Secondary,
                    PR_FILTER_SAVE_VIEW_ID,
                    copy::PR_SAVE_AS_VIEW,
                    press_if(filtered, action_click(on_action, SavedAction::SaveFilterAsView)),
                ),
                button(
                    ButtonKind::Secondary,
                    PR_FILTER_CLEAR_ID,
                    copy::SAVED_CLEAR_FILTER,
                    press_if(filtered, action_click(on_action, SavedAction::ClearFilter)),
                ),
            ]))
            .into_any_element()
    })
}

pub fn saved_forms(
    saved: &SavedPullRequests,
    focus: &FocusHandle,
    on_action: &SavedHandler,
) -> Option<Div> {
    let confirmation = saved.confirming().and_then(|(kind, id)| {
        saved.row_name(*kind, id).map(|subject| {
            let close = Rc::clone(on_action);
            scrim_modal(
                div()
                    .trap_focus(focus)
                    .on_escape(move |_, _, cx| close(SavedAction::CancelDelete, cx))
                    .child(discard_confirmation(
                        SAVED_DELETE_CONFIRMATION,
                        copy::SAVED_DELETE_TITLE,
                        &subject,
                        copy::SAVED_DELETE_WARNING,
                        copy::SAVED_DELETE,
                        Box::new(action_click(on_action, SavedAction::ConfirmDelete)),
                        Box::new(action_click(on_action, SavedAction::CancelDelete)),
                    )),
            )
        })
    });
    let naming = saved.naming().map(|text| {
        name_prompt(
            SAVED_NAMING_IDS,
            text,
            focus,
            on_action,
            |text| SavedAction::Type(SavedField::FilterName, text),
            (SavedAction::SubmitNaming, SavedAction::CancelNaming),
        )
    });
    let title = if saved.editing_view_id().is_some() {
        copy::SAVED_EDIT_VIEW
    } else {
        copy::SAVED_NEW_VIEW
    };
    let editor = saved.editor().map(|editor| view_editor(editor, title, focus, on_action));
    (naming.is_some() || editor.is_some() || confirmation.is_some()).then(|| {
        div()
            .debug_selector(|| SAVED_PANEL_SELECTOR.to_owned())
            .absolute()
            .inset_0()
            .children(naming)
            .children(editor)
            .children(confirmation)
    })
}
