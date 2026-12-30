use crate::views::bind;

use gpui::{AnyElement, Context, Div, Window};

use super::SettingsView;
use crate::model::{LayerAction, ManagedCommand, ManagedPage};
use crate::organisms::{layer_build, layer_dialog};

impl SettingsView {
    pub(super) fn layers_section(&self, layers: Vec<AnyElement>, cx: &mut Context<Self>) -> Div {
        layer_build(&bind(&cx.entity(), Self::layer_action), layers)
    }

    pub(super) fn layer_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let on_action = bind(&cx.entity(), Self::layer_action);
        let dialog = (self.managed_page() == Some(ManagedPage::UserLayers))
            .then(|| layer_dialog(&self.layers, &self.layer_focus.trap, &on_action))
            .flatten();
        self.layer_focus.follow(dialog.is_some(), window, cx);
        dialog
    }

    pub fn layer_action(&mut self, action: LayerAction, cx: &mut Context<Self>) {
        match action {
            LayerAction::Open => self.layers.open(),
            LayerAction::Cancel => self.layers.close(),
            LayerAction::SetSourceMenu(open) => self.layers.source_menu = open,
            LayerAction::PickSource(source) => self.layers.pick_source(source),
            LayerAction::Edit(field, text) => self.layers.set_text(field, text),
            LayerAction::Build => {
                self.layers.close();
                self.run_managed(self.layers.command(), cx)
            }
            LayerAction::Refresh => self.run_managed(ManagedCommand::RefreshLayers, cx),
        }
        cx.notify();
    }
}
