use std::path::{Path, PathBuf};

use gitvane_gpui::model::{AgentStartQuestionModel, PendingAgentStart};
use shared_errors::{AgentRunError, Error};
use shared_types::AgentRunId;

const RUN_BYTE: u8 = 9;

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes([RUN_BYTE; 16])
}

fn repository_path() -> PathBuf {
    PathBuf::from("/repos/started-here")
}

fn pending() -> PendingAgentStart {
    PendingAgentStart::Rerun { path: repository_path(), run_id: run_id() }
}

fn choice_required() -> Error {
    Error::AgentRun { reason: AgentRunError::ChoiceRequired { repository_id: "repo".to_owned() } }
}

#[test]
fn answering_the_question_saves_and_starts_exactly_once() {
    let mut model = AgentStartQuestionModel::default();
    assert!(model.offer(pending(), &choice_required()));
    assert_eq!(model.take_retry(), Some(pending()));
    assert_eq!(model.question(), None);
    assert_eq!(model.take_retry(), None);
}

#[test]
fn cancel_starts_nothing() {
    let mut model = AgentStartQuestionModel::default();
    assert!(model.offer(pending(), &choice_required()));
    model.cancel();
    assert_eq!(model.question(), None);
    assert_eq!(model.take_retry(), None);
}

#[test]
fn pending_path_stays_the_refused_starts_path() {
    let mut model = AgentStartQuestionModel::default();
    assert!(model.offer(pending(), &choice_required()));
    assert_eq!(model.pending_path(), Some(repository_path().as_path()));
    let other = Path::new("/repos/switched-to-while-waiting");
    assert_ne!(model.pending_path(), Some(other));
}
