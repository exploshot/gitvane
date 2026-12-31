use crate::molecules::content_layout as layout;
use crate::symbols;
use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, FontWeight, ScrollHandle, SharedString, Stateful, Window,
    div, px, relative, rgb,
};

use super::commit_graph::CardHover;
use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconName, IconSize, SurfaceVariant, TooltipExt,
    action_click, action_press, action_press_if, back_action, badge, button, control_button, icon,
    meta_text, muted_text, press, press_if, scroll_column, scrolled_rows, skeleton_line, surface,
    text_action, vertical_divider, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_BACK_ID, REVIEW_CONVERSATION_COMMENT_ID, REVIEW_COPY_LINK_ID, REVIEW_COPY_OID_ID,
    REVIEW_COPY_OID_MENU_ID, REVIEW_DRAFTS_SAVED_ID, REVIEW_FILES_EMPTY_SELECTOR,
    REVIEW_ISSUE_ROW_PREFIX, REVIEW_LINK_REPOSITORY_ID, REVIEW_LIST_NEXT_ID,
    REVIEW_LIST_POSITION_ID, REVIEW_LIST_PREVIOUS_ID, REVIEW_MODE_CONSTELLATION_ID,
    REVIEW_MODE_FILES_ID, REVIEW_MODE_FIT_ID, REVIEW_MORE_ID, REVIEW_NEXT_FILE_ID,
    REVIEW_NOTICE_SELECTOR, REVIEW_OPEN_PROVIDER_ID, REVIEW_PATCH_ID, REVIEW_PREVIEW_CARD_KEY,
    REVIEW_PREVIEW_ID, REVIEW_PREVIOUS_FILE_ID, REVIEW_PROGRESS_SELECTOR, REVIEW_REANALYZE_ID,
    REVIEW_REFRESH_ID, REVIEW_SELECT_FILE_SELECTOR, REVIEW_SIGN_IN_RETRY_ID, REVIEW_STACK_LINK_ID,
    REVIEW_TREE_LIST_ID, REVIEW_TREE_SCOPE_CLEAR_ID, REVIEW_TREE_TOGGLE_ID,
    REVIEW_UNAVAILABLE_SELECTOR, REVIEW_VERDICT_MENU_ID, REVIEW_VERDICT_PREFIX, TITLE_ISSUES_ID,
    review_directory_id, review_file_id, verdict_id,
};
use crate::model::{
    DraftPhase, DraftRecoveryAction, IssueMenuEntry, PillView, ReviewAvailability, ReviewCheck,
    ReviewHeader, ReviewMode, ReviewRow, ReviewRunsIntent, ReviewSideTab, ReviewStackLayer,
    ReviewVerdict, ThreadListIntent,
};
use crate::molecules::{
    DropdownAlign, IssueOpen, ReviewHeaderControls, TitleLinks, changed_file_row, directory_row,
    disabled_reason, dropdown_host, empty_state, keyed_hover, linked_title, menu_highlight,
    menu_row, mode_pill, open_on_arrows, review_header_controls, untitled_panel_header,
};
use crate::organisms::ThreadIntent;
use crate::organisms::review_side_pane::{ReviewSide, pending_preview, review_side_pane};
use crate::theme;
use gpui_base::v_flex;
use shared_errors::CredentialStoreUnavailableReason;
use shared_types::provider::ProviderReviewAction;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewAction {
    Runs(ReviewRunsIntent),
    Back,
    Refresh,
    RetrySignIn,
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
    Merge,
    AutoMerge,
    SetVerdictMenu(bool),
    SetStackModal(bool),
    ChooseStack(usize),
    ToggleIssue { key: String, link: bool },
    SelectFile(usize),
    ShowCommit(usize),
    ShowAllChanges,
    StepCommit(isize),
    MoveCommitCursor(isize),
    OpenCursorCommit,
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
    DiscardUnsentText,
    KeepUnsentText,
    SubmitReview,
    CancelSubmit,
    DismissReviewDialog,
    TypeBody(String),
    InsertSuggestion,
    SelectSideTab(ReviewSideTab),
    ThreadList(ThreadListIntent),
    OpenCheck(Box<ReviewCheck>),
    JumpToCheckError(String),
    OpenCheckUrl(Option<String>),
    RerunCheckJob(String),
    ConfirmRerunCheckJob,
    CancelRerunCheckJob,
    CloseCheckLog,
    CopyCheckLog,
    OpenCheckLogFind,
    CloseCheckLogFind,
    NextCheckLogError,
    PreviousCheckLogError,
    ToggleCheckLogWrap,
    ToggleCheckLogTimestamps,
    CollapseCheckLogGroups(bool),
    ToggleCheckLogGroup(usize),
    ToggleCheckLogStep(usize),
    SelectCheckLogEntry(usize),
    SetMode(ReviewMode),
    SaveDraftComment,
    CancelDraftComment,
    DismissDraftComment,
    BeginDraftEdit(usize),
    TypeDraftEdit(String),
    CancelDraftEdit,
    DismissDraftEdit,
    DeleteDraftComment(usize),
    ToggleDraftOnFile(usize),
    RecoverDraft(DraftRecoveryAction),
    ToggleNode,
    Zoom(isize),
    Fit,
    MarkRead,
    StackNeighbour(isize),
    ListNeighbour(isize),
    ToggleTree,
    ToggleGroups,
    SelectGroup(usize),
    ToggleGroupFile(String),
    OpenSection { path: String, line: Option<u32> },
    ScopeTreeToGroup,
    ClearTreeScope,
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
    pub links: Option<&'a TitleLinks>,
    pub repository: &'a str,
    pub state: Option<&'a PillView>,
    pub availability: ReviewAvailability,
    pub loading: bool,
    pub overflow_open: bool,
    pub tree_width: f32,
    pub tree_collapsed: bool,
    pub list_hints: (SharedString, SharedString),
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
    pub tree_scoped: bool,
    pub marks_available: bool,
    pub notice: Option<SharedString>,
    pub preview_block: Option<&'static str>,
    pub preview_hover: Option<&'a CardHover>,
    pub patch_block: Option<&'static str>,
    pub blocked: Option<CredentialStoreUnavailableReason>,
    pub issues: &'a [SharedString],
    pub on_issue: Option<&'a IssueOpen>,
    pub verdict_menu_open: bool,
    pub stack: &'a [ReviewStackLayer],
    pub stack_designation: Option<&'a str>,
    pub list: Option<(usize, usize)>,
    pub issue_entries: &'a [IssueMenuEntry],
    pub link_available: bool,
    pub analysis_busy: bool,
    pub verdicts: &'a [VerdictControl],
    pub side: ReviewSide<'a>,
}

