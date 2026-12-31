use crate::molecules::content_layout as layout;
use crate::organisms::modal_around;
use crate::symbols;
use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};
use gpui_base::v_flex;
use gpui_component::scroll::Scrollable;

use super::common::kind_button;
use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconButtonKind, IconName, ScrollRegion, TextInput,
    action_click, badge, caps_title, compact_tab, edit_action, icon_button, meta_text, press,
    press_if, pressable, secondary_button, text_input,
};
use crate::copy;
use crate::element_ids::{
    STACK_PLAN_ADD_ID, STACK_PLAN_BACK_ID, STACK_PLAN_CONFIRMATION, STACK_PLAN_CREATE_ID,
    STACK_PLAN_DISCARD_ID, STACK_PLAN_NAME_ID, STACK_PLAN_PART_BRANCH, STACK_PLAN_PART_COMMITS,
    STACK_PLAN_PART_DOWN, STACK_PLAN_PART_PICKER, STACK_PLAN_PART_REMOVE, STACK_PLAN_PART_TITLE,
    STACK_PLAN_PART_UP, STACK_PLAN_SELECTOR, stack_plan_layer_id,
};
use crate::model::{PlanLayerView, PlanSourceKind, StackPlanAction as Action, StackPlanView};
use crate::molecules::{PickerRow, labeled_input, outlined_card, picker_dropdown, radio_row};
use crate::organisms::discard_confirmation;
use crate::theme;

pub type PlanHandler = ActionHandler<Action>;

fn issue_line(issue: Option<&'static str>) -> Option<Div> {
    issue.map(|line| meta_text(line).text_color(rgb(theme::palette().danger)))
}

fn source_tabs(layer: &PlanLayerView, index: usize, on_action: &PlanHandler) -> Div {
    layout::inline(layout::COMPACT).children(PlanSourceKind::ALL.into_iter().map(|kind| {
        pressable(
            compact_tab(div().child(kind.label()), layer.kind == kind),
            stack_plan_layer_id(layer.id, kind.label()),
            press(action_click(on_action, Action::SetSource(index, kind))),
        )
    }))
}

fn branch_picker(layer: &PlanLayerView, index: usize, on_action: &PlanHandler) -> Div {
    let label = match layer.picked_branch.is_empty() {
        true => copy::STACK_PLAN_PICK_BRANCH.as_str(),
        false => layer.picked_branch.as_str(),
    };
    let handler = Rc::clone(on_action);
    let open = layer.picker_open;
    let on_open: ActionHandler<bool> = Rc::new(move |wanted, cx| {
        if wanted != open {
            handler(Action::TogglePicker(index), cx)
        }
    });
    let handler = Rc::clone(on_action);
    let choices = Rc::clone(&layer.branch_choices);
    let on_pick: ActionHandler<usize> = Rc::new(move |picked, cx| {
        if let Some(name) = choices.get(picked) {
            handler(Action::PickBranch(index, name.clone()), cx)
        }
    });
    let rows = open.then(|| {
        layer
            .branch_choices
            .iter()
            .map(|name| PickerRow {
                id: stack_plan_layer_id(layer.id, name).into(),
                label: name.clone().into(),
            })
            .collect()
    });
    picker_dropdown(
        stack_plan_layer_id(layer.id, STACK_PLAN_PART_PICKER).into(),
        SharedString::from(label.to_owned()),
        rows,
        &on_open,
        &on_pick,
    )
}

