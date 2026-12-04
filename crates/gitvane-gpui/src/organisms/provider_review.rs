use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, ScrollHandle, SharedString, Stateful,
    Window, div, px, relative, rgb,
};

use super::commit_graph::CardHover;
use crate::atoms::{
    ActionHandler, BadgeTone, IconButtonKind, IconName, IconSize, SurfaceVariant, TooltipExt,
    action_click, back_action, badge, control_button, heading, icon, icon_button, markdown_text,
    meta_text, mono_text, muted_text, press, press_if, scrolled_rows, side_card, skeleton_line,
    surface, text_action, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    NODE_CANVAS_MORE_STACKS_ID, REVIEW_BACK_ID, REVIEW_COPY_LINK_ID, REVIEW_COPY_OID_ID,
    REVIEW_COPY_OID_MENU_ID, REVIEW_DESCRIPTION_EMPTY_SELECTOR, REVIEW_DESCRIPTION_ID,
    REVIEW_DESCRIPTION_OVERFLOW_ID, REVIEW_DESCRIPTION_TOGGLE_ID, REVIEW_DETAILS_FETCHED_ID,
    REVIEW_DETAILS_MERGEABILITY_ID, REVIEW_DETAILS_SELECTOR, REVIEW_FILES_EMPTY_SELECTOR,
    REVIEW_HEADER_SELECTOR, REVIEW_LOADING_SELECTOR, REVIEW_MARK_BAR_SELECTOR,
    REVIEW_MARK_TOGGLE_ID, REVIEW_MODE_CONSTELLATION_ID, REVIEW_MODE_FILES_ID, REVIEW_MORE_ID,
    REVIEW_NEXT_FILE_ID, REVIEW_NOTICE_SELECTOR, REVIEW_OPEN_PROVIDER_ID, REVIEW_PREVIEW_CARD_KEY,
    REVIEW_PREVIOUS_FILE_ID, REVIEW_PROGRESS_SELECTOR, REVIEW_REFRESH_ID, REVIEW_ROOT_SELECTOR,
    REVIEW_SELECT_FILE_SELECTOR, REVIEW_STATUS_SELECTOR, REVIEW_TREE_LIST_ID, REVIEW_TREE_SELECTOR,
    REVIEW_UNAVAILABLE_SELECTOR, review_directory_id, review_file_id,
};
use crate::model::{
    BranchSide, DraftRecoveryAction, FileStats, LineCounts, PillView, ReviewAvailability,
    ReviewHeader, ReviewMode, ReviewRow, ReviewSideTab, ReviewVerdict, TooltipCard,
};
use crate::molecules::{
    DropdownAlign, ReviewHeaderControls, ThreadIntent, changed_file_row, clamped_content,
    directory_row, dropdown_host, empty_state, file_stat_cells, icon_empty_state,
    inspector_field_row, inspector_mono_field_row, keyed_hover, labelled_row, menu_row, mode_pill,
    review_header_controls, review_mark_toggle, section_caption, timeline_rows,
};
use crate::organisms::review_side_pane::{ReviewSide, review_side_pane};
use crate::organisms::review_summary::{mergeability, review_summary};
use crate::theme;
use gpui_base::v_flex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewAction {
    CopyBranch(BranchSide),
    Back,
    Refresh,
    OpenProvider,
    CopyOid,
    CopyLink,
    Preview,
    ConfirmInstallPreviewRuntime,
    CancelInstallPreviewRuntime,
    DownloadPatch,
    SetOverflow(bool),
    SelectFile(usize),
    ToggleReviewed,
    ToggleDirectory(String),
    PreviousFile,
    NextFile,
    DiffHunk { forward: bool },
    StepThread { forward: bool },
    OpenSubmit(ReviewVerdict),
    SubmitReview,
    CancelSubmit,
    TypeBody(String),
    SelectSideTab(ReviewSideTab),
    RevealThread(usize),
    OpenCheck(String),
    JumpToCheckError(String),
    OpenCheckUrl(String),
    RerunCheckJob(String),
    ConfirmRerunCheckJob,
    CancelRerunCheckJob,
    CloseCheckLog,
    OpenCheckLogUrl,
    OpenCheckLogFind,
    CloseCheckLogFind,
    NextCheckLogError,
    PreviousCheckLogError,
    ToggleCheckLogWrap,
    ToggleCheckLogTimestamps,
    CollapseCheckLogGroups(bool),
    ToggleCheckLogGroup(usize),
    SelectCheckLogGroup(usize),
    SetMode(ReviewMode),
    SaveDraftComment,
    CancelDraftComment,
    BeginDraftEdit(usize),
    TypeDraftEdit(String),
    CancelDraftEdit,
    SelectVerdict(ReviewVerdict),
    DeleteDraftComment(usize),
    RecoverDraft(DraftRecoveryAction),
    ShowMoreStacks,
    ToggleDescription,
    DescriptionOverflow(bool),
    ToggleNode,
    Zoom(isize),
    Fit,
    MarkRead,
    StackNeighbour(isize),
    ToggleGroups,
    SelectGroup(usize),
    OpenStackLayer(usize),
    Thread(ThreadIntent),
    SubmitThreadCompose,
    CancelThreadCompose,
}

