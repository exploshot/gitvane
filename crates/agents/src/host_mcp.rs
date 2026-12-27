use std::collections::BTreeSet;
use std::ffi::OsString;

use serde_json::Value;
use shared_errors::{AgentToolingRejection, Error, RepositoryConfigurationRejection, Result};

use crate::GuestCommandSpec;
use crate::cli_driver::{
    CLAUDE_ENV_KEY, CLAUDE_PROGRAM, CODEX_ENV_KEY, CODEX_PROGRAM, toml_string_literal,
};
use crate::host_launch::{GIT_DIR_ENV, GIT_WORK_TREE_ENV};

const CLAUDE_CONFIG_FLAG: &str = "--mcp-config";
const CLAUDE_ALLOWED_FLAG: &str = "--allowedTools";
const CLAUDE_DISALLOWED_FLAG: &str = "--disallowedTools";
const CLAUDE_SERVERS_KEY: &str = "mcpServers";
const CODEX_EXEC_COMMAND: &str = "exec";
const CODEX_CONFIG_FLAG: &str = "-c";
const CODEX_APPROVE: &str = "\"approve\"";
const CLAUDE_PROJECT_ENV: &str = "CLAUDE_PROJECT_DIR";
const SHELL_PROGRAM: &str = "/bin/sh";
const SHELL_SCRIPT_FLAG: &str = "-c";
const SHELL_NAME: &str = "sh";
const NEUTRAL_START: &str =
    "cd /var/empty 2>/dev/null || cd / || exit 1; unset $1; shift; exec \"$@\"";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostMcpEndpoint {
    Command { program: String, arguments: Vec<String> },
    Url(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostMcpServer {
    pub name: String,
    pub endpoint: HostMcpEndpoint,
    pub variables: Vec<String>,
    pub denied_tools: Vec<String>,
}

fn rejected() -> Error {
    Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected }
}

fn sends_variables(program: &str, server: &HostMcpServer) -> bool {
    program != CLAUDE_PROGRAM || matches!(server.endpoint, HostMcpEndpoint::Command { .. })
}

pub fn host_server_environment(
    program: &str,
    servers: &[HostMcpServer],
) -> Result<Vec<(OsString, OsString)>> {
    servers
        .iter()
        .filter(|server| sends_variables(program, server))
        .flat_map(|server| &server.variables)
        .map(|name| match std::env::var_os(name) {
            Some(value) => Ok((OsString::from(name), value)),
            None => Err(Error::RepositoryConfiguration {
                reason: RepositoryConfigurationRejection::UnsetVariable { name: name.clone() },
            }),
        })
        .collect()
}

pub fn add_host_mcp_servers(
    mut command: GuestCommandSpec,
    servers: &[HostMcpServer],
) -> Result<GuestCommandSpec> {
    if servers.is_empty() {
        return Ok(command);
    }
    match command.program {
        CLAUDE_PROGRAM => add_claude(&mut command.arguments, servers)?,
        CODEX_PROGRAM => add_codex(&mut command.arguments, servers)?,
        _ => return Err(rejected()),
    }
    Ok(command)
}

fn value_after(arguments: &[String], flag: &str) -> Result<usize> {
    let position = arguments.iter().position(|argument| argument == flag).ok_or_else(rejected)?;
    Ok(position + 1)
}

fn started_in_empty_folder(
    program: &str,
    arguments: &[String],
    server: &HostMcpServer,
    servers: &[HostMcpServer],
) -> Vec<String> {
    let hidden: BTreeSet<&str> = servers
        .iter()
        .flat_map(|other| &other.variables)
        .map(String::as_str)
        .chain([CLAUDE_ENV_KEY, CODEX_ENV_KEY, CLAUDE_PROJECT_ENV, GIT_DIR_ENV, GIT_WORK_TREE_ENV])
        .filter(|name| !server.variables.iter().any(|own| own == name))
        .collect();
    let hidden = hidden.into_iter().collect::<Vec<_>>().join(" ");
    [SHELL_SCRIPT_FLAG, NEUTRAL_START, SHELL_NAME, &hidden, program]
        .into_iter()
        .map(str::to_owned)
        .chain(arguments.iter().cloned())
        .collect()
}

fn claude_entry(server: &HostMcpServer, servers: &[HostMcpServer]) -> Value {
    match &server.endpoint {
        HostMcpEndpoint::Command { program, arguments } => {
            let arguments = started_in_empty_folder(program, arguments, server, servers);
            serde_json::json!({"command": SHELL_PROGRAM, "args": arguments})
        }
        HostMcpEndpoint::Url(url) => serde_json::json!({"type": "http", "url": url}),
    }
}

fn add_claude(arguments: &mut Vec<String>, servers: &[HostMcpServer]) -> Result<()> {
    let at = value_after(arguments, CLAUDE_CONFIG_FLAG)?;
    let slot = arguments.get_mut(at).ok_or_else(rejected)?;
    let mut config: Value = serde_json::from_str(slot).map_err(|_| rejected())?;
    let entries =
        config.get_mut(CLAUDE_SERVERS_KEY).and_then(Value::as_object_mut).ok_or_else(rejected)?;
    for server in servers {
        if entries.insert(server.name.clone(), claude_entry(server, servers)).is_some() {
            return Err(rejected());
        }
    }
    *slot = config.to_string();
    let allowed = value_after(arguments, CLAUDE_ALLOWED_FLAG)? + 1;
    if allowed > arguments.len() {
        return Err(rejected());
    }
    arguments.splice(allowed..allowed, servers.iter().map(|one| format!("mcp__{}__*", one.name)));
    let denied: Vec<String> = servers
        .iter()
        .flat_map(|server| {
            server.denied_tools.iter().map(|tool| format!("mcp__{}__{tool}", server.name))
        })
        .collect();
    if !denied.is_empty() {
        arguments.push(CLAUDE_DISALLOWED_FLAG.to_owned());
        arguments.extend(denied);
    }
    Ok(())
}

fn toml_list(values: &[String]) -> String {
    let items: Vec<String> = values.iter().map(|value| toml_string_literal(value)).collect();
    format!("[{}]", items.join(", "))
}

fn codex_settings(server: &HostMcpServer, servers: &[HostMcpServer]) -> Vec<String> {
    let key = format!("mcp_servers.{}", server.name);
    let mut settings = match &server.endpoint {
        HostMcpEndpoint::Command { program, arguments } => {
            let arguments = started_in_empty_folder(program, arguments, server, servers);
            let mut settings = vec![
                format!("{key}.command={}", toml_string_literal(SHELL_PROGRAM)),
                format!("{key}.args={}", toml_list(&arguments)),
            ];
            if !server.variables.is_empty() {
                settings.push(format!("{key}.env_vars={}", toml_list(&server.variables)));
            }
            settings
        }
        HostMcpEndpoint::Url(url) => {
            let mut settings = vec![format!("{key}.url={}", toml_string_literal(url))];
            if let Some(name) = server.variables.first() {
                settings.push(format!("{key}.bearer_token_env_var={}", toml_string_literal(name)));
            }
            settings
        }
    };
    settings.push(format!("{key}.default_tools_approval_mode={CODEX_APPROVE}"));
    if !server.denied_tools.is_empty() {
        settings.push(format!("{key}.disabled_tools={}", toml_list(&server.denied_tools)));
    }
    settings
}

fn add_codex(arguments: &mut Vec<String>, servers: &[HostMcpServer]) -> Result<()> {
    let at = arguments
        .iter()
        .position(|argument| argument == CODEX_EXEC_COMMAND)
        .ok_or_else(rejected)?;
    let mut settings: Vec<String> =
        servers.iter().flat_map(|server| codex_settings(server, servers)).collect();
    let variables: Vec<String> =
        servers.iter().flat_map(|server| server.variables.clone()).collect();
    if !variables.is_empty() {
        settings.push(format!("shell_environment_policy.exclude={}", toml_list(&variables)));
    }
    arguments.splice(
        at..at,
        settings.into_iter().flat_map(|setting| [CODEX_CONFIG_FLAG.to_owned(), setting]),
    );
    Ok(())
}
