use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, px, rgb};
use gpui_base::v_flex;
use team_docs::{DeviceId, Zeroizing};

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, TextInput, action_click, button, dialog_actions,
    dialog_panel, edit_action, meta_text, mono_text, muted_text, press, press_if, section_title,
    text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    SPACE_ADMISSION_INPUT_ID, SPACE_DELETE_INPUT_ID, SPACE_DEVICE_CODE_INPUT_ID,
    SPACE_DIALOG_BODY_ID, SPACE_DIALOG_CANCEL_ID, SPACE_DIALOG_CONFIRM_ID, SPACE_DIALOG_COPY_ID,
    SPACE_DIALOG_SELECTOR, SPACE_DIALOG_SUBMIT_ID, SPACE_FINGERPRINT_SELECTOR,
    SPACE_LABEL_INPUT_ID, SPACE_RECOVER_LABEL_INPUT_ID, SPACE_RECOVERY_INPUT_ID, space_choice_id,
};
use crate::messages::escape_control;
use crate::model::{SpaceAction, SpaceDialog, SpaceStep};
use crate::molecules::radio_row;
use crate::theme;

type Handler = ActionHandler<SpaceAction>;

fn fingerprint_block(title: &'static str, device: DeviceId) -> Div {
    layout::column(layout::COMPACT).child(section_title(title)).child(
        mono_text(copy::space_fingerprint(device), theme::palette().text)
            .debug_selector(|| SPACE_FINGERPRINT_SELECTOR.to_owned())
            .text_size(px(theme::SPACE_FINGERPRINT_PX)),
    )
}

fn code_block(title: &'static str, code: &str, on_action: &Handler) -> Div {
    layout::column(layout::COMPACT)
        .child(layout::inline(layout::NORMAL).justify_between().child(section_title(title)).child(
            text_action(
                SPACE_DIALOG_COPY_ID,
                copy::SPACE_COPY_CODE,
                press(action_click(on_action, SpaceAction::Copy)),
            ),
        ))
        .child(mono_text(code.to_owned(), theme::palette().text).min_w_0().whitespace_normal())
}

fn field(label: impl Into<SharedString>, input: TextInput, on_action: &Handler) -> Div {
    layout::column(layout::COMPACT)
        .child(section_title(label))
        .child(input.autofocus(true).on_enter_action(on_action, SpaceAction::Submit))
}

fn input_row(dialog: &SpaceDialog, on_action: &Handler) -> Option<Div> {
    let code = copy::SPACE_CODE_PLACEHOLDER;
    let name = copy::SPACE_LABEL_PLACEHOLDER;
    let (id, label, placeholder, masked): (_, SharedString, _, _) = match dialog.step() {
        SpaceStep::Create | SpaceStep::JoinName => {
            (SPACE_LABEL_INPUT_ID, copy::SPACE_LABEL_FIELD.into(), name, false)
        }
        SpaceStep::RecoverName { .. } => {
            (SPACE_RECOVER_LABEL_INPUT_ID, copy::SPACE_LABEL_FIELD.into(), name, false)
        }
        SpaceStep::JoinCode { .. } => {
            (SPACE_ADMISSION_INPUT_ID, copy::SPACE_ADMISSION_FIELD.into(), code, true)
        }
        SpaceStep::AddDevice { .. } => {
            (SPACE_DEVICE_CODE_INPUT_ID, copy::SPACE_DEVICE_CODE_FIELD.into(), code, false)
        }
        SpaceStep::RecoverCode { .. } => {
            (SPACE_RECOVERY_INPUT_ID, copy::SPACE_RECOVERY_FIELD.into(), code, true)
        }
        SpaceStep::Delete { space, .. } => {
            (SPACE_DELETE_INPUT_ID, copy::space_delete_field(*space).into(), "", false)
        }
        _ => return None,
    };
    let on_edit = edit_action(on_action, |text| SpaceAction::Edit(Zeroizing::new(text)));
    let input = text_input(id, dialog.text(), placeholder, on_edit).masked(masked);
    Some(field(label, input, on_action))
}

fn choices(dialog: &SpaceDialog) -> Vec<SharedString> {
    match dialog.step() {
        SpaceStep::Admit { seats, .. } => seats.iter().map(|(_, label)| label.clone()).collect(),
        SpaceStep::Link { spaces, .. } => {
            spaces.iter().map(|space| copy::space_name(*space).into()).collect()
        }
        _ => Vec::new(),
    }
}

