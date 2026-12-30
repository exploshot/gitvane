use gpui::prelude::*;
use gpui::{AnyElement, div};

use crate::atoms::{BadgeTone, IconName, badge, secondary_button};
use crate::copy;
use crate::element_ids::{
    AGENT_POOL_CONCURRENCY_ID, AGENT_POOL_PANEL_SELECTOR, AGENT_POOL_SETTINGS_ID,
};
use crate::model::AgentEnvironmentModel;
use crate::molecules::{centred_empty_state, label_actions_row, titled_section, value_row};
use crate::shortcuts::OpenSettings;
use crate::theme;
use gpui_base::v_flex;

fn settings_button() -> impl IntoElement {
    secondary_button(AGENT_POOL_SETTINGS_ID, copy::PALETTE_ACTION_SETTINGS, |_, window, cx| {
        window.dispatch_action(Box::new(OpenSettings), cx)
    })
}

pub fn agent_pool_panel(model: &AgentEnvironmentModel) -> AnyElement {
    let body = match model.pool.ready() {
        None => div(),
        Some((_, rows)) if rows.is_empty() => centred_empty_state(
            IconName::Bot,
            copy::AGENT_POOL_EMPTY_TITLE,
            copy::AGENT_POOL_EMPTY,
            AGENT_POOL_PANEL_SELECTOR,
        )
        .child(settings_button()),
        Some((concurrency, rows)) => v_flex()
            .gap_2()
            .child(label_actions_row(
                AGENT_POOL_CONCURRENCY_ID.into(),
                copy::AGENT_POOL_FACT_CONCURRENCY,
                &copy::ABOUT_ROW_AGENT_POOL,
                [
                    badge(concurrency.to_string(), BadgeTone::Neutral).into_any_element(),
                    settings_button().into_any_element(),
                ],
            ))
            .child(titled_section(
                copy::AGENT_POOL_ACCOUNTS_TITLE,
                [],
                rows.iter().map(value_row),
                copy::AGENT_POOL_EMPTY,
            )),
    };
    v_flex()
        .debug_selector(|| AGENT_POOL_PANEL_SELECTOR.to_owned())
        .gap(gpui::px(theme::SPACE_16_PX))
        .child(body)
        .into_any_element()
}
