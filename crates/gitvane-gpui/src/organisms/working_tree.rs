use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, AnyElement, App, Div, ElementId, MouseButton, Pixels, Point,
    ScrollHandle, SharedString, Stateful, div, px, rgb,
};

use crate::atoms::{
    IconButtonKind, IconName, IconSize, SurfaceVariant, icon_button, icon_sized, muted_text,
    pressable, scrolled_rows, surface, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    WORKING_EMPTY_SELECTOR, WORKING_LIST_ID, WORKING_LIST_SELECTOR, WORKING_TITLE_SELECTOR,
    working_action_id, working_bulk_id, working_group_id, working_row_id, working_row_selector,
};
use crate::model::{
    OwnershipGapsModel, RevealPhase, SECTION_COUNT, WorkingGroup, WorkingRow, WorkingSection,
    WorkingStatus, WorkingTreeModel, unavailable_line,
};
use crate::molecules::{changed_file_row_revealing, empty_state, ownership_panel, panel_header};
use crate::theme;

pub type WorkingRowAction = Rc<dyn Fn(usize, &mut App)>;
pub type WorkingRowHover = Rc<dyn Fn(usize, bool, &mut App)>;
pub type WorkingRowContext = Rc<dyn Fn(usize, Point<Pixels>, &mut App)>;
pub type WorkingGroupAction = Rc<dyn Fn(WorkingGroup, &mut App)>;

pub struct WorkingTree<'a> {
    pub model: &'a WorkingTreeModel,
    pub ownership: Option<&'a OwnershipGapsModel>,
    pub scrolls: &'a [ScrollHandle; SECTION_COUNT],
    pub title: SharedString,
    pub path: Option<SharedString>,
}

pub struct WorkingActions {
    pub select: WorkingRowAction,
    pub toggle: WorkingRowAction,
    pub collapse: WorkingGroupAction,
    pub context: WorkingRowContext,
    pub hover: WorkingRowHover,
    pub bulk: WorkingGroupAction,
}

fn notice(line: &'static str, detail: Option<&'static str>) -> AnyElement {
    empty_state(line, detail, WORKING_EMPTY_SELECTOR).p_3().into_any_element()
}

const ROW_HOVER: &str = "working-row-hover";
const REVEAL_ANIMATION: &str = "working-action-reveal";

fn bulk_button(
    group: WorkingGroup,
    filtered: bool,
    enabled: bool,
    on_bulk: WorkingGroupAction,
) -> Stateful<Div> {
    let palette = theme::palette();
    let color = if group == WorkingGroup::Staged { palette.danger } else { palette.success };
    pressable(
        div()
            .px(px(theme::WORKING_BULK_PADDING_X_PX))
            .py(px(theme::WORKING_BULK_PADDING_Y_PX))
            .rounded(px(theme::SIDEBAR_ACTION_RADIUS_PX))
            .border_1()
            .border_color(rgb(color))
            .text_xs()
            .text_color(rgb(color))
            .child(group.bulk_label(filtered)),
        working_bulk_id(group.label()),
        enabled,
        move |_, _, cx| on_bulk(group, cx),
    )
    .when(enabled, |button| button.hover(move |hover| hover.bg(rgb(palette.wash_hover))))
}

fn header_row(
    group: WorkingGroup,
    count: usize,
    filtered: bool,
    collapsed: bool,
    bulk_enabled: bool,
    actions: &WorkingActions,
) -> AnyElement {
    let bulk = Rc::clone(&actions.bulk);
    let collapse = Rc::clone(&actions.collapse);
    let palette = theme::palette();
    let chevron = if collapsed { IconName::ChevronRight } else { IconName::ChevronDown };
    div()
        .flex()
        .size_full()
        .items_center()
        .justify_between()
        .px(px(theme::PANEL_PADDING_X_PX))
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(pressable(
            div()
                .flex()
                .flex_1()
                .h_full()
                .items_center()
                .gap(px(theme::WORKING_HEADER_GAP_PX))
                .child(icon_sized(chevron, IconSize::Tiny, palette.text_muted))
                .child(muted_text(SharedString::from(copy::group_count(group.label(), count)))),
            working_group_id(group.label()),
            true,
            move |_, _, cx| collapse(group, cx),
        ))
        .children(
            (group != WorkingGroup::Untracked)
                .then(|| bulk_button(group, filtered, bulk_enabled, bulk)),
        )
        .into_any_element()
}

