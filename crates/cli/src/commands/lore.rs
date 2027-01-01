use crate::GlobalArgs;
use crate::commands::Command;
use crate::commands::commit::{self, CommitArgs};
use crate::commands::diff::{self, DiffOptions};
use crate::commands::log::LogArgs;
use crate::commands::show::{ShowArgs, ShowResult, against, header};
use crate::commands::stage::{self, PathsArgs, RestoreArgs, StageArgs};
use crate::commands::status::short_text;
use crate::commands::transport::{FetchArgs, PullChangesArgs, PushArgs, TokenArgs};
use crate::copy;
use crate::data_dir;
use crate::lfs_checkout::LfsPushArgs;
use crate::reply::{
    Failure, OperationResult, Output, expect_mutation, expect_read, expect_variant,
};
use crate::target::{PathDisplay, path_inside};
use crate::views;
use clap::Subcommand;
use gitvane_core::lore_server;
use shared_errors::Error;
use shared_types::{
    CommitRequest, DiffFile, DiffFileSummary, DiffTarget, FetchRequest, GraphPageRequest,
    PullPolicy, PullRequest, PushRefspecRequest,
};
use std::collections::HashMap;
use std::path::PathBuf;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::lore::{LoreRepository, MAX_PAGE_REVISIONS};
use workspace_runtime::lore_write::LoreWorkplace;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::transport::{TransportOperation, TransportResult};

