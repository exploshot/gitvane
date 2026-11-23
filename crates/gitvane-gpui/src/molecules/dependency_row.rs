use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, MouseButton, SharedString, Stateful, div, px, rgb};

use shared_types::PolicyKind;

use crate::atoms::{
    ActionHandler, BadgeTone, IconName, IconSize, action_click, badge, count_badge, hollow_dot,
    icon_sized, meta_text, mono_text, outline_chip, pressable, status_dot, tinted_badge,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_PART_GROUP, DEPENDENCIES_PART_HEADER, DEPENDENCIES_PART_MENU_COPY,
    DEPENDENCIES_PART_MENU_OPEN, DEPENDENCIES_PART_MENU_POLICY, dependencies_part_id,
    dependencies_row_id,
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

const INVENTORY_COLUMNS: [DependencyColumn; 10] = [
    DependencyColumn::Package,
    DependencyColumn::Ecosystem,
    DependencyColumn::Manifest,
    DependencyColumn::Current,
    DependencyColumn::Wanted,
    DependencyColumn::Latest,
    DependencyColumn::Age,
    DependencyColumn::Update,
    DependencyColumn::Advisories,
    DependencyColumn::Status,
];

const DELTA_COLUMNS: [DependencyColumn; 6] = [
    DependencyColumn::Package,
    DependencyColumn::Ecosystem,
    DependencyColumn::Manifest,
    DependencyColumn::Update,
    DependencyColumn::Current,
    DependencyColumn::Advisories,
];

fn inventory_spec(column: DependencyColumn) -> ColumnSpec {
    let (label, width) = match column {
        DependencyColumn::Package => (copy::DEPENDENCY_COLUMN_PACKAGE, None),
        DependencyColumn::Ecosystem => {
            (copy::DEPENDENCY_COLUMN_ECOSYSTEM, Some(theme::DEPENDENCY_COLUMN_ECOSYSTEM_PX))
        }
        DependencyColumn::Manifest => {
            (copy::DEPENDENCY_COLUMN_MANIFEST, Some(theme::DEPENDENCY_COLUMN_MANIFEST_PX))
        }
        DependencyColumn::Current => {
            (copy::DEPENDENCY_COLUMN_CURRENT, Some(theme::DEPENDENCY_COLUMN_VERSION_PX))
        }
        DependencyColumn::Wanted => {
            (copy::DEPENDENCY_COLUMN_WANTED, Some(theme::DEPENDENCY_COLUMN_VERSION_PX))
        }
        DependencyColumn::Latest => {
            (copy::DEPENDENCY_COLUMN_LATEST, Some(theme::DEPENDENCY_COLUMN_VERSION_PX))
        }
        DependencyColumn::Age => {
            (copy::DEPENDENCY_COLUMN_AGE, Some(theme::DEPENDENCY_COLUMN_AGE_PX))
        }
        DependencyColumn::Update => {
            (copy::DEPENDENCY_COLUMN_UPDATE, Some(theme::DEPENDENCY_COLUMN_UPDATE_PX))
        }
        DependencyColumn::Advisories => {
            (copy::DEPENDENCY_COLUMN_ADVISORIES, Some(theme::DEPENDENCY_COLUMN_ADVISORIES_PX))
        }
        DependencyColumn::Status => {
            (copy::DEPENDENCY_COLUMN_STATUS, Some(theme::DEPENDENCY_COLUMN_STATUS_PX))
        }
    };
    ColumnSpec { column, label, width }
}

fn delta_spec(column: DependencyColumn) -> ColumnSpec {
    let spec = inventory_spec(column);
    match column {
        DependencyColumn::Update => ColumnSpec { label: copy::DEPENDENCY_COLUMN_CHANGE, ..spec },
        DependencyColumn::Current => ColumnSpec {
            label: copy::DEPENDENCY_COLUMN_VERSIONS,
            width: Some(theme::DEPENDENCY_COLUMN_VERSIONS_PX),
            ..spec
        },
        _ => spec,
    }
}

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
    mono_text(label, color)
}

fn ecosystem_tone(ecosystem: &str) -> BadgeTone {
    if ecosystem == copy::DEPENDENCY_ECOSYSTEM_NPM { BadgeTone::Teal } else { BadgeTone::Warning }
}

fn severity_tone(band: SeverityBand) -> Option<(&'static str, BadgeTone)> {
    match band {
        SeverityBand::None => None,
        SeverityBand::Low => Some((copy::DEPENDENCY_SEVERITY_LOW, BadgeTone::Info)),
        SeverityBand::Medium => Some((copy::DEPENDENCY_SEVERITY_MEDIUM, BadgeTone::Warning)),
        SeverityBand::High => Some((copy::DEPENDENCY_SEVERITY_HIGH, BadgeTone::Danger)),
        SeverityBand::Critical => Some((copy::DEPENDENCY_SEVERITY_CRITICAL, BadgeTone::Pink)),
    }
}

