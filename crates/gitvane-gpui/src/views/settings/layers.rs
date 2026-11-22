use std::rc::Rc;

use gpui::{AnyElement, Context, Div, KeyDownEvent};

use super::SettingsView;
use crate::atoms::{ActionHandler, edited_text};
use crate::element_ids::{KEY_ENTER, KEY_ESCAPE, KEY_TAB};
use crate::model::{LayerAction, LayerForm, ManagedCommand};
use crate::organisms::layer_build;

#[derive(Default)]
pub(super) struct LayersState {
    pub(super) form: LayerForm,
}

impl LayersState {
    pub(super) fn unfocus(&mut self) {
        self.form.focus(None);
    }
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
            LayerAction::CycleSource => self.layers.form.cycle_source(),
            LayerAction::Focus(field) => self.layers.form.focus(Some(field)),
            LayerAction::Build => self.run_managed(self.layers.form.command(), cx),
            LayerAction::Refresh => self.run_managed(ManagedCommand::RefreshLayers, cx),
        }
        cx.notify();
    }

    pub(super) fn layer_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(field) = self.layers.form.focused() else {
            return false;
        };
        match event.keystroke.key.as_str() {
            KEY_ENTER => self.run_managed(self.layers.form.command(), cx),
            KEY_TAB => self.layers.form.focus_next(),
            KEY_ESCAPE => self.layers.form.focus(None),
            _ => {
                if let Some(edited) =
                    edited_text(self.layers.form.text(field), &event.keystroke, false, cx)
                {
                    self.layers.form.set_text(field, edited);
                }
            }
        }
        cx.notify();
        true
    }
}
