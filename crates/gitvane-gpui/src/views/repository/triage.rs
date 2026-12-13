mod outbox;
use super::{RepositoryEvent, RepositoryView};
use crate::atoms::{IconName, TooltipExt, avatar, icon, markdown_text, press};
use crate::atoms::{
    muted_text, reveal_row, scroll_column, scrolled_rows, secondary_button, section_title,
    virtual_list,
};
use crate::element_ids::{
    KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_J, KEY_K, KEY_SLASH, KEY_SPACE, KEY_UP, TRIAGE_INPUT_ID,
};
use crate::model::{
    ReviewTarget, initials,
    times::absolute_label,
    triage::{Facet, Filters, resume_after_refresh, story_points},
};
use crate::model::{
    assignee_label,
    times::{epoch_seconds, relative_short},
    triage::{Inbox, field, reviewed},
};
use crate::molecules::{DropdownAlign, dropdown_host, menu_row};
use crate::{copy, theme};
use gitvane_core::issue_intake::TriageAction;
use gitvane_core::repository_pull_requests::TriageLinks;
use gpui::{Context, Div, KeyDownEvent, ScrollHandle, Window, div, prelude::*, px, rgb};
use gpui::{Image, ImageFormat, ObjectFit, img, relative};
use gpui_base::{h_flex, v_flex};
use shared_types::jira_outbox::{JiraEdit, JiraField, JiraQueueAction};
use shared_types::outbox::OutboxState;
use shared_types::{JiraTransition, TrackerConnection, TrackerIssuePreview};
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
    links_revision: u64,
    collapsed: std::collections::BTreeSet<&'static str>,
    inbox: Inbox,
    editor: Option<Editor>,
    limit_draft: Option<(Editor, String)>,
    transitions: Vec<JiraTransition>,
    busy: bool,
    queue_busy: bool,
    queue_open: bool,
    check_pending: bool,
    edit_target: Option<(String, JiraField, String)>,
    syncing: bool,
    view_revision: u64,
    revision: u64,
    stale: bool,
    scroll: ScrollHandle,
}

impl Triage {
    pub(super) fn close(&mut self) {
        *self = Self { generation: self.generation.wrapping_add(1), ..Self::default() };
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
        reveal_row(&self.scroll, self.inbox.cursor, theme::ROW_H_PX);
    }

    fn current_jql(&self) -> Option<String> {
        self.inbox.views.first().map(|view| view.jql.clone())
    }
}

impl RepositoryView {
    pub(super) fn open_jira(&mut self, cx: &mut Context<Self>) {
        self.triage.close();
        self.triage.open = true;
        self.triage.busy = true;
        self.triage.focus_pending = true;
        let generation = self.triage.generation;
        self.spawn_tracked(None, self.runtime.triage_connections(), cx, move |view, result, cx| {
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
        });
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
        let work = self.runtime.triage(connection, action.clone());
        self.spawn_tracked(None, work, cx, move |view, result, cx| {
            if generation != view.triage.generation {
                return;
            }
            let state = &mut view.triage;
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
                    state.stale |= syncing;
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
                    let state = &mut view.triage;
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
                    state.stale = false;
                    if let Some(mut snapshot) = snapshots.pop() {
                        let selected = resume_after_refresh(inbox, &snapshot);
                        if inbox.views.first().is_none_or(|old| old.jql != jql) {
                            inbox.query.clear();
                        }
                        if revision != state.revision
                            && let Some(previous) = inbox.views.iter().find(|v| v.jql == jql)
                        {
                            snapshot.reviewed.clone_from(&previous.reviewed);
                            snapshot.selected.clone_from(&previous.selected);
                        }
                        inbox.views.retain(|v| v.jql != jql);
                        inbox.views.insert(0, snapshot);
                        inbox.activate(selected);
                        state.reveal();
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
        let state = &mut self.triage;
        if state.busy && editor != Editor::Search
            || state.syncing && matches!(editor, Editor::Build | Editor::Jql | Editor::Limit)
        {
            return;
        }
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
                    let work = self.runtime.triage_transitions(connection, key.clone());
                    self.focus_search(TRIAGE_INPUT_ID, cx);
                    self.spawn_tracked(None, work, cx, move |view, result, cx| {
                        if generation != view.triage.generation
                            || view.triage.editor != Some(Editor::Status)
                            || view.triage.inbox.current().is_none_or(|issue| issue.issue_id != key)
                        {
                            return;
                        }
                        match result {
                            Ok(choices) => view.triage.transitions = choices,
                            Err(error) => {
                                view.report_read_error(copy::JIRA_TRANSITIONS_FAILED, &error, cx)
                            }
                        }
                        cx.notify();
                    });
                    return;
                }
                String::new()
            }
        };
        state.editor = Some(editor);
        self.focus_search(TRIAGE_INPUT_ID, cx);
    }

