use std::sync::Arc;
use std::time::Duration;

use gitvane_core::companion::{PairingStage, pairing_code};
use gpui::prelude::*;
use gpui::{
    AnyElement, AsyncApp, ClickEvent, Context, SharedString, Task, WeakEntity, Window, div, px,
};
use shared_types::companion::{CompanionCapability, CompanionDevice};

use super::{SettingsView, report_to};
use crate::atoms::{
    ActionHandler, ButtonKind, action_press_if, button, muted_text, press, qr_code,
    secondary_button, section_title, toggle,
};
use crate::copy;
use crate::element_ids::{
    COMPANION_CONFIRM_PHONE_ID, COMPANION_DECLINE_PHONE_ID, COMPANION_MODAL_CLOSE_ID,
    COMPANION_NEW_CODE_ID, COMPANION_REMOVE_ID, companion_permission_id, managed_row_selector,
};
use crate::messages::{MessageKind, MessageSeverity};
use crate::model::{
    CompanionRowKind, ManagedCommand, ManagedPage, ManagedRow, ManagedState, ModelBusy,
    companion_identity, companion_row_kind,
};
use crate::molecules::content_layout as layout;
use crate::molecules::{
    compact_toggle_row, detail_text, managed_row, settings_group, settings_groups,
    settings_row_frame,
};
use crate::organisms::{CompanionModalContent, companion_modal};
use crate::theme;

pub(super) enum PairingView {
    Scan { code: Option<Arc<Vec<Vec<bool>>>>, remaining: Option<Duration> },
    Confirm { phone: CompanionDevice },
    Expired,
}

pub(super) enum CompanionDialog {
    Phone { device: String, subject: String },
    Pairing(PairingView),
    Details,
}

#[derive(Default)]
pub(super) struct CompanionState {
    dialog: Option<CompanionDialog>,
    refresh: Option<Task<()>>,
}

impl CompanionState {
    pub(super) fn show(&mut self, dialog: CompanionDialog) {
        *self = Self { dialog: Some(dialog), refresh: None };
    }

    pub(super) fn close(&mut self) {
        *self = Self::default();
    }
}

impl SettingsView {
    fn companion_commands(&self) -> impl Iterator<Item = &ManagedCommand> {
        let rows: &[ManagedRow] = match &self.managed {
            Some((ManagedPage::Companion, ManagedState::Loaded(rows))) => rows,
            _ => &[],
        };
        rows.iter().flat_map(|row| row.actions.iter().map(|action| &action.command))
    }

    fn paired_phone(&self, id: &str) -> Option<&CompanionDevice> {
        self.companion_commands().find_map(|command| match command {
            ManagedCommand::ManageCompanion(device) if device.id == id => Some(device.as_ref()),
            _ => None,
        })
    }

    pub(super) fn manage_phone(&mut self, device: &CompanionDevice, cx: &mut Context<Self>) {
        let subject = copy::companion_subject(&device.name, &device.fingerprint);
        self.companion.show(CompanionDialog::Phone { device: device.id.clone(), subject });
        self.companion.refresh = Some(self.refresh_managed_phone(cx));
    }

    fn pairing_remaining(&self) -> Option<Duration> {
        self.backend.as_ref().and_then(|backend| backend.companion_pairing_remaining())
    }

    pub(super) fn open_pairing_dialog(
        &mut self,
        stage: Option<&PairingStage>,
        cx: &mut Context<Self>,
    ) {
        let view = match stage {
            None => PairingView::Expired,
            Some(PairingStage::Confirm(phone)) => PairingView::Confirm { phone: phone.clone() },
            Some(PairingStage::Scan(link)) => match pairing_code(link) {
                Ok(code) => PairingView::Scan {
                    code: Some(Arc::new(code)),
                    remaining: self.pairing_remaining(),
                },
                Err(error) => {
                    report_to(
                        &self.messages,
                        copy::MANAGED_MUTATION_GROUP,
                        MessageKind::SettingsFailed,
                        Some(copy::COMPANION_PAIRING_FAILED.to_owned()),
                        copy::COMPANION_PAIRING_FAILED,
                        error.to_string(),
                        cx,
                    );
                    self.companion.close();
                    cx.notify();
                    return;
                }
            },
        };
        let ticking = matches!(view, PairingView::Scan { .. });
        self.companion.show(CompanionDialog::Pairing(view));
        if ticking {
            self.companion.refresh = Some(self.start_pairing_countdown(cx));
        }
        cx.notify();
    }

    pub(super) fn close_unopened_pairing(&mut self) {
        if matches!(
            self.companion.dialog,
            Some(CompanionDialog::Pairing(PairingView::Scan { code: None, .. }))
        ) {
            self.companion.close();
        }
    }

