pub mod account;
pub mod agent;
pub mod agent_bus;
pub mod agent_conflict;
pub mod agent_tool;
pub mod ai;
pub mod archive;
pub mod bisect;
pub mod branch;
pub mod branch_review;
mod branch_safety;
pub mod bundle;
pub mod cat_file;
pub mod changelog;
pub mod checkout;
pub mod checks;
pub mod cherry_pick;
pub mod ci;
pub mod clone;
pub mod code;
pub mod code_note;
pub mod commit;
pub mod commit_suggest;
pub mod companion;
pub mod config;
pub mod conflicts;
pub mod dependency;
pub mod device;
pub mod diff;
pub mod discard;
pub mod explain;
pub mod feedback;
pub mod flow;
pub mod forge;
pub mod git;
pub mod graph;
pub mod grep;
pub mod history;
pub mod init;
pub mod insights;
pub mod integrate;
pub mod issue;
pub mod job;
pub mod json_payload;
pub mod layer;
pub mod lease;
pub mod lfs;
pub mod log;
pub mod lore;
pub mod ls_files;
pub mod ls_tree;
pub mod merge;
pub mod multiplan;
pub mod multiplan_edit;
mod multiplan_presence;
pub mod pr;
pub mod pr_action;
pub mod pr_create;
pub mod pr_issue;
pub mod pr_snapshot;
pub mod preview;
pub mod rebase;
pub mod refs;
pub mod remote;
pub mod remote_host;
pub mod remote_worker;
pub mod repo;
pub mod reset;
pub mod review;
pub mod review_analysis;
pub mod review_auto;
pub mod review_lifecycle;
pub mod review_local;
pub mod review_mark;
pub mod review_provider;
pub mod review_provider_comment;
pub mod revision;
pub mod schema;
pub mod show;
pub mod space;
pub mod split;
pub mod stack;
pub mod stage;
pub mod stash;
pub mod status;
pub mod storage;
pub mod submodule;
pub mod subtree;
pub mod switch;
pub mod tag;
pub mod team_document;
pub mod transport;
pub mod undo;
pub mod version;
pub mod worktree;

use crate::GlobalArgs;
use crate::lfs_checkout::LfsPushArgs;
use crate::lfs_checkout::{load_remote_files, naming_left_files};
use crate::reply::{Failure, Output};
use crate::target::Target;
use clap::Subcommand;
use shared_types::GraphCursor;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use workspace_runtime::repository_leases::RepositoryLeaseHandoff;

const SCHEMA_ABOUT: &str = "Describe the JSON envelope, exit codes and error codes";
const VERSION_ABOUT: &str = "Show this version and ask for a newer one";
const VERSION_CHECK_HELP: &str = "Read the public release list and report a newer version";
const VERSION_CHANNEL_HELP: &str = "Choose and save the update channel";
const VERSION_AUTOMATIC_HELP: &str = "Switch checking for new versions on or off";
const STATUS_ABOUT: &str = "Show the working tree status";
const STATUS_SHORT_HELP: &str = "Print one XY line per changed path, untracked included";
const STORE_ABOUT: &str = "Inspect, verify, compact, export and import the storage engine";
const SETTINGS_ABOUT: &str = "Inspect and change application settings";
const WORKTREE_ABOUT: &str = "Inspect and manage worktrees";
const SUBMODULE_ABOUT: &str = "Inspect and manage submodules";
const SUBTREE_ABOUT: &str = "Inspect and manage subtrees";
const BRANCH_REVIEW_ABOUT: &str = "Review a branch with team documents, no provider needed";
const TEAM_DOCUMENT_ABOUT: &str = "Create and sync team documents over refs/gitvane";
const CODE_NOTE_ABOUT: &str = "Keep notes on files and lines in a team document";
const LOG_ABOUT: &str = "Show commit history";
const CHANGELOG_ABOUT: &str = "Group conventional commits between two revisions";
const CHANGELOG_RANGE_HELP: &str = "Revision range FROM..TO";
const GRAPH_ABOUT: &str = "Show the commit graph with ASCII lanes";
const HISTORY_ABOUT: &str = "Purge paths and secrets from repository history";
const GRAPH_LIMIT_HELP: &str = "Maximum number of commits in this graph page";
const GRAPH_CURSOR_HELP: &str = "Continue a previous graph page (SNAPSHOT:POSITION)";
const LOG_LIMIT_HELP: &str = "Maximum number of commits in this page; enables cursor paging";
const LOG_CURSOR_HELP: &str = "Continue a previous page (SNAPSHOT:POSITION)";
const LOG_REF_HELP: &str =
    "A revision to start from, '^revision' to hide it, or FROM..TO for a range";
const LOG_GRAPH_HELP: &str = "Show ASCII graph lanes";
const LOG_AUTHOR_HELP: &str = "Select commits whose author matches this Git pattern";
const LOG_SINCE_HELP: &str = "Select commits newer than this Git date";
const LOG_UNTIL_HELP: &str = "Select commits older than this Git date";
const LOG_ONELINE_HELP: &str = "Show abbreviated commit ids and subjects";
const LOG_PATCH_HELP: &str = "Show each commit's patch; merges show none without -m";
const LOG_EVERY_PARENT_HELP: &str = "With -p, show a merge's patch against every parent";
const LOG_FOLLOW_HELP: &str = "Show commits affecting a file across renames";
const LOG_PATH_HELP: &str = "Follow a file, or filter -S and -G search to this file or directory";
const LOG_PATHS_HELP: &str = "Show commits that changed these paths";
const LOG_PICKAXE_STRING_HELP: &str = "Select commits that change the number of STRING occurrences";
const LOG_PICKAXE_REGEX_HELP: &str = "Select commits with added or removed lines matching REGEX";
const BLAME_ABOUT: &str = "Show the commit responsible for each file line";
const BLAME_PATH_HELP: &str = "File path relative to the repository root";
const BLAME_REV_HELP: &str = "Revision to blame instead of the current commit";
const LS_REMOTE_ABOUT: &str = "List the refs a remote advertises";
const LS_REMOTE_REMOTE_HELP: &str = "Remote to query";
const LS_REMOTE_PATTERN_HELP: &str = "Show only refs whose trailing path matches this glob";
const DEFAULT_LS_REMOTE: &str = "origin";
const LS_FILES_ABOUT: &str = "List tracked paths in the index or a revision";
const LS_FILES_REV_HELP: &str = "List the tree of this revision instead of the index";
const LS_FILES_NUL_HELP: &str = "Separate paths with NUL instead of newline";
const LS_FILES_PATHSPEC_HELP: &str = "Only list paths equal to or under these paths";
const CAT_FILE_ABOUT: &str = "Print the type or the contents of a Git object";
const CAT_FILE_TYPE_HELP: &str = "Print the object type";
const CAT_FILE_PRETTY_HELP: &str = "Pretty-print the object";
const CAT_FILE_OBJECT_HELP: &str = "Object ID or revision";
const CAT_FILE_MODE_GROUP: &str = "cat_file_mode";
const LS_TREE_ABOUT: &str = "List the entries of a tree at a revision";
const LS_TREE_REVISION_HELP: &str = "Revision whose tree is listed";
const LS_TREE_PATH_HELP: &str = "Directory inside the tree to list";
const LS_TREE_RECURSIVE_HELP: &str = "Descend into subtrees and list only files";
const LS_TREE_NAME_ONLY_HELP: &str = "Print only the path of each entry";
const ARCHIVE_ABOUT: &str = "Write the tree of a revision as a tar or tar.gz file";
const ARCHIVE_REVISION_HELP: &str = "Revision whose tree is archived";
const ARCHIVE_FORMAT_HELP: &str = "Archive format: tar or tar.gz";
const ARCHIVE_OUTPUT_HELP: &str = "File to write the archive to";
const GREP_ABOUT: &str = "Search tracked file contents for a regular expression";
const GREP_PATTERN_HELP: &str = "Regular expression to search for";
const GREP_REVISION_HELP: &str = "Revision to search instead of the working tree";
const GREP_PATHSPEC_HELP: &str = "Limit the search to these pathspecs";
const CODE_ABOUT: &str = "Search the code index of this repository";
const REV_PARSE_ABOUT: &str = "Print the commit ID a revision resolves to";
const MERGE_BASE_ABOUT: &str = "Test ancestry between two revisions";
const MERGE_BASE_IS_ANCESTOR_HELP: &str =
    "Exit 0 when ANCESTOR is an ancestor of (or equal to) DESCENDANT, 1 when it is not";
