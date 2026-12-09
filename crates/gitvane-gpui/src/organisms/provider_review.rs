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
    REVIEW_BACK_ID, REVIEW_CONVERSATION_COMMENT_ID, REVIEW_COPY_LINK_ID, REVIEW_COPY_OID_ID,
    REVIEW_COPY_OID_MENU_ID, REVIEW_DESCRIPTION_EMPTY_SELECTOR, REVIEW_DESCRIPTION_ID,
    REVIEW_DESCRIPTION_OVERFLOW_ID, REVIEW_DESCRIPTION_TOGGLE_ID, REVIEW_DETAILS_FETCHED_ID,
    REVIEW_DETAILS_MERGEABILITY_ID, REVIEW_DETAILS_SELECTOR, REVIEW_DRAFTS_SAVED_ID,
    REVIEW_FILES_EMPTY_SELECTOR, REVIEW_HEADER_SELECTOR, REVIEW_ISSUE_ROW_PREFIX,
    REVIEW_LINK_REPOSITORY_ID, REVIEW_LOADING_SELECTOR, REVIEW_MODE_CONSTELLATION_ID,
    REVIEW_MODE_FILES_ID, REVIEW_MORE_ID, REVIEW_NEXT_FILE_ID, REVIEW_NEXT_PR_ID,
    REVIEW_NOTICE_SELECTOR, REVIEW_OPEN_PROVIDER_ID, REVIEW_PATCH_ID, REVIEW_PREVIEW_CARD_KEY,
    REVIEW_PREVIEW_ID, REVIEW_PREVIOUS_FILE_ID, REVIEW_PREVIOUS_PR_ID, REVIEW_PROGRESS_SELECTOR,
    REVIEW_REANALYZE_ID, REVIEW_REFRESH_ID, REVIEW_ROOT_SELECTOR, REVIEW_SELECT_FILE_SELECTOR,
    REVIEW_STACK_LINK_ID, REVIEW_TREE_LIST_ID, REVIEW_TREE_SELECTOR, REVIEW_UNAVAILABLE_SELECTOR,
    REVIEW_VERDICT_MENU_ID, REVIEW_VERDICT_PREFIX, review_directory_id, review_file_id, verdict_id,
};
use crate::model::{
    BranchSide, DraftPhase, DraftRecoveryAction, FileStats, IssueMenuEntry, LineCounts, PillView,
    ReviewAvailability, ReviewHeader, ReviewMode, ReviewRow, ReviewSideTab, ReviewStackLayer,
    ReviewVerdict, TooltipCard,
};
use crate::molecules::{
    DropdownAlign, ReviewHeaderControls, ThreadIntent, changed_file_row, clamped_content,
    directory_row, dropdown_host, empty_state, file_stat_cells, icon_empty_state,
    inspector_field_row, inspector_mono_field_row, keyed_hover, labelled_row, menu_highlight,
    menu_row, mode_pill, review_header_controls, section_caption, timeline_rows,
};
use crate::organisms::review_side_pane::{ReviewSide, review_side_pane};
use crate::organisms::review_summary::{mergeability, review_summary};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;
use shared_types::provider::ProviderReviewAction;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewAction {
    CopyBranch(BranchSide),
    Back,
    Refresh,
    OpenProvider,
    CopyOid,
    CopyLink,
    LinkRepository,
    Reanalyze,
    Preview,
    ConfirmInstallPreviewRuntime,
    CancelInstallPreviewRuntime,
    DownloadPatch,
    SetOverflow(bool),
    SetVerdictMenu(bool),
    SetStackModal(bool),
    ToggleIssue { key: String, link: bool },
    SelectFile(usize),
    ToggleReviewed,
    ToggleDirectory(String),
    PreviousFile,
    NextFile,
    DiffHunk { forward: bool },
    StepThread { forward: bool },
    OpenSubmit(ReviewVerdict),
    CommentNow,
    OpenConversationComment,
    EditProviderPending,
    SubmitProviderPending(ProviderReviewAction),
    AskDeleteProviderPending,
    ConfirmDeleteProviderPending,
    CancelDeleteProviderPending,
    SubmitReview,
    CancelSubmit,
    TypeBody(String),
    InsertSuggestion,
    SelectSideTab(ReviewSideTab),
    RevealThread(usize),
    OpenCheck(String),
    JumpToCheckError(String),
    OpenCheckUrl(String),
    RerunCheckJob(String),
    ConfirmRerunCheckJob,
    CancelRerunCheckJob,
    CloseCheckLog,
    CopyCheckLog,
    OpenCheckLogUrl,
    OpenCheckLogFind,
    CloseCheckLogFind,
    NextCheckLogError,
    PreviousCheckLogError,
    ToggleCheckLogWrap,
    ToggleCheckLogTimestamps,
    CollapseCheckLogGroups(bool),
    ToggleCheckLogGroup(usize),
    SetMode(ReviewMode),
    SaveDraftComment,
    CancelDraftComment,
    BeginDraftEdit(usize),
    TypeDraftEdit(String),
    CancelDraftEdit,
    DeleteDraftComment(usize),
    RecoverDraft(DraftRecoveryAction),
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
    pub changed_total: Option<u64>,
    pub files_empty: bool,
    pub selected: Option<usize>,
    pub mode: ReviewMode,
    pub step_selected: Option<usize>,
    pub step_count: usize,
    pub tree_scroll: &'a ScrollHandle,
    pub marks_available: bool,
    pub notice: Option<&'static str>,
    pub preview_block: Option<&'static str>,
    pub preview_hover: Option<&'a CardHover>,
    pub patch_block: Option<&'static str>,
    pub credential_pending: bool,
    pub issues: &'a [SharedString],
    pub verdict_menu_open: bool,
    pub stack: &'a [ReviewStackLayer],
    pub issue_entries: &'a [IssueMenuEntry],
    pub link_available: bool,
    pub analysis_busy: bool,
    pub verdicts: &'a [VerdictControl],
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
        .h(px(theme::CONTROL_H_PX))
        .debug_selector(move || selector.clone())
        .into_any_element()
}

