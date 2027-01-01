use crate::molecules::content_layout as layout;
use std::cell::Cell;
use std::rc::Rc;

use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Div, FocusHandle, FontWeight, MouseButton, Pixels, Point, Role,
    SharedString, Stateful, div, px, rgb,
};

use crate::atoms::{
    ActionHandler, AvatarSource, BadgeTone, ClickHandler, HoverHandler, IconName, IconSize,
    MouseDownHandler, MoveHandler, RunOpen, TooltipExt, agent_mark, avatar, chip_overflow,
    edge_bar, edit_action, icon_sized, lane_canvas, named, press, pressable, ref_chip, soft_badge,
    text_input,
};
use crate::copy;
use crate::element_ids::{
    GRAPH_BRANCH_NAME_ID, commit_agent_mark_id, commit_bisect_mark_id, commit_bisect_mark_selector,
    commit_issue_id, commit_overflow_id, commit_overflow_selector, commit_ref_chip_id,
    commit_ref_chip_selector, commit_row_id, commit_row_selector, commit_worktree_marker_id,
};
use crate::model::times::relative_short;
use crate::model::{
    AgentMarkView, BisectMarkKind, CommitDrag, CommitRowView, DisplayRail, DraftEdit, GraphColumn,
    GraphColumns, GraphHover, GraphRefView, ManagementAction, PRIMARY_FIELD, RefRowKind,
    ReorderReason, drag_line,
};
use crate::molecules::{
    BranchDropWiring, DragPreview, DropHandler, IssueHover, IssueOpen, branch_drag_source, faded,
    graph_cell, graph_row_states, issue_links, popover_host,
};
use crate::theme;

pub struct CommitRowHandlers {
    pub select: ClickHandler,
    pub menu: ClickHandler,
    pub branch: BranchHover,
    pub context: MouseDownHandler,
    pub focus: HoverHandler,
    pub moved: MoveHandler,
    pub reorder: DropHandler<CommitDrag>,
    pub branch_drop: BranchDropWiring,
    pub issue: IssueOpen,
    pub issue_hover: IssueHover,
    pub open_run: RunOpen,
}

pub type BranchHover = Rc<dyn Fn(&str, bool, Point<Pixels>, &mut App)>;

fn chip(
    sha: &str,
    row: &GraphRefView,
    branch_drop: &BranchDropWiring,
    branch: &BranchHover,
) -> Stateful<Div> {
    let selector = commit_ref_chip_selector(sha);
    let entered = Rc::clone(branch);
    let moved = Rc::clone(branch);
    let (entered_id, moved_id) = (row.id.clone(), row.id.clone());
    let element = ref_chip(SharedString::from(row.chip_label()), row.color, row.kind)
        .debug_selector(move || selector)
        .id(commit_ref_chip_id(sha, &row.id))
        .on_hover(move |hovered, window, cx| {
            entered(&entered_id, *hovered, window.mouse_position(), cx)
        })
        .on_mouse_move(move |event, _, cx| moved(&moved_id, true, event.position, cx));
    let Some(drop_id) = row.drop_id() else {
        return element;
    };
    let element = if row.kind == RefRowKind::LocalBranch {
        branch_drag_source(element, &drop_id, &row.chip_label())
    } else {
        element
    };
    branch_drop.target(element, &drop_id)
}

fn overflow_pill(sha: &str, hidden: usize) -> Div {
    let selector = commit_overflow_selector(sha);
    chip_overflow(copy::ref_overflow(hidden)).debug_selector(move || selector)
}

fn worktree_marker(sha: &str, paths: &[String]) -> Stateful<Div> {
    div()
        .id(commit_worktree_marker_id(sha))
        .flex_none()
        .child(icon_sized(IconName::FolderTree, IconSize::Chip, theme::palette().text_muted))
        .hint(copy::graph_unlinked_worktrees(paths))
}

fn jujutsu_marks(view: &CommitRowView) -> Option<Div> {
    let here = (!view.working_copies.is_empty())
        .then(|| copy::jujutsu_working_copy(view.working_copies.join(", ")));
    let conflicted = view.conflicted.then(|| soft_badge(copy::COMMON_CONFLICT, BadgeTone::Danger));
    (here.is_some() || conflicted.is_some()).then(|| {
        layout::inline(layout::COMPACT)
            .flex_none()
            .children(here.map(|here| soft_badge(here, BadgeTone::Accent)))
            .children(conflicted)
    })
}

fn menu_trigger(sha: &str, refs: Div, on_click: ClickHandler) -> Stateful<Div> {
    pressable(
        refs,
        commit_overflow_id(sha),
        press(move |event, window, cx| {
            cx.stop_propagation();
            on_click(event, window, cx)
        }),
    )
}

