use crate::molecules::content_layout as layout;
use crate::views::bind;
mod media;
mod outbox;
use super::{RepositoryEvent, RepositoryView};
use crate::atoms::{IconName, icon, info_hint, press};
use crate::atoms::{
    caps_title, muted_text, reveal_row, scroll_column, scrolled_rows, scrolled_top,
    secondary_button, virtual_list,
};
use crate::element_ids::{
    JIRA_AGENT_ID, KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_J, KEY_K, KEY_SLASH, KEY_SPACE, KEY_UP,
    TRIAGE_INPUT_ID, TRIAGE_KEYS_ID, TRIAGE_ROWS_EMPTY_SELECTOR, TRIAGE_VIEW_EMPTY_SELECTOR,
};
use crate::model::{
    ReviewTarget,
    triage::{Facet, Filters, IssueComments},
};
use crate::model::{
    times::{epoch_seconds, relative_short},
    triage::{Inbox, reviewed},
};
use crate::molecules::{
    DropdownAlign, dropdown_host, empty_state, issue_cells, issue_icon, menu_list, menu_row,
    open_on_arrows, section_frame,
};
use crate::views::open_external;
use crate::{copy, theme};
use gitvane_core::issue_intake::TriageAction;
use gitvane_core::repository_pull_requests::TriageLinks;
use gpui::relative;
use gpui::{
    ClickEvent, Context, Div, KeyDownEvent, ScrollHandle, Window, div, prelude::*, px, rgb,
};
use gpui_base::{h_flex, v_flex};
use shared_types::jira_outbox::{ASSIGNEE_CLEAR, JiraEdit, JiraField, JiraQueueAction};
use shared_types::outbox::OutboxState;
use shared_types::{IssueTransition, TrackerConnection, TrackerIssuePreview};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const INTERVAL: Duration = Duration::from_secs(120);
const MILLIS: i64 = 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Editor {
    Project,
    Limit,
    Build,
    Comment,
    Jql,
    Search,
    Priority,
    Assign,
    Status,
}

#[derive(Default)]
pub(super) struct Triage {
    pub(super) open: bool,
    pub(super) focus_pending: bool,
    pub(super) input: String,
    generation: u64,
    connections: Vec<TrackerConnection>,
    filters: Filters,
    refresh_pending: bool,
    links: Option<TriageLinks>,
    links_connection: Option<String>,
    links_revision: u64,
    collapsed: std::collections::BTreeSet<&'static str>,
    pub(super) inbox: Inbox,
    editor: Option<Editor>,
    limit_draft: Option<(Editor, String)>,
    comments: IssueComments,
    transitions: Vec<IssueTransition>,
    busy: bool,
    queue_busy: bool,
    queue_open: bool,
    check_pending: bool,
    edit_target: Option<(String, JiraField, String)>,
    syncing: bool,
    view_revision: u64,
    revision: u64,
    scroll: ScrollHandle,
}

impl Triage {
    pub(super) fn close(&mut self) {
        self.comments.keep(&self.input);
        *self = Self {
            generation: self.generation.wrapping_add(1),
            comments: std::mem::take(&mut self.comments),
            ..Self::default()
        };
    }

    fn repurpose(&mut self, editor: Editor, input: String) {
        self.comments.keep(&self.input);
        self.edit_target = None;
        self.editor = Some(editor);
        self.input = input;
    }

    pub(super) fn holds_comment(&self) -> bool {
        self.comments.holds(&self.input)
    }

    pub(super) fn discard_comments(&mut self) {
        self.comments.discard();
    }

    pub(super) fn edit(&mut self, text: String) {
        if self.editor == Some(Editor::Search) {
            self.inbox.query.clone_from(&text);
            self.inbox.filter();
            self.reveal();
        }
        if self.editor == Some(Editor::Build) && text != self.filters.query() {
            self.editor = Some(Editor::Jql);
            self.filters.open = None;
        }
        self.input = text;
    }

    fn reveal(&self) {
        reveal_row(&self.scroll, self.inbox.cursor, theme::sized(theme::ROW_H_PX));
    }

    fn current_jql(&self) -> Option<String> {
        self.inbox.views.first().map(|view| view.jql.clone())
    }
}

