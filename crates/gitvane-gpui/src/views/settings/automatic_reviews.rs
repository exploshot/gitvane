use std::sync::Arc;

use gpui::prelude::*;
use gpui::{Context, Div};
use shared_types::settings_schema::{SettingCategory, SettingScope};

use super::{SettingsView, SwitchOn};
use crate::atoms::ActionHandler;
use crate::copy;
use crate::model::{ReviewSettingsAction, ReviewSettingsScope, announce_review_change};
use crate::organisms::automatic_review_settings_group;
use crate::runtime::{load_review_settings, save_review_settings};
use crate::views::bind;

impl SettingsView {
    pub(super) fn load_review_defaults(&mut self, cx: &mut Context<Self>) {
        let store = Arc::clone(&self.store);
        let loading = cx.background_spawn(async move {
            load_review_settings(&store, None, ReviewSettingsScope::Defaults)
        });
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_SETTINGS.as_str(),
            loading,
            cx,
            |view, outcome, cx| {
                match outcome {
                    Ok(load) => view.review_defaults.set_load(load),
                    Err(error) => {
                        view.review_defaults.clear();
                        view.report(
                            None,
                            copy::REVIEW_SETTINGS_LOAD_FAILED.as_str(),
                            error.to_string(),
                            cx,
                        );
                    }
                }
                cx.notify();
            },
        );
    }

    fn request_review_default(&mut self, action: ReviewSettingsAction, cx: &mut Context<Self>) {
        if action == ReviewSettingsAction::CheckOwn(true) {
            self.asked = Some(SwitchOn::OwnReviews);
            cx.notify();
        } else {
            self.review_default_action(action, cx);
        }
    }

    pub(super) fn review_default_action(
        &mut self,
        action: ReviewSettingsAction,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let save = match self.review_defaults.apply(action) {
            Ok(Some(save)) => save,
            Ok(None) => return,
            Err(error) => {
                let detail = error.to_string();
                return self.report(None, copy::REVIEW_SETTINGS_SAVE_FAILED.as_str(), detail, cx);
            }
        };
        let store = Arc::clone(&self.store);
        let saving = cx.background_spawn(async move { save_review_settings(&store, None, save) });
        self.spawn_tracked(
            copy::JOB_SAVING_REVIEW_SETTINGS.as_str(),
            saving,
            cx,
            |view, outcome, cx| match outcome {
                Ok(()) => announce_review_change(cx),
                Err(error) => {
                    let detail = error.to_string();
                    view.report(None, copy::REVIEW_SETTINGS_SAVE_FAILED.as_str(), detail, cx);
                    view.load_review_defaults(cx);
                }
            },
        );
    }

    pub(super) fn review_defaults_group(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.model.page().selected != Some(SettingCategory::Agents)
            || self.model.scope() == SettingScope::Repository
        {
            return None;
        }
        let on_action: ActionHandler<ReviewSettingsAction> =
            bind(&cx.entity(), Self::request_review_default);
        automatic_review_settings_group(&self.review_defaults, &on_action)
    }
}
