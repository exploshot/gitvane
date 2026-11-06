use std::time::{SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use shared_errors::{Error, ProgrammeRejection};
use shared_types::programme::{
    ProgrammeAnswerRequest, ProgrammeAskRequest, ProgrammeBuildWindow,
    ProgrammeQuestionTransitionRequest, ProgrammeSuggestionResolution,
    ProgrammeSuggestionResolutionRequest,
};
use workspace_runtime::programme_actions;
use workspace_runtime::programme_questions::{self, LOCAL_DECISION_ACTOR};

use crate::data_dir;
use crate::reply::{Failure, Output};

const APPROVE_COMMAND: &str = "programme.approve";
const APPROVE_HELP: &str = "Approve one programme PR for its current content";
const APPROVE_SUCCESS_LABEL: &str = "Approved";
const APPROVE_REVISION_LABEL: &str = "at revision";
const QUESTION_LIST: &str = "programme.questions";
const QUESTION_ASK: &str = "programme.ask";
const QUESTION_ANSWER: &str = "programme.answer";
const QUESTION_REOPEN: &str = "programme.reopen";
const QUESTION_SUGGESTION: &str = "programme.suggestion";
const PROGRAMME_ID_HELP: &str = "Programme identifier";
const PR_KEY_HELP: &str = "Pull request key within the programme";
const PR_CONTENT_HASH_HELP: &str = "Current PR content SHA-256";
const QUESTION_ID_HELP: &str = "Question identifier";
const REVISION_HELP: &str = "Expected programme revision";
const QUESTION_HASH_HELP: &str = "Expected question content hash";
const PROGRAMME_LIST: &str = "programme.list";
const PROGRAMME_CREATE: &str = "programme.create";
const PROGRAMME_ADD: &str = "programme.add";
const PROGRAMME_SHOW: &str = "programme.show";
const PROGRAMME_NEXT: &str = "programme.next";
const PROGRAMME_WINDOW: &str = "programme.window";
const CREATE_ABOUT: &str = "Create a programme, optionally from a local stack";
const ADD_ABOUT: &str = "Add a provider pull request to a programme";
const LIST_ABOUT: &str = "List programmes, optionally filtered by --repo";
const SHOW_ABOUT: &str = "Show a programme and its current analysis";
const NEXT_ABOUT: &str = "List the next ranked pull requests in a programme";
const WINDOW_ABOUT: &str = "Show or update a programme's build window";
const TITLE_HELP: &str = "Programme title";
const STACK_HELP: &str = "Local stack name to import from --repo";
const PROVIDER_PR_HELP: &str = "Provider pull request identity as JSON";
const LIMIT_HELP: &str = "Maximum number of ranked pull requests to show";
const CURRENT_HELP: &str = "Pull request key of the current work context for ranking";
const WINDOW_START_HELP: &str = "Local build window start time";
const WINDOW_ZONE_HELP: &str = "Build window time zone";
const WINDOW_DAYS_HELP: &str = "Comma-separated weekdays, Monday=0 through Sunday=6";
const WINDOW_END_HELP: &str = "Local build window end time";
const WINDOW_CLEAR_END_HELP: &str = "Remove the build window end time";
const WINDOW_ENABLE_HELP: &str = "Enable the build window";
const WINDOW_DISABLE_HELP: &str = "Disable the build window";
const WINDOW_REVISION_HELP: &str = "Expected programme revision, required when updating the window";
const REPOSITORY_NOT_REGISTERED: &str = "selected repository is not registered";

const QUESTION_LIST_HELP: &str = "List questions and open counts";
const QUESTION_ASK_HELP: &str = "Ask a manual question";
const QUESTION_PROMPT_HELP: &str = "Question prompt";
const OPTION_LABEL_HELP: &str = "Answer option label";
const RECOMMENDED_OPTION_HELP: &str = "One-based recommended option number";
const RECOMMENDATION_NOTE_HELP: &str = "Reason for the recommendation";
const OPTIONAL_QUESTION_HELP: &str = "Make the question optional";
const QUESTION_ANSWER_HELP: &str = "Answer a question";
const OPTION_ID_HELP: &str = "Chosen option identifier";
const ANSWER_NOTE_HELP: &str = "Optional answer note";
const QUESTION_REOPEN_HELP: &str = "Reopen an answered question";
const QUESTION_SUGGESTION_HELP: &str = "Accept or dismiss an agent suggestion";
const ACCEPT_SUGGESTION_HELP: &str = "Accept the suggested question";
const DISMISS_SUGGESTION_HELP: &str = "Dismiss the suggested question";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ProgrammeCommand {
    #[command(about = CREATE_ABOUT)]
    Create {
        #[arg(long, help = TITLE_HELP)]
        title: String,
        #[arg(long, help = STACK_HELP)]
        stack: Option<String>,
    },
    #[command(about = ADD_ABOUT)]
    Add {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(long, help = PROVIDER_PR_HELP)]
        provider_pr: String,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
    },
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = SHOW_ABOUT)]
    Show {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(long, help = CURRENT_HELP)]
        current: Option<String>,
    },
    #[command(about = NEXT_ABOUT)]
    Next {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(long, default_value_t = programme_actions::NEXT_LIMIT, help = LIMIT_HELP)]
        limit: usize,
        #[arg(long, help = CURRENT_HELP)]
        current: Option<String>,
    },
    #[command(about = APPROVE_HELP)]
    Approve {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: String,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
        #[arg(long, help = PR_CONTENT_HASH_HELP)]
        content_hash: String,
    },
    #[command(about = WINDOW_ABOUT)]
    Window {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(long, help = WINDOW_START_HELP)]
        start: Option<String>,
        #[arg(long, help = WINDOW_ZONE_HELP)]
        zone: Option<String>,
        #[arg(long, value_delimiter = ',', help = WINDOW_DAYS_HELP)]
        days: Option<Vec<i32>>,
        #[arg(long, conflicts_with = "clear_end", help = WINDOW_END_HELP)]
        end: Option<String>,
        #[arg(long, help = WINDOW_CLEAR_END_HELP)]
        clear_end: bool,
        #[arg(long, conflicts_with = "disable", help = WINDOW_ENABLE_HELP)]
        enable: bool,
        #[arg(long, help = WINDOW_DISABLE_HELP)]
        disable: bool,
        #[arg(long, help = WINDOW_REVISION_HELP)]
        revision: Option<i64>,
    },
    #[command(about = QUESTION_LIST_HELP)]
    Questions {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: Option<String>,
    },
    #[command(about = QUESTION_ASK_HELP)]
    Ask {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: Option<String>,
        #[arg(long, help = QUESTION_PROMPT_HELP)]
        prompt: String,
        #[arg(long = "option", required = true, help = OPTION_LABEL_HELP)]
        options: Vec<String>,
        #[arg(long, help = RECOMMENDED_OPTION_HELP)]
        recommend: Option<u32>,
        #[arg(long, help = RECOMMENDATION_NOTE_HELP)]
        recommendation_note: Option<String>,
        #[arg(long, help = OPTIONAL_QUESTION_HELP)]
        optional: bool,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
    },
    #[command(about = QUESTION_ANSWER_HELP)]
    Answer {
        #[arg(help = PROGRAMME_ID_HELP)]
        programme_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: String,
        #[arg(help = QUESTION_ID_HELP)]
        question_id: String,
        #[arg(long = "option", help = OPTION_ID_HELP)]
        option_id: String,
        #[arg(long, help = ANSWER_NOTE_HELP)]
        note: Option<String>,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
        #[arg(long = "question-hash", help = QUESTION_HASH_HELP)]
        question_hash: String,
    },
    #[command(about = QUESTION_REOPEN_HELP)]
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
    #[command(about = QUESTION_SUGGESTION_HELP)]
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
            help = ACCEPT_SUGGESTION_HELP
        )]
        accept: bool,
        #[arg(
            long,
            conflicts_with = "accept",
            required_unless_present = "accept",
            help = DISMISS_SUGGESTION_HELP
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

