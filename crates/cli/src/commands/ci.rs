use crate::interrupted;
use std::collections::BTreeMap;
use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::ci_runs::{CiRunRead, CiSession, CiWorkflows, open_ci_session};
use gitvane_core::provider_commands::job_log_dto;
use shared_errors::{Error, ErrorClass, Result};
use shared_types::ci_runs::{
    CiAction, CiInput, CiInputKind, CiRunDetail, CiRunFilter, CiRunPage, CiRunState, span_seconds,
};
use workspace_runtime::reads::ReadOperation;

use super::insights::{linked_for_target, provider_repository};
use crate::GlobalArgs;
use crate::data_dir;
use crate::reply::{Failure, Output, expect_read};
use crate::target::Target;
use crate::views::sanitize;

const RUNS_COMMAND: &str = "ci.runs";
const SHOW_COMMAND: &str = "ci.show";
const LOG_COMMAND: &str = "ci.log";
const START_COMMAND: &str = "ci.start";
const CANCEL_COMMAND: &str = "ci.cancel";
const RERUN_COMMAND: &str = "ci.rerun";
const START_CONSENT: &str = "Starting a CI run requires --yes";
const CANCEL_CONSENT: &str = "Cancelling a CI run requires --yes";
const RERUN_CONSENT: &str = "Running CI again requires --yes";
const CONSENT_CODE: &str = "ci_confirmation_required";
const NOT_LINKED: &str = "This repository is not linked to a connected provider account";
const RUN_GONE: &str = "The CI run no longer exists";
const DETACHED: &str = "No branch is checked out; name one with --ref";
const INPUT_SHAPE: &str = "A start input is written as name=value";
const INPUT_REPEATED: &str = "A start input is given twice";
const UNCONDITIONAL: &str = "The provider answered a first request as unchanged";
const STARTED: &str = "CI run requested\n";
const CANCELLED: &str = "Cancel requested\n";
const RERUN: &str = "Rerun requested\n";
const NO_RUNS: &str = "No CI runs\n";
const NO_WORKFLOWS: &str = "Nothing can be started on this branch or tag\n";
const MORE_RUNS: &str = "more runs: --page";
const ABSENT: &str = "-";
const INPUT_SEPARATOR: char = '=';

