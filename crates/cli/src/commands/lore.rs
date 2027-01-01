use crate::GlobalArgs;
use crate::commands::Command;
use crate::commands::commit::{self, CommitArgs};
use crate::commands::log::LogArgs;
use crate::commands::show::{ShowArgs, ShowResult, against, header};
use crate::commands::stage::{self, PathsArgs, RestoreArgs, StageArgs};
use crate::copy;
use crate::reply::{Failure, OperationResult, Output, expect_mutation, expect_read};
use crate::target::path_inside;
use crate::views;
use shared_errors::Error;
use shared_types::{CommitRequest, DiffFile, GraphPageRequest, RepositoryStatus};
use std::collections::HashMap;
use std::path::PathBuf;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::lore::{LoreRepository, MAX_PAGE_REVISIONS};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::ReadOperation;

const GIT_DIR_ENV: &str = "GIT_DIR";
const LOG_COMMAND: &str = "log";
const SHOW_COMMAND: &str = "show";
const STATUS_COMMAND: &str = "status";
const SHOW_FORMAT: &str = "--format is not available for a Lore repository";
const SHOW_THUMBNAIL: &str = "--thumbnail-output is not available for a Lore repository";
const STAGE_SELECTION: &str = "a Lore repository stages whole files and folders only";
const COMMIT_SELECTION: &str = "a Lore commit takes only --message and --author";
const NO_AUTHOR: &str = "no author is set for this Lore repository; pass --author";
const WRITE_OPERATION: &str = "write_lore_repository";
const WHOLE_TREE: &str = ".";
const LOG_SELECTION: &str = "a Lore history takes only -n, --cursor and --oneline";

pub fn repository(global: &GlobalArgs) -> Option<LoreRepository> {
    opened(global).map(|opened| opened.lore)
}

struct Opened {
    lore: LoreRepository,
    directory: PathBuf,
}

fn opened(global: &GlobalArgs) -> Option<Opened> {
    if global.remote.is_some() {
        return None;
    }
    let start = match &global.repo {
        Some(path) => path.clone(),
        None if std::env::var_os(GIT_DIR_ENV).is_some() => return None,
        None => std::env::current_dir().ok()?,
    };
    let directory = start.canonicalize().ok()?;
    LoreRepository::containing(&directory).map(|lore| Opened { lore, directory })
}

pub async fn run(command: &Command, global: &GlobalArgs) -> Result<Option<Output>, Failure> {
    if !matches!(
        command,
        Command::Log { .. }
            | Command::Show { .. }
            | Command::Status { .. }
            | Command::Stage { .. }
            | Command::Unstage { .. }
            | Command::Restore { .. }
            | Command::Commit { .. }
    ) {
        return Ok(None);
    }
    let Some(opened) = opened(global) else { return Ok(None) };
    let lore = opened.lore.clone();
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
                None => MAX_PAGE_REVISIONS,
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
        Command::Stage { args } => opened.stage(args).await.map(Some),
        Command::Unstage { args, .. } => opened.unstage(args).await.map(Some),
        Command::Restore { args } => opened.restore(args).await.map(Some),
        Command::Commit { args } => opened.commit(args).await.map(Some),
        _ => Ok(None),
    }
}

impl Opened {
    fn paths(&self, paths: &[String]) -> Result<Vec<String>, Failure> {
        paths
            .iter()
            .map(|path| {
                let path = path_inside(self.lore.root(), &self.directory, path)?;
                Ok(if path.is_empty() { WHOLE_TREE.to_owned() } else { path })
            })
            .collect()
    }

    async fn write(&self, operation: MutationOperation) -> Result<MutationResult, Failure> {
        let lore = self.lore.clone();
        let data_dir = workspace_runtime::app_data::app_data_dir()?;
        let written =
            run_blocking(WRITE_OPERATION, move || lore.write(operation, &data_dir, &|| false));
        Ok(written.await?)
    }

