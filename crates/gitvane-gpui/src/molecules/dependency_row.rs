use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, MouseButton, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, IconButtonKind, IconName, IconSize, action_click, badge, icon_button,
    icon_sized, meta_text, pressable,
};
use crate::copy;
use crate::element_ids::{
    dependencies_group_id, dependencies_header_id, dependencies_menu_copy_id, dependencies_menu_id,
    dependencies_menu_open_id, dependencies_row_id,
};
use crate::model::{
    DEPENDENCY_COLUMNS, DependencyAction, DependencyColumn, DependencyGroupView,
    DependencyInventoryRowView, DependencySort,
};
use crate::molecules::{DropdownAlign, dropdown_host, menu_row};
use crate::theme;

fn column_width(column: DependencyColumn) -> f32 {
    match column {
        DependencyColumn::Package => theme::DEPENDENCY_COLUMN_PACKAGE_MIN_PX,
        DependencyColumn::Ecosystem => theme::DEPENDENCY_COLUMN_ECOSYSTEM_PX,
        DependencyColumn::Manifest => theme::DEPENDENCY_COLUMN_MANIFEST_PX,
        DependencyColumn::Current | DependencyColumn::Wanted | DependencyColumn::Latest => {
            theme::DEPENDENCY_COLUMN_VERSION_PX
        }
        DependencyColumn::Update => theme::DEPENDENCY_COLUMN_UPDATE_PX,
        DependencyColumn::Advisories => theme::DEPENDENCY_COLUMN_ADVISORIES_PX,
        DependencyColumn::Status => theme::DEPENDENCY_COLUMN_STATUS_PX,
    }
}

fn column_frame(column: DependencyColumn) -> Div {
    let frame = div().min_w_0().truncate();
    match column {
        DependencyColumn::Package => frame.flex_1().min_w(px(column_width(column))),
        _ => frame.w(px(column_width(column))).flex_none(),
    }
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

fn version_cell(column: DependencyColumn, text: Option<&str>, behind: bool) -> Div {
    let palette = theme::palette();
    let (label, color) = match text {
        Some(text) if behind => (text, palette.warning),
        Some(text) => (text, palette.text_secondary),
        None => (copy::DEPENDENCY_CELL_EMPTY, palette.text_faint),
    };
    column_frame(column)
        .text_xs()
        .text_color(rgb(color))
        .child(SharedString::from(label.to_owned()))
}

fn package_cell(row: &DependencyInventoryRowView) -> Div {
    let palette = theme::palette();
    let dot = div().flex_none().size(px(theme::DEPENDENCY_DOT_PX)).rounded_full().map(|dot| {
        if row.direct {
            dot.bg(rgb(palette.accent))
        } else {
            dot.border(px(theme::DEPENDENCY_DOT_BORDER_PX)).border_color(rgb(palette.text_faint))
        }
    });
    column_frame(DependencyColumn::Package)
        .flex()
        .items_center()
        .gap_2()
        .child(dot)
        .child(div().min_w_0().truncate().child(SharedString::from(row.name.clone())))
        .children(row.via.iter().map(|via| meta_text(SharedString::from(via.clone()))))
}

fn status_cell(row: &DependencyInventoryRowView) -> Div {
    column_frame(DependencyColumn::Status)
        .flex()
        .items_center()
        .gap_2()
        .child(badge(row.status.text, row.status.tone))
        .children(row.status_meta.iter().map(|meta| meta_text(SharedString::from(meta.clone()))))
}

fn menu_control(
    row: &DependencyInventoryRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> AnyElement {
    let key = row.key;
    let toggle = Rc::clone(on_action);
    let open = row.menu_open;
    let trigger = icon_button(
        dependencies_menu_id(key),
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
                dependencies_menu_open_id(key),
                copy::DEPENDENCY_ROW_MENU_OPEN,
                true,
                false,
                action_click(on_action, DependencyAction::SelectRow(key)),
            ))
            .child(menu_row(
                dependencies_menu_copy_id(key),
                copy::DEPENDENCY_ROW_MENU_COPY_URL,
                true,
                false,
                action_click(on_action, DependencyAction::CopyPackageUrl(key)),
            ))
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
    let palette = theme::palette();
    let key = row.key;
    let context = Rc::clone(on_action);
    let update = row.update.map_or_else(
        || div().child(meta_text(copy::DEPENDENCY_CELL_EMPTY)),
        |(label, tone)| div().child(badge(label, tone)),
    );
    let advisories = match row.advisories {
        0 => div().child(meta_text(copy::DEPENDENCY_CELL_EMPTY)),
        count => div().child(badge(count.to_string(), BadgeTone::Danger)),
    };
    let body = row_frame()
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            context(DependencyAction::OpenRowMenu(key), cx)
        })
        .when(row.cursor, |body| body.bg(rgb(palette.wash_hover)))
        .when(row.selected, |body| body.bg(palette.accent_bg.rgba()))
        .child(package_cell(row))
        .child(column_frame(DependencyColumn::Ecosystem).child(meta_text(row.ecosystem)))
        .child(
            column_frame(DependencyColumn::Manifest)
                .child(meta_text(SharedString::from(row.manifest.clone()))),
        )
        .child(version_cell(DependencyColumn::Current, Some(&row.version), false))
        .child(version_cell(
            DependencyColumn::Wanted,
            row.wanted.as_deref().filter(|wanted| *wanted != row.version),
            false,
        ))
        .child(version_cell(DependencyColumn::Latest, row.latest.as_deref(), row.behind))
        .child(column_frame(DependencyColumn::Update).child(update))
        .child(column_frame(DependencyColumn::Advisories).child(advisories))
        .child(status_cell(row))
        .child(
            div()
                .w(px(theme::DEPENDENCY_COLUMN_ACTION_PX))
                .flex_none()
                .child(menu_control(row, on_action)),
        );
    pressable(
        body,
        dependencies_row_id(row.key),
        true,
        action_click(on_action, DependencyAction::SelectRow(row.key)),
    )
}

pub fn dependency_table_header(
    sort: DependencySort,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let palette = theme::palette();
    row_frame()
        .border_b_1()
        .border_color(rgb(palette.border))
        .children(DEPENDENCY_COLUMNS.into_iter().map(|column| {
            let marker = (sort.column == column).then(|| {
                let name = if sort.ascending { IconName::ChevronUp } else { IconName::ChevronDown };
                icon_sized(name, IconSize::Chip, palette.text_muted)
            });
            let cell = column_frame(column)
                .flex()
                .items_center()
                .gap_1()
                .child(meta_text(column.label()))
                .children(marker);
            pressable(
                cell,
                dependencies_header_id(column.slug()),
                true,
                action_click(on_action, DependencyAction::SortBy(column)),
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
        dependencies_group_id(group.group as usize),
        true,
        action_click(on_action, DependencyAction::ToggleGroup(group.group)),
    )
}
