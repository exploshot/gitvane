use gpui::prelude::*;
use gpui::{AnyElement, FocusHandle, ScrollHandle, div, px};
use gpui_base::{h_flex, v_flex};
use shared_types::TrackerProject;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, action_click, action_press, button, edit_action,
    meta_text, press_if, scrolled_rows, soft_badge, tab_reachable, text_input, toggle,
    virtual_list,
};
use crate::copy;
use crate::element_ids::{
    PROJECT_PICKER_CANCEL_ID, PROJECT_PICKER_EMPTY_SELECTOR, PROJECT_PICKER_LIST_ID,
    PROJECT_PICKER_SAVE_ID, PROJECT_PICKER_SEARCH_ID, PROJECT_PICKER_SELECTOR, project_row_id,
};
use crate::model::{ProjectPicker, ProjectPickerAction};
use crate::molecules::empty_state;
use crate::organisms::{modal, skeleton_rows};
use crate::theme;

fn project_row(
    picker: &ProjectPicker,
    index: usize,
    (project, suggested): (&TrackerProject, bool),
    on_action: &ActionHandler<ProjectPickerAction>,
) -> AnyElement {
    let chosen = picker.is_chosen(&project.key);
    let click = action_click(on_action, ProjectPickerAction::Toggle(project.key.clone()));
    h_flex()
        .h(px(theme::sized(theme::ROW_H_PX)))
        .items_center()
        .gap_2()
        .child(tab_reachable(toggle(
            project_row_id(index),
            chosen,
            press_if(chosen || !picker.full(), click),
        )))
        .child(meta_text(project.key.clone()))
        .child(div().flex_1().min_w_0().truncate().child(project.name.clone()))
        .children(suggested.then(|| soft_badge(copy::COMMON_SUGGESTED, BadgeTone::Info)))
        .into_any_element()
}

fn list(
    picker: &ProjectPicker,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<ProjectPickerAction>,
) -> AnyElement {
    let visible = picker.visible();
    if visible.is_empty() {
        return if picker.loading() {
            skeleton_rows(theme::PR_SKELETON_ROWS).into_any_element()
        } else {
            empty_state(copy::PROJECTS_EMPTY, None, PROJECT_PICKER_EMPTY_SELECTOR)
                .into_any_element()
        };
    }
    let row_height = theme::sized(theme::ROW_H_PX);
    let window = scrolled_rows(scroll, visible.len(), row_height);
    let shown = window
        .clone()
        .filter_map(|index| {
            visible.get(index).map(|row| project_row(picker, index, *row, on_action))
        })
        .collect();
    virtual_list(PROJECT_PICKER_LIST_ID, scroll, visible.len(), window, row_height, shown)
        .into_any_element()
}

pub fn project_picker(
    picker: &ProjectPicker,
    scroll: &ScrollHandle,
    focus: &FocusHandle,
    on_action: &ActionHandler<ProjectPickerAction>,
) -> AnyElement {
    let search = text_input(
        PROJECT_PICKER_SEARCH_ID,
        picker.query(),
        copy::PROJECTS_SEARCH_PLACEHOLDER,
        edit_action(on_action, ProjectPickerAction::Search),
    )
    .autofocus(true)
    .tab_navigates();
    let body = v_flex()
        .gap_2()
        .child(search)
        .child(v_flex().h(px(theme::FORGE_LIST_HEIGHT_PX)).child(list(picker, scroll, on_action)))
        .child(meta_text(copy::projects_chosen(picker.chosen().len())));
    modal(PROJECT_PICKER_SELECTOR, focus)
        .size(theme::FORM_DIALOG_WIDTH_PX, theme::RELEASE_DIALOG_HEIGHT_PX)
        .title(copy::PROJECTS_CHOOSE)
        .body(body)
        .cancel(
            on_action,
            [PROJECT_PICKER_CANCEL_ID, copy::COMMON_CANCEL.as_str()],
            ProjectPickerAction::Close,
            button(
                ButtonKind::Primary,
                PROJECT_PICKER_SAVE_ID,
                copy::COMMON_SAVE,
                action_press(on_action, ProjectPickerAction::Save),
            ),
        )
        .show()
}
