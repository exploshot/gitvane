use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, FocusHandle, MouseButton, MouseDownEvent, SharedString, Stateful, Window,
    div, px, rgb,
};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ClickHandler, TooltipExt, action_click, badge, button,
    meta_text, ref_chip, section_title, text_action, toggle,
};
use crate::copy;
use crate::element_ids::{
    DISCARD_CONFIRMATION, MANAGEMENT_BAR_SELECTOR, MANAGEMENT_CANCEL_ID, MANAGEMENT_CLOSE_ID,
    MANAGEMENT_FROM_ID, MANAGEMENT_HEALTH_BASE_ID, MANAGEMENT_HEALTH_BASE_ROWS_ID,
    MANAGEMENT_HEALTH_HEADER_SELECTOR, MANAGEMENT_OPTION_ID, MANAGEMENT_PANEL_SELECTOR,
    MANAGEMENT_REFRESH_ID, MANAGEMENT_SUBMIT_ID, MANAGEMENT_SUBTREE_FORM_ID,
    MANAGEMENT_SUBTREES_INCOMPLETE_ID, management_action_id, management_field_id,
    management_health_base_item_id, management_notice_selector, management_row_id,
    management_tab_id,
};
use crate::model::{
    ConsequenceView, HEAD_START_POINT, HealthTableRow, ManagementAction, ManagementBody,
    ManagementConfirmation, ManagementInput, ManagementRow, ManagementTab, PRIMARY_FIELD,
    RefRowKind, RefTone, WorktreeRow,
};
use crate::molecules::{
    DropdownAlign, action_cells, action_row, dropdown_host, empty_state, field_row, menu_row,
    option_row, panel_frame, settings_group,
};
use crate::organisms::consequence_confirmation;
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
            button(
                ButtonKind::Secondary,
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
    pub option_enabled: bool,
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
        ManagementTab::Subtrees => Some(text_action(
            MANAGEMENT_SUBTREE_FORM_ID,
            if form_open { copy::ACTION_CANCEL } else { copy::ACTION_ADD_SUBTREE },
            true,
            action_click(on_action, ManagementAction::ToggleSubtreeForm),
        )),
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

const HEALTH_ROW_ID_OFFSET: usize = 1;

fn health_cell(width: f32, text: SharedString) -> Div {
    div().w(px(width)).flex_none().truncate().child(text)
}

fn health_line(label: SharedString, status: SharedString, numbers: [SharedString; 4]) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(health_cell(theme::HEALTH_STATUS_WIDTH_PX, status))
        .children(
            numbers
                .into_iter()
                .map(|text| health_cell(theme::HEALTH_NUMBER_WIDTH_PX, text).text_right()),
        )
}

fn health_header() -> Div {
    health_line(
        copy::COLUMN_BRANCH.into(),
        copy::HEALTH_COLUMN_STATUS.into(),
        [
            copy::HEALTH_COLUMN_AGE.into(),
            copy::HEALTH_COLUMN_AHEAD.into(),
            copy::HEALTH_COLUMN_BEHIND.into(),
            copy::HEALTH_COLUMN_DEBT.into(),
        ],
    )
    .debug_selector(|| MANAGEMENT_HEALTH_HEADER_SELECTOR.to_owned())
    .text_xs()
    .text_color(rgb(theme::palette().text_muted))
}

fn health_table_row(
    scope: &str,
    index: usize,
    row: &HealthTableRow,
    on_action: &ManagementHandler,
) -> Div {
    let position = index + HEALTH_ROW_ID_OFFSET;
    let selector = management_row_id(scope, position);
    let cells =
        action_cells(&row.actions, |label| management_action_id(position, label), on_action);
    div()
        .debug_selector(move || selector)
        .flex()
        .flex_col()
        .gap_1()
        .text_sm()
        .child(health_line(
            row.label.clone().into(),
            row.status.clone().into(),
            [
                row.age.clone().into(),
                row.ahead.clone().into(),
                row.behind.clone().into(),
                row.debt.clone().into(),
            ],
        ))
        .children((!cells.is_empty()).then(|| div().flex().flex_wrap().gap_3().children(cells)))
}

fn health_table(
    tab: ManagementTab,
    controls: &ManagementRow,
    rows: &[HealthTableRow],
    on_action: &ManagementHandler,
) -> Div {
    let scope = tab.slug();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(action_rows(tab, std::slice::from_ref(controls), on_action))
        .child(health_header())
        .children(
            rows.iter()
                .enumerate()
                .map(|(index, row)| health_table_row(scope, index, row, on_action)),
        )
}

