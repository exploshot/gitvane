use crate::molecules::content_layout as layout;
use crate::symbols;
use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{
    AnyElement, Div, ElementId, FontWeight, MouseButton, Role, SharedString, Stateful, div, px,
    relative, rgb,
};

use shared_types::{Ecosystem, PolicyKind};

use crate::atoms::{
    ActionHandler, BadgeTone, ChipSize, IconButtonKind, IconName, IconSize, action_press,
    action_press_if, badge, control, hover_reveal, icon_button, icon_sized, meta_text, mono_text,
    muted_text, named, outline_chip, press, pressable, ring_dot,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_PART_GROUP, DEPENDENCIES_PART_HEADER, DEPENDENCIES_PART_MENU,
    DEPENDENCIES_PART_MENU_COPY, DEPENDENCIES_PART_MENU_OPEN, DEPENDENCIES_PART_MENU_POLICY,
    DEPENDENCIES_PART_PLACES, DEPENDENCIES_PART_REVEAL, DEPENDENCY_STATUS_COLUMN_SELECTOR,
    DEPENDENCY_SURFACE_ROW, dependencies_part_id, dependencies_row_id,
};
use crate::model::{
    DependencyAction, DependencyColumn, DependencyDeltaRowView, DependencyGroupView,
    DependencyInventoryRowView, DependencySort, DependencyStatus, PackageId, StatusNote,
    TreeRowView, ecosystem_tag,
};
use crate::molecules::{
    DropdownAlign, dependency_status_icon, dependency_status_pills, dropdown_host, fixed_column,
    graph_row_states, menu_row, name_column, severity_badge, update_badge,
};
use crate::theme;
use gpui_base::v_flex;

const INVENTORY_FOLD: &str = "inventory-fold";
const INVENTORY_ROW: &str = "inventory-row";
const INVENTORY_MENU: &str = "inventory-menu";
const ROW_GROUP: &str = "dependency-row";

struct ColumnSpec {
    column: DependencyColumn,
    label: Caption,
    width: Option<f32>,
}

const INVENTORY_COLUMNS: [DependencyColumn; 9] = [
    DependencyColumn::Package,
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
    ColumnSpec { column, label: label.into(), width }
}

fn needs_online(column: DependencyColumn) -> bool {
    matches!(
        column,
        DependencyColumn::Wanted
            | DependencyColumn::Latest
            | DependencyColumn::Update
            | DependencyColumn::Age
    )
}

fn inventory_specs(versions: bool) -> impl Iterator<Item = ColumnSpec> {
    INVENTORY_COLUMNS.into_iter().filter(move |&column| versions || !needs_online(column)).map(
        |column| match column {
            DependencyColumn::Advisories => {
                ColumnSpec { label: copy::DEPENDENCY_COLUMN_FIXED.into(), ..inventory_spec(column) }
            }
            _ => inventory_spec(column),
        },
    )
}

fn delta_spec(column: DependencyColumn) -> ColumnSpec {
    let spec = inventory_spec(column);
    match column {
        DependencyColumn::Update => {
            ColumnSpec { label: copy::DEPENDENCY_COLUMN_CHANGE.into(), ..spec }
        }
        DependencyColumn::Current => ColumnSpec {
            label: copy::DEPENDENCY_COLUMN_VERSIONS.into(),
            width: Some(theme::DEPENDENCY_COLUMN_VERSIONS_PX),
            ..spec
        },
        _ => spec,
    }
}

fn column_frame(spec: &ColumnSpec) -> Div {
    match (spec.column, spec.width) {
        (DependencyColumn::Manifest, Some(width)) => fixed_column(width).flex_shrink_1().min_w_0(),
        (_, Some(width)) => fixed_column(width),
        (_, None) => name_column(),
    }
    .min_w_0()
}

fn row_frame() -> Div {
    layout::inline(layout::NORMAL)
        .min_h(px(theme::sized(theme::ROW_H_PX)))
        .py(px(theme::SPACE_4_PX))
        .w_full()
        .px(px(theme::SPACE_12_PX))
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
}

fn empty_cell() -> Div {
    div().text_color(rgb(theme::palette().text_faint)).child(symbols::DEPENDENCY_CELL_EMPTY)
}

