use git2::{Config, ErrorCode};
use shared_errors::Error;

use crate::git_environment::{LOCAL_CONFIG_FILE, config_values};
use crate::repository::{git_err, open_repository};

const OPERATION: &str = "local_config";
const SHELL_UPDATE_PREFIX: char = '!';
const SUBMODULE_UPDATE: (&str, &str) = ("submodule", "update");
const ANY_NAME_SECTIONS: [&str; 2] = ["alias", "pager"];
const PROGRAM_KEYS: &[(&str, &[&str])] = &[
    ("browser", &["cmd", "path"]),
    (
        "core",
        &[
            "alternaterefscommand",
            "askpass",
            "editor",
            "fsmonitor",
            "gitproxy",
            "hookspath",
            "pager",
            "sshcommand",
        ],
    ),
    ("credential", &["helper"]),
    ("diff", &["command", "external", "textconv"]),
    ("difftool", &["cmd", "path"]),
    ("filter", &["clean", "process", "smudge"]),
    ("gc", &["recentobjectshook"]),
    ("gpg", &["defaultkeycommand", "program"]),
    ("guitool", &["cmd"]),
    ("hook", &["command"]),
    ("imap", &["tunnel"]),
    ("include", &["path"]),
    ("includeif", &["path"]),
    ("init", &["templatedir"]),
    ("instaweb", &["httpd"]),
    ("interactive", &["difffilter"]),
    ("lfs", &["args", "clean", "path", "smudge"]),
    ("man", &["cmd", "path"]),
    ("merge", &["driver"]),
    ("mergetool", &["cmd", "path"]),
    ("protocol", &["allow"]),
    ("remote", &["receivepack", "uploadpack", "vcs"]),
    ("sendemail", &["cccmd", "headercmd", "sendmailcmd", "smtpserver", "tocmd"]),
    ("sequence", &["editor"]),
    ("tar", &["command"]),
    ("trailer", &["cmd", "command"]),
    ("uploadpack", &["packobjectshook"]),
    ("web", &["browser"]),
];

fn runs_program(key: &str, value: &str) -> bool {
    let Some((section, rest)) = key.split_once('.') else {
        return false;
    };
    let name = rest.rsplit_once('.').map_or(rest, |(_, name)| name);
    let section = section.to_ascii_lowercase();
    let name = name.to_ascii_lowercase();
    ANY_NAME_SECTIONS.contains(&section.as_str())
        || PROGRAM_KEYS
            .iter()
            .any(|(listed, names)| *listed == section && names.contains(&name.as_str()))
        || ((section.as_str(), name.as_str()) == SUBMODULE_UPDATE
            && value.starts_with(SHELL_UPDATE_PREFIX))
}

pub(crate) fn local_config(repo_path: &str) -> Result<Config, Error> {
    let repository = open_repository(repo_path)?;
    Config::open(&repository.commondir().join(LOCAL_CONFIG_FILE))
        .map_err(|error| git_err(OPERATION, error))
}

pub fn local_config_value(repo_path: &str, key: &str) -> Result<Option<String>, Error> {
    Ok(config_values(&local_config(repo_path)?, key)?.pop())
}

pub fn set_local_config_value(
    repo_path: &str,
    key: &str,
    value: &str,
    program_confirmed: bool,
) -> Result<(), Error> {
    if !program_confirmed && runs_program(key, value) {
        return Err(Error::Validation {
            reason: format!("'{key}' makes Git run a program; pass --yes to set it"),
        });
    }
    let mut config = local_config(repo_path)?;
    crate::signing::refuse_included(&config, key)?;
    config.set_str(key, value).map_err(|error| git_err(OPERATION, error))
}

pub fn unset_local_config_value(repo_path: &str, key: &str) -> Result<bool, Error> {
    let mut config = local_config(repo_path)?;
    crate::signing::refuse_included(&config, key)?;
    match config.remove(key) {
        Ok(()) => Ok(true),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}