const SHOW_ABOUT: &str = "Show a commit and its first-parent diff";
const DIFF_ABOUT: &str = "Show a diff";
const DIFF_LONG_ABOUT: &str = "Show a diff. Positional OLD..NEW or two revisions select a range when unambiguous. A revision that also names a path in the compared sides is ambiguous; use -- to force path interpretation or --range a..b to select revisions explicitly. Paths after -- are always paths.";
const DIFF_STAGED_HELP: &str = "Diff the index against HEAD";
const DIFF_COMMIT_HELP: &str = "Diff the working tree against this commit";
const DIFF_RANGE_HELP: &str = "Diff OLD..NEW commits";
const DIFF_STAT_HELP: &str = "Show line counts for the selected changes or paths";
const DIFF_NAME_ONLY_HELP: &str = "Show only the changed paths";
const DIFF_NAME_STATUS_HELP: &str = "Show the changed paths with an A, M, D, R or C status letter";
const DIFF_INCLUDE_UNTRACKED_HELP: &str = "Include untracked files in names or stats";
const DIFF_PATH_HELP: &str = "Limit the diff to this path relative to the current directory";
const DIFF_HUNKS_HELP: &str = "List addressable hunks and their ids";
const REMOTE_ABOUT: &str = "Inspect configured remotes";
const REMOTE_HOST_ABOUT: &str = "Inspect and operate SSH hosts";
const CLONE_ABOUT: &str = "Clone a repository";
const FORGE_ABOUT: &str = "Browse provider repositories";
const BRANCH_ABOUT: &str = "Inspect and manage branches";
const CHECKOUT_ABOUT: &str = "Check out a branch or revision";
const SWITCH_ABOUT: &str =
    "Switch branches, carrying or stashing local changes that would be overwritten";
const TAG_ABOUT: &str = "Inspect and manage tags";
const BUNDLE_ABOUT: &str = "Create, verify and fetch from bundle files";
const REF_ABOUT: &str = "Create, update and delete arbitrary references";
const STASH_ABOUT: &str = "Inspect and manage stashes";
const DISCARD_ABOUT: &str = "List, restore or delete recoverable discarded changes";
const UNDO_ABOUT: &str =
    "Undo an everyday Git operation; recovery content stays reachable for 30 days";
const REDO_ABOUT: &str = "Redo the last undone operation, or one undo journal entry";
const UNDO_ID_HELP: &str =
    "Undo journal entry id; defaults to the newest eligible step in this worktree";
const UNDO_YES_HELP: &str =
    "Confirm commits on remote-tracking refs from the last fetch; this does not push";
const UNDO_LIST_HELP: &str = "List this worktree's undo journal steps";
const STAGE_ABOUT: &str = "Stage one or more paths";
const UNSTAGE_ABOUT: &str = "Unstage one or more paths";
const RESTORE_ABOUT: &str = "Discard working-tree changes to tracked paths";
const COMMIT_ABOUT: &str = "Create or amend a commit from the staged tree";
const MERGE_ABOUT: &str = "Start, continue or abort a merge";
const RESET_ABOUT: &str = "Reset a branch to a commit, or reset paths in the index";
const REVERT_ABOUT: &str = "Revert a commit onto HEAD";
const CHERRY_PICK_ABOUT: &str = "Cherry-pick commits onto HEAD";
const REBASE_ABOUT: &str = "Plan, run and recover a rebase";
const CONFLICTS_ABOUT: &str = "Inspect and resolve merge conflicts";
const FETCH_ABOUT: &str = "Fetch refs from a remote";
const FETCH_REMOTE_HELP: &str =
    "Remote to fetch from; defaults to the branch upstream remote, else origin";
const PULL_ABOUT: &str = "Pull the current branch's configured upstream";
const PUSH_ABOUT: &str = "Push a local branch or revision; defaults to the current branch upstream, or with --set-upstream publishes the current branch";
const LEASE_ABOUT: &str = "Inspect, hold or break this repository's lease";
const REMOTE_VALUE: &str = "REMOTE";
const OID_VALUE: &str = "OID";
const STACK_ABOUT: &str = "Inspect and manage stacked branches";
const MCP_ABOUT: &str = "Serve commands as MCP tools over stdio";
const MCP_DISPATCH_ERROR: &str = "mcp is a stdio server, not a repository command";
const LOG_STREAM_SELECTION_ERROR: &str = "streaming requires a complete log selection";
const LOG_FOLLOW_OPTIONS_ERROR: &str =
    "file history does not accept graph, page, filter or ref options";
const GRAPH_SUBCOMMAND_OPTIONS_ERROR: &str =
    "graph page options cannot be used with graph subcommands";
const PR_ABOUT: &str = "Inspect and synchronize provider pull requests";
const PREVIEW_ABOUT: &str =
    "Inspect and manage pull request previews, configuration and source mapping";
const REVIEW_ABOUT: &str = "Manage local reviews and provider review drafts";
const ACCOUNT_ABOUT: &str = "Manage provider accounts and OAuth availability";
const AI_ABOUT: &str = "Show AI help status and test the configured service";
const EXPLAIN_ABOUT: &str = "Explain a commit, a commit range or a file's history in plain words";
const EXPLAIN_REVISION_HELP: &str = "Commit to explain, or a FROM..TO range";
const EXPLAIN_PATH_HELP: &str = "Explain only the change to this path";
const AGENT_ABOUT: &str = "Inspect agent runs, messaging, tooling, conflicts and worktree leases";
const ISSUE_ABOUT: &str = "Inspect provider and issue tracker issues";
const FEEDBACK_ABOUT: &str = "Inspect feedback kinds and submit feedback";
const GIT_ABOUT: &str = "Edit files, patches, rebases and conflicts";
const AGENT_BUS_LOCAL_ONLY: &str = "agent bus commands require a local session";
const AGENT_LAUNCH_PROFILE_LOCAL_ONLY: &str = "local-task launch profile requires a local session";
const MCP_CONFLICT_AUTHORIZATION_HELP: &str =
    "Advertise conflict dispatch and accept tools to this MCP session";
const MCP_PATH_INSPECTION_HELP: &str = "Allow this MCP session to inspect host filesystem paths";
const MCP_RETENTION_AUTHORIZATION_HELP: &str =
    "Allow model pool history retention changes for this MCP session";
