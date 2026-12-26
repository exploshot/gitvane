use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, FontWeight, MouseButton, MouseDownEvent, Rgba, Role, SharedString,
    Stateful, Window, div, px, rgb,
};

use crate::atoms::{
    CountStyle, IconSize, TooltipExt, count_pill, icon_sized, named, press, pressable, ref_glyph,
};
use crate::copy;
use crate::element_ids::{ref_row_id, ref_row_selector};
use crate::model::{RefRowKind, RefRowView, WorktreeReadout};
use crate::molecules::worktree_overlap_mark;
use crate::theme;

fn counter(text: String, color: u32) -> Div {
    div().flex_none().child(SharedString::from(text)).text_color(rgb(color))
}

fn diverged(row: &RefRowView) -> bool {
    row.ahead > 0 || row.behind > 0
}

fn counters(row: &RefRowView) -> Div {
    let palette = theme::palette();
    layout::inline(px(theme::SPACE_6_PX))
        .flex_none()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .when(diverged(row), |element| {
            element
                .child(counter(copy::ahead_arrow(row.ahead), palette.success))
                .child(counter(copy::behind_arrow(row.behind), palette.blue))
        })
        .children(match row.readout {
            Some(WorktreeReadout::Counts(counts)) if counts.total() > 0 => {
                Some(count_pill(counts.total().to_string(), CountStyle::Pill))
            }
            _ => None,
        })
}

pub fn ref_row_highlighted(row: &RefRowView, selected: bool) -> bool {
    selected || row.current
}

pub fn ref_row(
    row: &RefRowView,
    selected: bool,
    indented: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_context: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = ref_row_selector(&row.id);
    let palette = theme::palette();
    let leading =
        if indented { theme::SPACE_8_PX + theme::REF_ROW_INDENT_PX } else { theme::SPACE_8_PX };
    let label_color = if row.current { palette.text } else { palette.text_muted };
    let highlighted = ref_row_highlighted(row, selected);
    let hover_fill: Rgba =
        if highlighted { palette.accent_bg.rgba() } else { rgb(palette.surface) };
    let base = layout::inline(px(theme::SPACE_6_PX))
        .debug_selector(move || selector.clone())
        .relative()
        .h(px(theme::sized(theme::ROW_H_PX)))
        .mx(px(theme::REF_ROW_INSET_PX))
        .pl(px(leading))
        .pr(px(theme::SPACE_8_PX))
        .rounded(px(theme::RADIUS_SM_PX))
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .when(row.current, |element| element.font_weight(FontWeight::SEMIBOLD))
        .on_mouse_down(MouseButton::Right, on_context)
        .when(highlighted, |element| element.bg(palette.accent_bg.rgba()))
        .when_some(row.color, |element, index| {
            element.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(theme::REF_ROW_HEAD_BAR_PX))
                    .bg(rgb(theme::GRAPH_LANE_COLORS[index])),
            )
        })
        .child(icon_sized(ref_glyph(row.kind), IconSize::Nav, label_color))
        .child(
            layout::flexible()
                .truncate()
                .text_color(rgb(label_color))
                .child(SharedString::from(row.label.clone())),
        )
        .children(row.meta.clone().map(|meta| {
            div()
                .flex_none()
                .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                .text_color(rgb(palette.text_muted))
                .child(SharedString::from(meta))
        }))
        .child(counters(row))
        .children(
            (row.kind == RefRowKind::Worktree)
                .then(|| worktree_overlap_mark(&row.id, row.overlap_hint.as_deref())),
        );
    named(pressable(base, ref_row_id(&row.id), press(on_click)), Role::Button, row.label.clone())
        .hover(move |style| style.bg(hover_fill))
        .when_some(row.tooltip.clone(), |element, tooltip| element.card_hint(tooltip))
}
