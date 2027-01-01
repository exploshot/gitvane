use crate::commands::diff::{all_files, stat_entries};
use crate::commands::pretty::{self, Pretty};
use crate::commands::revision::resolve_revision;
use crate::commands::uasset;
use crate::reply::{Failure, OperationResult, Output, expect_read};
use crate::target::Target;
use crate::views;
use clap::Args;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{
    CommitMark, CommitNode, DiffFile, DiffFileStats, DiffTarget, GraphPageRequest, GraphSeedFilter,
};
use std::path::{Component, Path, PathBuf};
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "show";
const THUMBNAIL_HELP: &str = "Write the thumbnail of the Unreal asset at REV:PATH to this new file";
const NOT_A_UASSET: &str = "--thumbnail-output needs REV:PATH of an Unreal asset";
const COMMIT_PREFIX: &str = "commit ";
const BINARY_FILE: &str = "binary file cannot be displayed";
const STAT_REQUIRES_REVISION: &str = "--stat cannot be combined with REV:PATH";
const FORMAT_REQUIRES_REVISION: &str = "--format cannot be combined with REV:PATH";
const TEMPLATE_ONLY: &str = "--date needs a format template";
const INVALID_TREE_PATH: &str = "revision path must be relative and contain no '..' or NUL";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ShowArgs {
    #[arg(help = "Revision to show", value_parser = crate::parse_text)]
    pub revision: String,
    #[arg(
        short = 's',
        long,
        help = "Show commit metadata without the patch",
        conflicts_with = "stat"
    )]
    pub no_patch: bool,
    #[arg(long, help = "Show per-file change counts instead of the patch")]
    pub stat: bool,
    #[arg(
        long,
        alias = "pretty",
        value_name = "FORMAT",
        help = pretty::FORMAT_HELP,
        value_parser = pretty::parse
    )]
    pub format: Option<Pretty>,
    #[arg(long, value_name = "STYLE", help = pretty::DATE_HELP, requires = "format", value_parser = crate::parse_text)]
    pub date: Option<String>,
    #[arg(long, value_name = "FILE", help = THUMBNAIL_HELP)]
    pub thumbnail_output: Option<PathBuf>,
}

#[derive(Serialize)]
pub(crate) struct ShowResult {
    pub(crate) commit: CommitNode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) mark: Option<CommitMark>,
    pub(crate) files: Vec<DiffFile>,
    pub(crate) stats: Vec<DiffFileStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) text: Option<String>,
}

pub async fn run(target: &Target, args: ShowArgs) -> Result<Output, Failure> {
    let ShowArgs { revision, no_patch, stat, format, date, thumbnail_output } = args;
    let revision = revision.as_str();
    if let Some((revision, path)) = revision.split_once(':') {
        if stat {
            return Err(Error::Validation { reason: STAT_REQUIRES_REVISION.to_owned() }.into());
        }
        if format.is_some() {
            return Err(Error::Validation { reason: FORMAT_REQUIRES_REVISION.to_owned() }.into());
        }
        return file_at_revision(target, revision, path, thumbnail_output.as_deref()).await;
    }
    if thumbnail_output.is_some() {
        return Err(Error::Validation { reason: NOT_A_UASSET.to_owned() }.into());
    }
    let sha = resolve_revision(target, COMMAND, revision).await?;
    let request = GraphPageRequest {
        seed_filter: Some(GraphSeedFilter { hidden_refs: Vec::new(), solo_ref: Some(sha.clone()) }),
        pinned_sha: None,
        cursor: None,
        limit: 1,
    };
    let page = target.read(ReadOperation::GraphPage { request }).await?;
    expect_read!(page, GraphPage(mut page), COMMAND);
    let mark = page.marks.remove(&sha);
    let commit = page
        .nodes
        .into_iter()
        .next()
        .ok_or_else(|| Error::RevisionNotFound { revision: revision.to_owned() })?;
    let template = match format {
        Some(Pretty::Template { template, separated }) => Some((template, separated)),
        Some(Pretty::Medium) | None if date.is_some() => {
            return Err(Error::Validation { reason: TEMPLATE_ONLY.to_owned() }.into());
        }
        Some(Pretty::Medium) | None => None,
    };
    let custom = match &template {
        Some((template, separated)) => {
            let shas = std::slice::from_ref(&sha);
            let entries = pretty::render(target, COMMAND, shas, template, date.as_deref()).await?;
            let text = pretty::joined(&entries, *separated);
            Some((text, template.is_empty()))
        }
        None => None,
    };
    let diff_target = against(commit.parents.first(), sha);
    let mut files = Vec::new();
    let mut stats = Vec::new();
    let body = if no_patch {
        None
    } else if stat {
        stats = stat_entries(target, COMMAND, diff_target, Vec::new(), false).await?;
        Some(views::diff_stats(&stats))
    } else {
        let (patched, patch) = commit_patch(target, COMMAND, diff_target).await?;
        files = patched;
        Some(patch)
    };
    let header = match &mark {
        Some(mark) => {
            let labels = views::mark_labels(mark).join(", ");
            format!("{}\n{}", header(&commit), views::sanitize(&labels))
        }
        None => header(&commit),
    };
    let text = match (&custom, body) {
        (None, None) => header,
        (None, Some(body)) => format!("{header}\n\n{body}"),
        (Some((custom, _)), None) => custom.clone(),
        (Some((_, true)), Some(body)) => body,
        (Some((custom, false)), Some(body)) => {
            format!("{}\n\n{body}", custom.trim_end_matches('\n'))
        }
    };
    let formatted = custom.map(|(custom, _)| custom);
    let exact = formatted.is_some();
    let output = Output::new(
        COMMAND,
        &OperationResult {
            operation: COMMAND,
            data: ShowResult { commit, mark, files, stats, text: formatted },
        },
        text,
    )?;
    Ok(if exact { pretty::exact(output) } else { output })
}