fn ready(props: &ReviewWorkspace<'_>) -> bool {
    props.availability == ReviewAvailability::Ready
}

fn block_reason(
    props: &ReviewWorkspace<'_>,
    blocked: Option<&'static str>,
) -> Option<&'static str> {
    if ready(props) { blocked } else { Some(copy::REVIEW_LOADING.as_str()) }
}

pub(super) fn action_button(
    id: impl Into<gpui::ElementId> + ToString,
    glyph: IconName,
    label: impl Into<Caption>,
    (enabled, tooltip): (bool, &'static str),
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let label: Caption = label.into();
    let selector = id.to_string();
    control_button(id, glyph, Some(label.into()), tooltip.into(), press_if(enabled, on_click))
        .h(px(theme::sized(theme::CONTROL_H_PX)))
        .debug_selector(move || selector.clone())
        .into_any_element()
}

pub(super) fn action_group(buttons: impl IntoIterator<Item = AnyElement>) -> Div {
    layout::inline(px(theme::SPACE_8_PX)).children(buttons)
}

pub(super) fn grouped_actions(groups: impl IntoIterator<Item = Div>) -> Div {
    let row = div().flex().flex_none().items_center().gap(px(theme::SPACE_8_PX));
    groups.into_iter().enumerate().fold(row, |row, (index, group)| {
        let divider = || vertical_divider(theme::REVIEW_ACTION_HAIRLINE_HEIGHT_PX);
        row.children((index > 0).then(divider)).child(group)
    })
}

fn overflow_menu(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    let has_link = props.header.is_some_and(|header| !header.web_url.is_empty());
    let (at_start, at_end) = step_bounds(props);
    let (previous_label, next_label) = step_labels(props.mode);
    let preview_reason = block_reason(props, props.preview_block);
    let patch_reason = block_reason(props, props.patch_block);
    let items = [
        (
            REVIEW_PREVIOUS_FILE_ID,
            previous_label,
            ready(props) && !at_start,
            ReviewAction::PreviousFile,
        ),
        (REVIEW_NEXT_FILE_ID, next_label, ready(props) && !at_end, ReviewAction::NextFile),
        (
            REVIEW_CONVERSATION_COMMENT_ID,
            copy::REVIEW_CONVERSATION_COMMENT.as_str(),
            ready(props),
            ReviewAction::OpenConversationComment,
        ),
        (
            REVIEW_COPY_OID_MENU_ID,
            copy::REVIEW_COPY_OID.as_str(),
            ready(props),
            ReviewAction::CopyOid,
        ),
        (REVIEW_COPY_LINK_ID, copy::REVIEW_COPY_LINK.as_str(), has_link, ReviewAction::CopyLink),
        (
            REVIEW_OPEN_PROVIDER_ID,
            copy::REPO_PR_OPEN_BROWSER.as_str(),
            has_link,
            ReviewAction::OpenProvider,
        ),
        (
            REVIEW_PATCH_ID,
            copy::REVIEW_PATCH_DOWNLOAD.as_str(),
            patch_reason.is_none(),
            ReviewAction::DownloadPatch,
        ),
        (REVIEW_REFRESH_ID, copy::REVIEW_REFRESH.as_str(), !props.loading, ReviewAction::Refresh),
        (
            REVIEW_REANALYZE_ID,
            copy::REVIEW_REANALYZE.as_str(),
            ready(props) && !props.analysis_busy,
            ReviewAction::Reanalyze,
        ),
    ];
    let panel = props.overflow_open.then(|| {
        let preview = menu_row(
            REVIEW_PREVIEW_ID,
            copy::REVIEW_PREVIEW,
            false,
            action_press_if(preview_reason.is_none(), on_action, ReviewAction::Preview),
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
                action_press(on_action, action),
            );
            menu_highlight(row, entry.linked).tab_stop(true).into_any_element()
        });
        v_flex()
            .child(preview)
            .children(preview_reason.map(disabled_reason))
            .children(items.into_iter().map(|(id, label, enabled, action)| {
                let row = menu_row(id, label, false, action_press_if(enabled, on_action, action));
                let reason = (id == REVIEW_PATCH_ID).then_some(patch_reason).flatten();
                v_flex().child(row).children(reason.map(disabled_reason)).into_any_element()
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
        action_press_if(ready(props), on_action, ReviewAction::SetOverflow(!props.overflow_open)),
    )
    .h(px(theme::sized(theme::CONTROL_H_PX)))
    .debug_selector(|| REVIEW_MORE_ID.to_owned())
    .when(ready(props), |trigger| {
        let opener = action_click(on_action, ReviewAction::SetOverflow(true));
        open_on_arrows(trigger, props.overflow_open, opener)
    });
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
                v_flex()
                    .child(menu_row(
                        verdict_id(REVIEW_VERDICT_PREFIX, verdict.slug()),
                        verdict.label(),
                        false,
                        action_press_if(
                            control.blocked.is_none(),
                            on_action,
                            ReviewAction::OpenSubmit(verdict),
                        ),
                    ))
                    .children(control.blocked.map(disabled_reason))
            }))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    let trigger = control_button(
        REVIEW_VERDICT_MENU_ID,
        IconName::MessageSquare,
        Some(copy::REVIEW_BUTTON.into()),
        copy::REVIEW_BUTTON.into(),
        action_press_if(
            ready(props),
            on_action,
            ReviewAction::SetVerdictMenu(!props.verdict_menu_open),
        ),
    )
    .h(px(theme::sized(theme::CONTROL_H_PX)))
    .debug_selector(|| REVIEW_VERDICT_MENU_ID.to_owned())
    .when(ready(props), |trigger| {
        let opener = action_click(on_action, ReviewAction::SetVerdictMenu(true));
        open_on_arrows(trigger, props.verdict_menu_open, opener)
    });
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
        ReviewMode::Constellation | ReviewMode::Fit => (
            props.step_count == 0 || props.step_selected == Some(0),
            props.step_count == 0
                || props.step_selected.is_some_and(|index| index + 1 >= props.step_count),
        ),
    }
}

