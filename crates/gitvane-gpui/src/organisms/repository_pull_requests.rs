use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Div, FocusHandle, ScrollHandle, SharedString, Stateful, Window,
    div,
};

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, SharedClickHandler, TooltipExt, action_click, button,
    edit_action, mono_text, muted_text, press, press_if, scrollbar_frame, scrolled_rows,
    section_title, status_dot, text_action, text_input, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    PR_BROWSER_LIST_ID, REPO_PR_CLEAR_FILTERS_ID, REPO_PR_LOCAL_BASE_ID, REPO_PR_LOCAL_CANCEL_ID,
    REPO_PR_LOCAL_CREATE_ID, REPO_PR_LOCAL_FORM_SELECTOR, REPO_PR_LOCAL_HEAD_ID,
    REPO_PR_LOCAL_OPEN_ID, REPO_PR_LOCAL_SCROLL_ID, REPO_PR_LOCAL_SELECTOR, REPO_PR_LOCAL_TITLE_ID,
    REPO_PR_NOTICE_SELECTOR, REPO_PR_PANEL_SELECTOR, REPO_PR_RETRY_ID, REPO_PR_SHOW_ALL_STATES_ID,
    REPO_PR_SHOW_OPEN_ONLY_ID, REPO_PR_SYNC_ID, local_pull_request_row_id,
};
use crate::model::{
    FreshnessView, LinkedView, LocalPullRequestField, LocalPullRequestForm, LocalRowView,
    OfflineMarks, PrDensity, PrListSort, PullRequestBarAction, PullRequestFilter,
    PullRequestRowView, PullRequestStateFilter, RepositoryPullRequestsAction,
    RepositoryPullRequestsBody, StackLeads, SyncIndicator, open_only_query, updated_ago,
};
use crate::molecules::{
    PullRequestRowOptions, SelectState, StackDisclosure, TitleLinks, empty_state, labeled_input,
    local_pull_request_row, panel_frame, pull_request_row, select_row,
};
use crate::organisms::pull_request_states::skeleton_rows;
use crate::theme;
use gpui_base::v_flex;

pub type RepositoryPullRequestsHandler = ActionHandler<RepositoryPullRequestsAction>;

pub struct RepositoryPullRequestsView<'a> {
    pub repository: Option<&'a crate::model::RepositoryData>,
    pub body: Option<&'a RepositoryPullRequestsBody>,
    pub syncing: bool,
    pub selected: Option<&'a str>,
    pub marked: &'a BTreeSet<u64>,
    pub stacks: &'a StackLeads,
    pub filter: &'a PullRequestFilter,
    pub shown: Vec<&'a PullRequestRowView>,
    pub density: PrDensity,
    pub scroll: &'a ScrollHandle,
    pub now_seconds: i64,
    pub offline: &'a OfflineMarks,
    pub links: Option<&'a TitleLinks>,
}

fn repository_list(
    rows: &[&PullRequestRowView],
    panel: &RepositoryPullRequestsView<'_>,
    on_action: &RepositoryPullRequestsHandler,
) -> Stateful<Div> {
    let RepositoryPullRequestsView {
        selected,
        marked,
        stacks,
        filter,
        density,
        scroll,
        now_seconds,
        offline,
        links,
        ..
    } = *panel;
    let trunk = panel.repository.and_then(|data| data.trunk());
    let row_height_px = density.row_height_px();
    let window = scrolled_rows(scroll, rows.len(), row_height_px);
    let shown = rows[window.clone()]
        .iter()
        .map(|row| {
            let branch = row.head.as_ref().and_then(|head| head.branch.as_deref());
            pull_request_row(
                row,
                PullRequestRowOptions {
                    branch_color: branch.map(|branch| theme::branch_color_index(branch, trunk)),
                    shows_repository: false,
                    density,
                    shows_updated: filter.parsed.sort == PrListSort::Updated,
                    title_marks: filter.parsed.title_marks(&row.title),
                    title_links: links.cloned(),
                    offline: offline
                        .get(&row.number)
                        .into_iter()
                        .flat_map(|mark| mark.texts(now_seconds))
                        .collect(),
                    review_pending: offline.get(&row.number).is_some_and(|mark| mark.reviewing),
                    on_checks: Some(checks_click(on_action, row.number)),
                    stack: StackDisclosure::of(row, stacks, |key| {
                        Rc::new(action_click(
                            on_action,
                            RepositoryPullRequestsAction::ToggleStack(key),
                        ))
                    }),
                },
                selected == Some(row.key.as_str()) || marked.contains(&row.number),
                row_click(on_action, row.number),
            )
            .when(selected == Some(row.key.as_str()), |row| row.aria_active_descendant())
            .into_any_element()
        })
        .collect();
    virtual_list(PR_BROWSER_LIST_ID, scroll, rows.len(), window, row_height_px, shown)
}