const FETCH_COMMAND: &str = "fetch";
const PULL_COMMAND: &str = "pull";
const PUSH_COMMAND: &str = "push";
const SERVERS_COMMAND: &str = "lore.servers";
const TRUST_COMMAND: &str = "lore.trust";
const UNTRUST_COMMAND: &str = "lore.untrust";
const SIGN_IN_COMMAND: &str = "lore.sign-in";
const SIGN_OUT_COMMAND: &str = "lore.sign-out";
const SERVERS_ABOUT: &str = "List the Lore servers GitVane may connect to";
const TRUST_ABOUT: &str = "Let GitVane connect to this Lore server";
const UNTRUST_ABOUT: &str = "Stop connecting to this Lore server and forget its sign-in";
const SIGN_IN_ABOUT: &str = "Store an access token for a confirmed Lore server in the keychain";
const SIGN_OUT_ABOUT: &str = "Remove the access token of a Lore server from the keychain";
const HOST_HELP: &str = "Host name or address of the Lore server";
const HOST_VALUE: &str = "HOST";
const TOKEN_ORIGIN: &str = "https://lore.invalid";
const TOKEN_REQUIRED: &str = "gv lore sign-in needs --token-env or --token-file";
const EXCHANGE_OPERATION: &str = "exchange_with_lore_server";
const EXCHANGE_SELECTION: &str = "fetch, pull and push take no options in a Lore repository; they exchange the current branch with its server, and gv lore sign-in stores the access token";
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
const READ_OPERATION: &str = "read_lore_working_tree";
const DIFF_SELECTION: &str = "a Lore diff takes only --staged, --stat, --name-only, --name-status, --include-untracked and paths; gv show compares a revision with its parent";
const WHOLE_TREE: &str = ".";
const LOG_SELECTION: &str = "a Lore history takes only -n, --cursor and --oneline";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum LoreCommand {
    #[command(about = SERVERS_ABOUT)]
    Servers,
    #[command(about = TRUST_ABOUT)]
    Trust {
        #[arg(value_name = HOST_VALUE, value_parser = crate::parse_text, help = HOST_HELP)]
        host: String,
    },
    #[command(about = UNTRUST_ABOUT)]
    Untrust {
        #[arg(value_name = HOST_VALUE, value_parser = crate::parse_text, help = HOST_HELP)]
        host: String,
    },
    #[command(about = SIGN_IN_ABOUT)]
    SignIn {
        #[arg(value_name = HOST_VALUE, value_parser = crate::parse_text, help = HOST_HELP)]
        host: String,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = SIGN_OUT_ABOUT)]
    SignOut {
        #[arg(value_name = HOST_VALUE, value_parser = crate::parse_text, help = HOST_HELP)]
        host: String,
    },
}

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
            | Command::Diff { .. }
            | Command::Stage { .. }
            | Command::Unstage { .. }
            | Command::Restore { .. }
            | Command::Commit { .. }
            | Command::Fetch { .. }
            | Command::Pull { .. }
            | Command::Push { .. }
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
        Command::Status { short } => opened.status(*short).await.map(Some),
        Command::Diff { args } => opened.diff(args).await.map(Some),
        Command::Stage { args } => opened.stage(args).await.map(Some),
        Command::Unstage { args, .. } => opened.unstage(args).await.map(Some),
        Command::Restore { args } => opened.restore(args).await.map(Some),
        Command::Commit { args } => opened.commit(args).await.map(Some),
        Command::Fetch { args } => opened.fetch(args).await.map(Some),
        Command::Pull { policy, changes, token } => {
            if policy.is_some() || *changes != PullChangesArgs::default() || token.selected() {
                return Err(refused(EXCHANGE_SELECTION));
            }
            opened.pull().await.map(Some)
        }
        Command::Push { args } => opened.push(args).await.map(Some),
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

    async fn read(&self, operation: ReadOperation) -> Result<ReadResult, Failure> {
        let lore = self.lore.clone();
        let data_dir = workspace_runtime::app_data::app_data_dir()?;
        let read = move || lore.read_working(&operation, &data_dir, &|| Ok(()));
        Ok(run_blocking(READ_OPERATION, read).await?)
    }

    async fn status(&self, short: bool) -> Result<Output, Failure> {
        let result = self.read(ReadOperation::Status {}).await?;
        expect_read!(&result, Status(status), STATUS_COMMAND);
        let paths = PathDisplay::CurrentDirectory {
            root: self.lore.root().to_path_buf(),
            directory: self.directory.clone(),
        };
        let text = match short {
            true => short_text(status, &paths)?,
            false => format!("{}\n{}", copy::LORE_EXPERIMENTAL, views::status(status, &paths)?),
        };
        Output::new(STATUS_COMMAND, &result, text)
    }

    async fn diff(&self, options: &DiffOptions) -> Result<Output, Failure> {
        let DiffOptions { staged, stat, include_untracked, paths, .. } = options;
        if options.commit.is_some() || options.range.is_some() || options.hunks {
            return Err(refused(DIFF_SELECTION));
        }
        let named = options.name_only || options.name_status;
        if *include_untracked && !stat && !named {
            return Err(refused(diff::INCLUDE_UNTRACKED_REQUIRES_LISTING));
        }
        let target = if *staged { DiffTarget::IndexToHead } else { DiffTarget::WorkdirToIndex };
        let tracked_only = !include_untracked && (*stat || named);
        let paths = self.paths(paths)?;
        let whole = paths.is_empty() || paths.iter().any(|path| path == WHOLE_TREE);
        if whole && *stat {
            let read = ReadOperation::DiffStats { target, paths: Vec::new(), tracked_only };
            return stats_output(self.read(read).await?);
        }
        if whole && !named {
            let result = self.read(ReadOperation::Diff { target }).await?;
            expect_read!(result, Diff(files), diff::COMMAND);
            return patch_output(files);
        }
        let listing = ReadOperation::DiffFiles { target: target.clone(), tracked_only };
        expect_read!(self.read(listing).await?, DiffFiles(mut files), diff::COMMAND);
        files.retain(|file| whole || paths.iter().any(|path| diff::path_entry_matches(file, path)));
        if named {
            let text = views::diff_names(&files, options.name_status);
            return Output::new(diff::COMMAND, &ReadResult::DiffFiles(files), text);
        }
        let paths = files.into_iter().map(shown_path).collect::<Result<Vec<_>, _>>()?;
        if *stat {
            if paths.is_empty() {
                return stats_output(ReadResult::DiffStats(Vec::new()));
            }
            return stats_output(
                self.read(ReadOperation::DiffStats { target, paths, tracked_only }).await?,
            );
        }
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let target = target.clone();
            let read = ReadOperation::DiffPath { target, path, ignore_whitespace: false };
            expect_read!(self.read(read).await?, DiffPath(found), diff::COMMAND);
            files.extend(found);
        }
        patch_output(files)
    }

    async fn stage(&self, args: &StageArgs) -> Result<Output, Failure> {
        let StageArgs {
            args: PathsArgs { paths, hunk }, all, update, force, intent_to_add, ..
        } = args;
        if hunk.is_some() || *force || *intent_to_add {
            return Err(refused(STAGE_SELECTION));
        }
        let paths = if *update {
            let status = self.read(ReadOperation::Status {}).await?;
            expect_read!(status, Status(status), stage::STAGE_COMMAND);
            stage::tracked_changes(status)
        } else if *all {
            vec![WHOLE_TREE.to_owned()]
        } else {
            self.paths(paths)?
        };
        if paths.is_empty() {
            let outcome = stage::StageOutcome { paths };
            return Output::new(stage::STAGE_COMMAND, &outcome, views::staged(&outcome.paths));
        }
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

impl Opened {
    async fn exchange(&self, operation: TransportOperation) -> Result<TransportResult, Failure> {
        let lore = self.lore.clone();
        let data_dir = data_dir::app_data_dir()?;
        let exchanged = run_blocking(EXCHANGE_OPERATION, move || {
            let server = lore_server::server_of(&store::open_peer_sql_store(&data_dir)?, &lore)?;
            let workplace = LoreWorkplace { data_dir: &data_dir, stop: &|| false, told: &|_| () };
            lore.transport(&operation, server, &workplace)
        });
        Ok(exchanged.await?)
    }

    async fn fetch(&self, args: &FetchArgs) -> Result<Output, Failure> {
        let FetchArgs { remote_name, prune, no_tags, unshallow, missing, token, .. } = args;
        let is_plain = remote_name.is_none() && missing.is_none() && !token.selected();
        if !is_plain || *prune || *no_tags || *unshallow {
            return Err(refused(EXCHANGE_SELECTION));
        }
        let request = FetchRequest {
            remote_name: String::new(),
            refspecs: Vec::new(),
            prune: false,
            download_tags: false,
        };
        let result = self.exchange(TransportOperation::Fetch { request }).await?;
        expect_variant!(result, TransportResult::Fetch(outcome), FETCH_COMMAND);
        Output::new(FETCH_COMMAND, &outcome, views::fetch(&outcome))
    }

    async fn pull(&self) -> Result<Output, Failure> {
        let request = PullRequest {
            target: None,
            expected_branch: None,
            policy: PullPolicy::FastForwardOnly,
        };
        let result = self.exchange(TransportOperation::Pull { request }).await?;
        expect_variant!(result, TransportResult::Pull(outcome), PULL_COMMAND);
        Output::new(PULL_COMMAND, &outcome, views::pull(&outcome))
    }

    async fn push(&self, args: &PushArgs) -> Result<Output, Failure> {
        let PushArgs {
            remote_name,
            branch,
            set_upstream,
            delete,
            all_remotes,
            expected_remote_oid,
            no_verify,
            lfs,
            token,
        } = args;
        let is_named = remote_name.is_some() || branch.is_some() || expected_remote_oid.is_some();
        let is_git = *set_upstream || *delete || *all_remotes || *no_verify;
        if is_named || is_git || *lfs != LfsPushArgs::default() || token.selected() {
            return Err(refused(EXCHANGE_SELECTION));
        }
        let request = PushRefspecRequest {
            expected_address_digest: None,
            skip_lfs_push: false,
            expected_local_oid: None,
            remote_name: String::new(),
            source_branch: String::new(),
            destination_branch: String::new(),
            expected_remote_oid: None,
            no_verify: false,
            lfs_allowed: Vec::new(),
        };
        let result = self.exchange(TransportOperation::PushRefspec { request }).await?;
        expect_variant!(result, TransportResult::PushRefspec(outcome), PUSH_COMMAND);
        Output::new(PUSH_COMMAND, &outcome, views::push(&outcome))
    }
}

pub fn serve(command: LoreCommand) -> Result<Output, Failure> {
    let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    match command {
        LoreCommand::Servers => {
            let hosts = store::confirmed_lore_hosts(&store)?;
            let text = hosts.iter().map(|host| format!("{host}\n")).collect::<String>();
            Output::new(SERVERS_COMMAND, &hosts, text)
        }
        LoreCommand::Trust { host } => {
            let host = lore_server::confirm_host(&store, &host)?;
            Output::line(TRUST_COMMAND, &host, &host)
        }
        LoreCommand::Untrust { host } => {
            let is_removed = lore_server::forget_host(&store, &host)?;
            Output::line(UNTRUST_COMMAND, &is_removed, &is_removed)
        }
        LoreCommand::SignIn { host, token } => {
            let token = token
                .provider_token_for_origin(TOKEN_ORIGIN)?
                .ok_or_else(|| refused(TOKEN_REQUIRED))?;
            let host = lore_server::sign_in_with(&store, &host, &token)?;
            Output::line(SIGN_IN_COMMAND, &host, &host)
        }
        LoreCommand::SignOut { host } => {
            let host = lore_server::sign_out(&host)?;
            Output::line(SIGN_OUT_COMMAND, &host, &host)
        }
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
    drop_raw_lines(&mut files);
    Ok(files)
}

fn shown_path(file: DiffFileSummary) -> Result<String, Error> {
    file.new_path
        .or(file.old_path)
        .ok_or_else(|| Error::Diff { detail: diff::MISSING_STATS_PATH.to_owned() })
}

fn stats_output(result: ReadResult) -> Result<Output, Failure> {
    expect_read!(&result, DiffStats(stats), diff::COMMAND);
    let text = views::diff_stats(stats);
    Output::new(diff::COMMAND, &result, text)
}

fn patch_output(mut files: Vec<DiffFile>) -> Result<Output, Failure> {
    drop_raw_lines(&mut files);
    let text = views::diff_patch(&files, false);
    Output::new(diff::COMMAND, &ReadResult::Diff(files), text)
}

fn drop_raw_lines(files: &mut [DiffFile]) {
    files
        .iter_mut()
        .flat_map(|file| file.hunks.iter_mut())
        .flat_map(|hunk| hunk.lines.iter_mut())
        .for_each(|line| line.raw_content.clear());
}
