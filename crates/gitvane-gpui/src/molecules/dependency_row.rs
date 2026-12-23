use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FontWeight, MouseButton, SharedString, Stateful, div, px, rgb};

use shared_types::PolicyKind;

use crate::atoms::{
    ActionHandler, BadgeTone, ChipSize, IconButtonKind, IconName, IconSize, action_click, badge,
    count_badge, hover_reveal, icon_button, icon_sized, meta_text, mono_text, outline_chip, press,
    press_if, pressable, ring_dot,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_PART_GROUP, DEPENDENCIES_PART_HEADER, DEPENDENCIES_PART_MENU,
    DEPENDENCIES_PART_MENU_COPY, DEPENDENCIES_PART_MENU_OPEN, DEPENDENCIES_PART_MENU_POLICY,
    dependencies_part_id, dependencies_row_id,
};
use crate::model::{
    DependencyAction, DependencyColumn, DependencyDeltaRowView, DependencyGroupView,
    DependencyInventoryRowView, DependencySort, POLICY_KINDS, StatusNote,
};
use crate::molecules::{
    DropdownAlign, dependency_status_pills, dropdown_host, fixed_column, graph_row_states,
    menu_row, name_column, severity_badge, update_badge,
};
use crate::theme;
use gpui_base::v_flex;

const ROW_GROUP: &str = "dependency-row";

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
    DependencyColumn::Update,
    DependencyColumn::Age,
    DependencyColumn::Advisories,
    DependencyColumn::Status,
];

const DELTA_COLUMNS: [DependencyColumn; 7] = [
    DependencyColumn::Package,
    DependencyColumn::Ecosystem,
    DependencyColumn::Manifest,
    DependencyColumn::Update,
    DependencyColumn::Current,
    DependencyColumn::Advisories,
    DependencyColumn::Status,
];

fn inventory_spec(column: DependencyColumn) -> ColumnSpec {
    let label = match column {
        DependencyColumn::Package => copy::DEPENDENCY_COLUMN_PACKAGE,
        DependencyColumn::Ecosystem => copy::DEPENDENCY_COLUMN_ECOSYSTEM,
        DependencyColumn::Manifest => copy::DEPENDENCY_COLUMN_MANIFEST,
        DependencyColumn::Current => copy::DEPENDENCY_COLUMN_CURRENT,
        DependencyColumn::Wanted => copy::DEPENDENCY_COLUMN_WANTED,
        DependencyColumn::Latest => copy::DEPENDENCY_COLUMN_LATEST,
        DependencyColumn::Age => copy::DEPENDENCY_COLUMN_AGE,
        DependencyColumn::Update => copy::DEPENDENCY_COLUMN_UPDATE,
        DependencyColumn::Advisories => copy::DEPENDENCY_COLUMN_ADVISORIES,
        DependencyColumn::Status => copy::DEPENDENCY_COLUMN_STATUS,
    };
    let width = match column {
        DependencyColumn::Package => None,
        DependencyColumn::Ecosystem => Some(theme::DEPENDENCY_COLUMN_ECOSYSTEM_PX),
        DependencyColumn::Manifest => Some(theme::DEPENDENCY_COLUMN_MANIFEST_PX),
        DependencyColumn::Current | DependencyColumn::Wanted | DependencyColumn::Latest => {
            Some(theme::DEPENDENCY_COLUMN_VERSION_PX)
        }
        DependencyColumn::Age => Some(theme::DEPENDENCY_COLUMN_AGE_PX),
        DependencyColumn::Update => Some(theme::DEPENDENCY_COLUMN_UPDATE_PX),
        DependencyColumn::Advisories => Some(theme::DEPENDENCY_COLUMN_ADVISORIES_PX),
        DependencyColumn::Status => Some(theme::DEPENDENCY_COLUMN_STATUS_PX),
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
    match (spec.column, spec.width) {
        (DependencyColumn::Manifest | DependencyColumn::Status, Some(width)) => {
            fixed_column(width).flex_shrink_1().min_w_0()
        }
        (_, Some(width)) => fixed_column(width),
        (_, None) => name_column(),
    }
    .truncate()
}

fn row_frame() -> Div {
    div()
        .h(px(theme::ROW_H_PX))
        .w_full()
        .px(px(theme::SPACE_12_PX))
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(theme::TYPE_ROW_SECONDARY_PX))
}

fn empty_cell() -> Div {
    div().text_color(rgb(theme::palette().text_faint)).child(copy::DEPENDENCY_CELL_EMPTY)
}

fn version_text(text: Option<&str>, color: u32) -> Div {
    match text {
        Some(text) => mono_text(SharedString::from(text.to_owned()), color)
            .text_size(px(theme::TEXT_DETAIL_PX))
            .font_features(theme::tabular_figures()),
        None => empty_cell(),
    }
}

fn advisory_cell(frame: Div, row: &DependencyInventoryRowView) -> Div {
    let palette = theme::palette();
    let severity =
        severity_badge(row.severity, Some(row.advisories)).filter(|_| row.advisories > 0);
    match severity {
        None if row.advisories_unchecked => frame.child(empty_cell()),
        Some(pill) => frame.child(pill),
        None if row.advisories > 0 => frame.child(count_badge(row.advisories.to_string())),
        None => frame.child(mono_text(row.advisories.to_string(), palette.text_faint)),
    }
}