const REPO_ABOUT: &str = "Inspect repository state and operational settings";
const DEVICE_ABOUT: &str = "Show device identity and manage trusted devices";
const COMPANION_ABOUT: &str = "Pair companions and manage what each paired companion may do";
const SPACE_ABOUT: &str = "Share reviews through end-to-end encrypted spaces";
const JOB_ABOUT: &str = "Issue and control repository jobs";
const LAYER_ABOUT: &str = "Inspect, fetch, build and manage guest layers";
const DEPENDENCY_ABOUT: &str = "Inspect dependencies and the advisory corpus";
const LFS_ABOUT: &str = "Download Git LFS files";
const CHECKS_ABOUT: &str = "Configure repository local checks";
const CONFIG_ABOUT: &str = "Read and change values in the repository's config file";
const CI_ABOUT: &str = "List, inspect, start, cancel and rerun CI runs";
const FLOW_ABOUT: &str = "Manage orchestration flow definitions";
const MULTIPLAN_ABOUT: &str = "Manage multiplan questions, decisions and PR approvals";
const INSIGHTS_ABOUT: &str = "Inspect repository insights";
const INIT_ABOUT: &str = "Create a local repository";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum Command {
    #[command(about = VERSION_ABOUT)]
    Version {
        #[arg(long, help = VERSION_CHECK_HELP)]
        check: bool,
        #[arg(long, value_enum, help = VERSION_CHANNEL_HELP)]
        channel: Option<version::ChannelChoice>,
        #[arg(long, value_enum, help = VERSION_AUTOMATIC_HELP)]
        automatic: Option<version::CheckSwitch>,
    },
    #[command(about = "Find the commit that introduced a regression")]
    Bisect {
        #[command(subcommand)]
        command: bisect::BisectCommand,
    },
    #[command(about = INIT_ABOUT)]
    Init {
        #[command(flatten)]
        args: init::InitArgs,
    },
    #[command(about = LAYER_ABOUT)]
    Layer {
        #[command(subcommand)]
        command: layer::LayerCommand,
    },
    #[command(about = SETTINGS_ABOUT)]
    Settings {
        #[command(subcommand)]
        command: repo::SettingsCommand,
    },
    #[command(about = CI_ABOUT)]
    Ci {
        #[command(subcommand)]
        command: ci::CiCommand,
    },
    #[command(about = CHECKS_ABOUT)]
    Checks {
        #[command(subcommand)]
        command: checks::ChecksCommand,
    },
    #[command(about = FLOW_ABOUT)]
    Flow {
        #[command(subcommand)]
        command: flow::FlowCommand,
    },
    #[command(about = DEVICE_ABOUT)]
    Device {
        #[command(subcommand)]
        command: device::DeviceCommand,
    },
    #[command(about = COMPANION_ABOUT)]
    Companion {
        #[command(subcommand)]
        command: companion::CompanionCommand,
    },
    #[command(about = SPACE_ABOUT)]
    Space {
        #[command(subcommand)]
        command: space::SpaceCommand,
    },
    #[command(about = MULTIPLAN_ABOUT)]
    Multiplan {
        #[command(subcommand)]
        command: multiplan::MultiplanCommand,
    },
    #[command(about = ACCOUNT_ABOUT)]
    Account {
        #[command(subcommand)]
        command: account::AccountCommand,
    },
    #[command(about = AI_ABOUT)]
    Ai {
        #[command(subcommand)]
        command: ai::AiCommand,
    },
    #[command(about = DEPENDENCY_ABOUT)]
    Dependency {
        #[command(subcommand)]
        command: dependency::DependencyCommand,
    },
    #[command(about = LFS_ABOUT)]
    Lfs {
        #[command(subcommand)]
        command: lfs::LfsCommand,
    },
    #[command(about = AGENT_ABOUT, alias = "agents")]
    Agent {
        #[command(subcommand)]
        command: agent::AgentCommand,
    },
    #[command(about = ISSUE_ABOUT)]
    Issue {
        #[command(subcommand)]
        command: issue::IssueCommand,
    },
    #[command(about = STORE_ABOUT)]
    Store {
        #[command(subcommand)]
        command: storage::StoreCommand,
    },
    #[command(about = FEEDBACK_ABOUT)]
    Feedback {
        #[command(subcommand)]
        command: feedback::FeedbackCommand,
    },
    #[command(about = MCP_ABOUT)]
    Mcp {
        #[arg(long, help = MCP_CONFLICT_AUTHORIZATION_HELP)]
        authorize_conflict_operations: bool,
        #[arg(long, help = MCP_RETENTION_AUTHORIZATION_HELP)]
        authorize_retention_set: bool,
        #[arg(long, help = MCP_PATH_INSPECTION_HELP)]
        allow_path_inspection: bool,
    },
    #[command(about = JOB_ABOUT)]
    Job {
        #[command(subcommand)]
        command: job::JobCommand,
    },
    #[command(about = REPO_ABOUT)]
    Repo {
        #[command(subcommand)]
        command: repo::RepoCommand,
    },
    #[command(about = PR_ABOUT)]
    Pr {
        #[command(subcommand)]
        command: pr::PrCommand,
    },
    #[command(about = PREVIEW_ABOUT)]
    Preview {
        #[command(subcommand)]
        command: preview::PreviewCommand,
    },
    #[command(about = REVIEW_ABOUT)]
    Review {
        #[command(subcommand)]
        command: review::ReviewCommand,
    },
    #[command(about = GIT_ABOUT)]
    Git {
        #[command(subcommand)]
        command: git::GitCommand,
    },
    #[command(about = SCHEMA_ABOUT)]
    Schema,
    #[command(about = STATUS_ABOUT)]
    Status {
        #[arg(long, help = STATUS_SHORT_HELP)]
        short: bool,
    },
    #[command(about = WORKTREE_ABOUT)]
    Worktree {
        #[command(subcommand)]
        command: worktree::WorktreeCommand,
    },
    #[command(about = SUBMODULE_ABOUT)]
    Submodule {
        #[command(subcommand)]
        command: submodule::SubmoduleCommand,
    },
    #[command(about = SUBTREE_ABOUT)]
    Subtree {
        #[command(subcommand)]
        command: subtree::SubtreeCommand,
    },
    #[command(about = BRANCH_REVIEW_ABOUT)]
    BranchReview {
        #[command(subcommand)]
        command: branch_review::BranchReviewCommand,
    },
    #[command(about = CODE_NOTE_ABOUT)]
    CodeNote {
        #[command(subcommand)]
        command: code_note::CodeNoteCommand,
    },
    #[command(about = TEAM_DOCUMENT_ABOUT)]
    TeamDocument {
        #[command(subcommand)]
        command: team_document::TeamDocumentCommand,
    },
    #[command(about = CONFIG_ABOUT)]
    Config {
        #[command(subcommand)]
        command: config::ConfigCommand,
    },
    #[command(about = LOG_ABOUT)]
    Log {
        #[arg(short = 'S', value_name = "STRING", help = LOG_PICKAXE_STRING_HELP, conflicts_with = "pickaxe_regex", value_parser = crate::parse_text)]
        pickaxe_string: Option<String>,
        #[arg(short = 'G', value_name = "REGEX", help = LOG_PICKAXE_REGEX_HELP, conflicts_with = "pickaxe_string", value_parser = crate::parse_text)]
        pickaxe_regex: Option<String>,
        #[arg(long, value_name = "PATH", help = LOG_PATH_HELP, conflicts_with = "follow", value_parser = crate::parse_text)]
        path: Option<String>,
        #[arg(
            short = 'n',
            long,
            value_name = "N",
            help = LOG_LIMIT_HELP,
            value_parser = log::parse_limit
        )]
        limit: Option<u32>,
        #[arg(
            long,
            value_name = "SNAPSHOT:POSITION",
            help = LOG_CURSOR_HELP,
            value_parser = log::parse_cursor
        )]
        cursor: Option<GraphCursor>,
        #[arg(long, help = LOG_GRAPH_HELP)]
        graph: bool,
        #[arg(long, value_name = "PATTERN", help = LOG_AUTHOR_HELP, value_parser = crate::parse_text)]
        author: Option<String>,
        #[arg(long, value_name = "DATE", help = LOG_SINCE_HELP, value_parser = crate::parse_text)]
        since: Option<String>,
        #[arg(long, value_name = "DATE", help = LOG_UNTIL_HELP, value_parser = crate::parse_text)]
        until: Option<String>,
        #[arg(long, help = LOG_ONELINE_HELP)]
        oneline: bool,
        #[arg(
            short = 'p',
            long,
            help = LOG_PATCH_HELP,
            conflicts_with_all = ["graph", "follow", "path", "paths", "pickaxe_string", "pickaxe_regex"]
        )]
        patch: bool,
        #[arg(short = 'm', help = LOG_EVERY_PARENT_HELP, requires = "patch")]
        every_parent: bool,
        #[arg(long, value_name = "PATH", help = LOG_FOLLOW_HELP, value_parser = crate::parse_text)]
        follow: Option<String>,
        #[arg(value_name = "REF", help = LOG_REF_HELP)]
        refs: Vec<String>,
        #[arg(value_name = "PATH", help = LOG_PATHS_HELP, last = true, num_args = 1.., value_parser = crate::parse_text)]
        paths: Vec<String>,
    },
    #[command(about = CHANGELOG_ABOUT)]
    Changelog {
        #[arg(value_name = "FROM..TO", help = CHANGELOG_RANGE_HELP, value_parser = changelog::parse_range)]
        range: String,
    },
    #[command(about = EXPLAIN_ABOUT)]
    Explain {
        #[arg(value_name = "COMMIT|FROM..TO", help = EXPLAIN_REVISION_HELP, value_parser = crate::parse_text)]
        revision: String,
        #[arg(long, value_name = "FILE", help = EXPLAIN_PATH_HELP, value_parser = crate::parse_text)]
        path: Option<String>,
    },
    #[command(about = BLAME_ABOUT)]
    Blame {
        #[arg(value_name = "PATH", help = BLAME_PATH_HELP, value_parser = crate::parse_text)]
        path: String,
        #[arg(long, value_name = "REV", help = BLAME_REV_HELP, value_parser = crate::parse_text)]
        rev: Option<String>,
    },
    #[command(about = LS_REMOTE_ABOUT)]
    LsRemote {
        #[arg(value_name = REMOTE_VALUE, default_value = DEFAULT_LS_REMOTE, help = LS_REMOTE_REMOTE_HELP, value_parser = crate::parse_text)]
        remote_name: String,
        #[arg(value_name = "PATTERN", help = LS_REMOTE_PATTERN_HELP, value_parser = crate::parse_text)]
        pattern: Option<String>,
        #[command(flatten)]
        token: transport::TokenArgs,
    },
    #[command(about = LS_FILES_ABOUT)]
    LsFiles {
        #[arg(long, value_name = "REV", help = LS_FILES_REV_HELP, value_parser = crate::parse_text)]
        rev: Option<String>,
        #[arg(short = 'z', help = LS_FILES_NUL_HELP)]
        nul: bool,
        #[arg(value_name = "PATHSPEC", help = LS_FILES_PATHSPEC_HELP, value_parser = crate::parse_text)]
        pathspecs: Vec<String>,
    },
    #[command(
        about = CAT_FILE_ABOUT,
        group(clap::ArgGroup::new(CAT_FILE_MODE_GROUP).required(true).multiple(false).args(["kind_only", "pretty"]))
    )]
    CatFile {
        #[arg(short = 't', help = CAT_FILE_TYPE_HELP)]
        kind_only: bool,
        #[arg(short = 'p', help = CAT_FILE_PRETTY_HELP)]
        pretty: bool,
        #[arg(value_name = "OBJECT", help = CAT_FILE_OBJECT_HELP, value_parser = crate::parse_text)]
        object: String,
    },
    #[command(about = LS_TREE_ABOUT)]
    LsTree {
        #[arg(value_name = "REV", help = LS_TREE_REVISION_HELP, value_parser = crate::parse_text)]
        rev: String,
        #[arg(value_name = "PATH", help = LS_TREE_PATH_HELP, value_parser = crate::parse_text)]
        path: Option<String>,
        #[arg(short = 'r', help = LS_TREE_RECURSIVE_HELP)]
        recursive: bool,
        #[arg(long, help = LS_TREE_NAME_ONLY_HELP)]
        name_only: bool,
    },
    #[command(about = ARCHIVE_ABOUT)]
    Archive {
        #[arg(value_name = "REV", help = ARCHIVE_REVISION_HELP, value_parser = crate::parse_text)]
        rev: String,
        #[arg(long, help = ARCHIVE_FORMAT_HELP, value_parser = git_engine::ArchiveFormat::parse)]
        format: git_engine::ArchiveFormat,
        #[arg(short = 'o', long, value_name = "FILE", help = ARCHIVE_OUTPUT_HELP, value_parser = crate::parse_text)]
        output: String,
    },
    #[command(about = GREP_ABOUT)]
    Grep {
        #[arg(help = GREP_PATTERN_HELP, value_parser = crate::parse_text)]
        pattern: String,
        #[arg(value_name = "REV", help = GREP_REVISION_HELP, value_parser = crate::parse_text)]
        rev: Option<String>,
        #[arg(last = true, value_name = "PATHSPEC", help = GREP_PATHSPEC_HELP, value_parser = crate::parse_text)]
        pathspecs: Vec<String>,
    },
    #[command(about = CODE_ABOUT)]
    Code {
        #[command(subcommand)]
        command: code::CodeCommand,
    },
    #[command(about = REV_PARSE_ABOUT)]
    RevParse {
        #[command(flatten)]
        args: revision::RevParseArgs,
    },
    #[command(about = MERGE_BASE_ABOUT)]
    MergeBase {
        #[arg(long, required = true, help = MERGE_BASE_IS_ANCESTOR_HELP)]
        is_ancestor: bool,
        #[arg(help = "Candidate ancestor revision", value_parser = crate::parse_text)]
        ancestor: String,
        #[arg(help = "Candidate descendant revision", value_parser = crate::parse_text)]
        descendant: String,
    },
    #[command(about = SHOW_ABOUT)]
    Show {
        #[arg(help = "Revision to show", value_parser = crate::parse_text)]
        revision: String,
        #[arg(long, help = "Show commit metadata without the patch", conflicts_with = "stat")]
        no_patch: bool,
        #[arg(long, help = "Show per-file change counts instead of the patch")]
        stat: bool,
    },
    #[command(about = GRAPH_ABOUT)]
    Graph {
        #[command(subcommand)]
        command: Option<graph::GraphCommand>,
        #[arg(long, value_name = "N", help = GRAPH_LIMIT_HELP, value_parser = log::parse_limit)]
        limit: Option<u32>,
        #[arg(long, value_name = "SNAPSHOT:POSITION", help = GRAPH_CURSOR_HELP, value_parser = log::parse_cursor)]
        cursor: Option<GraphCursor>,
        #[arg(long, value_parser = crate::parse_text, help = "Show history reachable from this ref")]
        solo_ref: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Hide history reachable from this ref")]
        hidden_ref: Vec<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Commit SHA pinned by the graph snapshot")]
        pinned: Option<String>,
    },
    #[command(about = HISTORY_ABOUT)]
    History {
        #[command(subcommand)]
        command: history::HistoryCommand,
    },
    #[command(about = INSIGHTS_ABOUT)]
    Insights {
        #[command(subcommand)]
        command: insights::InsightsCommand,
    },
    #[command(about = DIFF_ABOUT, long_about = DIFF_LONG_ABOUT)]
    Diff {
        #[arg(skip)]
        literal_path_count: usize,
        #[arg(long, visible_alias = "cached", help = DIFF_STAGED_HELP, conflicts_with_all = ["commit", "range"])]
        staged: bool,
        #[arg(
            long,
            value_name = "SHA",
            help = DIFF_COMMIT_HELP,
            value_parser = crate::parse_text,
            conflicts_with = "range"
        )]
        commit: Option<String>,
        #[arg(
            long,
            value_name = "OLD..NEW",
            help = DIFF_RANGE_HELP,
            value_parser = diff::parse_range
        )]
        range: Option<diff::DiffRange>,
        #[arg(long, help = DIFF_STAT_HELP, conflicts_with_all = ["name_only", "name_status"])]
        stat: bool,
        #[arg(long = "name-only", help = DIFF_NAME_ONLY_HELP, conflicts_with = "name_status")]
        name_only: bool,
        #[arg(long = "name-status", help = DIFF_NAME_STATUS_HELP)]
        name_status: bool,
        #[arg(long, help = DIFF_INCLUDE_UNTRACKED_HELP, conflicts_with_all = ["hunks", "staged", "commit", "range"])]
        include_untracked: bool,
        #[arg(long, help = DIFF_HUNKS_HELP, conflicts_with_all = ["stat", "name_only", "name_status"])]
        hunks: bool,
        #[arg(value_name = "PATH", help = DIFF_PATH_HELP)]
        paths: Vec<String>,
    },
    #[command(about = REMOTE_ABOUT)]
    Remote {
        #[command(subcommand)]
        command: remote::RemoteCommand,
    },
    #[command(about = REMOTE_HOST_ABOUT)]
    RemoteHost {
        #[command(subcommand)]
        command: remote_host::RemoteHostCommand,
    },
    #[command(about = CLONE_ABOUT)]
    Clone {
        #[command(subcommand)]
        command: clone::CloneCommand,
    },
    #[command(about = FORGE_ABOUT)]
    Forge {
        #[command(subcommand)]
        command: forge::ForgeCommand,
    },
    #[command(about = BRANCH_ABOUT)]
    Branch {
        #[command(subcommand)]
        command: branch::BranchCommand,
    },
    #[command(about = CHECKOUT_ABOUT)]
    Checkout {
        #[command(flatten)]
        args: checkout::CheckoutArgs,
    },
    #[command(about = SWITCH_ABOUT)]
    Switch {
        #[command(flatten)]
        args: switch::SwitchArgs,
    },
    #[command(about = TAG_ABOUT)]
    Tag {
        #[command(subcommand)]
        command: tag::TagCommand,
    },
    #[command(about = BUNDLE_ABOUT)]
    Bundle {
        #[command(subcommand)]
        command: bundle::BundleCommand,
    },
    #[command(about = REF_ABOUT)]
    Ref {
        #[command(subcommand)]
        command: refs::RefCommand,
    },
    #[command(about = STASH_ABOUT)]
    Stash {
        #[command(subcommand)]
        command: stash::StashCommand,
    },
    #[command(about = DISCARD_ABOUT)]
    Discard {
        #[command(subcommand)]
        command: discard::DiscardCommand,
    },
    #[command(about = UNDO_ABOUT)]
    Undo {
        #[arg(help = UNDO_ID_HELP, conflicts_with = "list")]
        id: Option<String>,
        #[arg(long, help = UNDO_LIST_HELP, conflicts_with = "yes")]
        list: bool,
        #[arg(long, help = UNDO_YES_HELP)]
        yes: bool,
    },
    #[command(about = REDO_ABOUT)]
    Redo {
        #[arg(help = UNDO_ID_HELP)]
        id: Option<String>,
        #[arg(long, help = UNDO_YES_HELP)]
        yes: bool,
    },
    #[command(about = STAGE_ABOUT, visible_alias = "add")]
    Stage {
        #[command(flatten)]
        args: stage::PathsArgs,
        #[arg(short = 'A', long, help = stage::ALL_HELP, group = "PathsArgs")]
        all: bool,
        #[arg(short = 'u', long, help = stage::UPDATE_HELP, group = "PathsArgs")]
        update: bool,
        #[arg(long, help = stage::EXACT_HELP, requires = "paths", conflicts_with = "hunk")]
        exact: bool,
        #[arg(short = 'f', long, help = stage::FORCE_HELP, conflicts_with_all = ["hunk", "exact", "update"])]
        force: bool,
        #[arg(short = 'N', long, help = stage::INTENT_TO_ADD_HELP, requires = "paths", conflicts_with_all = ["hunk", "exact", "force", "update"])]
        intent_to_add: bool,
    },
    #[command(about = UNSTAGE_ABOUT)]
    Unstage {
        #[command(flatten)]
        args: stage::PathsArgs,
        #[arg(long, help = stage::EXACT_HELP, requires = "paths", conflicts_with = "hunk")]
        exact: bool,
    },
    #[command(about = RESTORE_ABOUT)]
    Restore {
        #[arg(value_name = "PATH", required = true, help = stage::PATH_HELP, value_parser = crate::parse_text)]
        paths: Vec<String>,
        #[arg(long, help = stage::RESTORE_CONFIRM_HELP)]
        yes: bool,
        #[arg(long, help = stage::RESTORE_WITHOUT_BACKUP_HELP)]
        confirm_without_backup: bool,
    },
    #[command(
        about = "Split working tree and index changes into several commits",
        args_conflicts_with_subcommands = true,
        subcommand_negates_reqs = true
    )]
    Split {
        #[arg(long, required = true, help = split::SUGGEST_HELP)]
        suggest: bool,
        #[command(subcommand)]
        command: Option<split::SplitCommand>,
    },
    #[command(about = COMMIT_ABOUT)]
    Commit {
        #[command(flatten)]
        args: commit::CommitArgs,
    },
    #[command(about = RESET_ABOUT)]
    Reset {
        #[command(flatten)]
        args: reset::ResetArgs,
    },
    #[command(about = REVERT_ABOUT)]
    Revert {
        #[command(flatten)]
        args: reset::RevertArgs,
    },
    #[command(about = CHERRY_PICK_ABOUT)]
    CherryPick {
        #[command(flatten)]
        args: cherry_pick::CherryPickArgs,
    },
    #[command(about = REBASE_ABOUT)]
    Rebase {
        #[command(subcommand)]
        command: rebase::RebaseCommand,
    },
    #[command(about = CONFLICTS_ABOUT)]
    Conflicts {
        #[command(subcommand)]
        command: conflicts::ConflictsCommand,
    },
    #[command(about = FETCH_ABOUT)]
    Fetch {
        #[arg(help = FETCH_REMOTE_HELP, value_name = REMOTE_VALUE, value_parser = crate::parse_text)]
        remote_name: Option<String>,
        #[arg(help = "Remove stale remote-tracking references", long)]
        prune: bool,
        #[arg(help = "Do not fetch tags", long)]
        no_tags: bool,
        #[arg(help = "Fetch the full history of a shallow repository", long)]
        unshallow: bool,
        #[arg(help = transport::MISSING_HELP, long, value_name = transport::REVISION_VALUE,
            value_parser = crate::parse_text, conflicts_with_all = ["remote_name", "unshallow", "prune", "no_tags"])]
        missing: Option<String>,
        #[arg(help = transport::MISSING_PATH_HELP, long, requires = "missing",
            value_parser = crate::parse_text)]
        path: Option<String>,
        #[arg(help = transport::MISSING_HISTORY_HELP, long, requires = "missing",
            conflicts_with = "path")]
        history: bool,
        #[command(flatten)]
        token: transport::TokenArgs,
    },
    #[command(about = PULL_ABOUT)]
    Pull {
        #[arg(help = "How to integrate fetched changes", long)]
        policy: Option<transport::PullPolicyArg>,
        #[command(flatten)]
        changes: transport::PullChangesArgs,
        #[command(flatten)]
        token: transport::TokenArgs,
    },
    #[command(about = PUSH_ABOUT)]
    Push {
        #[arg(help = "Remote to push to; defaults to the current branch upstream remote; with --set-upstream and no branch, the configured push remote or origin", value_name = REMOTE_VALUE, value_parser = crate::parse_text)]
        remote_name: Option<String>,
        #[arg(help = "Local branch/revision or SOURCE:DESTINATION; DESTINATION may be a full ref (e.g. refs/remotes/x/y); a tag pushed to a branch name lands under refs/tags/; with --delete, remote branch or refs/tags/NAME; omit both to use the current branch upstream, or with --set-upstream to publish the current branch under its own name", value_name = "SOURCE[:DESTINATION]", value_parser = crate::parse_text)]
        branch: Option<String>,
        #[arg(help = "Set the upstream for the pushed branch", long, conflicts_with = "delete")]
        set_upstream: bool,
        #[arg(
            help = "Delete the branch, or the tag given as refs/tags/NAME, on the remote",
            long,
            requires = "remote_name"
        )]
        delete: bool,
        #[arg(help = "Push the current branch to every configured remote in turn", long, conflicts_with_all = ["remote_name", "branch", "set_upstream", "delete"])]
        all_remotes: bool,
        #[arg(help = "Require this remote branch tip before pushing", long, value_name = OID_VALUE, value_parser = crate::parse_text)]
        expected_remote_oid: Option<String>,
        #[arg(help = "Skip the repository pre-push hook", long, conflicts_with = "delete")]
        no_verify: bool,
        #[command(flatten)]
        lfs: LfsPushArgs,
        #[command(flatten)]
        token: transport::TokenArgs,
    },
    #[command(about = MERGE_ABOUT)]
    Merge {
        #[command(subcommand)]
        command: merge::MergeCommand,
    },
    #[command(about = LEASE_ABOUT)]
    Lease {
        #[command(subcommand)]
        command: lease::LeaseCommand,
    },
    #[command(about = STACK_ABOUT)]
    Stack {
        #[command(subcommand)]
        command: stack::StackCommand,
    },
}