pub type ReviewHandler = ActionHandler<ReviewAction>;

pub struct ReviewGutters {
    pub tree: Stateful<Div>,
    pub side: Stateful<Div>,
}

pub struct VerdictControl {
    pub verdict: ReviewVerdict,
    pub blocked: Option<&'static str>,
}

pub struct ReviewWorkspace<'a> {
    pub header: Option<&'a ReviewHeader>,
    pub title: SharedString,
    pub repository: &'a str,
    pub state: Option<&'a PillView>,
    pub availability: ReviewAvailability,
    pub loading: bool,
    pub overflow_open: bool,
    pub tree_width: f32,
    pub side_width: f32,
    pub rows: &'a [ReviewRow],
    pub file_count: usize,
    pub file_total: Option<u64>,
    pub changed_total: Option<u64>,
    pub files_empty: bool,
    pub selected: Option<usize>,
    pub mode: ReviewMode,
    pub step_selected: Option<usize>,
    pub step_count: usize,
    pub mode_status: Option<SharedString>,
    pub hidden_stacks: Option<usize>,
    pub tree_scroll: &'a ScrollHandle,
    pub marks_available: bool,
    pub selected_reviewed: Option<bool>,
    pub marks_saving: bool,
    pub reviewed_count: usize,
    pub notice: Option<&'static str>,
    pub preview_block: Option<&'static str>,
    pub preview_hover: Option<&'a CardHover>,
    pub patch_block: Option<&'static str>,
    pub credential_pending: bool,
    pub diff_focused: bool,
    pub totals: LineCounts,
    pub side: ReviewSide<'a>,
}

fn ready(props: &ReviewWorkspace<'_>) -> bool {
    props.availability == ReviewAvailability::Ready
}

fn gated_tooltip(
    props: &ReviewWorkspace<'_>,
    label: &'static str,
    blocked: Option<&'static str>,
) -> (bool, &'static str) {
    if !ready(props) {
        return (false, copy::REVIEW_LOADING);
    }
    match blocked {
        Some(reason) => (false, reason),
        None => (true, label),
    }
}

