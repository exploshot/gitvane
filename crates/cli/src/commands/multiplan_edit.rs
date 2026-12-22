use std::path::Path;

use clap::{Args, Subcommand};
use serde::de::DeserializeOwned;
use shared_errors::MultiplanRejection;
use shared_types::multiplan::{
    MultiplanDependencyKind, MultiplanEdit, MultiplanPatchOp, MultiplanPrSource, MultiplanSize,
    ProviderPrIdentity,
};
use store::SqlStore;
use workspace_runtime::multiplan::rejected;
use workspace_runtime::multiplan_edit::{edit, registered_repository, undo};
use workspace_runtime::multiplan_imports::{current_analysis, nearby};

use crate::commands::multiplan::{MULTIPLAN_ID_HELP, PR_KEY_HELP};
use crate::parse_text;
use crate::reply::{Failure, Output};

pub(super) const EDIT_ABOUT: &str = "Plan a multiplan: pull requests, order, groups, sizes, steps";
const MULTIPLAN_EDIT: &str = "multiplan.edit";
const REVISION_HELP: &str = "Refuse the edit when the multiplan is not at this revision";
const UNDO_REVISION_HELP: &str = "Revision the edit created; the newest one when omitted";
const TITLE_ABOUT: &str = "Rename the multiplan";
const TITLE_HELP: &str = "New title";
const PLAN_ABOUT: &str = "Plan a pull request in --repo that does not exist yet";
const BRANCH_HELP: &str = "Branch of the planned pull request; made from the title when omitted";
const LINK_ABOUT: &str = "Link a planned pull request to the real one";
const LINK_HELP: &str = "Real pull request, for example owner/repository#12";
const RENAME_ABOUT: &str = "Rename a pull request within the multiplan";
const REMOVE_ABOUT: &str = "Remove a pull request from the multiplan";
const GROUP_ABOUT: &str = "Put a pull request into a group, or out of its group without a name";
const GROUP_HELP: &str = "Group name; an unknown name creates the group";
const GROUP_RENAME_ABOUT: &str = "Rename a group";
const GROUP_NAME_HELP: &str = "Current group name";
const GROUP_NEW_NAME_HELP: &str = "New group name";
const GROUP_REMOVE_ABOUT: &str = "Remove a group; its pull requests stay in the multiplan";
const ORDER_ABOUT: &str = "Make a pull request wait on another one";
const UNORDER_ABOUT: &str = "Remove the order between two pull requests";
const AFTER_HELP: &str = "Key of the pull request that comes first";
const KIND_HELP: &str = "mergefirst, production, relates or stack";
const DEFAULT_KIND: &str = "mergefirst";
const SIZE_ABOUT: &str = "Set the size of a pull request";
const SIZE_HELP: &str = "S, M or L";
const ESTIMATE_ABOUT: &str = "Set the estimate of a pull request, or clear it without minutes";
const ESTIMATE_HELP: &str = "Estimated minutes";
const STEP_ADD_ABOUT: &str = "Add a step to a pull request";
const STEP_RENAME_ABOUT: &str = "Rename a step";
const STEP_DONE_ABOUT: &str = "Mark a step done";
const STEP_MOVE_ABOUT: &str = "Move a step to another position";
const STEP_REMOVE_ABOUT: &str = "Remove a step";
const STEP_HELP: &str = "Step text or identifier";
const STEP_LABEL_HELP: &str = "New step text";
const STEP_OPEN_HELP: &str = "Mark the step open again";
const STEP_POSITION_HELP: &str = "New position, starting at 1";
const UNDO_ABOUT: &str = "Undo an edit while nothing else was planned since";

