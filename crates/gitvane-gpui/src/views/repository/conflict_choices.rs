use std::path::PathBuf;

use gpui::{AsyncApp, Context};

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::model::conflicts::{ConflictsModel, KEPT_FOR_REPOSITORY, KEPT_FOR_STASH};
use crate::runtime::RuntimeFuture;
use crate::theme;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    path: PathBuf,
    scope: &'static str,
}

#[derive(Debug, Clone, Copy)]
enum ChoiceWrite {
    Save,
    Forget,
}

pub(super) struct ChoiceWrites {
    due: Vec<(Record, ChoiceWrite)>,
    changes: u64,
    writing: bool,
    reading: Option<Record>,
    record_possible: bool,
}

impl Default for ChoiceWrites {
    fn default() -> Self {
        Self { due: Vec::new(), changes: 0, writing: false, reading: None, record_possible: true }
    }
}

enum WriterStep {
    Pause,
    Write(RuntimeFuture<()>),
    Done,
}

impl RepositoryView {
    fn shown_record(&self) -> Option<Record> {
        let scope = self.operations.conflicts.as_ref()?.scope().kept_as();
        Some(Record { path: self.conflict_target(), scope })
    }

    pub(super) fn keep_conflict_choices(&mut self, cx: &mut Context<Self>) {
        let Some(record) = self.shown_record() else {
            return;
        };
        if self.conflict_choices.reading.as_ref() != Some(&record) {
            self.queue_choice_write(record, ChoiceWrite::Save, cx);
        }
    }

    pub(super) fn forget_conflict_choices(&mut self, cx: &mut Context<Self>) {
        let Some(record) = self.shown_record() else {
            return;
        };
        if self.conflict_choices.reading.as_ref() != Some(&record) {
            self.queue_choice_write(record, ChoiceWrite::Forget, cx);
        }
    }

    pub(super) fn forget_ended_conflicts(&mut self, cx: &mut Context<Self>) {
        let ended = matches!(&self.state, RepositoryState::Ready(data) if data.operation().is_none())
            && self.working.change_counts().is_some_and(|counts| counts.conflicted == 0);
        if !ended {
            self.conflict_choices.record_possible = true;
            return;
        }
        if std::mem::take(&mut self.conflict_choices.record_possible) {
            for scope in [KEPT_FOR_REPOSITORY, KEPT_FOR_STASH] {
                let record = Record { path: self.path.clone(), scope };
                self.queue_choice_write(record, ChoiceWrite::Forget, cx);
            }
        }
    }

    pub(super) fn restore_conflict_choices(&mut self, cx: &mut Context<Self>) {
        let Some(record) = self.shown_record() else {
            return;
        };
        let chosen = self.operations.conflicts.as_ref().is_some_and(ConflictsModel::has_choices);
        if chosen || self.conflict_choices.due.iter().any(|(due, _)| *due == record) {
            self.keep_conflict_choices(cx);
            return;
        }
        self.conflict_choices.reading = Some(record.clone());
        let reading = self.runtime.conflict_choices(record.path.clone(), record.scope);
        self.spawn_restore(reading, cx, move |view, outcome, cx| {
            view.conflict_choices.reading = None;
            if view.shown_record() != Some(record) {
                return;
            }
            match outcome {
                Ok(Some(kept)) => {
                    if let Some(conflicts) = view.operations.conflicts.as_mut()
                        && let Err(error) = conflicts.restore_choices(&kept)
                    {
                        view.report_operation_error(copy::CONFLICT_CHOICES_UNREAD, &error, cx);
                    }
                    view.keep_conflict_choices(cx);
                }
                Ok(None) => view.keep_conflict_choices(cx),
                Err(error) => {
                    view.report_operation_error(copy::CONFLICT_CHOICES_UNREAD, &error, cx)
                }
            }
            cx.notify();
        });
    }

    fn queue_choice_write(&mut self, record: Record, write: ChoiceWrite, cx: &mut Context<Self>) {
        let writes = &mut self.conflict_choices;
        writes.due.retain(|(due, _)| *due != record);
        writes.due.push((record, write));
        writes.changes = writes.changes.wrapping_add(1);
        if std::mem::replace(&mut writes.writing, true) {
            return;
        }
        let view = cx.entity();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            loop {
                let seen = view.update(cx, |view, _| view.conflict_choices.changes);
                cx.background_executor().timer(theme::CONFLICT_CHOICES_DEBOUNCE).await;
                match view.update(cx, |view, cx| view.next_choice_write(seen, cx)) {
                    WriterStep::Pause => {}
                    WriterStep::Write(writing) => {
                        if let Err(error) = writing.await {
                            view.update(cx, |view, cx| {
                                view.report_operation_error(
                                    copy::CONFLICT_CHOICES_UNSAVED,
                                    &error,
                                    cx,
                                )
                            });
                        }
                    }
                    WriterStep::Done => break,
                }
            }
        })
        .detach();
    }

    fn next_choice_write(&mut self, seen: u64, cx: &mut Context<Self>) -> WriterStep {
        if self.conflict_choices.changes != seen {
            return WriterStep::Pause;
        }
        while !self.conflict_choices.due.is_empty() {
            let (record, write) = self.conflict_choices.due.remove(0);
            let kept = match write {
                ChoiceWrite::Forget => Ok(None),
                ChoiceWrite::Save => {
                    let shown = self.shown_record();
                    let Some(conflicts) = self
                        .operations
                        .conflicts
                        .as_ref()
                        .filter(|_| shown.as_ref() == Some(&record))
                    else {
                        continue;
                    };
                    conflicts.kept_choices()
                }
            };
            match kept {
                Ok(kept) => {
                    return WriterStep::Write(self.runtime.keep_conflict_choices(
                        record.path,
                        record.scope,
                        kept,
                    ));
                }
                Err(error) => {
                    self.report_operation_error(copy::CONFLICT_CHOICES_UNSAVED, &error, cx)
                }
            }
        }
        self.conflict_choices.writing = false;
        WriterStep::Done
    }
}
