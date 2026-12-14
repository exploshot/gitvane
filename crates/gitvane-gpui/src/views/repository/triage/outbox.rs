use std::rc::Rc;

use gitvane_core::issue_trackers::JiraQueueRun;
use gpui::{Context, Div, SharedString, Window, div, prelude::*, px};
use gpui_base::{h_flex, v_flex};
use shared_errors::Error;
use shared_types::jira_outbox::{
    ASSIGNEE_CLEAR, JiraEntry, JiraEntryError, JiraField, JiraQueueAction,
};
use shared_types::outbox::{OutboxConflictReason, OutboxState};

use super::{Editor, RepositoryView};
use crate::atoms::{ActionHandler, ScrollRegion, muted_text, secondary_button};
use crate::molecules::action_row;
use crate::{copy, theme};

fn attention(entry: &JiraEntry) -> bool {
    matches!(entry.state, OutboxState::Uncertain | OutboxState::Conflict(_))
}

fn new_failures(previous: &[JiraEntry], current: &[JiraEntry]) -> Vec<(String, JiraEntryError)> {
    current
        .iter()
        .filter_map(|entry| {
            let error = entry.error?;
            let known =
                previous.iter().any(|prior| prior.id == entry.id && prior.error == entry.error);
            (!known).then(|| (entry.edit.key.clone(), error))
        })
        .collect()
}

fn failure_summary(error: &Error) -> &'static str {
    match error {
        Error::JiraSignInRequired => copy::JIRA_QUEUE_SIGN_IN_REQUIRED,
        _ => copy::JIRA_QUEUE_FAILED,
    }
}

fn field_label(field: JiraField) -> &'static str {
    match field {
        JiraField::Priority => copy::ISSUES_COLUMN_PRIORITY,
        JiraField::Assignee => copy::ISSUES_COLUMN_ASSIGNEE,
        JiraField::Status => copy::ISSUES_COLUMN_STATE,
        JiraField::Comment => copy::JIRA_COMMENT,
    }
}

fn display(value: &str) -> &str {
    if value.is_empty() { copy::ISSUE_UNASSIGNED } else { value }
}

