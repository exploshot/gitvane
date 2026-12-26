use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    ScrollHandle, Stateful, Window, div, px, rgb,
};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, TooltipExt, action_click, badge, button, edit_action,
    meta_text, mono_text, press, press_if, scrolled_rows, status_dot, text_input, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    WORKTREE_ACTION_FORCE, WORKTREE_ACTION_OPEN, WORKTREE_ACTION_REMOVE, WORKTREE_ACTION_REVEAL,
    WORKTREE_ACTION_STOP_AGENT, WORKTREE_CELL_PATH, WORKTREES_CLOSE_ID, WORKTREES_CREATE_BRANCH_ID,
    WORKTREES_CREATE_CANCEL_ID, WORKTREES_CREATE_FROM_ID, WORKTREES_CREATE_MODE_EXISTING_ID,
    WORKTREES_CREATE_MODE_NEW_ID, WORKTREES_CREATE_OPEN_ID, WORKTREES_CREATE_SUBMIT_ID,
    WORKTREES_EMPTY_SELECTOR, WORKTREES_FILTER_ALL_ID, WORKTREES_FIND_ID, WORKTREES_LIST_ID,
    WORKTREES_MODAL_SELECTOR, WORKTREES_NEW_ID, WORKTREES_PRUNE_ID, worktrees_action_id,
    worktrees_filter_id, worktrees_header_id, worktrees_row_id,
};
use crate::model::{
    ConsequenceView, ManagementAction, ManagementConfirmation, WorktreeCreateNotice, WorktreeEntry,
    WorktreeGroup, WorktreeListRow, WorktreeModalAction, WorktreeModalModel, middle_ellipsis,
};
use crate::molecules::{fixed_column, toggle_chip, worktree_overlap_mark};
use crate::organisms::{
    ModalSections, ModalShell, modal_bar, modal_confirmation, modal_empty, modal_footer,
    modal_shell, modal_title_bar,
};
use crate::theme::{self, ThemeStyle};

const ROW_GROUP: &str = "worktrees-row";

pub type WorktreesHandler = ActionHandler<WorktreeModalAction>;

pub struct WorktreesModal<'a> {
    pub entries: &'a [WorktreeEntry],
    pub rows: &'a [WorktreeListRow],
    pub model: &'a WorktreeModalModel,
    pub empty_line: &'static str,
    pub confirmation: Option<ManagementConfirmation>,
    pub consequence: &'a ConsequenceView,
    pub derived_path: Option<String>,
    pub holder: Option<WorktreeCreateNotice>,
    pub focus: &'a FocusHandle,
    pub scroll: &'a ScrollHandle,
}

pub fn worktrees_modal(props: &WorktreesModal<'_>, on_action: &WorktreesHandler) -> AnyElement {
    let close = Rc::clone(on_action);
    let confirming = props.confirmation.is_some();
    let creating = props.model.create().is_some();
    modal_shell(
        &ModalShell {
            selector: WORKTREES_MODAL_SELECTOR,
            width_px: theme::WORKTREES_MODAL_WIDTH_PX,
            height_px: theme::WORKTREES_MODAL_HEIGHT_PX,
            focus: props.focus,
        },
        ModalSections {
            header: header(props, on_action),
            toolbar: toolbar(props, on_action),
            body: body(props, on_action),
            footer: footer(props),
        },
        move |_: &KeyDownEvent, _, cx| {
            close(
                if confirming {
                    WorktreeModalAction::Manage(ManagementAction::Cancel)
                } else if creating {
                    WorktreeModalAction::DismissCreate
                } else {
                    WorktreeModalAction::Manage(ManagementAction::Close)
                },
                cx,
            )
        },
    )
}

fn count_in(entries: &[WorktreeEntry], group: WorktreeGroup) -> usize {
    entries.iter().filter(|entry| entry.group == group).count()
}

fn header(props: &WorktreesModal<'_>, on_action: &WorktreesHandler) -> Div {
    let entries = props.entries;
    let changed = count_in(entries, WorktreeGroup::Changes);
    let stale = count_in(entries, WorktreeGroup::Stale);
    let badges = [
        Some(copy::worktrees_total(entries.len())),
        (changed > 0).then(|| copy::worktrees_with_changes(changed)),
        (stale > 0).then(|| copy::worktrees_stale(stale)),
    ]
    .into_iter()
    .flatten()
    .map(|text| badge(text, BadgeTone::Neutral));
    modal_title_bar(
        copy::WORKTREES_MODAL_TITLE,
        badges,
        WORKTREES_CLOSE_ID,
        copy::WORKTREES_CLOSE,
        press(action_click(on_action, WorktreeModalAction::Manage(ManagementAction::Close))),
    )
}