fn checks_click(on_action: &RepositoryPullRequestsHandler, number: u64) -> SharedClickHandler {
    let handler = Rc::clone(on_action);
    Rc::new(move |_, _, cx| {
        handler(RepositoryPullRequestsAction::Select(number), cx);
        handler(RepositoryPullRequestsAction::Bar(Box::new(PullRequestBarAction::OpenChecks)), cx);
    })
}

fn row_click(
    on_action: &RepositoryPullRequestsHandler,
    number: u64,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let handler = Rc::clone(on_action);
    move |_, window, cx| {
        let action = if window.modifiers().secondary(cx) {
            RepositoryPullRequestsAction::ToggleMark(number)
        } else {
            RepositoryPullRequestsAction::Select(number)
        };
        handler(action, cx)
    }
}

fn local_row(
    index: usize,
    row: &LocalRowView,
    links: Option<&TitleLinks>,
    on_action: &RepositoryPullRequestsHandler,
) -> Stateful<Div> {
    local_pull_request_row(
        local_pull_request_row_id(index),
        row,
        links,
        press(action_click(on_action, RepositoryPullRequestsAction::OpenLocal(row.id.clone()))),
    )
}

fn local_rows<'a>(
    rows: impl IntoIterator<Item = &'a LocalRowView>,
    links: Option<&TitleLinks>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    layout::column(layout::COMPACT).children(
        rows.into_iter().enumerate().map(|(index, row)| local_row(index, row, links, on_action)),
    )
}

fn branch_select(
    selector: &'static str,
    label: &'static str,
    field: LocalPullRequestField,
    form: &LocalPullRequestForm,
    branches: &[&str],
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let chosen = form.text(field);
    let value = match (chosen.is_empty(), branches.is_empty()) {
        (false, _) => chosen,
        (true, false) => copy::REPO_PR_LOCAL_BRANCH_PLACEHOLDER,
        (true, true) => copy::REPO_PR_NO_LOCAL_BRANCHES,
    };
    select_row(
        selector,
        label,
        value,
        SelectState {
            open: form.menu() == Some(field),
            enabled: !form.creating() && !branches.is_empty(),
        },
        move |open| RepositoryPullRequestsAction::SetLocalMenu(open.then_some(field)),
        branches
            .iter()
            .map(|branch| {
                (
                    SharedString::from((*branch).to_owned()),
                    RepositoryPullRequestsAction::PickLocal(field, (*branch).to_owned()),
                )
            })
            .collect(),
        on_action,
    )
}

fn local_form(
    form: &LocalPullRequestForm,
    branches: &[&str],
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(muted_text(copy::LOCAL_PR_STAYS_HERE))
        .child(branch_select(
            REPO_PR_LOCAL_BASE_ID,
            copy::REPO_PR_LOCAL_BASE,
            LocalPullRequestField::Base,
            form,
            branches,
            on_action,
        ))
        .child(branch_select(
            REPO_PR_LOCAL_HEAD_ID,
            copy::REPO_PR_LOCAL_HEAD,
            LocalPullRequestField::Head,
            form,
            branches,
            on_action,
        ))
        .child(labeled_input(
            copy::REPO_PR_LOCAL_TITLE_FIELD,
            text_input(
                REPO_PR_LOCAL_TITLE_ID,
                form.text(LocalPullRequestField::Title),
                copy::REPO_PR_LOCAL_TITLE_PLACEHOLDER,
                edit_action(on_action, |text| {
                    RepositoryPullRequestsAction::EditLocal(LocalPullRequestField::Title, text)
                }),
            )
            .on_enter_action(on_action, RepositoryPullRequestsAction::CreateLocal)
            .selector(REPO_PR_LOCAL_TITLE_ID),
        ))
}

