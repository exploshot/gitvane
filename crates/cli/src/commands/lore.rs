use crate::GlobalArgs;
use crate::commands::Command;
use crate::commands::log::LogArgs;
use crate::commands::show::{ShowArgs, ShowResult, against, header};
use crate::copy;
use crate::reply::{Failure, OperationResult, Output, expect_read};
use crate::views;
use shared_errors::Error;
use shared_types::{DiffFile, GraphPageRequest, RepositoryStatus};
use std::collections::HashMap;
use workspace_runtime::lore::LoreRepository;
use workspace_runtime::reads::ReadOperation;

const LOG_COMMAND: &str = "log";
const SHOW_COMMAND: &str = "show";
const STATUS_COMMAND: &str = "status";
const SHOW_FORMAT: &str = "--format is not available for a Lore repository";
const SHOW_THUMBNAIL: &str = "--thumbnail-output is not available for a Lore repository";
const LOG_SELECTION: &str = "a Lore history takes only -n, --cursor and --oneline";

pub fn repository(global: &GlobalArgs) -> Option<LoreRepository> {
    if global.remote.is_some() {
        return None;
    }
    let (start, honor_environment) = match &global.repo {
        Some(path) => (path.clone(), false),
        None => (std::env::current_dir().ok()?, true),
    };
    let error = git_engine::discover_repository_root(&start, honor_environment)
        .map_err(git_engine::explain_missing_repository)
        .err()?;
    LoreRepository::named_by(&error)
}

pub fn run(command: &Command, global: &GlobalArgs) -> Result<Option<Output>, Failure> {
    if !matches!(command, Command::Log { .. } | Command::Show { .. } | Command::Status { .. }) {
        return Ok(None);
    }
    let Some(lore) = repository(global) else { return Ok(None) };
    match command {
        Command::Log {
            args:
                LogArgs {
                    limit,
                    cursor,
                    graph,
                    author: None,
                    since: None,
                    until: None,
                    patch: false,
                    every_parent: false,
                    format: None,
                    follow: None,
                    refs,
                    pickaxe_string: None,
                    pickaxe_regex: None,
                    path: None,
                    paths,
                    ..
                },
        } if refs.is_empty() && paths.is_empty() => {
            let limit = match limit {
                Some(limit) => *limit,
                None => git_engine::GraphPageLimits::default().max_page_nodes,
            };
            let request = GraphPageRequest {
                seed_filter: None,
                pinned_sha: None,
                cursor: cursor.clone(),
                limit,
            };
            log(&lore, request, *graph).map(Some)
        }
        Command::Log { .. } => Err(refused(LOG_SELECTION)),
        Command::Show { args: ShowArgs { format: Some(_), .. } } => Err(refused(SHOW_FORMAT)),
        Command::Show { args: ShowArgs { thumbnail_output: Some(_), .. } } => {
            Err(refused(SHOW_THUMBNAIL))
        }
        Command::Show { args: ShowArgs { revision, no_patch, stat, .. } } => {
            show(&lore, revision, *no_patch, *stat).map(Some)
        }
        Command::Status { .. } => status(&lore).map(Some),
        _ => Ok(None),
    }
}

fn refused(reason: &str) -> Failure {
    Error::Validation { reason: reason.to_owned() }.into()
}

fn log(lore: &LoreRepository, request: GraphPageRequest, graph: bool) -> Result<Output, Failure> {
    let result = lore.read(&ReadOperation::GraphPage { request }, &|| Ok(()))?;
    expect_read!(&result, GraphPage(page), LOG_COMMAND);
    let refs = HashMap::new();
    let text = if graph {
        views::graph(&page.nodes, &page.layout, &refs, &page.opening_rails)?
    } else {
        views::log(page, &refs, page.has_more)
    };
    Output::new(LOG_COMMAND, &result, text)
}

fn show(
    lore: &LoreRepository,
    revision: &str,
    no_patch: bool,
    stat: bool,
) -> Result<Output, Failure> {
    if let Some((revision, path)) = revision.split_once(':') {
        let read =
            ReadOperation::FileAtRevision { path: path.to_owned(), revision: revision.to_owned() };
        let result = lore.read(&read, &|| Ok(()))?;
        expect_read!(&result, FileAtRevision(bytes), SHOW_COMMAND);
        let content = views::sanitize(&String::from_utf8_lossy(bytes));
        return Output::new(SHOW_COMMAND, &result, content);
    }
    let commit = lore.commit(revision, &|| Ok(()))?;
    if stat {
        let target = against(commit.parents.first(), commit.sha.clone());
        let read = ReadOperation::DiffStats { target, paths: Vec::new(), tracked_only: false };
        let result = lore.read(&read, &|| Ok(()))?;
        expect_read!(result, DiffStats(stats), SHOW_COMMAND);
        let text = format!("{}\n\n{}", header(&commit), views::diff_stats(&stats));
        let data = ShowResult { commit, files: Vec::new(), stats, text: None };
        return Output::new(SHOW_COMMAND, &OperationResult { operation: SHOW_COMMAND, data }, text);
    }
    let files = if no_patch { Vec::new() } else { changes(lore, &commit)? };
    let mut text = header(&commit);
    if !no_patch {
        text.push_str("\n\n");
        text.push_str(&views::diff_patch(&files, false));
        for file in &files {
            let path = match (&file.new_path, &file.old_path) {
                (Some(path), _) | (None, Some(path)) => path,
                (None, None) => continue,
            };
            if let Some(reason) = &file.context_unavailable_reason {
                text.push_str(&views::sanitized_line([path, reason]));
            }
        }
    }
    let data = ShowResult { commit, files, stats: Vec::new(), text: None };
    Output::new(SHOW_COMMAND, &OperationResult { operation: SHOW_COMMAND, data }, text)
}

fn changes(
    lore: &LoreRepository,
    commit: &shared_types::CommitNode,
) -> Result<Vec<DiffFile>, Failure> {
    let target = against(commit.parents.first(), commit.sha.clone());
    let result = lore.read(&ReadOperation::Diff { target }, &|| Ok(()))?;
    expect_read!(result, Diff(mut files), SHOW_COMMAND);
    files
        .iter_mut()
        .flat_map(|file| file.hunks.iter_mut())
        .flat_map(|hunk| hunk.lines.iter_mut())
        .for_each(|line| line.raw_content.clear());
    Ok(files)
}

fn status(lore: &LoreRepository) -> Result<Output, Failure> {
    let result = lore.read(&ReadOperation::Status {}, &|| Ok(()))?;
    expect_read!(&result, Status(status), STATUS_COMMAND);
    Output::new(STATUS_COMMAND, &result, status_text(status))
}

fn status_text(status: &RepositoryStatus) -> String {
    let current = match &status.head_sha {
        Some(revision) => copy::lore_current_revision(views::sanitize(revision)),
        None => copy::LORE_NO_REVISION.to_string(),
    };
    format!("{}\n{current}\n{}\n", copy::LORE_READ_ONLY, copy::LORE_UNREAD_CHANGES)
}
