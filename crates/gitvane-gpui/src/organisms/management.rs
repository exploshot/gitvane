use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, FocusHandle, MouseButton, MouseDownEvent, SharedString, Stateful, Window,
    div, px,
};

use crate::atoms::{
    ActionHandler, BadgeTone, ClickHandler, action_button, action_click, badge, section_title,
    text_action, text_tooltip, toggle,
};
use crate::copy;
use crate::element_ids::{
    DISCARD_CONFIRMATION, MANAGEMENT_BAR_SELECTOR, MANAGEMENT_CLOSE_ID,
    MANAGEMENT_DELETE_CONFIRM_ID, MANAGEMENT_DELETE_ROWS_ID, MANAGEMENT_DELETE_SUBMIT_ID,
    MANAGEMENT_HEALTH_BASE_ID, MANAGEMENT_HEALTH_BASE_ROWS_ID, MANAGEMENT_PANEL_SELECTOR,
    MANAGEMENT_REFRESH_ID, MANAGEMENT_SQUASH_ID, MANAGEMENT_SUBMIT_ID, MANAGEMENT_SUBTREE_FORM_ID,
    MANAGEMENT_SUBTREES_INCOMPLETE_ID, management_action_id, management_delete_choice_id,
    management_field_id, management_health_base_item_id, management_notice_selector,
    management_row_id, management_tab_id,
};
use crate::model::{
    ConsequenceView, ManagementAction, ManagementBody, ManagementConfirmation, ManagementInput,
    ManagementRow, ManagementTab, WorktreeRow,
};
use crate::molecules::{
    DropdownAlign, action_row, dropdown_host, empty_state, field_row, menu_row, muted_row,
    option_row, panel_frame,
};
use crate::organisms::{consequence_confirmation, settings_card_with_action};
use crate::theme;

pub type ManagementHandler = ActionHandler<ManagementAction>;

pub fn management_toolbar(
    active: Option<ManagementTab>,
    enabled: bool,
    on_action: &ManagementHandler,
) -> Div {
    div()
        .debug_selector(|| MANAGEMENT_BAR_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_1()
        .children(ManagementTab::ALL.map(|tab| {
            let label = if active == Some(tab) {
                copy::marked(copy::MARK_DONE, tab.label())
            } else {
                tab.label().to_owned()
            };
            action_button(
                management_tab_id(tab.slug()),
                label,
                enabled,
                action_click(on_action, ManagementAction::Open(tab)),
            )
        }))
}

pub struct ManagementForm<'a> {
    pub spec: ManagementInput,
    pub drafts: &'a [String],
    pub focused: Option<usize>,
    pub squash: bool,
    pub focus: FocusHandle,
}

pub fn management_panel(
    tab: ManagementTab,
    body: &ManagementBody,
    form: Option<Div>,
    confirmation: Option<ManagementConfirmation>,
    consequence: &ConsequenceView,
    on_action: &ManagementHandler,
) -> Div {
    panel_frame(MANAGEMENT_PANEL_SELECTOR)
        .child(
            div().flex().items_center().justify_between().child(section_title(tab.label())).child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap_3()
                    .children(section_action(tab, form.is_some(), on_action))
                    .child(text_action(
                        MANAGEMENT_CLOSE_ID,
                        copy::MANAGE_CLOSE,
                        true,
                        action_click(on_action, ManagementAction::Close),
                    )),
            ),
        )
        .children(form)
        .children(confirmation.map(|text| management_confirmation(&text, consequence, on_action)))
        .child(management_rows(tab, body, on_action))
}

fn section_action(
    tab: ManagementTab,
    form_open: bool,
    on_action: &ManagementHandler,
) -> Option<Stateful<Div>> {
    match tab {
        ManagementTab::Submodules => Some(text_action(
            MANAGEMENT_REFRESH_ID,
            copy::MANAGEMENT_REFRESH,
            true,
            action_click(on_action, ManagementAction::RefreshSubmodules),
        )),
        ManagementTab::Subtrees => Some(
            text_action(
                MANAGEMENT_SUBTREE_FORM_ID,
                if form_open { copy::ACTION_CANCEL } else { copy::ACTION_ADD_SUBTREE },
                true,
                action_click(on_action, ManagementAction::ToggleSubtreeForm),
            )
            .debug_selector(|| MANAGEMENT_SUBTREE_FORM_ID.to_owned()),
        ),
        _ => None,
    }
}