fn step_labels(mode: ReviewMode) -> (&'static str, &'static str) {
    match mode {
        ReviewMode::Files => (copy::REVIEW_PREVIOUS_FILE.as_str(), copy::REVIEW_NEXT_FILE.as_str()),
        ReviewMode::Constellation | ReviewMode::Fit => {
            (copy::CONSTELLATION_PREVIOUS.as_str(), copy::CONSTELLATION_NEXT.as_str())
        }
    }
}

fn list_controls(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Vec<AnyElement> {
    let Some((position, total)) = props.list else {
        return Vec::new();
    };
    let step = |id: &'static str, label: &'static str, hint: SharedString, kind, delta| {
        button(kind, id, label, action_press(on_action, ReviewAction::ListNeighbour(delta)))
            .hint(hint)
            .into_any_element()
    };
    (position > 1)
        .then(|| {
            step(
                REVIEW_LIST_PREVIOUS_ID,
                copy::STACK_WALK_PREVIOUS.as_str(),
                props.list_hints.0.clone(),
                ButtonKind::Secondary,
                -1,
            )
        })
        .into_iter()
        .chain([meta_text(copy::review_list_position(position, total))
            .id(REVIEW_LIST_POSITION_ID)
            .into_any_element()])
        .chain((position < total).then(|| {
            step(
                REVIEW_LIST_NEXT_ID,
                copy::STACK_WALK_NEXT.as_str(),
                props.list_hints.1.clone(),
                ButtonKind::Secondary,
                1,
            )
        }))
        .collect()
}

fn actions(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    action_group(list_controls(props, on_action).into_iter().chain([
        verdict_menu(props, on_action).into_any_element(),
        overflow_menu(props, on_action).into_any_element(),
    ]))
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
    layout::inline(layout::COMPACT)
        .child(pill(REVIEW_MODE_FILES_ID, copy::REVIEW_MODE_FILES.as_str(), ReviewMode::Files))
        .child(pill(
            REVIEW_MODE_CONSTELLATION_ID,
            copy::REVIEW_MODE_CONSTELLATION.as_str(),
            ReviewMode::Constellation,
        ))
        .child(pill(REVIEW_MODE_FIT_ID, copy::REVIEW_MODE_FIT.as_str(), ReviewMode::Fit))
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
            .child(meta_text(header.state))
            .children(header.draft.then(|| meta_text(copy::PR_DRAFT)))
            .children(header.from_fork.then(|| meta_text(copy::REVIEW_FORK))),
        None => row.children(props.state.map(|pill| meta_text(pill.label.clone()))),
    }
}