pub(crate) fn against(parent: Option<&String>, sha: String) -> DiffTarget {
    match parent {
        Some(parent) => DiffTarget::TreeToTree { old_sha: parent.clone(), new_sha: sha },
        None => DiffTarget::EmptyTreeToTree { new_sha: sha },
    }
}

pub(crate) async fn commit_patch(
    target: &Target,
    command: &'static str,
    diff_target: DiffTarget,
) -> Result<(Vec<DiffFile>, String), Failure> {
    let mut files = all_files(target, command, diff_target).await?;
    let patch = views::diff_patch(&files, false);
    files
        .iter_mut()
        .flat_map(|file| file.hunks.iter_mut())
        .flat_map(|hunk| hunk.lines.iter_mut())
        .for_each(|line| line.raw_content.clear());
    Ok((files, patch))
}

pub(crate) fn header(commit: &CommitNode) -> String {
    format!("{COMMIT_PREFIX}{}\n{}", views::sanitize(&commit.sha), views::sanitize(&commit.summary))
}

#[derive(Serialize)]
struct ShowFileAtRevisionData {
    revision: String,
    path: String,
    content: String,
}

#[derive(Serialize)]
struct ShowUassetData {
    revision: String,
    path: String,
    uasset: uasset::Side,
}

async fn file_at_revision(
    target: &Target,
    revision: &str,
    path: &str,
    thumbnail_output: Option<&Path>,
) -> Result<Output, Failure> {
    let candidate = Path::new(path);
    if candidate.is_absolute()
        || path.contains('\0')
        || candidate.components().any(|component| matches!(component, Component::ParentDir))
    {
        return Err(Error::Validation { reason: INVALID_TREE_PATH.to_owned() }.into());
    }
    let sha = resolve_revision(target, COMMAND, revision).await?;
    if let Some((side, thumbnail)) = uasset::at_revision(target, &sha, path).await? {
        if let Some(output) = thumbnail_output {
            uasset::write_thumbnail(output, thumbnail.as_ref())?;
        }
        let text = uasset::metadata_text(&side);
        let data = ShowUassetData { revision: sha, path: path.to_owned(), uasset: side };
        return Output::new(COMMAND, &OperationResult { operation: COMMAND, data }, text);
    }
    if thumbnail_output.is_some() {
        return Err(Error::Validation { reason: NOT_A_UASSET.to_owned() }.into());
    }
    let path = path.to_owned();
    let result = target
        .read(ReadOperation::FileAtRevision { path: path.clone(), revision: sha.clone() })
        .await?;
    expect_read!(result, FileAtRevision(bytes), COMMAND);
    let content = String::from_utf8(bytes)
        .map_err(|_| Error::FileInspectionRefused { path: path.clone(), reason: BINARY_FILE })?;
    Output::new(
        COMMAND,
        &OperationResult {
            operation: COMMAND,
            data: ShowFileAtRevisionData { revision: sha, path, content: content.clone() },
        },
        content,
    )
}
