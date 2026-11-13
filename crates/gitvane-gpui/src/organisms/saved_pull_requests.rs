use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div, rgb};

use crate::atoms::{
    ActionHandler, action_button, action_click, muted_text, section_title, text_action, text_input,
    toggle,
};
use crate::copy;
use crate::element_ids::{
    SAVED_ADD_CLAUSE_ID, SAVED_CLEAR_ID, SAVED_DELETE_CONFIRMATION, SAVED_DRAFTS_ID,
    SAVED_EDITOR_CANCEL_ID, SAVED_EDITOR_SAVE_ID, SAVED_EDITOR_SELECTOR, SAVED_FILTER_NAME_ID,
    SAVED_MATCH_ALL_ID, SAVED_MATCH_ANY_ID, SAVED_MODE_BUILDER_ID, SAVED_MODE_RAW_ID,
    SAVED_NAMING_CANCEL_ID, SAVED_NAMING_SELECTOR, SAVED_NAMING_SUBMIT_ID, SAVED_NEW_VIEW_ID,
    SAVED_PANEL_SELECTOR, SAVED_PREVIEW_ID, SAVED_RAW_ID, SAVED_SAVE_CURRENT_ID,
    SAVED_VIEW_NAME_ID, saved_clause_id, saved_clause_option_id, saved_row_action_id,
    saved_row_selector,
};
use crate::model::{
    Clause, ClauseField, SavedAction, SavedField, SavedKind, SavedPullRequests, SavedRow,
    ViewEditor,
};
use crate::molecules::{
    DropdownAlign, FIELD_MIN_HEIGHT_PX, action_row, dropdown_host, labeled_input, menu_row,
    mode_pill,
};
use crate::organisms::discard_confirmation;
use crate::theme;

const RAW_MIN_HEIGHT_PX: f32 = 72.0;
const CLAUSE_MENU_WIDTH_PX: f32 = 220.0;

pub type SavedHandler = ActionHandler<SavedAction>;

pub struct SavedPanelView<'a> {
    pub saved: &'a SavedPullRequests,
    pub include_drafts: bool,
    pub filtered: bool,
}

fn tagged(button: Stateful<Div>, id: &str) -> Stateful<Div> {
    let selector = id.to_owned();
    button.debug_selector(move || selector)
}

fn field(
    id: impl Into<SharedString>,
    label: &'static str,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Div {
    let id: SharedString = id.into();
    let selector = id.to_string();
    labeled_input(id, label, text, placeholder, focused, FIELD_MIN_HEIGHT_PX, on_click)
        .debug_selector(move || selector)
}

fn section_header(
    title: &'static str,
    action_label: &'static str,
    action_id: &'static str,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(section_title(title))
        .child(tagged(text_action(action_id, action_label, enabled, on_click), action_id))
}

fn saved_row(kind: SavedKind, row: &SavedRow, on_action: &SavedHandler) -> Div {
    let slug = kind.slug();
    let mut actions = Vec::new();
    if row.applicable {
        actions.push((SavedAction::Apply(kind, row.id.clone()), copy::SAVED_APPLY));
    }
    if row.editable {
        actions.push((SavedAction::Edit(row.id.clone()), copy::SAVED_EDIT));
    }
    actions.push((SavedAction::AskDelete(kind, row.id.clone()), copy::SAVED_DELETE));
    let id = row.id.clone();
    action_row(
        saved_row_selector(slug, &row.id),
        &row.name,
        &row.detail,
        &actions,
        move |label| saved_row_action_id(slug, &id, label),
        on_action,
    )
}