fn named<T: DeserializeOwned>(raw: &str) -> Result<T, String> {
    serde_json::from_value(serde_json::Value::String(raw.to_owned()))
        .map_err(|error| error.to_string())
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct EditedPlan {
    #[arg(help = MULTIPLAN_ID_HELP)]
    multiplan_id: String,
    #[arg(long, help = REVISION_HELP)]
    revision: Option<i64>,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct EditedPr {
    #[command(flatten)]
    plan: EditedPlan,
    #[arg(help = PR_KEY_HELP)]
    pr: String,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct EditedStep {
    #[command(flatten)]
    target: EditedPr,
    #[arg(help = STEP_HELP)]
    step: String,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum MultiplanEditCommand {
    #[command(about = TITLE_ABOUT)]
    Title {
        #[command(flatten)]
        plan: EditedPlan,
        #[arg(value_parser = parse_text, help = TITLE_HELP)]
        title: String,
    },
    #[command(about = PLAN_ABOUT)]
    Plan {
        #[command(flatten)]
        plan: EditedPlan,
        #[arg(value_parser = parse_text, help = TITLE_HELP)]
        title: String,
        #[arg(long, help = BRANCH_HELP)]
        branch: Option<String>,
    },
    #[command(about = LINK_ABOUT)]
    Link {
        #[command(flatten)]
        target: EditedPr,
        #[arg(help = LINK_HELP)]
        pull_request: String,
    },
    #[command(about = RENAME_ABOUT)]
    Rename {
        #[command(flatten)]
        target: EditedPr,
        #[arg(value_parser = parse_text, help = TITLE_HELP)]
        title: String,
    },
    #[command(about = REMOVE_ABOUT)]
    Remove {
        #[command(flatten)]
        target: EditedPr,
    },
    #[command(about = GROUP_ABOUT)]
    Group {
        #[command(flatten)]
        target: EditedPr,
        #[arg(help = GROUP_HELP)]
        group: Option<String>,
    },
    #[command(about = GROUP_RENAME_ABOUT)]
    RenameGroup {
        #[command(flatten)]
        plan: EditedPlan,
        #[arg(help = GROUP_NAME_HELP)]
        group: String,
        #[arg(value_parser = parse_text, help = GROUP_NEW_NAME_HELP)]
        name: String,
    },
    #[command(about = GROUP_REMOVE_ABOUT)]
    RemoveGroup {
        #[command(flatten)]
        plan: EditedPlan,
        #[arg(help = GROUP_NAME_HELP)]
        group: String,
    },
    #[command(about = ORDER_ABOUT)]
    Order {
        #[command(flatten)]
        target: EditedPr,
        #[arg(long, help = AFTER_HELP)]
        after: String,
        #[arg(
            long,
            value_parser = named::<MultiplanDependencyKind>,
            default_value = DEFAULT_KIND,
            help = KIND_HELP
        )]
        kind: MultiplanDependencyKind,
    },
    #[command(about = UNORDER_ABOUT)]
    Unorder {
        #[command(flatten)]
        target: EditedPr,
        #[arg(long, help = AFTER_HELP)]
        after: String,
    },
    #[command(about = SIZE_ABOUT)]
    Size {
        #[command(flatten)]
        target: EditedPr,
        #[arg(value_parser = named::<MultiplanSize>, help = SIZE_HELP)]
        size: MultiplanSize,
    },
    #[command(about = ESTIMATE_ABOUT)]
    Estimate {
        #[command(flatten)]
        target: EditedPr,
        #[arg(help = ESTIMATE_HELP)]
        minutes: Option<i64>,
    },
    #[command(about = STEP_ADD_ABOUT)]
    AddStep {
        #[command(flatten)]
        target: EditedPr,
        #[arg(value_parser = parse_text, help = STEP_LABEL_HELP)]
        label: String,
    },
    #[command(about = STEP_RENAME_ABOUT)]
    RenameStep {
        #[command(flatten)]
        target: EditedStep,
        #[arg(value_parser = parse_text, help = STEP_LABEL_HELP)]
        label: String,
    },
    #[command(about = STEP_DONE_ABOUT)]
    StepDone {
        #[command(flatten)]
        target: EditedStep,
        #[arg(long, help = STEP_OPEN_HELP)]
        open: bool,
    },
    #[command(about = STEP_MOVE_ABOUT)]
    MoveStep {
        #[command(flatten)]
        target: EditedStep,
        #[arg(help = STEP_POSITION_HELP)]
        position: usize,
    },
    #[command(about = STEP_REMOVE_ABOUT)]
    RemoveStep {
        #[command(flatten)]
        target: EditedStep,
    },
    #[command(about = UNDO_ABOUT)]
    Undo {
        #[arg(help = MULTIPLAN_ID_HELP)]
        multiplan_id: String,
        #[arg(long, help = UNDO_REVISION_HELP)]
        revision: Option<i64>,
    },
}

async fn real_pull_request(
    store: &SqlStore,
    multiplan_id: &str,
    key: &str,
) -> shared_errors::Result<ProviderPrIdentity> {
    nearby(store, multiplan_id)
        .await?
        .into_iter()
        .find_map(|pr| match pr.source {
            MultiplanPrSource::Provider { identity } if pr.key == key => Some(identity),
            _ => None,
        })
        .ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))
}

async fn newest_revision(
    store: &SqlStore,
    multiplan_id: &str,
    revision: Option<i64>,
) -> shared_errors::Result<i64> {
    match revision {
        Some(revision) => Ok(revision),
        None => {
            let analysis = current_analysis(store, multiplan_id, None).await?;
            Ok(analysis.snapshot.multiplan.revision)
        }
    }
}

