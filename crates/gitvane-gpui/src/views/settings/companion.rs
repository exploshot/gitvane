use std::time::Duration;

use gpui::prelude::*;
use gpui::{AnyElement, AsyncApp, ClickEvent, Context, SharedString, Task, WeakEntity, Window};
use shared_types::companion::{CompanionCapability, CompanionDevice};

use super::{SettingsView, report_row_failures, report_to};
use crate::atoms::{
    ButtonKind, button, muted_text, press, secondary_button, section_title, toggle,
};
use crate::copy;
use crate::element_ids::{COMPANION_MODAL_CLOSE_ID, COMPANION_REMOVE_ID, companion_permission_id};
use crate::messages::{MessageKind, MessageSeverity};
use crate::model::{
    ManagedCommand, ManagedPage, ManagedRow, ManagedState, ModelBusy, companion_identity,
};
use crate::molecules::{managed_row, settings_group, settings_row_frame};
use crate::organisms::{CompanionModalContent, companion_modal};
use crate::theme;

pub(super) enum CompanionDialog {
    Phone { device: String, subject: String },
    Pairing,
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

    fn refresh_managed_phone(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(theme::COMPANION_REFRESH_MS))
                    .await;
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
                    Ok(rows) if view.managed_page() == Some(ManagedPage::Companion) => {
                        report_row_failures(&view.messages, &rows, cx);
                        view.managed = Some((ManagedPage::Companion, ManagedState::Loaded(rows)));
                        view.close_removed_phone(cx);
                        cx.notify();
                    }
                    Ok(_) => {}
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
                settings_row_frame(
                    id.clone(),
                    [
                        section_title(permission.title).into_any_element(),
                        muted_text(permission.line).into_any_element(),
                    ],
                    [toggle(
                        SharedString::from(id),
                        allowed,
                        press(cx.listener(move |view, _: &ClickEvent, _, cx| {
                            view.run_managed(command.clone(), cx)
                        })),
                    )
                    .into_any_element()],
                )
                .into_any_element()
            })
            .collect()
    }

    fn phone_content(device: &CompanionDevice, cx: &mut Context<Self>) -> CompanionModalContent {
        let identity = muted_text(companion_identity(device)).pt_3().into_any_element();
        let groups = copy::PermissionGroup::ALL.map(|group| {
            settings_group(
                group.title(),
                group.note().map(SharedString::from),
                None,
                Self::permission_rows(device, group, cx),
            )
            .into_any_element()
        });
        let remove = ManagedCommand::BeginRevokeCompanion {
            device: device.id.clone(),
            name: copy::companion_subject(&device.name, &device.fingerprint),
        };
        CompanionModalContent {
            title: SharedString::from(device.name.clone()),
            body: std::iter::once(identity).chain(groups).collect(),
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
