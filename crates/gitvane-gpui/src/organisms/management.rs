use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, FocusHandle, KeyDownEvent, SharedString, Stateful, Window, div, px, rgb,
};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ClickHandler, ScrollRegion, TooltipExt, action_click,
    action_press, badge, button, edit_action, press, secondary_button, section_title,
    skeleton_block, text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    ConfirmationIds, DISCARD_CONFIRMATION, ISSUE_BRANCH_CONFIRMATION, ISSUE_BRANCH_CURRENT_ID,
    KEY_DOWN, KEY_UP, MANAGEMENT_CANCEL_ID, MANAGEMENT_CLOSE_ID, MANAGEMENT_DIALOG_SELECTOR,
    MANAGEMENT_HEALTH_BASE_ID, MANAGEMENT_HEALTH_HEADER_SELECTOR, MANAGEMENT_OPTION_ID,
    MANAGEMENT_PAGE_SCROLL_ID, MANAGEMENT_PANEL_SELECTOR, MANAGEMENT_REFRESH_ID,
    MANAGEMENT_REMOTE_ADD_ID, MANAGEMENT_SECONDARY_ID, MANAGEMENT_SUBMIT_ID,
    MANAGEMENT_SUBMODULE_ADD_ID, MANAGEMENT_SUBTREE_FORM_ID, MANAGEMENT_SUBTREES_INCOMPLETE_ID,
    SETTINGS_NAV_LIST_ID, management_action_id, management_field_id,
    management_health_base_item_id, management_notice_selector, management_row_id,
    management_tab_id,
};
use crate::model::{
    ConsequenceView, DraftEdit, HealthTableRow, ManagementAction, ManagementBody,
    ManagementConfirmation, ManagementInput, ManagementRow, ManagementTab,
};
use crate::molecules::{
    PickerRow, action_cells, action_row, empty_state, field_row, fill_list, option_row,
    picker_dropdown,
};
use crate::organisms::modal_overlay::{FormDialog, form_dialog};
use crate::organisms::{
    ModalSections, ModalShell, labelled_confirmation, modal_bar, modal_footer, modal_shell,
    modal_title_bar, scrim_modal, settings_tree_frame, settings_tree_row,
};
use crate::theme::{self, ThemeStyle};

pub type ManagementHandler = ActionHandler<ManagementAction>;

pub struct ManagementForm<'a> {
    pub spec: ManagementInput,
    pub drafts: &'a [String],
    pub option_enabled: bool,
}

pub struct ManagementContent<'a> {
    pub tab: ManagementTab,
    pub body: &'a ManagementBody,
    pub picker: Option<Div>,
    pub form: Option<Div>,
}

pub struct ManagementPage {
    pub toolbar: Div,
    pub body: Div,
    pub footer: Div,
}

fn navigation(active: ManagementTab, on_action: &ManagementHandler) -> Div {
    let last = ManagementTab::ALL.len() - 1;
    let rows = ManagementTab::ALL.into_iter().enumerate().map(|(index, tab)| {
        settings_tree_row(
            management_tab_id(tab.slug()),
            tab.label(),
            active == tab,
            None,
            action_press(on_action, ManagementAction::Open(tab)),
        )
        .on_key_down(move |event, window, cx| {
            match event.keystroke.key.as_str() {
                KEY_UP if index > 0 => window.focus_prev(cx),
                KEY_DOWN if index < last => window.focus_next(cx),
                _ => return,
            }
            cx.stop_propagation();
        })
        .into_any_element()
    });
    let shown = ManagementTab::ALL.iter().position(|tab| *tab == active);
    settings_tree_frame().child(fill_list(SETTINGS_NAV_LIST_ID, rows.collect(), shown))
}

pub fn manage_modal(
    tab: ManagementTab,
    badges: Vec<Div>,
    page: ManagementPage,
    focus: &FocusHandle,
    on_action: &ManagementHandler,
    on_escape: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let close = press(action_click(on_action, ManagementAction::Close));
    let body = gpui_base::h_flex()
        .items_stretch()
        .flex_1()
        .min_h_0()
        .child(navigation(tab, on_action))
        .child(v_flex().flex_1().min_w_0().min_h_0().child(page.toolbar).child(page.body));
    modal_shell(
        &ModalShell {
            selector: MANAGEMENT_PANEL_SELECTOR,
            width_px: theme::PAGE_MODAL_WIDTH_PX,
            height_px: theme::PAGE_MODAL_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: modal_title_bar(
                copy::MANAGE_REPOSITORY,
                badges,
                MANAGEMENT_CLOSE_ID,
                copy::MANAGE_CLOSE,
                close,
            ),
            toolbar: div(),
            body,
            footer: page.footer,
        },
        on_escape,
    )
}

