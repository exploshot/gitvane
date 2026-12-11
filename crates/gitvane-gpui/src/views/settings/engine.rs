use gpui::{Context, Div, ParentElement};

use super::SettingsView;
use crate::model::{ConsequenceView, ManagedCommand, ManagementConfirmation};
use crate::organisms::confirmation_card;

#[derive(Default)]
pub(super) struct EngineState {
    revoking: Option<(String, String)>,
}

impl EngineState {
    pub(super) fn clear_revoke(&mut self) {
        self.revoking = None;
    }

    pub(super) fn begin_revoke(&mut self, key: String, destination: String) {
        self.revoking = Some((key, destination));
    }
}

impl SettingsView {
    pub(super) fn engine_section(&self, cx: &mut Context<Self>) -> Div {
        let confirmation = self.engine.revoking.as_ref().map(|(_, destination)| {
            let (confirm_entity, cancel_entity) = (cx.entity(), cx.entity());
            confirmation_card(
                &ManagementConfirmation::revoke_consent(destination.clone()),
                &ConsequenceView::none(),
                Box::new(move |_, _, cx| {
                    confirm_entity.update(cx, |view, cx| view.confirm_consent_revoke(cx))
                }),
                Box::new(move |_, _, cx| {
                    cancel_entity.update(cx, |view, cx| view.cancel_consent_revoke(cx))
                }),
            )
        });
        gpui::div().children(confirmation)
    }

    fn confirm_consent_revoke(&mut self, cx: &mut Context<Self>) {
        if let Some((key, _)) = self.engine.revoking.take() {
            self.run_managed(ManagedCommand::RevokeConsent(key), cx);
        }
        cx.notify();
    }

    fn cancel_consent_revoke(&mut self, cx: &mut Context<Self>) {
        self.engine.clear_revoke();
        cx.notify();
    }
}