fn cell(spec: &ColumnSpec, row: &DependencyInventoryRowView) -> Div {
    let palette = theme::palette();
    let frame = column_frame(spec);
    match spec.column {
        DependencyColumn::Package => {
            let dot = if row.direct {
                ring_dot(palette.blue, true)
            } else {
                ring_dot(palette.text_faint, false)
            };
            frame
                .flex()
                .items_center()
                .gap_2()
                .child(dot)
                .child(div().min_w_0().truncate().child(SharedString::from(row.name.clone())))
        }
        DependencyColumn::Ecosystem => frame.child(div().flex().child(outline_chip(
            row.ecosystem,
            row.ecosystem_tone,
            ChipSize::Compact,
        ))),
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
        DependencyColumn::Update => frame.child(row.update.map_or_else(empty_cell, |update| {
            div().flex().child(update_badge(update.0, update.1, update.2))
        })),
        DependencyColumn::Advisories => advisory_cell(frame.flex().items_center(), row),
        DependencyColumn::Status if row.status_unreported => {
            frame.child(div().text_color(rgb(palette.text_faint)).child(row.status.label))
        }
        DependencyColumn::Status => {
            frame.child(dependency_status_pills(row.status, &row.status_note, None))
        }
    }
}

fn row_menu(
    row: &DependencyInventoryRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> AnyElement {
    let key = row.key;
    v_flex()
        .child(menu_row(
            dependencies_part_id(DEPENDENCIES_PART_MENU_OPEN, key),
            copy::DEPENDENCY_ROW_MENU_OPEN,
            false,
            press(action_click(on_action, DependencyAction::SelectRow(key))),
        ))
        .child(menu_row(
            dependencies_part_id(DEPENDENCIES_PART_MENU_COPY, key),
            copy::DEPENDENCY_ROW_MENU_COPY_URL,
            false,
            press(action_click(on_action, DependencyAction::CopyPackageUrl(key))),
        ))
        .children(POLICY_KINDS.into_iter().map(|kind| {
            menu_row(
                dependencies_part_id(DEPENDENCIES_PART_MENU_POLICY, format!("{key}-{kind:?}")),
                copy::dependency_policy_kind_label(kind),
                false,
                press_if(
                    kind != PolicyKind::Stay || row.stay_allowed,
                    action_click(on_action, DependencyAction::RowPolicy(key, kind)),
                ),
            )
        }))
        .into_any_element()
}

fn menu_trigger(
    row: &DependencyInventoryRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let key = row.key;
    let open = row.menu_open;
    let toggle = Rc::clone(on_action);
    let trigger = div().absolute().top_0().bottom_0().right(px(theme::SPACE_12_PX));
    hover_reveal(trigger.flex().items_center(), ROW_GROUP, row.selected || open).child(icon_button(
        dependencies_part_id(DEPENDENCIES_PART_MENU, key),
        IconName::Ellipsis,
        copy::DEPENDENCY_ROW_MENU_LABEL,
        IconButtonKind::Compact,
        press(move |_, _, cx| {
            cx.stop_propagation();
            let action = if open {
                DependencyAction::CloseRowMenu
            } else {
                DependencyAction::OpenRowMenu(key)
            };
            toggle(action, cx)
        }),
    ))
}

pub fn dependency_inventory_row(
    row: &DependencyInventoryRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let key = row.key;
    let context = Rc::clone(on_action);
    let body = row_frame()
        .relative()
        .group(ROW_GROUP)
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            context(DependencyAction::OpenRowMenu(key), cx)
        })
        .children(INVENTORY_COLUMNS.map(|column| cell(&inventory_spec(column), row)))
        .child(menu_trigger(row, on_action));
    let pressed = pressable(
        body,
        dependencies_row_id(key),
        press(action_click(on_action, DependencyAction::SelectRow(key))),
    );
    let dismiss = Rc::clone(on_action);
    dropdown_host(
        dependencies_row_id(key),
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
                icon_sized(name, IconSize::Chip, palette.text_faint)
            });
            let cell = column_frame(&spec)
                .flex()
                .items_center()
                .gap_1()
                .text_size(px(theme::TYPE_CAPTION_PX))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(palette.text_faint))
                .child(spec.label)
                .children(marker);
            pressable(
                cell,
                dependencies_part_id(DEPENDENCIES_PART_HEADER, spec.column as usize),
                press(action_click(on_action, DependencyAction::SortBy(spec.column))),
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
        .bg(rgb(palette.surface_sunken))
        .border_b_1()
        .border_color(palette.row_divider.rgba())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(palette.text))
        .child(icon_sized(chevron, IconSize::Chip, palette.text_faint))
        .child(group.label)
        .child(
            div()
                .font_weight(FontWeight::NORMAL)
                .text_color(rgb(palette.text_faint))
                .child(SharedString::from(group.count.to_string())),
        );
    pressable(
        body,
        dependencies_part_id(DEPENDENCIES_PART_GROUP, group.group as usize),
        press(action_click(on_action, DependencyAction::ToggleGroup(group.group))),
    )
}

pub fn advisory_chips(introduced: Vec<String>, fixed: Vec<String>) -> Div {
    layout::inline(layout::COMPACT)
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
        DependencyColumn::Ecosystem => frame.child(div().flex().child(outline_chip(
            row.ecosystem,
            row.ecosystem_tone,
            ChipSize::Compact,
        ))),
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
        DependencyColumn::Status => {
            match row.status {
                Some(cell) if !cell.unreported => {
                    frame.child(dependency_status_pills(cell.status, &StatusNote::None, None))
                }
                other => frame.child(div().text_color(rgb(palette.text_faint)).child(
                    other.map_or(copy::DEPENDENCY_FACET_UNASSESSED, |cell| cell.status.label),
                )),
            }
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
        press(action_click(on_action, DependencyAction::SelectRow(row.key))),
    );
    graph_row_states(pressed, row.selected, false, false, false)
}

pub fn dependency_delta_header() -> Div {
    row_frame().border_b_1().border_color(rgb(theme::palette().border)).children(
        DELTA_COLUMNS.map(delta_spec).map(|spec| column_frame(&spec).child(meta_text(spec.label))),
    )
}
