use crate::molecules::content_layout as layout;
use crate::organisms::modal;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, px};
use gpui_base::v_flex;
use team_docs::{DeviceId, Zeroizing};
use texts::Caption;

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, edit_action, meta_text, mono_text, muted_text,
    press, press_if, section_title, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    SPACE_DIALOG_CANCEL_ID, SPACE_DIALOG_CODE_ID, SPACE_DIALOG_CONFIRM_ID, SPACE_DIALOG_SELECTOR,
    SPACE_DIALOG_SUBMIT_ID, SPACE_FINGERPRINT_SELECTOR, space_control_id,
};
use crate::messages::escape_control;
use crate::model::{SpaceAction, SpaceDialog, SpaceStep};
use crate::molecules::{radio_row, secret_field};
use crate::theme;

fn fingerprint_block(title: impl Into<Caption>, device: DeviceId) -> Div {
    let title: Caption = title.into();
    layout::column(layout::COMPACT).child(section_title(title)).child(
        mono_text(copy::space_fingerprint(device), theme::palette().text)
            .debug_selector(|| SPACE_FINGERPRINT_SELECTOR.to_owned())
            .text_size(px(theme::SPACE_FINGERPRINT_PX)),
    )
}

fn details(dialog: &SpaceDialog, shown: &'static str, own: Option<DeviceId>) -> Vec<Div> {
    match &dialog.step {
        SpaceStep::JoinCode { .. } | SpaceStep::Admitted { .. } => {
            let own = own.map(|own| fingerprint_block(copy::SPACE_YOUR_FINGERPRINT, own));
            own.into_iter().collect()
        }
        SpaceStep::JoinConfirm { inviter, .. } => vec![fingerprint_block(shown, *inviter)],
        SpaceStep::Admit { device, .. } => vec![
            section_title(escape_control(device.label())),
            fingerprint_block(shown, device.device()),
        ],
        SpaceStep::Link { moves_from, clones, .. } => {
            let moved = moves_from.map(|from| muted_text(copy::space_moves_from(from)));
            let asked = (!clones.is_empty()).then(|| muted_text(copy::SPACE_CLONES_TEXT));
            let paths = clones.iter().map(|path| {
                mono_text(escape_control(&copy::home_relative(path)), theme::palette().text)
                    .whitespace_normal()
            });
            moved.into_iter().chain(asked).chain(paths).collect()
        }
        _ => Vec::new(),
    }
}

pub fn space_dialog(
    dialog: &SpaceDialog,
    own: Option<DeviceId>,
    can_save: bool,
    focus: &FocusHandle,
    on_action: &ActionHandler<SpaceAction>,
) -> AnyElement {
    let lines = copy::space_step(&dialog.step);
    let saves = can_save && !dialog.busy && matches!(dialog.step, SpaceStep::RecoveryCode { .. });
    let code = dialog.shown_code().map(|code| {
        let save = press_if(saves, action_click(on_action, SpaceAction::SaveCode));
        layout::column(layout::COMPACT)
            .child(section_title(lines.shown))
            .child(secret_field(SPACE_DIALOG_CODE_ID, code).on_save(save))
    });
    let masked = matches!(dialog.step, SpaceStep::JoinCode { .. } | SpaceStep::RecoverCode { .. });
    let input = lines.field.map(|(label, placeholder)| {
        let on_edit = edit_action(on_action, |text| SpaceAction::Edit(Zeroizing::new(text)));
        let id = space_control_id(SPACE_DIALOG_SELECTOR, &label);
        let input = text_input(id.clone(), &dialog.text, placeholder, on_edit)
            .autofocus(true)
            .on_enter_action(on_action, SpaceAction::Submit);
        let input = if masked {
            crate::molecules::secret_input(id, &dialog.text, input).into_any_element()
        } else {
            input.into_any_element()
        };
        layout::column(layout::COMPACT).child(section_title(label)).child(input)
    });
    let options: Vec<String> = match &dialog.step {
        SpaceStep::Admit { seats, .. } => seats.iter().map(|(_, label)| label.clone()).collect(),
        SpaceStep::Link { spaces, .. } => {
            spaces.iter().map(|space| copy::space_name(*space)).collect()
        }
        _ => Vec::new(),
    };
    let options = options.into_iter().enumerate().map(|(index, label)| {
        radio_row(
            space_control_id(SPACE_DIALOG_SELECTOR, &index.to_string()),
            label,
            None,
            dialog.choice == Some(index),
            Box::new(action_click(on_action, SpaceAction::Choose(index))),
        )
    });
    let confirm = lines.confirm.map(|line| {
        let toggling = press(action_click(on_action, SpaceAction::ToggleConfirmed));
        layout::inline(layout::NORMAL)
            .child(
                toggle(SPACE_DIALOG_CONFIRM_ID, dialog.confirmed, toggling)
                    .debug_selector(|| SPACE_DIALOG_CONFIRM_ID.to_owned()),
            )
            .child(layout::flexible().child(meta_text(line)))
    });
    let body = v_flex()
        .child(muted_text(lines.text))
        .children(code)
        .children(details(dialog, lines.shown, own))
        .children(input)
        .children(options)
        .children(confirm);
    let kind = match dialog.step {
        SpaceStep::Remove { .. } | SpaceStep::Delete { .. } => ButtonKind::Danger,
        _ => ButtonKind::Primary,
    };
    modal(SPACE_DIALOG_SELECTOR, focus)
        .title(lines.title)
        .body(body)
        .actions(
            button(
                ButtonKind::Secondary,
                SPACE_DIALOG_CANCEL_ID,
                lines.cancel,
                press_if(!dialog.locked(), action_click(on_action, SpaceAction::Close)),
            ),
            button(
                kind,
                SPACE_DIALOG_SUBMIT_ID,
                if dialog.busy { copy::SPACE_WORKING.as_str() } else { lines.submit },
                press_if(dialog.can_submit(), action_click(on_action, SpaceAction::Submit)),
            ),
        )
        .cancel_with(on_action, SpaceAction::Close)
        .show()
}
