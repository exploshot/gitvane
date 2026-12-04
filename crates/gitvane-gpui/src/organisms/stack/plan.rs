use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};
use gpui_base::v_flex;

use super::common::kind_button;
use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconButtonKind, IconName, action_click, badge,
    caps_title, compact_tab, edit_action, icon_button, meta_text, press, press_if, pressable,
    secondary_button, text_input,
};
use crate::copy;
use crate::element_ids::{
    STACK_PLAN_ADD_ID, STACK_PLAN_BACK_ID, STACK_PLAN_CONFIRMATION, STACK_PLAN_CREATE_ID,
    STACK_PLAN_DISCARD_ID, STACK_PLAN_NAME_ID, STACK_PLAN_PART_BRANCH, STACK_PLAN_PART_CHOICES,
    STACK_PLAN_PART_COMMITS, STACK_PLAN_PART_DOWN, STACK_PLAN_PART_PICKER, STACK_PLAN_PART_REMOVE,
    STACK_PLAN_PART_TITLE, STACK_PLAN_PART_UP, STACK_PLAN_SELECTOR, stack_plan_layer_id,
};
use crate::model::{
    PlanIssue, PlanLayerView, PlanSourceKind, StackPlanAction as Action, StackPlanView,
};
use crate::molecules::{labeled_input, radio_row};
use crate::organisms::discard_confirmation;
use crate::theme;

pub type PlanHandler = ActionHandler<Action>;

fn issue_line(issue: Option<PlanIssue>) -> Option<Div> {
    issue.map(|issue| meta_text(issue.line()).text_color(rgb(theme::palette().danger)))
}

fn source_tabs(layer: &PlanLayerView, index: usize, on_action: &PlanHandler) -> Div {
    div().flex().items_center().gap_1().children(PlanSourceKind::ALL.into_iter().map(|kind| {
        pressable(
            compact_tab(div().child(kind.label()), layer.kind == kind),
            stack_plan_layer_id(layer.id, kind.label()),
            press(action_click(on_action, Action::SetSource(index, kind))),
        )
    }))
}

fn branch_picker(layer: &PlanLayerView, index: usize, on_action: &PlanHandler) -> Div {
    let label = match layer.picked_branch.is_empty() {
        true => copy::STACK_PLAN_PICK_BRANCH,
        false => layer.picked_branch.as_str(),
    };
    v_flex()
        .gap_1()
        .child(pressable(
            compact_tab(div().child(SharedString::from(label.to_owned())), layer.picker_open),
            stack_plan_layer_id(layer.id, STACK_PLAN_PART_PICKER),
            press(action_click(on_action, Action::TogglePicker(index))),
        ))
        .children(layer.picker_open.then(|| {
            div()
                .id(SharedString::from(stack_plan_layer_id(layer.id, STACK_PLAN_PART_CHOICES)))
                .flex()
                .flex_col()
                .max_h(px(theme::STACK_PLAN_PICKER_MAX_HEIGHT_PX))
                .overflow_y_scroll()
                .children(layer.branch_choices.iter().map(|name| {
                    radio_row(
                        stack_plan_layer_id(layer.id, name).into(),
                        name.clone(),
                        None,
                        *name == layer.picked_branch,
                        Box::new(action_click(on_action, Action::PickBranch(index, name.clone()))),
                    )
                }))
        }))
}