fn text_cell(cell: Div, size: f32, color: u32, text: impl Into<SharedString>) -> Div {
    cell.truncate().text_size(px(size)).text_color(rgb(color)).child(text.into())
}

pub fn subject_text(cell: Div, summary: impl IntoElement, selected: bool) -> Div {
    let weight = if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM };
    cell.truncate()
        .text_size(px(theme::sized(theme::TYPE_ROW_PRIMARY_PX)))
        .font_weight(weight)
        .child(summary)
}

pub fn author_text(cell: Div, author: impl Into<SharedString>) -> Div {
    text_cell(cell, theme::sized(theme::TYPE_CAPTION_PX), theme::palette().text_secondary, author)
}

pub fn author_cell(
    cell: Div,
    initials: &SharedString,
    picture: Option<AvatarSource>,
    name: &str,
) -> Div {
    cell.flex()
        .items_center()
        .gap(px(theme::SPACE_6_PX))
        .child(avatar(initials.clone(), theme::AVATAR_GRAPH_PX).image(picture))
        .child(author_text(div().min_w_0(), SharedString::from(name.to_owned())))
}

pub fn when_text(cell: Div, when: impl Into<SharedString>) -> Div {
    text_cell(cell, theme::sized(theme::TYPE_CAPTION_PX), theme::palette().text_muted, when)
}

pub fn sha_text(cell: Div, sha: impl Into<SharedString>, selected: bool) -> Div {
    let palette = theme::palette();
    let color = if selected { palette.accent } else { palette.text_muted };
    text_cell(cell, theme::sized(theme::TEXT_META_PX), color, sha)
        .font_family(theme::MONO_FONT_FAMILY)
}

#[derive(Debug, Clone, Copy)]
pub struct CommitRowState<'a> {
    pub hover: Option<&'a GraphHover>,
    pub selected: bool,
    pub member: bool,
    pub cursor: bool,
    pub now: i64,
    pub issue_binding: ReferenceBinding<'a>,
    pub reorder: Option<ReorderReason>,
    pub found: bool,
    pub heat: Option<u32>,
    pub bisect: Option<BisectMarkKind>,
    pub agent: Option<Option<&'a AgentMarkView>>,
}

pub struct BranchNameDraft<'a> {
    pub name: &'a str,
    pub focus: &'a FocusHandle,
    pub on_edit: &'a ActionHandler<DraftEdit>,
    pub on_action: &'a ActionHandler<ManagementAction>,
}

pub fn branch_name_field(draft: &BranchNameDraft) -> AnyElement {
    let input = text_input(
        GRAPH_BRANCH_NAME_ID,
        draft.name,
        copy::BRANCH_INLINE_PLACEHOLDER,
        edit_action(draft.on_edit, |text| DraftEdit { index: PRIMARY_FIELD, text }),
    )
    .embedded()
    .selector(GRAPH_BRANCH_NAME_ID)
    .autofocus(true)
    .on_enter_action(draft.on_action, ManagementAction::CreateBranch);
    div()
        .track_focus(draft.focus)
        .w_full()
        .border_1()
        .border_color(rgb(theme::palette().accent))
        .child(input)
        .into_any_element()
}

fn heat_stripe(percent: u32) -> Div {
    edge_bar(theme::GRAPH_HEAT_STRIPE_PX).right_0().bg(theme::tint(
        theme::palette().accent,
        percent,
    )
    .rgba())
}

fn bisect_stripe(sha: &str, kind: BisectMarkKind) -> Stateful<Div> {
    let palette = theme::palette();
    let color = match kind {
        BisectMarkKind::Possible => palette.text_muted,
        BisectMarkKind::Current => palette.accent,
        BisectMarkKind::Good => palette.success,
        BisectMarkKind::Bad => palette.danger,
        BisectMarkKind::Skipped => palette.warning,
    };
    let selector = commit_bisect_mark_selector(sha);
    edge_bar(theme::GRAPH_HEAT_STRIPE_PX)
        .left_0()
        .bg(rgb(color))
        .id(commit_bisect_mark_id(sha))
        .debug_selector(move || selector)
        .hint(kind.hint())
}

pub fn agent_slot(sha: &str, mark: Option<&AgentMarkView>, open: RunOpen) -> Div {
    div().flex_none().w(px(theme::AGENT_MARK_SLOT_PX)).flex().justify_center().children(mark.map(
        |mark| {
            let run = mark.run;
            agent_mark(commit_agent_mark_id(sha), mark.hint.clone(), move |cx| open(run, cx))
        },
    ))
}