    pub(super) fn sync_pairing_dialog(
        &mut self,
        stage: Option<&PairingStage>,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.companion.dialog, Some(CompanionDialog::Pairing(_))) {
            self.open_pairing_dialog(stage, cx);
        }
    }

    pub(super) fn open_waiting_phone(
        &mut self,
        phone: &CompanionDevice,
        cx: &mut Context<Self>,
    ) -> bool {
        let free = matches!(self.companion.dialog, None | Some(CompanionDialog::Pairing(_)))
            && !self.engine.is_asking();
        if free {
            self.open_pairing_dialog(Some(&PairingStage::Confirm(phone.clone())), cx);
        }
        free
    }

    fn start_pairing_countdown(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(theme::COMPANION_COUNTDOWN_MS))
                    .await;
                let Some(view) = this.upgrade() else {
                    return;
                };
                let alive = view.update(cx, |view, cx| view.tick_pairing_countdown(cx));
                if !alive {
                    return;
                }
            }
        })
    }

    fn tick_pairing_countdown(&mut self, cx: &mut Context<Self>) -> bool {
        if !matches!(
            self.companion.dialog,
            Some(CompanionDialog::Pairing(PairingView::Scan { .. }))
        ) {
            return false;
        }
        match self.pairing_remaining() {
            Some(remaining) => {
                if let Some(CompanionDialog::Pairing(PairingView::Scan {
                    remaining: slot, ..
                })) = self.companion.dialog.as_mut()
                {
                    *slot = Some(remaining);
                }
                cx.notify();
                true
            }
            None => {
                self.companion.show(CompanionDialog::Pairing(PairingView::Expired));
                cx.notify();
                false
            }
        }
    }

    fn refresh_managed_phone(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let Some(view) = this.upgrade() else {
                    return;
                };
                let loading = view.update(cx, |view, _| {
                    view.backend.as_ref().map(|backend| {
                        backend.load(ManagedPage::Companion, None, view.model.scope())
                    })
                });
                let Some(loading) = loading else {
                    return;
                };
                let outcome = loading.await;
                view.update(cx, |view, cx| match outcome {
                    Ok(rows) => view.show_managed_rows(ManagedPage::Companion, rows, cx),
                    Err(error) => report_to(
                        &view.messages,
                        copy::MANAGED_LOAD_GROUP,
                        MessageKind::SettingsFailed,
                        Some(copy::page_label(ManagedPage::Companion).to_owned()),
                        copy::MANAGED_LOAD_FAILED,
                        error.to_string(),
                        cx,
                    ),
                });
                cx.background_executor()
                    .timer(Duration::from_millis(theme::COMPANION_REFRESH_MS))
                    .await;
            }
        })
    }

    pub(super) fn close_removed_phone(&mut self, cx: &mut Context<Self>) {
        if self.managed_page() != Some(ManagedPage::Companion) {
            return;
        }
        let Some(CompanionDialog::Phone { device, subject }) = &self.companion.dialog else {
            return;
        };
        if self.paired_phone(device).is_some() {
            return;
        }
        let subject = subject.clone();
        self.companion.close();
        self.clear_question();
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(
                MessageSeverity::Info,
                copy::COMPANION_REMOVED_ELSEWHERE,
                Some(subject),
                None,
                cx,
            )
        });
    }

    fn close_companion_dialog(&mut self, cx: &mut Context<Self>) {
        self.companion.close();
        cx.notify();
    }

    fn permission_rows(
        device: &CompanionDevice,
        group: copy::PermissionGroup,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut permissions = CompanionCapability::ALL
            .into_iter()
            .map(|capability| (capability, copy::companion_permission(capability)))
            .filter(|(_, permission)| permission.group == group)
            .collect::<Vec<_>>();
        permissions.sort_by_key(|(_, permission)| permission.order);
        permissions
            .into_iter()
            .map(|(capability, permission)| {
                let allowed = device.capabilities.contains(&capability);
                let command = ManagedCommand::AllowCompanion {
                    device: device.id.clone(),
                    capability,
                    allowed: !allowed,
                };
                let id = companion_permission_id(capability);
                compact_toggle_row(
                    id.clone(),
                    permission.title.into(),
                    permission.line.into(),
                    toggle(
                        SharedString::from(id),
                        allowed,
                        press(cx.listener(move |view, _: &ClickEvent, _, cx| {
                            view.run_managed(command.clone(), cx)
                        })),
                    )
                    .into_any_element(),
                )
                .into_any_element()
            })
            .collect()
    }

    fn phone_content(device: &CompanionDevice, cx: &mut Context<Self>) -> CompanionModalContent {
        let identity = muted_text(companion_identity(device)).pt_3().into_any_element();
        let groups = copy::PermissionGroup::ALL.map(|group| {
            settings_group(group.title(), None, None, Self::permission_rows(device, group, cx))
                .into_any_element()
        });
        let remove = ManagedCommand::BeginRevokeCompanion {
            device: device.id.clone(),
            name: copy::companion_subject(&device.name, &device.fingerprint),
        };
        CompanionModalContent {
            title: SharedString::from(device.name.clone()),
            body: [identity, muted_text(copy::COMPANION_ALWAYS_READS).into_any_element()]
                .into_iter()
                .chain(groups)
                .collect(),
            footer: Some(button(
                ButtonKind::Danger,
                COMPANION_REMOVE_ID,
                copy::COMPANION_REMOVE,
                press(cx.listener(move |view, _: &ClickEvent, _, cx| {
                    view.run_managed(remove.clone(), cx)
                })),
            )),
            height_px: theme::COMPANION_PHONE_MODAL_HEIGHT_PX,
        }
    }

    fn new_code_button(cx: &mut Context<Self>) -> AnyElement {
        secondary_button(
            COMPANION_NEW_CODE_ID,
            copy::COMPANION_NEW_CODE,
            cx.listener(|view, _: &ClickEvent, _, cx| {
                view.run_managed(ManagedCommand::PairCompanion, cx)
            }),
        )
        .into_any_element()
    }

    fn confirm_buttons(phone: &CompanionDevice, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let confirm = ManagedCommand::SettleCompanion { device: phone.id.clone(), confirmed: true };
        let decline =
            ManagedCommand::SettleCompanion { device: phone.id.clone(), confirmed: false };
        vec![
            button(
                ButtonKind::Primary,
                COMPANION_CONFIRM_PHONE_ID,
                copy::COMPANION_CONFIRM,
                press(cx.listener(move |view, _: &ClickEvent, _, cx| {
                    view.run_managed(confirm.clone(), cx)
                })),
            )
            .into_any_element(),
            secondary_button(
                COMPANION_DECLINE_PHONE_ID,
                copy::COMPANION_DECLINE,
                cx.listener(move |view, _: &ClickEvent, _, cx| {
                    view.run_managed(decline.clone(), cx)
                }),
            )
            .into_any_element(),
        ]
    }

    fn pairing_content(view: &PairingView, cx: &mut Context<Self>) -> CompanionModalContent {
        let slot = match view {
            PairingView::Scan { code: Some(code), .. } => {
                qr_code(Arc::clone(code)).into_any_element()
            }
            PairingView::Scan { code: None, .. } => div().into_any_element(),
            PairingView::Confirm { phone } => layout::column(layout::NORMAL)
                .items_center()
                .child(muted_text(copy::labelled(
                    copy::COMPANION_FINGERPRINT,
                    copy::companion_fingerprint_label(&phone.fingerprint),
                )))
                .child(muted_text(copy::labelled(copy::COMPANION_GIVEN_NAME, &phone.name)))
                .into_any_element(),
            PairingView::Expired => section_title(copy::COMPANION_EXPIRED).into_any_element(),
        };
        let status: SharedString = match view {
            PairingView::Scan { remaining, .. } => {
                copy::companion_pairing_remaining(*remaining).into()
            }
            PairingView::Confirm { .. } => copy::COMPANION_CONFIRM_HINT.into(),
            PairingView::Expired => SharedString::default(),
        };
        let buttons = match view {
            PairingView::Confirm { phone } => Self::confirm_buttons(phone, cx),
            PairingView::Scan { .. } | PairingView::Expired => vec![Self::new_code_button(cx)],
        };
        let body = layout::column(layout::LOOSE)
            .items_center()
            .pt_3()
            .child(
                div()
                    .min_h(px(theme::COMPANION_CODE_SLOT_PX))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(slot),
            )
            .child(muted_text(status))
            .child(layout::inline(layout::NORMAL).children(buttons));
        CompanionModalContent {
            title: copy::COMPANION_PAIR_TITLE.into(),
            body: vec![body.into_any_element()],
            footer: None,
            height_px: theme::COMPANION_PAIRING_MODAL_HEIGHT_PX,
        }
    }

    pub(super) fn companion_page_body(
        &self,
        rows: &[ManagedRow],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let on_command = Self::command_handler(cx);
        let busy = &self.models.busy;
        let (mut devices, mut activity) = (Vec::new(), Vec::new());
        let (mut pair, mut endpoint) = (None, None);
        for row in rows {
            match companion_row_kind(row) {
                CompanionRowKind::Pair => pair = Some(row),
                CompanionRowKind::Device => devices.push(row),
                CompanionRowKind::Endpoint => endpoint = Some(row),
                CompanionRowKind::Action => activity.push(row),
            }
        }
        let mut groups: Vec<AnyElement> = Vec::new();
        if devices.is_empty() {
            groups.push(
                layout::column(layout::NORMAL)
                    .child(muted_text(copy::COMPANION_NONE_SENTENCE))
                    .children(pair.map(|row| Self::companion_pair_button(row, &on_command, busy)))
                    .into_any_element(),
            );
        } else {
            groups.push(
                settings_group(
                    copy::COMPANION_GROUP_PHONES,
                    None,
                    None,
                    devices
                        .into_iter()
                        .map(|row| managed_row(row, &on_command, busy, None).into_any_element())
                        .collect::<Vec<_>>(),
                )
                .into_any_element(),
            );
            groups.extend(pair.map(|row| Self::companion_pair_row(row, &on_command, busy)));
        }
        groups.extend(endpoint.map(|row| {
            settings_group(
                copy::COMPANION_ENDPOINT_TITLE,
                None,
                None,
                vec![managed_row(row, &on_command, busy, None).into_any_element()],
            )
            .into_any_element()
        }));
        if !activity.is_empty() {
            groups.push(
                settings_group(
                    copy::COMPANION_GROUP_ACTIVITY,
                    None,
                    None,
                    activity
                        .into_iter()
                        .map(|row| managed_row(row, &on_command, busy, None).into_any_element())
                        .collect::<Vec<_>>(),
                )
                .into_any_element(),
            );
        }
        settings_groups(groups)
    }

    fn companion_pair_button(
        row: &ManagedRow,
        on_command: &ActionHandler<ManagedCommand>,
        busy: &ModelBusy,
    ) -> AnyElement {
        match row.actions.first() {
            Some(primary) => {
                let enabled = primary.unavailable.is_none() && !busy.blocks(&primary.command);
                let id = format!("{}-primary", managed_row_selector(&row.id));
                button(
                    ButtonKind::Primary,
                    SharedString::from(id),
                    primary.label.clone(),
                    action_press_if(enabled, on_command, primary.command.clone()),
                )
                .into_any_element()
            }
            None => div().into_any_element(),
        }
    }

    fn companion_pair_row(
        row: &ManagedRow,
        on_command: &ActionHandler<ManagedCommand>,
        busy: &ModelBusy,
    ) -> AnyElement {
        let selector = managed_row_selector(&row.id);
        let details = [
            section_title(row.title.clone()).into_any_element(),
            muted_text(detail_text(row)).into_any_element(),
        ];
        let control = Self::companion_pair_button(row, on_command, busy);
        settings_row_frame(selector, details, [control]).into_any_element()
    }

    fn companion_content(&self, cx: &mut Context<Self>) -> Option<CompanionModalContent> {
        match self.companion.dialog.as_ref()? {
            CompanionDialog::Phone { device, .. } => {
                self.paired_phone(device).map(|device| Self::phone_content(device, cx))
            }
            CompanionDialog::Pairing(view) => Some(Self::pairing_content(view, cx)),
            CompanionDialog::Details => {
                let on_command = Self::command_handler(cx);
                let busy = ModelBusy::default();
                self.companion_commands().find_map(|command| match command {
                    ManagedCommand::ShowCompanionDetails(details) => Some(CompanionModalContent {
                        title: copy::COMPANION_DETAILS_TITLE.into(),
                        body: details
                            .iter()
                            .map(|row| {
                                managed_row(row, &on_command, &busy, None).into_any_element()
                            })
                            .collect(),
                        footer: None,
                        height_px: theme::COMPANION_DETAILS_MODAL_HEIGHT_PX,
                    }),
                    _ => None,
                })
            }
        }
    }

    pub(super) fn companion_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let content = self.companion_content(cx);
        self.companion_focus.follow_inside(content.is_some(), window, cx);
        let entity = cx.entity();
        content.map(|content| {
            companion_modal(
                content,
                secondary_button(
                    COMPANION_MODAL_CLOSE_ID,
                    copy::COMPANION_CLOSE,
                    cx.listener(|view, _: &ClickEvent, _, cx| view.close_companion_dialog(cx)),
                ),
                &self.companion_focus.trap,
                move |_, _, cx| entity.update(cx, |view, cx| view.close_companion_dialog(cx)),
            )
        })
    }
}