pub fn management_page(
    content: ManagementContent<'_>,
    on_action: &ManagementHandler,
) -> ManagementPage {
    let ManagementContent { tab, body, picker, form } = content;
    let toolbar = modal_bar()
        .child(section_title(tab.label()).flex_1())
        .children(section_actions(tab, on_action));
    let scrolled = layout::column(layout::NORMAL)
        .p_3()
        .children(picker)
        .children(form)
        .child(management_rows(tab, body, on_action));
    let body = v_flex()
        .flex_1()
        .min_h_0()
        .child(scrolled.flex_1().min_h_0().scroll_y((MANAGEMENT_PAGE_SCROLL_ID, tab as usize)));
    ManagementPage { toolbar, body, footer: modal_footer() }
}

pub fn management_dialog(
    title: &'static str,
    form: ManagementForm,
    focus: &FocusHandle,
    on_action: &ManagementHandler,
    on_edit: &ActionHandler<DraftEdit>,
) -> AnyElement {
    let spec = form.spec;
    form_dialog(
        FormDialog {
            selector: MANAGEMENT_DIALOG_SELECTOR,
            title,
            body: v_flex().children(form_fields(&form, on_action, on_edit)),
            submit: secondary_button(
                MANAGEMENT_SUBMIT_ID,
                spec.submit_label,
                action_click(on_action, spec.submit),
            ),
            cancel: secondary_button(
                MANAGEMENT_CANCEL_ID,
                copy::CANCEL,
                action_click(on_action, ManagementAction::CloseForm),
            ),
        },
        focus,
        on_action,
        ManagementAction::CloseForm,
    )
}

fn section_actions(tab: ManagementTab, on_action: &ManagementHandler) -> Vec<Stateful<Div>> {
    let action = |id, label, action| text_action(id, label, press(action_click(on_action, action)));
    match tab {
        ManagementTab::Submodules => vec![
            action(
                MANAGEMENT_SUBMODULE_ADD_ID,
                copy::SUBMODULE_ADD,
                ManagementAction::OpenSubmoduleAdd,
            ),
            action(
                MANAGEMENT_REFRESH_ID,
                copy::MANAGEMENT_REFRESH,
                ManagementAction::RefreshSubmodules,
            ),
        ],
        ManagementTab::Subtrees => vec![action(
            MANAGEMENT_SUBTREE_FORM_ID,
            copy::ACTION_ADD_SUBTREE,
            ManagementAction::ToggleSubtreeForm,
        )],
        ManagementTab::Remotes => vec![action(
            MANAGEMENT_REMOTE_ADD_ID,
            copy::REMOTE_ADD,
            ManagementAction::OpenRemoteAdd,
        )],
        _ => Vec::new(),
    }
}

fn action_rows(tab: ManagementTab, rows: &[ManagementRow], on_action: &ManagementHandler) -> Div {
    let scope = tab.slug();
    layout::column(layout::COMPACT).children(rows.iter().enumerate().map(|(index, entry)| {
        action_row(
            management_row_id(scope, index),
            &entry.label,
            &entry.detail,
            &entry.actions,
            |label| management_action_id(index, label),
            on_action,
            true,
        )
    }))
}

const HEALTH_ROW_ID_OFFSET: usize = 1;

fn health_cell(width: f32, text: SharedString) -> Div {
    div().w(px(width)).flex_none().truncate().child(text)
}