type LogStreamArguments = (bool, git_engine::LogFilter, bool, Vec<String>);

fn log_stream_arguments(command: Command) -> Result<LogStreamArguments, Failure> {
    let Command::Log {
        limit: None,
        cursor: None,
        graph,
        author,
        since,
        until,
        oneline,
        patch: false,
        every_parent: false,
        follow: None,
        refs,
        pickaxe_string: None,
        pickaxe_regex: None,
        path: None,
        paths,
    } = command
    else {
        return Err(log_stream_selection_error());
    };
    if !paths.is_empty() {
        return Err(log_stream_selection_error());
    }
    let filter = git_engine::LogFilter { author, since, until, ..git_engine::LogFilter::default() };
    Ok((graph, filter, oneline, refs))
}

fn log_stream_selection_error() -> Failure {
    shared_errors::Error::Validation { reason: LOG_STREAM_SELECTION_ERROR.to_owned() }.into()
}

pub async fn stream_log(
    command: Command,
    global: &GlobalArgs,
    emit: impl FnMut(&str) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let (graph, filter, oneline, refs) = log_stream_arguments(command)?;
    let target = Target::open(global).await?;
    let result = log::stream(&target, graph, filter, oneline, refs, emit).await;
    let closed = target.close().await;
    Failure::settle(result, closed)
}