fn advisory_cell(frame: Div, row: &DependencyInventoryRowView) -> Div {
    let palette = theme::palette();
    let severity = row.severity.and_then(severity_tone).filter(|_| row.advisories > 0);
    match severity {
        Some((label, tone)) => {
            frame.child(tinted_badge(copy::dependency_severity_count(label, row.advisories), tone))
        }
        None if row.advisories > 0 => frame.child(count_badge(row.advisories.to_string())),
        None => frame.child(mono_text(row.advisories.to_string(), palette.text_faint)),
    }
}

fn carries_days_left(tone: BadgeTone) -> bool {
    matches!(tone, BadgeTone::Teal | BadgeTone::Info)
}

fn status_cell(frame: Div, row: &DependencyInventoryRowView) -> Div {
    let status = row.status;
    let meta = row.status_meta.as_deref();
    let frame = frame.flex().items_center().gap_2();
    if status.tone == BadgeTone::Neutral {
        return frame.child(meta_text(status.text));
    }
    let inline = meta.filter(|_| carries_days_left(status.tone));
    let label = match inline {
        Some(days) => copy::dependency_status_with_days(status.text, days),
        None => status.text.to_owned(),
    };
    let tag = meta.filter(|_| inline.is_none());
    let tag_tone = match status.tone {
        BadgeTone::Danger | BadgeTone::Warning => BadgeTone::Warning,
        _ => BadgeTone::Neutral,
    };
    frame
        .child(tinted_badge(label, status.tone))
        .children(tag.map(|tag| outline_chip(SharedString::from(tag.to_owned()), tag_tone)))
}

fn cell(spec: &ColumnSpec, row: &DependencyInventoryRowView) -> Div {
    let palette = theme::palette();
    let frame = column_frame(spec);
    match spec.column {
        DependencyColumn::Package => {
            let dot =
                if row.direct { status_dot(palette.blue) } else { hollow_dot(palette.text_faint) };
            frame
                .flex()
                .items_center()
                .gap_2()
                .child(dot.flex_none())
                .child(div().min_w_0().truncate().child(SharedString::from(row.name.clone())))
        }
        DependencyColumn::Ecosystem => {
            frame.child(div().child(outline_chip(row.ecosystem, ecosystem_tone(row.ecosystem))))
        }
        DependencyColumn::Manifest => {
            frame.child(mono_text(SharedString::from(row.manifest.clone()), palette.text_muted))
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
            |(label, tone)| div().child(tinted_badge(label, tone)),
        )),
        DependencyColumn::Advisories => advisory_cell(frame.flex().items_center(), row),
        DependencyColumn::Status => status_cell(frame, row),
    }
}

fn row_menu(
    row: &DependencyInventoryRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> AnyElement {
    let key = row.key;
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
}

pub fn dependency_inventory_row(
    row: &DependencyInventoryRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let key = row.key;
    let context = Rc::clone(on_action);
    let body = row_frame()
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            context(DependencyAction::OpenRowMenu(key), cx)
        })
        .children(INVENTORY_COLUMNS.map(|column| cell(&inventory_spec(column), row)));
    let pressed = pressable(
        body,
        dependencies_row_id(key),
        true,
        action_click(on_action, DependencyAction::SelectRow(key)),
    );
    let dismiss = Rc::clone(on_action);
    dropdown_host(
        graph_row_states(pressed, row.selected, false, false, false),
        row.menu_open.then(|| row_menu(row, on_action)),
        theme::MENU_WIDTH_PX,
        DropdownAlign::End,
        move |_, _, cx| dismiss(DependencyAction::CloseRowMenu, cx),
    )
}

pub fn dependency_table_header(
    sort: DependencySort,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let palette = theme::palette();
    row_frame().border_b_1().border_color(rgb(palette.border)).children(
        INVENTORY_COLUMNS.map(inventory_spec).map(|spec| {
            let marker = (sort.column == spec.column).then(|| {
                let name = if sort.ascending { IconName::ChevronUp } else { IconName::ChevronDown };
                icon_sized(name, IconSize::Chip, palette.text_muted)
            });
            let cell = column_frame(&spec)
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
        }),
    )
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
    let body =
        row_frame().children(DELTA_COLUMNS.map(|column| delta_cell(&delta_spec(column), row)));
    let pressed = pressable(
        body,
        dependencies_row_id(row.key),
        true,
        action_click(on_action, DependencyAction::SelectRow(row.key)),
    );
    graph_row_states(pressed, row.selected, false, false, false)
}

pub fn dependency_delta_header() -> Div {
    row_frame().border_b_1().border_color(rgb(theme::palette().border)).children(
        DELTA_COLUMNS.map(delta_spec).map(|spec| column_frame(&spec).child(meta_text(spec.label))),
    )
}
