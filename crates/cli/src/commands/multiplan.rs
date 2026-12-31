use std::time::{SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use std::sync::Arc;

use gitvane_core::multiplan_pull_request::{
    MultiplanPullRequestRequest, prepare_multiplan_pull_request,
};
use gitvane_core::new_pull_request::PullRequestRequests;
use gitvane_core::team_document_endpoint::local_key_vault;
use serde::Serialize;
use shared_errors::{Error, MultiplanRejection};
use shared_types::multiplan::{
    MultiplanAgentQuestionsRequest, MultiplanAnalysis, MultiplanAnswerRequest, MultiplanAskRequest,
    MultiplanBuildWindow, MultiplanPatchOp, MultiplanQuestionTransitionRequest, MultiplanStanding,
    MultiplanSuggestionResolution, MultiplanSuggestionResolutionRequest,
};
use workspace_runtime::build_window;
use workspace_runtime::multiplan::{self, rejected};
use workspace_runtime::multiplan_actions;
use workspace_runtime::multiplan_edit;
use workspace_runtime::multiplan_patch;
use workspace_runtime::multiplan_questions::{self, LOCAL_DECISION_ACTOR};
use workspace_runtime::multiplan_selectors;
use workspace_runtime::space_programmes::{
    ProgrammeAuthor, SharedProgramme, find_shared_programme, is_shared_programme, shared_programmes,
};

use crate::commands::flow::{execution_output, runner_for_execution_path};
use crate::commands::multiplan_edit::{EDIT_ABOUT, MultiplanEditCommand, run_edit};
use crate::commands::multiplan_presence;
use crate::commands::pr_create::{PullRequestCreateWriteArgs, preview_or_create};
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};
use crate::views::sanitize;

