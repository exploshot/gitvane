use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, Stateful, div};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_press_if, button, section_title, toggle,
};
use crate::copy;
use crate::element_ids::{
    SWITCH_DIALOG_BODY_ID, SWITCH_DIALOG_CANCEL_ID, SWITCH_DIALOG_CARRY_ID,
    SWITCH_DIALOG_NOTICE_ID, SWITCH_DIALOG_SELECTOR, SWITCH_DIALOG_STASH_RETURN_ID,
    SWITCH_DIALOG_STASH_SWITCH_ID, SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID,
};
use crate::model::{SwitchDialogAction, SwitchDialogOperation, SwitchDialogState};
use crate::molecules::option_row;
use crate::organisms::{ModalSections, ModalShell, modal_bar, modal_footer, modal_shell};
use crate::theme::{self, ThemeStyle};
use shared_types::SwitchChangesChoice;

pub type SwitchDialogHandler = ActionHandler<SwitchDialogAction>;

pub fn switch_dialog(
    state: &SwitchDialogState,
    focus: &FocusHandle,
    on_action: &SwitchDialogHandler,
) -> AnyElement {
    let close = Rc::clone(on_action);
    modal_shell(
        &ModalShell {
            selector: SWITCH_DIALOG_SELECTOR,
            width_px: theme::SWITCH_DIALOG_WIDTH_PX,
            height_px: theme::SWITCH_DIALOG_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: modal_bar().child(
                div().type_primary().font_weight(gpui::FontWeight::SEMIBOLD).child(state.title()),
            ),
            toolbar: div().px_3().h_6().flex_none().children(state.head_moved.then(|| {
                div()
                    .debug_selector(|| SWITCH_DIALOG_NOTICE_ID.to_owned())
                    .type_secondary()
                    .child(copy::SWITCH_DIALOG_HEAD_MOVED)
            })),
            body: body(state, on_action),
            footer: footer(state, on_action),
        },
        move |_: &KeyDownEvent, _, cx| close(SwitchDialogAction::Cancel, cx),
    )
}

fn file_section(label: &'static str, paths: &[String], hint: Option<&'static str>) -> Option<Div> {
    if paths.is_empty() {
        return None;
    }
    Some(
        v_flex()
            .gap_1()
            .px_3()
            .pb_2()
            .child(section_title(label))
            .children(paths.iter().map(|path| div().type_secondary().child(path.clone())))
            .children(hint.map(|hint| div().type_secondary().child(hint))),
    )
}

fn untracked_consent(state: &SwitchDialogState, on_action: &SwitchDialogHandler) -> Option<Div> {
    if state.untracked.is_empty() {
        return None;
    }
    Some(
        v_flex()
            .gap_1()
            .px_3()
            .pb_2()
            .child(option_row(
                copy::switch_dialog_untracked_checkbox(state.untracked.len()),
                toggle(
                    SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID,
                    state.agree_stash_untracked,
                    action_press_if(
                        !state.busy,
                        on_action,
                        SwitchDialogAction::ToggleUntrackedConsent,
                    ),
                )
                .debug_selector(|| SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID.to_owned()),
            ))
            .child(
                div().h_6().flex_none().children(
                    (!state.agree_stash_untracked).then(|| {
                        div().type_secondary().child(copy::SWITCH_DIALOG_UNTRACKED_REQUIRED)
                    }),
                ),
            ),
    )
}

fn body(state: &SwitchDialogState, on_action: &SwitchDialogHandler) -> Div {
    let head_hint = if state.head_oid.is_none() {
        Some(copy::SWITCH_DIALOG_UNBORN)
    } else if state.head_branch.is_none()
        && matches!(state.operation, SwitchDialogOperation::Checkout)
    {
        Some(copy::SWITCH_DIALOG_DETACHED)
    } else {
        None
    };
    v_flex()
        .flex_1()
        .min_h_0()
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .gap_1()
                .scroll_y(SWITCH_DIALOG_BODY_ID)
                .children(file_section(
                    copy::SWITCH_DIALOG_TRACKED_HEADER,
                    &state.tracked,
                    Some(copy::SWITCH_DIALOG_TRACKED_HINT),
                ))
                .children(file_section(
                    copy::SWITCH_DIALOG_UNTRACKED_HEADER,
                    &state.untracked,
                    None,
                ))
                .children(file_section(
                    copy::SWITCH_DIALOG_IGNORED_HEADER,
                    &state.ignored,
                    Some(copy::SWITCH_DIALOG_IGNORED_HINT),
                )),
        )
        .children(untracked_consent(state, on_action))
        .child(
            div()
                .px_3()
                .h_6()
                .flex_none()
                .children(head_hint.map(|hint| div().type_secondary().child(hint))),
        )
}

fn choice_button(
    id: &'static str,
    label: &'static str,
    choice: SwitchChangesChoice,
    state: &SwitchDialogState,
    on_action: &SwitchDialogHandler,
) -> Stateful<Div> {
    let enabled = !state.busy && state.choice_enabled(choice);
    button(
        ButtonKind::Secondary,
        id,
        label,
        action_press_if(enabled, on_action, SwitchDialogAction::Choose(choice)),
    )
}

fn footer(state: &SwitchDialogState, on_action: &SwitchDialogHandler) -> Div {
    modal_footer()
        .children((state.ignored.is_empty()).then(|| {
            div()
                .flex()
                .gap_2()
                .children(state.carry_available.then(|| {
                    choice_button(
                        SWITCH_DIALOG_CARRY_ID,
                        copy::SWITCH_DIALOG_CARRY,
                        SwitchChangesChoice::Carry,
                        state,
                        on_action,
                    )
                }))
                .children(matches!(state.operation, SwitchDialogOperation::Checkout).then(|| {
                    choice_button(
                        SWITCH_DIALOG_STASH_RETURN_ID,
                        state.stash_label(true),
                        SwitchChangesChoice::StashAndReturn,
                        state,
                        on_action,
                    )
                }))
                .child(choice_button(
                    SWITCH_DIALOG_STASH_SWITCH_ID,
                    state.stash_label(false),
                    SwitchChangesChoice::StashAndSwitch,
                    state,
                    on_action,
                ))
        }))
        .child(div().flex_1())
        .child(button(
            ButtonKind::Secondary,
            SWITCH_DIALOG_CANCEL_ID,
            copy::SWITCH_DIALOG_CANCEL,
            action_press_if(!state.busy, on_action, SwitchDialogAction::Cancel),
        ))
}
