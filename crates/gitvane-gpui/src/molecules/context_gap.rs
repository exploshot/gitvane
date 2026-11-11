use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, Stateful, div, px};

use crate::atoms::{IconName, icon, pressable, text_tooltip};
use crate::copy;
use crate::element_ids::{diff_context_id, diff_context_selector};
use crate::model::{ContextDirection, ContextIntent, GapRow};
use crate::molecules::hunk_band;
use crate::theme;

pub type GapAction = Rc<dyn Fn(usize, usize, ContextIntent, &mut App)>;

fn control(row: &GapRow, intent: ContextIntent, body: Div, on_intent: &GapAction) -> Stateful<Div> {
    let (file, gap) = (row.file, row.gap);
    let action = Rc::clone(on_intent);
    pressable(
        body.flex().items_center(),
        diff_context_id(intent, file, gap),
        !row.loading,
        move |_, _, cx| action(file, gap, intent, cx),
    )
    .debug_selector(move || diff_context_selector(intent, file, gap))
}

fn chevron(
    row: &GapRow,
    direction: ContextDirection,
    tip: &'static str,
    name: IconName,
    on_intent: &GapAction,
) -> Stateful<Div> {
    let body = div().child(icon(name, theme::palette().diff_hunk_text));
    control(row, ContextIntent::Expand(direction), body, on_intent).tooltip(text_tooltip(tip))
}

pub fn context_gap(row: &GapRow, on_intent: &GapAction) -> Div {
    let label = if row.count > 0 {
        SharedString::from(copy::diff_context_count(row.count))
    } else {
        SharedString::from(copy::DIFF_CONTEXT_ALL_SHOWN)
    };
    hunk_band()
        .gap(px(theme::DIFF_CONTEXT_GAP_PX))
        .when(row.allow_up && row.count > 0, |band| {
            band.child(chevron(
                row,
                ContextDirection::Up,
                copy::DIFF_CONTEXT_ABOVE,
                IconName::ChevronUp,
                on_intent,
            ))
        })
        .when(row.allow_down && row.count > 0, |band| {
            band.child(chevron(
                row,
                ContextDirection::Down,
                copy::DIFF_CONTEXT_BELOW,
                IconName::ChevronDown,
                on_intent,
            ))
        })
        .when(!row.loading, |band| band.child(div().child(label)))
        .when(row.expanded, |band| {
            band.child(control(
                row,
                ContextIntent::Less,
                div().child(copy::DIFF_CONTEXT_LESS),
                on_intent,
            ))
        })
}