const APPROVE_COMMAND: &str = "multiplan.approve";
const BUILD_COMMAND: &str = "multiplan.build";
const BUILD_ABOUT: &str = "Start the approved build of one multiplan PR now";
const DELETE_COMMAND: &str = "multiplan.delete";
const DELETE_ABOUT: &str = "Delete a multiplan that has no active builds";
const DELETE_SUCCESS_LABEL: &str = "Deleted";
const APPROVE_HELP: &str = "Approve one multiplan PR for its current content";
const OPEN_PR_COMMAND: &str = "multiplan.open-pr";
const OPEN_PR_PREVIEW_COMMAND: &str = "multiplan.open-pr-preview";
const OPEN_PR_ABOUT: &str = "Open a provider pull request from a planned local branch";
const READ_COMMAND: &str = "multiplan.read";
const READ_HELP: &str = "Mark one multiplan PR read for its current content";
const READ_SUCCESS_LABEL: &str = "Read";
const APPROVE_SUCCESS_LABEL: &str = "Approved";
const APPROVE_REVISION_LABEL: &str = "at revision";
const QUESTION_LIST: &str = "multiplan.questions";
const QUESTION_ASK: &str = "multiplan.ask";
const QUESTION_AGENT_TOGGLE: &str = "multiplan.agent-questions";
const QUESTION_ANSWER: &str = "multiplan.answer";
const QUESTION_REOPEN: &str = "multiplan.reopen";
const QUESTION_SUGGESTION: &str = "multiplan.suggestion";
pub(super) const MULTIPLAN_ID_HELP: &str = "Multiplan identifier";
pub(super) const PR_KEY_HELP: &str = "Pull request key within the multiplan";
const PR_CONTENT_HASH_HELP: &str = "Current PR content SHA-256";
const QUESTION_ID_HELP: &str = "Question identifier";
const REVISION_HELP: &str = "Expected multiplan revision";
const QUESTION_HASH_HELP: &str = "Expected question content hash";
const MULTIPLAN_LIST: &str = "multiplan.list";
const MULTIPLAN_CREATE: &str = "multiplan.create";
const MULTIPLAN_ADD: &str = "multiplan.add";
const MULTIPLAN_SHOW: &str = "multiplan.show";
const SHARED_CUT: &str = "a member shares more plans than can be shown; the rest is left out";
const SHARED_UNREADABLE: &str = "the programmes of your spaces could not be read";
const MULTIPLAN_PATCH: &str = "multiplan.patch";
const MULTIPLAN_REFRESH: &str = "multiplan.refresh";
const MULTIPLAN_HISTORY: &str = "multiplan.history";
const INVALID_PATCH_PAYLOAD: &str = "invalid multiplan patch operations";
const PATCH_ABOUT: &str = "Apply add/remove step, dependency and selector edits atomically";
const PATCH_OPS_HELP: &str = "JSON array of patch operations, each tagged by op";
const PATCH_REVISION_HELP: &str = "Expected multiplan revision; a stale value is refused";
const REFRESH_ABOUT: &str = "Re-sync a multiplan with provider state and save a revision on change";
const HISTORY_ABOUT: &str = "List saved multiplan revisions, or show one with --revision";
const HISTORY_REVISION_HELP: &str = "Revision to show in full";
const MULTIPLAN_NEXT: &str = "multiplan.next";
const MULTIPLAN_WINDOW: &str = "multiplan.window";
const MULTIPLAN_GOAL: &str = "multiplan.goal";
const CREATE_ABOUT: &str = "Create a multiplan, optionally from a local stack";
const ADD_ABOUT: &str = "Add provider pull requests to a multiplan atomically";
const LIST_ABOUT: &str = "List multiplans, optionally filtered by --repo";
const SHOW_ABOUT: &str = "Show a multiplan and its current analysis";
const NEXT_ABOUT: &str = "List the next ranked pull requests in a multiplan";
const PRESENCE_ABOUT: &str = "Show who else is in a multiplan right now";
const GOAL_ABOUT: &str = "Show or update a multiplan's goal; empty text clears it";
const GOAL_TEXT_HELP: &str = "New goal text";
const GOAL_REVISION_HELP: &str = "Expected multiplan revision, required when updating the goal";
const WINDOW_ABOUT: &str = "Show or update a multiplan's build window";
const TITLE_HELP: &str = "Multiplan title";
const STACK_HELP: &str = "Local stack name to import from --repo";
const PROVIDER_PR_HELP: &str = "Provider pull request identity as JSON, repeatable";
const LIMIT_HELP: &str = "Maximum number of ranked pull requests to show";
const CURRENT_HELP: &str = "Pull request key of the current work context for ranking";
const WINDOW_START_HELP: &str = "Local build window start time";
const WINDOW_ZONE_HELP: &str = "Build window time zone";
const WINDOW_DAYS_HELP: &str = "Comma-separated weekdays, Monday=0 through Sunday=6";
const WINDOW_END_HELP: &str = "Local build window end time";
const WINDOW_CLEAR_END_HELP: &str = "Remove the build window end time";
const WINDOW_ENABLE_HELP: &str = "Enable the build window";
const WINDOW_DISABLE_HELP: &str = "Disable the build window";
const WINDOW_REVISION_HELP: &str = "Expected multiplan revision, required when updating the window";