impl RepositoryView {
    pub(super) fn queue_action(&mut self, action: JiraQueueAction, cx: &mut Context<Self>) {
        let state = &mut self.triage;
        if state.queue_busy {
            if action == JiraQueueAction::Check {
                state.check_pending = true;
            }
            return;
        }
        let Some(connection) = state.connections.first().cloned() else { return };
        let generation = state.generation;
        state.queue_busy = true;
        let work = self.runtime.jira_queue(connection, action.clone());
        let label = (action != JiraQueueAction::Load).then_some(copy::JOB_UPDATING_JIRA_OUTBOX);
        self.spawn_tracked(label, work, cx, move |view, result, cx| {
            let state = &mut view.triage;
            if state.generation != generation {
                return;
            }
            state.queue_busy = false;
            let pending_check = std::mem::take(&mut state.check_pending);
            match result {
                Err(error) => {
                    if let JiraQueueAction::Enqueue(edit) = action {
                        if state.editor.is_none() {
                            state.edit_target = Some((edit.key, edit.field, edit.base));
                            state.editor = Some(match edit.field {
                                JiraField::Comment => Editor::Comment,
                                JiraField::Assignee => Editor::Assign,
                                JiraField::Priority => Editor::Priority,
                                JiraField::Status => Editor::Status,
                            });
                            state.input = if edit.value.is_empty() {
                                ASSIGNEE_CLEAR.to_owned()
                            } else {
                                edit.value
                            };
                            view.focus_search(crate::element_ids::TRIAGE_INPUT_ID, cx);
                        }
                    } else if action != JiraQueueAction::Load {
                        view.queue_action(JiraQueueAction::Load, cx);
                    }
                    view.report_operation_error(failure_summary(&error), &error, cx);
                }
                Ok(JiraQueueRun { queue, interrupted }) => {
                    let replay =
                        matches!(action, JiraQueueAction::Publish(_) | JiraQueueAction::Check);
                    let sent = replay && queue.entries.len() < state.inbox.queue.entries.len();
                    let automatic = queue.automatic
                        && matches!(
                            action,
                            JiraQueueAction::Enqueue(_)
                                | JiraQueueAction::Automatic(true, _)
                                | JiraQueueAction::Retry(_)
                                | JiraQueueAction::ResendUnconfirmed(_)
                                | JiraQueueAction::KeepMine(_)
                        );
                    if queue.entries.iter().any(attention)
                        && state.inbox.queue.entries != queue.entries
                    {
                        state.queue_open = true;
                    }
                    let reconcile = match action {
                        JiraQueueAction::Discard(id) => state
                            .inbox
                            .queue
                            .entries
                            .iter()
                            .any(|entry| entry.id == id && attention(entry)),
                        _ => false,
                    };
                    let failures = if action == JiraQueueAction::Load {
                        Vec::new()
                    } else {
                        new_failures(&state.inbox.queue.entries, &queue.entries)
                    };
                    if state.inbox.queue != queue {
                        state.inbox.set_queue(queue);
                    }
                    for (key, error) in failures {
                        view.warn(
                            copy::JIRA_QUEUE_ENTRY_FAILED,
                            Some(copy::jira_entry_failure(&key, error)),
                            cx,
                        );
                    }
                    if let Some(error) = &interrupted {
                        view.report_operation_error(failure_summary(error), error, cx);
                    }
                    if sent || reconcile {
                        view.refresh_triage(cx);
                    } else if interrupted.is_none() && (automatic || pending_check) {
                        view.queue_action(JiraQueueAction::Check, cx);
                    }
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn outbox_header(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.triage;
        let queue = &state.inbox.queue;
        let count = queue.entries.len();
        let problems = queue.entries.iter().filter(|entry| attention(entry)).count();
        let title = copy::jira_queue_title(count, problems, queue.automatic);
        let mut bar = h_flex().gap_2().items_center().flex_wrap().child(secondary_button(
            "jira-outbox",
            title,
            cx.listener(|this, _, window, cx| this.triage_command("o", window, cx)),
        ));

        if state.queue_open {
            let revision = queue.revision;
            let automatic = queue.automatic;
            let mode = if automatic { copy::JIRA_QUEUE_MANUAL } else { copy::JIRA_QUEUE_AUTO };
            bar = bar.child(secondary_button(
                "jira-automatic",
                mode,
                cx.listener(move |this, _, _, cx| {
                    this.queue_action(JiraQueueAction::Automatic(!automatic, revision), cx)
                }),
            ));
            if queue.entries.iter().any(|entry| entry.state == OutboxState::Queued) {
                bar = bar.child(secondary_button(
                    "jira-publish",
                    copy::JIRA_QUEUE_PUBLISH,
                    cx.listener(move |this, _, _, cx| {
                        this.queue_action(JiraQueueAction::Publish(revision), cx)
                    }),
                ));
            }
            if queue.entries.last().is_some_and(|entry| entry.state == OutboxState::Queued) {
                bar = bar.child(secondary_button(
                    "jira-undo",
                    copy::JIRA_QUEUE_UNDO,
                    cx.listener(|this, _, window, cx| this.triage_command("z", window, cx)),
                ));
            }
        }
        bar
    }

    pub(super) fn outbox_panel(&self, cx: &mut Context<Self>) -> Div {
        let entries = &self.triage.inbox.queue.entries;
        if entries.is_empty() {
            return muted_text(copy::JIRA_QUEUE_EMPTY);
        }
        let no_action: ActionHandler<JiraQueueAction> = Rc::new(|_, _| {});
        let rows = entries.iter().map(|entry| {
            let id = entry.id;
            let conflict =
                matches!(entry.state, OutboxState::Conflict(OutboxConflictReason::HeadMoved));
            let status = match entry.state {
                OutboxState::Queued => copy::JIRA_QUEUE_PENDING,
                OutboxState::Uncertain | OutboxState::Sending => copy::JIRA_QUEUE_UNCERTAIN,
                OutboxState::Conflict(_) if conflict => copy::JIRA_QUEUE_CONFLICT,
                OutboxState::Conflict(_) => copy::JIRA_QUEUE_REJECTED,
                OutboxState::Sent => return div(),
            };
            let edit = &entry.edit;
            let mut description = action_row(
                format!("jira-queue-row-{id}"),
                &copy::jira_edit_title(&edit.key, field_label(edit.field), display(&edit.value)),
                status,
                &[],
                SharedString::from,
                &no_action,
                true,
            )
            .min_w_0()
            .flex_1();
            if let Some(remote) = &entry.remote {
                description = description.child(muted_text(copy::jira_conflict_values(
                    display(&edit.base),
                    display(remote),
                )));
            }
            let mut row = h_flex().items_center().gap_2().py_1().child(description);
            if self.triage.queue_busy {
                return row;
            }
            if attention(entry) {
                let unconfirmed_comment =
                    entry.state == OutboxState::Uncertain && edit.field == JiraField::Comment;
                let (label, action) = if conflict {
                    (copy::JIRA_QUEUE_KEEP, JiraQueueAction::KeepMine(id))
                } else if unconfirmed_comment {
                    (copy::JIRA_QUEUE_RESEND_COMMENT, JiraQueueAction::ResendUnconfirmed(id))
                } else if self.triage.inbox.queue.automatic {
                    (copy::JIRA_QUEUE_AUTO_SAVE, JiraQueueAction::Retry(id))
                } else {
                    (copy::JIRA_QUEUE_RESEND, JiraQueueAction::Retry(id))
                };
                row = row.child(secondary_button(
                    ("jira-retry", id),
                    label,
                    cx.listener(move |this, _, _, cx| this.queue_action(action.clone(), cx)),
                ));
            }
            let discard = if conflict { copy::JIRA_QUEUE_REMOTE } else { copy::OUTBOX_DISCARD };
            row.child(secondary_button(
                ("jira-discard", id),
                discard,
                cx.listener(move |this, _, window: &mut Window, cx| {
                    window.focus(&this.issues_list_focus, cx);
                    this.queue_action(JiraQueueAction::Discard(id), cx);
                }),
            ))
        });
        div().child(
            v_flex()
                .max_h(px(theme::GRAPH_MENU_MAX_HEIGHT_PX))
                .scroll_y_fit("jira-queue-list")
                .children(rows),
        )
    }
}