fn toolbar(props: &WorktreesModal<'_>, on_action: &WorktreesHandler) -> Div {
    let filter = props.model.filter();
    let chips = WorktreeGroup::ALL.into_iter().map(|group| {
        let count = count_in(props.entries, group);
        toggle_chip(
            worktrees_filter_id(group.slug()),
            copy::counted_filter_chip(group.label(), count),
            filter == Some(group),
            count > 0,
            action_click(on_action, WorktreeModalAction::Filter(Some(group))),
        )
    });
    let stale = count_in(props.entries, WorktreeGroup::Stale) > 0;
    v_flex()
        .child(
            modal_bar()
                .flex_wrap()
                .child(
                    div().flex_1().min_w(px(theme::CHECK_LOG_FIND_WIDTH_PX)).child(
                        text_input(
                            WORKTREES_FIND_ID,
                            props.model.query(),
                            copy::WORKTREES_FIND_PLACEHOLDER,
                            edit_action(on_action, WorktreeModalAction::Query),
                        )
                        .on_enter_action(on_action, WorktreeModalAction::OpenSelected),
                    ),
                )
                .child(button(
                    ButtonKind::Secondary,
                    WORKTREES_PRUNE_ID,
                    copy::WORKTREES_PRUNE_STALE,
                    press_if(
                        stale,
                        action_click(
                            on_action,
                            WorktreeModalAction::Manage(ManagementAction::PruneWorktrees),
                        ),
                    ),
                ))
                .child(button(
                    ButtonKind::Primary,
                    WORKTREES_NEW_ID,
                    copy::WORKTREES_NEW,
                    press(action_click(on_action, WorktreeModalAction::OpenCreate)),
                )),
        )
        .child(
            modal_bar()
                .flex_wrap()
                .child(toggle_chip(
                    WORKTREES_FILTER_ALL_ID,
                    copy::WORKTREES_FILTER_ALL.to_owned(),
                    filter.is_none(),
                    true,
                    action_click(on_action, WorktreeModalAction::Filter(None)),
                ))
                .children(chips),
        )
        .children(props.model.create().map(|_| create_row(props, on_action)))
        .children(create_notice(props, on_action))
        .children(props.confirmation.as_ref().map(|text| {
            modal_confirmation(
                text,
                props.consequence,
                Box::new(action_click(
                    on_action,
                    WorktreeModalAction::Manage(ManagementAction::Confirm),
                )),
                Box::new(action_click(
                    on_action,
                    WorktreeModalAction::Manage(ManagementAction::Cancel),
                )),
            )
        }))
}

fn create_row(props: &WorktreesModal<'_>, on_action: &WorktreesHandler) -> Div {
    let palette = theme::palette();
    let draft = props.model.create();
    let existing = draft.is_some_and(|draft| draft.existing);
    let branch = draft.map_or("", |draft| draft.branch.as_str());
    let from = draft.map_or("", |draft| draft.from.as_str());
    modal_bar()
        .child(toggle_chip(
            WORKTREES_CREATE_MODE_NEW_ID,
            copy::WORKTREES_CREATE_NEW_BRANCH.to_owned(),
            !existing,
            true,
            action_click(on_action, WorktreeModalAction::CreateExisting(false)),
        ))
        .child(toggle_chip(
            WORKTREES_CREATE_MODE_EXISTING_ID,
            copy::WORKTREES_CREATE_EXISTING_BRANCH.to_owned(),
            existing,
            true,
            action_click(on_action, WorktreeModalAction::CreateExisting(true)),
        ))
        .child(
            div().w(px(theme::WORKTREES_BRANCH_WIDTH_PX)).flex_none().child(
                text_input(
                    WORKTREES_CREATE_BRANCH_ID,
                    branch,
                    copy::WORKTREES_CREATE_BRANCH_PLACEHOLDER,
                    edit_action(on_action, WorktreeModalAction::CreateBranch),
                )
                .on_enter_action(on_action, WorktreeModalAction::SubmitCreate),
            ),
        )
        .children((!existing).then(|| {
            div().w(px(theme::WORKTREES_BRANCH_WIDTH_PX)).flex_none().child(
                text_input(
                    WORKTREES_CREATE_FROM_ID,
                    from,
                    copy::WORKTREES_CREATE_FROM_PLACEHOLDER,
                    edit_action(on_action, WorktreeModalAction::CreateFrom),
                )
                .on_enter_action(on_action, WorktreeModalAction::SubmitCreate),
            )
        }))
        .children(props.derived_path.as_ref().map(|path| {
            layout::flexible().truncate().child(mono_text(
                format!(
                    "{} {}",
                    copy::WORKTREES_CREATE_PATH_LABEL,
                    middle_ellipsis(&copy::home_relative(path), theme::WORKTREES_PATH_MAX_CHARS)
                ),
                palette.text_muted,
            ))
        }))
        .child(button(
            ButtonKind::Primary,
            WORKTREES_CREATE_SUBMIT_ID,
            copy::WORKTREES_CREATE_SUBMIT,
            press_if(
                !branch.trim().is_empty() && !props.model.adding() && props.holder.is_none(),
                action_click(on_action, WorktreeModalAction::SubmitCreate),
            ),
        ))
        .child(button(
            ButtonKind::Ghost,
            WORKTREES_CREATE_CANCEL_ID,
            copy::CANCEL,
            press(action_click(on_action, WorktreeModalAction::CloseCreate)),
        ))
}