    async fn stage(&self, args: &StageArgs) -> Result<Output, Failure> {
        let StageArgs {
            args: PathsArgs { paths, hunk }, all, update, force, intent_to_add, ..
        } = args;
        if hunk.is_some() || *update || *force || *intent_to_add {
            return Err(refused(STAGE_SELECTION));
        }
        let paths = if *all { vec![WHOLE_TREE.to_owned()] } else { self.paths(paths)? };
        let result = self.write(MutationOperation::StagePathspec { paths, force: false }).await?;
        expect_mutation!(result, StagePathspec(outcome), stage::STAGE_COMMAND);
        let text = views::staged(&outcome.paths);
        Output::new(stage::STAGE_COMMAND, &outcome, text)
    }

    async fn unstage(&self, args: &PathsArgs) -> Result<Output, Failure> {
        if args.hunk.is_some() {
            return Err(refused(STAGE_SELECTION));
        }
        let paths = self.paths(&args.paths)?;
        let result = self.write(MutationOperation::UnstagePaths { paths }).await?;
        expect_mutation!(result, UnstagePaths(paths), stage::UNSTAGE_COMMAND);
        let text = views::unstaged(&paths);
        Output::new(stage::UNSTAGE_COMMAND, &stage::StageOutcome { paths }, text)
    }

    async fn restore(&self, args: &RestoreArgs) -> Result<Output, Failure> {
        if !args.yes {
            return Err(refused(stage::RESTORE_CONFIRM_REQUIRED));
        }
        let paths = self.paths(&args.paths)?;
        let operation = MutationOperation::RestorePaths {
            paths: paths.clone(),
            confirm_without_backup: args.confirm_without_backup,
            confirmed_unsaved_paths: Vec::new(),
        };
        let result = self.write(operation).await?;
        expect_mutation!(result, RestorePaths(discard), stage::RESTORE_COMMAND);
        let text = format!("{}{}", views::restored(&paths), views::discard_note(&discard));
        Output::new(stage::RESTORE_COMMAND, &stage::RestoreOutput { paths, discard }, text)
    }

    async fn commit(&self, args: &CommitArgs) -> Result<Output, Failure> {
        let CommitArgs {
            message, lint, amend, author, author_date, committer_date, suggest, ..
        } = args;
        if *lint || *amend || *suggest || author_date.is_some() || committer_date.is_some() {
            return Err(refused(COMMIT_SELECTION));
        }
        let message = message.clone().ok_or_else(|| refused(commit::MESSAGE_REQUIRED))?;
        let author = match author {
            Some(author) => author.clone(),
            None => self
                .lore
                .author(engine_git::GitEnvironmentPolicy::HonourCaller)?
                .ok_or_else(|| refused(NO_AUTHOR))?,
        };
        let request = CommitRequest {
            message,
            author: engine_git::current_author_signature(author.name, author.email)?,
            author_date: None,
            committer_date: None,
            no_verify: args.no_verify,
        };
        let result = self.write(MutationOperation::CreateCommit { request }).await?;
        expect_mutation!(&result, CreateCommit(outcome), commit::COMMAND);
        let text = views::commit(false, outcome);
        Output::new(commit::COMMAND, &result, text)
    }
}

fn refused(reason: &str) -> Failure {
    Error::Validation { reason: reason.to_owned() }.into()
}

fn log(lore: &LoreRepository, request: GraphPageRequest, graph: bool) -> Result<Output, Failure> {
    let result = lore.read(&ReadOperation::GraphPage { request }, &|| Ok(()))?;
    expect_read!(&result, GraphPage(page), LOG_COMMAND);
    let text = if graph {
        views::graph(&page.nodes, &page.layout, &HashMap::new(), &page.opening_rails)?
    } else {
        views::log(page, &HashMap::new(), page.has_more)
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
        let data = ShowResult { commit, mark: None, files: Vec::new(), stats, text: None };
        return Output::new(SHOW_COMMAND, &OperationResult { operation: SHOW_COMMAND, data }, text);
    }
    let files = if no_patch { Vec::new() } else { changes(lore, &commit)? };
    let mut text = header(&commit);
    if !no_patch {
        text.push_str("\n\n");
        text.push_str(&views::diff_patch(&files, false));
    }
    let data = ShowResult { commit, mark: None, files, stats: Vec::new(), text: None };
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
    format!("{}\n{current}\n{}\n", copy::LORE_EXPERIMENTAL, copy::LORE_UNREAD_CHANGES)
}