fn worktree_row(
    row: Div,
    position: usize,
    worktree: &WorktreeRow,
    on_action: &ManagementHandler,
) -> Div {
    let menu = Rc::clone(on_action);
    let index = worktree.index;
    let id = management_action_id(position, worktree.remove_label);
    let remove = match worktree.remove_refusal {
        Some(reason) => text_action(id, worktree.remove_label, false, |_, _, _| {}).hint(reason),
        None => text_action(
            id,
            worktree.remove_label,
            true,
            action_click(on_action, ManagementAction::RemoveWorktree(index)),
        ),
    };
    let row = row.child(remove);
    if worktree.menu {
        row.on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
            menu(ManagementAction::WorktreeMenu(index, event.position), cx)
        })
    } else {
        row
    }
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
        ManagementBody::Health { controls, rows } => health_table(tab, controls, rows, on_action),
        ManagementBody::Incomplete(rows) => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div().flex().child(
                    badge(copy::SUBTREE_INCOMPLETE_BADGE, BadgeTone::Warning)
                        .debug_selector(|| MANAGEMENT_SUBTREES_INCOMPLETE_ID.to_owned())
                        .id(MANAGEMENT_SUBTREES_INCOMPLETE_ID)
                        .hint(copy::SUBTREE_INCOMPLETE),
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
    let trigger = button(
        ButtonKind::Secondary,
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
    let ManagementForm { spec, drafts, focused, option_enabled, focus } = form;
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
        .children(spec.option_label.map(|label| {
            option_row(
                label,
                toggle(
                    MANAGEMENT_OPTION_ID,
                    option_enabled,
                    true,
                    action_click(on_action, ManagementAction::ToggleOption),
                ),
            )
        }))
        .child(
            div().flex().justify_end().child(
                button(
                    ButtonKind::Secondary,
                    MANAGEMENT_SUBMIT_ID,
                    spec.submit_label,
                    true,
                    action_click(on_action, spec.submit),
                )
                .flex_shrink_0(),
            ),
        )
}

pub struct BranchCreateForm<'a> {
    pub name: &'a str,
    pub focused: bool,
    pub focus: FocusHandle,
    pub from_name: Option<String>,
    pub from_sha: Option<String>,
}

pub fn branch_create_form(
    form: BranchCreateForm,
    shell: Div,
    on_action: &ManagementHandler,
) -> Div {
    let BranchCreateForm { name, focused, focus, from_name, from_sha } = form;
    let handler = on_action.clone();
    let short = |sha: &str| sha.chars().take(theme::SHORT_SHA_LEN).collect::<String>();
    let (origin, hint) = match (from_name, from_sha) {
        (Some(branch), Some(sha)) => (
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(ref_chip(branch, RefTone::Head, RefRowKind::LocalBranch))
                .child(meta_text(short(&sha))),
            sha,
        ),
        (None, Some(sha)) => (div().flex().child(meta_text(short(&sha))), sha),
        (_, None) => (
            div().flex().child(ref_chip(
                HEAD_START_POINT.to_owned(),
                RefTone::Head,
                RefRowKind::LocalBranch,
            )),
            HEAD_START_POINT.to_owned(),
        ),
    };
    shell
        .w(px(theme::COMMAND_PANEL_WIDTH_PX))
        .flex()
        .flex_col()
        .gap_3()
        .child(field_row(
            SharedString::from(management_field_id(PRIMARY_FIELD)),
            copy::FIELD_NAME,
            name,
            copy::BRANCH_NAME_PLACEHOLDER,
            focused,
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.focus(&focus, cx);
                handler(ManagementAction::FocusField(PRIMARY_FIELD), cx);
            },
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(section_title(copy::BRANCH_FROM_LABEL))
                .child(div().id(MANAGEMENT_FROM_ID).flex().hint(hint).child(origin)),
        )
        .child(meta_text(copy::BRANCH_CREATE_HINT))
        .child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(button(
                    ButtonKind::Secondary,
                    MANAGEMENT_CANCEL_ID,
                    copy::ACTION_CANCEL,
                    true,
                    action_click(on_action, ManagementAction::DismissBranchForm),
                ))
                .child(button(
                    ButtonKind::Primary,
                    MANAGEMENT_SUBMIT_ID,
                    copy::BRANCH_CREATE,
                    true,
                    action_click(on_action, ManagementAction::CreateBranch),
                )),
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
            settings_group(
                tab.label(),
                None,
                section_action(tab, form.is_some(), on_action).map(IntoElement::into_any_element),
                form.map(IntoElement::into_any_element)
                    .into_iter()
                    .chain([management_rows(tab, &body, on_action).into_any_element()]),
            )
        }))
}