fn saved_list(kind: SavedKind, saved: &SavedPullRequests, on_action: &SavedHandler) -> Div {
    let rows = saved.rows(kind);
    let body = if rows.is_empty() {
        vec![muted_text(copy::SAVED_EMPTY)]
    } else {
        rows.iter().map(|row| saved_row(kind, row, on_action)).collect()
    };
    div().flex().flex_col().gap_1().children(body)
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
            action_click(on_action, SavedAction::Focus(SavedField::FilterName)),
        ))
        .child(
            div()
                .flex()
                .gap_2()
                .child(tagged(
                    action_button(
                        SAVED_NAMING_SUBMIT_ID,
                        copy::SAVED_SAVE,
                        true,
                        action_click(on_action, SavedAction::SubmitNaming),
                    ),
                    SAVED_NAMING_SUBMIT_ID,
                ))
                .child(tagged(
                    action_button(
                        SAVED_NAMING_CANCEL_ID,
                        copy::SAVED_CANCEL,
                        true,
                        action_click(on_action, SavedAction::CancelNaming),
                    ),
                    SAVED_NAMING_CANCEL_ID,
                )),
        )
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
    let field_id = saved_clause_id(index, "field");
    let negate_id = saved_clause_id(index, "negate");
    let value_id = saved_clause_id(index, "value");
    let remove_id = saved_clause_id(index, "remove");
    let menu = (editor.menu == Some(index)).then(|| clause_menu(index, on_action));
    let dismiss = Rc::clone(on_action);
    let trigger = tagged(
        action_button(
            field_id.clone(),
            clause.field.label(),
            true,
            action_click(on_action, SavedAction::OpenMenu(index)),
        ),
        &field_id,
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
        .child(tagged(
            text_action(
                remove_id.clone(),
                copy::SAVED_REMOVE_CLAUSE,
                true,
                action_click(on_action, SavedAction::RemoveClause(index)),
            ),
            &remove_id,
        ))
}

fn builder(saved: &SavedPullRequests, editor: &ViewEditor, on_action: &SavedHandler) -> Div {
    let combine = (editor.clauses.len() > 1).then(|| {
        div()
            .flex()
            .gap_2()
            .child(tagged(
                mode_pill(
                    SAVED_MATCH_ALL_ID,
                    copy::SAVED_MATCH_ALL,
                    !editor.any,
                    action_click(on_action, SavedAction::SetAny(false)),
                ),
                SAVED_MATCH_ALL_ID,
            ))
            .child(tagged(
                mode_pill(
                    SAVED_MATCH_ANY_ID,
                    copy::SAVED_MATCH_ANY,
                    editor.any,
                    action_click(on_action, SavedAction::SetAny(true)),
                ),
                SAVED_MATCH_ANY_ID,
            ))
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
        .child(tagged(
            text_action(
                SAVED_ADD_CLAUSE_ID,
                copy::SAVED_ADD_CLAUSE,
                true,
                action_click(on_action, SavedAction::AddClause),
            ),
            SAVED_ADD_CLAUSE_ID,
        ))
}

fn view_editor(saved: &SavedPullRequests, editor: &ViewEditor, on_action: &SavedHandler) -> Div {
    let raw = editor.raw.as_deref();
    let query = match raw {
        Some(text) => div().child(
            labeled_input(
                SAVED_RAW_ID,
                copy::SAVED_RAW_LABEL,
                text,
                copy::SAVED_RAW_PLACEHOLDER,
                saved.focused() == Some(SavedField::Raw),
                RAW_MIN_HEIGHT_PX,
                action_click(on_action, SavedAction::Focus(SavedField::Raw)),
            )
            .debug_selector(|| SAVED_RAW_ID.to_owned()),
        ),
        None => builder(saved, editor, on_action),
    };
    let preview =
        editor.preview.map(|found| muted_text(copy::saved_preview(found.matched, found.truncated)));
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
            action_click(on_action, SavedAction::Focus(SavedField::ViewName)),
        ))
        .child(
            div()
                .flex()
                .gap_2()
                .child(tagged(
                    mode_pill(
                        SAVED_MODE_BUILDER_ID,
                        copy::SAVED_MODE_BUILDER,
                        raw.is_none(),
                        action_click(on_action, SavedAction::SetRaw(false)),
                    ),
                    SAVED_MODE_BUILDER_ID,
                ))
                .child(tagged(
                    mode_pill(
                        SAVED_MODE_RAW_ID,
                        copy::SAVED_MODE_RAW,
                        raw.is_some(),
                        action_click(on_action, SavedAction::SetRaw(true)),
                    ),
                    SAVED_MODE_RAW_ID,
                )),
        )
        .child(query)
        .children(preview)
        .child(
            div()
                .flex()
                .gap_2()
                .child(tagged(
                    action_button(
                        SAVED_PREVIEW_ID,
                        copy::SAVED_PREVIEW,
                        true,
                        action_click(on_action, SavedAction::Preview),
                    ),
                    SAVED_PREVIEW_ID,
                ))
                .child(tagged(
                    action_button(
                        SAVED_EDITOR_SAVE_ID,
                        copy::SAVED_SAVE,
                        true,
                        action_click(on_action, SavedAction::SaveView),
                    ),
                    SAVED_EDITOR_SAVE_ID,
                ))
                .child(tagged(
                    action_button(
                        SAVED_EDITOR_CANCEL_ID,
                        copy::SAVED_CANCEL,
                        true,
                        action_click(on_action, SavedAction::CancelEditor),
                    ),
                    SAVED_EDITOR_CANCEL_ID,
                )),
        )
}