fn commit_picker(layer: &PlanLayerView, index: usize, on_action: &PlanHandler) -> Div {
    v_flex().gap_1().child(meta_text(copy::STACK_PLAN_PICK_COMMITS)).child(
        div()
            .id(SharedString::from(stack_plan_layer_id(layer.id, STACK_PLAN_PART_COMMITS)))
            .flex()
            .flex_col()
            .max_h(px(theme::STACK_PLAN_PICKER_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .children(layer.commits.iter().map(|commit| {
                radio_row(
                    stack_plan_layer_id(layer.id, &commit.oid).into(),
                    commit.label.clone(),
                    None,
                    commit.selected,
                    Box::new(action_click(
                        on_action,
                        Action::ToggleCommit(index, commit.oid.clone()),
                    )),
                )
            })),
    )
}

fn layer_header(layer: &PlanLayerView, index: usize, on_action: &PlanHandler) -> Div {
    let (status, tone) = match layer.issue {
        None => (copy::STACK_PLAN_READY, BadgeTone::Success),
        Some(_) => (copy::STACK_PLAN_NEEDS_ATTENTION, BadgeTone::Warning),
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(caps_title(&copy::stack_plan_layer_label(layer.number)))
        .child(badge(status, tone))
        .child(div().flex_1())
        .child(icon_button(
            stack_plan_layer_id(layer.id, STACK_PLAN_PART_UP),
            IconName::ChevronUp,
            copy::STACK_PLAN_MOVE_UP,
            IconButtonKind::Compact,
            press_if(!layer.first, action_click(on_action, Action::MoveUp(index))),
        ))
        .child(icon_button(
            stack_plan_layer_id(layer.id, STACK_PLAN_PART_DOWN),
            IconName::ChevronDown,
            copy::STACK_PLAN_MOVE_DOWN,
            IconButtonKind::Compact,
            press_if(!layer.last, action_click(on_action, Action::MoveDown(index))),
        ))
        .child(icon_button(
            stack_plan_layer_id(layer.id, STACK_PLAN_PART_REMOVE),
            IconName::X,
            copy::STACK_PLAN_REMOVE_LAYER,
            IconButtonKind::Compact,
            press(action_click(on_action, Action::RemoveLayer(index))),
        ))
}

fn layer_card(layer: PlanLayerView, on_action: &PlanHandler) -> Div {
    let index = layer.number - 1;
    let palette = theme::palette();
    let named = layer.kind != PlanSourceKind::Existing;
    let shown_issue = layer.issue.filter(|_| layer.issue_shown);
    let source = match layer.kind {
        PlanSourceKind::Existing => branch_picker(&layer, index, on_action),
        PlanSourceKind::Commits => commit_picker(&layer, index, on_action),
        PlanSourceKind::Empty => v_flex(),
    };
    v_flex()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(palette.border))
        .child(layer_header(&layer, index, on_action))
        .child(source_tabs(&layer, index, on_action))
        .child(source)
        .children(named.then(|| {
            labeled_input(
                copy::STACK_PLAN_BRANCH_LABEL,
                text_input(
                    stack_plan_layer_id(layer.id, STACK_PLAN_PART_BRANCH),
                    &layer.branch_name,
                    copy::STACK_PLAN_BRANCH_PLACEHOLDER,
                    edit_action(on_action, move |text| Action::SetBranchName(index, text)),
                )
                .invalid(shown_issue.is_some()),
            )
            .max_w(px(theme::STACK_PLAN_MAX_WIDTH_PX))
        }))
        .child(
            labeled_input(
                copy::STACK_PLAN_TITLE_LABEL,
                text_input(
                    stack_plan_layer_id(layer.id, STACK_PLAN_PART_TITLE),
                    &layer.title,
                    copy::STACK_PLAN_TITLE_PLACEHOLDER,
                    edit_action(on_action, move |text| Action::SetTitle(index, text)),
                ),
            )
            .max_w(px(theme::STACK_PLAN_MAX_WIDTH_PX)),
        )
        .children(issue_line(shown_issue))
        .child(meta_text(copy::stack_plan_base_label(&layer.base)))
}

fn plan_header(view: &StackPlanView, on_action: &PlanHandler) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(secondary_button(
            STACK_PLAN_BACK_ID,
            copy::STACK_PLAN_BACK,
            action_click(on_action, Action::Close),
        ))
        .child(div().flex_1())
        .children((!view.ready).then(|| meta_text(copy::STACK_PLAN_NOT_READY)))
        .child(secondary_button(
            STACK_PLAN_DISCARD_ID,
            copy::STACK_PLAN_DISCARD,
            action_click(on_action, Action::RequestDiscard),
        ))
        .child(kind_button(
            match view.ready {
                true => ButtonKind::Primary,
                false => ButtonKind::Secondary,
            },
            STACK_PLAN_CREATE_ID,
            copy::STACK_ACTION_CREATE,
            press_if(!view.creating, action_click(on_action, Action::Create)),
        ))
}

pub fn stack_plan_surface(view: StackPlanView, on_action: &PlanHandler) -> Stateful<Div> {
    let header = plan_header(&view, on_action);
    let StackPlanView { name, name_issue, layers, confirming_discard, .. } = view;
    v_flex()
        .id(STACK_PLAN_SELECTOR)
        .debug_selector(|| STACK_PLAN_SELECTOR.to_owned())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .min_w_0()
        .gap_2()
        .child(header)
        .children(confirming_discard.then(|| {
            discard_confirmation(
                STACK_PLAN_CONFIRMATION,
                copy::STACK_PLAN_DISCARD_TITLE,
                copy::STACK_PLAN_DISCARD_SUBJECT,
                copy::STACK_PLAN_DISCARD_WARNING,
                copy::STACK_PLAN_DISCARD,
                Box::new(action_click(on_action, Action::ConfirmDiscard)),
                Box::new(action_click(on_action, Action::CancelDiscard)),
            )
        }))
        .child(
            labeled_input(
                copy::STACK_PLAN_NAME_LABEL,
                text_input(
                    STACK_PLAN_NAME_ID,
                    &name,
                    copy::STACK_NAME_PLACEHOLDER,
                    edit_action(on_action, Action::SetName),
                )
                .invalid(name_issue.is_some()),
            )
            .max_w(px(theme::STACK_PLAN_MAX_WIDTH_PX)),
        )
        .children(issue_line(name_issue))
        .children(layers.into_iter().map(|layer| layer_card(layer, on_action)))
        .child(secondary_button(
            STACK_PLAN_ADD_ID,
            copy::STACK_PLAN_ADD_LAYER,
            action_click(on_action, Action::AddLayer),
        ))
}