fn stack_position(props: &ReviewWorkspace<'_>) -> Option<(usize, usize)> {
    let index = props.stack.iter().position(ReviewStackLayer::is_current)?;
    Some((props.stack.len() - index, props.stack.len()))
}

fn stack_strip(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> AnyElement {
    match (stack_position(props), props.stack_designation) {
        (Some((position, total)), _) => text_action(
            REVIEW_STACK_LINK_ID,
            copy::review_stack_link(position, total),
            action_press(on_action, ReviewAction::SetStackModal(true)),
        )
        .into_any_element(),
        (None, Some(designation)) => {
            meta_text(copy::review_stack_designation(designation)).into_any_element()
        }
        (None, None) => div().into_any_element(),
    }
}

fn meta_row(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    let row = layout::inline(layout::LOOSE)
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
                    action_press(on_action, ReviewAction::CopyOid),
                )
                .debug_selector(|| REVIEW_COPY_OID_ID.to_owned()),
            )
            .children(props.link_available.then(|| {
                control_button(
                    REVIEW_LINK_REPOSITORY_ID,
                    IconName::ExternalLink,
                    Some(copy::REVIEW_LINK_REPOSITORY.into()),
                    copy::REVIEW_LINK_REPOSITORY.into(),
                    action_press(on_action, ReviewAction::LinkRepository),
                )
                .debug_selector(|| REVIEW_LINK_REPOSITORY_ID.to_owned())
            }))
            .child(stack_strip(props, on_action))
            .child(review_header_controls(&ReviewHeaderControls {
                credential_pending: props
                    .blocked
                    .is_some_and(CredentialStoreUnavailableReason::is_waiting),
                issues: props.issues,
                on_issue: props.on_issue,
            }))
            .children(
                (props.side.pending_phase == DraftPhase::Ready && !props.side.pending.is_empty())
                    .then(|| {
                        meta_text(copy::REVIEW_DRAFTS_SAVED)
                            .id(REVIEW_DRAFTS_SAVED_ID)
                            .hint(copy::REVIEW_DRAFTS_HINT.as_str())
                    }),
            ),
        None => row,
    }
}

