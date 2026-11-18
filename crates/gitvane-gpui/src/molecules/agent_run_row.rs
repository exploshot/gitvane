use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb, rgba};

use crate::atoms::{
    BadgeTone, ClickHandler, IconButtonKind, IconName, IconSize, badge, icon_button, icon_sized,
    muted_text, pressable,
};
use crate::copy;
use crate::element_ids::agent_run_row_id;
use crate::model::{RunGroup, RunRow};
use crate::theme;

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
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child(
                            div().min_w_0().truncate().child(SharedString::from(row.title.clone())),
                        )
                        .child(badge(row.state_label, row.tone)),
                )
                .child(
                    muted_text(
                        [row.subtitle.as_str(), row.age.as_str()].join(copy::AGENT_RUNS_SEPARATOR),
                    )
                    .truncate()
                    .text_size(px(theme::TYPE_META_PX)),
                ),
        )
        .child(
            div()
                .flex_none()
                .opacity(theme::AGENT_RUN_CONTROLS_HIDDEN_OPACITY)
                .group_hover(ROW_GROUP, |shown| {
                    shown.opacity(theme::AGENT_RUN_CONTROLS_SHOWN_OPACITY)
                })
                .when(revealed, |shown| shown.opacity(theme::AGENT_RUN_CONTROLS_SHOWN_OPACITY))
                .child(trailing),
        );
    pressable(body, id, true, on_click)
}