pub async fn stream_log_json(
    command: Command,
    global: &GlobalArgs,
    emit: impl FnMut(&Output) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let (graph, filter, oneline, refs) = log_stream_arguments(command)?;
    let target = Target::open(global).await?;
    let result = log::stream_json(&target, graph, filter, oneline, refs, emit).await;
    let closed = target.close().await;
    Failure::settle(result, closed)
}

pub fn handles_signals(command: &Command) -> bool {
    matches!(
        command,
        Command::Bisect { command: bisect::BisectCommand::Run { .. } }
            | Command::Account { .. }
            | Command::Companion { .. }
            | Command::Layer { .. }
            | Command::Preview { .. }
            | Command::TeamDocument { .. }
    )
}

pub fn run(
    command: Command,
    global: &GlobalArgs,
) -> Pin<Box<impl Future<Output = Result<Output, Failure>>>> {
    run_with_close(command, global, Target::close)
}

pub fn run_with_close<Close, Closed>(
    command: Command,
    global: &GlobalArgs,
    close: Close,
) -> Pin<Box<impl Future<Output = Result<Output, Failure>>>>
where
    Close: FnOnce(Target) -> Closed,
    Closed: Future<Output = Result<(), shared_errors::Error>>,
{
    Box::pin(naming_left_files(run_with_placement_and_close(
        command,
        global,
        git_engine::WorktreePlacement::UserChosenPath,
        None,
        false,
        close,
    )))
}