pub fn local_pull_request_modal(
    form: &LocalPullRequestForm,
    branches: &[&str],
    focus: &FocusHandle,
    scroll: &ScrollHandle,
    on_action: &RepositoryPullRequestsHandler,
) -> AnyElement {
    super::modal_shell(
        &super::ModalShell {
            selector: REPO_PR_LOCAL_FORM_SELECTOR,
            width_px: theme::CONFIRM_MODAL_WIDTH_PX,
            height_px: theme::REPO_PR_LOCAL_MODAL_HEIGHT_PX,
            focus,
        },
        super::ModalSections {
            header: super::modal_bar().child(section_title(copy::REPO_PR_LOCAL_CREATE)),
            toolbar: div(),
            body: div().flex().flex_1().min_h_0().p_3().child(scrollbar_frame(
                REPO_PR_LOCAL_SCROLL_ID,
                scroll,
                div().id(REPO_PR_LOCAL_SCROLL_ID).child(local_form(form, branches, on_action)),
            )),
            footer: super::modal_bar()
                .justify_end()
                .child(button(
                    ButtonKind::Secondary,
                    REPO_PR_LOCAL_CANCEL_ID,
                    copy::CANCEL,
                    press_if(
                        !form.creating(),
                        action_click(on_action, RepositoryPullRequestsAction::CancelLocal),
                    ),
                ))
                .child(button(
                    ButtonKind::Primary,
                    REPO_PR_LOCAL_CREATE_ID,
                    copy::REPO_PR_LOCAL_CREATE,
                    press_if(
                        !form.creating(),
                        action_click(on_action, RepositoryPullRequestsAction::CreateLocal),
                    ),
                )),
        },
        {
            let handler = Rc::clone(on_action);
            move |_, _, cx| handler(RepositoryPullRequestsAction::EscapeLocal, cx)
        },
    )
}

fn local_list<'a>(
    rows: impl IntoIterator<Item = &'a LocalRowView>,
    links: Option<&TitleLinks>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let mut rows = rows.into_iter().peekable();
    v_flex().debug_selector(|| REPO_PR_LOCAL_SELECTOR.to_owned()).min_h_0().child(
        v_flex()
            .gap_1()
            .child(
                layout::inline(layout::NORMAL)
                    .justify_between()
                    .child(section_title(copy::REPO_PR_LOCAL_TITLE))
                    .child(text_action(
                        REPO_PR_LOCAL_OPEN_ID,
                        copy::REPO_PR_LOCAL_CREATE,
                        press(action_click(on_action, RepositoryPullRequestsAction::StartLocal)),
                    )),
            )
            .child(if rows.peek().is_none() {
                empty_state(copy::REPO_PR_LOCAL_EMPTY, None, REPO_PR_NOTICE_SELECTOR)
            } else {
                local_rows(rows, links, on_action)
            })
            .min_h_0()
            .scroll_y_fit(REPO_PR_LOCAL_SELECTOR),
    )
}

fn filtered_out(filter: &PullRequestFilter, on_action: &RepositoryPullRequestsHandler) -> Div {
    empty_state(copy::REPO_PR_NO_MATCH, None, REPO_PR_NOTICE_SELECTOR)
        .children(
            (!filter.query.is_empty())
                .then(|| mono_text(filter.query.clone(), theme::palette().text_secondary)),
        )
        .child(
            layout::inline(layout::LOOSE)
                .child(text_action(
                    REPO_PR_CLEAR_FILTERS_ID,
                    copy::REPO_PR_CLEAR_FILTERS,
                    press_if(
                        !filter.query.is_empty(),
                        action_click(
                            on_action,
                            RepositoryPullRequestsAction::SetQuery(String::new()),
                        ),
                    ),
                ))
                .children((filter.state != PullRequestStateFilter::All).then(|| {
                    text_action(
                        REPO_PR_SHOW_ALL_STATES_ID,
                        copy::REPO_PR_SHOW_ALL_STATES,
                        press(action_click(
                            on_action,
                            RepositoryPullRequestsAction::SetStateFilter(
                                PullRequestStateFilter::All,
                            ),
                        )),
                    )
                }))
                .child(text_action(
                    REPO_PR_SHOW_OPEN_ONLY_ID,
                    copy::REPO_PR_SHOW_OPEN_ONLY,
                    press(action_click(
                        on_action,
                        RepositoryPullRequestsAction::SetQuery(open_only_query()),
                    )),
                )),
        )
}

