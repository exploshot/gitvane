use std::rc::Rc;

use gpui::{AnyElement, Context, Div};

use super::SettingsView;
use crate::atoms::ActionHandler;
use crate::model::{LayerAction, LayerForm, ManagedCommand};
use crate::organisms::layer_build;

#[derive(Default)]
pub(super) struct LayersState {
    pub(super) form: LayerForm,
}

impl SettingsView {
    pub(super) fn layers_section(&self, layers: Vec<AnyElement>, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let on_action: ActionHandler<LayerAction> =
            Rc::new(move |action, cx| entity.update(cx, |view, cx| view.layer_action(action, cx)));
        layer_build(&self.layers.form, &on_action, layers)
    }

    pub fn layer_action(&mut self, action: LayerAction, cx: &mut Context<Self>) {
        match action {
            LayerAction::SetSourceMenu(open) => self.layers.form.set_source_menu(open),
            LayerAction::PickSource(source) => self.layers.form.pick_source(source),
            LayerAction::Edit(field, text) => self.layers.form.set_text(field, text),
            LayerAction::Build => self.run_managed(self.layers.form.command(), cx),
            LayerAction::Refresh => self.run_managed(ManagedCommand::RefreshLayers, cx),
        }
        cx.notify();
    }
}
