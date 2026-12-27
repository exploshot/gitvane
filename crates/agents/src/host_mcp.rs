use std::ffi::OsString;

use serde_json::{Map, Value};
use shared_errors::{AgentToolingRejection, Error, RepositoryConfigurationRejection, Result};

use crate::GuestCommandSpec;
use crate::cli_driver::{CLAUDE_PROGRAM, CODEX_PROGRAM, toml_string_literal};

const CLAUDE_CONFIG_FLAG: &str = "--mcp-config";
const CLAUDE_ALLOWED_FLAG: &str = "--allowedTools";
const CLAUDE_DISALLOWED_FLAG: &str = "--disallowedTools";
const CLAUDE_SERVERS_KEY: &str = "mcpServers";
const CODEX_EXEC_COMMAND: &str = "exec";
const CODEX_CONFIG_FLAG: &str = "-c";
const CODEX_APPROVE: &str = "\"approve\"";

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

pub fn host_server_environment(servers: &[HostMcpServer]) -> Result<Vec<(OsString, OsString)>> {
    servers
        .iter()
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

fn claude_entry(server: &HostMcpServer) -> Value {
    match &server.endpoint {
        HostMcpEndpoint::Command { program, arguments } => {
            let environment: Map<String, Value> = server
                .variables
                .iter()
                .map(|name| (name.clone(), Value::String(format!("${{{name}}}"))))
                .collect();
            serde_json::json!({"command": program, "args": arguments, "env": environment})
        }
        HostMcpEndpoint::Url(url) => {
            let headers: Map<String, Value> = server
                .variables
                .first()
                .map(|name| {
                    ("Authorization".to_owned(), Value::String(format!("Bearer ${{{name}}}")))
                })
                .into_iter()
                .collect();
            serde_json::json!({"type": "http", "url": url, "headers": headers})
        }
    }
}

fn add_claude(arguments: &mut Vec<String>, servers: &[HostMcpServer]) -> Result<()> {
    let at = value_after(arguments, CLAUDE_CONFIG_FLAG)?;
    let slot = arguments.get_mut(at).ok_or_else(rejected)?;
    let mut config: Value = serde_json::from_str(slot).map_err(|_| rejected())?;
    let entries =
        config.get_mut(CLAUDE_SERVERS_KEY).and_then(Value::as_object_mut).ok_or_else(rejected)?;
    for server in servers {
        if entries.insert(server.name.clone(), claude_entry(server)).is_some() {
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

fn codex_settings(server: &HostMcpServer) -> Vec<String> {
    let key = format!("mcp_servers.{}", server.name);
    let mut settings = match &server.endpoint {
        HostMcpEndpoint::Command { program, arguments } => {
            let mut settings = vec![
                format!("{key}.command={}", toml_string_literal(program)),
                format!("{key}.args={}", toml_list(arguments)),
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
    let mut settings: Vec<String> = servers.iter().flat_map(codex_settings).collect();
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