    fn finish_triage_input(&mut self, apply: bool, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.triage;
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
                    let value = if field == JiraField::Assignee && input == "unassign" {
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
        let state = &mut self.triage;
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
                state.stale = false;
                inbox.views.rotate_left(1);
                inbox.query.clear();
                inbox.activate(None);
                self.refresh_triage(cx);
            }
            "t" if !state.busy && !state.queue_busy && state.connections.len() > 1 => {
                state.view_revision = state.view_revision.wrapping_add(1);
                state.stale = false;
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
        self.triage.reveal();
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn triage_panel(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.triage;
        let inbox = &state.inbox;
        let command = |cx: &Context<Self>, id: &'static str, label: String, key: &'static str| {
            secondary_button(
                id,
                label,
                cx.listener(move |this, _, window, cx| this.triage_command(key, window, cx)),
            )
        };
        let mut bar = h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(section_title(copy::ISSUES_SOURCE_JIRA))
            .child(command(cx, "triage-back", copy::ISSUES_TITLE.into(), KEY_ESCAPE));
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
        let mut panel = v_flex().size_full().gap_2().p_2().child(bar);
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
                h_flex()
                    .gap_2()
                    .items_center()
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
        if state.syncing {
            panel = panel.child(muted_text(copy::TRIAGE_LOADING));
        }
        if state.stale {
            panel = panel.child(muted_text(copy::TRIAGE_STALE));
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
                el.child(muted_text(copy::TRIAGE_EMPTY))
            }));
        };
        let mut limits = h_flex().flex_wrap().gap_2().items_center();
        if view.window.has_more {
            limits = limits.child(muted_text(copy::triage_limited(view.issues.len())));
        }
        if !state.syncing && !state.busy && state.editor.is_none() {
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
        let range = scrolled_rows(&state.scroll, inbox.rows.len(), theme::ROW_H_PX);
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
                    .h(px(theme::ROW_H_PX))
                    .cursor_pointer()
                    .when(index == inbox.cursor, |row| row.bg(theme::palette().accent_bg.rgba()))
                    .border_b_1()
                    .border_color(rgb(theme::palette().border))
                    .child(div().w(px(theme::ICON_MD_PX)).flex_none().when(triaged, |el| {
                        if reviewed(view, issue) {
                            el.child(icon(IconName::CheckCheck, theme::palette().success))
                        } else {
                            el.child(icon(IconName::RefreshCw, theme::palette().warning))
                        }
                    }))
                    .when(pending, |row| row.child(icon(IconName::Clock, theme::palette().warning)))
                    .child(issue_icon(issue, index))
                    .child(muted_text(issue.issue_id.clone()).flex_none())
                    .child(div().flex_1().min_w_0().truncate().child(issue.summary.clone()))
                    .child(
                        crate::molecules::state_pill(issue)
                            .max_w(px(theme::ISSUE_STATE_WIDTH_PX))
                            .overflow_hidden(),
                    )
                    .child(
                        muted_text(story_points(issue).to_owned())
                            .w(px(theme::CONTROL_H_PX))
                            .text_center(),
                    )
                    .child(priority_icon(issue, index))
                    .child(assignee_icon(issue, index))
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
                .when(inbox.rows.is_empty(), |list| list.child(muted_text(copy::ISSUES_NO_RESULTS)))
                .child(virtual_list(
                    "triage-rows",
                    &state.scroll,
                    inbox.rows.len(),
                    range,
                    theme::ROW_H_PX,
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
                        let Some(connection) = this.triage.connections.first() else { return };
                        let Some(issue) = this.triage.inbox.current() else { return };
                        match providers::issue_tracker::ValidatedTrackerConnection::new(connection)
                            .and_then(|validated| validated.issue_url(&issue.issue_id))
                        {
                            Ok(url) => cx.open_url(&url),
                            Err(error) => {
                                this.report_read_error(copy::ISSUE_OPEN_FAILED, &error, cx)
                            }
                        }
                    }),
                ))
                .child(div().ml_auto().child(if reviewed(view, issue) {
                    command(cx, "unmark", copy::TRIAGE_UNMARK.into(), "u")
                } else {
                    command(cx, "mark", copy::TRIAGE_MARK.into(), KEY_SPACE)
                }));
            side = side.child(header).child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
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
                    .child(self.triage_detail(issue, cx)),
                ),
            );
        }
        let count = view.issues.iter().filter(|issue| reviewed(view, issue)).count();
        let age = relative_short(view.synced_at / MILLIS, epoch_seconds(SystemTime::now()));
        panel
            .child(limits.child(muted_text(format!("{}    {}", view.jql, inbox.query))))
            .child(body)
            .child(muted_text(copy::triage_progress(count, view.issues.len(), age)))
            .child(muted_text(copy::TRIAGE_KEYS))
    }
}