pub fn commit_row(
    view: &CommitRowView,
    rail: DisplayRail,
    state: CommitRowState<'_>,
    columns: &GraphColumns,
    menu: Option<AnyElement>,
    name_field: Option<AnyElement>,
    handlers: CommitRowHandlers,
) -> Stateful<Div> {
    let CommitRowState {
        hover,
        selected,
        member,
        cursor,
        now,
        issue_binding,
        reorder,
        found,
        agent,
        ..
    } = state;
    let selector = commit_row_selector(&view.sha);
    let editing = name_field.is_some();
    let hover = hover
        .map(|hover| if selected || editing { hover.exempting(view.index) } else { hover.clone() });
    let dim = hover.as_ref().is_some_and(|hover| hover.dims_row(view.index));
    let shown = view
        .refs
        .iter()
        .take(theme::REF_CHIP_LIMIT)
        .map(|row| chip(&view.sha, row, &handlers.branch_drop, &handlers.branch));
    let hidden = view.refs.len().saturating_sub(theme::REF_CHIP_LIMIT);
    let refs = layout::inline(layout::COMPACT)
        .min_w_0()
        .overflow_hidden()
        .children(shown)
        .children((hidden > 0).then(|| overflow_pill(&view.sha, hidden)));
    let refs = (!view.refs.is_empty() && !editing).then(|| {
        popover_host(
            menu_trigger(&view.sha, refs, handlers.menu),
            menu,
            Rc::new(Cell::new(Bounds::<Pixels>::default())),
            theme::GRAPH_MENU_WIDTH_PX,
        )
        .flex_shrink_1()
        .min_w_0()
    });
    let marker = (!editing && !view.unlinked_worktrees.is_empty())
        .then(|| worktree_marker(&view.sha, &view.unlinked_worktrees));
    let base = div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .size_full()
        .on_mouse_down(MouseButton::Right, handlers.context)
        .child(
            faded(graph_cell(columns, GraphColumn::Refs, true), dim)
                .flex()
                .items_center()
                .gap_1()
                .children(refs)
                .children(marker)
                .children(name_field),
        )
        .child(graph_cell(columns, GraphColumn::Graph, false).overflow_hidden().child(lane_canvas(
            rail,
            columns.width(GraphColumn::Graph),
            view.index,
            hover,
        )))
        .child(
            faded(graph_cell(columns, GraphColumn::Message, true), dim)
                .flex()
                .items_center()
                .child(subject_text(
                    div().flex_1().min_w_0(),
                    issue_links(
                        commit_issue_id(&view.sha),
                        SharedString::from(view.summary.clone()),
                        issue_binding,
                        handlers.issue,
                        handlers.issue_hover,
                    ),
                    selected,
                ))
                .children(jujutsu_marks(view))
                .children(agent.map(|mark| agent_slot(&view.sha, mark, handlers.open_run))),
        )
        .child(author_cell(
            faded(graph_cell(columns, GraphColumn::Author, true), dim),
            &view.initials,
            view.picture.clone(),
            &view.author,
        ))
        .child(when_text(
            faded(graph_cell(columns, GraphColumn::When, true), dim),
            SharedString::from(relative_short(view.timestamp, now)),
        ))
        .child(sha_text(
            faded(graph_cell(columns, GraphColumn::Sha, true), dim),
            SharedString::from(view.short.clone()),
            selected,
        ));
    let select = handlers.select;
    let focus = handlers.focus;
    let moved = handlers.moved;
    let drag_label = SharedString::from(drag_line(reorder));
    let reorder_drop = handlers.reorder;
    let name = copy::commit_row_name(&view.short, &view.summary, &view.author);
    graph_row_states(
        named(
            pressable(
                base,
                commit_row_id(&view.sha),
                press(move |event, window, cx| select(event, window, cx)),
            ),
            Role::ListBoxOption,
            name,
        )
        .aria_selected(selected || member)
        .when(cursor, |row| row.aria_active_descendant()),
        selected,
        member,
        found,
        cursor,
    )
    .children(state.heat.map(heat_stripe))
    .children(state.bisect.map(|kind| bisect_stripe(&view.sha, kind)))
    .h_full()
    .on_hover(move |hovered, window, cx| focus(hovered, window, cx))
    .on_mouse_move(move |event, window, cx| moved(event, window, cx))
    .on_drag(CommitDrag { sha: view.sha.to_string() }, move |_, _, window, cx| {
        let label = if window.modifiers().secondary(cx) {
            drag_label.clone()
        } else {
            SharedString::default()
        };
        cx.new(|_| DragPreview { label })
    })
    .when(reorder.is_none(), |element| {
        element.drag_over::<CommitDrag>(|style, _, window, cx| {
            if window.modifiers().secondary(cx) {
                style.bg(theme::palette().accent_bg.rgba())
            } else {
                style
            }
        })
    })
    .on_drop::<CommitDrag>(move |drag, window, cx| {
        if window.modifiers().secondary(cx) {
            reorder_drop(drag, window, cx)
        }
    })
}