crate::value_enum! {
    pub enum CiStateArg => CiRunState {
        Queued,
        Running,
        Success,
        Failure,
        Cancelled,
        Skipped,
        Waiting,
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum CiCommand {
    #[command(about = "List CI runs of any branch or tag")]
    Runs {
        #[arg(long, value_parser = crate::parse_text, help = "Branch or tag")]
        branch: Option<String>,
        #[arg(long, help = "Run state")]
        state: Option<CiStateArg>,
        #[arg(long, value_parser = crate::parse_text, help = "Workflow file or pipeline name")]
        workflow: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Full commit id")]
        commit: Option<String>,
        #[arg(long, default_value_t = 1, help = "Result page")]
        page: u32,
    },
    #[command(about = "Show one run with its jobs and their dependencies")]
    Show {
        #[arg(value_parser = crate::parse_text, help = "Run id")]
        run: String,
    },
    #[command(about = "Print the log of a job")]
    Log {
        #[arg(value_parser = crate::parse_text, help = "Job id")]
        job: String,
    },
    #[command(about = "Start a run, or list what can be started when no workflow is named")]
    Start {
        #[arg(value_parser = crate::parse_text, help = "Workflow file")]
        workflow: Option<String>,
        #[arg(long = "ref", value_parser = crate::parse_text, help = "Branch or tag")]
        reference: Option<String>,
        #[arg(long = "input", value_parser = crate::parse_text, help = "Start input as name=value")]
        inputs: Vec<String>,
        #[arg(long, help = START_CONSENT)]
        yes: bool,
    },
    #[command(about = "Cancel a run")]
    Cancel {
        #[arg(value_parser = crate::parse_text, help = "Run id")]
        run: String,
        #[arg(long, help = CANCEL_CONSENT)]
        yes: bool,
    },
    #[command(about = "Run all jobs of a run again, or only the failed ones")]
    Rerun {
        #[arg(value_parser = crate::parse_text, help = "Run id")]
        run: String,
        #[arg(long, help = "Only the failed jobs")]
        failed: bool,
        #[arg(long, help = RERUN_CONSENT)]
        yes: bool,
    },
}

fn refused(reason: &str) -> Failure {
    Error::Validation { reason: reason.to_owned() }.into()
}

fn confirmed(yes: bool, message: &str) -> std::result::Result<(), Failure> {
    if yes {
        return Ok(());
    }
    Err(Failure::Host {
        code: CONSENT_CODE.to_owned(),
        class: ErrorClass::Refused,
        message: message.to_owned(),
    })
}

pub async fn run(command: CiCommand, global: &GlobalArgs) -> std::result::Result<Output, Failure> {
    match &command {
        CiCommand::Start { workflow: Some(_), yes, .. } => confirmed(*yes, START_CONSENT)?,
        CiCommand::Cancel { yes, .. } => confirmed(*yes, CANCEL_CONSENT)?,
        CiCommand::Rerun { yes, .. } => confirmed(*yes, RERUN_CONSENT)?,
        CiCommand::Start { workflow: None, .. }
        | CiCommand::Runs { .. }
        | CiCommand::Show { .. }
        | CiCommand::Log { .. } => {}
    }
    let target = Target::open(global).await?;
    let output = Box::pin(answer(command, &target)).await;
    Failure::settle(output, target.close().await)
}

async fn session(target: &Target) -> std::result::Result<CiSession, Failure> {
    let directory = data_dir::app_data_dir()?;
    let sql = Arc::new(store::open_peer_sql_store(&directory)?);
    let service = crate::commands::pr::provider_service(&sql)?;
    service.restore().await?;
    let Some(linked) = linked_for_target(&sql, &service, target).await? else {
        return Err(refused(NOT_LINKED));
    };
    let repository = provider_repository(&sql, &linked).await?;
    Ok(open_ci_session(&service, &repository).await?)
}

async fn current_reference(
    target: &Target,
    reference: Option<String>,
) -> std::result::Result<String, Failure> {
    if let Some(reference) = reference {
        return Ok(reference);
    }
    let status = target.read(ReadOperation::Status {}).await?;
    expect_read!(status, Status(status), START_COMMAND);
    status
        .head
        .filter(|_| !status.detached && status.head_sha.is_some())
        .ok_or_else(|| refused(DETACHED))
}

fn input_values(inputs: &[String]) -> Result<BTreeMap<String, String>> {
    let mut values = BTreeMap::new();
    for input in inputs {
        let (name, value) = input
            .split_once(INPUT_SEPARATOR)
            .ok_or_else(|| Error::Validation { reason: INPUT_SHAPE.to_owned() })?;
        if values.insert(name.to_owned(), value.to_owned()).is_some() {
            return Err(Error::Validation { reason: INPUT_REPEATED.to_owned() });
        }
    }
    Ok(values)
}

fn text_or_absent(value: Option<&str>) -> String {
    match value {
        Some(value) => sanitize(value),
        None => ABSENT.to_owned(),
    }
}

fn duration_text(seconds: Option<u64>) -> String {
    match seconds {
        Some(seconds) => format!("{seconds}s"),
        None => ABSENT.to_owned(),
    }
}

fn runs_text(page: &CiRunPage, number: u32) -> String {
    if page.runs.is_empty() {
        return NO_RUNS.to_owned();
    }
    let mut text = String::new();
    for run in &page.runs {
        text.push_str(&format!(
            "{}  {}  {}  {}  {}  {}  {}\n",
            sanitize(&run.id),
            run.state.label(),
            sanitize(&run.name),
            text_or_absent(run.ref_name.as_deref()),
            sanitize(&run.head_oid),
            text_or_absent(run.actor.as_deref()),
            duration_text(run.duration_seconds()),
        ));
    }
    if page.next_page.is_some() {
        text.push_str(&format!("{MORE_RUNS} {}\n", number.saturating_add(1)));
    }
    text
}

fn detail_text(detail: &CiRunDetail) -> String {
    let run = &detail.run;
    let mut text = format!(
        "{}  {}  {}  {}\n",
        sanitize(&run.id),
        run.state.label(),
        sanitize(&run.name),
        sanitize(&run.head_oid)
    );
    if let Some(problem) = &detail.problem {
        text.push_str(&format!("  {}\n", sanitize(problem)));
    }
    for job in &detail.jobs {
        text.push_str(&format!(
            "  {}  {}  {}  {}",
            sanitize(&job.id),
            job.state.label(),
            sanitize(&job.name),
            duration_text(span_seconds(job.started_at, job.finished_at)),
        ));
        if let Some(stage) = &job.stage {
            text.push_str(&format!("  stage {}", sanitize(stage)));
        }
        if !job.needs.is_empty() {
            text.push_str(&format!("  needs {}", sanitize(&job.needs.join(", "))));
        }
        text.push('\n');
        for step in &job.steps {
            text.push_str(&format!("      {}  {}\n", step.state.label(), sanitize(&step.name)));
        }
    }
    text
}

fn input_text(input: &CiInput) -> String {
    let kind = match &input.kind {
        CiInputKind::Text => "text".to_owned(),
        CiInputKind::Boolean => "boolean".to_owned(),
        CiInputKind::Number => "number".to_owned(),
        CiInputKind::Array => "array".to_owned(),
        CiInputKind::Choice(choices) => format!("one of {}", sanitize(&choices.join(", "))),
    };
    let required = if input.required { ", required" } else { "" };
    let default = match &input.default {
        Some(default) => format!(", default {}", sanitize(default)),
        None => String::new(),
    };
    format!("  {}: {kind}{required}{default}\n", sanitize(&input.name))
}

fn workflows_text(listed: &CiWorkflows) -> String {
    let mut text = String::new();
    for workflow in &listed.workflows {
        text.push_str(&format!("{}  {}\n", sanitize(&workflow.id), sanitize(&workflow.name)));
        text.extend(workflow.inputs.iter().map(input_text));
    }
    if listed.workflows.is_empty() {
        text.push_str(NO_WORKFLOWS);
    }
    for problem in &listed.problems {
        text.push_str(&format!("{}\n", sanitize(problem)));
    }
    text
}

async fn answer(command: CiCommand, target: &Target) -> std::result::Result<Output, Failure> {
    match command {
        CiCommand::Runs { branch, state, workflow, commit, page } => {
            let filter =
                CiRunFilter { branch, state: state.map(CiRunState::from), workflow, commit };
            let fetched = session(target).await?.runs(&filter, page, None).await?;
            let providers::transport::conditional::ConditionalFetch::Fresh { value, .. } = fetched
            else {
                return Err(refused(UNCONDITIONAL));
            };
            let text = runs_text(&value, page);
            Output::new(RUNS_COMMAND, &value, text)
        }
        CiCommand::Show { run } => match session(target).await?.run(&run, None, None).await? {
            CiRunRead::Fresh { snapshot, plan } => {
                let detail = snapshot.detail;
                let mut text = detail_text(&detail);
                if let Some(problem) = plan.problem {
                    text.push_str(&format!("{}\n", sanitize(&problem)));
                }
                Output::new(SHOW_COMMAND, &detail, text)
            }
            CiRunRead::Gone => Err(refused(RUN_GONE)),
            CiRunRead::Unchanged => Err(refused(UNCONDITIONAL)),
        },
        CiCommand::Log { job } => {
            let log = job_log_dto(session(target).await?.job_log(&job, None).await?);
            let mut text = String::new();
            for line in &log.lines {
                text.push_str(&sanitize(&line.text));
                text.push('\n');
            }
            Output::new(LOG_COMMAND, &log, text)
        }
        CiCommand::Start { workflow, reference, inputs, .. } => {
            let reference = current_reference(target, reference).await?;
            let values = input_values(&inputs)?;
            let session = session(target).await?;
            match workflow {
                Some(workflow) => {
                    interrupted::reaching(interrupted::PROVIDER);
                    session.start(&workflow, &reference, None, &values).await?;
                    Output::new(START_COMMAND, &reference, STARTED.to_owned())
                }
                None => {
                    let listed = session.workflows(&reference).await?;
                    let text = workflows_text(&listed);
                    Output::new(START_COMMAND, &listed, text)
                }
            }
        }
        CiCommand::Cancel { run, .. } => {
            interrupted::reaching(interrupted::PROVIDER);
            session(target).await?.act(CiAction::Cancel, &run).await?;
            Output::new(CANCEL_COMMAND, &run, CANCELLED.to_owned())
        }
        CiCommand::Rerun { run, failed, .. } => {
            let action = if failed { CiAction::RerunFailed } else { CiAction::RerunAll };
            interrupted::reaching(interrupted::PROVIDER);
            session(target).await?.act(action, &run).await?;
            Output::new(RERUN_COMMAND, &run, RERUN.to_owned())
        }
    }
}
