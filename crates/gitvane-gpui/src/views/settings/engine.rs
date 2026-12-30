use gpui::{Context, Div, Task};

use super::SettingsView;
use crate::model::{ManagedCommand, ManagementConfirmation};

#[derive(Default)]
pub(super) struct EngineState {
    revoking: Option<(ManagementConfirmation, ManagedCommand)>,
    pairing: Option<Task<()>>,
}

impl EngineState {
    pub(super) fn clear_revoke(&mut self) {
        self.revoking = None;
    }

    pub(super) fn is_asking(&self) -> bool {
        self.revoking.is_some()
    }

    pub(super) fn begin_revoke(
        &mut self,
        confirmation: ManagementConfirmation,
        command: ManagedCommand,
    ) {
        self.revoking = Some((confirmation, command));
    }

    pub(super) fn follow_pairing(&mut self, task: Task<()>) {
        self.pairing = Some(task);
    }
}

impl SettingsView {
    pub(super) fn revoke_question(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.engine
            .revoking
            .as_ref()
            .map(|(confirmation, _)| Self::question_card(confirmation, Self::confirm_revoke, cx))
    }

    fn confirm_revoke(&mut self, cx: &mut Context<Self>) {
        if let Some((_, command)) = self.engine.revoking.take() {
            self.run_managed(command, cx);
        }
        cx.notify();
    }
}