fn linked(
    view: &LinkedView,
    panel: &RepositoryPullRequestsView<'_>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let filter = panel.filter;
    let visible = &panel.shown;
    let mut local = view.local.iter().filter(|row| filter.state.admits_local(row)).peekable();
    let local = local.peek().is_some().then(|| {
        local_list(local, panel.links, on_action)
            .max_h(gpui::relative(theme::REPO_PR_LOCAL_MAX_HEIGHT_FRACTION))
    });
    let handler = Rc::clone(on_action);
    v_flex()
        .flex_1()
        .min_h_0()
        .gap_1()
        .on_scroll(move |event, window, cx| {
            if event.delta.pixel_delta(window.line_height()).y < gpui::px(0.0) {
                handler(RepositoryPullRequestsAction::ContinueSearch, cx);
            }
        })
        .children(local)
        .child(if (view.loading || view.paging) && visible.is_empty() {
            skeleton_rows(theme::PR_SKELETON_ROWS).into_any_element()
        } else if view.rows.is_empty() {
            empty_state(copy::REPO_PR_EMPTY, None, REPO_PR_NOTICE_SELECTOR)
                .child(muted_text(SharedString::from(filter.state.empty_detail())))
                .into_any_element()
        } else if visible.is_empty() {
            filtered_out(filter, on_action).into_any_element()
        } else {
            repository_list(visible, panel, on_action).into_any_element()
        })
}

fn unloaded() -> Div {
    layout::column(layout::COMPACT).child(skeleton_rows(theme::PR_SKELETON_ROWS))
}

fn unavailable(on_action: &RepositoryPullRequestsHandler) -> Div {
    empty_state(copy::REPO_PR_LOAD_FAILED, None, REPO_PR_NOTICE_SELECTOR).child(div().child(
        button(
            ButtonKind::Secondary,
            REPO_PR_RETRY_ID,
            copy::REPO_PR_RETRY,
            press(action_click(on_action, RepositoryPullRequestsAction::Sync)),
        ),
    ))
}

fn body_content(
    body: &RepositoryPullRequestsBody,
    view: &RepositoryPullRequestsView<'_>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    match body {
        RepositoryPullRequestsBody::Notice { line, detail } => div()
            .child(empty_state(*line, None, REPO_PR_NOTICE_SELECTOR))
            .children(detail.clone().map(|detail| muted_text(SharedString::from(detail)))),
        RepositoryPullRequestsBody::Unavailable => unavailable(on_action),
        RepositoryPullRequestsBody::Local(rows) => local_list(rows, view.links, on_action).flex_1(),
        RepositoryPullRequestsBody::Linked(linked_view) => linked(linked_view, view, on_action),
    }
}

pub(super) fn sync_control(
    freshness: Option<&FreshnessView>,
    now_seconds: i64,
    label: &'static str,
    syncing: bool,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let palette = theme::palette();
    let dot = freshness.and_then(|freshness| freshness.indicator).map(|indicator| {
        status_dot(match indicator {
            SyncIndicator::Stale => palette.warning,
            SyncIndicator::Failed => palette.danger,
        })
    });
    let tooltip = match freshness.and_then(|freshness| freshness.fetched_at) {
        Some(fetched) => copy::repo_pr_synced(&updated_ago(now_seconds, fetched)),
        None => copy::REPO_PR_NEVER_SYNCED.to_owned(),
    };
    layout::inline(layout::COMPACT).children(dot).child(
        button(
            ButtonKind::Secondary,
            REPO_PR_SYNC_ID,
            label,
            press_if(!syncing, action_click(on_action, RepositoryPullRequestsAction::Sync)),
        )
        .hint(SharedString::from(tooltip)),
    )
}

pub fn repository_pull_requests_panel(
    view: &RepositoryPullRequestsView<'_>,
    header: Div,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    panel_frame(REPO_PR_PANEL_SELECTOR).flex_1().min_h_0().child(header).child(match view.body {
        Some(body) => body_content(body, view, on_action),
        None => unloaded(),
    })
}
