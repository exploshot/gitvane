use std::path::Path;

use clap::{Subcommand, ValueEnum};
use gitvane_core::agent_run_choice_copy::{AGENT_RUN_CHOICE_NOT_SET_TEXT, agent_run_choice_key};
use gitvane_core::automatic_reviews::{open_review_records, review_day};
use serde::Serialize;
use shared_errors::Error;
use shared_types::account_registry::{AccountId, AccountToolKind};
use shared_types::agent_tooling::ModelField;
use shared_types::automatic_review::{
    AutomaticReviewSettings, AutomaticReviewState, ReviewSkip, ReviewStrictness,
};
use store::SqlStore;
use workspace_runtime::agent_runs::show_repository_choice;
use workspace_runtime::automatic_review::{
    default_review_settings, repository_review_settings, reviews_started_today,
    set_default_review_settings, set_repository_review_settings,
};

use crate::GlobalArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;

const STATUS_COMMAND: &str = "review.auto.status";
const ON_COMMAND: &str = "review.auto.on";
const OFF_COMMAND: &str = "review.auto.off";
const STATUS_ABOUT: &str = "Show the automatic review settings and what was not reviewed";
const ON_ABOUT: &str = "Switch automatic reviews on; without --mine for requested reviews";
const OFF_ABOUT: &str = "Switch automatic reviews off";
const MINE_HELP: &str = "Check your own pull requests";
const REQUESTED_HELP: &str = "Prepare the reviews that are requested from you";
const STRICTNESS_HELP: &str = "Which findings are kept";
const LIMIT_HELP: &str = "Reviews per repository and day";
const ACCOUNT_HELP: &str = "Model account that runs the reviews";
const MODEL_HELP: &str = "Model that runs the reviews";
const DEFAULT_HELP: &str = "Change the default for repositories without own settings";
const REMOTE_UNSUPPORTED: &str =
    "automatic reviews are local-only; set them with gv on this computer";
const ACCOUNT_NEEDS_PERSON: &str =
    "Antigravity needs you to start the run; automatic reviews cannot use this account";
const APP_NOTE: &str = "The GitVane app starts the reviews; gv only changes the settings.";
const COST_NOTE: &str = "Reviews use your own model account, up to two agent runs per review, \
     and the code of the pull request is sent to that model service. These settings apply to \
     this computer only.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Strictness {
    Bugs,
    Design,
    Style,
}

