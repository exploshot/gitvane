use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px};

use crate::atoms::{ActionHandler, action_click, meta_text, pressable};
use crate::element_ids::{DEPENDENCY_SURFACE_ROW, dependencies_row_id};
use crate::model::{DependencyAction, DependencyInventoryRowView};
use crate::molecules::dependency_status_icon;
use crate::theme;

pub fn dependency_inventory_row(
    row: &DependencyInventoryRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let key = row.key.to_string();
    let body = div()
        .h(px(theme::DEPENDENCY_ROW_HEIGHT_PX))
        .w_full()
        .px(px(theme::PANEL_PADDING_X_PX))
        .flex()
        .items_center()
        .gap_2()
        .when(row.selected, |body| body.bg(theme::palette().accent_bg.rgba()))
        .child(dependency_status_icon(DEPENDENCY_SURFACE_ROW, &key, row.status))
        .child(div().min_w_0().truncate().child(SharedString::from(row.name.clone())))
        .child(meta_text(SharedString::from(row.version.clone())))
        .children(row.via.iter().map(|via| meta_text(SharedString::from(via.clone()))))
        .child(div().ml_auto().child(meta_text(row.ecosystem)));
    pressable(
        body,
        dependencies_row_id(row.key),
        true,
        action_click(on_action, DependencyAction::SelectRow(row.key)),
    )
}