pub(crate) fn run_with_placement(
    command: Command,
    global: &GlobalArgs,
    placement: git_engine::WorktreePlacement,
    lease: Option<Arc<RepositoryLeaseHandoff>>,
    mcp: bool,
) -> Pin<Box<impl Future<Output = Result<Output, Failure>>>> {
    Box::pin(naming_left_files(run_with_placement_and_close(
        command,
        global,
        placement,
        lease,
        mcp,
        Target::close,
    )))
}

fn on_heap<Built: Future>(build: impl FnOnce() -> Built) -> Pin<Box<Built>> {
    Box::pin(build())
}

async fn run_with_placement_and_close<Close, Closed>(
    command: Command,
    global: &GlobalArgs,
    placement: git_engine::WorktreePlacement,
    lease: Option<Arc<RepositoryLeaseHandoff>>,
    mcp: bool,
    close: Close,
) -> Result<Output, Failure>
where
    Close: FnOnce(Target) -> Closed,
    Closed: Future<Output = Result<(), shared_errors::Error>>,
{
    if matches!(&command, Command::Mcp { .. }) {
        return Err(
            shared_errors::Error::Validation { reason: MCP_DISPATCH_ERROR.to_owned() }.into()
        );
    }
    if let Command::Schema = command {
        return schema::run();
    }
    repo::validate_settings_target(&command, global)?;
    let command = match command {
        Command::Layer { command } => return on_heap(|| layer::run(command, global)).await,
        Command::Flow { command } => return on_heap(|| flow::run(command, global)).await,
        Command::Checks { command } => return on_heap(|| checks::run(command, global)).await,
        Command::Ci { command } => return on_heap(|| ci::run(command, global)).await,
        Command::Multiplan { command } => return on_heap(|| multiplan::run(command, global)).await,
        Command::Device { command } => return on_heap(|| device::run(command, global)).await,
        Command::Companion { command } => return on_heap(|| companion::run(command, global)).await,
        Command::Account { command } => return on_heap(|| account::run(command, global)).await,
        Command::Ai { command } => return on_heap(|| ai::run(command)).await,
        Command::Space { command } => return on_heap(|| space::run(command, global)).await,
        Command::Issue { command } => return on_heap(|| issue::run(command, global)).await,
        Command::Feedback { command } => return on_heap(|| feedback::run(command)).await,
        Command::Version { check, channel, automatic } => {
            return on_heap(|| version::run(check, channel, automatic)).await;
        }
        Command::Store { command } => return storage::run(command),
        Command::Insights { command: insights::InsightsCommand::Prs } => {
            return on_heap(|| insights::prs(global)).await;
        }
        Command::Insights {
            command: insights::InsightsCommand::Activity { from_day, through_day, group_by },
        } => {
            return on_heap(|| insights::activity_global(from_day, through_day, group_by, global))
                .await;
        }
        Command::Preview { command } if !matches!(&command, preview::PreviewCommand::Mapping) => {
            return on_heap(|| preview::run(command, global)).await;
        }
        Command::Pr { command } if command.detached() => {
            return on_heap(|| pr::run_global(command, global, mcp, pr::open_browser_url)).await;
        }
        Command::Review { command } if command.detached() => {
            return on_heap(|| review::run_global(command, global)).await;
        }
        Command::Pr { command: pr::PrCommand::Link { command: pr::LinkCommand::Resolve } } => {
            return on_heap(|| pr::run_resolve(global)).await;
        }
        Command::RemoteHost { command } => return on_heap(|| remote_host::run(command)).await,
        Command::Remote { command: remote::RemoteCommand::Worker { command } } => {
            return on_heap(|| remote_worker::run(command, global)).await;
        }
        Command::Clone { command } => return on_heap(|| clone::run(command, global)).await,
        Command::Init { args } => return on_heap(|| init::run(args, global)).await,
        Command::Forge { command } => return on_heap(|| forge::run(command)).await,
        Command::Repo { command } if repo::global(&command) => {
            return on_heap(|| repo::run_global(command, global)).await;
        }
        Command::Settings { command } if global.repo.is_none() => {
            return repo::run_app_settings(command);
        }
        other => other,
    };
    if let Command::Dependency { command: dependency::DependencyCommand::Corpus { command } } =
        &command
    {
        return on_heap(|| dependency::run_global(command.clone())).await;
    }
    if let Command::Insights { command: insights::InsightsCommand::Ci { number } } = &command {
        return on_heap(|| insights::run_ci(*number, global)).await;
    }
    if let Command::Agent { command: agent::AgentCommand::Model { command } } = &command {
        return on_heap(|| agent::model(command.clone(), global)).await;
    }
    if let Command::Agent { command: agent::AgentCommand::LaunchProfile { command } } = &command {
        if global.remote.is_some() || global.daemon.is_some() {
            return Err(shared_errors::Error::Validation {
                reason: AGENT_LAUNCH_PROFILE_LOCAL_ONLY.to_owned(),
            }
            .into());
        }
        return agent::local_task_launch(command.clone());
    }
    let agent_run = matches!(
        &command,
        Command::Agent { command: agent::AgentCommand::Run { .. } | agent::AgentCommand::Stats }
    );
    let agent_stats = matches!(
        &command,
        Command::Agent {
            command: agent::AgentCommand::Stats
                | agent::AgentCommand::Run { command: agent::RunCommand::Stats },
        }
    );
    if let Command::Agent { command: agent::AgentCommand::Bus { command } } = &command {
        if global.remote.is_some() {
            return Err(shared_errors::Error::Validation {
                reason: AGENT_BUS_LOCAL_ONLY.to_owned(),
            }
            .into());
        }
        if command.requires_repository() {
            let root = crate::data_dir::app_data_dir()?;
            let target = Target::open(global).await?;
            let output = async {
                let local = target.local()?;
                on_heap(|| agent_bus::run_scoped(command.clone(), local, &root)).await
            }
            .await;
            let closed = target.close().await;
            return Failure::settle(output, closed);
        }
        if global.repo.is_some() {
            Target::open(global).await?.close().await?;
        }
        let root = crate::data_dir::app_data_dir()?;
        return on_heap(|| agent_bus::run(command.clone(), &root)).await;
    }
    if let Command::Agent { command: agent::AgentCommand::Tool { command } } = &command
        && !command.needs_repository()
    {
        return on_heap(|| agent_tool::run_without_repository(command.clone(), global)).await;
    }
    let insights_command = match &command {
        Command::Insights { command } => Some(command.clone()),
        _ => None,
    };
    let graph_insight = match &command {
        Command::Graph { command: Some(command), .. } => graph::insight_kind(command),
        _ => None,
    };
    if let Some(output) = lore::run(&command, global)? {
        return Ok(output);
    }
    let target = match on_heap(|| Target::open_leased(global, lease)).await {
        Ok(target) => target,
        Err(error) => {
            if matches!(&command, Command::Preview { command: preview::PreviewCommand::Mapping }) {
                let reason = preview::open_unavailable(error, global.remote.is_some())?;
                return preview::output(shared_types::preview::PreviewMappingOutcome::Unavailable(
                    reason,
                ));
            }
            if let Some(kind) = graph_insight {
                return graph::unavailable_insight(kind, error);
            }
            if let Command::Insights { command } = &command {
                return match command.kind() {
                    insights::InsightsKind::Messages | insights::InsightsKind::Size => {
                        insights::unavailable_open(error, global, command.kind())
                    }
                    insights::InsightsKind::Hotspots
                    | insights::InsightsKind::Coupling
                    | insights::InsightsKind::Other => insights::unavailable_for(command, error),
                };
            }
            if agent_stats && agent::stats_loss(&error) {
                return agent::stats_unavailable();
            }
            if agent_run && error.class() == shared_errors::ErrorClass::Transport {
                return Err(agent::host_unavailable());
            }
            return Err(error);
        }
    };
    let moves_head = matches!(
        &command,
        Command::Checkout { .. }
            | Command::Switch { .. }
            | Command::Pull { .. }
            | Command::Merge { .. }
            | Command::Reset { .. }
    );
    let pins = if moves_head { Some(on_heap(|| submodule::listing(&target)).await) } else { None };
    let output = on_heap(|| dispatch(command, &target, global, placement, mcp)).await;
    let output = match (output, pins) {
        (Ok(output), Some(pins)) => {
            Ok(on_heap(|| submodule::note_left_behind(output, pins, &target)).await)
        }
        (output, _) => output,
    };
    if output.is_ok() && target.has_changed_remote() {
        on_heap(|| load_remote_files(&target, mcp)).await;
    }
    let closed = on_heap(|| close(target)).await;
    match insights_command {
        Some(insights::InsightsCommand::Messages) => {
            insights::settle_messages_size(output, closed, insights::InsightsKind::Messages)
        }
        Some(insights::InsightsCommand::Size { .. }) => {
            insights::settle_messages_size(output, closed, insights::InsightsKind::Size)
        }
        Some(command) => insights::settle(&command, output, closed),
        None => match graph_insight {
            Some(kind) => graph::settle_insight(kind, output, closed),
            None => Failure::settle(output, closed),
        },
    }
}