impl From<Strictness> for ReviewStrictness {
    fn from(value: Strictness) -> Self {
        match value {
            Strictness::Bugs => Self::LikelyBugs,
            Strictness::Design => Self::Design,
            Strictness::Style => Self::Style,
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AutoCommand {
    #[command(about = STATUS_ABOUT)]
    Status,
    #[command(about = ON_ABOUT)]
    On {
        #[arg(long, help = MINE_HELP)]
        mine: bool,
        #[arg(long, help = REQUESTED_HELP)]
        requested: bool,
        #[arg(long, value_enum, help = STRICTNESS_HELP)]
        strictness: Option<Strictness>,
        #[arg(long, help = LIMIT_HELP)]
        limit: Option<u16>,
        #[arg(long, help = ACCOUNT_HELP, value_parser = crate::parse_text)]
        account: Option<String>,
        #[arg(long, help = MODEL_HELP, value_parser = crate::parse_text)]
        model: Option<String>,
        #[arg(long, help = DEFAULT_HELP)]
        default: bool,
    },
    #[command(about = OFF_ABOUT)]
    Off {
        #[arg(long, help = DEFAULT_HELP)]
        default: bool,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NotReviewed {
    number: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<ReviewSkip>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    own_settings: bool,
    settings: AutomaticReviewSettings,
    started_today: u16,
    agent_choice: &'static str,
    not_reviewed: Vec<NotReviewed>,
    note: &'static str,
}

pub async fn run(command: AutoCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    if global.remote.is_some() || global.daemon.is_some() {
        return Err(Error::Validation { reason: REMOTE_UNSUPPORTED.to_owned() }.into());
    }
    let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    if matches!(command, AutoCommand::On { default: true, .. } | AutoCommand::Off { default: true })
    {
        return change(command, &store, None);
    }
    let target = Target::open(global).await?;
    let result = in_repository(command, &store, &target).await;
    let closed = target.close().await;
    Failure::settle(result, closed)
}

async fn in_repository(
    command: AutoCommand,
    store: &SqlStore,
    target: &Target,
) -> Result<Output, Failure> {
    let admission = target.local()?.admission()?;
    match command {
        AutoCommand::Status => status(store, admission.common()).await,
        other => change(other, store, Some(admission.common())),
    }
}

fn change(
    command: AutoCommand,
    store: &SqlStore,
    common: Option<&Path>,
) -> Result<Output, Failure> {
    let own = match common {
        Some(common) => repository_review_settings(store, common)?,
        None => None,
    };
    let mut settings = match own {
        Some(settings) => settings,
        None => default_review_settings(store)?,
    };
    let (name, note) = match command {
        AutoCommand::On { mine, requested, strictness, limit, account, model, .. } => {
            settings.check_own |= mine;
            settings.prepare_requested |= requested || !mine;
            if let Some(strictness) = strictness {
                settings.strictness = strictness.into();
            }
            if let Some(limit) = limit {
                settings.daily_limit = limit;
            }
            if let Some(account) = account {
                let account = AccountId::try_from(account)
                    .map_err(|reason| Error::AccountRegistry { reason })?;
                refuse_person_only(store, &account)?;
                settings.account = Some(account);
            }
            if let Some(model) = model {
                settings.model = Some(ModelField::new(model)?);
            }
            (ON_COMMAND, Some(COST_NOTE))
        }
        AutoCommand::Off { .. } => {
            settings.check_own = false;
            settings.prepare_requested = false;
            (OFF_COMMAND, None)
        }
        AutoCommand::Status => (STATUS_COMMAND, None),
    };
    settings.validate()?;
    match common {
        Some(common) => set_repository_review_settings(store, common, Some(settings.clone()))?,
        None => set_default_review_settings(store, &settings)?,
    }
    let mut lines = settings_lines(&settings);
    lines.extend(note.map(str::to_owned));
    lines.push(APP_NOTE.to_owned());
    Output::new(name, &settings, lines.join("\n"))
}

fn refuse_person_only(store: &SqlStore, id: &AccountId) -> Result<(), Error> {
    let registry = store.load_configured_account_registry()?;
    let person_only = registry
        .accounts()
        .iter()
        .any(|account| &account.id == id && account.tool == AccountToolKind::Antigravity);
    if person_only {
        return Err(Error::Validation { reason: ACCOUNT_NEEDS_PERSON.to_owned() });
    }
    Ok(())
}

fn switch(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn settings_lines(settings: &AutomaticReviewSettings) -> Vec<String> {
    let strictness = match settings.strictness {
        ReviewStrictness::LikelyBugs => "bugs",
        ReviewStrictness::Design => "design",
        ReviewStrictness::Style => "style",
    };
    let mut lines = vec![
        format!("requested\t{}", switch(settings.prepare_requested)),
        format!("mine\t{}", switch(settings.check_own)),
        format!("strictness\t{strictness}"),
        format!("limit\t{}", settings.daily_limit),
    ];
    lines.extend(settings.account.as_ref().map(|account| format!("account\t{account}")));
    lines.extend(
        settings.model.as_ref().map(|model| format!("model\t{}", views::sanitize(model.as_str()))),
    );
    lines
}

async fn status(store: &SqlStore, common: &Path) -> Result<Output, Failure> {
    let own = repository_review_settings(store, common)?;
    let own_settings = own.is_some();
    let settings = match own {
        Some(settings) => settings,
        None => default_review_settings(store)?,
    };
    let agent_choice = match show_repository_choice(store, common)? {
        Some(choice) => agent_run_choice_key(choice),
        None => AGENT_RUN_CHOICE_NOT_SET_TEXT,
    };
    let not_reviewed = open_review_records(store, common)
        .await?
        .into_iter()
        .filter_map(|review| {
            let (skipped, failed) = match review.state {
                AutomaticReviewState::Skipped(skip) => (Some(skip), None),
                AutomaticReviewState::Failed { code } => (None, Some(code)),
                AutomaticReviewState::Running { .. } | AutomaticReviewState::Ready => return None,
            };
            Some(NotReviewed { number: review.number, skipped, failed })
        })
        .collect::<Vec<_>>();
    let report = Status {
        own_settings,
        started_today: reviews_started_today(store, common, &review_day())?,
        agent_choice,
        not_reviewed,
        note: APP_NOTE,
        settings,
    };
    let mut lines = settings_lines(&report.settings);
    lines.push(format!("settings\t{}", if report.own_settings { "own" } else { "default" }));
    lines.push(format!("started today\t{}", report.started_today));
    lines.push(format!("agents\t{}", report.agent_choice));
    for entry in &report.not_reviewed {
        let reason = match (&entry.skipped, &entry.failed) {
            (Some(skip), _) => format!("skipped {skip:?}"),
            (None, Some(code)) => format!("failed {}", views::sanitize(code)),
            (None, None) => continue,
        };
        lines.push(format!("#{}\t{reason}", entry.number));
    }
    lines.push(APP_NOTE.to_owned());
    Output::new(STATUS_COMMAND, &report, lines.join("\n"))
}