const QUESTION_LIST_HELP: &str = "List questions and open counts";
const QUESTION_ASK_HELP: &str = "Ask a manual question, or propose one as an agent";
const AGENT_PROPOSAL_HELP: &str = "Record the question as an agent suggestion awaiting review";
const AGENT_TOGGLE_HELP: &str = "Enable or disable agent question suggestions";
const AGENT_ENABLE_HELP: &str = "Allow agent suggestions";
const AGENT_DISABLE_HELP: &str = "Refuse agent suggestions and withdraw pending ones";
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
pub enum MultiplanCommand {
    #[command(about = CREATE_ABOUT)]
    Create {
        #[arg(long, help = TITLE_HELP)]
        title: String,
        #[arg(long, help = STACK_HELP)]
        stack: Option<String>,
    },
    #[command(about = PATCH_ABOUT)]
    Patch {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(long, value_parser = crate::parse_text, help = PATCH_OPS_HELP)]
        ops: String,
        #[arg(long = "expected-revision", help = PATCH_REVISION_HELP)]
        revision: i64,
    },
    #[command(about = EDIT_ABOUT)]
    Edit {
        #[command(subcommand)]
        command: MultiplanEditCommand,
    },
    #[command(about = REFRESH_ABOUT)]
    Refresh {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
    },
    #[command(about = HISTORY_ABOUT)]
    History {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(long, help = HISTORY_REVISION_HELP)]
        revision: Option<i64>,
    },
    #[command(about = ADD_ABOUT)]
    Add {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(long, required = true, help = PROVIDER_PR_HELP)]
        provider_pr: Vec<String>,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
    },
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = SHOW_ABOUT)]
    Show {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(long, help = CURRENT_HELP)]
        current: Option<String>,
    },
    #[command(about = NEXT_ABOUT)]
    Next {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(long, default_value_t = multiplan_actions::NEXT_LIMIT, help = LIMIT_HELP)]
        limit: usize,
        #[arg(long, help = CURRENT_HELP)]
        current: Option<String>,
    },
    #[command(about = PRESENCE_ABOUT)]
    Presence {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
    },
    #[command(about = APPROVE_HELP)]
    Approve {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: String,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
        #[arg(long, help = PR_CONTENT_HASH_HELP)]
        content_hash: String,
    },
    #[command(about = READ_HELP)]
    Read {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: String,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
        #[arg(long, help = PR_CONTENT_HASH_HELP)]
        content_hash: String,
    },
    #[command(about = BUILD_ABOUT)]
    Build {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: String,
    },
    #[command(about = DELETE_ABOUT)]
    Delete {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
    },
    #[command(name = "open-pr", about = OPEN_PR_ABOUT)]
    OpenPr {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: String,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
        #[arg(long, help = PR_CONTENT_HASH_HELP)]
        content_hash: String,
        #[command(flatten)]
        write: PullRequestCreateWriteArgs,
    },
    #[command(about = GOAL_ABOUT)]
    Goal {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(help = GOAL_TEXT_HELP)]
        text: Option<String>,
        #[arg(long, requires = "text", help = GOAL_REVISION_HELP)]
        revision: Option<i64>,
    },
    #[command(about = WINDOW_ABOUT)]
    Window {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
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
    #[command(flatten)]
    Question(MultiplanQuestionCommand),
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum MultiplanQuestionCommand {
    #[command(about = QUESTION_LIST_HELP)]
    Questions {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(help = PR_KEY_HELP)]
        pr_key: Option<String>,
    },
    #[command(about = QUESTION_ASK_HELP)]
    Ask {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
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
        #[arg(long, help = AGENT_PROPOSAL_HELP)]
        agent: bool,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
    },
    #[command(name = "agent-questions", about = AGENT_TOGGLE_HELP)]
    AgentQuestions {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(
            long,
            conflicts_with = "disable",
            required_unless_present = "disable",
            help = AGENT_ENABLE_HELP
        )]
        enable: bool,
        #[arg(long, help = AGENT_DISABLE_HELP)]
        disable: bool,
        #[arg(long, help = REVISION_HELP)]
        revision: i64,
    },
    #[command(about = QUESTION_ANSWER_HELP)]
    Answer {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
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
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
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
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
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

fn now_ms() -> Result<i64, Error> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| rejected(MultiplanRejection::InvalidClock))?;
    i64::try_from(elapsed.as_millis()).map_err(|_| rejected(MultiplanRejection::InvalidClock))
}

fn scope_id(
    store: &store::SqlStore,
    multiplan_id: &str,
    key: Option<&str>,
) -> Result<Option<String>, Error> {
    match key {
        Some(key) => multiplan_questions::resolve_pr_key(store, multiplan_id, key).map(Some),
        None => Ok(None),
    }
}

#[derive(Serialize)]
struct ShownProgramme {
    #[serde(flatten)]
    analysis: MultiplanAnalysis,
    standings: Vec<MultiplanStanding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reported: Option<SharedProgramme>,
}

fn standing_lines(analysis: &MultiplanAnalysis, standings: &[MultiplanStanding]) -> String {
    let key =
        |id: &str| analysis.snapshot.prs.iter().find(|pr| pr.id == id).map(|pr| sanitize(&pr.key));
    standings
        .iter()
        .filter_map(|standing| {
            let waits_on: Vec<String> = standing.waits_on.iter().filter_map(|id| key(id)).collect();
            Some(format!(
                "{}\t{:?}\t{}\n",
                key(&standing.pr_id)?,
                standing.state,
                waits_on.join(", ")
            ))
        })
        .collect()
}