async fn planned_edit(
    command: MultiplanEditCommand,
    repository: Option<&Path>,
    store: &SqlStore,
) -> shared_errors::Result<(EditedPlan, MultiplanEdit)> {
    Ok(match command {
        MultiplanEditCommand::Title { plan, title } => (plan, MultiplanEdit::SetTitle { title }),
        MultiplanEditCommand::Plan { plan, title, branch } => {
            let path =
                repository.ok_or_else(|| rejected(MultiplanRejection::RepositoryUnavailable))?;
            let repository_id = registered_repository(store, path).await?.as_str().to_owned();
            (plan, MultiplanEdit::PlanPr { title, repository_id, branch })
        }
        MultiplanEditCommand::Link { target: EditedPr { plan, pr }, pull_request } => {
            let identity = real_pull_request(store, &plan.multiplan_id, &pull_request).await?;
            (plan, MultiplanEdit::LinkPr { pr, identity })
        }
        MultiplanEditCommand::Rename { target: EditedPr { plan, pr }, title } => {
            (plan, MultiplanEdit::RenamePr { pr, title })
        }
        MultiplanEditCommand::Remove { target: EditedPr { plan, pr } } => {
            (plan, MultiplanEdit::RemovePr { pr })
        }
        MultiplanEditCommand::Group { target: EditedPr { plan, pr }, group } => {
            (plan, MultiplanEdit::SetGroup { pr, label: group })
        }
        MultiplanEditCommand::RenameGroup { plan, group, name } => {
            (plan, MultiplanEdit::RenameGroup { group, label: name })
        }
        MultiplanEditCommand::RemoveGroup { plan, group } => {
            (plan, MultiplanEdit::RemoveGroup { group })
        }
        MultiplanEditCommand::Order { target: EditedPr { plan, pr }, after, kind } => (
            plan,
            MultiplanEdit::Patch(MultiplanPatchOp::AddDependency {
                from_pr_key: after,
                to_pr_key: pr,
                kind,
            }),
        ),
        MultiplanEditCommand::Unorder { target: EditedPr { plan, pr }, after } => (
            plan,
            MultiplanEdit::Patch(MultiplanPatchOp::RemoveDependency {
                from_pr_key: after,
                to_pr_key: pr,
            }),
        ),
        MultiplanEditCommand::Size { target: EditedPr { plan, pr }, size } => {
            (plan, MultiplanEdit::SetSize { pr, size })
        }
        MultiplanEditCommand::Estimate { target: EditedPr { plan, pr }, minutes } => {
            (plan, MultiplanEdit::SetEstimate { pr, minutes })
        }
        MultiplanEditCommand::AddStep { target: EditedPr { plan, pr }, label } => (
            plan,
            MultiplanEdit::Patch(MultiplanPatchOp::AddStep { pr_key: pr, label, selector: None }),
        ),
        MultiplanEditCommand::RenameStep {
            target: EditedStep { target: EditedPr { plan, pr }, step },
            label,
        } => (plan, MultiplanEdit::RenameStep { pr, step_id: step, label }),
        MultiplanEditCommand::StepDone {
            target: EditedStep { target: EditedPr { plan, pr }, step },
            open,
        } => (plan, MultiplanEdit::SetStepDone { pr, step_id: step, done: !open }),
        MultiplanEditCommand::MoveStep {
            target: EditedStep { target: EditedPr { plan, pr }, step },
            position,
        } => {
            let position =
                position.checked_sub(1).ok_or_else(|| rejected(MultiplanRejection::InvalidEdit))?;
            (plan, MultiplanEdit::MoveStep { pr, step_id: step, position })
        }
        MultiplanEditCommand::RemoveStep {
            target: EditedStep { target: EditedPr { plan, pr }, step },
        } => {
            (plan, MultiplanEdit::Patch(MultiplanPatchOp::RemoveStep { pr_key: pr, step_id: step }))
        }
        MultiplanEditCommand::Undo { .. } => {
            return Err(rejected(MultiplanRejection::InvalidEdit));
        }
    })
}

pub(super) async fn run_edit(
    command: MultiplanEditCommand,
    repository: Option<&Path>,
    store: &SqlStore,
    now_ms: i64,
) -> Result<Output, Failure> {
    let analysis = match command {
        MultiplanEditCommand::Undo { multiplan_id, revision } => {
            let revision = newest_revision(store, &multiplan_id, revision).await?;
            undo(store, &multiplan_id, revision, now_ms).await?
        }
        command => {
            let (plan, change) = planned_edit(command, repository, store).await?;
            let revision = newest_revision(store, &plan.multiplan_id, plan.revision).await?;
            edit(store, &plan.multiplan_id, vec![change], revision, now_ms).await?
        }
    };
    let text = format!("{}\n", analysis.snapshot.multiplan.revision);
    Output::new(MULTIPLAN_EDIT, &analysis, text)
}
