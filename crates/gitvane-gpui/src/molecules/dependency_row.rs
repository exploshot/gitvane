use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, MouseButton, SharedString, Stateful, div, px, rgb};

use shared_types::PolicyKind;

use crate::atoms::{
    ActionHandler, BadgeTone, IconButtonKind, IconName, IconSize, action_click, badge, count_badge,
    icon_button, icon_sized, meta_text, pressable, status_dot,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_PART_GROUP, DEPENDENCIES_PART_HEADER, DEPENDENCIES_PART_MENU,
    DEPENDENCIES_PART_MENU_COPY, DEPENDENCIES_PART_MENU_OPEN, DEPENDENCIES_PART_MENU_POLICY,
    dependencies_part_id, dependencies_row_id,
};
use crate::model::{
    DependencyAction, DependencyColumn, DependencyDeltaRowView, DependencyGroupView,
    DependencyInventoryRowView, DependencySort, POLICY_KINDS, SeverityBand,
};
use crate::molecules::{
    DropdownAlign, dropdown_host, fixed_column, graph_row_states, menu_row, name_column,
};
use crate::theme;

struct ColumnSpec {
    column: DependencyColumn,
    label: &'static str,
    width: Option<f32>,
}

const COLUMNS: [ColumnSpec; 10] = [
    ColumnSpec {
        column: DependencyColumn::Package,
        label: copy::DEPENDENCY_COLUMN_PACKAGE,
        width: None,
    },
    ColumnSpec {
        column: DependencyColumn::Ecosystem,
        label: copy::DEPENDENCY_COLUMN_ECOSYSTEM,
        width: Some(theme::DEPENDENCY_COLUMN_ECOSYSTEM_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Manifest,
        label: copy::DEPENDENCY_COLUMN_MANIFEST,
        width: Some(theme::DEPENDENCY_COLUMN_MANIFEST_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Current,
        label: copy::DEPENDENCY_COLUMN_CURRENT,
        width: Some(theme::DEPENDENCY_COLUMN_VERSION_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Wanted,
        label: copy::DEPENDENCY_COLUMN_WANTED,
        width: Some(theme::DEPENDENCY_COLUMN_VERSION_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Latest,
        label: copy::DEPENDENCY_COLUMN_LATEST,
        width: Some(theme::DEPENDENCY_COLUMN_VERSION_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Age,
        label: copy::DEPENDENCY_COLUMN_AGE,
        width: Some(theme::DEPENDENCY_COLUMN_AGE_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Update,
        label: copy::DEPENDENCY_COLUMN_UPDATE,
        width: Some(theme::DEPENDENCY_COLUMN_UPDATE_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Advisories,
        label: copy::DEPENDENCY_COLUMN_ADVISORIES,
        width: Some(theme::DEPENDENCY_COLUMN_ADVISORIES_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Status,
        label: copy::DEPENDENCY_COLUMN_STATUS,
        width: Some(theme::DEPENDENCY_COLUMN_STATUS_PX),
    },
];

fn column_frame(spec: &ColumnSpec) -> Div {
    match spec.width {
        Some(width) => fixed_column(width),
        None => name_column(),
    }
    .min_w_0()
    .truncate()
}

fn row_frame() -> Div {
    div()
        .h(px(theme::DEPENDENCY_ROW_HEIGHT_PX))
        .w_full()
        .px(px(theme::PANEL_PADDING_X_PX))
        .flex()
        .items_center()
        .gap_2()
}

fn version_text(text: Option<&str>, color: u32) -> Div {
    let label = text.map_or_else(
        || SharedString::from(copy::DEPENDENCY_CELL_EMPTY),
        |text| SharedString::from(text.to_owned()),
    );
    div().text_xs().text_color(rgb(color)).child(label)
}

fn severity_badge(band: SeverityBand) -> Option<Div> {
    let (label, tone) = match band {
        SeverityBand::None => return None,
        SeverityBand::Low => (copy::DEPENDENCY_SEVERITY_LOW, BadgeTone::Neutral),
        SeverityBand::Medium => (copy::DEPENDENCY_SEVERITY_MEDIUM, BadgeTone::Warning),
        SeverityBand::High => (copy::DEPENDENCY_SEVERITY_HIGH, BadgeTone::Danger),
        SeverityBand::Critical => (copy::DEPENDENCY_SEVERITY_CRITICAL, BadgeTone::Danger),
    };
    Some(div().child(badge(label, tone)))
}

fn cell(spec: &ColumnSpec, row: &DependencyInventoryRowView) -> Div {
    let palette = theme::palette();
    let frame = column_frame(spec);
    match spec.column {
        DependencyColumn::Package => {
            let dot = if row.direct { palette.accent } else { palette.text_faint };
            frame
                .flex()
                .items_center()
                .gap_2()
                .child(status_dot(dot))
                .child(div().min_w_0().truncate().child(SharedString::from(row.name.clone())))
                .children(row.via.iter().map(|via| meta_text(SharedString::from(via.clone()))))
        }
        DependencyColumn::Ecosystem => frame.child(meta_text(row.ecosystem)),
        DependencyColumn::Manifest => {
            frame.child(meta_text(SharedString::from(row.manifest.clone())))
        }
        DependencyColumn::Current => {
            frame.child(version_text(Some(&row.version), palette.text_secondary))
        }
        DependencyColumn::Wanted => {
            let color = match row.wanted.as_deref() {
                Some(wanted) if wanted != row.version => palette.text_secondary,
                _ => palette.text_faint,
            };
            frame.child(version_text(row.wanted.as_deref(), color))
        }
        DependencyColumn::Latest => {
            let color = if row.update.is_some() { palette.warning } else { palette.text_secondary };
            frame.child(version_text(row.latest.as_deref(), color))
        }
        DependencyColumn::Age => frame.child(version_text(
            row.age_days.map(copy::dependency_age).as_deref(),
            palette.text_secondary,
        )),
        DependencyColumn::Update => frame.child(row.update.map_or_else(
            || div().child(meta_text(copy::DEPENDENCY_CELL_EMPTY)),
            |(label, tone)| div().child(badge(label, tone)),
        )),
        DependencyColumn::Advisories => frame
            .flex()
            .items_center()
            .gap_1()
            .child(count_badge(row.advisories.to_string()))
            .children(row.severity.and_then(severity_badge)),
        DependencyColumn::Status => frame
            .flex()
            .items_center()
            .gap_2()
            .child(badge(row.status.text, row.status.tone))
            .children(
                row.status_meta.iter().map(|meta| meta_text(SharedString::from(meta.clone()))),
            ),
    }
}

fn menu_control(
    row: &DependencyInventoryRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> AnyElement {
    let key = row.key;
    let toggle = Rc::clone(on_action);
    let open = row.menu_open;
    let trigger = icon_button(
        dependencies_part_id(DEPENDENCIES_PART_MENU, key),
        IconName::Ellipsis,
        copy::DEPENDENCY_ROW_MENU_LABEL,
        IconButtonKind::Compact { enabled: true },
        move |_, _, cx| {
            cx.stop_propagation();
            let action = if open {
                DependencyAction::CloseRowMenu
            } else {
                DependencyAction::OpenRowMenu(key)
            };
            toggle(action, cx)
        },
    );
    let panel = open.then(|| {
        div()
            .flex()
            .flex_col()
            .child(menu_row(
                dependencies_part_id(DEPENDENCIES_PART_MENU_OPEN, key),
                copy::DEPENDENCY_ROW_MENU_OPEN,
                true,
                false,
                action_click(on_action, DependencyAction::SelectRow(key)),
            ))
            .child(menu_row(
                dependencies_part_id(DEPENDENCIES_PART_MENU_COPY, key),
                copy::DEPENDENCY_ROW_MENU_COPY_URL,
                true,
                false,
                action_click(on_action, DependencyAction::CopyPackageUrl(key)),
            ))
            .children(POLICY_KINDS.into_iter().map(|kind| {
                menu_row(
                    dependencies_part_id(DEPENDENCIES_PART_MENU_POLICY, format!("{key}-{kind:?}")),
                    copy::dependency_policy_kind_label(kind),
                    kind != PolicyKind::Stay || row.stay_allowed,
                    false,
                    action_click(on_action, DependencyAction::RowPolicy(key, kind)),
                )
            }))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    dropdown_host(trigger, panel, theme::MENU_WIDTH_PX, DropdownAlign::End, move |_, _, cx| {
        dismiss(DependencyAction::CloseRowMenu, cx)
    })
    .into_any_element()
}

pub fn dependency_inventory_row(
    row: &DependencyInventoryRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let key = row.key;
    let context = Rc::clone(on_action);
    let body = row_frame()
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            context(DependencyAction::OpenRowMenu(key), cx)
        })
        .children(COLUMNS.iter().map(|spec| cell(spec, row)))
        .child(
            div()
                .w(px(theme::DEPENDENCY_COLUMN_ACTION_PX))
                .flex_none()
                .child(menu_control(row, on_action)),
        );
    let pressed = pressable(
        body,
        dependencies_row_id(key),
        true,
        action_click(on_action, DependencyAction::SelectRow(key)),
    );
    graph_row_states(pressed, row.selected, false, false, false)
}

pub fn dependency_table_header(
    sort: DependencySort,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let palette = theme::palette();
    row_frame()
        .border_b_1()
        .border_color(rgb(palette.border))
        .children(COLUMNS.iter().map(|spec| {
            let marker = (sort.column == spec.column).then(|| {
                let name = if sort.ascending { IconName::ChevronUp } else { IconName::ChevronDown };
                icon_sized(name, IconSize::Chip, palette.text_muted)
            });
            let cell = column_frame(spec)
                .flex()
                .items_center()
                .gap_1()
                .child(meta_text(spec.label))
                .children(marker);
            pressable(
                cell,
                dependencies_part_id(DEPENDENCIES_PART_HEADER, spec.column as usize),
                true,
                action_click(on_action, DependencyAction::SortBy(spec.column)),
            )
        }))
        .child(div().w(px(theme::DEPENDENCY_COLUMN_ACTION_PX)).flex_none())
}

pub fn dependency_group_row(
    group: &DependencyGroupView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let palette = theme::palette();
    let chevron = if group.collapsed { IconName::ChevronRight } else { IconName::ChevronDown };
    let body = row_frame()
        .bg(rgb(palette.wash_hover))
        .child(icon_sized(chevron, IconSize::Chip, palette.text_muted))
        .child(meta_text(SharedString::from(copy::dependency_group_label(
            group.label,
            group.count,
        ))));
    pressable(
        body,
        dependencies_part_id(DEPENDENCIES_PART_GROUP, group.group as usize),
        true,
        action_click(on_action, DependencyAction::ToggleGroup(group.group)),
    )
}

const DELTA_COLUMNS: [ColumnSpec; 6] = [
    ColumnSpec {
        column: DependencyColumn::Package,
        label: copy::DEPENDENCY_COLUMN_PACKAGE,
        width: None,
    },
    ColumnSpec {
        column: DependencyColumn::Ecosystem,
        label: copy::DEPENDENCY_COLUMN_ECOSYSTEM,
        width: Some(theme::DEPENDENCY_COLUMN_ECOSYSTEM_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Manifest,
        label: copy::DEPENDENCY_COLUMN_MANIFEST,
        width: Some(theme::DEPENDENCY_COLUMN_MANIFEST_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Update,
        label: copy::DEPENDENCY_COLUMN_CHANGE,
        width: Some(theme::DEPENDENCY_COLUMN_UPDATE_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Current,
        label: copy::DEPENDENCY_COLUMN_VERSIONS,
        width: Some(theme::DEPENDENCY_COLUMN_VERSIONS_PX),
    },
    ColumnSpec {
        column: DependencyColumn::Advisories,
        label: copy::DEPENDENCY_COLUMN_ADVISORIES,
        width: Some(theme::DEPENDENCY_COLUMN_ADVISORIES_PX),
    },
];

pub fn advisory_chips(introduced: Vec<String>, fixed: Vec<String>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .children(
            introduced
                .into_iter()
                .map(|label| badge(copy::dependency_introduced_chip(label), BadgeTone::Danger)),
        )
        .children(
            fixed
                .into_iter()
                .map(|label| badge(copy::dependency_fixed_chip(label), BadgeTone::Success)),
        )
}

fn delta_cell(spec: &ColumnSpec, row: &DependencyDeltaRowView) -> Div {
    let palette = theme::palette();
    let frame = column_frame(spec);
    match spec.column {
        DependencyColumn::Package => {
            frame.child(div().min_w_0().truncate().child(SharedString::from(row.name.clone())))
        }
        DependencyColumn::Ecosystem => frame.child(meta_text(row.ecosystem)),
        DependencyColumn::Manifest => {
            frame.child(meta_text(SharedString::from(row.manifest.clone())))
        }
        DependencyColumn::Current => frame.child(version_text(
            Some(&copy::dependency_version_span(row.from.as_deref(), row.to.as_deref())),
            palette.text_secondary,
        )),
        DependencyColumn::Update => {
            frame.child(div().child(badge(row.kind.label(), row.kind.tone())))
        }
        _ => frame.child(advisory_chips(row.introduced.clone(), row.fixed.clone())),
    }
}

pub fn dependency_delta_row(
    row: &DependencyDeltaRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let body = row_frame().children(DELTA_COLUMNS.iter().map(|spec| delta_cell(spec, row)));
    let pressed = pressable(
        body,
        dependencies_row_id(row.key),
        true,
        action_click(on_action, DependencyAction::SelectRow(row.key)),
    );
    graph_row_states(pressed, row.selected, false, false, false)
}

pub fn dependency_delta_header() -> Div {
    row_frame()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .children(DELTA_COLUMNS.iter().map(|spec| column_frame(spec).child(meta_text(spec.label))))
}
