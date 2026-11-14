use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, IconName, IconSize, action_button, action_click, count_badge, icon_sized,
    muted_text, text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    PR_FILTER_APPLY_ID, PR_FILTER_CLEAR_ID, PR_FILTER_DRAFTS_ID, PR_FILTER_POPOVER_SELECTOR,
    PR_FILTER_SAVE_VIEW_ID, SAVED_ADD_CLAUSE_ID, SAVED_CLAUSE_FIELD_PART, SAVED_CLAUSE_NEGATE_PART,
    SAVED_CLAUSE_REMOVE_PART, SAVED_CLAUSE_VALUE_PART, SAVED_CLEAR_ID, SAVED_DELETE_CONFIRMATION,
    SAVED_DRAFTS_ID, SAVED_EDITOR_CANCEL_ID, SAVED_EDITOR_SAVE_ID, SAVED_EDITOR_SELECTOR,
    SAVED_FILTER_NAME_ID, SAVED_MATCH_ALL_ID, SAVED_MATCH_ANY_ID, SAVED_MODE_BUILDER_ID,
    SAVED_MODE_RAW_ID, SAVED_NAMING_CANCEL_ID, SAVED_NAMING_SELECTOR, SAVED_NAMING_SUBMIT_ID,
    SAVED_NEW_VIEW_ID, SAVED_PANEL_SELECTOR, SAVED_PREVIEW_ID, SAVED_RAW_ID, SAVED_SAVE_CURRENT_ID,
    SAVED_VIEW_LIST_ID, SAVED_VIEW_NAME_ID, SAVED_VIEWS_TOGGLE_ID, saved_clause_id,
    saved_clause_option_id, saved_invalid_clause_id, saved_row_action_id, saved_row_selector,
};
use crate::model::{
    Clause, ClauseField, InvalidClause, InvalidLabel, SavedAction, SavedField, SavedKind,
    SavedPullRequests, SavedRow, ViewEditor, ViewMove,
};
use crate::molecules::{
    DropdownAlign, FIELD_MIN_HEIGHT_PX, action_row, dropdown_host, label_actions_row,
    labeled_input, menu_row, mode_pill,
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

pub struct SavedPanelView<'a> {
    pub saved: &'a SavedPullRequests,
    pub include_drafts: bool,
    pub filtered: bool,
}

fn tagged(button: Stateful<Div>, id: &str) -> Stateful<Div> {
    let selector = id.to_owned();
    button.debug_selector(move || selector)
}

fn button(
    id: impl Into<SharedString>,
    label: &'static str,
    enabled: bool,
    action: SavedAction,
    on_action: &SavedHandler,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    action_button(id, label, enabled, action_click(on_action, action))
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

fn section_header(
    title: impl Into<SharedString>,
    leading: Option<AnyElement>,
    action_label: &'static str,
    action_id: &'static str,
    enabled: bool,
    action: SavedAction,
    on_action: &SavedHandler,
) -> Div {
    label_actions_row(
        title,
        leading
            .into_iter()
            .chain([link(action_id, action_label, enabled, action, on_action).into_any_element()]),
    )
}

fn saved_row(kind: SavedKind, row: &SavedRow, active: bool, on_action: &SavedHandler) -> Div {
    let slug = kind.slug();
    let mut actions = Vec::new();
    if row.applicable {
        actions.push((SavedAction::Apply(kind, row.id.clone()), copy::SAVED_APPLY));
    }
    if row.can_move_up {
        actions.push((SavedAction::MoveView(row.id.clone(), ViewMove::Up), copy::SAVED_MOVE_UP));
    }
    if row.can_move_down {
        actions
            .push((SavedAction::MoveView(row.id.clone(), ViewMove::Down), copy::SAVED_MOVE_DOWN));
    }
    if row.editable {
        actions.push((SavedAction::Edit(row.id.clone()), copy::SAVED_EDIT));
    }
    actions.push((SavedAction::AskDelete(kind, row.id.clone()), copy::SAVED_DELETE));
    let id = row.id.clone();
    let count = row.count.clone().map(count_badge);
    let palette = theme::palette();
    let (marker, tone) = if row.rejected {
        (IconName::TriangleAlert, palette.warning)
    } else {
        (IconName::GitPullRequest, palette.text_muted)
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .rounded_md()
        .when(active, |row| row.bg(rgb(palette.surface_raised)))
        .child(icon_sized(marker, IconSize::Nav, tone))
        .child(
            action_row(
                saved_row_selector(slug, &row.id),
                &row.name,
                &row.detail,
                &actions,
                move |label| saved_row_action_id(slug, &id, label),
                on_action,
                false,
            )
            .flex_1()
            .min_w_0(),
        )
        .children(count)
}

fn saved_list(kind: SavedKind, saved: &SavedPullRequests, on_action: &SavedHandler) -> Div {
    let rows = saved.rows(kind);
    let list_focused = kind == SavedKind::View && saved.focused() == Some(SavedField::List);
    let body = if rows.is_empty() {
        vec![muted_text(copy::SAVED_EMPTY)]
    } else {
        rows.iter()
            .enumerate()
            .map(|(index, row)| {
                saved_row(kind, row, list_focused && index == saved.active_index(), on_action)
            })
            .collect()
    };
    div().flex().flex_col().gap_1().children(body)
}

fn view_list(saved: &SavedPullRequests, on_action: &SavedHandler) -> Stateful<Div> {
    let selector = SAVED_VIEW_LIST_ID.to_owned();
    saved_list(SavedKind::View, saved, on_action)
        .id(SAVED_VIEW_LIST_ID)
        .debug_selector(move || selector)
        .on_click(action_click(on_action, SavedAction::Focus(SavedField::List)))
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
                SAVED_NAMING_SUBMIT_ID,
                copy::SAVED_SAVE,
                true,
                SavedAction::SubmitNaming,
                on_action,
            ),
            button(
                SAVED_NAMING_CANCEL_ID,
                copy::SAVED_CANCEL,
                true,
                SavedAction::CancelNaming,
                on_action,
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
        saved_clause_id(index, SAVED_CLAUSE_FIELD_PART),
        clause.field.label(),
        true,
        SavedAction::OpenMenu(index),
        on_action,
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
            button(SAVED_PREVIEW_ID, copy::SAVED_PREVIEW, true, SavedAction::Preview, on_action),
            button(
                SAVED_EDITOR_SAVE_ID,
                copy::SAVED_SAVE,
                editor.can_save(),
                SavedAction::SaveView,
                on_action,
            ),
            button(
                SAVED_EDITOR_CANCEL_ID,
                copy::SAVED_CANCEL,
                true,
                SavedAction::CancelEditor,
                on_action,
            ),
        ]))
}

