use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, ElementId, Role, SharedString, Stateful, div};

use shared_types::agent_runtime::AgentRunId;

use crate::atoms::{IconName, IconSize, TooltipExt, icon_sized, named, press, pressable};
use crate::theme;

pub type RunOpen = Rc<dyn Fn(AgentRunId, &mut App)>;

pub fn agent_mark(
    id: impl Into<ElementId>,
    hint: SharedString,
    on_open: impl Fn(&mut App) + 'static,
) -> Stateful<Div> {
    let icon = icon_sized(IconName::Bot, IconSize::Tiny, theme::palette().text_muted);
    let open = press(move |_, _, cx| {
        cx.stop_propagation();
        on_open(cx)
    });
    named(pressable(div().flex_none().child(icon), id, open), Role::Button, hint.clone()).hint(hint)
}