impl RepositoryView {
    fn filter_bar(&self, cx: &mut Context<Self>) -> Div {
        let filters = &self.triage.filters;
        let mut bar = h_flex().flex_wrap().gap_1();
        for (facet, label) in Facet::ALL.into_iter().zip(copy::TRIAGE_FILTER_NAMES) {
            let selected = filters.selected.get(&facet).map_or(label, |item| item.label.as_str());
            let trigger = secondary_button(
                ("filter-trigger", facet as usize),
                format!("{selected}  ▾"),
                cx.listener(move |this, _, _, cx| {
                    let open = &mut this.triage.filters.open;
                    *open = if *open == Some(facet) { None } else { Some(facet) };
                    cx.notify();
                }),
            );
            let menu = (filters.open == Some(facet)).then(|| {
                let mut options = v_flex()
                    .id("triage-options")
                    .max_h(px(theme::GRAPH_MENU_MAX_HEIGHT_PX))
                    .overflow_y_scroll();
                if facet == Facet::Project {
                    options = options.child(menu_row(
                        "filter-project",
                        copy::TRIAGE_ADD,
                        false,
                        press(cx.listener(|this, _, _, cx| {
                            this.triage.filters.open = None;
                            this.triage.editor = Some(Editor::Project);
                            this.triage.input.clear();
                            this.focus_search(TRIAGE_INPUT_ID, cx);
                        })),
                    ));
                }
                options = options.child(menu_row(
                    "filter-clear",
                    copy::TRIAGE_CLEAR,
                    false,
                    press(cx.listener(move |this, _, _, cx| {
                        this.triage.filters.selected.remove(&facet);
                        this.show_query(cx);
                    })),
                ));
                for (i, item) in facet.choices(&self.triage.inbox.views).into_iter().enumerate() {
                    options = options.child(menu_row(
                        ("filter-option", i),
                        item.label.clone(),
                        false,
                        press(cx.listener(move |this, _, _, cx| {
                            this.triage.filters.selected.insert(facet, item.clone());
                            this.show_query(cx);
                        })),
                    ));
                }
                options.into_any_element()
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
        self.triage.editor = Some(Editor::Build);
        self.triage.input = self.triage.filters.query();
        self.focus_search(TRIAGE_INPUT_ID, cx);
    }
}

fn issue_icon(issue: &TrackerIssuePreview, index: usize) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    let name = field(&issue.issue_type);
    let (glyph, color) = match name.to_ascii_lowercase().as_str() {
        "bug" | "defect" => (IconName::Bug, palette.danger),
        "task" => (IconName::SquareCheck, palette.blue),
        "story" | "user story" => (IconName::Bookmark, palette.success),
        "epic" => (IconName::Zap, palette.accent),
        "subtask" | "sub-task" => (IconName::ListTree, palette.teal),
        _ => (IconName::CircleDot, palette.text_muted),
    };
    div().id(("triage-type", index)).child(icon(glyph, color)).hint(name.to_owned())
}

fn priority_icon(issue: &TrackerIssuePreview, index: usize) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    let name = field(&issue.priority);
    let (glyph, color) = match name.to_ascii_lowercase().as_str() {
        "highest" | "blocker" | "critical" => (IconName::ChevronsUp, palette.danger),
        "high" | "major" => (IconName::ChevronUp, palette.danger),
        "medium" | "normal" => (IconName::Equal, palette.warning),
        "low" | "minor" => (IconName::ChevronDown, palette.blue),
        "lowest" | "trivial" => (IconName::ChevronsDown, palette.blue),
        _ => (IconName::Minus, palette.text_muted),
    };
    div().id(("triage-priority", index)).child(icon(glyph, color)).hint(name.to_owned())
}

fn assignee_icon(issue: &TrackerIssuePreview, index: usize) -> gpui::Stateful<Div> {
    let cell = div().id(("triage-assignee", index)).w(px(theme::ISSUE_AVATAR_PX));
    if let Some(person) = issue.assignees.first() {
        let name = assignee_label(person);
        cell.child(avatar(initials(name), theme::ISSUE_AVATAR_PX)).hint(name.to_owned())
    } else {
        cell.child(icon(IconName::UserRound, theme::palette().text_muted))
            .hint(copy::ISSUE_UNASSIGNED)
    }
}

fn property(label: impl Into<gpui::SharedString>, value: impl Into<gpui::SharedString>) -> Div {
    h_flex()
        .items_start()
        .gap_2()
        .child(muted_text(label).w(relative(0.42)))
        .child(div().min_w_0().flex_1().child(value.into()))
}

impl RepositoryView {
    fn load_triage_links(&mut self, cx: &mut Context<Self>) {
        let Some(connection) = self.triage.connections.first() else { return };
        let work = self.runtime.triage_links(
            self.path.clone(),
            connection.connection_id.clone(),
            self.triage.connections.len() == 1,
        );
        self.triage.links_revision = self.triage.links_revision.wrapping_add(1);
        let revision = self.triage.links_revision;
        let generation = self.triage.generation;
        self.spawn_tracked(None, work, cx, move |view, result, cx| {
            if generation != view.triage.generation || revision != view.triage.links_revision {
                return;
            }
            match result {
                Ok(links) => view.triage.links = links,
                Err(error) => view.report_read_error(copy::TRIAGE_PR_ERROR, &error, cx),
            }
            cx.notify();
        });
    }

