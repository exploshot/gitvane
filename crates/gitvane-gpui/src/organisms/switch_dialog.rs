use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, Stateful, div, px};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_press_if, button, section_title, toggle,
};
use crate::copy;
use crate::element_ids::{
    SWITCH_DIALOG_CANCEL_ID, SWITCH_DIALOG_CARRY_ID, SWITCH_DIALOG_IGNORED_LIST_ID,
    SWITCH_DIALOG_SELECTOR, SWITCH_DIALOG_STASH_RETURN_ID, SWITCH_DIALOG_STASH_SWITCH_ID,
    SWITCH_DIALOG_TRACKED_LIST_ID, SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID,
    SWITCH_DIALOG_UNTRACKED_LIST_ID,
};
use crate::model::{SwitchDialogAction, SwitchDialogState};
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
            header: header(state),
            toolbar: div(),
            body: body(state, on_action),
            footer: footer(state, on_action),
        },
        move |_: &KeyDownEvent, _, cx| close(SwitchDialogAction::Cancel, cx),
    )
}

fn header(state: &SwitchDialogState) -> Div {
    v_flex().child(
        modal_bar().child(
            div()
                .type_primary()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(copy::switch_dialog_title(&state.target)),
        ),
    )
}

fn file_section(id: &'static str, label: &'static str, paths: &[String]) -> Option<Div> {
    if paths.is_empty() {
        return None;
    }
    Some(
        v_flex().gap_1().px_3().pb_2().child(section_title(label)).child(
            v_flex()
                .max_h(px(theme::SWITCH_DIALOG_FILE_LIST_HEIGHT_PX))
                .scroll_y_fit(id)
                .children(paths.iter().map(|path| div().type_secondary().child(path.clone()))),
        ),
    )
}

fn ignored_section(state: &SwitchDialogState) -> Option<Div> {
    if state.ignored.is_empty() {
        return None;
    }
    Some(
        file_section(
            SWITCH_DIALOG_IGNORED_LIST_ID,
            copy::SWITCH_DIALOG_IGNORED_HEADER,
            &state.ignored,
        )?
        .child(div().type_secondary().child(copy::SWITCH_DIALOG_IGNORED_HINT)),
    )
}

fn untracked_consent(state: &SwitchDialogState, on_action: &SwitchDialogHandler) -> Option<Div> {
    if !state.needs_untracked_consent() {
        return None;
    }
    Some(
        v_flex()
            .gap_1()
            .px_3()
            .pb_2()
            .child(option_row(
                copy::SWITCH_DIALOG_UNTRACKED_CHECKBOX,
                toggle(
                    SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID,
                    state.agree_stash_untracked,
                    action_press_if(
                        !state.busy,
                        on_action,
                        SwitchDialogAction::ToggleUntrackedConsent,
                    ),
                ),
            ))
            .children(
                (!state.agree_stash_untracked)
                    .then(|| div().type_secondary().child(copy::SWITCH_DIALOG_UNTRACKED_REQUIRED)),
            ),
    )
}

fn body(state: &SwitchDialogState, on_action: &SwitchDialogHandler) -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .gap_1()
        .children(file_section(
            SWITCH_DIALOG_TRACKED_LIST_ID,
            copy::SWITCH_DIALOG_TRACKED_HEADER,
            &state.tracked,
        ))
        .children(file_section(
            SWITCH_DIALOG_UNTRACKED_LIST_ID,
            copy::SWITCH_DIALOG_UNTRACKED_HEADER,
            &state.untracked,
        ))
        .children(ignored_section(state))
        .children(untracked_consent(state, on_action))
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
        .children((!state.blocked_by_ignored()).then(|| {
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
                .child(choice_button(
                    SWITCH_DIALOG_STASH_RETURN_ID,
                    copy::SWITCH_DIALOG_STASH_RETURN,
                    SwitchChangesChoice::StashAndReturn,
                    state,
                    on_action,
                ))
                .child(choice_button(
                    SWITCH_DIALOG_STASH_SWITCH_ID,
                    copy::SWITCH_DIALOG_STASH_SWITCH,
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
