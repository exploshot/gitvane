use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FontWeight, SharedString, div, px, rgb};
use gpui_component::scroll::Scrollable;

use super::dependency_package_facts::{
    advisory_section, changelog_section, comparison_section, dependency_package_facts, lines,
    policy_section, timeline_section,
};
use super::dependency_policy_form::PolicyHost;
use crate::atoms::{
    ActionHandler, ChipSize, IconButtonKind, IconName, ScrollRegion, action_press, badge,
    icon_button, meta_text, mono_text, muted_text, outline_chip, pressable, skeleton_line,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_ORIGIN_ID, DEPENDENCY_DETAIL_CLOSE_ID, DEPENDENCY_DETAIL_SELECTOR,
    dependencies_part_id,
};
use crate::model::{
    DependencyAction, DependencyDeltaDetailView, DependencyDetailView, DependencyInventoryRowView,
    DependencyOriginView, StatusNote,
};
use crate::molecules::{dependency_entry, dependency_status_pills};
use crate::theme;

const DEPENDENCY_DELTA_SCOPE: &str = "delta";
const DEPENDENCY_PACKAGE_SCOPE: &str = "package";

fn origin_row(
    origin: &DependencyOriginView,
    on_action: &ActionHandler<DependencyAction>,
) -> AnyElement {
    let body = match origin {
        DependencyOriginView::Loading => div()
            .flex_1()
            .child(skeleton_line(theme::INSIGHTS_STAT_SKELETON_WIDTH))
            .into_any_element(),
        DependencyOriginView::Openable(line) => pressable(
            layout::flexible()
                .text_color(rgb(theme::palette().accent))
                .child(SharedString::from(line.clone())),
            DEPENDENCIES_ORIGIN_ID,
            action_press(on_action, DependencyAction::OpenOrigin),
        )
        .into_any_element(),
        DependencyOriginView::Unavailable(line) => {
            muted_text(line.clone()).flex_1().min_w_0().into_any_element()
        }
    };
    layout::inline(layout::NORMAL)
        .child(meta_text(copy::DEPENDENCY_ORIGIN_TITLE).flex_none())
        .child(body)
        .into_any_element()
}

fn sub_row(row: &DependencyInventoryRowView) -> Div {
    let palette = theme::palette();
    let relation = if row.direct { copy::COMMON_DIRECT } else { copy::COMMON_TRANSITIVE };
    layout::inline(layout::NORMAL)
        .flex_wrap()
        .mt_1()
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .text_color(rgb(palette.text_muted))
        .child(outline_chip(row.ecosystem, row.ecosystem_tone, ChipSize::Compact))
        .child(relation)
        .child(mono_text(SharedString::from(row.manifest.clone()), palette.text_muted))
}

fn close_button(on_action: &ActionHandler<DependencyAction>) -> impl IntoElement {
    icon_button(
        DEPENDENCY_DETAIL_CLOSE_ID,
        IconName::X,
        copy::DEPENDENCY_DETAIL_CLOSE,
        IconButtonKind::Compact,
        action_press(on_action, DependencyAction::CloseDetail),
    )
}

fn title(name: &str, version: Option<&str>) -> Div {
    let palette = theme::palette();
    layout::row(layout::NORMAL)
        .items_baseline()
        .min_w_0()
        .text_size(px(theme::sized(theme::DEPENDENCY_TITLE_TEXT_PX)))
        .font_weight(FontWeight::SEMIBOLD)
        .flex_wrap()
        .child(div().min_w_0().child(SharedString::from(name.to_owned())))
        .children(version.map(|version| {
            mono_text(SharedString::from(version.to_owned()), palette.text_muted)
                .font_weight(FontWeight::NORMAL)
        }))
}

fn pane_frame(scope: &str, name: &str, version: Option<&str>) -> Scrollable<Div> {
    let key = match version {
        Some(version) => format!("{scope}-{name}-{version}"),
        None => format!("{scope}-{name}"),
    };
    gpui_base::v_flex()
        .debug_selector(|| DEPENDENCY_DETAIL_SELECTOR.to_owned())
        .h_full()
        .pt(px(theme::SPACE_14_PX))
        .px(px(theme::SPACE_16_PX))
        .pb(px(theme::DEPENDENCY_DETAIL_PADDING_BOTTOM_PX))
        .scroll_y(dependencies_part_id(DEPENDENCY_DETAIL_SELECTOR, key))
}

pub fn dependency_delta_pane(
    view: &DependencyDeltaDetailView,
    host: PolicyHost<'_>,
    on_action: &ActionHandler<DependencyAction>,
) -> Scrollable<Div> {
    let heading = layout::inline(layout::NORMAL)
        .child(title(&view.name, view.version.as_deref()))
        .child(badge(view.kind.label(), view.kind.tone()))
        .child(div().ml_auto().child(close_button(on_action)));
    let frame = pane_frame(DEPENDENCY_DELTA_SCOPE, &view.name, view.version.as_deref())
        .child(heading)
        .children(view.blocks.iter().filter_map(|(title, entries)| lines(title, entries)));
    let Some(facts) = &view.facts else {
        return frame;
    };
    frame
        .children(advisory_section(facts, on_action))
        .children(lines(copy::DEPENDENCY_HELPS_TITLE.as_str(), &facts.help))
        .children(timeline_section(&facts.timeline))
        .children(changelog_section(copy::DEPENDENCY_DELTA_CHANGELOG_TITLE.as_str(), facts))
        .children(policy_section(facts, host, on_action))
}

pub fn dependency_detail_pane(
    view: &DependencyDetailView,
    host: Option<PolicyHost<'_>>,
    on_action: &ActionHandler<DependencyAction>,
) -> Scrollable<Div> {
    let version = view.row.as_ref().map(|row| row.version.as_str());
    let closable = host.is_none();
    let heading = layout::inline(layout::NORMAL)
        .child(title(&view.name, version))
        .when(closable, |heading| heading.child(div().ml_auto().child(close_button(on_action))));
    let pills = dependency_status_pills(
        view.status,
        view.row.as_ref().map_or(&StatusNote::None, |row| &row.status_note),
        view.row.as_ref().and_then(|row| row.update),
    )
    .flex_wrap()
    .mt(px(theme::SPACE_10_PX));
    let origin = view.origin.as_ref().map(|origin| origin_row(origin, on_action));
    let frame = pane_frame(DEPENDENCY_PACKAGE_SCOPE, &view.name, version)
        .child(heading)
        .children(view.row.as_ref().map(sub_row))
        .child(pills);
    match view.facts.as_ref().zip(host) {
        Some((facts, host)) => {
            frame.child(dependency_package_facts(facts, origin, host, on_action))
        }
        None => frame
            .children(origin)
            .children(view.rows.iter().map(dependency_entry))
            .children(comparison_section(&view.comparison))
            .children(lines(copy::DEPENDENCY_EVIDENCE_TITLE.as_str(), &view.evidence))
            .children(lines(copy::DEPENDENCY_CORPUS_TITLE.as_str(), &view.corpus)),
    }
}
