macro_rules! value_enum {
    ($vis:vis enum $name:ident => $target:path {
        $($(#[$attribute:meta])* $variant:ident),* $(,)?
    }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
        $vis enum $name {
            $($(#[$attribute])* $variant),*
        }

        impl From<$name> for $target {
            fn from(value: $name) -> Self {
                match value {
                    $($name::$variant => Self::$variant),*
                }
            }
        }
    };
}

pub(crate) use value_enum;

mod english {
    include!(concat!(env!("OUT_DIR"), "/english.rs"));
}
pub mod commands;
pub mod copy {
    include!(concat!(env!("OUT_DIR"), "/texts.rs"));
    pub use crate::english::*;
    pub use ::texts::copy::*;
}
pub mod data_dir;
pub mod help;
pub mod interrupted;
pub mod language;
pub mod legacy_state;
pub mod lfs_checkout;
mod live_client;
pub mod mcp;
mod mcp_model_keys;
pub mod oauth_session;
pub mod output;
mod quote;
pub mod release_lease;
pub mod reply;
pub mod target;
pub mod views;

pub use commands::Command;
pub use reply::{Failure, Output, Reply};
pub use target::Target;

use clap::{Args, Parser};
use shared_errors::Error;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::LazyLock;

const JSON_FLAG: &str = "--json";
const END_OF_OPTIONS: &str = "--";

pub fn json_requested(arguments: &[OsString]) -> bool {
    match Cli::try_parse_from(arguments) {
        Ok(cli) => cli.global.json,
        Err(_) => arguments
            .iter()
            .take_while(|argument| *argument != END_OF_OPTIONS)
            .any(|argument| argument == JSON_FLAG),
    }
}

pub(crate) const BUILD_ACCOUNT_RELAY_URL: Option<&str> =
    option_env!("GITVANE_ACCOUNT_RELAY_URL_BUILD");
const BUILD_COMMIT: Option<&str> = option_env!("GITVANE_BUILD_COMMIT");
static VERSION_LABEL: LazyLock<String> = LazyLock::new(|| {
    gitvane_core::build_identity::version_label(gitvane_core::app_update::RELEASE_TAG, BUILD_COMMIT)
});
pub(crate) fn version_label() -> &'static str {
    VERSION_LABEL.as_str()
}

const ABOUT: &str = "Standalone GitVane repository operations";
const REPO_HELP: &str = "Repository directory; defaults to discovery from the current directory";
const KEEP_MARKERS_HELP: &str =
    "Stage or continue although conflict marker lines are left in the files";
const JSON_HELP: &str = "Emit versioned JSON; complete logs stream one response per page";
const REMOTE_HELP: &str = "Private runtime directory of a running gitvane-daemon";
const GRANT_HELP: &str = "Label of the daemon repository grant to target";
const SSH_HOST_HELP: &str = "SSH host, with optional user and port, of the --remote repository, for issue bindings and agent consent";
const DAEMON_HELP: &str = "Private runtime directory of the live job controller";
const LOG_COMMAND: &str = "log";
const LIMIT_FLAG: &str = "--limit";
const ARGUMENT_SEPARATOR: &str = "--";
const VALUE_FLAGS: [&str; 5] = ["--repo", "--remote", "--daemon", "--grant", "--ssh-host"];

#[derive(Debug, Parser, PartialEq, Eq)]
#[command(name = "gv", version = VERSION_LABEL.as_str(), about = ABOUT, color = clap::ColorChoice::Never)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalArgs,
    #[command(subcommand)]
    pub command: Command,
}

impl Cli {
    pub fn preserve_diff_path_separator(&mut self, arguments: &[OsString]) {
        let Some(separator) = arguments.iter().position(|argument| argument == "--") else {
            return;
        };
        if let Command::Diff { args } = &mut self.command {
            args.literal_path_count = (arguments.len() - separator - 1).min(args.paths.len());
        }
    }
}

#[derive(Debug, Clone, Default, Args, PartialEq, Eq)]
pub struct GlobalArgs {
    #[arg(long, global = true, help = KEEP_MARKERS_HELP)]
    pub keep_markers: bool,
    #[arg(skip)]
    pub interactive_credentials: bool,
    #[arg(
        long,
        global = true,
        value_name = "DIRECTORY",
        help = REPO_HELP,
        value_parser = parse_path,
        conflicts_with = "remote"
    )]
    pub repo: Option<PathBuf>,
    #[arg(long, global = true, help = JSON_HELP)]
    pub json: bool,
    #[arg(
        long,
        global = true,
        value_name = "RUNTIME_DIR",
        help = REMOTE_HELP,
        value_parser = parse_path,
        requires = "grant"
    )]
    pub remote: Option<PathBuf>,
    #[arg(long, global = true, value_name = "RUNTIME_DIR", help = DAEMON_HELP, value_parser = parse_path)]
    pub daemon: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        value_name = "LABEL",
        help = GRANT_HELP,
        value_parser = parse_text,
        requires = "remote"
    )]
    pub grant: Option<String>,
    #[arg(
        long,
        global = true,
        value_name = "[USER@]HOST[:PORT]",
        help = SSH_HOST_HELP,
        value_parser = parse_text,
        requires = "remote"
    )]
    pub ssh_host: Option<String>,
}

pub fn expand_log_count(arguments: &mut [OsString]) {
    let mut index = 1;
    while index < arguments.len() {
        let argument = arguments[index].to_str();
        if argument.is_some_and(|argument| VALUE_FLAGS.contains(&argument)) {
            index += 2;
        } else if argument.is_some_and(|argument| argument.starts_with('-')) {
            index += 1;
        } else {
            break;
        }
    }
    if arguments.get(index).and_then(|argument| argument.to_str()) != Some(LOG_COMMAND) {
        return;
    }
    for argument in &mut arguments[index + 1..] {
        let Some(text) = argument.to_str() else { continue };
        if text == ARGUMENT_SEPARATOR {
            return;
        }
        let count = text
            .strip_prefix('-')
            .filter(|count| !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()));
        if let Some(count) = count {
            *argument = OsString::from(format!("{LIMIT_FLAG}={count}"));
        }
    }
}

pub(crate) fn repo_error(
    operation: &'static str,
    path: Option<PathBuf>,
    detail: impl ToString,
) -> Error {
    Error::Repo { operation, path, detail: detail.to_string() }
}

pub fn parse_path(value: &str) -> Result<PathBuf, Error> {
    Ok(PathBuf::from(parse_text(value)?))
}

pub fn parse_text(value: &str) -> Result<String, Error> {
    if value.is_empty() {
        return Err(Error::Validation { reason: copy::EMPTY_ARGUMENT.to_owned() });
    }
    Ok(value.to_owned())
}
