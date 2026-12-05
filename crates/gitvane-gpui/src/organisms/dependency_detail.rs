use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use super::dependency_package_facts::{comparison_section, dependency_package_facts, lines};
use super::dependency_policy_form::PolicyHost;
use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconButtonKind, IconName, action_click, badge, button,
    icon_button, mono_text, muted_text, outline_chip, press, press_if, pressable, section_title,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_ORIGIN_ID, DEPENDENCY_DETAIL_CLOSE_ID, DEPENDENCY_DETAIL_SELECTOR,
    DEPENDENCY_REFRESH_ID, DEPENDENCY_SCAN_ID, DEPENDENCY_SETTINGS_ID, DEPENDENCY_SYNC_ID,
    dependencies_part_id,
};
use crate::model::{
    DependencyAction, DependencyDeltaDetailView, DependencyDetailView, DependencyInventoryRowView,
    DependencyOriginView, StatusNote,
};
use crate::molecules::{dependency_entry, dependency_status_pills};
use crate::theme;
use gpui_base::v_flex;

const DEPENDENCY_DELTA_SCOPE: &str = "delta";
const DEPENDENCY_PACKAGE_SCOPE: &str = "package";

fn origin_row(origin: &DependencyOriginView, on_action: &ActionHandler<DependencyAction>) -> Div {
    let line = SharedString::from(origin.line.clone());
    let body = if origin.openable {
        pressable(
            div().text_sm().text_color(rgb(theme::palette().accent)).child(line),
            DEPENDENCIES_ORIGIN_ID,
            press(action_click(on_action, DependencyAction::OpenOrigin)),
        )
        .into_any_element()
    } else {
        muted_text(line).into_any_element()
    };
    v_flex().child(section_title(copy::DEPENDENCY_ORIGIN_TITLE)).child(body)
}

fn chip_row(row: &DependencyInventoryRowView) -> Div {
    let relation = if row.direct {
        copy::DEPENDENCY_DETAIL_DIRECT
    } else {
        copy::DEPENDENCY_DETAIL_TRANSITIVE
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(outline_chip(row.ecosystem, row.ecosystem_tone))
        .child(outline_chip(relation, BadgeTone::Neutral))
        .child(outline_chip(SharedString::from(row.manifest.clone()), BadgeTone::Neutral))
}

fn close_button(on_action: &ActionHandler<DependencyAction>) -> impl IntoElement {
    icon_button(
        DEPENDENCY_DETAIL_CLOSE_ID,
        IconName::X,
        copy::DEPENDENCY_DETAIL_CLOSE,
        IconButtonKind::Compact,
        press(action_click(on_action, DependencyAction::CloseDetail)),
    )
}

fn pane_frame(scope: &str, name: &str, version: Option<&str>) -> Stateful<Div> {
    let key = match version {
        Some(version) => format!("{scope}-{name}-{version}"),
        None => format!("{scope}-{name}"),
    };
    div()
        .debug_selector(|| DEPENDENCY_DETAIL_SELECTOR.to_owned())
        .id(dependencies_part_id(DEPENDENCY_DETAIL_SELECTOR, key))
        .flex()
        .flex_col()
        .gap_2()
        .h_full()
        .p(px(theme::PANEL_PADDING_X_PX))
        .overflow_y_scroll()
}

pub fn dependency_delta_pane(
    view: &DependencyDeltaDetailView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let heading = div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().min_w_0().truncate().child(SharedString::from(view.name.clone())))
        .child(badge(view.kind.label(), view.kind.tone()))
        .child(div().ml_auto().child(close_button(on_action)));
    pane_frame(DEPENDENCY_DELTA_SCOPE, &view.name, view.version.as_deref())
        .child(heading)
        .children(view.blocks.iter().map(|(title, entries)| lines(title, entries)))
}

pub fn dependency_detail_pane(
    view: &DependencyDetailView,
    host: Option<PolicyHost<'_>>,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let heading = div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().min_w_0().truncate().child(SharedString::from(view.name.clone())))
        .children(view.row.as_ref().map(|row| {
            mono_text(SharedString::from(row.version.clone()), theme::palette().text_muted)
        }))
        .child(
            div()
                .ml_auto()
                .flex()
                .items_center()
                .gap_2()
                .child(icon_button(
                    DEPENDENCY_SETTINGS_ID,
                    IconName::Settings,
                    copy::DEPENDENCY_SETTINGS,
                    IconButtonKind::Compact,
                    press(action_click(on_action, DependencyAction::OpenSettings)),
                ))
                .child(close_button(on_action)),
        );
    let actions = div().flex().flex_wrap().items_center().gap_2().children(
        [
            (DEPENDENCY_REFRESH_ID, copy::DEPENDENCY_REFRESH, true, DependencyAction::Refresh),
            (DEPENDENCY_SCAN_ID, copy::DEPENDENCY_SCAN, view.online, DependencyAction::Scan),
            (DEPENDENCY_SYNC_ID, copy::DEPENDENCY_SYNC, view.online, DependencyAction::SyncCorpus),
        ]
        .map(|(id, label, enabled, action)| {
            button(
                ButtonKind::Secondary,
                id,
                label,
                press_if(enabled, action_click(on_action, action)),
            )
        }),
    );
    let version = view.row.as_ref().map(|row| row.version.as_str());
    pane_frame(DEPENDENCY_PACKAGE_SCOPE, &view.name, version)
        .child(heading)
        .children(view.row.as_ref().map(chip_row))
        .child(dependency_status_pills(
            view.status,
            view.row.as_ref().map_or(&StatusNote::None, |row| &row.status_note),
            view.row.as_ref().and_then(|row| row.update),
        ))
        .child(muted_text(SharedString::from(view.summary.clone())))
        .child(actions)
        .children(view.origin.as_ref().map(|origin| origin_row(origin, on_action)))
        .children(
            view.facts
                .as_ref()
                .zip(host)
                .map(|(facts, host)| dependency_package_facts(facts, host, on_action)),
        )
        .children(view.rows.iter().map(dependency_entry))
        .children(comparison_section(&view.comparison))
        .child(lines(copy::DEPENDENCY_EVIDENCE_TITLE, &view.evidence))
        .child(lines(copy::DEPENDENCY_CORPUS_TITLE, &view.corpus))
}