fn header(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    review_header(
        linked_title((TITLE_ISSUES_ID, 0_usize), props.title.clone(), &[], props.links),
        action_click(on_action, ReviewAction::Back),
        pills(props, on_action),
        actions(props, on_action),
        meta_row(props, on_action),
    )
}

pub(super) fn review_header(
    title: impl IntoElement,
    on_back: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    pills: Div,
    actions: Div,
    meta: Div,
) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .h(px(theme::REVIEW_HEADER_HEIGHT_PX))
        .py(px(theme::REVIEW_HEADER_PADDING_Y_PX))
        .px(px(theme::SPACE_16_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            layout::inline(layout::LOOSE)
                .h(px(theme::REVIEW_HEADER_TITLE_HEIGHT_PX))
                .child(back_action(REVIEW_BACK_ID, copy::REPO_PR_OPEN, press(on_back)))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title)
                        .text_base()
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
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
        ReviewRow::File { index, depth, label, entry, reviewed, hotspot, unresolved, local } => {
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
            .children(local.then(|| badge(copy::REVIEW_FILE_LOCAL, BadgeTone::Neutral)))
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

pub(super) fn pane(width: f32) -> Div {
    surface(SurfaceVariant::Island).flex_none().w(px(width)).min_h_0()
}

fn tree_header(
    props: &ReviewWorkspace<'_>,
    toggle: Stateful<Div>,
    on_action: &ReviewHandler,
) -> Div {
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
                .text_size(px(theme::sized(theme::TREE_TITLE_TEXT_PX)))
                .font_weight(FontWeight::SEMIBOLD)
                .child(copy::REVIEW_TAB_FILES),
        )
        .child(
            layout::inline(layout::NORMAL)
                .child(meta_text(copy::review_tree_progress(props.file_count, props.changed_total)))
                .children(props.tree_scoped.then(|| {
                    text_action(
                        REVIEW_TREE_SCOPE_CLEAR_ID,
                        copy::REVIEW_TREE_SCOPE_CLEAR,
                        action_press(on_action, ReviewAction::ClearTreeScope),
                    )
                }))
                .child(toggle),
        )
}

fn tree(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    let toggle = text_action(
        REVIEW_TREE_TOGGLE_ID,
        if props.tree_collapsed {
            symbols::REVIEW_TREE_EXPAND
        } else {
            symbols::REVIEW_TREE_COLLAPSE
        },
        action_press(on_action, ReviewAction::ToggleTree),
    );
    let frame = pane(props.tree_width);
    if props.tree_collapsed {
        return frame.child(untitled_panel_header().child(toggle));
    }
    let window = scrolled_rows(props.tree_scroll, props.rows.len(), theme::sized(theme::ROW_H_PX));
    let rows = props
        .rows
        .iter()
        .skip(window.start)
        .take(window.len())
        .map(|row| tree_row(row, props, on_action))
        .collect();
    frame.child(tree_header(props, toggle, on_action)).child(virtual_list(
        REVIEW_TREE_LIST_ID,
        props.tree_scroll,
        props.rows.len(),
        window,
        theme::sized(theme::ROW_H_PX),
        rows,
    ))
}

pub(super) fn skeleton_column(lines: usize) -> Div {
    (0..lines).fold(layout::column(layout::NORMAL).p_3(), |column, index| {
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
    match (props.selected, props.notice.as_ref()) {
        (None, _) => column
            .child(empty_state(copy::REVIEW_SELECT_FILE, None, REVIEW_SELECT_FILE_SELECTOR).p_3()),
        (Some(_), Some(line)) => {
            column.child(empty_state(line.clone(), None, REVIEW_NOTICE_SELECTOR).p_3()).child(diff)
        }
        (Some(_), None) => column.child(diff),
    }
}

fn panes(
    props: &ReviewWorkspace<'_>,
    diff: Div,
    gutters: ReviewGutters,
    preview: Option<Div>,
    overview: AnyElement,
    on_action: &ReviewHandler,
) -> Div {
    let body = review_body();
    match props.header {
        Some(_) => body
            .child(tree(props, on_action))
            .child(gutters.tree)
            .child(centre(props, diff))
            .children(preview)
            .child(gutters.side)
            .child(review_side_pane(props.side_width, &props.side, overview, on_action)),
        None => loading_panes(props.tree_width, props.side_width, gutters),
    }
}

pub(super) fn loading_panes(tree_width: f32, side_width: f32, gutters: ReviewGutters) -> Div {
    review_body()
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

pub(super) fn review_body() -> Div {
    div().flex().flex_1().min_h_0().py(px(theme::ISLAND_GAP_PX))
}

pub(super) fn unavailable_body() -> Div {
    div().flex().flex_1().min_h_0().p_3().child(empty_state(
        copy::REVIEW_UNAVAILABLE,
        None,
        REVIEW_UNAVAILABLE_SELECTOR,
    ))
}

fn signed_out_body(
    props: &ReviewWorkspace<'_>,
    reason: CredentialStoreUnavailableReason,
    on_action: &ReviewHandler,
) -> Div {
    let retry = (!reason.is_waiting()).then(|| {
        action_button(
            REVIEW_SIGN_IN_RETRY_ID,
            IconName::RefreshCw,
            copy::KEYCHAIN_ASK_AGAIN,
            (true, copy::KEYCHAIN_ASK_AGAIN.as_str()),
            action_click(on_action, ReviewAction::RetrySignIn),
        )
    });
    let drafts = props.side.pending.iter().enumerate();
    let column = scroll_column(REVIEW_UNAVAILABLE_SELECTOR)
        .p_3()
        .gap_2()
        .child(empty_state(copy::credential_note(reason), None, REVIEW_UNAVAILABLE_SELECTOR))
        .children(retry)
        .children(drafts.map(|(index, row)| pending_preview(index, row)));
    div().flex().flex_1().min_h_0().child(column)
}

pub(super) fn review_frame(header: Div, active: bool, body: Div) -> Div {
    div()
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
    preview: Option<Div>,
    overview: AnyElement,
    on_action: &ReviewHandler,
) -> Div {
    let body = match constellation {
        Some(canvas) if props.availability != ReviewAvailability::Unavailable => {
            div().flex().flex_1().min_h_0().child(canvas.flex_1().min_w_0()).children(preview)
        }
        _ if props.availability == ReviewAvailability::Unavailable => match props.blocked {
            Some(reason) => signed_out_body(props, reason, on_action),
            None => unavailable_body(),
        },
        _ => panes(props, diff, gutters, preview, overview, on_action),
    };
    review_frame(
        header(props, on_action),
        props.loading || props.availability == ReviewAvailability::Loading,
        body,
    )
}