fn health_line(label: SharedString, status: SharedString, numbers: [SharedString; 4]) -> Div {
    layout::column(layout::COMPACT)
        .child(
            layout::inline(layout::NORMAL)
                .child(layout::flexible().truncate().child(label))
                .child(health_cell(theme::HEALTH_STATUS_WIDTH_PX, status).text_right()),
        )
        .child(
            layout::inline(layout::NORMAL).justify_end().children(
                numbers
                    .into_iter()
                    .map(|text| health_cell(theme::HEALTH_NUMBER_WIDTH_PX, text).text_right()),
            ),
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
    .type_secondary()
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
        .type_primary()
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
        .children((!cells.is_empty()).then(|| layout::wrap(layout::LOOSE).children(cells)))
}

fn health_table(
    tab: ManagementTab,
    controls: &ManagementRow,
    rows: &[HealthTableRow],
    on_action: &ManagementHandler,
) -> Div {
    let scope = tab.slug();
    layout::column(layout::COMPACT)
        .child(action_rows(tab, std::slice::from_ref(controls), on_action))
        .child(health_header())
        .children(
            rows.iter()
                .enumerate()
                .map(|(index, row)| health_table_row(scope, index, row, on_action)),
        )
}

fn management_rows(
    tab: ManagementTab,
    body: &ManagementBody,
    on_action: &ManagementHandler,
) -> Div {
    let scope = tab.slug();
    match body {
        ManagementBody::Loading => skeleton_block(&theme::PR_SKELETON_ROW_WIDTHS),
        ManagementBody::Notice(line) => {
            div().child(empty_state(*line, None, management_notice_selector(scope)))
        }
        ManagementBody::Rows(rows) => action_rows(tab, rows, on_action),
        ManagementBody::Health { controls, rows } => health_table(tab, controls, rows, on_action),
        ManagementBody::Incomplete(rows) => layout::column(layout::COMPACT)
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
    let handler = Rc::clone(on_action);
    let on_open: ActionHandler<bool> =
        Rc::new(move |open, cx| handler(ManagementAction::SetHealthBaseMenu(open), cx));
    let handler = Rc::clone(on_action);
    let on_pick: ActionHandler<usize> =
        Rc::new(move |index, cx| handler(ManagementAction::PickHealthBase(index), cx));
    let rows = choices.map(|choices| {
        choices
            .iter()
            .enumerate()
            .map(|(index, (name, _))| PickerRow {
                id: management_health_base_item_id(index),
                label: SharedString::from(name.clone()),
            })
            .collect()
    });
    picker_dropdown(MANAGEMENT_HEALTH_BASE_ID.into(), label.into(), rows, &on_open, &on_pick)
}

fn form_fields(
    form: &ManagementForm,
    on_action: &ManagementHandler,
    on_edit: &ActionHandler<DraftEdit>,
) -> Vec<AnyElement> {
    let ManagementForm { spec, drafts, option_enabled } = form;
    let fields =
        spec.fields.iter().zip(drafts.iter()).enumerate().map(|(index, (field, draft))| {
            let id = SharedString::from(management_field_id(index));
            let input = text_input(
                id.clone(),
                draft,
                field.placeholder,
                edit_action(on_edit, move |text| DraftEdit { index, text }),
            )
            .on_enter_action(on_action, spec.submit)
            .autofocus(
                index == 0
                    && matches!(
                        spec.submit,
                        ManagementAction::SubmitRemote
                            | ManagementAction::AddSubtree
                            | ManagementAction::SubmitSubtree
                    ),
            );
            field_row(id, field.label, input).into_any_element()
        });
    let option = spec.option_label.map(|label| {
        option_row(
            label,
            toggle(
                MANAGEMENT_OPTION_ID,
                *option_enabled,
                press(action_click(on_action, ManagementAction::ToggleOption)),
            ),
        )
        .into_any_element()
    });
    fields.chain(option).collect()
}

pub fn management_form(
    form: ManagementForm,
    shell: Div,
    on_action: &ManagementHandler,
    on_edit: &ActionHandler<DraftEdit>,
) -> Div {
    let spec = form.spec;
    shell.flex().flex_col().gap_2().children(form_fields(&form, on_action, on_edit)).child(
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_2()
            .children(spec.secondary.iter().enumerate().map(|(index, (label, action))| {
                secondary_button(
                    (MANAGEMENT_SECONDARY_ID, index),
                    *label,
                    action_click(on_action, *action),
                )
                .flex_shrink_0()
            }))
            .child(
                secondary_button(
                    MANAGEMENT_SUBMIT_ID,
                    spec.submit_label,
                    action_click(on_action, spec.submit),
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
    labelled_confirmation(
        DISCARD_CONFIRMATION,
        text,
        consequence,
        (ButtonKind::Danger, copy::CANCEL, None),
        true,
        on_confirm,
        on_cancel,
    )
}

pub fn agreement_card(
    ids: ConfirmationIds,
    text: &ManagementConfirmation,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    labelled_confirmation(
        ids,
        text,
        &ConsequenceView::none(),
        (ButtonKind::Primary, copy::CANCEL, None),
        true,
        on_confirm,
        on_cancel,
    )
}

pub fn issue_branch_panel(
    text: &ManagementConfirmation,
    from_current: Option<ClickHandler>,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    let alternative = from_current.map(|on_click| {
        let label = copy::ISSUE_BRANCH_FROM_CURRENT;
        button(ButtonKind::Secondary, ISSUE_BRANCH_CURRENT_ID, label, Some(on_click))
            .into_any_element()
    });
    labelled_confirmation(
        ISSUE_BRANCH_CONFIRMATION,
        text,
        &ConsequenceView::none(),
        (ButtonKind::Primary, copy::CANCEL, alternative),
        true,
        on_confirm,
        on_cancel,
    )
}

pub fn management_confirmation(
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    on_action: &ManagementHandler,
) -> AnyElement {
    scrim_modal(confirmation_card(
        text,
        consequence,
        Box::new(action_click(on_action, ManagementAction::Confirm)),
        Box::new(action_click(on_action, ManagementAction::Cancel)),
    ))
}
