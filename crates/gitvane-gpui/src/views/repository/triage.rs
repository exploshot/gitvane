use super::{RepositoryEvent, RepositoryView};
use crate::atoms::{
    muted_text, reveal_row, scroll_column, scrolled_rows, secondary_button, section_title,
    virtual_list,
};
use crate::element_ids::{
    KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_J, KEY_K, KEY_SLASH, KEY_SPACE, KEY_UP, TRIAGE_INPUT_ID,
};
use crate::model::{
    assignee_label,
    times::{epoch_seconds, relative_short},
    triage::{Inbox, field, reviewed},
};
use crate::{copy, theme};
use gitvane_core::issue_intake::TriageAction;
use gpui::{Context, Div, KeyDownEvent, ScrollHandle, Window, div, prelude::*, px, rgb};
use gpui_base::{h_flex, v_flex};
use shared_types::{JiraTransition, TrackerConnection, TrackerIssuePreview};
use std::time::{Duration, SystemTime};

const INTERVAL: Duration = Duration::from_secs(120);
const MILLIS: i64 = 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Editor {
    Jql,
    Search,
    Priority,
    Assign,
    Status,
}

#[derive(Default)]
pub(super) struct Triage {
    pub(super) open: bool,
    pub(super) input: String,
    generation: u64,
    connections: Vec<TrackerConnection>,
    inbox: Inbox,
    editor: Option<Editor>,
    transitions: Vec<JiraTransition>,
    busy: bool,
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
    pub(super) fn open_triage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.triage.close();
        self.triage.open = true;
        self.triage.busy = true;
        window.focus(&self.issues_list_focus, cx);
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
        if let Some(jql) = self.triage.current_jql() {
            self.run_triage(TriageAction::Sync(jql), cx);
        }
    }

    fn run_triage(&mut self, action: TriageAction, cx: &mut Context<Self>) {
        let syncing = matches!(action, TriageAction::Sync(_));
        if self.triage.busy
            || (self.triage.syncing
                && !matches!(action, TriageAction::Mark { .. } | TriageAction::Load))
        {
            return;
        }
        let Some(connection) = self.triage.connections.first().cloned() else { return };
        if syncing {
            self.triage.syncing = true;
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
                            view.triage_editor(Editor::Jql, cx);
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
                    view.report_operation_error(copy::TRIAGE_FAILED, &error, cx);
                    cx.notify();
                    return;
                }
            };
            let inbox = &mut state.inbox;
            match action {
                TriageAction::Load => {
                    inbox.views = snapshots;
                    inbox.activate(None);
                    state.reveal();
                    if state.inbox.views.is_empty() {
                        view.triage_editor(Editor::Jql, cx);
                    } else {
                        view.refresh_triage(cx);
                    }
                }
                TriageAction::Sync(jql) => {
                    state.stale = false;
                    let selected = inbox.current().map(|issue| issue.issue_id.clone());
                    if let Some(mut snapshot) = snapshots.pop() {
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
                _ => view.refresh_triage(cx),
            }
            cx.notify();
        });
        cx.notify();
    }

    fn triage_editor(&mut self, editor: Editor, cx: &mut Context<Self>) {
        let state = &mut self.triage;
        if (state.busy || state.syncing) && editor != Editor::Search {
            return;
        }
        state.input = match editor {
            Editor::Search => state.inbox.query.clone(),
            Editor::Jql => state.inbox.views.first().map_or_else(String::new, |v| v.jql.clone()),
            Editor::Priority | Editor::Assign | Editor::Status => {
                let Some(issue) = state.inbox.current() else { return };
                if editor == Editor::Status {
                    let Some(connection) = state.connections.first().cloned() else { return };
                    let generation = state.generation;
                    let target = issue.issue_id.clone();
                    let work = self.runtime.triage_transitions(connection, target.clone());
                    state.busy = true;
                    self.spawn_tracked(None, work, cx, move |view, result, cx| {
                        if generation != view.triage.generation {
                            return;
                        }
                        view.triage.busy = false;
                        match result {
                            Ok(choices) => {
                                if view
                                    .triage
                                    .inbox
                                    .current()
                                    .is_none_or(|issue| issue.issue_id != target)
                                {
                                    cx.notify();
                                    return;
                                }
                                view.triage.transitions = choices;
                                view.triage.editor = Some(Editor::Status);
                                view.triage.input.clear();
                                view.focus_search(TRIAGE_INPUT_ID, cx);
                            }
                            Err(error) => view.report_read_error(copy::TRIAGE_FAILED, &error, cx),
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
        let input = state.input.trim().to_owned();
        let action = if apply {
            match state.editor {
                Some(Editor::Jql) if !input.is_empty() => Some(TriageAction::Sync(input)),
                Some(Editor::Search) | None => None,
                Some(Editor::Jql) => return,
                Some(editor) => {
                    let Some(key) = state.inbox.current().map(|issue| issue.issue_id.clone())
                    else {
                        return;
                    };
                    match editor {
                        Editor::Priority if !input.is_empty() => {
                            Some(TriageAction::Priority { key, name: input })
                        }
                        Editor::Assign if !input.is_empty() => Some(TriageAction::Assign {
                            key,
                            account_id: if input == "unassign" { String::new() } else { input },
                        }),
                        Editor::Status if state.transitions.iter().any(|t| t.id == input) => {
                            Some(TriageAction::Transition { key, id: input })
                        }
                        _ => return,
                    }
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
            "q" => self.triage_editor(Editor::Jql, cx),
            "a" => self.triage_editor(Editor::Assign, cx),
            "p" => self.triage_editor(Editor::Priority, cx),
            "s" => self.triage_editor(Editor::Status, cx),
            "r" => self.refresh_triage(cx),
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
            "t" if !state.busy && state.connections.len() > 1 => {
                state.view_revision = state.view_revision.wrapping_add(1);
                state.stale = false;
                state.connections.rotate_left(1);
                state.inbox = Inbox::default();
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
        let command = |id: &'static str, label: String, key: &'static str| {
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
            .child(section_title(copy::TRIAGE))
            .child(command("triage-back", copy::ISSUES_TITLE.into(), KEY_ESCAPE));
        if let Some(connection) = state.connections.first() {
            bar = bar
                .child(command("triage-connection", connection.label.clone(), "t"))
                .child(command("triage-next", copy::TRIAGE_VIEW.into(), "v"))
                .child(command("triage-jql", copy::TRIAGE_JQL_LABEL.into(), "q"))
                .child(command("triage-sync", copy::TRIAGE_REFRESH.into(), "r"))
                .child(command("triage-search", copy::TRIAGE_SEARCH.into(), KEY_SLASH))
                .child(command(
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
        if let Some(editor) = state.editor {
            let label = match editor {
                Editor::Jql => copy::TRIAGE_JQL,
                Editor::Priority => copy::TRIAGE_PRIORITY,
                Editor::Assign => copy::TRIAGE_ASSIGN,
                Editor::Search => copy::TRIAGE_SEARCH,
                Editor::Status => copy::TRIAGE_STATUS,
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
                    .child(secondary_button(
                        "triage-apply",
                        if editor == Editor::Jql { copy::TRIAGE_SYNC } else { copy::TRIAGE_APPLY },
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
        if state.busy || state.syncing {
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
        let range = scrolled_rows(&state.scroll, inbox.rows.len(), theme::ROW_H_PX);
        let rows = range
            .clone()
            .map(|index| {
                let issue = &view.issues[inbox.rows[index]];
                let mark = if reviewed(view, issue) { "✓ " } else { "" };
                h_flex()
                    .id(("triage-row", index))
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(theme::ROW_H_PX))
                    .cursor_pointer()
                    .when(index == inbox.cursor, |row| row.bg(theme::palette().accent_bg.rgba()))
                    .child(
                        div()
                            .text_color(rgb(theme::palette().accent))
                            .child(format!("{mark}{}", issue.issue_id)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(issue.summary.clone()))
                    .child(muted_text(field(&issue.priority).to_owned()))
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
            body = body.child(
                scroll_column(gpui::SharedString::from(format!(
                    "triage-detail-{}",
                    issue.issue_id
                )))
                .child(detail(issue)),
            );
        }
        let count = view.issues.iter().filter(|issue| reviewed(view, issue)).count();
        let age = relative_short(view.synced_at / MILLIS, epoch_seconds(SystemTime::now()));
        panel
            .child(muted_text(format!("{}    {}", view.jql, inbox.query)))
            .child(body)
            .child(muted_text(copy::triage_progress(count, view.issues.len(), age)))
            .child(muted_text(copy::TRIAGE_KEYS))
    }
}

fn detail(issue: &TrackerIssuePreview) -> Div {
    let people = issue.assignees.iter().map(assignee_label).collect::<Vec<_>>().join(", ");
    let assignee = if people.is_empty() { copy::ISSUE_UNASSIGNED } else { &people };
    let mut pane = v_flex()
        .gap_2()
        .px_3()
        .border_l_1()
        .border_color(rgb(theme::palette().border))
        .child(div().text_color(rgb(theme::palette().accent)).child(issue.issue_id.clone()))
        .child(section_title(issue.summary.clone()))
        .child(muted_text(format!(
            "{}   ·   {}   ·   {assignee}",
            field(&issue.state),
            field(&issue.priority)
        )))
        .child(muted_text(issue.labels.join("   ")));
    let details = issue.details.as_ref();
    if let Some(description) =
        details.and_then(|d| d.description.as_ref()).or(issue.description_excerpt.as_ref())
    {
        pane = pane.child(div().child(description.clone()));
    }
    for link in &issue.linked_issues {
        pane = pane
            .child(muted_text(format!("{}  {}  {}", link.link_type, link.issue_id, link.summary)));
    }
    if let Some(details) = details {
        if details.partial {
            pane = pane.child(muted_text(copy::TRIAGE_PARTIAL));
        }
        for comment in details.comments.iter().flatten() {
            pane = pane.child(
                v_flex()
                    .pt_2()
                    .children(comment.author.clone().map(muted_text))
                    .child(comment.body.clone()),
            );
        }
    }
    pane
}