fn details(dialog: &SpaceDialog, own: Option<DeviceId>, on_action: &Handler) -> Vec<Div> {
    let own_block = || own.map(|own| fingerprint_block(copy::SPACE_YOUR_FINGERPRINT, own));
    let code = |title| dialog.shown_code().map(|code| code_block(title, code, on_action));
    match dialog.step() {
        SpaceStep::JoinCode { .. } => {
            code(copy::SPACE_OWN_CODE).into_iter().chain(own_block()).collect()
        }
        SpaceStep::Admitted { .. } => {
            code(copy::SPACE_ADMISSION_CODE).into_iter().chain(own_block()).collect()
        }
        SpaceStep::RecoveryCode { .. } => code(copy::SPACE_RECOVERY_CODE).into_iter().collect(),
        SpaceStep::JoinConfirm { inviter, .. } => {
            vec![fingerprint_block(copy::SPACE_INVITER_FINGERPRINT, *inviter)]
        }
        SpaceStep::Admit { device, .. } => vec![
            section_title(escape_control(device.label())),
            fingerprint_block(copy::SPACE_NEW_FINGERPRINT, device.device()),
        ],
        SpaceStep::Link { moves_from, clones, .. } => {
            let moved = moves_from.map(|from| muted_text(copy::space_moves_from(from)));
            let asked = (!clones.is_empty()).then(|| muted_text(copy::SPACE_CLONES_TEXT));
            let paths = clones.iter().map(|path| {
                mono_text(escape_control(path), theme::palette().text).whitespace_normal()
            });
            moved.into_iter().chain(asked).chain(paths).collect()
        }
        _ => Vec::new(),
    }
}

fn confirmation(dialog: &SpaceDialog) -> Option<&'static str> {
    match dialog.step() {
        SpaceStep::JoinConfirm { .. } | SpaceStep::Admit { .. } => {
            Some(copy::SPACE_CONFIRM_COMPARED)
        }
        SpaceStep::RecoveryCode { .. } => Some(copy::SPACE_CONFIRM_SAVED),
        SpaceStep::Link { moves_from, clones, .. } => {
            (moves_from.is_some() || !clones.is_empty()).then_some(copy::SPACE_CONFIRM_LINK)
        }
        _ => None,
    }
}

fn submit_button(dialog: &SpaceDialog) -> (ButtonKind, &'static str) {
    let title = copy::space_step_title(dialog.step());
    match dialog.step() {
        _ if dialog.busy() => (ButtonKind::Primary, copy::SPACE_WORKING),
        SpaceStep::Remove { .. } | SpaceStep::Delete { .. } => (ButtonKind::Danger, title),
        SpaceStep::Admit { .. } => (ButtonKind::Primary, copy::SPACE_ADMIT),
        SpaceStep::Admitted { .. } | SpaceStep::RecoveryCode { .. } => {
            (ButtonKind::Primary, copy::SPACE_DONE)
        }
        SpaceStep::Create
        | SpaceStep::JoinConfirm { .. }
        | SpaceStep::Link { .. }
        | SpaceStep::Unlink { .. }
        | SpaceStep::AllowGit { .. } => (ButtonKind::Primary, title),
        _ => (ButtonKind::Primary, copy::SPACE_NEXT),
    }
}

pub fn space_dialog(dialog: &SpaceDialog, own: Option<DeviceId>, on_action: &Handler) -> Div {
    let step = dialog.step();
    let options = choices(dialog).into_iter().enumerate().map(|(index, label)| {
        radio_row(
            space_choice_id(index),
            label,
            None,
            dialog.choice() == Some(index),
            Box::new(action_click(on_action, SpaceAction::Choose(index))),
        )
    });
    let confirm = confirmation(dialog).map(|line| {
        layout::inline(layout::NORMAL)
            .child(toggle(
                SPACE_DIALOG_CONFIRM_ID,
                dialog.confirmed(),
                press_if(!dialog.busy(), action_click(on_action, SpaceAction::ToggleConfirmed)),
            ))
            .child(layout::flexible().child(meta_text(line)))
    });
    let cancel = match step {
        SpaceStep::RecoveryCode { .. } => copy::SPACE_NO_RECOVERY,
        _ => copy::CANCEL,
    };
    let (kind, submit) = submit_button(dialog);
    dialog_panel(theme::palette().border)
        .debug_selector(|| SPACE_DIALOG_SELECTOR.to_owned())
        .w(px(theme::SPACE_DIALOG_WIDTH_PX))
        .max_h_full()
        .overflow_hidden()
        .text_color(rgb(theme::palette().text))
        .child(section_title(copy::space_step_title(step)))
        .child(
            v_flex()
                .gap_3()
                .min_h_0()
                .max_h(px(theme::SPACE_DIALOG_BODY_MAX_HEIGHT_PX))
                .scroll_y_fit(SPACE_DIALOG_BODY_ID)
                .child(muted_text(copy::space_step_text(step)))
                .children(details(dialog, own, on_action))
                .children(input_row(dialog, on_action))
                .children(options)
                .children(confirm),
        )
        .child(dialog_actions(
            button(
                ButtonKind::Secondary,
                SPACE_DIALOG_CANCEL_ID,
                cancel,
                press_if(!dialog.locked(), action_click(on_action, SpaceAction::Close)),
            ),
            button(
                kind,
                SPACE_DIALOG_SUBMIT_ID,
                submit,
                press_if(dialog.can_submit(), action_click(on_action, SpaceAction::Submit)),
            ),
        ))
}