pub fn filter_popover(
    saved: &SavedPullRequests,
    include_drafts: bool,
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
                            include_drafts,
                            true,
                            action_click(on_action, SavedAction::ToggleDrafts),
                        ),
                        PR_FILTER_DRAFTS_ID,
                    ))
                    .child(muted_text(copy::SAVED_INCLUDE_DRAFTS)),
            )
            .child(button_row([
                button(
                    PR_FILTER_APPLY_ID,
                    copy::SAVED_APPLY,
                    true,
                    SavedAction::ApplyFilter,
                    on_action,
                ),
                button(
                    PR_FILTER_SAVE_VIEW_ID,
                    copy::PR_SAVE_AS_VIEW,
                    true,
                    SavedAction::SaveFilterAsView,
                    on_action,
                ),
                button(
                    PR_FILTER_CLEAR_ID,
                    copy::SAVED_CLEAR_FILTER,
                    filtered,
                    SavedAction::ClearFilter,
                    on_action,
                ),
            ]))
            .into_any_element()
    })
}

pub fn saved_pull_requests_panel(view: &SavedPanelView, on_action: &SavedHandler) -> Div {
    let saved = view.saved;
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
                .child(link(
                    SAVED_CLEAR_ID,
                    copy::SAVED_CLEAR_FILTER,
                    view.filtered,
                    SavedAction::ClearFilter,
                    on_action,
                )),
        )
        .child(section_header(
            copy::SAVED_FILTERS_TITLE,
            None,
            copy::SAVED_SAVE_CURRENT,
            SAVED_SAVE_CURRENT_ID,
            saved.naming().is_none(),
            SavedAction::BeginNaming,
            on_action,
        ))
        .children(saved.naming().map(|text| {
            naming_prompt(text, saved.focused() == Some(SavedField::FilterName), on_action)
        }))
        .child(saved_list(SavedKind::Filter, saved, on_action))
        .child(section_header(
            if has_account {
                copy::saved_views_title(saved.view_count())
            } else {
                copy::SAVED_VIEWS_TITLE.to_owned()
            },
            Some(
                link(
                    SAVED_VIEWS_TOGGLE_ID,
                    if saved.views_collapsed() { copy::SAVED_EXPAND } else { copy::SAVED_COLLAPSE },
                    true,
                    SavedAction::ToggleViews,
                    on_action,
                )
                .into_any_element(),
            ),
            copy::SAVED_NEW_VIEW,
            SAVED_NEW_VIEW_ID,
            has_account && saved.editor().is_none(),
            SavedAction::NewView,
            on_action,
        ))
        .children((!has_account).then(|| muted_text(copy::SAVED_NO_ACCOUNT)))
        .children(saved.editor().map(|editor| view_editor(saved, editor, on_action)))
        .children((!saved.views_collapsed()).then(|| view_list(saved, on_action)))
        .children(confirmation)
}
