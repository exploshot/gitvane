use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, rgb};
use shared_types::HistorySearchHit;

use crate::atoms::{press, pressable};
use crate::element_ids::{code_search_hit_id, code_search_hit_selector};
use crate::model::short_oid;
use crate::theme::{self, ThemeStyle};

pub fn code_search_hit(
    hit: &HistorySearchHit,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = code_search_hit_selector(&hit.sha);
    let short = short_oid(&hit.sha);
    pressable(
        div()
            .debug_selector(move || selector)
            .flex()
            .gap_2()
            .px_2()
            .py_0p5()
            .type_primary()
            .child(
                div()
                    .flex_none()
                    .font_family(theme::MONO_FONT_FAMILY)
                    .text_color(rgb(theme::palette().text_muted))
                    .child(SharedString::from(short)),
            )
            .child(layout::flexible().truncate().child(SharedString::from(hit.summary.clone()))),
        code_search_hit_id(&hit.sha),
        press(on_click),
    )
}