pub(super) fn action_group(buttons: impl IntoIterator<Item = AnyElement>) -> Div {
    div().flex().items_center().gap(px(theme::SPACE_8_PX)).children(buttons)
}

fn hairline() -> Div {
    div()
        .flex_none()
        .w(px(theme::PANEL_BORDER_PX))
        .h(px(theme::REVIEW_ACTION_HAIRLINE_HEIGHT_PX))
        .bg(rgb(theme::palette().border))
}

pub(super) fn grouped_actions(groups: impl IntoIterator<Item = Div>) -> Div {
    let row = div().flex().flex_none().items_center().gap(px(theme::SPACE_8_PX));
    groups
        .into_iter()
        .enumerate()
        .fold(row, |row, (index, group)| row.children((index > 0).then(hairline)).child(group))
}

fn overflow_menu(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    let has_link = props.header.is_some_and(|header| !header.web_url.is_empty());
    let (preview_enabled, _) = gated_tooltip(props, copy::REVIEW_PREVIEW, props.preview_block);
    let (patch_enabled, _) = gated_tooltip(props, copy::REVIEW_PATCH_DOWNLOAD, props.patch_block);
    let stacked = !props.stack.is_empty();
    let items = [
        (REVIEW_COPY_OID_MENU_ID, copy::REVIEW_COPY_OID, ready(props), ReviewAction::CopyOid),
        (REVIEW_COPY_LINK_ID, copy::REVIEW_COPY_LINK, has_link, ReviewAction::CopyLink),
        (REVIEW_OPEN_PROVIDER_ID, copy::REPO_PR_OPEN_BROWSER, has_link, ReviewAction::OpenProvider),
        (REVIEW_PATCH_ID, copy::REVIEW_PATCH_DOWNLOAD, patch_enabled, ReviewAction::DownloadPatch),
        (
            REVIEW_PREVIOUS_PR_ID,
            copy::REVIEW_PREVIOUS_PR,
            stacked,
            ReviewAction::StackNeighbour(-1),
        ),
        (REVIEW_NEXT_PR_ID, copy::REVIEW_NEXT_PR, stacked, ReviewAction::StackNeighbour(1)),
        (REVIEW_REFRESH_ID, copy::REVIEW_REFRESH, !props.loading, ReviewAction::Refresh),
        (
            REVIEW_REANALYZE_ID,
            copy::REVIEW_REANALYZE,
            ready(props) && !props.analysis_busy,
            ReviewAction::Reanalyze,
        ),
    ];
    let panel = props.overflow_open.then(|| {
        let preview = menu_row(
            REVIEW_PREVIEW_ID,
            copy::REVIEW_PREVIEW,
            false,
            press_if(preview_enabled, action_click(on_action, ReviewAction::Preview)),
        );
        let preview = match props.preview_hover {
            Some(hover) => preview.on_hover(keyed_hover(hover, REVIEW_PREVIEW_CARD_KEY)),
            None => preview,
        };
        let issues = props.issue_entries.iter().map(|entry| {
            let action =
                ReviewAction::ToggleIssue { key: entry.key.to_string(), link: !entry.linked };
            let row = menu_row(
                verdict_id(REVIEW_ISSUE_ROW_PREFIX, &entry.key),
                entry.label.clone(),
                false,
                press(action_click(on_action, action)),
            );
            menu_highlight(row, entry.linked).into_any_element()
        });
        v_flex()
            .child(preview)
            .children(items.into_iter().map(|(id, label, enabled, action)| {
                menu_row(id, label, false, press_if(enabled, action_click(on_action, action)))
            }))
            .children(issues)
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
    .h(px(theme::CONTROL_H_PX))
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

fn verdict_menu(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    let panel = props.verdict_menu_open.then(|| {
        v_flex()
            .children(props.verdicts.iter().map(|control| {
                let verdict = control.verdict;
                menu_row(
                    verdict_id(REVIEW_VERDICT_PREFIX, verdict.slug()),
                    verdict.label(),
                    false,
                    press_if(
                        control.blocked.is_none(),
                        action_click(on_action, ReviewAction::OpenSubmit(verdict)),
                    ),
                )
            }))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    let trigger = control_button(
        REVIEW_VERDICT_MENU_ID,
        IconName::MessageSquare,
        Some(copy::REVIEW_BUTTON.into()),
        copy::REVIEW_BUTTON.into(),
        press_if(
            ready(props),
            action_click(on_action, ReviewAction::SetVerdictMenu(!props.verdict_menu_open)),
        ),
    )
    .h(px(theme::CONTROL_H_PX))
    .debug_selector(|| REVIEW_VERDICT_MENU_ID.to_owned());
    dropdown_host(
        REVIEW_VERDICT_MENU_ID,
        trigger,
        panel,
        theme::MENU_WIDTH_PX,
        DropdownAlign::End,
        move |_, _, cx| dismiss(ReviewAction::SetVerdictMenu(false), cx),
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
    let controls = review_header_controls(&ReviewHeaderControls {
        credential_pending: props.credential_pending,
        issues: props.issues,
    });
    grouped_actions([
        controls,
        div().child(verdict_menu(props, on_action)),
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
            step(
                REVIEW_CONVERSATION_COMMENT_ID,
                IconName::MessageSquarePlus,
                copy::REVIEW_CONVERSATION_COMMENT,
                false,
                ReviewAction::OpenConversationComment,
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

fn stack_position(props: &ReviewWorkspace<'_>) -> Option<(usize, usize)> {
    let index = props.stack.iter().position(|layer| layer.current)?;
    Some((index + 1, props.stack.len()))
}

fn meta_row(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    let row = div()
        .flex()
        .items_center()
        .gap_3()
        .h(px(theme::REVIEW_HEADER_META_HEIGHT_PX))
        .child(muted_text(SharedString::from(props.repository.to_owned())));
    match props.header {
        Some(header) => row
            .child(
                control_button(
                    REVIEW_COPY_OID_ID,
                    IconName::Copy,
                    Some(SharedString::from(header.head_short.clone())),
                    copy::REVIEW_COPY_OID.into(),
                    press(action_click(on_action, ReviewAction::CopyOid)),
                )
                .debug_selector(|| REVIEW_COPY_OID_ID.to_owned()),
            )
            .children(props.link_available.then(|| {
                control_button(
                    REVIEW_LINK_REPOSITORY_ID,
                    IconName::ExternalLink,
                    Some(copy::REVIEW_LINK_REPOSITORY.into()),
                    copy::REVIEW_LINK_REPOSITORY.into(),
                    press(action_click(on_action, ReviewAction::LinkRepository)),
                )
                .debug_selector(|| REVIEW_LINK_REPOSITORY_ID.to_owned())
            }))
            .children(stack_position(props).map(|(position, total)| {
                text_action(
                    REVIEW_STACK_LINK_ID,
                    copy::review_stack_link(position, total),
                    press(action_click(on_action, ReviewAction::SetStackModal(true))),
                )
            }))
            .children(
                (props.side.pending_phase == DraftPhase::Ready && !props.side.pending.is_empty())
                    .then(|| {
                        badge(copy::REVIEW_DRAFTS_SAVED, BadgeTone::Neutral)
                            .id(REVIEW_DRAFTS_SAVED_ID)
                            .hint(copy::REVIEW_DRAFTS_HINT)
                    }),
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
        .px(px(theme::SPACE_16_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .h(px(theme::REVIEW_HEADER_TITLE_HEIGHT_PX))
                .child(back_action(REVIEW_BACK_ID, copy::REPO_PR_OPEN, press(on_back)))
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

fn tree_rows_in_window(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Vec<AnyElement> {
    let window = scrolled_rows(props.tree_scroll, props.rows.len(), theme::ROW_H_PX);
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
        .px(px(theme::SPACE_16_PX))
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
            scrolled_rows(props.tree_scroll, props.rows.len(), theme::ROW_H_PX),
            theme::ROW_H_PX,
            tree_rows_in_window(props, on_action),
        ))
}

fn description_section(header: &ReviewHeader, on_action: &ReviewHandler) -> Div {
    let caption = section_caption(copy::REVIEW_SIDE_DESCRIPTION, None);
    let Some(text) = &header.description else {
        return v_flex().gap_1().child(caption).child(icon_empty_state(
            IconName::File,
            copy::REVIEW_NO_DESCRIPTION,
            REVIEW_DESCRIPTION_EMPTY_SELECTOR,
        ));
    };
    let toggle_label = if header.description_expanded {
        copy::REVIEW_DESCRIPTION_SHOW_LESS
    } else {
        copy::REVIEW_DESCRIPTION_SHOW_MORE
    };
    let toggle = header.description_overflows.then(|| {
        text_action(
            REVIEW_DESCRIPTION_TOGGLE_ID,
            toggle_label,
            press(action_click(on_action, ReviewAction::ToggleDescription)),
        )
    });
    v_flex()
        .gap_1()
        .child(div().flex().items_center().justify_between().child(caption).children(toggle))
        .child(side_card().px(px(theme::SPACE_12_PX)).py(px(theme::SPACE_10_PX)).child(
            clamped_content(
                div().type_primary().child(markdown_text(REVIEW_DESCRIPTION_ID, text.clone())),
                ElementId::from(format!("{REVIEW_DESCRIPTION_OVERFLOW_ID}-{}", header.head_oid)),
                header.description_overflows,
                header.description_expanded,
                {
                    let on_action = Rc::clone(on_action);
                    move |overflows, cx| on_action(ReviewAction::DescriptionOverflow(overflows), cx)
                },
            ),
        ))
}

fn files_row(count: u64, totals: Option<LineCounts>) -> Div {
    let stats =
        totals.map(|counts| file_stat_cells(FileStats::Ready(counts))).into_iter().flatten();
    labelled_row(
        copy::REVIEW_DETAIL_FILES,
        div()
            .flex()
            .gap(px(theme::SPACE_6_PX))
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
            .gap(px(theme::SPACE_6_PX))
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
            row.px(px(theme::SPACE_10_PX)).py(px(theme::CHIP_GAP_PX)).when(index > 0, |row| {
                row.border_t_1().border_color(rgb(theme::palette().panel_border))
            })
        }),
    );
    v_flex().gap_1().child(section_caption(copy::REVIEW_SIDE_DETAILS, Some(count))).child(card)
}

fn overview(header: &ReviewHeader, totals: LineCounts, on_action: &ReviewHandler) -> Div {
    v_flex()
        .gap(px(theme::SPACE_14_PX))
        .px(px(theme::SPACE_14_PX))
        .pt(px(theme::SPACE_12_PX))
        .pb(px(theme::SPACE_16_PX))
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

fn centre(props: &ReviewWorkspace<'_>, diff: Div) -> Div {
    let column =
        surface(SurfaceVariant::Island).flex_1().min_w(px(theme::PANE_CENTRE_MIN_PX)).min_h_0();
    if props.file_count == 0 {
        return column.children(props.files_empty.then(|| {
            empty_state(copy::REVIEW_FILES_EMPTY, None, REVIEW_FILES_EMPTY_SELECTOR).p_3()
        }));
    }
    match (props.selected, props.notice) {
        (None, _) => column
            .child(empty_state(copy::REVIEW_SELECT_FILE, None, REVIEW_SELECT_FILE_SELECTOR).p_3()),
        (Some(_), Some(line)) => {
            column.child(empty_state(line, None, REVIEW_NOTICE_SELECTOR).p_3()).child(diff)
        }
        (Some(_), None) => column.child(diff),
    }
}

fn panes(
    props: &ReviewWorkspace<'_>,
    diff: Div,
    gutters: ReviewGutters,
    on_action: &ReviewHandler,
) -> Div {
    let body = div().flex().flex_1().min_h_0().py(px(theme::ISLAND_GAP_PX));
    match props.header {
        Some(header) => body
            .child(tree(props, on_action))
            .child(gutters.tree)
            .child(centre(props, diff))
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
                .min_w(px(theme::PANE_CENTRE_MIN_PX))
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

pub(super) fn review_frame(header: Div, active: bool, body: Div) -> Div {
    div()
        .debug_selector(|| REVIEW_ROOT_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .child(header)
        .child(progress_line(active))
        .child(body)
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
    review_frame(
        header(props, on_action),
        props.loading || props.availability == ReviewAvailability::Loading,
        body,
    )
}