async fn dispatch(
    command: Command,
    target: &Target,
    global: &GlobalArgs,
    placement: git_engine::WorktreePlacement,
    mcp: bool,
) -> Result<Output, Failure> {
    match command {
        Command::Layer { command } => on_heap(|| layer::run(command, global)).await,
        Command::Flow { command } => on_heap(|| flow::run(command, global)).await,
        Command::Checks { command } => on_heap(|| checks::run(command, global)).await,
        Command::Ci { command } => on_heap(|| ci::run(command, global)).await,
        Command::Multiplan { command } => on_heap(|| multiplan::run(command, global)).await,
        Command::Device { command } => device::run_on_target(command, target),
        Command::Companion { command } => on_heap(|| companion::run(command, global)).await,
        Command::Insights { command: insights::InsightsCommand::Ci { number } } => {
            on_heap(|| insights::run_ci(number, global)).await
        }
        Command::Insights {
            command:
                command @ (insights::InsightsCommand::Hotspots { .. }
                | insights::InsightsCommand::Owners { .. }
                | insights::InsightsCommand::Coupling { .. }),
        } => on_heap(|| insights::run_history(command, target)).await,
        Command::Dependency { command } => on_heap(|| dependency::run(command, target)).await,
        Command::Lfs { command } => on_heap(|| lfs::run(command, target)).await,
        Command::Account { command } => on_heap(|| account::run(command, global)).await,
        Command::Ai { command } => on_heap(|| ai::run(command)).await,
        Command::Space { command } => on_heap(|| space::run(command, global)).await,
        Command::Issue { command } => on_heap(|| issue::run(command, global)).await,
        Command::Feedback { command } => on_heap(|| feedback::run(command)).await,
        Command::Version { check, channel, automatic } => {
            on_heap(|| version::run(check, channel, automatic)).await
        }
        Command::Store { command } => storage::run(command),
        Command::Mcp { .. } => {
            Err(shared_errors::Error::Validation { reason: MCP_DISPATCH_ERROR.to_owned() }.into())
        }
        Command::Agent { command } => on_heap(|| agent::run(command, target, global.json)).await,
        Command::Job { command } => on_heap(|| job::run(command, target)).await,
        Command::Repo { command } => on_heap(|| repo::run(command, target)).await,
        Command::Settings { command } => {
            command.require_repository_scope()?;
            on_heap(|| repo::run(repo::RepoCommand::Settings { command }, target)).await
        }
        Command::Pr { command } => on_heap(|| pr::run(command, target, pr::open_browser_url)).await,
        Command::Preview { command: preview::PreviewCommand::Mapping } => {
            on_heap(|| preview::run_mapping(target)).await
        }
        Command::Preview { command } => on_heap(|| preview::run(command, global)).await,
        Command::Review { command } => on_heap(|| review::run(command, target, global, mcp)).await,
        Command::Git { command } => on_heap(|| git::run(command, target, mcp)).await,
        Command::Schema => schema::run(),
        Command::Config { command } => config::run(command, target),
        Command::Status { short } => on_heap(|| status::run(target, short)).await,
        Command::Bisect { command } => on_heap(|| bisect::run(command, target, mcp)).await,
        Command::Worktree { command } => {
            on_heap(|| worktree::run(command, target, placement)).await
        }
        Command::Submodule { command } => on_heap(|| submodule::run(command, target, mcp)).await,
        Command::Subtree { command } => on_heap(|| subtree::run(command, target)).await,
        Command::BranchReview { command } => on_heap(|| branch_review::run(command, target)).await,
        Command::TeamDocument { command } => on_heap(|| team_document::run(command, target)).await,
        Command::CodeNote { command } => on_heap(|| code_note::run(command, target)).await,
        Command::Log {
            limit,
            cursor,
            graph,
            author,
            since,
            until,
            oneline,
            patch,
            every_parent,
            follow,
            refs,
            pickaxe_string,
            pickaxe_regex,
            path,
            paths,
        } => {
            if let Some(pattern) = pickaxe_string.or(pickaxe_regex.clone()) {
                if limit.is_some()
                    || cursor.is_some()
                    || graph
                    || author.is_some()
                    || since.is_some()
                    || until.is_some()
                    || follow.is_some()
                    || !refs.is_empty()
                    || !paths.is_empty()
                {
                    return Err(shared_errors::Error::Validation {
                        reason: "pickaxe search cannot be combined with log filters or pagination"
                            .to_owned(),
                    }
                    .into());
                }
                let mode = if pickaxe_regex.is_some() {
                    shared_types::HistorySearchMode::ChangedLines
                } else {
                    shared_types::HistorySearchMode::Occurrences
                };
                return on_heap(|| {
                    log::search(
                        target,
                        shared_types::HistorySearchRequest { mode, pattern, path },
                        oneline,
                    )
                })
                .await;
            }
            if let Some(path) = follow.or(path) {
                if limit.is_some()
                    || cursor.is_some()
                    || graph
                    || author.is_some()
                    || since.is_some()
                    || until.is_some()
                    || oneline
                    || !refs.is_empty()
                    || !paths.is_empty()
                {
                    return Err(shared_errors::Error::Validation {
                        reason: LOG_FOLLOW_OPTIONS_ERROR.to_owned(),
                    }
                    .into());
                }
                return on_heap(|| log::follow(target, &path)).await;
            }
            let request = log::LogRequest {
                limit,
                cursor,
                graph,
                filter: git_engine::LogFilter {
                    author,
                    since,
                    until,
                    ..git_engine::LogFilter::default()
                },
                oneline,
                refs,
                paths,
            };
            if patch {
                return on_heap(|| log::patches(target, request, every_parent)).await;
            }
            on_heap(|| log::run(target, request)).await
        }
        Command::Changelog { range } => on_heap(|| changelog::run(target, &range)).await,
        Command::Explain { revision, path } => {
            on_heap(|| explain::run(target, &revision, path.as_deref())).await
        }
        Command::Blame { path, rev } => on_heap(|| log::blame(target, &path, rev.as_deref())).await,
        Command::LsRemote { remote_name, pattern, token } => {
            on_heap(|| remote::ls_remote(target, remote_name, pattern, &token)).await
        }
        Command::LsFiles { rev, nul, pathspecs } => {
            on_heap(|| ls_files::run(target, rev, pathspecs, nul)).await
        }
        Command::CatFile { kind_only, object, .. } => {
            on_heap(|| cat_file::run(target, object, kind_only)).await
        }
        Command::LsTree { rev, path, recursive, name_only } => {
            on_heap(|| ls_tree::run(target, rev, path, recursive, name_only)).await
        }
        Command::Archive { rev, format, output } => {
            on_heap(|| archive::run(target, rev, format, output)).await
        }
        Command::Grep { pattern, rev, pathspecs } => {
            on_heap(|| grep::run(target, pattern, rev, pathspecs)).await
        }
        Command::Code { command } => on_heap(|| code::run(command, target)).await,
        Command::RevParse { args } => on_heap(|| revision::rev_parse(target, args)).await,
        Command::MergeBase { ancestor, descendant, .. } => {
            on_heap(|| revision::is_ancestor(target, &ancestor, &descendant)).await
        }
        Command::Show { revision, no_patch, stat } => {
            on_heap(|| show::run(target, &revision, no_patch, stat)).await
        }
        Command::Graph { command: Some(command), limit, cursor, solo_ref, hidden_ref, pinned } => {
            if limit.is_some()
                || cursor.is_some()
                || solo_ref.is_some()
                || !hidden_ref.is_empty()
                || pinned.is_some()
            {
                return Err(shared_errors::Error::Validation {
                    reason: GRAPH_SUBCOMMAND_OPTIONS_ERROR.to_owned(),
                }
                .into());
            }
            on_heap(|| graph::run_subcommand(target, command)).await
        }
        Command::Graph { command: None, limit, cursor, solo_ref, hidden_ref, pinned } => {
            on_heap(|| graph::run(target, limit, cursor, solo_ref, hidden_ref, pinned)).await
        }
        Command::History { command } => on_heap(|| history::run(command, target)).await,
        Command::Insights {
            command: insights::InsightsCommand::Activity { from_day, through_day, group_by },
        } => on_heap(|| insights::activity(from_day, through_day, group_by, target)).await,
        Command::Insights { command: insights::InsightsCommand::Prs } => {
            on_heap(|| insights::prs(global)).await
        }
        Command::Insights { command } => on_heap(|| insights::run(command, target)).await,
        Command::Diff { staged, commit, range, hunks: true, paths, literal_path_count, .. } => {
            on_heap(|| diff::hunks(target, staged, commit, range, paths, literal_path_count)).await
        }
        Command::Diff {
            staged,
            commit,
            range,
            stat,
            name_only,
            name_status,
            include_untracked,
            hunks: false,
            paths,
            literal_path_count,
        } => {
            on_heap(|| {
                diff::run(
                    target,
                    diff::DiffOptions {
                        staged,
                        commit,
                        range,
                        stat,
                        name_only,
                        name_status,
                        include_untracked,
                        paths,
                        literal_path_count,
                    },
                )
            })
            .await
        }
        Command::Remote { command } => on_heap(|| remote::run(command, target)).await,
        Command::RemoteHost { command } => on_heap(|| remote_host::run(command)).await,
        Command::Clone { command } => on_heap(|| clone::run(command, global)).await,
        Command::Init { args } => on_heap(|| init::run(args, global)).await,
        Command::Forge { command } => on_heap(|| forge::run(command)).await,
        Command::Branch { command } => on_heap(|| branch::run(command, target)).await,
        Command::Checkout { args } => on_heap(|| checkout::run(target, args)).await,
        Command::Switch { args } => on_heap(|| switch::run(target, args)).await,
        Command::Tag { command } => on_heap(|| tag::run(command, target)).await,
        Command::Bundle { command } => on_heap(|| bundle::run(command, target)).await,
        Command::Ref { command } => on_heap(|| refs::run(command, target)).await,
        Command::Stash { command } => on_heap(|| stash::run(command, target)).await,
        Command::Discard { command } => on_heap(|| discard::run(command, target)).await,
        Command::Undo { id, list, yes } => {
            on_heap(|| undo::run(target, id, list, yes, false)).await
        }
        Command::Redo { id, yes } => on_heap(|| undo::run(target, id, false, yes, true)).await,
        Command::Stage { args, all, update, exact, force, intent_to_add } => {
            on_heap(|| stage::stage(args, all, update, exact, force, intent_to_add, target)).await
        }
        Command::Unstage { args, exact } => on_heap(|| stage::unstage(args, exact, target)).await,
        Command::Restore { paths, yes, confirm_without_backup } => {
            on_heap(|| stage::restore(paths, yes, confirm_without_backup, target)).await
        }
        Command::Split { command, .. } => on_heap(|| split::run(command, target)).await,
        Command::Commit { args } => on_heap(|| commit::run(args, target)).await,
        Command::Reset { args } => on_heap(|| reset::reset(args, target)).await,
        Command::Revert { args } => on_heap(|| reset::revert(args, target)).await,
        Command::CherryPick { args } => on_heap(|| cherry_pick::run(args, target)).await,
        Command::Rebase { command } => on_heap(|| rebase::run(command, target)).await,
        Command::Conflicts { command } => on_heap(|| conflicts::run(command, target)).await,
        Command::Fetch { missing: Some(revision), path, history, token, .. } => {
            on_heap(|| transport::fetch_missing(target, revision, path, history, &token)).await
        }
        Command::Fetch { remote_name, prune, no_tags, unshallow, token, .. } => {
            let options = transport::FetchOptions { prune, no_tags, unshallow };
            on_heap(|| transport::fetch(target, remote_name, options, &token)).await
        }
        Command::Pull { policy, changes, token } => {
            on_heap(|| transport::pull(target, policy, changes, &token)).await
        }
        Command::Push { all_remotes: true, expected_remote_oid, no_verify, lfs, token, .. } => {
            let options = transport::PushAllOptions { no_verify, lfs_allowed: lfs.allowances() };
            on_heap(|| transport::push_all_remotes(target, expected_remote_oid, options, &token))
                .await
        }
        Command::Push {
            remote_name,
            branch,
            set_upstream,
            delete,
            expected_remote_oid,
            no_verify,
            lfs,
            token,
            ..
        } => {
            let options = transport::PushOptions {
                set_upstream,
                delete,
                expected_remote_oid,
                no_verify,
                lfs_allowed: lfs.allowances(),
            };
            on_heap(|| transport::push(target, remote_name, branch, options, &token)).await
        }
        Command::Merge { command } => on_heap(|| merge::run(target, command)).await,
        Command::Lease { command } => on_heap(|| lease::run(command, target, global)).await,
        Command::Stack { command } => on_heap(|| stack::run(command, target)).await,
    }
}