fn version_text(text: Option<&str>, color: u32) -> Div {
    match text {
        Some(text) => mono_text(SharedString::from(text.to_owned()), color)
            .text_size(px(theme::sized(theme::TEXT_DETAIL_PX)))
            .font_features(theme::tabular_figures()),
        None => empty_cell(),
    }
}

fn status_mark(key: impl std::fmt::Display, status: DependencyStatus, note: &StatusNote) -> Div {
    if status.is_fine() {
        let key = key.to_string();
        div().child(dependency_status_icon(DEPENDENCY_SURFACE_ROW, &key, status))
    } else {
        dependency_status_pills(status, note, None)
    }
}

fn row_mark(row: &DependencyInventoryRowView) -> Div {
    match severity_badge(row.severity, None).filter(|_| row.status_note == StatusNote::None) {
        Some(pill) => div().flex().child(pill),
        None => status_mark(row.key, row.status, &row.status_note),
    }
}

fn fixed_cell(frame: Div, row: &DependencyInventoryRowView) -> Div {
    frame.children(row.fixed_from.clone().map(|version| {
        div().flex().child(badge(copy::dependency_fixed_from(version), BadgeTone::Success))
    }))
}

fn package_cell(frame: Div, row: &DependencyInventoryRowView) -> Div {
    let palette = theme::palette();
    let dot =
        if row.direct { ring_dot(palette.blue, true) } else { ring_dot(palette.text_faint, false) };
    let tag = (row.ecosystem != ecosystem_tag(Ecosystem::CratesIo).as_str())
        .then(|| outline_chip(row.ecosystem, row.ecosystem_tone, ChipSize::Compact));
    frame
        .flex()
        .items_start()
        .gap_2()
        .child(div().flex_none().pt(px(theme::SPACE_4_PX)).child(dot))
        .child(
            v_flex()
                .min_w_0()
                .child(
                    layout::inline(layout::COMPACT)
                        .flex_wrap()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(div().min_w_0().child(SharedString::from(row.name.clone())))
                        .children(tag),
                )
                .children(row.why.clone().map(|why| muted_text(SharedString::from(why)))),
        )
}

