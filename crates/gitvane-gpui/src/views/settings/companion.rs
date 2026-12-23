use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, AsyncApp, ClickEvent, Context, SharedString, Task, WeakEntity, Window, div,
};
use shared_types::companion::{CompanionCapability, CompanionDevice};

use super::{SettingsView, report_to};
use crate::atoms::{
    ButtonKind, button, muted_text, press, qr_side, secondary_button, section_title, toggle,
};
use crate::copy;
use crate::element_ids::{
    COMPANION_MODAL_CLOSE_ID, COMPANION_NEW_CODE_ID, COMPANION_REMOVE_ID, companion_permission_id,
};
use crate::messages::{MessageKind, MessageSeverity};
use crate::model::{
    ManagedCommand, ManagedPage, ManagedRow, ManagedState, ModelBusy, companion_identity,
};
use crate::molecules::content_layout as layout;
use crate::molecules::{SettingRowMeta, managed_row, setting_row_frame, settings_group};
use crate::organisms::{CompanionModalContent, companion_modal};
use crate::theme;

pub(super) enum CompanionDialog {
    Phone { device: String, subject: String },
    Pairing,
    Expired { modules: usize },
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

    pub(super) fn open_waiting_phone(&mut self) -> bool {
        let free = matches!(
            self.companion.dialog,
            None | Some(CompanionDialog::Pairing | CompanionDialog::Expired { .. })
        ) && !self.engine.is_asking();
        if free {
            self.companion.show(CompanionDialog::Pairing);
        }
        free
    }

    pub(super) fn expire_pairing(&mut self) {
        if !matches!(self.companion.dialog, Some(CompanionDialog::Pairing)) {
            return;
        }
        let modules = self.companion_commands().find_map(|command| match command {
            ManagedCommand::ShowCompanionPairing(step) => step.code.as_ref().map(|code| code.len()),
            _ => None,
        });
        match modules {
            Some(modules) => self.companion.show(CompanionDialog::Expired { modules }),
            None => self.companion.close(),
        }
    }

    fn expired_content(modules: usize, cx: &mut Context<Self>) -> CompanionModalContent {
        let side = qr_side(modules);
        let notice = layout::column(layout::LOOSE)
            .items_center()
            .pt_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(side)
                    .child(section_title(copy::COMPANION_EXPIRED)),
            )
            .child(secondary_button(
                COMPANION_NEW_CODE_ID,
                copy::COMPANION_NEW_CODE,
                cx.listener(|view, _: &ClickEvent, _, cx| {
                    view.run_managed(ManagedCommand::PairCompanion, cx)
                }),
            ));
        CompanionModalContent {
            title: copy::COMPANION_PAIR_TITLE.into(),
            body: vec![notice.into_any_element()],
            footer: None,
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
                setting_row_frame(
                    id.clone(),
                    SettingRowMeta {
                        label: permission.title.into(),
                        help: permission.line.into(),
                        tag: None,
                        modified: false,
                        stacked: false,
                    },
                    toggle(
                        SharedString::from(id),
                        allowed,
                        press(cx.listener(move |view, _: &ClickEvent, _, cx| {
                            view.run_managed(command.clone(), cx)
                        })),
                    )
                    .into_any_element(),
                    None,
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
        }
    }

    fn companion_content(&self, cx: &mut Context<Self>) -> Option<CompanionModalContent> {
        let on_command = Self::command_handler(cx);
        let busy = ModelBusy::default();
        let rows = |title: &'static str, rows: &[ManagedRow]| CompanionModalContent {
            title: title.into(),
            body: rows
                .iter()
                .map(|row| managed_row(row, &on_command, &busy, None).into_any_element())
                .collect(),
            footer: None,
        };
        match self.companion.dialog.as_ref()? {
            CompanionDialog::Phone { device, .. } => {
                self.paired_phone(device).map(|device| Self::phone_content(device, cx))
            }
            CompanionDialog::Pairing => {
                self.companion_commands().find_map(|command| match command {
                    ManagedCommand::ShowCompanionPairing(step) => {
                        Some(rows(copy::COMPANION_PAIR_TITLE, std::slice::from_ref(step.as_ref())))
                    }
                    _ => None,
                })
            }
            CompanionDialog::Expired { modules } => Some(Self::expired_content(*modules, cx)),
            CompanionDialog::Details => {
                self.companion_commands().find_map(|command| match command {
                    ManagedCommand::ShowCompanionDetails(details) => {
                        Some(rows(copy::COMPANION_DETAILS_TITLE, details))
                    }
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