fn action_rows(tab: ManagementTab, rows: &[ManagementRow], on_action: &ManagementHandler) -> Div {
    let scope = tab.slug();
    div().flex().flex_col().gap_1().children(rows.iter().enumerate().map(|(index, entry)| {
        let row = action_row(
            management_row_id(scope, index),
            &entry.label,
            &entry.detail,
            &entry.actions,
            |label| management_action_id(index, label),
            on_action,
            matches!(
                tab,
                ManagementTab::BranchHealth | ManagementTab::Subtrees | ManagementTab::Worktrees
            ),
        );
        match &entry.worktree {
            Some(worktree) => worktree_row(row, index, worktree, on_action),
            None => row,
        }
    }))
}

fn worktree_row(
    row: Div,
    position: usize,
    worktree: &WorktreeRow,
    on_action: &ManagementHandler,
) -> Div {
    let menu = Rc::clone(on_action);
    let index = worktree.index;
    row.on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
        menu(ManagementAction::WorktreeMenu(index, event.position), cx)
    })
    .children(worktree.refused.map(|(label, reason)| {
        text_action(management_action_id(position, label), label, false, |_, _, _| {})
            .tooltip(text_tooltip(reason))
    }))
}

fn management_rows(
    tab: ManagementTab,
    body: &ManagementBody,
    on_action: &ManagementHandler,
) -> Div {
    let scope = tab.slug();
    match body {
        ManagementBody::Loading => div().child(empty_state(
            copy::MANAGEMENT_PLACEHOLDER,
            None,
            management_notice_selector(scope),
        )),
        ManagementBody::Notice(line) => {
            div().child(empty_state(line, None, management_notice_selector(scope)))
        }
        ManagementBody::Rows(rows) => action_rows(tab, rows, on_action),
        ManagementBody::Incomplete(rows) => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div().flex().child(
                    badge(copy::SUBTREE_INCOMPLETE_BADGE, BadgeTone::Warning)
                        .debug_selector(|| MANAGEMENT_SUBTREES_INCOMPLETE_ID.to_owned())
                        .id(MANAGEMENT_SUBTREES_INCOMPLETE_ID)
                        .tooltip(text_tooltip(copy::SUBTREE_INCOMPLETE)),
                ),
            )
            .child(action_rows(tab, rows, on_action)),
    }
}

