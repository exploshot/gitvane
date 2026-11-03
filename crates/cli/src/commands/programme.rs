use std::time::{SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use shared_errors::{Error, ProgrammeRejection};
use shared_types::programme::{
    ProgrammeAnswerRequest, ProgrammeAskRequest, ProgrammeQuestionTransitionRequest,
    ProgrammeSuggestionResolution, ProgrammeSuggestionResolutionRequest,
};
use workspace_runtime::programme_questions::{self, LOCAL_DECISION_ACTOR};

use crate::data_dir;
use crate::reply::{Failure, Output};

const QUESTION_LIST: &str = "programme.questions";
const QUESTION_ASK: &str = "programme.ask";
const QUESTION_ANSWER: &str = "programme.answer";
const QUESTION_REOPEN: &str = "programme.reopen";
const QUESTION_SUGGESTION: &str = "programme.suggestion";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ProgrammeCommand {
    #[command(about = "List questions and open counts")]
    Questions { programme_id: String, pr_key: Option<String> },
    #[command(about = "Ask a manual question")]
    Ask {
        programme_id: String,
        pr_key: Option<String>,
        #[arg(long)]
        prompt: String,
        #[arg(long = "option", required = true)]
        options: Vec<String>,
        #[arg(long)]
        recommend: Option<u32>,
        #[arg(long)]
        recommendation_note: Option<String>,
        #[arg(long)]
        optional: bool,
        #[arg(long)]
        revision: i64,
    },
    #[command(about = "Answer a question")]
    Answer {
        programme_id: String,
        pr_key: String,
        question_id: String,
        #[arg(long = "option")]
        option_id: String,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        revision: i64,
        #[arg(long = "question-hash")]
        question_hash: String,
    },
    #[command(about = "Reopen an answered question")]
    Reopen {
        programme_id: String,
        pr_key: String,
        question_id: String,
        #[arg(long)]
        revision: i64,
        #[arg(long = "question-hash")]
        question_hash: String,
    },
    #[command(about = "Accept or dismiss an agent suggestion")]
    Suggestion {
        programme_id: String,
        pr_key: String,
        question_id: String,
        #[arg(long, conflicts_with = "dismiss", required_unless_present = "dismiss")]
        accept: bool,
        #[arg(long, conflicts_with = "accept", required_unless_present = "accept")]
        dismiss: bool,
        #[arg(long)]
        revision: i64,
        #[arg(long = "question-hash")]
        question_hash: String,
    },
}

fn refused(reason: ProgrammeRejection) -> Error {
    Error::Programme { reason }
}

fn now_ms() -> Result<i64, Error> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| refused(ProgrammeRejection::InvalidClock))?;
    i64::try_from(elapsed.as_millis()).map_err(|_| refused(ProgrammeRejection::InvalidClock))
}

fn scope_id(
    store: &store::SqlStore,
    programme_id: &str,
    key: Option<&str>,
) -> Result<Option<String>, Error> {
    match key {
        Some(key) => programme_questions::resolve_pr_key(store, programme_id, key).map(Some),
        None => Ok(None),
    }
}

pub async fn run(command: ProgrammeCommand) -> Result<Output, Failure> {
    let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    match command {
        ProgrammeCommand::Questions { programme_id, pr_key } => {
            let pr_id = scope_id(&store, &programme_id, pr_key.as_deref())?;
            let listed =
                programme_questions::list_questions(&store, &programme_id, pr_id.as_deref())?;
            Output::new(QUESTION_LIST, &listed, format!("{} questions\n", listed.questions.len()))
        }
        ProgrammeCommand::Ask {
            programme_id,
            pr_key,
            prompt,
            options,
            recommend,
            recommendation_note,
            optional,
            revision,
        } => {
            let pr_id = scope_id(&store, &programme_id, pr_key.as_deref())?;
            let recommended_option_index = recommend
                .map(|number| {
                    number.checked_sub(1).ok_or_else(|| refused(ProgrammeRejection::InvalidOption))
                })
                .transpose()?;
            let outcome = programme_questions::ask_question(
                &store,
                ProgrammeAskRequest {
                    programme_id,
                    pr_id,
                    prompt,
                    options,
                    recommended_option_index,
                    recommendation_note,
                    required: !optional,
                    expected_revision: revision,
                },
                now_ms()?,
            )?;
            Output::new(QUESTION_ASK, &outcome, format!("{}\n", outcome.question.id))
        }
        ProgrammeCommand::Answer {
            programme_id,
            pr_key,
            question_id,
            option_id,
            note,
            revision,
            question_hash,
        } => {
            let pr_id = Some(programme_questions::resolve_pr_key(&store, &programme_id, &pr_key)?);
            let outcome = programme_questions::answer_question(
                &store,
                ProgrammeAnswerRequest {
                    programme_id,
                    pr_id,
                    question_id,
                    option_id,
                    note,
                    expected_revision: revision,
                    expected_question_hash: question_hash,
                },
                LOCAL_DECISION_ACTOR,
                now_ms()?,
            )?;
            Output::new(QUESTION_ANSWER, &outcome, format!("{}\n", outcome.question.id))
        }
        ProgrammeCommand::Reopen { programme_id, pr_key, question_id, revision, question_hash } => {
            let pr_id = Some(programme_questions::resolve_pr_key(&store, &programme_id, &pr_key)?);
            let outcome = programme_questions::reopen_question(
                &store,
                ProgrammeQuestionTransitionRequest {
                    programme_id,
                    pr_id,
                    question_id,
                    expected_revision: revision,
                    expected_question_hash: question_hash,
                },
                now_ms()?,
            )?;
            Output::new(QUESTION_REOPEN, &outcome, format!("{}\n", outcome.question.id))
        }
        ProgrammeCommand::Suggestion {
            programme_id,
            pr_key,
            question_id,
            accept,
            dismiss,
            revision,
            question_hash,
        } => {
            if accept == dismiss {
                return Err(refused(ProgrammeRejection::InvalidState).into());
            }
            let pr_id = Some(programme_questions::resolve_pr_key(&store, &programme_id, &pr_key)?);
            let outcome = programme_questions::resolve_suggestion(
                &store,
                ProgrammeSuggestionResolutionRequest {
                    transition: ProgrammeQuestionTransitionRequest {
                        programme_id,
                        pr_id,
                        question_id,
                        expected_revision: revision,
                        expected_question_hash: question_hash,
                    },
                    resolution: if accept {
                        ProgrammeSuggestionResolution::Accept
                    } else {
                        ProgrammeSuggestionResolution::Dismiss
                    },
                },
                now_ms()?,
            )?;
            Output::new(QUESTION_SUGGESTION, &outcome, format!("{}\n", outcome.question.id))
        }
    }
}
