use std::path::Path;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{AnyElement, AsyncApp, ClickEvent, Context, Div, WeakEntity, div, rgb};
use shared_errors::Result;
use shared_types::settings_schema::SettingScope;
use workspace_runtime::settings_document::{SettingChange, SettingEdit, save_edit};
use workspace_runtime::signing_rows::SigningKey;

use super::SettingsView;
use crate::atoms::{action_button, muted_text, section_title};
use crate::copy;
use crate::element_ids::{DANGER_RESET_CONFIRMATION, DANGER_RESET_ID, DANGER_ZONE_SELECTOR};
use crate::jobs::track;
use crate::messages::MessageKind;
use crate::organisms::discard_confirmation;
use crate::theme;

impl SettingsView {
    fn resettable_keys(&self) -> Vec<&'static str> {
        self.model
            .overridden_keys()
            .into_iter()
            .filter(|key| SigningKey::from_config_key(key).is_none())
            .collect()
    }

    pub(super) fn danger_zone(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.model.scope() != SettingScope::Repository {
            return None;
        }
        let keys = self.resettable_keys();
        if keys.is_empty() {
            return None;
        }
        if self.danger_confirming {
            return Some(
                discard_confirmation(
                    DANGER_RESET_CONFIRMATION,
                    copy::SETTINGS_DANGER_CONFIRM_TITLE,
                    &copy::overridden_settings(keys.len()),
                    copy::SETTINGS_DANGER_WARNING,
                    copy::SETTINGS_DANGER_CONFIRM,
                    Box::new(cx.listener(|this, _: &ClickEvent, _, cx| this.reset_overrides(cx))),
                    Box::new(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.danger_confirming = false;
                        cx.notify();
                    })),
                )
                .into_any_element(),
            );
        }
        Some(
            danger_frame()
                .child(section_title(copy::SETTINGS_DANGER_TITLE))
                .child(muted_text(copy::SETTINGS_DANGER_DESCRIPTION))
                .child(action_button(
                    DANGER_RESET_ID,
                    copy::SETTINGS_DANGER_ACTION,
                    true,
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.danger_confirming = true;
                        cx.notify();
                    }),
                ))
                .into_any_element(),
        )
    }

    fn reset_overrides(&mut self, cx: &mut Context<Self>) {
        self.danger_confirming = false;
        let keys = self.resettable_keys();
        let store = Arc::clone(&self.store);
        let common = self.model.common().map(Path::to_path_buf);
        let jobs = self.jobs.clone();
        let messages = self.messages.clone();
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let write = cx.background_spawn(async move {
                keys.into_iter().try_for_each(|key| {
                    save_edit(
                        &store,
                        common.as_deref(),
                        SettingScope::Repository,
                        SettingEdit { key, change: SettingChange::Reset },
                    )
                })
            });
            let outcome = track(&jobs, &messages, copy::JOB_SAVING_SETTING, write, cx).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| view.conclude_reset(outcome, cx));
        })
        .detach();
    }

    fn conclude_reset(&mut self, outcome: Result<()>, cx: &mut Context<Self>) {
        match outcome {
            Ok(()) => self.clear_report(copy::SETTINGS_DANGER_KEY, cx),
            Err(error) => {
                self.report(
                    MessageKind::SettingsFailed,
                    Some(copy::SETTINGS_DANGER_KEY.to_owned()),
                    copy::SETTINGS_WRITE_FAILED,
                    error.to_string(),
                    cx,
                );
                cx.emit(super::SettingsApplied);
            }
        }
    }
}

fn danger_frame() -> Div {
    div()
        .debug_selector(|| DANGER_ZONE_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .mt_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().danger))
}
