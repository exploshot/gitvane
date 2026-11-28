use std::collections::{HashMap, HashSet};

use shared_errors::{Error, Result};
use shared_types::multiplan::{
    MultiplanAskRequest, MultiplanQuestion, MultiplanQuestionState,
    MultiplanQuestionTransitionRequest, MultiplanSnapshot,
};
use workspace_runtime::multiplan_actions::QuestionCommand;
use workspace_runtime::multiplan_questions::{
    MAX_OPTION_BYTES, MAX_OPTIONS, MAX_PROMPT_BYTES, MIN_OPTIONS, text_valid,
};

use super::multiplan::read_pill;
use super::{MultiplanTab, PillView};
use crate::atoms::BadgeTone;
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionAction {
    Choose { question: String, option: String },
    Answer(String),
    Reopen(String),
    Accept(String),
    Dismiss(String),
    ToggleAsk,
    SubmitAsk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskField {
    Prompt,
    Options,
}

#[derive(Debug, Clone, Default)]
struct AskDraft {
    open: bool,
    prompt: String,
    options: String,
}

#[derive(Debug, Clone, Default)]
pub struct MultiplanPanelInput {
    choices: HashMap<String, String>,
    note: String,
    ask: AskDraft,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanOptionView {
    pub id: String,
    pub label: String,
    pub chosen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanQuestionView {
    pub id: String,
    pub prompt: String,
    pub pill: PillView,
    pub hint: Option<String>,
    pub options: Vec<MultiplanOptionView>,
    pub answer: Option<String>,
    pub note: Option<String>,
    pub choosable: bool,
    pub can_answer: bool,
    pub can_reopen: bool,
    pub can_resolve: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanAskView {
    pub prompt: String,
    pub options: String,
    pub can_submit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanPanelView {
    pub heading: String,
    pub read: PillView,
    pub open: Vec<MultiplanQuestionView>,
    pub answered: Vec<MultiplanQuestionView>,
    pub suggested: Vec<MultiplanQuestionView>,
    pub note: String,
    pub ask: Option<MultiplanAskView>,
    pub can_ask: bool,
    pub can_mark_read: bool,
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn state_pill(state: MultiplanQuestionState) -> PillView {
    let (label, tone) = match state {
        MultiplanQuestionState::Open | MultiplanQuestionState::Withdrawn => {
            (copy::MULTIPLAN_QUESTION_OPEN, BadgeTone::Accent)
        }
        MultiplanQuestionState::Suggested => {
            (copy::MULTIPLAN_QUESTION_SUGGESTED, BadgeTone::Warning)
        }
        MultiplanQuestionState::Answered => (copy::MULTIPLAN_QUESTION_ANSWERED, BadgeTone::Success),
    };
    PillView { label: label.to_owned(), tone }
}

fn question_view(
    snapshot: &MultiplanSnapshot,
    question: &MultiplanQuestion,
    input: &MultiplanPanelInput,
    busy: bool,
) -> MultiplanQuestionView {
    let chosen = input.choices.get(&question.id);
    let decision = snapshot.decisions.iter().find(|decision| {
        decision.question_id == question.id
            && decision.question_content_hash == question.content_hash
    });
    let answer = decision.and_then(|decision| {
        question.options.iter().find(|option| option.id == decision.option_id)
    });
    let state = question.state;
    MultiplanQuestionView {
        id: question.id.clone(),
        prompt: question.prompt.clone(),
        pill: state_pill(state),
        hint: question.recommendation_note.clone(),
        options: question
            .options
            .iter()
            .map(|option| MultiplanOptionView {
                id: option.id.clone(),
                label: if question.recommended_option_id.as_deref() == Some(option.id.as_str()) {
                    copy::multiplan_recommended_option(&option.label)
                } else {
                    option.label.clone()
                },
                chosen: chosen == Some(&option.id),
            })
            .collect(),
        answer: answer.map(|option| option.label.clone()),
        note: decision.and_then(|decision| decision.note.clone()),
        choosable: state == MultiplanQuestionState::Open,
        can_answer: !busy && state == MultiplanQuestionState::Open && chosen.is_some(),
        can_reopen: !busy && state == MultiplanQuestionState::Answered,
        can_resolve: !busy && state == MultiplanQuestionState::Suggested,
    }
}

impl MultiplanTab {
    pub fn panel(&self) -> Option<MultiplanPanelView> {
        let snapshot = self.snapshot.as_ref()?;
        let pr = snapshot.prs.iter().find(|pr| Some(&pr.id) == self.approval_pr.as_ref())?;
        let group = |wanted: MultiplanQuestionState| {
            snapshot
                .questions
                .iter()
                .filter(|question| {
                    question.pr_id.as_deref() == Some(pr.id.as_str()) && question.state == wanted
                })
                .map(|question| question_view(snapshot, question, &self.panel, self.busy))
                .collect::<Vec<_>>()
        };
        Some(MultiplanPanelView {
            heading: copy::multiplan_pr_choice(&pr.key, &pr.title),
            read: read_pill(snapshot, pr),
            open: group(MultiplanQuestionState::Open),
            answered: group(MultiplanQuestionState::Answered),
            suggested: group(MultiplanQuestionState::Suggested),
            note: self.panel.note.clone(),
            ask: self.panel.ask.open.then(|| MultiplanAskView {
                prompt: self.panel.ask.prompt.clone(),
                options: self.panel.ask.options.clone(),
                can_submit: !self.busy && self.ask_request().is_ok(),
            }),
            can_ask: !self.busy,
            can_mark_read: !self.busy,
        })
    }

    pub fn choose_option(&mut self, question: &str, option: &str) {
        self.panel.choices.insert(question.to_owned(), option.to_owned());
    }

    pub fn toggle_ask(&mut self) {
        self.panel.ask = AskDraft { open: !self.panel.ask.open, ..AskDraft::default() };
    }

    pub fn set_ask_field(&mut self, field: AskField, text: String) {
        let ask = &mut self.panel.ask;
        match field {
            AskField::Prompt => ask.prompt = text,
            AskField::Options => ask.options = text,
        }
    }

    pub fn ask_request(&self) -> Result<MultiplanAskRequest> {
        let snapshot =
            self.snapshot.as_ref().ok_or_else(|| invalid(copy::MULTIPLAN_LOAD_FAILED))?;
        let pr = self.approval_pr.clone().ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_PR))?;
        let draft = &self.panel.ask;
        let prompt = draft.prompt.trim().to_owned();
        let options: Vec<String> = draft
            .options
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        let distinct = options.iter().collect::<HashSet<_>>().len() == options.len();
        let valid = text_valid(&prompt, MAX_PROMPT_BYTES)
            && (MIN_OPTIONS..=MAX_OPTIONS).contains(&options.len())
            && options.iter().all(|option| text_valid(option, MAX_OPTION_BYTES))
            && distinct;
        if !valid {
            return Err(invalid(copy::MULTIPLAN_ASK_INVALID));
        }
        Ok(MultiplanAskRequest {
            multiplan_id: snapshot.multiplan.id.clone(),
            pr_id: Some(pr),
            prompt,
            options,
            recommended_option_index: None,
            recommendation_note: None,
            required: true,
            expected_revision: snapshot.multiplan.revision,
        })
    }

    pub fn note(&self) -> &str {
        &self.panel.note
    }

    pub fn set_note(&mut self, note: String) {
        self.panel.note = note;
    }

    pub(super) fn reset_panel(&mut self) {
        self.panel = MultiplanPanelInput::default();
    }

    pub fn question_request(
        &self,
        action: &QuestionAction,
    ) -> Result<(MultiplanQuestionTransitionRequest, QuestionCommand)> {
        let snapshot =
            self.snapshot.as_ref().ok_or_else(|| invalid(copy::MULTIPLAN_LOAD_FAILED))?;
        let (id, command) = match action {
            QuestionAction::Choose { .. }
            | QuestionAction::ToggleAsk
            | QuestionAction::SubmitAsk => {
                return Err(invalid(copy::MULTIPLAN_QUESTION_MISSING));
            }
            QuestionAction::Answer(id) => {
                let option_id = self
                    .panel
                    .choices
                    .get(id)
                    .cloned()
                    .ok_or_else(|| invalid(copy::MULTIPLAN_NEEDS_OPTION))?;
                let note = self.panel.note.trim();
                let note = (!note.is_empty()).then(|| note.to_owned());
                (id, QuestionCommand::Answer { option_id, note })
            }
            QuestionAction::Reopen(id) => (id, QuestionCommand::Reopen),
            QuestionAction::Accept(id) => (id, QuestionCommand::Accept),
            QuestionAction::Dismiss(id) => (id, QuestionCommand::Dismiss),
        };
        let question = snapshot
            .questions
            .iter()
            .find(|question| &question.id == id)
            .ok_or_else(|| invalid(copy::MULTIPLAN_QUESTION_MISSING))?;
        let transition = MultiplanQuestionTransitionRequest {
            multiplan_id: snapshot.multiplan.id.clone(),
            pr_id: question.pr_id.clone(),
            question_id: question.id.clone(),
            expected_revision: snapshot.multiplan.revision,
            expected_question_hash: question.content_hash.clone(),
        };
        Ok((transition, command))
    }

    pub fn read_target(&self) -> Result<(String, String, i64, String)> {
        let snapshot =
            self.snapshot.as_ref().ok_or_else(|| invalid(copy::MULTIPLAN_LOAD_FAILED))?;
        let pr = snapshot
            .prs
            .iter()
            .find(|pr| Some(&pr.id) == self.approval_pr.as_ref())
            .ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_PR))?;
        Ok((
            snapshot.multiplan.id.clone(),
            pr.id.clone(),
            snapshot.multiplan.revision,
            pr.content_hash.clone(),
        ))
    }
}
