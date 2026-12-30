use crate::messages::push_failure;
use crate::views::bind;
use std::path::PathBuf;

use gpui::{Context, Div, ParentElement, div};

use super::SettingsView;
use crate::model::{PendingChange, RepositorySettingsAction, RepositorySettingsModel};
use crate::organisms::{AccessListing, access_confirmation, repository_access_group};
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
            &bind(&cx.entity(), Self::access_action),
        );
        div().child(group)
    }

    pub(super) fn repository_access_question(&self, cx: &mut Context<Self>) -> Option<Div> {
        let confirmation = self.access.confirmation()?;
        Some(access_confirmation(confirmation, &bind(&cx.entity(), Self::access_action)))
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
                Err(error) => {
                    push_failure(&self.messages, crate::copy::GRANT_REVOKE_FAILED, &error, cx)
                }
            },
            _ => {}
        }
        cx.notify();
    }
}