    fn triage_section(&self, label: &'static str, content: Div, cx: &mut Context<Self>) -> Div {
        let closed = self.triage.collapsed.contains(label);
        let glyph = if closed { IconName::ChevronRight } else { IconName::ChevronDown };
        let title = h_flex()
            .id(label)
            .cursor_pointer()
            .gap_1()
            .items_center()
            .child(icon(glyph, theme::palette().text_muted))
            .child(section_title(label))
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.triage.collapsed.remove(label) {
                    this.triage.collapsed.insert(label);
                }
                window.focus(&this.issues_list_focus, cx);
                cx.notify();
            }));
        v_flex()
            .gap_2()
            .py_2()
            .border_t_1()
            .border_color(rgb(theme::palette().border))
            .child(title)
            .when(!closed, |el| el.child(content))
    }

    fn triage_detail(&self, issue: &TrackerIssuePreview, cx: &mut Context<Self>) -> Div {
        let mut pane = v_flex()
            .gap_2()
            .px_3()
            .py_2()
            .child(
                div()
                    .text_lg()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(issue.summary.clone()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(crate::molecules::state_pill(issue))
                    .child(muted_text(field(&issue.issue_type).to_owned())),
            );
        let details = issue.details.as_ref();
        if let Some(description) =
            details.and_then(|d| d.description.as_ref()).or(issue.description_excerpt.as_ref())
        {
            pane = pane.child(self.triage_section(
                copy::TRIAGE_DESCRIPTION,
                div().child(markdown_text("triage-description", description.clone())),
                cx,
            ));
        }
        let jira = details.and_then(|d| d.jira.as_ref());
        if let Some(data) = jira.filter(|data| !data.attachments.is_empty()) {
            let mut files = v_flex().gap_2();
            for (i, attachment) in data.attachments.iter().enumerate() {
                let mut file = v_flex().gap_1();
                if let Some(bytes) = &attachment.thumbnail_png {
                    let image = Arc::new(Image::from_bytes(ImageFormat::Png, bytes.clone()));
                    file = file.child(
                        img(image)
                            .w_full()
                            .h(px(THUMBNAIL_HEIGHT))
                            .object_fit(ObjectFit::ScaleDown),
                    );
                }
                let id = attachment.id.clone();
                files = files.child(file.child(secondary_button(
                    ("jira-attachment", i),
                    copy::attachment_label(&attachment.filename, attachment.size),
                    cx.listener(move |this, _, _, cx| {
                        let Some(connection) = this.triage.connections.first() else { return };
                        match providers::jira::attachment_url(connection, &id) {
                            Ok(url) => cx.open_url(&url),
                            Err(error) => {
                                this.report_read_error(copy::ISSUE_OPEN_FAILED, &error, cx)
                            }
                        }
                    }),
                )));
            }
            pane = pane.child(self.triage_section(copy::TRIAGE_FILES, files, cx));
        }
        if let Some(progress) = &issue.subtask_progress
            && progress.total > 0
        {
            pane = pane.child(property(
                copy::TRIAGE_SUBTASKS,
                format!("{} / {}", progress.resolved, progress.total),
            ));
        }
        if !issue.linked_issues.is_empty() {
            let links = v_flex().gap_1().children(issue.linked_issues.iter().map(|link| {
                muted_text(format!("{}  {}  {}", link.link_type, link.issue_id, link.summary))
            }));
            pane = pane.child(self.triage_section(copy::TRIAGE_LINKS, links, cx));
        }
        if let Some(links) = &self.triage.links
            && let Some(numbers) = links.links.get(&issue.issue_id)
        {
            let mut prs = v_flex().gap_1();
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
                };
                prs = prs.child(secondary_button(
                    ("triage-pr", number),
                    copy::triage_pr(number, title),
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(RepositoryEvent::OpenReview(target.clone()))
                    }),
                ));
            }
            pane = pane.child(self.triage_section(copy::ISSUE_LINKED_PULL_REQUESTS, prs, cx));
        }
        if let Some(details) = details {
            if details.partial {
                pane = pane.child(muted_text(copy::TRIAGE_PARTIAL));
            }
            if let Some(comments) =
                details.comments.as_ref().filter(|comments| !comments.is_empty())
            {
                let thread =
                    v_flex().gap_3().children(comments.iter().enumerate().map(|(i, comment)| {
                        v_flex()
                            .gap_1()
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .children(comment.author.clone().map(section_title))
                                    .children(
                                        absolute_label(comment.created_at_millis).map(muted_text),
                                    ),
                            )
                            .child(markdown_text(("triage-comment", i), comment.body.clone()))
                    }));
                pane = pane.child(self.triage_section(copy::TRIAGE_COMMENTS, thread, cx));
            }
        }
        let people = issue.assignees.iter().map(assignee_label).collect::<Vec<_>>().join(", ");
        let mut fields = v_flex()
            .gap_2()
            .child(property(
                copy::ISSUES_COLUMN_ASSIGNEE,
                if people.is_empty() { copy::ISSUE_UNASSIGNED.to_owned() } else { people },
            ))
            .child(property(
                copy::ISSUE_FIELD_REPORTER,
                issue.reporter.as_ref().map_or("–", assignee_label).to_owned(),
            ))
            .child(property(copy::ISSUES_COLUMN_PRIORITY, field(&issue.priority).to_owned()))
            .child(property(copy::TRIAGE_POINTS, story_points(issue).to_owned()));
        if !issue.labels.is_empty() {
            fields = fields.child(property(copy::ISSUE_LABELS, issue.labels.join(", ")));
        }
        pane = pane.child(self.triage_section(copy::TRIAGE_DETAILS, fields, cx));
        if let Some(data) = jira.filter(|data| !data.more_fields.is_empty()) {
            let fields = v_flex().gap_2().children(
                data.more_fields.iter().map(|(name, value)| property(name.clone(), value.clone())),
            );
            pane = pane.child(self.triage_section(copy::TRIAGE_MORE, fields, cx));
        }
        let mut development = v_flex()
            .gap_1()
            .children(self.issues.branches_mentioning(&issue.issue_id).into_iter().map(muted_text));
        development = development.child(
            h_flex()
                .gap_1()
                .flex_wrap()
                .child(secondary_button(
                    "jira-start",
                    copy::ISSUE_START_WORK,
                    cx.listener(|this, _, _, cx| {
                        if this.issues.write_busy() {
                            return;
                        }
                        let Some(issue) = this.triage.inbox.current() else { return };
                        match crate::model::IssuesModel::branch_for(issue) {
                            Ok(operation) => this.start_issue_work(operation, cx),
                            Err(error) => {
                                this.report_operation_error(copy::ISSUE_BRANCH_FAILED, &error, cx)
                            }
                        }
                    }),
                ))
                .child(secondary_button(
                    "jira-flow",
                    copy::JIRA_PREPARE_FLOW,
                    cx.listener(|this, _, _, cx| {
                        if let Some(issue) = this.triage.inbox.current() {
                            cx.emit(RepositoryEvent::PrepareAgentFlow(
                                crate::model::IssuesModel::flow_for(issue, this.path.clone()),
                            ));
                        }
                    }),
                )),
        );
        pane = pane.child(self.triage_section(copy::JIRA_DEVELOPMENT, development, cx));
        pane
    }
}
const THUMBNAIL_HEIGHT: f32 = 200.0;
