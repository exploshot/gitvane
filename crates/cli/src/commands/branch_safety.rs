use super::git::loss_text;
use super::revision::resolve_revision;
use super::transport::{TokenArgs, delete_remote_branch};
use crate::reply::{EXIT_GIT_NOT_ANCESTOR, EXIT_SUCCESS, Failure, Output, expect_read};
use crate::target::Target;
use crate::views;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{DestructiveOperation, RefKind};
use workspace_runtime::reads::ReadOperation;

const MERGED_COMMAND: &str = "branch.merged";
const DELETE_COMMAND: &str = "branch.delete";
const DEFAULT_INTO: &str = "HEAD";
const UNMERGED: &str = "remote branch is not merged into the target; use --force to delete";
const MERGED: &str = "merged";
const NOT_MERGED: &str = "not merged";
const TRACKING_PREFIX: &str = "refs/remotes/";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MergedRow {
    branch_name: String,
    merged: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeleteRow {
    branch_name: String,
    outcome: Option<serde_json::Value>,
    warning: Option<String>,
    error: Option<DeleteError>,
}

#[derive(Serialize)]
struct DeleteError {
    code: String,
    message: String,
}

async fn contains(
    target: &Target,
    ancestor_sha: String,
    descendant_sha: &str,
) -> Result<bool, Failure> {
    let result = target
        .read(ReadOperation::IsAncestor { ancestor_sha, descendant_sha: descendant_sha.to_owned() })
        .await?;
    expect_read!(result, IsAncestor(merged), MERGED_COMMAND);
    Ok(merged)
}

pub(super) async fn merged(
    target: &Target,
    into: String,
    mut branches: Vec<String>,
) -> Result<Output, Failure> {
    let into = resolve_revision(target, MERGED_COMMAND, &into).await?;
    if branches.is_empty() {
        let result = target.read(ReadOperation::BranchRefs {}).await?;
        expect_read!(result, Branches(refs), MERGED_COMMAND);
        branches = refs
            .into_iter()
            .filter(|r| matches!(r.kind, RefKind::LocalBranch))
            .map(|r| r.name)
            .collect();
    }
    let mut rows = Vec::new();
    let mut text = String::new();
    let mut status = EXIT_SUCCESS;
    for branch_name in branches {
        let oid = resolve_revision(target, MERGED_COMMAND, &branch_name).await?;
        let merged = contains(target, oid, &into).await?;
        if !merged {
            status = EXIT_GIT_NOT_ANCESTOR;
        }
        let verdict = if merged { MERGED } else { NOT_MERGED };
        text.push_str(&format!("{}: {verdict}\n", views::sanitize(&branch_name)));
        rows.push(MergedRow { branch_name, merged });
    }
    Ok(Output::new(MERGED_COMMAND, &rows, text)?.with_exit_status(status))
}

pub(super) async fn delete(
    target: &Target,
    remote: String,
    names: Vec<String>,
    into: Option<String>,
    force: bool,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let into = if force {
        None
    } else {
        Some(
            resolve_revision(target, DELETE_COMMAND, into.as_deref().map_or(DEFAULT_INTO, |v| v))
                .await?,
        )
    };
    let mut rows = Vec::new();
    let mut text = String::new();
    let mut status = EXIT_SUCCESS;
    let mut warnings = Vec::new();
    for branch_name in names {
        let operation = DestructiveOperation::DeleteBranches {
            branch_names: vec![branch_name.clone()],
            remote: Some(remote.clone()),
        };
        let loss = loss_text(target, operation).await;
        let result = delete_one(target, &remote, &branch_name, into.as_deref(), token).await;
        let mut row = DeleteRow { branch_name, outcome: None, warning: None, error: None };
        match result {
            Ok(output) => {
                text.push_str(&output.text);
                row.outcome = Some(output.result);
                let warning: Vec<String> =
                    [Some(loss), output.warning].into_iter().flatten().collect();
                let warning = warning.join(" ");
                warnings.push(format!("{}: {warning}", views::sanitize(&row.branch_name)));
                row.warning = Some(warning);
            }
            Err(error) => {
                if status == EXIT_SUCCESS {
                    status = error.exit_code();
                }
                let message = error.message();
                text.push_str(&format!(
                    "{}: {}\n",
                    views::sanitize(&row.branch_name),
                    views::sanitize(&message)
                ));
                row.error = Some(DeleteError { code: error.code().to_owned(), message });
            }
        }
        rows.push(row);
    }
    let warning = (!warnings.is_empty()).then(|| warnings.join("\n"));
    Ok(Output::new(DELETE_COMMAND, &rows, text)?.with_warning(warning).with_exit_status(status))
}

async fn delete_one(
    target: &Target,
    remote: &str,
    branch: &str,
    into: Option<&str>,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let expected = match into {
        Some(into) => {
            let reference = format!("{TRACKING_PREFIX}{remote}/{branch}");
            let oid = resolve_revision(target, DELETE_COMMAND, &reference).await?;
            if !contains(target, oid.clone(), into).await? {
                return Err(Error::BranchMutationRefused {
                    branch_name: branch.to_owned(),
                    detail: UNMERGED.to_owned(),
                }
                .into());
            }
            Some(oid)
        }
        None => None,
    };
    delete_remote_branch(target, remote.to_owned(), branch.to_owned(), expected, token).await
}
