use gpui::prelude::*;
use gpui::{Div, Stateful, div};
use store::engine::MetricsSnapshot;

use crate::atoms::TooltipExt;
use crate::copy;
use crate::element_ids::FOOTER_ENGINE_METRICS_SELECTOR;
use crate::theme;

pub fn engine_metrics_badge(metrics: &MetricsSnapshot) -> Stateful<Div> {
    div()
        .id(FOOTER_ENGINE_METRICS_SELECTOR)
        .debug_selector(|| FOOTER_ENGINE_METRICS_SELECTOR.to_owned())
        .flex_none()
        .font_family(theme::MONO_FONT_FAMILY)
        .hint(copy::ENGINE_METRICS_TITLE)
        .child(copy::engine_metrics_label(metrics))
}