fn reports(shared: &SharedProgramme) -> String {
    let name = |author: &ProgrammeAuthor| match &author.label {
        Some(label) => sanitize(label),
        None => author.device_id.clone(),
    };
    let prs = shared.snapshot.prs.iter();
    prs.filter_map(|pr| shared.plans.get(&pr.id).map(|report| (pr, report)))
        .map(|(pr, report)| {
            format!("{}\t{}\t{}\n", sanitize(&pr.key), sanitize(&pr.title), name(&report.author))
        })
        .collect()
}

fn unreadable(error: &Error) -> String {
    format!("{SHARED_UNREADABLE}: {error}")
}

async fn build(
    store: Arc<store::SqlStore>,
    multiplan_id: String,
    pr_key: String,
) -> Result<Output, Failure> {
    let pr_id = multiplan_questions::resolve_pr_key(&store, &multiplan_id, &pr_key)?;
    let repository_id = store::load_multiplan(&store, &multiplan_id)?
        .and_then(|snapshot| snapshot.prs.into_iter().find(|pr| pr.id == pr_id))
        .map(|pr| pr.repository_id)
        .ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))?;
    let path = multiplan::repository_path(&store, &repository_id).await?;
    let runner = runner_for_execution_path(Arc::clone(&store), &path).await?;
    let global = crate::GlobalArgs { repo: Some(path.into()), ..crate::GlobalArgs::default() };
    let target = Target::open(&global).await?;
    let result = async {
        let execution = multiplan::start_approved_build(
            store,
            &target.local()?.scope(),
            |_| Ok(runner),
            &multiplan_id,
            &pr_key,
            &repository_id,
            None,
        )
        .await?;
        execution_output(BUILD_COMMAND, &execution)
    }
    .await;
    Failure::settle(result, target.close().await)
}