fn commit_picker(layer: &PlanLayerView, index: usize, on_action: &PlanHandler) -> Div {
    layout::column(layout::COMPACT).child(meta_text(copy::STACK_PLAN_PICK_COMMITS)).child(
        gpui_base::v_flex()
            .max_h(px(theme::STACK_PLAN_PICKER_MAX_HEIGHT_PX))
            .scroll_y_fit(SharedString::from(stack_plan_layer_id(
                layer.id,
                STACK_PLAN_PART_COMMITS,
            )))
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
    let (status, tone) = match layer.attention {
        false => (copy::STACK_PLAN_READY, BadgeTone::Success),
        true => (copy::STACK_PLAN_NEEDS_ATTENTION, BadgeTone::Warning),
    };
    layout::inline(layout::NORMAL)
        .child(caps_title(copy::stack_plan_layer_label(layer.number)))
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

fn plan_input(label: impl Into<Caption>, input: TextInput) -> Div {
    let label: Caption = label.into();
    labeled_input(label, input).max_w(px(theme::STACK_PLAN_MAX_WIDTH_PX))
}

fn layer_card(layer: PlanLayerView, on_action: &PlanHandler) -> Div {
    let index = layer.number - 1;
    let named = layer.kind != PlanSourceKind::Existing;
    let source = match layer.kind {
        PlanSourceKind::Existing => branch_picker(&layer, index, on_action),
        PlanSourceKind::Commits => commit_picker(&layer, index, on_action),
        PlanSourceKind::Empty => v_flex(),
    };
    outlined_card()
        .gap_2()
        .p_3()
        .child(layer_header(&layer, index, on_action))
        .child(source_tabs(&layer, index, on_action))
        .child(source)
        .children(named.then(|| {
            plan_input(
                copy::STACK_PLAN_BRANCH_LABEL,
                text_input(
                    stack_plan_layer_id(layer.id, STACK_PLAN_PART_BRANCH),
                    &layer.branch_name,
                    symbols::STACK_PLAN_BRANCH_PLACEHOLDER,
                    edit_action(on_action, move |text| Action::SetBranchName(index, text)),
                )
                .invalid(layer.issue.is_some()),
            )
        }))
        .child(plan_input(
            copy::STACK_PLAN_TITLE_LABEL,
            text_input(
                stack_plan_layer_id(layer.id, STACK_PLAN_PART_TITLE),
                &layer.title,
                copy::STACK_PLAN_TITLE_PLACEHOLDER,
                edit_action(on_action, move |text| Action::SetTitle(index, text)),
            ),
        ))
        .children(issue_line(layer.issue))
        .child(meta_text(copy::stack_plan_base_label(&layer.base)))
}

fn plan_header(view: &StackPlanView, on_action: &PlanHandler) -> Div {
    layout::inline(layout::NORMAL)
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

pub fn stack_plan_surface(view: StackPlanView, on_action: &PlanHandler) -> Scrollable<Div> {
    let header = plan_header(&view, on_action);
    let StackPlanView { name, name_issue, layers, confirming_discard, .. } = view;
    v_flex()
        .debug_selector(|| STACK_PLAN_SELECTOR.to_owned())
        .flex_1()
        .min_h_0()
        .scroll_y(STACK_PLAN_SELECTOR)
        .min_w_0()
        .gap_2()
        .child(header)
        .children(confirming_discard.then(|| {
            modal_around(discard_confirmation(
                STACK_PLAN_CONFIRMATION,
                copy::STACK_PLAN_DISCARD_TITLE.as_str(),
                copy::STACK_PLAN_DISCARD_SUBJECT.as_str(),
                copy::STACK_PLAN_DISCARD_WARNING.as_str(),
                copy::STACK_PLAN_DISCARD.as_str(),
                Box::new(action_click(on_action, Action::ConfirmDiscard)),
                Box::new(action_click(on_action, Action::CancelDiscard)),
            ))
            .show()
        }))
        .child(plan_input(
            copy::STACK_PLAN_NAME_LABEL,
            text_input(
                STACK_PLAN_NAME_ID,
                &name,
                copy::STACK_NAME_PLACEHOLDER,
                edit_action(on_action, Action::SetName),
            )
            .invalid(name_issue.is_some()),
        ))
        .children(issue_line(name_issue))
        .children(layers.into_iter().map(|layer| layer_card(layer, on_action)))
        .child(secondary_button(
            STACK_PLAN_ADD_ID,
            copy::STACK_PLAN_ADD_LAYER,
            action_click(on_action, Action::AddLayer),
        ))
}
