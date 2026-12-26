use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb, rgba};
use shared_types::agent_run_metrics::RunProgress;
use shared_types::{AgentRun, RunState};

use crate::atoms::{
    StatusKind, badge, hover_reveal, muted_text, press, pressable, progress_bar, status_icon,
};
use crate::element_ids::agent_run_row_id;
use crate::model::{RunGroup, run_kind_label, run_state_label, run_state_tone, run_title};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

const REVEAL_SUFFIX: &str = "-controls";
const ROW_GROUP: &str = "agent-run-row";

fn state_kind(state: RunState) -> StatusKind {
    match RunGroup::of(state) {
        RunGroup::NeedsYou => StatusKind::Attention,
        RunGroup::Active => StatusKind::Running,
        RunGroup::Queued => StatusKind::Pending,
        RunGroup::Finished => StatusKind::of_tone(run_state_tone(state)),
    }
}

fn leading_icon(state: RunState) -> Div {
    let color = run_state_tone(state).color();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::AGENT_RUN_ICON_BOX_PX))
        .radius_md()
        .bg(rgba((color << 8) | theme::AGENT_TONE_WASH_ALPHA))
        .child(status_icon(state_kind(state), color))
}

pub fn agent_run_row(
    run: &AgentRun,
    progress: RunProgress,
    selected: bool,
    controls: Vec<Stateful<Div>>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let id = agent_run_row_id(&run.run_id);
    let selector = id.clone();
    let trailing = layout::inline(layout::COMPACT).flex_none().children(controls);
    let body = layout::inline(px(theme::SPACE_8_PX))
        .group(ROW_GROUP)
        .debug_selector(move || selector.to_string())
        .h(px(theme::AGENT_RUN_ROW_HEIGHT_PX))
        .px(px(theme::SPACE_8_PX))
        .when(selected, |body| body.bg(palette.accent_bg.rgba()))
        .hover(|hover| hover.bg(rgb(palette.wash_hover)))
        .child(leading_icon(run.state))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .type_primary()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(run_title(run))),
                )
                .child(
                    muted_text(run_kind_label(run.kind))
                        .truncate()
                        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX))),
                ),
        )
        .child(hover_reveal(
            SharedString::from(format!("{id}{REVEAL_SUFFIX}")),
            div().flex_none().child(trailing),
            ROW_GROUP,
            selected,
        ))
        .child(
            v_flex()
                .flex_none()
                .items_end()
                .gap_1()
                .child(badge(run_state_label(run.state), run_state_tone(run.state)))
                .children(progress.percent().map(progress_bar)),
        );
    pressable(body, id, press(on_click))
}
