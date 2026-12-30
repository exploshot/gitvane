use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};
use shared_types::{AgentRun, RunState};

use crate::atoms::{
    ClickHandler, StatusKind, TooltipExt, meta_text, press, pressable, status_icon, text_action,
};
use crate::copy;
use crate::element_ids::{AGENT_RUN_ADD_SIGN_IN_PREFIX, agent_run_row_id};
use crate::model::{RunGroup, run_kind_label, run_state_tone, run_title};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn state_kind(state: RunState) -> StatusKind {
    match RunGroup::of(state) {
        RunGroup::NeedsYou => StatusKind::Attention,
        RunGroup::Active => StatusKind::Running,
        RunGroup::Queued => StatusKind::Pending,
        RunGroup::Finished => StatusKind::of_tone(run_state_tone(state)),
    }
}

pub fn agent_run_row(
    run: &AgentRun,
    age: String,
    selected: bool,
    repository: Option<String>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    add_sign_in: Option<ClickHandler>,
) -> Stateful<Div> {
    let palette = theme::palette();
    let id = agent_run_row_id(&run.run_id);
    let selector = id.clone();
    let title = SharedString::from(run_title(run));
    let kind = run_kind_label(run.kind);
    let meta = match run.state {
        RunState::Queued if add_sign_in.is_some() => copy::RUN_SIGN_INS_IN_USE.to_owned(),
        RunState::Queued => copy::agent_run_queued_line(kind),
        _ => kind.to_owned(),
    };
    let meta = match repository {
        Some(repository) => [repository, meta].join(copy::DOT_SEPARATOR),
        None => meta,
    };
    let trailing = match add_sign_in {
        Some(add) => {
            let id = format!("{AGENT_RUN_ADD_SIGN_IN_PREFIX}{}", run.run_id.to_hex());
            let add: ClickHandler = Box::new(move |event, window, cx| {
                cx.stop_propagation();
                add(event, window, cx)
            });
            text_action(SharedString::from(id), copy::RUN_ADD_SIGN_IN, Some(add))
                .flex_none()
                .into_any_element()
        }
        None => meta_text(age).flex_none().into_any_element(),
    };
    let body = layout::row(px(theme::SPACE_8_PX))
        .debug_selector(move || selector.to_string())
        .items_start()
        .h(px(theme::AGENT_RUN_ROW_HEIGHT_PX))
        .px(px(theme::SPACE_14_PX))
        .py(px(theme::SPACE_6_PX))
        .overflow_hidden()
        .when(selected, |body| body.bg(palette.accent_bg.rgba()))
        .hover(|hover| hover.bg(rgb(palette.wash_hover)))
        .child(
            div()
                .flex_none()
                .child(status_icon(state_kind(run.state), run_state_tone(run.state).color())),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .type_primary()
                        .line_clamp(theme::AGENT_RUN_TITLE_LINES)
                        .child(title.clone()),
                )
                .child(
                    layout::inline(layout::NORMAL)
                        .justify_between()
                        .child(meta_text(meta).truncate())
                        .child(trailing),
                ),
        );
    pressable(body, id, press(on_click)).hint(title)
}
