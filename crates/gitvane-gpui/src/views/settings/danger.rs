use crate::element_ids;
use crate::organisms::modal_around;
use gpui::{AnyElement, ClickEvent, Context};
use gpui::{div, prelude::*};
use shared_types::settings_schema::{SettingCategory, SettingScope};
use workspace_runtime::settings_document::{SettingChange, SettingEdit};
use workspace_runtime::signing_rows::SigningKey;

use super::SettingsView;
use crate::atoms::{ButtonKind, button, press};
use crate::copy;
use crate::element_ids::{DANGER_RESET_CONFIRMATION, DANGER_RESET_ID, DANGER_ZONE_SELECTOR};
use crate::molecules::{RowHeading, danger_group, settings_row_frame};
use crate::organisms::discard_confirmation;

const DANGER_ZONE_CATEGORY: SettingCategory = SettingCategory::Git;

impl SettingsView {
    fn resettable_keys(&self) -> Vec<&'static str> {
        self.model
            .overridden_keys()
            .into_iter()
            .filter(|key| SigningKey::from_config_key(key).is_none())
            .collect()
    }

    pub(super) fn danger_zone(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.model.scope() != SettingScope::Repository
            || self.model.page().selected != Some(DANGER_ZONE_CATEGORY)
        {
            return None;
        }
        let keys = self.resettable_keys();
        if keys.is_empty() {
            return None;
        }
        let confirmation = self.danger_confirming.then(|| {
            modal_around(discard_confirmation(
                DANGER_RESET_CONFIRMATION,
                copy::SETTINGS_DANGER_CONFIRM_TITLE.as_str(),
                &copy::overridden_settings(keys.len()),
                copy::SETTINGS_DANGER_WARNING.as_str(),
                copy::SETTINGS_DANGER_CONFIRM.as_str(),
                Box::new(cx.listener(|this, _: &ClickEvent, _, cx| this.reset_overrides(cx))),
                Box::new(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.danger_confirming = false;
                    cx.notify();
                })),
            ))
            .show()
        });
        let row = settings_row_frame(
            DANGER_ZONE_SELECTOR.to_owned(),
            RowHeading::new(copy::SETTINGS_DANGER_ROW_LABEL, &copy::ABOUT_DANGER_RESET),
            [],
            [button(
                ButtonKind::Danger,
                DANGER_RESET_ID,
                copy::SETTINGS_DANGER_ACTION,
                press(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.danger_confirming = true;
                    cx.notify();
                })),
            )
            .into_any_element()],
        );
        let group = danger_group(copy::SETTINGS_DANGER_TITLE, [row.into_any_element()]);
        Some(div().child(group).children(confirmation).into_any_element())
    }

    fn reset_overrides(&mut self, cx: &mut Context<Self>) {
        self.danger_confirming = false;
        let edits = self
            .resettable_keys()
            .into_iter()
            .map(|key| SettingEdit { key, change: SettingChange::Reset })
            .collect();
        self.apply_edits(edits, element_ids::SETTINGS_DANGER_KEY, SettingScope::Repository, cx);
        cx.notify();
    }
}
