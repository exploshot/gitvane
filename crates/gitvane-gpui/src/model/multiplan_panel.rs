use std::collections::HashMap;

use shared_errors::Result;
use shared_types::{
    RepositoryUnavailableReason,
    multiplan::{
        MultiplanAskRequest, MultiplanDependencyKind, MultiplanPr, MultiplanPrSource,
        MultiplanPrStatus, MultiplanQuestion, MultiplanQuestionState,
        MultiplanQuestionTransitionRequest, MultiplanRepositoryState, MultiplanSnapshot,
        MultiplanStep, MultiplanVerifyLocation, MultiplanVerifyOutcome,
    },
};
use workspace_runtime::multiplan_actions::QuestionCommand;

use super::multiplan::{find_pr, is_read, missing_pr, read_pill};
use super::multiplan_edit::building;
use super::{MultiplanTab, PillView, invalid};
use crate::atoms::BadgeTone;
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionAction {
    Choose { question: String, option: String },
    Answer(String),
    Reopen(String),
    Accept(String),
    Dismiss(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskAction {
    Toggle,
    Submit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskField {
    Prompt,
    Options,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AskDraft {
    open: bool,
    pub prompt: String,
    pub options: String,
}

#[derive(Debug, Clone, Default)]
struct AnswerDraft {
    option: Option<String>,
    note: String,
}

#[derive(Debug, Clone, Default)]
pub struct MultiplanPanelInput {
    answers: HashMap<String, AnswerDraft>,
    ask: AskDraft,
    copied: bool,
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
    pub draft: String,
    pub choosable: bool,
    pub can_answer: bool,
    pub can_reopen: bool,
    pub can_resolve: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryAction {
    Open(Option<String>),
    Clone,
}

impl RepositoryAction {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Open(_) => copy::MULTIPLAN_REPOSITORY_OPEN_ACTION,
            Self::Clone => copy::MULTIPLAN_REPOSITORY_CLONE_ACTION,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanRepositoryNotice {
    pub pill: PillView,
    pub action: RepositoryAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanCheckView {
    pub label: String,
    pub location: Option<PillView>,
    pub outcome: PillView,
    pub evidence: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiplanDetailState {
    Question,
    Approval,
    Verify,
    Ready,
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanPanelView {
    pub state: MultiplanDetailState,
    pub heading: String,
    pub branch: Option<String>,
    pub repository_path: Option<String>,
    pub read: PillView,
    pub repository: Option<MultiplanRepositoryNotice>,
    pub steps: Vec<MultiplanCheckView>,
    pub checks: Vec<MultiplanCheckView>,
    pub open: Vec<MultiplanQuestionView>,
    pub answered: Vec<MultiplanQuestionView>,
    pub suggested: Vec<MultiplanQuestionView>,
    pub ask: Option<AskDraft>,
    pub can_ask: bool,
    pub agent_questions_enabled: bool,
    pub can_toggle_agent_questions: bool,
    pub hash_copied: bool,
    pub depends_on: Vec<(String, String)>,
    pub unblocks: Vec<(String, String)>,
}

fn links(snapshot: &MultiplanSnapshot, pr: &MultiplanPr, upstream: bool) -> Vec<(String, String)> {
    snapshot
        .dependencies
        .iter()
        .filter(|dependency| dependency.kind != MultiplanDependencyKind::Relates)
        .filter_map(|dependency| {
            let (own, other) = if upstream {
                (&dependency.to_pr_id, &dependency.from_pr_id)
            } else {
                (&dependency.from_pr_id, &dependency.to_pr_id)
            };
            (*own == pr.id).then_some(other)
        })
        .filter_map(|other| snapshot.prs.iter().find(|linked| &linked.id == other))
        .map(|linked| (linked.id.clone(), linked.key.clone()))
        .collect()
}

pub(super) fn repository_notice(pr: &MultiplanPr) -> Option<MultiplanRepositoryNotice> {
    let open = || RepositoryAction::Open(pr.repository.local_path.clone());
    let (label, action) = match &pr.repository_state {
        MultiplanRepositoryState::Available => return None,
        MultiplanRepositoryState::NotOpenedLocally => {
            (copy::MULTIPLAN_REPOSITORY_NOT_OPENED, RepositoryAction::Clone)
        }
        MultiplanRepositoryState::Unavailable { reason } => (
            match reason {
                RepositoryUnavailableReason::Missing => copy::MULTIPLAN_REPOSITORY_MISSING,
                RepositoryUnavailableReason::InvalidRepository => {
                    copy::MULTIPLAN_REPOSITORY_INVALID
                }
                RepositoryUnavailableReason::PermissionDenied => copy::MULTIPLAN_REPOSITORY_DENIED,
            },
            open(),
        ),
    };
    Some(MultiplanRepositoryNotice { pill: PillView::new(label, BadgeTone::Warning), action })
}

fn location_label(location: MultiplanVerifyLocation) -> &'static str {
    match location {
        MultiplanVerifyLocation::Unit => copy::MULTIPLAN_VERIFY_UNIT,
        MultiplanVerifyLocation::Sandbox => copy::MULTIPLAN_VERIFY_SANDBOX,
        MultiplanVerifyLocation::PrCi => copy::MULTIPLAN_VERIFY_PR_CI,
        MultiplanVerifyLocation::ReviewEnv => copy::MULTIPLAN_VERIFY_REVIEW_ENV,
        MultiplanVerifyLocation::Hardware => copy::MULTIPLAN_VERIFY_HARDWARE,
        MultiplanVerifyLocation::UpstreamCi => copy::MULTIPLAN_VERIFY_UPSTREAM_CI,
    }
}

fn outcome_pill(outcome: MultiplanVerifyOutcome) -> PillView {
    let (label, tone) = match outcome {
        MultiplanVerifyOutcome::Planned => (copy::MULTIPLAN_OUTCOME_PLANNED, BadgeTone::Neutral),
        MultiplanVerifyOutcome::Running => (copy::MULTIPLAN_OUTCOME_RUNNING, BadgeTone::Accent),
        MultiplanVerifyOutcome::Passed => (copy::MULTIPLAN_OUTCOME_PASSED, BadgeTone::Success),
        MultiplanVerifyOutcome::Failed => (copy::MULTIPLAN_OUTCOME_FAILED, BadgeTone::Danger),
    };
    PillView::new(label, tone)
}

fn step_view(step: &MultiplanStep) -> MultiplanCheckView {
    let outcome = if step.done {
        PillView::new(copy::MULTIPLAN_STEP_DONE, BadgeTone::Success)
    } else {
        PillView::new(copy::MULTIPLAN_OUTCOME_PLANNED, BadgeTone::Neutral)
    };
    MultiplanCheckView {
        label: step.label.clone(),
        location: None,
        outcome,
        evidence: step.evidence.clone(),
    }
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
    PillView::new(label, tone)
}

pub(super) fn pr_questions<'a>(
    snapshot: &'a MultiplanSnapshot,
    pr: &'a MultiplanPr,
) -> impl Iterator<Item = &'a MultiplanQuestion> {
    snapshot
        .questions
        .iter()
        .filter(move |question| question.pr_id.as_deref() == Some(pr.id.as_str()))
}

pub(super) fn recorded_answer(
    snapshot: &MultiplanSnapshot,
    question: &MultiplanQuestion,
) -> (Option<String>, Option<String>) {
    let recorded = snapshot.decisions.iter().find(|candidate| {
        candidate.question_id == question.id
            && candidate.question_content_hash == question.content_hash
    });
    let answer = recorded
        .and_then(|found| question.options.iter().find(|option| option.id == found.option_id));
    (answer.map(|option| option.label.clone()), recorded.and_then(|found| found.note.clone()))
}

fn question_view(
    snapshot: &MultiplanSnapshot,
    question: &MultiplanQuestion,
    input: &MultiplanPanelInput,
    busy: bool,
) -> MultiplanQuestionView {
    let draft = input.answers.get(&question.id);
    let chosen = draft.and_then(|answer| answer.option.as_ref());
    let (answer, note) = recorded_answer(snapshot, question);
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
        answer,
        note,
        draft: draft.map_or_else(String::new, |answer| answer.note.clone()),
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
        let repository = repository_notice(pr);
        let locked = self.busy || repository.is_some() || building(pr);
        let group = |wanted: MultiplanQuestionState| {
            pr_questions(snapshot, pr)
                .filter(|question| question.state == wanted)
                .map(|question| question_view(snapshot, question, &self.panel, locked))
                .collect::<Vec<_>>()
        };
        let open = group(MultiplanQuestionState::Open);
        let pending = self.approval().is_some_and(|view| view.show_confirm);
        Some(MultiplanPanelView {
            state: match pr.status {
                _ if !open.is_empty() => MultiplanDetailState::Question,
                _ if pending => MultiplanDetailState::Approval,
                MultiplanPrStatus::WaitsYou => MultiplanDetailState::Question,
                MultiplanPrStatus::NeedsFix => MultiplanDetailState::Verify,
                MultiplanPrStatus::InProgress => MultiplanDetailState::Running,
                MultiplanPrStatus::NotStarted
                | MultiplanPrStatus::ReadyMerge
                | MultiplanPrStatus::Merged
                | MultiplanPrStatus::Closed => MultiplanDetailState::Ready,
            },
            heading: if pr.key == pr.title {
                pr.title.clone()
            } else {
                copy::multiplan_dotted(&pr.key, &pr.title)
            },
            repository_path: pr.repository.local_path.clone(),
            branch: match &pr.source {
                MultiplanPrSource::Local { branch_ref } => branch_ref
                    .strip_prefix(copy::GIT_LOCAL_BRANCH_PREFIX)
                    .filter(|branch| *branch != pr.title && *branch != pr.key)
                    .map(str::to_owned),
                MultiplanPrSource::Provider { .. } => None,
            },
            read: read_pill(snapshot, pr),
            repository,
            steps: pr.steps.iter().map(step_view).collect(),
            checks: pr
                .verify_checks
                .iter()
                .map(|check| MultiplanCheckView {
                    label: check.label.clone(),
                    location: Some(PillView::new(
                        location_label(check.where_to_run),
                        BadgeTone::Neutral,
                    )),
                    outcome: outcome_pill(check.outcome),
                    evidence: check.evidence.clone(),
                })
                .collect(),
            open,
            answered: group(MultiplanQuestionState::Answered),
            suggested: group(MultiplanQuestionState::Suggested),
            ask: self.panel.ask.open.then(|| self.panel.ask.clone()),
            can_ask: !locked,
            agent_questions_enabled: snapshot.multiplan.agent_questions_enabled,
            can_toggle_agent_questions: !locked,
            hash_copied: self.panel.copied,
            depends_on: links(snapshot, pr, true),
            unblocks: links(snapshot, pr, false),
        })
    }

    pub fn choose_option(&mut self, question: &str, option: &str) {
        self.panel.answers.entry(question.to_owned()).or_default().option = Some(option.to_owned());
    }

    pub fn repository_action(&self) -> Result<Option<RepositoryAction>> {
        let snapshot = self.loaded_snapshot()?;
        let pr = self.selected_pr(snapshot)?;
        Ok(repository_notice(pr).map(|notice| notice.action))
    }

    fn selected_pr<'a>(&self, snapshot: &'a MultiplanSnapshot) -> Result<&'a MultiplanPr> {
        let id = self.approval_pr.as_deref().ok_or_else(missing_pr)?;
        find_pr(snapshot, id)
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
        let snapshot = self.loaded_snapshot()?;
        let pr = self.approval_pr.clone().ok_or_else(missing_pr)?;
        let draft = &self.panel.ask;
        Ok(MultiplanAskRequest {
            multiplan_id: snapshot.multiplan.id.clone(),
            pr_id: Some(pr),
            prompt: draft.prompt.trim().to_owned(),
            options: draft
                .options
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
            recommended_option_index: None,
            recommendation_note: None,
            required: true,
            expected_revision: snapshot.multiplan.revision,
        })
    }

    pub fn toggle_agent_questions_request(&self) -> Result<(String, bool, i64)> {
        let snapshot = self.loaded_snapshot()?;
        Ok((
            snapshot.multiplan.id.clone(),
            !snapshot.multiplan.agent_questions_enabled,
            snapshot.multiplan.revision,
        ))
    }

    pub fn set_note(&mut self, question: &str, note: String) {
        self.panel.answers.entry(question.to_owned()).or_default().note = note;
    }

    pub fn mark_hash_copied(&mut self) {
        self.panel.copied = true;
    }

    pub(super) fn retain_open_drafts(&mut self, snapshot: &MultiplanSnapshot, advanced: bool) {
        let open = |id: &String| {
            snapshot.questions.iter().any(|question| {
                &question.id == id && question.state == MultiplanQuestionState::Open
            })
        };
        self.panel.answers.retain(|id, _| open(id));
        self.panel.copied = false;
        if advanced {
            self.panel.ask = AskDraft::default();
        }
    }

    pub(super) fn reset_panel(&mut self) {
        self.panel = MultiplanPanelInput::default();
    }

    pub fn question_request(
        &self,
        action: &QuestionAction,
    ) -> Result<(MultiplanQuestionTransitionRequest, QuestionCommand)> {
        let snapshot = self.loaded_snapshot()?;
        let (id, command) = match action {
            QuestionAction::Choose { .. } => {
                return Err(invalid(copy::MULTIPLAN_QUESTION_MISSING));
            }
            QuestionAction::Answer(id) => {
                let draft = self.panel.answers.get(id);
                let option_id = draft
                    .and_then(|answer| answer.option.clone())
                    .ok_or_else(|| invalid(copy::MULTIPLAN_NEEDS_OPTION))?;
                let note = draft
                    .map(|answer| answer.note.trim())
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned);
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

    pub fn read_request(&self) -> Result<Option<(String, String, i64, String)>> {
        match self.approval_pr.as_deref() {
            Some(id) => self.read_request_of(id),
            None => Ok(None),
        }
    }

    pub fn read_request_of(&self, id: &str) -> Result<Option<(String, String, i64, String)>> {
        let snapshot = self.loaded_snapshot()?;
        let pr = find_pr(snapshot, id)?;
        Ok((!self.busy && !is_read(snapshot, pr)).then(|| {
            (
                snapshot.multiplan.id.clone(),
                pr.id.clone(),
                snapshot.multiplan.revision,
                pr.content_hash.clone(),
            )
        }))
    }
}
