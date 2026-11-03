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

const APPROVE_COMMAND: &str = "programme.approve";
const QUESTION_LIST: &str = "programme.questions";
const QUESTION_ASK: &str = "programme.ask";
const QUESTION_ANSWER: &str = "programme.answer";
const QUESTION_REOPEN: &str = "programme.reopen";
const QUESTION_SUGGESTION: &str = "programme.suggestion";
const PROGRAMME_ID_HELP: &str = "Programme identifier";
const PR_KEY_HELP: &str = "Pull request key within the programme";
const QUESTION_ID_HELP: &str = "Question identifier";
const REVISION_HELP: &str = "Expected programme revision";
const QUESTION_HASH_HELP: &str = "Expected question content hash";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ProgrammeCommand {
    #[command(about = "Approve one programme PR for its current content")]
    Approve {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(help = "Unique PR key within the programme")]
        pr_key: String,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
        #[arg(long, help = "Current PR content SHA-256")]
        content_hash: String,
    },
    #[command(about = "List questions and open counts")]
    Questions {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: Option<String>,
    },
    #[command(about = "Ask a manual question")]
    Ask {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: Option<String>,
        #[arg(long, help = "Question prompt")]
        prompt: String,
        #[arg(long = "option", required = true, help = "Answer option label")]
        options: Vec<String>,
        #[arg(long, help = "One-based recommended option number")]
        recommend: Option<u32>,
        #[arg(long, help = "Reason for the recommendation")]
        recommendation_note: Option<String>,
        #[arg(long, help = "Make the question optional")]
        optional: bool,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
    },
    #[command(about = "Answer a question")]
    Answer {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: String,
        #[arg(help = QUESTION_ID_HELP)]
        question_id: String,
        #[arg(long = "option", help = "Chosen option identifier")]
        option_id: String,
        #[arg(long, help = "Optional answer note")]
        note: Option<String>,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
        #[arg(long = "question-hash", help = QUESTION_HASH_HELP)]
        question_hash: String,
    },
    #[command(about = "Reopen an answered question")]
    Reopen {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: String,
        #[arg(help = QUESTION_ID_HELP)]
        question_id: String,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
        #[arg(long = "question-hash", help = QUESTION_HASH_HELP)]
        question_hash: String,
    },
    #[command(about = "Accept or dismiss an agent suggestion")]
    Suggestion {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: String,
        #[arg(help = QUESTION_ID_HELP)]
        question_id: String,
        #[arg(
            long,
            conflicts_with = "dismiss",
            required_unless_present = "dismiss",
            help = "Accept the suggested question"
        )]
        accept: bool,
        #[arg(
            long,
            conflicts_with = "accept",
            required_unless_present = "accept",
            help = "Dismiss the suggested question"
        )]
        dismiss: bool,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
        #[arg(long = "question-hash", help = QUESTION_HASH_HELP)]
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
        ProgrammeCommand::Approve { programme_id, pr_key, revision, content_hash } => {
            let receipt = workspace_runtime::programme::approve(
                &store,
                &programme_id,
                &pr_key,
                revision,
                &content_hash,
            )?;
            Output::new(
                APPROVE_COMMAND,
                &receipt,
                format!("Approved {} at revision {}\n", pr_key, receipt.programme_revision),
            )
        }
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