pub fn saved_pull_requests_panel(view: &SavedPanelView, on_action: &SavedHandler) -> Div {
    let saved = view.saved;
    let confirmation = saved.confirming().map(|(kind, id)| {
        let subject = saved.row_name(*kind, id).map_or(String::new(), |name| name);
        discard_confirmation(
            SAVED_DELETE_CONFIRMATION,
            copy::SAVED_DELETE_TITLE,
            &subject,
            copy::SAVED_DELETE_WARNING,
            copy::SAVED_DELETE,
            Box::new(action_click(on_action, SavedAction::ConfirmDelete)),
            Box::new(action_click(on_action, SavedAction::CancelDelete)),
        )
    });
    let has_account = saved.account_id().is_some();
    div()
        .debug_selector(|| SAVED_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .p_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(tagged(
                    toggle(
                        SAVED_DRAFTS_ID,
                        view.include_drafts,
                        true,
                        action_click(on_action, SavedAction::ToggleDrafts),
                    ),
                    SAVED_DRAFTS_ID,
                ))
                .child(muted_text(copy::SAVED_INCLUDE_DRAFTS))
                .child(tagged(
                    text_action(
                        SAVED_CLEAR_ID,
                        copy::SAVED_CLEAR_FILTER,
                        view.filtered,
                        action_click(on_action, SavedAction::ClearFilter),
                    ),
                    SAVED_CLEAR_ID,
                )),
        )
        .child(section_header(
            copy::SAVED_FILTERS_TITLE,
            copy::SAVED_SAVE_CURRENT,
            SAVED_SAVE_CURRENT_ID,
            saved.naming().is_none(),
            action_click(on_action, SavedAction::BeginNaming),
        ))
        .children(saved.naming().map(|text| {
            naming_prompt(text, saved.focused() == Some(SavedField::FilterName), on_action)
        }))
        .child(saved_list(SavedKind::Filter, saved, on_action))
        .child(section_header(
            copy::SAVED_VIEWS_TITLE,
            copy::SAVED_NEW_VIEW,
            SAVED_NEW_VIEW_ID,
            has_account && saved.editor().is_none(),
            action_click(on_action, SavedAction::NewView),
        ))
        .children((!has_account).then(|| muted_text(copy::SAVED_NO_ACCOUNT)))
        .children(saved.editor().map(|editor| view_editor(saved, editor, on_action)))
        .child(saved_list(SavedKind::View, saved, on_action))
        .children(confirmation)
}