impl RepositoryView {
    pub(super) fn open_jira(&mut self, cx: &mut Context<Self>) {
        self.triage.close();
        self.triage.open = true;
        if self.issues.deselect() {
            self.refresh_issues(cx);
        }
        self.triage.busy = true;
        self.triage.focus_pending = true;
        let generation = self.triage.generation;
        self.spawn_tracked(
            copy::JOB_OPENING_JIRA_TRIAGE,
            self.runtime.triage_connections(),
            cx,
            move |view, result, cx| {
                if generation != view.triage.generation {
                    return;
                }
                view.triage.busy = false;
                match result {
                    Ok(connections) => {
                        view.triage.connections = connections;
                        view.run_triage(TriageAction::Load, cx);
                    }
                    Err(error) => view.report_read_error(copy::TRIAGE_FAILED, &error, cx),
                }
                cx.notify();
            },
        );
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(INTERVAL).await;
                let Some(entity) = this.upgrade() else { break };
                let active = entity.update(cx, |view, cx| {
                    if view.triage.generation != generation {
                        return false;
                    }
                    if view.triage.editor.is_none() {
                        view.refresh_triage(cx);
                    }
                    true
                });
                if !active {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn refresh_triage(&mut self, cx: &mut Context<Self>) {
        if self.triage.busy || self.triage.syncing {
            self.triage.refresh_pending = true;
            return;
        }
        self.triage.refresh_pending = false;
        if let Some(jql) = self.triage.current_jql() {
            self.run_triage(TriageAction::Sync(jql), cx);
        }
    }

    fn run_triage(&mut self, action: TriageAction, cx: &mut Context<Self>) {
        let syncing = matches!(action, TriageAction::Sync(_) | TriageAction::SetLimit { .. });
        if self.triage.busy
            || (self.triage.syncing
                && !matches!(action, TriageAction::Mark { .. } | TriageAction::Load))
        {
            return;
        }
        let Some(connection) = self.triage.connections.first().cloned() else { return };
        if syncing {
            self.triage.syncing = true;
            self.load_triage_links(cx);
        } else {
            self.triage.busy = true;
        }
        let revision = self.triage.revision;
        let current_view = self.triage.view_revision;
        let generation = self.triage.generation;
        let label = match action {
            TriageAction::Sync(_) | TriageAction::SetLimit { .. } => Some(copy::JOB_SYNCING_JIRA),
            TriageAction::Load => Some(copy::JOB_LOADING_JIRA_TRIAGE),
            TriageAction::Mark { .. } => None,
        };
        let work = self.runtime.triage(connection, action.clone());
        self.spawn_tracked(label, work, cx, move |view, result, cx| {
            if generation != view.triage.generation {
                return;
            }
            let state = &mut *view.triage;
            if syncing {
                state.syncing = false;
                if state.view_revision != current_view {
                    if state.editor.is_none() && !state.busy {
                        if state.inbox.views.is_empty() {
                            view.triage_editor(Editor::Build, cx);
                        } else {
                            view.refresh_triage(cx);
                        }
                    }
                    cx.notify();
                    return;
                }
            } else {
                state.busy = false;
            }
            let mut snapshots = match result {
                Ok(values) => values,
                Err(error) => {
                    if syncing && view.triage.refresh_pending {
                        view.refresh_triage(cx);
                    }
                    view.report_operation_error(copy::TRIAGE_FAILED, &error, cx);
                    cx.notify();
                    return;
                }
            };
            let inbox = &mut state.inbox;
            match action {
                TriageAction::Load => {
                    inbox.views = snapshots;
                    view.queue_action(JiraQueueAction::Load, cx);
                    let state = &mut *view.triage;
                    let inbox = &mut state.inbox;
                    inbox.activate(None);
                    state.reveal();
                    if state.inbox.views.is_empty() {
                        view.triage_editor(Editor::Build, cx);
                    } else {
                        view.refresh_triage(cx);
                    }
                }
                TriageAction::Sync(jql) | TriageAction::SetLimit { jql, .. } => {
                    if let Some(mut snapshot) = snapshots.pop() {
                        if revision != state.revision
                            && let Some(previous) = inbox.views.iter().find(|v| v.jql == jql)
                        {
                            snapshot.reviewed.clone_from(&previous.reviewed);
                            snapshot.selected.clone_from(&previous.selected);
                        }
                        let top = scrolled_top(&state.scroll, theme::sized(theme::ROW_H_PX));
                        if let Some(after) = inbox.refresh(snapshot, top) {
                            super::issues::shift_issue_scroll(&state.scroll, top, after);
                        } else {
                            state.reveal();
                        }
                        view.queue_action(JiraQueueAction::Check, cx);
                    }
                }
                TriageAction::Mark { jql, key, observed_update, selected } => {
                    state.revision = state.revision.wrapping_add(1);
                    let advance = inbox.current().is_some_and(|issue| issue.issue_id == key)
                        && inbox.views.first().is_some_and(|v| v.jql == jql);
                    let cursor = inbox.cursor;
                    if let Some(snapshot) = inbox.views.iter_mut().find(|v| v.jql == jql) {
                        snapshot.selected = selected;
                        if let Some(updated) = observed_update {
                            snapshot.reviewed.insert(key, updated);
                        } else {
                            snapshot.reviewed.remove(&key);
                        }
                    }
                    inbox.filter();
                    inbox.select(
                        cursor
                            + usize::from(
                                advance && observed_update.is_some() && !inbox.hide_reviewed,
                            ),
                    );
                    state.reveal();
                }
            }
            if view.triage.refresh_pending && !view.triage.syncing && !view.triage.busy {
                view.refresh_triage(cx);
            }
            cx.notify();
        });
        cx.notify();
    }

    fn triage_editor(&mut self, editor: Editor, cx: &mut Context<Self>) {
        let state = &mut *self.triage;
        if state.busy && editor != Editor::Search
            || state.syncing && matches!(editor, Editor::Build | Editor::Jql | Editor::Limit)
        {
            return;
        }
        state.comments.keep(&state.input);
        state.edit_target = None;
        state.limit_draft = None;
        state.input = match editor {
            Editor::Limit => {
                let jql = match state.editor {
                    Some(previous @ (Editor::Build | Editor::Jql))
                        if !state.input.trim().is_empty() =>
                    {
                        state.limit_draft = Some((previous, state.input.clone()));
                        state.input.trim().to_owned()
                    }
                    _ => {
                        let Some(jql) = state.current_jql() else { return };
                        jql
                    }
                };
                state
                    .inbox
                    .views
                    .iter()
                    .find(|view| view.jql == jql)
                    .map_or(store::jira_triage::DEFAULT_ISSUE_LIMIT, |view| view.window.limit)
                    .to_string()
            }
            Editor::Project => String::new(),
            Editor::Build => state.filters.query(),
            Editor::Search => state.inbox.query.clone(),
            Editor::Jql => state.inbox.views.first().map_or_else(String::new, |v| v.jql.clone()),
            Editor::Comment | Editor::Priority | Editor::Assign | Editor::Status => {
                if state.queue_busy {
                    return;
                }
                let Some(issue) = state.inbox.current() else { return };
                let field = match editor {
                    Editor::Comment => JiraField::Comment,
                    Editor::Priority => JiraField::Priority,
                    Editor::Assign => JiraField::Assignee,
                    Editor::Status => JiraField::Status,
                    _ => return,
                };
                state.edit_target = Some((issue.issue_id.clone(), field, field.current(issue)));
                if editor == Editor::Status {
                    state.transitions.clear();
                    state.input.clear();
                    state.editor = Some(Editor::Status);
                    let Some(connection) = state.connections.first().cloned() else { return };
                    let generation = state.generation;
                    let key = issue.issue_id.clone();
                    let work = self.runtime.jira_action(
                        self.path.clone(),
                        connection.connection_id.clone(),
                        key.clone(),
                        gitvane_core::issue_trackers::JiraIssueAction::Transitions,
                    );
                    self.focus_search(TRIAGE_INPUT_ID, cx);
                    self.spawn_tracked(
                        copy::JOB_LOADING_ISSUE_TRANSITIONS,
                        work,
                        cx,
                        move |view, result, cx| {
                            if generation != view.triage.generation
                                || view.triage.editor != Some(Editor::Status)
                                || view
                                    .triage
                                    .inbox
                                    .current()
                                    .is_none_or(|issue| issue.issue_id != key)
                            {
                                return;
                            }
                            match result {
                                Ok(choices) => view.triage.transitions = choices,
                                Err(error) => view.report_read_error(
                                    copy::ISSUE_TRANSITIONS_FAILED,
                                    &error,
                                    cx,
                                ),
                            }
                            cx.notify();
                        },
                    );
                    return;
                }
                if editor == Editor::Comment {
                    state.comments.open(&issue.connection_id, &issue.issue_id)
                } else {
                    String::new()
                }
            }
        };
        state.editor = Some(editor);
        self.focus_search(TRIAGE_INPUT_ID, cx);
    }

    fn finish_triage_input(&mut self, apply: bool, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut *self.triage;
        if !apply
            && state.editor == Some(Editor::Limit)
            && let Some((editor, draft)) = state.limit_draft.take()
        {
            state.input = draft;
            state.editor = Some(editor);
            self.focus_search(TRIAGE_INPUT_ID, cx);
            cx.notify();
            return;
        }
        let input = state.input.trim().to_owned();
        let action = if apply {
            match state.editor {
                Some(Editor::Limit) => {
                    if state.syncing || state.busy {
                        return;
                    }
                    let Some(limit) = input
                        .parse::<usize>()
                        .ok()
                        .filter(|value| store::jira_triage::IssueWindow::valid_limit(*value))
                    else {
                        self.warn(
                            copy::TRIAGE_INVALID_LIMIT,
                            Some(copy::triage_limit_range(store::jira_triage::MAX_ISSUE_LIMIT)),
                            cx,
                        );
                        return;
                    };
                    let Some(jql) = state
                        .limit_draft
                        .take()
                        .map(|(_, draft)| draft.trim().to_owned())
                        .or_else(|| state.current_jql())
                    else {
                        return;
                    };
                    Some(TriageAction::SetLimit { jql, limit })
                }
                Some(Editor::Project) => {
                    if state.filters.set_project(&input) {
                        self.show_query(cx);
                    }
                    return;
                }
                Some(Editor::Jql | Editor::Build) if !input.is_empty() => {
                    Some(TriageAction::Sync(input))
                }
                Some(Editor::Search) | None => None,
                Some(Editor::Jql | Editor::Build) => return,
                Some(_) => {
                    if input.is_empty() || state.queue_busy {
                        return;
                    }
                    let Some((key, field, base)) = state.edit_target.take() else { return };
                    state.comments.cancel();
                    let value = if field == JiraField::Assignee && input == ASSIGNEE_CLEAR {
                        String::new()
                    } else {
                        input
                    };
                    let edit = JiraEdit {
                        key,
                        field,
                        base,
                        value,
                        created_at: chrono::Utc::now().timestamp_millis(),
                    };
                    state.editor = None;
                    window.focus(&self.issues_list_focus, cx);
                    self.queue_action(JiraQueueAction::Enqueue(edit), cx);
                    return;
                }
            }
        } else {
            None
        };
        state.editor = None;
        window.focus(&self.issues_list_focus, cx);
        if let Some(action) = action {
            self.run_triage(action, cx);
        }
        cx.notify();
    }

    fn triage_command(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut *self.triage;
        let inbox = &mut state.inbox;
        let cursor = inbox.cursor;
        if state.editor.is_some() && key != KEY_ESCAPE {
            state.editor = None;
            window.focus(&self.issues_list_focus, cx);
        }
        match key {
            KEY_ESCAPE => {
                state.close();
                window.focus(&self.issues_list_focus, cx);
            }
            KEY_J | KEY_DOWN => inbox.select(cursor + 1),
            KEY_K | KEY_UP => inbox.select(cursor.saturating_sub(1)),
            KEY_SLASH => self.triage_editor(Editor::Search, cx),
            "f" => self.triage_editor(Editor::Build, cx),
            "q" => self.triage_editor(Editor::Jql, cx),
            "c" => self.triage_editor(Editor::Comment, cx),
            "a" => self.triage_editor(Editor::Assign, cx),
            "p" => self.triage_editor(Editor::Priority, cx),
            "s" => self.triage_editor(Editor::Status, cx),
            "l" => self.triage_editor(Editor::Limit, cx),
            "m" if !state.syncing && !state.busy => {
                let Some(view) = inbox.views.first() else { return };
                let Some(limit) = view.window.next_limit() else { return };
                let jql = view.jql.clone();
                self.run_triage(TriageAction::SetLimit { jql, limit }, cx);
            }
            "r" => self.refresh_triage(cx),
            "o" => state.queue_open = !state.queue_open,
            "z" => {
                let Some(last) =
                    inbox.queue.entries.last().filter(|entry| entry.state == OutboxState::Queued)
                else {
                    return;
                };
                let id = last.id;
                self.queue_action(JiraQueueAction::Discard(id), cx);
            }
            "h" => {
                inbox.hide_reviewed = !inbox.hide_reviewed;
                inbox.filter();
            }
            "v" if !state.busy && inbox.views.len() > 1 => {
                state.view_revision = state.view_revision.wrapping_add(1);
                inbox.views.rotate_left(1);
                inbox.query.clear();
                inbox.activate(None);
                self.refresh_triage(cx);
            }
            "t" if !state.busy && !state.queue_busy && state.connections.len() > 1 => {
                state.view_revision = state.view_revision.wrapping_add(1);
                state.comments.keep(&state.input);
                state.connections.rotate_left(1);
                state.inbox = Inbox::default();
                state.queue_open = false;
                state.edit_target = None;
                state.links_revision = state.links_revision.wrapping_add(1);
                state.links = None;
                state.filters = Filters::default();
                self.run_triage(TriageAction::Load, cx);
            }
            KEY_SPACE | "u" if !state.busy => {
                let Some(issue) = inbox.current() else { return };
                let snapshot = &inbox.views[0];
                let reviewed = key == KEY_SPACE;
                let next = cursor + usize::from(reviewed);
                let selected = inbox.rows.get(next).map(|&i| snapshot.issues[i].issue_id.clone());
                let action = TriageAction::Mark {
                    jql: snapshot.jql.clone(),
                    key: issue.issue_id.clone(),
                    observed_update: issue.updated_at_millis.filter(|_| reviewed),
                    selected,
                };
                self.run_triage(action, cx);
            }
            _ => return,
        }
        if matches!(key, KEY_J | KEY_K | KEY_UP | KEY_DOWN | "v" | "h") {
            self.triage.reveal();
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn saved_query_results(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.triage;
        let inbox = &state.inbox;
        let command = |cx: &Context<Self>, id: &'static str, label: String, key: &'static str| {
            secondary_button(
                id,
                label,
                cx.listener(move |this, _, window, cx| this.triage_command(key, window, cx)),
            )
        };
        let mut bar = layout::wrap(layout::NORMAL).items_center();
        if let Some(connection) = state.connections.first() {
            bar = bar
                .child(command(cx, "triage-connection", connection.label.clone(), "t"))
                .child(command(cx, "triage-next", copy::TRIAGE_VIEW.into(), "v"))
                .child(command(cx, "triage-filters", copy::TRIAGE_FILTERS.into(), "f"))
                .child(command(cx, "triage-jql", copy::TRIAGE_JQL_LABEL.into(), "q"))
                .child(command(cx, "triage-sync", copy::TRIAGE_REFRESH.into(), "r"))
                .child(command(cx, "triage-search", copy::TRIAGE_SEARCH.into(), KEY_SLASH))
                .child(command(
                    cx,
                    "triage-hide",
                    if inbox.hide_reviewed { copy::TRIAGE_ALL } else { copy::TRIAGE_HIDE }.into(),
                    "h",
                ));
        } else if !state.busy {
            bar = bar.child(muted_text(copy::ISSUES_NO_CONNECTION)).child(secondary_button(
                "triage-connect",
                copy::ISSUES_CONNECT,
                cx.listener(|_, _, _, cx| cx.emit(RepositoryEvent::OpenAccountSettings)),
            ));
        }
        let mut panel = v_flex().flex_1().min_h_0().gap_2().child(bar);
        if !state.connections.is_empty() {
            panel = panel.child(self.outbox_header(cx));
            if state.queue_open {
                panel = panel.child(self.outbox_panel(cx));
            }
        }
        if let Some(editor) = state.editor {
            if editor == Editor::Build {
                panel = panel.child(self.filter_bar(cx));
            }
            let label = match editor {
                Editor::Build => copy::TRIAGE_READY,
                Editor::Limit => copy::TRIAGE_LIMIT,
                Editor::Project => copy::TRIAGE_PROJECT,
                Editor::Jql => copy::TRIAGE_JQL,
                Editor::Comment => copy::JIRA_COMMENT_PLACEHOLDER,
                Editor::Priority => copy::TRIAGE_PRIORITY,
                Editor::Assign => copy::TRIAGE_ASSIGN,
                Editor::Search => copy::TRIAGE_SEARCH,
                Editor::Status => copy::TRIAGE_STATUS,
            };
            let label = match (&state.edit_target, editor) {
                (
                    Some((key, _, _)),
                    Editor::Comment | Editor::Assign | Editor::Priority | Editor::Status,
                ) => format!("{key} · {label}"),
                _ => label.to_owned(),
            };
            let input = self.search_field(TRIAGE_INPUT_ID).flex_1().capture_key_down(cx.listener(
                |this, event: &KeyDownEvent, window, cx| {
                    let key = event.keystroke.key.as_str();
                    if matches!(key, KEY_ENTER | KEY_ESCAPE) {
                        cx.stop_propagation();
                        this.finish_triage_input(key == KEY_ENTER, window, cx);
                    }
                },
            ));
            panel = panel.child(
                layout::inline(layout::NORMAL)
                    .child(muted_text(label))
                    .child(input)
                    .when(
                        matches!(editor, Editor::Jql | Editor::Build)
                            && !state.input.trim().is_empty(),
                        |bar| {
                            bar.child(secondary_button(
                                "triage-custom-limit",
                                copy::TRIAGE_CUSTOM_LIMIT,
                                cx.listener(|this, _, _, cx| this.triage_editor(Editor::Limit, cx)),
                            ))
                        },
                    )
                    .child(secondary_button(
                        "triage-apply",
                        if matches!(editor, Editor::Jql | Editor::Build | Editor::Limit) {
                            copy::TRIAGE_SYNC
                        } else if matches!(
                            editor,
                            Editor::Comment | Editor::Assign | Editor::Status | Editor::Priority
                        ) {
                            if inbox.queue.automatic {
                                copy::JIRA_QUEUE_AUTO_SAVE
                            } else {
                                copy::JIRA_QUEUE_SAVE
                            }
                        } else {
                            copy::TRIAGE_APPLY
                        },
                        cx.listener(|this, _, window, cx| {
                            this.finish_triage_input(true, window, cx)
                        }),
                    ))
                    .child(secondary_button(
                        "triage-cancel",
                        copy::TRIAGE_CANCEL,
                        cx.listener(|this, _, window, cx| {
                            this.triage.comments.cancel();
                            this.finish_triage_input(false, window, cx)
                        }),
                    )),
            );
            if editor == Editor::Status {
                let choices = state
                    .transitions
                    .iter()
                    .map(|t| format!("{} · {}", t.id, t.name))
                    .collect::<Vec<_>>()
                    .join("    ");
                panel = panel.child(muted_text(if choices.is_empty() {
                    copy::TRIAGE_NO_STATUS.to_owned()
                } else {
                    choices
                }));
            }
        }
        let mut body = h_flex()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .id("triage-body")
            .track_focus(&self.issues_list_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers == Default::default() {
                    this.triage_command(event.keystroke.key.as_str(), window, cx);
                }
            }));
        let Some(view) = inbox.views.first() else {
            return panel.child(body.when(!state.connections.is_empty(), |el| {
                el.child(empty_state(copy::TRIAGE_EMPTY, None, TRIAGE_VIEW_EMPTY_SELECTOR))
            }));
        };
        let mut limits = layout::wrap(layout::NORMAL).items_center();
        if view.window.has_more {
            limits = limits.child(muted_text(copy::triage_limited(view.issues.len())));
        }
        if state.editor.is_none() {
            if let Some(next) = view.window.next_limit() {
                limits = limits.child(command(cx, "triage-more", copy::triage_more(next), "m"));
            } else if view.window.has_more {
                limits = limits.child(muted_text(copy::TRIAGE_NARROW));
            }
            limits = limits.child(command(
                cx,
                "triage-limit",
                copy::triage_limit(view.window.limit),
                "l",
            ));
        }
        let range = scrolled_rows(&state.scroll, inbox.rows.len(), theme::sized(theme::ROW_H_PX));
        let rows = range
            .clone()
            .map(|index| {
                let original = &view.issues[inbox.rows[index]];
                let issue = inbox.displayed(inbox.rows[index], original);
                let pending = inbox.pending(inbox.rows[index]);
                let triaged = view.reviewed.contains_key(&issue.issue_id);
                h_flex()
                    .id(("triage-row", index))
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(theme::sized(theme::ROW_H_PX)))
                    .cursor_pointer()
                    .when(index == inbox.cursor, |row| row.bg(theme::palette().accent_bg.rgba()))
                    .border_b_1()
                    .border_color(rgb(theme::palette().border))
                    .child(issue_cells(
                        index,
                        issue,
                        triaged.then(|| reviewed(view, issue)),
                        pending,
                        crate::molecules::state_pill(issue),
                        None,
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.triage.editor = None;
                        this.triage.inbox.select(index);
                        window.focus(&this.issues_list_focus, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        body = body.child(
            v_flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .when(inbox.rows.is_empty(), |list| {
                    list.child(empty_state(
                        copy::ISSUES_NO_RESULTS,
                        None,
                        TRIAGE_ROWS_EMPTY_SELECTOR,
                    ))
                })
                .child(virtual_list(
                    "triage-rows",
                    &state.scroll,
                    inbox.rows.len(),
                    range,
                    theme::sized(theme::ROW_H_PX),
                    rows,
                )),
        );
        if let Some(issue) = inbox.current() {
            let done = view.reviewed.contains_key(&issue.issue_id);
            let mut side = v_flex()
                .w(relative(0.39))
                .min_w(px(theme::PANE_ASIDE_MIN_PX))
                .min_h_0()
                .border_l_1()
                .border_color(rgb(theme::palette().border));
            let header = h_flex()
                .px_3()
                .py_1()
                .gap_2()
                .items_center()
                .child(issue_icon(issue, view.issues.len()))
                .child(secondary_button(
                    "jira-open",
                    issue.issue_id.clone(),
                    cx.listener(|this, _, _, cx| {
                        let Some(issue) = this.triage.inbox.current() else { return };
                        let key = issue.issue_id.clone();
                        let connection = issue.connection_id.clone();
                        this.open_issue_in_list(&key, Some(&connection), cx);
                    }),
                ))
                .child(secondary_button(
                    "jira-browser",
                    copy::REPO_PR_OPEN_BROWSER,
                    cx.listener(|this, _, _, cx| {
                        let Some(connection) = this.triage.connections.first() else { return };
                        let Some(issue) = this.triage.inbox.current() else { return };
                        let url =
                            providers::issue_tracker::ValidatedTrackerConnection::new(connection)
                                .and_then(|validated| validated.issue_url(&issue.issue_id));
                        open_external(
                            url.map(Some),
                            copy::ISSUE_OPEN_FAILED,
                            &this.messages,
                            None,
                            cx,
                        );
                    }),
                ))
                .child(div().ml_auto().child(if reviewed(view, issue) {
                    command(cx, "unmark", copy::TRIAGE_UNMARK.into(), "u")
                } else {
                    command(cx, "mark", copy::TRIAGE_MARK.into(), KEY_SPACE)
                }));
            side = side.child(header).child(
                layout::wrap(layout::COMPACT)
                    .items_center()
                    .px_3()
                    .child(command(cx, "jira-status", copy::ISSUES_COLUMN_STATE.into(), "s"))
                    .child(command(cx, "jira-assign", copy::ISSUES_COLUMN_ASSIGNEE.into(), "a"))
                    .child(command(cx, "jira-priority", copy::ISSUES_COLUMN_PRIORITY.into(), "p"))
                    .child(command(cx, "jira-comment", copy::JIRA_COMMENT.into(), "c")),
            );
            if done {
                side = side.child(
                    muted_text(if reviewed(view, issue) {
                        copy::TRIAGE_DONE
                    } else {
                        copy::TRIAGE_CHANGED
                    })
                    .px_3(),
                );
            }
            body = body.child(
                side.child(
                    scroll_column(gpui::SharedString::from(format!(
                        "triage-detail-{}",
                        issue.issue_id
                    )))
                    .child(self.triage_detail(issue, None, true, cx).stacked()),
                ),
            );
        }
        let age = relative_short(view.synced_at / MILLIS, epoch_seconds(SystemTime::now()));
        panel
            .child(limits.child(muted_text(format!("{}    {}", view.jql, inbox.query))))
            .child(body)
            .child(layout::inline(layout::NORMAL).child(muted_text(match view.freshness {
                store::jira_triage::Freshness::Fresh => {
                    copy::triage_progress(inbox.reviewed_count, view.issues.len(), age)
                }
                store::jira_triage::Freshness::NeedsResync => copy::TRIAGE_STALE.to_owned(),
            })))
            .child(
                layout::inline(layout::COMPACT)
                    .child(muted_text(copy::TRIAGE_KEYS))
                    .child(info_hint(TRIAGE_KEYS_ID, copy::TRIAGE_KEYS, copy::TRIAGE_KEY_LIST)),
            )
    }
}

impl RepositoryView {
    fn filter_bar(&self, cx: &mut Context<Self>) -> Div {
        let filters = &self.triage.filters;
        let mut bar = layout::wrap(layout::COMPACT).items_center();
        for (facet, label) in Facet::ALL.into_iter().zip(copy::TRIAGE_FILTER_NAMES) {
            let selected = filters.selected.get(&facet).map_or(label, |item| item.label.as_str());
            let toggle =
                move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    let open = &mut this.triage.filters.open;
                    *open = if *open == Some(facet) { None } else { Some(facet) };
                    cx.notify();
                };
            let trigger = secondary_button(
                ("filter-trigger", facet as usize),
                format!("{selected}  ▾"),
                cx.listener(toggle),
            );
            let trigger = open_on_arrows(trigger, filters.open == Some(facet), cx.listener(toggle));
            let menu = (filters.open == Some(facet)).then(|| {
                let mut options = Vec::new();
                if facet == Facet::Project {
                    options.push(menu_row(
                        "filter-project",
                        copy::TRIAGE_ADD,
                        false,
                        press(cx.listener(|this, _, _, cx| {
                            this.triage.filters.open = None;
                            this.triage.repurpose(Editor::Project, String::new());
                            this.focus_search(TRIAGE_INPUT_ID, cx);
                        })),
                    ));
                }
                options.push(menu_row(
                    "filter-clear",
                    copy::TRIAGE_CLEAR,
                    false,
                    press(cx.listener(move |this, _, _, cx| {
                        this.triage.filters.selected.remove(&facet);
                        this.show_query(cx);
                    })),
                ));
                for (i, item) in facet.choices(&self.triage.inbox.views).into_iter().enumerate() {
                    options.push(menu_row(
                        ("filter-option", i),
                        item.label.clone(),
                        false,
                        press(cx.listener(move |this, _, _, cx| {
                            this.triage.filters.selected.insert(facet, item.clone());
                            this.show_query(cx);
                        })),
                    ));
                }
                let rows = options.into_iter().map(IntoElement::into_any_element).collect();
                menu_list("triage-options", rows, None)
            });
            bar = bar.child(dropdown_host(
                ("triage-filter", facet as usize),
                trigger,
                menu,
                theme::TAB_MENU_WIDTH_PX,
                DropdownAlign::Start,
                cx.listener(|this, _, _, cx| {
                    this.triage.filters.open = None;
                    cx.notify();
                }),
            ));
        }
        bar
    }

    fn show_query(&mut self, cx: &mut Context<Self>) {
        self.triage.filters.open = None;
        let query = self.triage.filters.query();
        self.triage.repurpose(Editor::Build, query);
        self.focus_search(TRIAGE_INPUT_ID, cx);
    }
}

impl RepositoryView {
    fn load_triage_links(&mut self, cx: &mut Context<Self>) {
        let Some(connection) = self.triage.connections.first() else { return };
        self.load_issue_links(
            connection.connection_id.clone(),
            self.triage.connections.len() == 1,
            cx,
        );
    }

    pub(super) fn load_issue_links(
        &mut self,
        connection_id: String,
        only_tracker: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.triage.open && self.triage.links_connection.as_ref() == Some(&connection_id) {
            return;
        }
        if self.triage.links_connection.as_ref() != Some(&connection_id) {
            self.triage.links = None;
        }
        self.triage.links_connection = Some(connection_id.clone());
        let work = self.runtime.triage_links(self.path.clone(), connection_id, only_tracker);
        self.triage.links_revision = self.triage.links_revision.wrapping_add(1);
        let revision = self.triage.links_revision;
        let generation = self.triage.generation;
        self.spawn_tracked(copy::JOB_LOADING_JIRA_LINKS, work, cx, move |view, result, cx| {
            if generation != view.triage.generation || revision != view.triage.links_revision {
                return;
            }
            match result {
                Ok(links) => view.triage.links = links,
                Err(error) => {
                    if view.triage.links.is_none() {
                        view.triage.links_connection = None;
                    }
                    view.report_read_error(copy::TRIAGE_PR_ERROR, &error, cx)
                }
            }
            cx.notify();
        });
    }

    fn triage_section(
        &self,
        label: &'static str,
        action: Option<gpui::AnyElement>,
        content: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let closed = self.triage.collapsed.contains(label);
        let glyph = if closed { IconName::ChevronRight } else { IconName::ChevronDown };
        let title = h_flex()
            .id(label)
            .cursor_pointer()
            .gap_1()
            .items_center()
            .child(icon(glyph, theme::palette().text_muted))
            .child(caps_title(label))
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.triage.collapsed.remove(label) {
                    this.triage.collapsed.insert(label);
                }
                window.focus(&this.issues_list_focus, cx);
                cx.notify();
            }));
        layout::column(layout::NORMAL)
            .py_2()
            .border_t_1()
            .border_color(rgb(theme::palette().border))
            .child(section_frame(
                title,
                action.map(|action| div().ml_auto().child(action)),
                (!closed).then(|| content.min_w_0()),
            ))
    }

    pub(super) fn triage_detail(
        &self,
        issue: &TrackerIssuePreview,
        composer: Option<Div>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> crate::molecules::DetailColumns {
        let images = self
            .issues
            .provider_repository()
            .filter(|repository| repository.connection_id == issue.connection_id)
            .map_or_else(
                || {
                    crate::description_images::DescriptionImages::issue(
                        &issue.connection_id,
                        &issue.issue_id,
                    )
                },
                |repository| {
                    crate::description_images::DescriptionImages::new(
                        &repository.connection_id,
                        &repository.remote_id,
                        &repository.full_path,
                        None,
                    )
                },
            );
        let attachments = issue
            .details
            .as_ref()
            .and_then(|details| details.jira.as_ref())
            .filter(|data| !data.attachments.is_empty())
            .map(|data| self.attachment_list(issue, &data.attachments, cx));
        let pull_requests = if self.triage.links_connection.as_ref() == Some(&issue.connection_id)
            && let Some(links) = &self.triage.links
            && let Some(numbers) = links.links.get(&issue.issue_id)
        {
            let mut prs = layout::column(layout::COMPACT);
            for &number in numbers {
                let repo = &links.repository;
                let title =
                    links.titles.get(&number).map_or(repo.full_path.as_str(), String::as_str);
                let target = ReviewTarget {
                    connection_id: repo.connection_id.clone(),
                    remote_id: repo.remote_id.clone(),
                    full_path: repo.full_path.clone(),
                    web_url: Some(repo.web_url.clone()),
                    can_write: Some(repo.can_write),
                    provider_kind: Some(links.kind),
                    number,
                    title: title.to_owned(),
                    reference_urls: Some(Arc::new(
                        gitvane_core::provider_commands::ReferenceUrls::new(
                            links.kind,
                            &repo.web_url,
                        ),
                    )),
                    avatar_origin: providers::avatar::AvatarOrigin::for_connection(
                        links.kind,
                        &repo.web_url,
                    ),
                    state: None,
                    summary: None,
                    stack_designation: None,
                    source: None,
                    list: None,
                };
                prs = prs.child(secondary_button(
                    ("triage-pr", number),
                    copy::triage_pr(number, title),
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(RepositoryEvent::OpenReview(target.clone()))
                    }),
                ));
            }
            Some(prs)
        } else {
            None
        };
        let branches = self.issues.branches_mentioning(&issue.issue_id);
        let has_development = self.triage.open || !branches.is_empty();
        let development = layout::column(layout::COMPACT)
            .children(branches.into_iter().map(muted_text))
            .when(self.triage.open, |development| {
                development.child(
                    layout::inline(layout::COMPACT)
                        .flex_wrap()
                        .child(secondary_button(
                            "jira-start",
                            copy::ISSUE_START_WORK,
                            cx.listener(|this, _, _, cx| {
                                if this.issues.write_busy {
                                    return;
                                }
                                let Some(issue) = this.triage.inbox.current() else { return };
                                match crate::model::IssuesModel::branch_for(issue) {
                                    Ok(operation) => this.start_issue_work(operation, cx),
                                    Err(error) => this.report_operation_error(
                                        copy::ISSUE_BRANCH_FAILED,
                                        &error,
                                        cx,
                                    ),
                                }
                            }),
                        ))
                        .child(secondary_button(
                            JIRA_AGENT_ID,
                            copy::ISSUE_GIVE_TO_AGENT,
                            cx.listener(|this, _, _, cx| {
                                if let Some(issue) = this.triage.inbox.current() {
                                    cx.emit(RepositoryEvent::GiveToAgent(
                                        crate::model::IssuesModel::ticket_of(
                                            issue,
                                            this.path.clone(),
                                        ),
                                    ));
                                }
                            }),
                        ))
                        .child(secondary_button(
                            "jira-flow",
                            copy::JIRA_PREPARE_FLOW,
                            cx.listener(|this, _, _, cx| {
                                if let Some(issue) = this.triage.inbox.current() {
                                    cx.emit(RepositoryEvent::PrepareAgentFlow(
                                        crate::model::IssuesModel::flow_for(
                                            issue,
                                            this.path.clone(),
                                        ),
                                    ));
                                }
                            }),
                        )),
                )
            });
        let binding = self.settings.issue_binding();
        let connection_id = issue.connection_id.clone();
        let entity = cx.entity();
        let on_linked: crate::molecules::LinkedIssueOpen =
            Rc::new(move |key: &str, cx: &mut gpui::App| {
                let connection_id = connection_id.clone();
                entity.update(cx, |view, cx| {
                    view.open_linked_reference(key, Some(connection_id.as_str()), cx)
                });
            });
        let on_browser: crate::molecules::LinkedIssueOpen = {
            let entity = cx.entity();
            let connection_id = issue.connection_id.clone();
            Rc::new(move |key, cx| {
                entity.update(cx, |view, cx| {
                    if crate::model::is_browsable(key) {
                        open_external(
                            Ok(Some(key.to_owned())),
                            copy::ISSUE_OPEN_FAILED,
                            &view.messages,
                            None,
                            cx,
                        );
                    } else {
                        let opening = view.runtime.open_issue(
                            view.path.clone(),
                            connection_id.clone(),
                            key.to_owned(),
                        );
                        view.spawn_tracked(
                            copy::JOB_OPENING_ISSUE,
                            opening,
                            cx,
                            |view, outcome, cx| {
                                if let Err(error) = outcome {
                                    view.report_operation_error(
                                        copy::ISSUE_OPEN_FAILED,
                                        &error,
                                        cx,
                                    );
                                }
                            },
                        );
                    }
                });
            })
        };
        let on_pull_request: crate::molecules::LinkedIssueOpen = {
            let entity = cx.entity();
            Rc::new(move |key: &str, cx: &mut gpui::App| {
                entity.update(cx, |view, cx| view.open_linked_reference(key, None, cx));
            })
        };
        let (comment_order, comment_expanded, subtasks_show_all, linked_resolved_expanded) =
            if self.triage.open {
                (
                    self.triage.inbox.comment_order(),
                    self.triage.inbox.comment_expanded(),
                    self.triage.inbox.subtasks_show_all(),
                    self.triage.inbox.linked_resolved_expanded(),
                )
            } else {
                (
                    self.issues.comment_order(),
                    self.issues.comment_expanded(),
                    self.issues.subtasks_show_all(),
                    self.issues.linked_resolved_expanded(),
                )
            };
        let description_loading = !self.triage.open && self.issues.description_loading();
        let props = crate::molecules::IssueDetailProps {
            issue,
            now: epoch_seconds(SystemTime::now()),
            attachments,
            composer,
            pull_requests,
            development: has_development.then_some(development),
            compact,
            shows_points: self.triage.open
                || self.issues.tracker_connection(&issue.connection_id).is_some_and(|connection| {
                    connection.source == shared_types::TrackerSource::Jira
                }),
            on_issue: Some(&on_linked),
            on_browser: Some(&on_browser),
            on_pull_request: Some(&on_pull_request),
            comment_order,
            comment_expanded,
            subtasks_show_all,
            linked_resolved_expanded,
            description_loading,
        };
        let handler = bind(&cx.entity(), Self::issues_action);
        let issues = &self.issues;
        crate::molecules::issue_detail_content(
            props,
            move |id, text| {
                let text = issues.linkify(&id, &text, binding);
                images.clone().wrap(id, text).into_any_element()
            },
            |label, action, content| self.triage_section(label, action, content, cx),
            &handler,
        )
    }
}
