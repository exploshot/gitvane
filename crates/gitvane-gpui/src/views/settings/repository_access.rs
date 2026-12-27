use std::path::PathBuf;
use std::rc::Rc;

use gpui::{Context, Div, ParentElement, div};

use super::SettingsView;
use crate::model::{PendingChange, RepositorySettingsAction, RepositorySettingsModel};
use crate::organisms::{
    AccessListing, RepositorySettingsHandler, access_confirmation, repository_access_group,
};
use crate::views::grants::{GrantHost, GrantServices, authorize_grant, load_grants, revoke_grant};

impl GrantHost for SettingsView {
    fn grant_model(&mut self) -> &mut RepositorySettingsModel {
        &mut self.access
    }

    fn grant_services(&self) -> Option<GrantServices> {
        let runtime = self.backend.as_ref()?.engine()?.clone();
        Some((runtime, self.jobs.clone(), self.messages.clone()))
    }

    fn open_folders(&self) -> Vec<PathBuf> {
        self.open_repositories.clone()
    }
}

impl SettingsView {
    pub(super) fn load_repository_access(&mut self, cx: &mut Context<Self>) {
        load_grants(self, cx);
    }

    pub(super) fn repository_access_section(&self, cx: &mut Context<Self>) -> Div {
        let group = repository_access_group(
            &self.access.access(),
            AccessListing::Everywhere,
            &self.access_handler(cx),
        );
        div().child(group)
    }

    pub(super) fn repository_access_question(&self, cx: &mut Context<Self>) -> Option<Div> {
        let confirmation = self.access.confirmation()?;
        Some(access_confirmation(confirmation, &self.access_handler(cx)))
    }

    fn access_handler(&self, cx: &mut Context<Self>) -> RepositorySettingsHandler {
        let entity = cx.entity();
        Rc::new(move |action, cx| entity.update(cx, |view, cx| view.access_action(action, cx)))
    }

    fn access_action(&mut self, action: RepositorySettingsAction, cx: &mut Context<Self>) {
        match action {
            RepositorySettingsAction::Authorize => authorize_grant(self, cx),
            RepositorySettingsAction::CancelRevoke => self.access.cancel_revoke(),
            RepositorySettingsAction::RevokeGrant(identity) => {
                let open = self.access.access().open;
                let asked = self.access.request_revoke(&identity, &open);
                if let Err(refusal) = asked {
                    self.messages
                        .update(cx, |messages, cx| messages.push_warning(refusal.line(), cx));
                }
            }
            RepositorySettingsAction::ConfirmRevoke => match self.access.confirm_revoke() {
                Ok(Some(PendingChange::Revoke(identity))) => revoke_grant(self, identity, cx),
                Ok(_) => {}
                Err(error) => self.messages.update(cx, |messages, cx| {
                    messages.push_error(crate::copy::GRANT_REVOKE_FAILED, &error, cx)
                }),
            },
            _ => {}
        }
        cx.notify();
    }
}
