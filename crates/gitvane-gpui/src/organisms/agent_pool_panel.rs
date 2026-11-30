use gpui::prelude::*;
use gpui::{AnyElement, SharedString, div};

use crate::atoms::{ButtonKind, IconName, button, muted_text};
use crate::copy;
use crate::element_ids::{AGENT_POOL_PANEL_SELECTOR, AGENT_POOL_SETTINGS_ID};
use crate::model::AgentEnvironmentModel;
use crate::molecules::{centred_empty_state, inspector_field_row, titled_section, value_row};
use crate::shortcuts::OpenSettings;
use crate::theme;
use gpui_base::v_flex;

fn settings_button() -> impl IntoElement {
    button(
        ButtonKind::Secondary,
        AGENT_POOL_SETTINGS_ID,
        copy::PALETTE_ACTION_SETTINGS,
        true,
        |_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx),
    )
}

pub fn agent_pool_panel(model: &AgentEnvironmentModel) -> AnyElement {
    let body = match model.pool.ready() {
        None => div(),
        Some(pool) if pool.rows.is_empty() => centred_empty_state(
            IconName::Bot,
            copy::AGENT_POOL_EMPTY_TITLE,
            copy::AGENT_POOL_EMPTY,
            AGENT_POOL_PANEL_SELECTOR,
        )
        .child(settings_button()),
        Some(pool) => v_flex()
            .gap_2()
            .child(inspector_field_row(
                copy::AGENT_POOL_FACT_CONCURRENCY,
                SharedString::from(pool.concurrency.to_string()),
                None,
            ))
            .child(titled_section(
                copy::AGENT_POOL_ACCOUNTS_TITLE,
                [],
                pool.rows.iter().map(value_row),
                copy::AGENT_POOL_EMPTY,
            ))
            .child(muted_text(copy::AGENT_POOL_READ_ONLY))
            .child(settings_button()),
    };
    v_flex()
        .debug_selector(|| AGENT_POOL_PANEL_SELECTOR.to_owned())
        .gap(gpui::px(theme::AGENT_INSPECTOR_GAP_PX))
        .child(body)
        .into_any_element()
}