pub fn health_base_picker(
    label: String,
    choices: Option<&[(String, String)]>,
    on_action: &ManagementHandler,
) -> Div {
    let open = choices.is_some();
    let trigger = action_button(
        MANAGEMENT_HEALTH_BASE_ID,
        label,
        true,
        action_click(on_action, ManagementAction::SetHealthBaseMenu(!open)),
    )
    .truncate();
    let panel = choices.map(|choices| {
        div()
            .id(MANAGEMENT_HEALTH_BASE_ROWS_ID)
            .flex()
            .flex_col()
            .max_h(px(theme::GRAPH_MENU_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .children(choices.iter().enumerate().map(|(index, (name, _))| {
                menu_row(
                    management_health_base_item_id(index),
                    SharedString::from(name.clone()),
                    true,
                    false,
                    action_click(on_action, ManagementAction::PickHealthBase(index)),
                )
            }))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    div().flex().min_w_0().child(
        dropdown_host(
            trigger,
            panel,
            theme::MENU_WIDTH_PX,
            DropdownAlign::Start,
            move |_, _, cx| dismiss(ManagementAction::SetHealthBaseMenu(false), cx),
        )
        .flex_shrink_1()
        .min_w_0(),
    )
}

pub fn management_form(form: ManagementForm, shell: Div, on_action: &ManagementHandler) -> Div {
    let ManagementForm { spec, drafts, focused, squash, focus } = form;
    shell
        .flex()
        .flex_col()
        .gap_2()
        .children(spec.fields.iter().zip(drafts).enumerate().map(|(index, (field, draft))| {
            let focus = focus.clone();
            let handler = on_action.clone();
            field_row(
                SharedString::from(management_field_id(index)),
                field.label,
                draft,
                field.placeholder,
                focused == Some(index),
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.focus(&focus, cx);
                    handler(ManagementAction::FocusField(index), cx);
                },
            )
        }))
        .children(spec.squash.map(|label| {
            option_row(
                label,
                toggle(
                    MANAGEMENT_SQUASH_ID,
                    squash,
                    true,
                    action_click(on_action, ManagementAction::ToggleSquash),
                ),
            )
        }))
        .children(spec.hint.map(muted_row))
        .child(
            div().flex().justify_end().child(
                action_button(
                    MANAGEMENT_SUBMIT_ID,
                    spec.submit_label,
                    true,
                    action_click(on_action, spec.submit),
                )
                .flex_shrink_0(),
            ),
        )
}

pub struct BranchDeleteForm<'a> {
    pub choices: &'a [String],
    pub selected: Option<&'a str>,
    pub confirmed: bool,
}

pub fn branch_delete_form(form: BranchDeleteForm, on_action: &ManagementHandler) -> Div {
    let BranchDeleteForm { choices, selected, confirmed } = form;
    let rows = if choices.is_empty() {
        muted_row(copy::BRANCH_DELETE_EMPTY).into_any_element()
    } else {
        div()
            .id(MANAGEMENT_DELETE_ROWS_ID)
            .flex()
            .flex_col()
            .max_h(px(theme::GRAPH_MENU_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .children(choices.iter().enumerate().map(|(index, name)| {
                let label = if selected == Some(name.as_str()) {
                    copy::marked(copy::MARK_DONE, name)
                } else {
                    name.clone()
                };
                menu_row(
                    management_delete_choice_id(index),
                    label,
                    true,
                    false,
                    action_click(on_action, ManagementAction::ChooseDeleteBranch(index)),
                )
            }))
            .into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(copy::BRANCH_DELETE))
        .child(muted_row(copy::BRANCH_DELETE_WARNING))
        .child(rows)
        .child(option_row(
            copy::BRANCH_DELETE_CONFIRM,
            toggle(
                MANAGEMENT_DELETE_CONFIRM_ID,
                confirmed,
                true,
                action_click(on_action, ManagementAction::ToggleDeleteConfirm),
            ),
        ))
        .child(
            div().flex().justify_end().child(
                action_button(
                    MANAGEMENT_DELETE_SUBMIT_ID,
                    copy::BRANCH_DELETE,
                    true,
                    action_click(on_action, ManagementAction::DeleteBranch),
                )
                .flex_shrink_0(),
            ),
        )
}

pub fn confirmation_card(
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    consequence_confirmation(DISCARD_CONFIRMATION, text, consequence, on_confirm, on_cancel)
}

fn management_confirmation(
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    on_action: &ManagementHandler,
) -> Div {
    confirmation_card(
        text,
        consequence,
        Box::new(action_click(on_action, ManagementAction::Confirm)),
        Box::new(action_click(on_action, ManagementAction::Cancel)),
    )
}

pub fn management_page(
    sections: Vec<(ManagementTab, ManagementBody, Option<Div>)>,
    confirmation: Option<ManagementConfirmation>,
    consequence: &ConsequenceView,
    on_action: &ManagementHandler,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .children(confirmation.map(|text| management_confirmation(&text, consequence, on_action)))
        .children(sections.into_iter().map(|(tab, body, form)| {
            settings_card_with_action(tab.label(), section_action(tab, form.is_some(), on_action))
                .children(form)
                .child(management_rows(tab, &body, on_action))
        }))
}