pub async fn run(command: ProgrammeCommand, global: &crate::GlobalArgs) -> Result<Output, Failure> {
    let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    match command {
        ProgrammeCommand::Create { title, stack } => {
            let analysis = match stack {
                None => programme_actions::create(&store, title, now_ms()?)?,
                Some(stack) => {
                    let path = global
                        .repo
                        .as_ref()
                        .and_then(|path| path.to_str())
                        .ok_or_else(|| refused(ProgrammeRejection::InvalidState))?;
                    workspace_runtime::programme_imports::create_from_stack(
                        &store,
                        title,
                        path,
                        &stack,
                        now_ms()?,
                    )
                    .await?
                }
            };
            let text = format!("{}\n", analysis.snapshot.programme.id);
            Output::new(PROGRAMME_CREATE, &analysis, text)
        }
        ProgrammeCommand::Add { programme_id, provider_pr, revision } => {
            let identity = serde_json::from_str(&provider_pr)
                .map_err(|_| refused(ProgrammeRejection::InvalidState))?;
            let analysis = workspace_runtime::programme_imports::add_provider(
                &store,
                &programme_id,
                identity,
                revision,
                now_ms()?,
            )
            .await?;
            let text = format!("{}\n", analysis.snapshot.programme.revision);
            Output::new(PROGRAMME_ADD, &analysis, text)
        }
        ProgrammeCommand::List => {
            let repository_id = match global.repo.as_ref() {
                Some(path) => {
                    let root = git_engine::discover_repository_root(path, false)?;
                    let root =
                        root.to_str().ok_or_else(|| refused(ProgrammeRejection::InvalidState))?;
                    let identity = git_engine::repository_identity(root)?;
                    let identity = identity
                        .to_str()
                        .ok_or_else(|| refused(ProgrammeRejection::InvalidState))?;
                    let repository = store
                        .find_repository_by_canonical_git_dir(store::LocalDirectoryPath::parse(
                            identity,
                        )?)
                        .await?
                        .ok_or_else(|| Error::RecordNotFound {
                            table: store::REPOSITORY_TABLE,
                            detail: REPOSITORY_NOT_REGISTERED.to_owned(),
                        })?;
                    Some(repository.id)
                }
                None => None,
            };
            let programmes = programme_actions::list(
                &store,
                repository_id.as_ref().map(store::RecordId::as_str),
            )
            .await?;
            let text = programmes
                .iter()
                .map(|programme| format!("{}\t{}\n", programme.id, programme.title))
                .collect::<String>();
            Output::new(PROGRAMME_LIST, &programmes, text)
        }
        ProgrammeCommand::Show { programme_id, current } => {
            let current = scope_id(&store, &programme_id, current.as_deref())?;
            let analysis = workspace_runtime::programme_imports::current_analysis(
                &store,
                &programme_id,
                current.as_deref(),
            )
            .await?;
            let text = format!(
                "{}\t{}\n",
                analysis.snapshot.programme.id, analysis.snapshot.programme.title
            );
            Output::new(PROGRAMME_SHOW, &analysis, text)
        }
        ProgrammeCommand::Next { programme_id, limit, current } => {
            let current = scope_id(&store, &programme_id, current.as_deref())?;
            let ranked =
                programme_actions::next(&store, &programme_id, current.as_deref(), limit).await?;
            let text = ranked
                .iter()
                .map(|pr| format!("{}\t{:?}\n", pr.key, pr.bucket))
                .collect::<String>();
            Output::new(PROGRAMME_NEXT, &ranked, text)
        }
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
                format!(
                    "{APPROVE_SUCCESS_LABEL} {pr_key} {APPROVE_REVISION_LABEL} {}\n",
                    receipt.programme_revision
                ),
            )
        }
        ProgrammeCommand::Window {
            programme_id,
            start,
            zone,
            days,
            end,
            clear_end,
            enable,
            disable,
            revision,
        } => {
            let changes = start.is_some()
                || zone.is_some()
                || days.is_some()
                || end.is_some()
                || clear_end
                || enable
                || disable;
            let existing = programme_actions::window_get(&store, &programme_id)?;
            if !changes {
                if revision.is_some() {
                    return Err(refused(ProgrammeRejection::InvalidState).into());
                }
                let text = existing.as_ref().map_or_else(String::new, |window| {
                    format!("{}\t{}\n", window.zone, window.local_start)
                });
                return Output::new(PROGRAMME_WINDOW, &existing, text);
            }
            let revision = revision.ok_or_else(|| refused(ProgrammeRejection::InvalidState))?;
            let window = match existing {
                Some(mut window) => {
                    if let Some(start) = start {
                        window.local_start = start;
                    }
                    if let Some(zone) = zone {
                        window.zone = zone;
                    }
                    if let Some(days) = days {
                        window.days = days;
                    }
                    if clear_end {
                        window.local_end = None;
                    } else if end.is_some() {
                        window.local_end = end;
                    }
                    if enable {
                        window.enabled = true;
                    }
                    if disable {
                        window.enabled = false;
                    }
                    window
                }
                None => ProgrammeBuildWindow {
                    programme_id: programme_id.clone(),
                    zone: zone.ok_or_else(|| refused(ProgrammeRejection::InvalidState))?,
                    local_start: start.ok_or_else(|| refused(ProgrammeRejection::InvalidState))?,
                    local_end: end,
                    days: days.ok_or_else(|| refused(ProgrammeRejection::InvalidState))?,
                    enabled: !disable,
                },
            };
            let analysis =
                programme_actions::window_set(&store, &programme_id, window, revision, now_ms()?)
                    .await?;
            Output::new(
                PROGRAMME_WINDOW,
                &analysis,
                format!("{}\n", analysis.snapshot.programme.revision),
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