pub(super) fn action_button(
    id: impl Into<gpui::ElementId> + ToString,
    glyph: IconName,
    label: &'static str,
    (enabled, tooltip): (bool, &'static str),
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let selector = id.to_string();
    control_button(id, glyph, Some(label.into()), tooltip.into(), press_if(enabled, on_click))
        .h(px(theme::REVIEW_ACTION_BUTTON_HEIGHT_PX))
        .debug_selector(move || selector.clone())
        .into_any_element()
}

pub(super) fn action_group(buttons: impl IntoIterator<Item = AnyElement>) -> Div {
    div().flex().items_center().gap(px(theme::REVIEW_ACTION_GROUP_GAP_PX)).children(buttons)
}

fn hairline() -> Div {
    div()
        .flex_none()
        .w(px(theme::PANEL_BORDER_PX))
        .h(px(theme::REVIEW_ACTION_HAIRLINE_HEIGHT_PX))
        .bg(rgb(theme::palette().border))
}

pub(super) fn grouped_actions(groups: impl IntoIterator<Item = Div>) -> Div {
    let row = div().flex().flex_none().items_center().gap(px(theme::REVIEW_ACTION_GROUP_GAP_PX));
    groups
        .into_iter()
        .enumerate()
        .fold(row, |row, (index, group)| row.children((index > 0).then(hairline)).child(group))
}

fn overflow_menu(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    let has_link = props.header.is_some_and(|header| !header.web_url.is_empty());
    let panel = props.overflow_open.then(|| {
        v_flex()
            .child(menu_row(
                REVIEW_COPY_OID_MENU_ID,
                copy::REVIEW_COPY_OID,
                false,
                press_if(ready(props), action_click(on_action, ReviewAction::CopyOid)),
            ))
            .child(menu_row(
                REVIEW_COPY_LINK_ID,
                copy::REVIEW_COPY_LINK,
                false,
                press_if(has_link, action_click(on_action, ReviewAction::CopyLink)),
            ))
            .child(menu_row(
                REVIEW_OPEN_PROVIDER_ID,
                copy::REVIEW_OPEN_BROWSER,
                false,
                press_if(has_link, action_click(on_action, ReviewAction::OpenProvider)),
            ))
            .child(menu_row(
                REVIEW_REFRESH_ID,
                copy::REVIEW_REFRESH,
                false,
                press_if(!props.loading, action_click(on_action, ReviewAction::Refresh)),
            ))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    let trigger = control_button(
        REVIEW_MORE_ID,
        IconName::Ellipsis,
        None,
        copy::REVIEW_MORE.into(),
        press_if(
            ready(props),
            action_click(on_action, ReviewAction::SetOverflow(!props.overflow_open)),
        ),
    )
    .h(px(theme::REVIEW_ACTION_BUTTON_HEIGHT_PX))
    .debug_selector(|| REVIEW_MORE_ID.to_owned());
    dropdown_host(
        REVIEW_MORE_ID,
        trigger,
        panel,
        theme::MENU_WIDTH_PX,
        DropdownAlign::End,
        move |_, _, cx| dismiss(ReviewAction::SetOverflow(false), cx),
    )
}

fn step_bounds(props: &ReviewWorkspace<'_>) -> (bool, bool) {
    match props.mode {
        ReviewMode::Files => (
            props.selected.is_none_or(|index| index == 0),
            props.selected.is_none_or(|index| index + 1 >= props.file_count),
        ),
        ReviewMode::Constellation => (
            props.step_count == 0 || props.step_selected == Some(0),
            props.step_count == 0
                || props.step_selected.is_some_and(|index| index + 1 >= props.step_count),
        ),
    }
}

fn step_labels(mode: ReviewMode) -> (&'static str, &'static str) {
    match mode {
        ReviewMode::Files => (copy::REVIEW_PREVIOUS_FILE, copy::REVIEW_NEXT_FILE),
        ReviewMode::Constellation => (copy::CONSTELLATION_PREVIOUS, copy::CONSTELLATION_NEXT),
    }
}

fn actions(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    let (at_start, at_end) = step_bounds(props);
    let (previous_label, next_label) = step_labels(props.mode);
    let step = |id: &'static str,
                glyph: IconName,
                label: &'static str,
                at_limit: bool,
                action: ReviewAction| {
        let (enabled, tooltip) = gated_tooltip(props, label, at_limit.then_some(label));
        icon_button(
            id,
            glyph,
            tooltip,
            IconButtonKind::Chrome,
            press_if(enabled, action_click(on_action, action)),
        )
        .into_any_element()
    };
    let controls = review_header_controls(
        &ReviewHeaderControls {
            preview: gated_tooltip(props, copy::REVIEW_PREVIEW, props.preview_block),
            patch: gated_tooltip(props, copy::REVIEW_PATCH_DOWNLOAD, props.patch_block),
            credential_pending: props.credential_pending,
        },
        action_click(on_action, ReviewAction::Preview),
        props.preview_hover.map(|hover| keyed_hover(hover, REVIEW_PREVIEW_CARD_KEY)),
        action_click(on_action, ReviewAction::DownloadPatch),
    );
    grouped_actions([
        controls,
        action_group([
            step(
                REVIEW_PREVIOUS_FILE_ID,
                IconName::ChevronUp,
                previous_label,
                at_start,
                ReviewAction::PreviousFile,
            ),
            step(
                REVIEW_NEXT_FILE_ID,
                IconName::ChevronDown,
                next_label,
                at_end,
                ReviewAction::NextFile,
            ),
            overflow_menu(props, on_action).into_any_element(),
        ]),
    ])
}

fn mode_switch(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    let pill = |id: &'static str, label: &'static str, mode: ReviewMode| {
        mode_pill(
            id,
            label,
            props.mode == mode,
            action_click(on_action, ReviewAction::SetMode(mode)),
        )
        .debug_selector(|| id.to_owned())
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(pill(REVIEW_MODE_FILES_ID, copy::REVIEW_MODE_FILES, ReviewMode::Files))
        .child(pill(
            REVIEW_MODE_CONSTELLATION_ID,
            copy::REVIEW_MODE_CONSTELLATION,
            ReviewMode::Constellation,
        ))
}

fn pills(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    let row = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .children(ready(props).then(|| mode_switch(props, on_action)));
    match props.header {
        Some(header) => row
            .child(badge(header.state, header.state_tone))
            .children(header.draft.then(|| badge(copy::PR_DRAFT, BadgeTone::Neutral)))
            .children(header.from_fork.then(|| badge(copy::REVIEW_FORK, BadgeTone::Neutral))),
        None => row.children(props.state.map(|pill| badge(pill.label.clone(), pill.tone))),
    }
}

fn meta_row(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    let row = div()
        .flex()
        .items_center()
        .gap_3()
        .h(px(theme::REVIEW_HEADER_META_HEIGHT_PX))
        .child(muted_text(SharedString::from(props.repository.to_owned())));
    match props.header {
        Some(header) => row.child(
            control_button(
                REVIEW_COPY_OID_ID,
                IconName::Copy,
                Some(SharedString::from(header.head_short.clone())),
                copy::REVIEW_COPY_OID.into(),
                press(action_click(on_action, ReviewAction::CopyOid)),
            )
            .debug_selector(|| REVIEW_COPY_OID_ID.to_owned()),
        ),
        None => row,
    }
}

fn header(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    review_header(
        props.title.clone(),
        action_click(on_action, ReviewAction::Back),
        pills(props, on_action),
        actions(props, on_action),
        meta_row(props, on_action),
    )
}

pub(super) fn review_header(
    title: SharedString,
    on_back: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    pills: Div,
    actions: Div,
    meta: Div,
) -> Div {
    div()
        .debug_selector(|| REVIEW_HEADER_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_none()
        .h(px(theme::REVIEW_HEADER_HEIGHT_PX))
        .py(px(theme::REVIEW_HEADER_PADDING_Y_PX))
        .px(px(theme::PANEL_PADDING_X_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .h(px(theme::REVIEW_HEADER_TITLE_HEIGHT_PX))
                .child(back_action(REVIEW_BACK_ID, copy::REVIEW_BACK, press(on_back)))
                .child(heading(title).text_base().flex_1().min_w_0().truncate())
                .child(pills)
                .child(actions),
        )
        .child(meta)
}

fn progress_line(active: bool) -> Div {
    div()
        .debug_selector(|| REVIEW_PROGRESS_SELECTOR.to_owned())
        .flex_none()
        .h(px(theme::REVIEW_PROGRESS_LINE_HEIGHT_PX))
        .w_full()
        .children(active.then(|| {
            div()
                .h_full()
                .w(relative(theme::REVIEW_PROGRESS_LINE_FRACTION))
                .bg(rgb(theme::palette().accent))
        }))
}

fn tree_row(row: &ReviewRow, props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> AnyElement {
    match row {
        ReviewRow::File { index, depth, label, entry, reviewed, hotspot, unresolved } => {
            changed_file_row(
                review_file_id(*index),
                label.clone(),
                *depth,
                entry,
                props.selected == Some(*index),
                None,
                action_click(on_action, ReviewAction::SelectFile(*index)),
            )
            .children(
                unresolved
                    .map(|count| badge(copy::review_file_unresolved(count), BadgeTone::Accent)),
            )
            .children(
                hotspot.map(|count| badge(copy::review_hotspot_badge(count), BadgeTone::Warning)),
            )
            .children(props.marks_available.then(|| reviewed_check(*reviewed)))
            .into_any_element()
        }
        ReviewRow::Directory { path, label, depth, files, reviewed, collapsed } => directory_row(
            review_directory_id(path),
            label.clone(),
            *depth,
            *files,
            props.marks_available.then_some(*reviewed),
            *collapsed,
            action_click(on_action, ReviewAction::ToggleDirectory(path.clone())),
        )
        .into_any_element(),
    }
}

fn reviewed_check(reviewed: bool) -> Div {
    div()
        .flex_none()
        .w(px(IconSize::Nav.px()))
        .children(reviewed.then(|| icon(IconName::Check, theme::palette().success)))
}

fn reviewed_bar(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Option<Div> {
    props.selected?;
    let (available, on) = match props.selected_reviewed {
        Some(reviewed) => (true, reviewed),
        None => (false, false),
    };
    let bar = div()
        .debug_selector(|| REVIEW_MARK_BAR_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .items_center()
        .justify_end()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .h(px(theme::ROW_H_PX))
        .child(review_mark_toggle(
            REVIEW_MARK_TOGGLE_ID,
            on,
            available && !props.marks_saving,
            (!available).then_some(copy::REVIEW_MARK_UNAVAILABLE),
            action_click(on_action, ReviewAction::ToggleReviewed),
        ));
    Some(bar)
}

fn tree_rows_in_window(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Vec<AnyElement> {
    let window = scrolled_rows(props.tree_scroll, props.rows.len(), theme::REF_ROW_HEIGHT_PX);
    props
        .rows
        .iter()
        .skip(window.start)
        .take(window.len())
        .map(|row| tree_row(row, props, on_action))
        .collect()
}

pub(super) fn pane(width: f32) -> Div {
    surface(SurfaceVariant::Island).flex_none().w(px(width)).min_h_0()
}

fn tree_header(props: &ReviewWorkspace<'_>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .h(px(theme::TREE_HEADER_HEIGHT_PX))
        .px(px(theme::PANEL_PADDING_X_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .text_size(px(theme::TREE_TITLE_TEXT_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .child(copy::REVIEW_TAB_FILES),
        )
        .child(meta_text(copy::review_tree_progress(props.file_count, props.changed_total)))
}

fn tree(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    pane(props.tree_width)
        .debug_selector(|| REVIEW_TREE_SELECTOR.to_owned())
        .child(tree_header(props))
        .child(virtual_list(
            REVIEW_TREE_LIST_ID,
            props.tree_scroll,
            props.rows.len(),
            scrolled_rows(props.tree_scroll, props.rows.len(), theme::REF_ROW_HEIGHT_PX),
            theme::REF_ROW_HEIGHT_PX,
            tree_rows_in_window(props, on_action),
        ))
}

fn description_section(header: &ReviewHeader, on_action: &ReviewHandler) -> Div {
    let Some(text) = &header.description else {
        return v_flex().gap_1().child(section_caption(copy::REVIEW_SIDE_DESCRIPTION, None)).child(
            icon_empty_state(
                IconName::File,
                copy::REVIEW_NO_DESCRIPTION,
                REVIEW_DESCRIPTION_EMPTY_SELECTOR,
            ),
        );
    };
    let toggle_label = if header.description_expanded {
        copy::REVIEW_DESCRIPTION_SHOW_LESS
    } else {
        copy::REVIEW_DESCRIPTION_SHOW_MORE
    };
    v_flex()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_caption(copy::REVIEW_SIDE_DESCRIPTION, None))
                .children(header.description_overflows.then(|| {
                    text_action(
                        REVIEW_DESCRIPTION_TOGGLE_ID,
                        toggle_label,
                        press(action_click(on_action, ReviewAction::ToggleDescription)),
                    )
                })),
        )
        .child(
            side_card()
                .px(px(theme::REVIEW_CARD_PADDING_X_PX))
                .py(px(theme::REVIEW_CARD_PADDING_Y_PX))
                .child(clamped_content(
                    div().text_sm().child(markdown_text(REVIEW_DESCRIPTION_ID, text.clone())),
                    ElementId::from(format!(
                        "{REVIEW_DESCRIPTION_OVERFLOW_ID}-{}",
                        header.head_oid
                    )),
                    header.description_overflows,
                    header.description_expanded,
                    {
                        let on_action = Rc::clone(on_action);
                        move |overflows, cx| {
                            on_action(ReviewAction::DescriptionOverflow(overflows), cx)
                        }
                    },
                )),
        )
}

fn files_row(count: u64, totals: Option<LineCounts>) -> Div {
    let stats =
        totals.map(|counts| file_stat_cells(FileStats::Ready(counts))).into_iter().flatten();
    labelled_row(
        copy::REVIEW_DETAIL_FILES,
        div()
            .flex()
            .gap(px(theme::REVIEW_DETAIL_VALUE_GAP_PX))
            .child(mono_text(count.to_string(), theme::palette().text))
            .children(stats.map(|(text, color)| mono_text(text, color))),
    )
}

fn base_row(branch: &str, short: &str) -> Div {
    let palette = theme::palette();
    labelled_row(
        copy::REVIEW_DETAIL_BASE,
        div()
            .flex()
            .gap(px(theme::REVIEW_DETAIL_VALUE_GAP_PX))
            .child(mono_text(branch.to_owned(), palette.text))
            .child(mono_text(copy::review_base_commit(short), palette.text_faint)),
    )
}

fn fetched_row(header: &ReviewHeader) -> Div {
    labelled_row(
        copy::REVIEW_SIDE_FETCHED,
        div()
            .id(REVIEW_DETAILS_FETCHED_ID)
            .min_w_0()
            .truncate()
            .card_hint(
                TooltipCard::titled(header.fetched_absolute.clone())
                    .row(copy::REVIEW_SIDE_FETCHED, header.fetched.clone()),
            )
            .child(mono_text(header.fetched.clone(), theme::palette().text)),
    )
}

fn details(header: &ReviewHeader, totals: LineCounts) -> Div {
    let mergeability_row =
        header.summary.as_ref().and_then(|summary| summary.mergeability.as_ref()).map(|view| {
            labelled_row(
                copy::REVIEW_DETAIL_MERGEABILITY,
                mergeability(REVIEW_DETAILS_MERGEABILITY_ID, view),
            )
        });
    let rows = [
        Some(inspector_mono_field_row(copy::REVIEW_DETAIL_BRANCHES, header.source_branch.clone())),
        header.base_short.as_deref().map(|short| base_row(&header.target_branch, short)),
        header.changed_files.map(|count| files_row(count, header.files_complete.then_some(totals))),
        header
            .commit_count
            .map(|count| inspector_field_row(copy::REVIEW_DETAIL_COMMITS, count.to_string(), None)),
        Some(fetched_row(header)),
        mergeability_row,
    ];
    let rows: Vec<Div> = rows.into_iter().flatten().collect();
    let count = rows.len();
    let card = side_card().debug_selector(|| REVIEW_DETAILS_SELECTOR.to_owned()).children(
        rows.into_iter().enumerate().map(|(index, row)| {
            row.px(px(theme::REVIEW_DETAIL_ROW_PADDING_X_PX))
                .py(px(theme::REVIEW_DETAIL_ROW_PADDING_Y_PX))
                .when(index > 0, |row| {
                    row.border_t_1().border_color(rgb(theme::palette().panel_border))
                })
        }),
    );
    v_flex().gap_1().child(section_caption(copy::REVIEW_SIDE_DETAILS, Some(count))).child(card)
}

fn overview(header: &ReviewHeader, totals: LineCounts, on_action: &ReviewHandler) -> Div {
    v_flex()
        .gap(px(theme::REVIEW_BODY_GAP_PX))
        .px(px(theme::REVIEW_BODY_PADDING_X_PX))
        .pt(px(theme::REVIEW_BODY_PADDING_TOP_PX))
        .pb(px(theme::REVIEW_BODY_PADDING_BOTTOM_PX))
        .child(description_section(header, on_action))
        .child(details(header, totals))
        .children((!header.timeline.is_empty()).then(|| {
            v_flex()
                .gap_1()
                .child(section_caption(copy::REVIEW_SIDE_TIMELINE, Some(header.timeline.len())))
                .child(timeline_rows(&header.timeline))
        }))
}

pub(super) fn skeleton_column(lines: usize) -> Div {
    (0..lines).fold(v_flex().gap_2().p_3(), |column, index| {
        column.child(skeleton_line(
            theme::REVIEW_SKELETON_WIDTHS[index % theme::REVIEW_SKELETON_WIDTHS.len()],
        ))
    })
}

fn centre(props: &ReviewWorkspace<'_>, diff: Div, on_action: &ReviewHandler) -> Div {
    let column =
        surface(SurfaceVariant::Island).flex_1().min_w(px(theme::COLUMN_MIN_WIDTH_PX)).min_h_0();
    if props.file_count == 0 {
        return column.children(props.files_empty.then(|| {
            empty_state(copy::REVIEW_FILES_EMPTY, None, REVIEW_FILES_EMPTY_SELECTOR).p_3()
        }));
    }
    match (props.selected, props.notice) {
        (None, _) => column
            .child(empty_state(copy::REVIEW_SELECT_FILE, None, REVIEW_SELECT_FILE_SELECTOR).p_3()),
        (Some(_), Some(line)) => column
            .children(reviewed_bar(props, on_action))
            .child(empty_state(line, None, REVIEW_NOTICE_SELECTOR).p_3())
            .child(diff),
        (Some(_), None) => column.children(reviewed_bar(props, on_action)).child(diff),
    }
}

fn status_counts(props: &ReviewWorkspace<'_>) -> String {
    let counts = copy::review_status_counts(
        props.file_count,
        props.file_total,
        props.totals.additions,
        props.totals.deletions,
    );
    if props.marks_available {
        copy::review_status_with_progress(&counts, props.reviewed_count, props.file_count)
    } else {
        counts
    }
}

fn status_text(props: &ReviewWorkspace<'_>) -> SharedString {
    if let Some(status) = &props.mode_status {
        return status.clone();
    }
    match (props.availability, props.loading) {
        (ReviewAvailability::Loading, _) => SharedString::from(copy::REVIEW_LOADING),
        (ReviewAvailability::Unavailable, _) => SharedString::from(copy::REVIEW_STATUS_UNAVAILABLE),
        (ReviewAvailability::Ready, true) => SharedString::from(copy::REVIEW_STATUS_REFRESHING),
        (ReviewAvailability::Ready, false) => SharedString::from(status_counts(props)),
    }
}

pub(super) fn status_bar(text: SharedString) -> Div {
    div()
        .debug_selector(|| REVIEW_STATUS_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme::STATUS_BAR_HEIGHT_PX))
        .px(px(theme::PANEL_PADDING_X_PX))
        .border_t_1()
        .border_color(rgb(theme::palette().border))
        .text_size(px(theme::STATUS_BAR_TEXT_PX))
        .text_color(rgb(theme::palette().text_muted))
        .gap(px(theme::TOOLBAR_GAP_PX))
        .child(text)
}

fn panes(
    props: &ReviewWorkspace<'_>,
    diff: Div,
    gutters: ReviewGutters,
    on_action: &ReviewHandler,
) -> Div {
    let body = div().flex().flex_1().min_h_0().py(px(theme::ISLAND_GAP_PX));
    if props.diff_focused {
        return body.child(centre(props, diff, on_action));
    }
    match props.header {
        Some(header) => body
            .child(tree(props, on_action))
            .child(gutters.tree)
            .child(centre(props, diff, on_action))
            .child(gutters.side)
            .child(review_side_pane(
                props.side_width,
                &props.side,
                review_summary(header, on_action),
                overview(header, props.totals, on_action),
                on_action,
            )),
        None => loading_panes(props.tree_width, props.side_width, gutters),
    }
}

pub(super) fn loading_panes(tree_width: f32, side_width: f32, gutters: ReviewGutters) -> Div {
    div()
        .debug_selector(|| REVIEW_LOADING_SELECTOR.to_owned())
        .flex()
        .flex_1()
        .min_h_0()
        .py(px(theme::ISLAND_GAP_PX))
        .child(pane(tree_width).child(skeleton_column(theme::REVIEW_SKELETON_FILES)))
        .child(gutters.tree)
        .child(
            surface(SurfaceVariant::Island)
                .flex_1()
                .min_w(px(theme::COLUMN_MIN_WIDTH_PX))
                .child(skeleton_column(theme::REVIEW_SKELETON_DIFF_LINES)),
        )
        .child(gutters.side)
        .child(pane(side_width).child(skeleton_column(theme::REVIEW_SKELETON_SIDE_LINES)))
}

pub(super) fn unavailable_body() -> Div {
    div().flex().flex_1().min_h_0().p_3().child(empty_state(
        copy::REVIEW_UNAVAILABLE,
        None,
        REVIEW_UNAVAILABLE_SELECTOR,
    ))
}

pub(super) fn review_frame(header: Div, active: bool, body: Div, status: Div) -> Div {
    div()
        .debug_selector(|| REVIEW_ROOT_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .child(header)
        .child(progress_line(active))
        .child(body)
        .child(status)
}

pub fn review_workspace(
    props: &ReviewWorkspace<'_>,
    diff: Div,
    gutters: ReviewGutters,
    constellation: Option<Div>,
    on_action: &ReviewHandler,
) -> Div {
    let body = match constellation {
        Some(canvas) if props.availability != ReviewAvailability::Unavailable => {
            div().flex().flex_1().min_h_0().child(canvas)
        }
        _ if props.availability == ReviewAvailability::Unavailable => unavailable_body(),
        _ => panes(props, diff, gutters, on_action),
    };
    let more = props.hidden_stacks.filter(|hidden| *hidden > 0).map(|hidden| {
        text_action(
            NODE_CANVAS_MORE_STACKS_ID,
            copy::constellation_show_more_stacks(hidden),
            press(action_click(on_action, ReviewAction::ShowMoreStacks)),
        )
    });
    review_frame(
        header(props, on_action),
        props.loading || props.availability == ReviewAvailability::Loading,
        body,
        status_bar(status_text(props)).children(more),
    )
}
