use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb, rgba};

use crate::atoms::{
    BadgeTone, ClickHandler, IconButtonKind, IconName, IconSize, badge, hover_reveal, icon_button,
    icon_sized, muted_text, pressable, progress_bar_indeterminate,
};
use crate::element_ids::agent_run_row_id;
use crate::model::{RunGroup, RunRow};
use crate::theme;
use gpui_base::v_flex;

const ROW_GROUP: &str = "agent-run-row";

pub struct RunRowControl {
    pub id: SharedString,
    pub icon: IconName,
    pub label: &'static str,
    pub on_click: ClickHandler,
}

fn state_icon(row: &RunRow) -> IconName {
    match row.group {
        RunGroup::NeedsYou => IconName::TriangleAlert,
        RunGroup::Active => IconName::LoaderCircle,
        RunGroup::Queued => IconName::Clock,
        RunGroup::Finished => match row.tone {
            BadgeTone::Success => IconName::CircleCheck,
            BadgeTone::Danger => IconName::CircleX,
            _ => IconName::CircleDot,
        },
    }
}

fn leading_icon(row: &RunRow) -> Div {
    let color = row.tone.color();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::AGENT_RUN_ICON_BOX_PX))
        .rounded_md()
        .bg(rgba((color << 8) | theme::AGENT_TONE_WASH_ALPHA))
        .child(icon_sized(state_icon(row), IconSize::Status, color))
}

pub fn agent_run_row(
    row: &RunRow,
    controls: Vec<RunRowControl>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let id = agent_run_row_id(&row.id);
    let selector = id.clone();
    let revealed = row.selected;
    let trailing = div().flex().flex_none().items_center().gap_1().children(
        controls.into_iter().map(|control| {
            icon_button(
                control.id,
                control.icon,
                control.label,
                IconButtonKind::Compact { enabled: true },
                control.on_click,
            )
        }),
    );
    let body = div()
        .group(ROW_GROUP)
        .debug_selector(move || selector.to_string())
        .flex()
        .items_center()
        .gap(px(theme::AGENT_RUN_ROW_GAP_PX))
        .h(px(theme::AGENT_RUN_ROW_HEIGHT_PX))
        .px(px(theme::AGENT_RUN_ROW_PADDING_X_PX))
        .when(row.selected, |body| body.bg(palette.accent_bg.rgba()))
        .hover(|hover| hover.bg(rgb(palette.wash_hover)))
        .child(leading_icon(row))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(row.title.clone())),
                )
                .child(
                    muted_text(SharedString::from(row.subtitle.clone()))
                        .truncate()
                        .text_size(px(theme::TYPE_META_PX)),
                ),
        )
        .child(hover_reveal(div().flex_none(), ROW_GROUP, revealed).child(trailing))
        .child(
            v_flex()
                .flex_none()
                .items_end()
                .gap_1()
                .child(badge(row.state_label, row.tone))
                .children(row.progress.then(progress_bar_indeterminate)),
        );
    pressable(body, id, true, on_click)
}