fn create_notice(props: &WorktreesModal<'_>, on_action: &WorktreesHandler) -> Option<Div> {
    props.model.create()?;
    let held = props.holder.as_ref();
    let line = held.map(|notice| notice.line.as_str()).or_else(|| props.model.refusal())?;
    let open = held.and_then(|notice| notice.open).map(|index| {
        button(
            ButtonKind::Secondary,
            WORKTREES_CREATE_OPEN_ID,
            copy::OPEN_THAT_WORKTREE,
            press(action_click(
                on_action,
                WorktreeModalAction::Manage(ManagementAction::OpenWorktree(index)),
            )),
        )
    });
    let sentence = layout::flexible()
        .type_secondary()
        .text_color(rgb(theme::palette().danger))
        .child(line.to_owned());
    Some(modal_bar().child(sentence).children(open))
}

fn body(props: &WorktreesModal<'_>, on_action: &WorktreesHandler) -> Div {
    if props.rows.is_empty() {
        return modal_empty(props.empty_line, WORKTREES_EMPTY_SELECTOR);
    }
    v_flex().flex_1().min_h_0().child(column_header()).child(list(props, on_action))
}

fn grid_row() -> Div {
    layout::inline(px(theme::SPACE_12_PX))
        .h(px(theme::sized(theme::WORKTREES_ROW_HEIGHT_PX)))
        .px(px(theme::SPACE_12_PX))
        .type_secondary()
}

fn column_header() -> Div {
    let palette = theme::palette();
    let label = |text: &'static str| meta_text(text).truncate();
    grid_row()
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(fixed_column(theme::WORKTREES_MARK_WIDTH_PX))
        .child(
            fixed_column(theme::WORKTREES_NAME_WIDTH_PX).child(label(copy::WORKTREES_COLUMN_NAME)),
        )
        .child(layout::flexible().child(label(copy::WORKTREES_COLUMN_PATH)))
        .child(
            fixed_column(theme::WORKTREES_BRANCH_WIDTH_PX)
                .child(label(copy::WORKTREES_COLUMN_BRANCH)),
        )
        .child(
            fixed_column(theme::WORKTREES_CHANGES_WIDTH_PX)
                .child(label(copy::WORKTREES_COLUMN_CHANGES)),
        )
        .child(fixed_column(theme::WORKTREE_OVERLAP_MARK_WIDTH_PX))
}

fn list(props: &WorktreesModal<'_>, on_action: &WorktreesHandler) -> Stateful<Div> {
    let total = props.rows.len();
    let window = scrolled_rows(props.scroll, total, theme::sized(theme::WORKTREES_ROW_HEIGHT_PX));
    let rows = window
        .clone()
        .filter_map(|position| {
            Some(match props.rows.get(position)? {
                WorktreeListRow::Header(group, count) => group_header(*group, *count),
                WorktreeListRow::Entry(index) => {
                    let entry = props.entries.iter().find(|entry| entry.index == *index)?;
                    entry_row(entry, props.model.is_selected(entry), on_action)
                }
            })
        })
        .collect();
    virtual_list(
        WORKTREES_LIST_ID,
        props.scroll,
        total,
        window,
        theme::sized(theme::WORKTREES_ROW_HEIGHT_PX),
        rows,
    )
    .flex_1()
    .min_w_0()
}

fn group_header(group: WorktreeGroup, count: usize) -> AnyElement {
    let palette = theme::palette();
    grid_row()
        .id(worktrees_header_id(group.slug()))
        .gap(px(theme::SPACE_8_PX))
        .text_color(rgb(palette.text_muted))
        .child(status_dot(group.color()))
        .child(group.label())
        .child(mono_text(count.to_string(), palette.text_faint))
        .into_any_element()
}

fn stopping(
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        cx.stop_propagation();
        handler(event, window, cx)
    }
}