fn places_list(
    row: &DependencyInventoryRowView,
    places: &[String],
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let open = press({
        let (toggle, key) = (Rc::clone(on_action), row.key);
        move |_, _, cx| {
            cx.stop_propagation();
            toggle(DependencyAction::ShowPlaces(key), cx);
        }
    });
    let color = theme::palette().accent;
    let label = mono_text(SharedString::from(copy::dependency_places_count(places.len())), color);
    let trigger = pressable(
        div().child(label),
        dependencies_part_id(DEPENDENCIES_PART_PLACES, row.key),
        open,
    );
    let panel = row.places_open.then(|| {
        v_flex()
            .gap_1()
            .p_2()
            .children(places.iter().map(|place| {
                mono_text(SharedString::from(place.clone()), theme::palette().text_secondary)
            }))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    dropdown_host(
        dependencies_part_id(DEPENDENCIES_PART_PLACES, row.key),
        trigger,
        panel,
        theme::MENU_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(DependencyAction::CloseRowMenu, cx),
    )
}

fn cell(
    spec: &ColumnSpec,
    row: &DependencyInventoryRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let palette = theme::palette();
    let frame = column_frame(spec);
    match spec.column {
        DependencyColumn::Package => package_cell(frame, row),
        DependencyColumn::Ecosystem => frame,
        DependencyColumn::Manifest => match &row.places {
            Some(places) => frame.child(places_list(row, places, on_action)),
            None => {
                frame.child(mono_text(SharedString::from(row.manifest.clone()), palette.text_muted))
            }
        },
        DependencyColumn::Current => {
            frame.child(version_text(Some(&row.version), palette.text_secondary))
        }
        DependencyColumn::Wanted => {
            let wanted = row.wanted.as_deref().filter(|wanted| *wanted != row.version);
            frame.children(wanted.map(|wanted| version_text(Some(wanted), palette.text_secondary)))
        }
        DependencyColumn::Latest => {
            let latest = row.latest.as_deref().filter(|_| row.update.is_some());
            frame.children(latest.map(|latest| version_text(Some(latest), palette.warning)))
        }
        DependencyColumn::Age => {
            let age = row.age_days.filter(|_| row.update.is_some()).map(copy::dependency_age);
            frame.children(age.map(|age| version_text(Some(&age), palette.text_faint)))
        }
        DependencyColumn::Update => frame.children(
            row.update.map(|update| div().flex().child(update_badge(update.0, update.1, update.2))),
        ),
        DependencyColumn::Advisories => fixed_cell(frame, row),
        DependencyColumn::Status if row.status_unreported => {
            frame.child(div().text_color(rgb(palette.text_faint)).child(row.status.label))
        }
        DependencyColumn::Status => frame
            .debug_selector(|| DEPENDENCY_STATUS_COLUMN_SELECTOR.to_owned())
            .child(row_mark(row)),
    }
}

fn row_menu(
    key: PackageId,
    policy_actions: &[(PolicyKind, String)],
    stay_allowed: bool,
    on_action: &ActionHandler<DependencyAction>,
) -> AnyElement {
    v_flex()
        .child(menu_row(
            dependencies_part_id(DEPENDENCIES_PART_MENU_OPEN, key),
            copy::DEPENDENCY_ROW_MENU_OPEN.as_str(),
            false,
            action_press(on_action, DependencyAction::SelectRow(key)),
        ))
        .child(menu_row(
            dependencies_part_id(DEPENDENCIES_PART_MENU_COPY, key),
            copy::DEPENDENCY_ROW_MENU_COPY_URL.as_str(),
            false,
            action_press(on_action, DependencyAction::CopyPackageUrl(key)),
        ))
        .children(policy_actions.iter().map(|(kind, label)| {
            menu_row(
                dependencies_part_id(DEPENDENCIES_PART_MENU_POLICY, format!("{key}-{kind:?}")),
                label.clone(),
                false,
                action_press_if(
                    *kind != PolicyKind::Stay || stay_allowed,
                    on_action,
                    DependencyAction::RowPolicy(key, *kind),
                ),
            )
        }))
        .into_any_element()
}

fn menu_trigger(
    key: PackageId,
    selected: bool,
    open: bool,
    menu_action: DependencyAction,
    on_action: &ActionHandler<DependencyAction>,
) -> impl IntoElement {
    let toggle = Rc::clone(on_action);
    let trigger = div().flex_none().flex().items_center();
    let trigger = trigger.child(icon_button(
        dependencies_part_id(DEPENDENCIES_PART_MENU, key),
        IconName::Ellipsis,
        copy::DEPENDENCY_ROW_MENU_LABEL.as_str(),
        IconButtonKind::Compact,
        press(move |_, _, cx| {
            cx.stop_propagation();
            let action = if open { DependencyAction::CloseRowMenu } else { menu_action };
            toggle(action, cx)
        }),
    ));
    hover_reveal(
        dependencies_part_id(DEPENDENCIES_PART_REVEAL, key),
        trigger,
        ROW_GROUP,
        selected || open,
    )
}

fn hosted_row(
    line: Stateful<Div>,
    id: impl Into<ElementId>,
    name: String,
    selected: bool,
    menu: Option<AnyElement>,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let line =
        named(line, Role::ListItem, name).when(selected, |line| line.aria_active_descendant());
    let dismiss = Rc::clone(on_action);
    dropdown_host(
        id,
        graph_row_states(line, selected, false, false, false),
        menu,
        theme::MENU_WIDTH_PX,
        DropdownAlign::End,
        move |_, _, cx| dismiss(DependencyAction::CloseRowMenu, cx),
    )
}

fn guide(continues: bool, connector: Option<bool>) -> Div {
    let line = rgb(theme::palette().border);
    let half = px(theme::DEPENDENCY_TREE_GUIDE_PX / 2.0);
    let stem = move |drawn: bool| {
        div().flex_none().w(half).border_color(line).when(drawn, |stem| stem.border_r_1())
    };
    let frame = v_flex().flex_none().w(px(theme::DEPENDENCY_TREE_GUIDE_PX));
    let Some(last) = connector else {
        return frame.child(stem(continues).flex_1());
    };
    let branch = div().flex_1().border_color(line).border_b_1();
    frame
        .child(layout::row(px(0.0)).flex_1().child(stem(true)).child(branch))
        .child(layout::row(px(0.0)).flex_1().child(stem(!last)))
}

fn tree_name(tree: &TreeRowView) -> Div {
    let palette = theme::palette();
    let name = match (tree.family, tree.more) {
        (Some(count), _) => copy::dependency_family_windows(count),
        (None, Some(_)) if tree.expanded => copy::DEPENDENCY_TREE_FEWER.to_string(),
        (None, Some(count)) => copy::dependency_tree_more(count),
        (None, None) => tree.name.clone(),
    };
    let note = if tree.reference {
        Some((copy::DEPENDENCY_SHOWN_ABOVE.to_string(), palette.accent))
    } else {
        (!tree.expanded && tree.inside > 0)
            .then(|| (copy::dependency_problems_inside(tree.inside), palette.warning))
    };
    layout::inline(layout::NORMAL)
        .flex_wrap()
        .min_w_0()
        .child(div().min_w_0().child(SharedString::from(name)))
        .children(note.map(|(note, color)| {
            div()
                .text_size(px(theme::sized(theme::TEXT_DETAIL_PX)))
                .text_color(rgb(color))
                .child(SharedString::from(note))
        }))
}

pub fn dependency_tree_cells(
    tree: &TreeRowView,
    mark: Option<Div>,
    fold: impl FnOnce(Div) -> AnyElement,
    compact: bool,
) -> Vec<AnyElement> {
    let palette = theme::palette();
    let glyph = if tree.expanded { IconName::ChevronDown } else { IconName::ChevronRight };
    let chevron =
        div().flex_none().self_center().w(px(IconSize::Chip.px())).children(
            tree.expandable.then(|| icon_sized(glyph, IconSize::Chip, palette.text_muted)),
        );
    let lead = layout::row(px(0.0))
        .flex_none()
        .children(tree.guides.iter().map(|&continues| guide(continues, None)))
        .children((tree.depth > 0).then(|| guide(false, Some(tree.last))))
        .child(fold(chevron));
    let version = (!tree.version.is_empty())
        .then(|| version_text(Some(&tree.version), palette.text_secondary));
    let license = tree.license.clone().map(|license| meta_text(SharedString::from(license)));
    let mark = mark.filter(|_| !tree.reference || tree.advisories > 0);
    let name = tree_name(tree).py(px(theme::SPACE_4_PX));
    let cells = if compact {
        vec![
            v_flex().flex_1().min_w_0().child(name).children(version).children(license),
            fixed_column(theme::DEPENDENCY_COLUMN_STATUS_PX).self_center().children(mark),
        ]
    } else {
        vec![
            name.flex_1(),
            fixed_column(theme::DEPENDENCY_COLUMN_VERSION_PX).self_center().children(version),
            fixed_column(theme::DEPENDENCY_COLUMN_MANIFEST_PX).self_center().children(license),
            fixed_column(theme::DEPENDENCY_COLUMN_STATUS_PX).self_center().children(mark),
        ]
    };
    std::iter::once(lead).chain(cells).map(IntoElement::into_any_element).collect()
}

pub fn dependency_tree_mark(position: usize, status: DependencyStatus) -> Div {
    status_mark(position, status, &StatusNote::None)
}

pub fn dependency_family_row(
    position: usize,
    tree: &TreeRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let cells = dependency_tree_cells(tree, None, Div::into_any_element, false);
    pressable(
        row_frame().py_0().items_stretch().children(cells),
        dependencies_part_id(INVENTORY_FOLD, position),
        action_press(on_action, DependencyAction::ToggleInventoryTree(position)),
    )
}

pub fn inventory_row(
    row: &DependencyInventoryRowView,
    tree: Option<(usize, &TreeRowView)>,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let key = row.key;
    let context = Rc::clone(on_action);
    let menu_action = tree.map_or(DependencyAction::OpenRowMenu(key), |(position, _)| {
        DependencyAction::OpenInventoryTreeMenu(position)
    });
    let cells: Vec<AnyElement> = match tree {
        None => inventory_specs(row.versions)
            .map(|spec| cell(&spec, row, on_action).into_any_element())
            .collect(),
        Some((position, tree)) => {
            let toggle = Rc::clone(on_action);
            let fold = move |chevron: Div| {
                let press = press(move |_, _, cx| {
                    cx.stop_propagation();
                    toggle(DependencyAction::ToggleInventoryTree(position), cx);
                });
                pressable(chevron, dependencies_part_id(INVENTORY_FOLD, position), press)
                    .into_any_element()
            };
            dependency_tree_cells(tree, Some(row_mark(row)), fold, false)
        }
    };
    let body = row_frame()
        .when(tree.is_some(), |body| body.py_0().items_stretch())
        .group(ROW_GROUP)
        .on_mouse_down(MouseButton::Right, move |_, _, cx| context(menu_action, cx))
        .children(cells)
        .child(menu_trigger(key, row.selected, row.menu_open, menu_action, on_action));
    let pressed = pressable(
        body,
        tree.map_or_else(
            || dependencies_row_id(key),
            |(position, _)| dependencies_part_id(INVENTORY_ROW, position),
        ),
        action_press(
            on_action,
            tree.map_or(DependencyAction::SelectRow(key), |(position, _)| {
                DependencyAction::SelectInventoryTree(position)
            }),
        ),
    );
    let menu =
        row.menu_open.then(|| row_menu(key, &row.policy_actions, row.stay_allowed, on_action));
    hosted_row(
        pressed,
        tree.map_or_else(
            || dependencies_row_id(key),
            |(position, _)| dependencies_part_id(INVENTORY_MENU, position),
        ),
        row.name.clone(),
        row.selected,
        menu,
        on_action,
    )
}

pub fn dependency_table_header(
    compare: bool,
    versions: bool,
    sort: DependencySort,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let palette = theme::palette();
    let specs: Vec<ColumnSpec> = if compare {
        DELTA_COLUMNS.map(delta_spec).into()
    } else {
        inventory_specs(versions).collect()
    };
    row_frame()
        .border_b_1()
        .border_color(rgb(palette.border))
        .children(specs.into_iter().map(|spec| {
            let sorted = (sort.column == Some(spec.column)).then_some(sort.ascending);
            let label = spec.label;
            let marker = sorted.map(|ascending| {
                let name = if ascending { IconName::ChevronUp } else { IconName::ChevronDown };
                icon_sized(name, IconSize::Chip, palette.text_faint)
            });
            let cell = column_frame(&spec)
                .flex()
                .items_center()
                .gap_1()
                .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(palette.text_faint))
                .child(label)
                .children(marker);
            control(
                cell,
                dependencies_part_id(DEPENDENCIES_PART_HEADER, spec.column as usize),
                Role::Button,
                copy::dependency_column_name(&label, sorted),
                action_press(on_action, DependencyAction::SortBy(spec.column)),
            )
            .into_any_element()
        }))
        .child(div().flex_none().w(px(theme::sized(theme::CONTROL_H_SM_PX))))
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
        action_press(on_action, DependencyAction::ToggleGroup(group.group)),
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
            frame.child(SharedString::from(row.name.clone())).children(row.licence.clone().map(
                |licence| muted_text(SharedString::from(licence)).text_color(rgb(palette.warning)),
            ))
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
                    frame.child(status_mark(row.key, cell.status, &StatusNote::None))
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
) -> Div {
    let key = row.key;
    let context = Rc::clone(on_action);
    let menu_action = DependencyAction::OpenRowMenu(key);
    let body = row_frame()
        .group(ROW_GROUP)
        .on_mouse_down(MouseButton::Right, move |_, _, cx| context(menu_action, cx))
        .children(DELTA_COLUMNS.map(|column| delta_cell(&delta_spec(column), row)))
        .child(menu_trigger(key, row.selected, row.menu_open, menu_action, on_action));
    let pressed = pressable(
        body,
        dependencies_row_id(key),
        action_press(on_action, DependencyAction::SelectRow(key)),
    );
    let menu =
        row.menu_open.then(|| row_menu(key, &row.policy_actions, row.stay_allowed, on_action));
    hosted_row(pressed, dependencies_row_id(key), row.name.clone(), row.selected, menu, on_action)
}