pub async fn run(command: MultiplanCommand, global: &crate::GlobalArgs) -> Result<Output, Failure> {
    let store = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    match command {
        MultiplanCommand::Presence { multiplan_id } => {
            multiplan_presence::run(store, multiplan_id).await
        }
        MultiplanCommand::Create { title, stack } => {
            let analysis = match stack {
                None => multiplan_actions::create(&store, title, now_ms()?)?,
                Some(stack) => {
                    let path = global
                        .repo
                        .as_ref()
                        .and_then(|path| path.to_str())
                        .ok_or_else(|| rejected(MultiplanRejection::InvalidState))?;
                    workspace_runtime::multiplan_imports::create_from_stack(
                        &store,
                        title,
                        path,
                        &stack,
                        now_ms()?,
                    )
                    .await?
                }
            };
            let text = format!("{}\n", analysis.snapshot.multiplan.id);
            Output::new(MULTIPLAN_CREATE, &analysis, text)
        }
        MultiplanCommand::Add { multiplan_id, provider_pr, revision } => {
            let identities = provider_pr
                .iter()
                .map(|identity| serde_json::from_str(identity))
                .collect::<serde_json::Result<Vec<_>>>()
                .map_err(|_| rejected(MultiplanRejection::InvalidState))?;
            let analysis = workspace_runtime::multiplan_imports::add_providers(
                &store,
                &multiplan_id,
                identities,
                revision,
                now_ms()?,
            )
            .await?;
            let text = format!("{}\n", analysis.snapshot.multiplan.revision);
            Output::new(MULTIPLAN_ADD, &analysis, text)
        }
        MultiplanCommand::Patch { multiplan_id, ops, revision } => {
            let ops: Vec<MultiplanPatchOp> =
                crate::commands::json_payload::parse(&ops, INVALID_PATCH_PAYLOAD, None)?;
            let analysis =
                multiplan_patch::patch(&store, &multiplan_id, ops, revision, now_ms()?).await?;
            let text = format!("{}\n", analysis.snapshot.multiplan.revision);
            Output::new(MULTIPLAN_PATCH, &analysis, text)
        }
        MultiplanCommand::Edit { command } => {
            run_edit(command, global.repo.as_deref(), &store, now_ms()?).await
        }
        MultiplanCommand::Refresh { multiplan_id } => {
            let analysis = multiplan_selectors::refresh(&store, &multiplan_id, now_ms()?).await?;
            let text = format!("{}\n", analysis.snapshot.multiplan.revision);
            Output::new(MULTIPLAN_REFRESH, &analysis, text)
        }
        MultiplanCommand::History { multiplan_id, revision: None } => {
            let revisions = multiplan::multiplan_history(&store, &multiplan_id)?;
            let text = revisions.iter().map(|revision| format!("{revision}\n")).collect::<String>();
            Output::new(MULTIPLAN_HISTORY, &revisions, text)
        }
        MultiplanCommand::History { multiplan_id, revision: Some(revision) } => {
            let analysis =
                multiplan::analyse_multiplan_at_revision(&store, &multiplan_id, revision)?;
            let text = format!(
                "{}\t{}\n",
                analysis.snapshot.multiplan.revision, analysis.snapshot.multiplan.title
            );
            Output::new(MULTIPLAN_HISTORY, &analysis, text)
        }
        MultiplanCommand::List => {
            let repository_id = match global.repo.as_ref() {
                Some(path) => Some(multiplan_edit::registered_repository(&store, path).await?),
                None => None,
            };
            let mut multiplans = multiplan_actions::list(
                &store,
                repository_id.as_ref().map(store::RecordId::as_str),
            )
            .await?;
            let mut warning = None;
            if repository_id.is_none() {
                let shared = shared_programmes(Arc::clone(&store), Arc::new(local_key_vault()));
                match shared.await {
                    Ok(shared) => multiplans.extend(
                        shared
                            .into_iter()
                            .filter(|programme| is_shared_programme(programme.id()))
                            .map(|programme| programme.snapshot.multiplan),
                    ),
                    Err(error) => warning = Some(unreadable(&error)),
                }
            }
            let text = multiplans
                .iter()
                .map(|multiplan| format!("{}\t{}\n", multiplan.id, sanitize(&multiplan.title)))
                .collect::<String>();
            Ok(Output::new(MULTIPLAN_LIST, &multiplans, text)?.with_warning(warning))
        }
        MultiplanCommand::Show { multiplan_id, current } => {
            let vault = Arc::new(local_key_vault());
            let found = find_shared_programme(Arc::clone(&store), vault, &multiplan_id).await;
            let (reported, warning) = match found {
                Err(error) if !is_shared_programme(&multiplan_id) => {
                    (None, Some(unreadable(&error)))
                }
                found => {
                    let found = found?;
                    let cut = found.as_ref().is_some_and(|shared| shared.cut);
                    (found, cut.then(|| SHARED_CUT.to_owned()))
                }
            };
            let analysis = match &reported {
                Some(shared) if is_shared_programme(shared.id()) => shared.analysis()?,
                _ => {
                    let current = scope_id(&store, &multiplan_id, current.as_deref())?;
                    workspace_runtime::multiplan_imports::current_analysis(
                        &store,
                        &multiplan_id,
                        current.as_deref(),
                    )
                    .await?
                }
            };
            let standings = multiplan::standings(&analysis, reported.as_ref())?;
            let text = format!(
                "{}\t{}\n{}{}",
                analysis.snapshot.multiplan.id,
                sanitize(&analysis.snapshot.multiplan.title),
                standing_lines(&analysis, &standings),
                reported.iter().map(reports).collect::<String>()
            );
            let shown = ShownProgramme { analysis, standings, reported };
            Ok(Output::new(MULTIPLAN_SHOW, &shown, text)?.with_warning(warning))
        }
        MultiplanCommand::Next { multiplan_id, limit, current } => {
            let current = scope_id(&store, &multiplan_id, current.as_deref())?;
            let ranked =
                multiplan_actions::next(&store, &multiplan_id, current.as_deref(), limit).await?;
            let text = ranked
                .iter()
                .map(|pr| format!("{}\t{:?}\n", pr.key, pr.bucket))
                .collect::<String>();
            Output::new(MULTIPLAN_NEXT, &ranked, text)
        }
        MultiplanCommand::Approve { multiplan_id, pr_key, revision, content_hash } => {
            let receipt = workspace_runtime::multiplan::approve(
                &store,
                &multiplan_id,
                &pr_key,
                revision,
                &content_hash,
            )?;
            Output::new(
                APPROVE_COMMAND,
                &receipt,
                format!(
                    "{APPROVE_SUCCESS_LABEL} {pr_key} {APPROVE_REVISION_LABEL} {}\n",
                    receipt.multiplan_revision
                ),
            )
        }
        MultiplanCommand::Read { multiplan_id, pr_key, revision, content_hash } => {
            let pr_id = multiplan_questions::resolve_pr_key(&store, &multiplan_id, &pr_key)?;
            let analysis = multiplan_actions::mark_read_now(
                &store,
                &multiplan_id,
                &pr_id,
                revision,
                &content_hash,
            )
            .await?;
            Output::new(
                READ_COMMAND,
                &analysis,
                format!(
                    "{READ_SUCCESS_LABEL} {pr_key} {APPROVE_REVISION_LABEL} {}\n",
                    analysis.snapshot.multiplan.revision
                ),
            )
        }
        MultiplanCommand::Build { multiplan_id, pr_key } => {
            build(store, multiplan_id, pr_key).await
        }
        MultiplanCommand::Delete { multiplan_id } => {
            multiplan::delete_multiplan(&store, &multiplan_id).await?;
            let text = format!("{DELETE_SUCCESS_LABEL} {}\n", sanitize(&multiplan_id));
            Output::new(DELETE_COMMAND, &multiplan_id, text)
        }
        MultiplanCommand::OpenPr { multiplan_id, pr_key, revision, content_hash, write } => {
            let request = MultiplanPullRequestRequest {
                multiplan_id,
                pr_key,
                revision,
                content_hash,
                remote_name: write.remote_name,
                base_branch: write.base,
                body: write.body,
                draft: write.draft,
            };
            let (path, prepared) = prepare_multiplan_pull_request(&store, request, |profile| {
                write.token.provider_token(profile)
            })
            .await?;
            let local = Local::open(path.clone(), path.clone(), path, false, false, None)?;
            preview_or_create(
                OPEN_PR_PREVIEW_COMMAND,
                OPEN_PR_COMMAND,
                &local,
                &store,
                prepared,
                PullRequestRequests::default(),
                write.confirm,
            )
            .await
        }
        MultiplanCommand::Goal { multiplan_id, text, revision } => {
            let Some(text) = text else {
                let goal = multiplan_actions::goal_get(&store, &multiplan_id)?;
                let line = goal.as_deref().map_or_else(String::new, |goal| format!("{goal}\n"));
                return Output::new(MULTIPLAN_GOAL, &goal, line);
            };
            let revision = revision.ok_or_else(|| rejected(MultiplanRejection::InvalidState))?;
            let analysis =
                multiplan_actions::goal_set(&store, &multiplan_id, &text, revision, now_ms()?)
                    .await?;
            Output::new(
                MULTIPLAN_GOAL,
                &analysis,
                format!("{}\n", analysis.snapshot.multiplan.revision),
            )
        }
        MultiplanCommand::Window {
            multiplan_id,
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
            let existing = multiplan_actions::window_get(&store, &multiplan_id)?;
            if !changes {
                if revision.is_some() {
                    return Err(rejected(MultiplanRejection::InvalidState).into());
                }
                let text = match &existing {
                    Some(window) => {
                        let open = build_window::window_open_at_ms(window, now_ms()?)?;
                        let queued =
                            multiplan::load_queued_builds(&store, &multiplan_id).await?.len();
                        format!(
                            "{}\t{}\topen={open}\tqueued={queued}\n",
                            window.zone, window.local_start
                        )
                    }
                    None => String::new(),
                };
                return Output::new(MULTIPLAN_WINDOW, &existing, text);
            }
            let revision = revision.ok_or_else(|| rejected(MultiplanRejection::InvalidState))?;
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
                None => MultiplanBuildWindow {
                    multiplan_id: multiplan_id.clone(),
                    zone: zone.ok_or_else(|| rejected(MultiplanRejection::InvalidState))?,
                    local_start: start.ok_or_else(|| rejected(MultiplanRejection::InvalidState))?,
                    local_end: end,
                    days: days.ok_or_else(|| rejected(MultiplanRejection::InvalidState))?,
                    enabled: !disable,
                },
            };
            let analysis =
                multiplan_actions::window_set(&store, &multiplan_id, window, revision, now_ms()?)
                    .await?;
            Output::new(
                MULTIPLAN_WINDOW,
                &analysis,
                format!("{}\n", analysis.snapshot.multiplan.revision),
            )
        }
        MultiplanCommand::Question(command) => run_question(command, &store),
    }
}