fn entry_actions(entry: &WorktreeEntry, selected: bool, on_action: &WorktreesHandler) -> Div {
    let index = entry.index;
    let removable = entry.remove_refusal.is_none();
    div()
        .absolute()
        .right(px(theme::SPACE_12_PX))
        .flex()
        .items_center()
        .gap(px(theme::SPACE_4_PX))
        .bg(rgb(theme::palette().wash_hover))
        .when(!selected, |actions| {
            actions.invisible().group_hover(ROW_GROUP, |hover| hover.visible())
        })
        .child(button(
            ButtonKind::Ghost,
            worktrees_action_id(index, WORKTREE_ACTION_OPEN),
            copy::WORKTREES_OPEN,
            press_if(
                !entry.registration_only,
                stopping(action_click(
                    on_action,
                    WorktreeModalAction::Manage(ManagementAction::OpenWorktree(index)),
                )),
            ),
        ))
        .child(button(
            ButtonKind::Ghost,
            worktrees_action_id(index, WORKTREE_ACTION_REVEAL),
            copy::WORKTREES_REVEAL,
            press_if(
                !entry.registration_only,
                stopping(action_click(on_action, WorktreeModalAction::Reveal(index))),
            ),
        ))
        .child(button(
            ButtonKind::Danger,
            worktrees_action_id(index, WORKTREE_ACTION_REMOVE),
            if entry.registration_only {
                copy::WORKTREE_REMOVE_REGISTRATION
            } else {
                copy::WORKTREES_REMOVE
            },
            press_if(
                removable,
                stopping(action_click(
                    on_action,
                    WorktreeModalAction::Manage(ManagementAction::RemoveWorktree(index)),
                )),
            ),
        ))
        .children(entry.leased.then(|| {
            button(
                ButtonKind::Ghost,
                worktrees_action_id(index, WORKTREE_ACTION_STOP_AGENT),
                copy::LEASE_BREAK,
                press(stopping(action_click(
                    on_action,
                    WorktreeModalAction::Manage(ManagementAction::BreakLease(index)),
                ))),
            )
        }))
        .children((removable && entry.dirty()).then(|| {
            button(
                ButtonKind::Danger,
                worktrees_action_id(index, WORKTREE_ACTION_FORCE),
                copy::WORKTREE_FORCE_REMOVE,
                press(stopping(action_click(
                    on_action,
                    WorktreeModalAction::Manage(ManagementAction::ForceRemoveWorktree(index)),
                ))),
            )
        }))
}

fn changes_cell(entry: &WorktreeEntry) -> Div {
    let palette = theme::palette();
    let (text, color) = match entry.changes {
        None => (copy::WORKTREES_CHANGES_UNKNOWN.to_owned(), palette.text_faint),
        Some(0) => (copy::WORKTREES_CLEAN_MARKER.to_owned(), palette.success),
        Some(count) => (copy::worktrees_changes(count), palette.warning),
    };
    fixed_column(theme::WORKTREES_CHANGES_WIDTH_PX).truncate().text_color(rgb(color)).child(text)
}

fn entry_row(entry: &WorktreeEntry, selected: bool, on_action: &WorktreesHandler) -> AnyElement {
    let palette = theme::palette();
    grid_row()
        .relative()
        .child(fixed_column(theme::WORKTREES_MARK_WIDTH_PX).child(status_dot(entry.group.color())))
        .child(fixed_column(theme::WORKTREES_NAME_WIDTH_PX).truncate().child(entry.name.clone()))
        .child(
            div()
                .id(worktrees_action_id(entry.index, WORKTREE_CELL_PATH))
                .flex_1()
                .min_w_0()
                .truncate()
                .child(mono_text(
                    middle_ellipsis(
                        &copy::home_relative(&entry.path),
                        theme::WORKTREES_PATH_MAX_CHARS,
                    ),
                    palette.text_muted,
                ))
                .hint(copy::home_relative(&entry.path)),
        )
        .child(
            fixed_column(theme::WORKTREES_BRANCH_WIDTH_PX)
                .truncate()
                .text_color(rgb(palette.text_faint))
                .child(entry.branch.clone()),
        )
        .child(changes_cell(entry))
        .child(worktree_overlap_mark(&entry.path, entry.overlap_hint.as_deref()))
        .child(entry_actions(entry, selected, on_action))
        .id(worktrees_row_id(entry.index))
        .on_mouse_down(MouseButton::Right, {
            let menu = Rc::clone(on_action);
            let index = entry.index;
            let available = entry.menu;
            move |event: &MouseDownEvent, _, cx| {
                if available {
                    menu(
                        WorktreeModalAction::Manage(ManagementAction::WorktreeMenu(
                            index,
                            event.position,
                        )),
                        cx,
                    )
                }
            }
        })
        .group(ROW_GROUP)
        .when(selected, |row| row.bg(rgb(palette.wash_hover)))
        .hover(|row| row.bg(rgb(palette.wash_hover)))
        .into_any_element()
}

fn footer(props: &WorktreesModal<'_>) -> Div {
    let shown = props.model.visible(props.entries).len();
    modal_footer()
        .flex()
        .gap_3()
        .child(copy::worktrees_shown(shown, props.entries.len()))
        .child(div().flex_1())
        .child(copy::WORKTREES_KEY_HINT)
}