fn row_action(
    index: usize,
    phase: RevealPhase,
    group: WorkingGroup,
    enabled: bool,
    toggle: WorkingRowAction,
) -> AnyElement {
    let palette = theme::palette();
    let (glyph, color) = match group {
        WorkingGroup::Staged => (IconName::Minus, palette.danger),
        _ => (IconName::Plus, palette.success),
    };
    let button = icon_button(
        working_action_id(index),
        glyph,
        group.action_label(),
        IconButtonKind::Tinted { enabled, color },
        move |_, _, cx| toggle(index, cx),
    );
    let shell = div()
        .absolute()
        .top_0()
        .bottom_0()
        .right(px(theme::WORKING_ROW_INSET_PX))
        .w(px(theme::WORKING_ROW_ACTION_PX))
        .flex()
        .items_center()
        .justify_center()
        .child(button);
    if phase.animates() {
        shell
            .with_animation(
                (ElementId::from((REVEAL_ANIMATION, index)), phase.animation_name()),
                Animation::new(Duration::from_millis(theme::WORKING_ACTION_REVEAL_MS)),
                move |shell, progress| shell.opacity(phase.action_opacity(progress)),
            )
            .into_any_element()
    } else {
        shell.opacity(phase.action_opacity(0.0)).into_any_element()
    }
}

fn file_row(
    model: &WorkingTreeModel,
    index: usize,
    row: &WorkingRow,
    actions: &WorkingActions,
    enabled: bool,
) -> AnyElement {
    let select = Rc::clone(&actions.select);
    let context = Rc::clone(&actions.context);
    let hover = Rc::clone(&actions.hover);
    let phase = model.reveal_phase(index);
    div()
        .id((ROW_HOVER, index))
        .debug_selector(move || working_row_selector(index))
        .on_hover(move |entered, _, cx| hover(index, *entered, cx))
        .on_mouse_down(MouseButton::Right, move |event, _, cx| context(index, event.position, cx))
        .relative()
        .flex()
        .size_full()
        .items_center()
        .pr(px(theme::WORKING_ROW_INSET_PX))
        .child(div().flex_1().min_w_0().h_full().child(changed_file_row_revealing(
            working_row_id(index),
            row.entry.title.clone(),
            0,
            &row.entry,
            model.is_selected(index),
            phase,
            move |_, _, cx| select(index, cx),
        )))
        .children(
            (phase != RevealPhase::Hidden)
                .then(|| row_action(index, phase, row.group, enabled, Rc::clone(&actions.toggle))),
        )
        .into_any_element()
}

fn section(
    working: &WorkingSection,
    slot: usize,
    scroll: &ScrollHandle,
    props: &WorkingTree,
    actions: &WorkingActions,
) -> AnyElement {
    let WorkingSection { group, count, filtered, collapsed, files } = working;
    let model = props.model;
    let idle = !model.mutating();
    let bulk_enabled = idle && *group != WorkingGroup::Untracked && model.bulk_count(*group) > 0;
    let header = div().flex_none().h(px(theme::COMMIT_ROW_HEIGHT_PX)).child(header_row(
        *group,
        *count,
        *filtered,
        *collapsed,
        bulk_enabled,
        actions,
    ));
    let window = scrolled_rows(scroll, files.len(), theme::COMMIT_ROW_HEIGHT_PX);
    let rows = files[window.clone()]
        .iter()
        .map(|(index, row)| file_row(model, *index, row, actions, idle))
        .collect();
    let list = (!files.is_empty()).then(|| {
        virtual_list(
            (WORKING_LIST_ID, slot),
            scroll,
            files.len(),
            window,
            theme::COMMIT_ROW_HEIGHT_PX,
            rows,
        )
        .debug_selector(|| WORKING_LIST_SELECTOR.to_owned())
    });
    let group_element = div().flex().flex_col().min_h_0();
    let group_element =
        if list.is_some() { group_element.flex_1() } else { group_element.flex_none() };
    group_element.child(header).children(list).into_any_element()
}

fn sections(props: &WorkingTree, actions: &WorkingActions) -> Vec<AnyElement> {
    props
        .model
        .sections()
        .iter()
        .zip(props.scrolls)
        .enumerate()
        .map(|(slot, (working, scroll))| section(working, slot, scroll, props, actions))
        .collect()
}

pub fn working_tree(props: &WorkingTree, filter: Stateful<Div>, actions: &WorkingActions) -> Div {
    let body = match props.model.status() {
        WorkingStatus::Loading | WorkingStatus::Failed => div().into_any_element(),
        WorkingStatus::Unavailable(reason) => {
            notice(copy::WORKING_UNAVAILABLE, Some(unavailable_line(reason)))
        }
        WorkingStatus::Ready if props.model.filtered_out() => notice(copy::WORKING_NO_MATCH, None),
        WorkingStatus::Ready if props.model.is_empty() => notice(copy::WORKING_CLEAN, None),
        WorkingStatus::Ready => div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .children(sections(props, actions))
            .into_any_element(),
    };
    surface(SurfaceVariant::Standard)
        .flex_1()
        .min_h_0()
        .child(
            panel_header(props.title.clone()).debug_selector(|| WORKING_TITLE_SELECTOR.to_owned()),
        )
        .children(props.path.clone().map(|path| {
            div().px(px(theme::PANEL_PADDING_X_PX)).pb_1().truncate().child(muted_text(path))
        }))
        .children(
            props
                .ownership
                .filter(|_| matches!(props.model.status(), WorkingStatus::Ready))
                .and_then(|ownership| ownership_panel(ownership.rows())),
        )
        .child(div().px(px(theme::PANEL_PADDING_X_PX)).pb_2().child(filter))
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
}