fn run_question(
    command: MultiplanQuestionCommand,
    store: &store::SqlStore,
) -> Result<Output, Failure> {
    match command {
        MultiplanQuestionCommand::Questions { multiplan_id, pr_key } => {
            let pr_id = scope_id(store, &multiplan_id, pr_key.as_deref())?;
            let listed =
                multiplan_questions::list_questions(store, &multiplan_id, pr_id.as_deref())?;
            Output::new(QUESTION_LIST, &listed, format!("{} questions\n", listed.questions.len()))
        }
        MultiplanQuestionCommand::Ask {
            multiplan_id,
            pr_key,
            prompt,
            options,
            recommend,
            recommendation_note,
            optional,
            agent,
            revision,
        } => {
            let pr_id = scope_id(store, &multiplan_id, pr_key.as_deref())?;
            let recommended_option_index = recommend
                .map(|number| {
                    number.checked_sub(1).ok_or_else(|| rejected(MultiplanRejection::InvalidOption))
                })
                .transpose()?;
            let request = MultiplanAskRequest {
                multiplan_id,
                pr_id,
                prompt,
                options,
                recommended_option_index,
                recommendation_note,
                required: !optional,
                expected_revision: revision,
            };
            let outcome = if agent {
                multiplan_questions::propose_agent_question(store, request, now_ms()?)?
            } else {
                multiplan_questions::ask_question(store, request, now_ms()?)?
            };
            Output::new(QUESTION_ASK, &outcome, format!("{}\n", outcome.question.id))
        }
        MultiplanQuestionCommand::AgentQuestions { multiplan_id, enable, disable: _, revision } => {
            let listed = multiplan_questions::set_agent_questions_enabled(
                store,
                MultiplanAgentQuestionsRequest {
                    multiplan_id,
                    enabled: enable,
                    expected_revision: revision,
                },
                now_ms()?,
            )?;
            Output::new(
                QUESTION_AGENT_TOGGLE,
                &listed,
                format!("{} questions\n", listed.questions.len()),
            )
        }
        MultiplanQuestionCommand::Answer {
            multiplan_id,
            pr_key,
            question_id,
            option_id,
            note,
            revision,
            question_hash,
        } => {
            let pr_id = Some(multiplan_questions::resolve_pr_key(store, &multiplan_id, &pr_key)?);
            let outcome = multiplan_questions::answer_question(
                store,
                MultiplanAnswerRequest {
                    multiplan_id,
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
        MultiplanQuestionCommand::Reopen {
            multiplan_id,
            pr_key,
            question_id,
            revision,
            question_hash,
        } => {
            let pr_id = Some(multiplan_questions::resolve_pr_key(store, &multiplan_id, &pr_key)?);
            let outcome = multiplan_questions::reopen_question(
                store,
                MultiplanQuestionTransitionRequest {
                    multiplan_id,
                    pr_id,
                    question_id,
                    expected_revision: revision,
                    expected_question_hash: question_hash,
                },
                now_ms()?,
            )?;
            Output::new(QUESTION_REOPEN, &outcome, format!("{}\n", outcome.question.id))
        }
        MultiplanQuestionCommand::Suggestion {
            multiplan_id,
            pr_key,
            question_id,
            accept,
            dismiss,
            revision,
            question_hash,
        } => {
            if accept == dismiss {
                return Err(rejected(MultiplanRejection::InvalidState).into());
            }
            let pr_id = Some(multiplan_questions::resolve_pr_key(store, &multiplan_id, &pr_key)?);
            let outcome = multiplan_questions::resolve_suggestion(
                store,
                MultiplanSuggestionResolutionRequest {
                    transition: MultiplanQuestionTransitionRequest {
                        multiplan_id,
                        pr_id,
                        question_id,
                        expected_revision: revision,
                        expected_question_hash: question_hash,
                    },
                    resolution: if accept {
                        MultiplanSuggestionResolution::Accept
                    } else {
                        MultiplanSuggestionResolution::Dismiss
                    },
                },
                now_ms()?,
            )?;
            Output::new(QUESTION_SUGGESTION, &outcome, format!("{}\n", outcome.question.id))
        }
    }
}
