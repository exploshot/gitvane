use gpui::{Context, Div, Window};

use super::{RepositoryState, RepositoryView};
use crate::model::{ManagementTab, RepositorySettingsTab};
use crate::organisms::{management_section, management_sections};

impl RepositoryView {
    pub(super) fn submodule_sections(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.settings.tab() != Some(RepositorySettingsTab::Submodules) {
            return None;
        }
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let handler = self.management_handler(cx);
        let input =
            ManagementTab::Subtrees.input().map(|spec| self.management_field(spec, window, cx));
        Some(management_sections(
            [
                management_section(
                    ManagementTab::Submodules,
                    &self.management.submodules_body(),
                    None,
                    &handler,
                ),
                management_section(
                    ManagementTab::Subtrees,
                    &self.management.subtrees_body(),
                    input,
                    &handler,
                ),
            ],
            self.management.confirmation(&data.stashes),
            &handler,
        ))
    }
}
