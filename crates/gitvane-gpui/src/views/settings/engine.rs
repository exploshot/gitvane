use gpui::{Context, Div, ParentElement, Task};

use super::SettingsView;
use crate::model::{ConsequenceView, ManagedCommand, ManagementConfirmation};
use crate::organisms::confirmation_card;

#[derive(Default)]
pub(super) struct EngineState {
    revoking: Option<(ManagementConfirmation, ManagedCommand)>,
    pairing: Option<Task<()>>,
}

impl EngineState {
    pub(super) fn clear_revoke(&mut self) {
        self.revoking = None;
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
    pub(super) fn revoke_section(&self, cx: &mut Context<Self>) -> Div {
        let confirmation = self.engine.revoking.as_ref().map(|(confirmation, _)| {
            let (confirm_entity, cancel_entity) = (cx.entity(), cx.entity());
            confirmation_card(
                confirmation,
                &ConsequenceView::none(),
                false,
                Box::new(move |_, _, cx| {
                    confirm_entity.update(cx, |view, cx| view.confirm_revoke(cx))
                }),
                Box::new(move |_, _, cx| {
                    cancel_entity.update(cx, |view, cx| view.cancel_revoke(cx))
                }),
            )
        });
        gpui::div().children(confirmation)
    }

    fn confirm_revoke(&mut self, cx: &mut Context<Self>) {
        if let Some((_, command)) = self.engine.revoking.take() {
            self.run_managed(command, cx);
        }
        cx.notify();
    }

    fn cancel_revoke(&mut self, cx: &mut Context<Self>) {
        self.engine.clear_revoke();
        cx.notify();
    }
}
