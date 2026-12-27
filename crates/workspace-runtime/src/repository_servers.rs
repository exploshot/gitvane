use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use agents::{HostMcpEndpoint, HostMcpServer, PreparedLaneLaunch};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use shared_errors::{Error, RepositoryConfigurationRejection as Rejection, Result};
use shared_types::agent_runtime::{IsolationClass, RunKind};
use shared_types::repository_configuration::{
    ConfigurationRule, MAX_MCP_ARGUMENT_BYTES, McpDecision, McpServerDefinition,
    McpServerTransport, contains_raw_secret,
};
use shared_types::text_safety::hides_in_confirmed_text;
use store::SqlStore;

use crate::repository_instructions::{SwitchState, rejected, repository_file, stored};

pub const SERVER_FILE_NAME: &str = ".mcp.json";
const SERVER_RULE_PREFIX: &str = "gitvane-mcp.";
const RESERVED_NAME_PREFIX: &str = "gitvane";
const URL_PREFIX: &str = "https://";
const VARIABLE_REFERENCE: &str = "${";
const TOOL_NAME_SEPARATOR: &str = "__";
const TOOL_NAME_SEPARATOR_PART: char = '_';
const BUILT_IN_SERVER_NAMES: [&str; 2] = ["claude", "codex"];
const SCRIPT_SUFFIXES: [&str; 14] = [
    ".cjs", ".jar", ".js", ".json", ".mjs", ".php", ".pl", ".py", ".rb", ".sh", ".toml", ".ts",
    ".yaml", ".yml",
];
const FILE_SCHEME: &str = "file:";
const GIT_FOLDER_NAME: &str = ".git";
const MAX_SERVER_NAME_BYTES: usize = 40;
const MAX_URL_BYTES: usize = 2048;
const MAX_SERVER_FILE_BYTES: usize = 64 * 1024;
const MAX_FILE_SERVERS: usize = 64;
const MAX_VARIABLES: usize = 16;
const RESERVED_VARIABLES: [&str; 4] = ["HOME", "PATH", "SHELL", "USER"];
const RESERVED_VARIABLE_PREFIXES: [&str; 8] =
    ["ANTHROPIC", "OPENAI", "CLAUDE", "CODEX", "GITVANE", "GIT_", "LD_", "DYLD_"];
const COMMAND_EXTRA_BYTES: &[u8] = b"._-+";
const FIELD_NAME: &str = "mcpServers.name";
const FIELD_COMMAND: &str = "mcpServers.command";
const FIELD_ARGUMENTS: &str = "mcpServers.args";
const FIELD_VARIABLES: &str = "mcpServers.env";
const CHECKED_EXECUTABLE: &str = "program";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerLaunch {
    pub target: String,
    pub arguments: Vec<String>,
    pub variables: Vec<String>,
}

impl ServerLaunch {
    pub fn is_address(&self) -> bool {
        self.target.starts_with(URL_PREFIX)
    }

    pub fn shown(&self) -> String {
        let words: Vec<String> =
            std::iter::once(&self.target).chain(&self.arguments).map(|word| quoted(word)).collect();
        words.join(" ")
    }
}

fn quoted(word: &str) -> String {
    let plain = !word.is_empty()
        && !word.chars().any(|one| one.is_whitespace() || matches!(one, '"' | '\'' | '\\'));
    if plain { word.to_owned() } else { format!("{word:?}") }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryServer {
    pub name: String,
    pub from_file: bool,
    pub launch: Option<ServerLaunch>,
    pub digest: Option<String>,
    pub state: SwitchState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredServer {
    launch: Option<ServerLaunch>,
    confirmed: Option<String>,
}

fn invalid(field: &'static str) -> Error {
    rejected(Rejection::InvalidIdentifier { field })
}

fn checked_name(name: &str) -> Result<()> {
    let bytes = name.as_bytes();
    let shaped = bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.len() <= MAX_SERVER_NAME_BYTES
        && bytes.iter().all(|one| one.is_ascii_alphanumeric() || matches!(one, b'_' | b'-'));
    let lower = name.to_ascii_lowercase();
    let reserved = lower.starts_with(RESERVED_NAME_PREFIX)
        || BUILT_IN_SERVER_NAMES.contains(&lower.as_str())
        || lower.contains(TOOL_NAME_SEPARATOR)
        || lower.ends_with(TOOL_NAME_SEPARATOR_PART);
    if !shaped || reserved {
        return Err(invalid(FIELD_NAME));
    }
    Ok(())
}

fn checked_variable(name: &str) -> Result<()> {
    let bytes = name.as_bytes();
    let shaped = bytes.first().is_some_and(|one| one.is_ascii_alphabetic() || *one == b'_')
        && bytes.iter().all(|one| one.is_ascii_alphanumeric() || *one == b'_');
    let reserved = RESERVED_VARIABLES.contains(&name)
        || RESERVED_VARIABLE_PREFIXES.iter().any(|prefix| name.starts_with(prefix));
    if !shaped || reserved {
        return Err(invalid(FIELD_VARIABLES));
    }
    Ok(())
}

fn checked_address(launch: &ServerLaunch) -> Result<()> {
    let host = launch.target.strip_prefix(URL_PREFIX).and_then(|rest| rest.split('/').next());
    let shaped = host.is_some_and(|host| !host.is_empty())
        && launch.target.len() <= MAX_URL_BYTES
        && launch.target.chars().all(|one| one.is_ascii_graphic());
    if !shaped || !launch.arguments.is_empty() || launch.variables.len() > 1 {
        return Err(invalid(FIELD_COMMAND));
    }
    Ok(())
}

fn hides_text(word: &str) -> bool {
    word.chars().any(|one| one.is_control() || hides_in_confirmed_text(one))
}

fn checked_command(command: &str, from_file: bool) -> Result<()> {
    let bare = !command.is_empty()
        && command
            .bytes()
            .all(|one| one.is_ascii_alphanumeric() || COMMAND_EXTRA_BYTES.contains(&one));
    let absolute =
        !from_file && command.starts_with('/') && command.split('/').all(|part| part != "..");
    if !bare && !absolute || command.len() > MAX_MCP_ARGUMENT_BYTES {
        return Err(invalid(FIELD_COMMAND));
    }
    Ok(())
}

fn checked_launch(name: &str, launch: &ServerLaunch, from_file: bool) -> Result<()> {
    checked_name(name)?;
    if hides_text(&launch.target) {
        return Err(invalid(FIELD_COMMAND));
    }
    if launch.arguments.iter().any(|argument| hides_text(argument)) {
        return Err(invalid(FIELD_ARGUMENTS));
    }
    if contains_raw_secret(&launch.target)
        || launch.arguments.iter().any(|argument| contains_raw_secret(argument))
    {
        return Err(rejected(Rejection::SecretValue { field: FIELD_ARGUMENTS }));
    }
    if std::iter::once(&launch.target)
        .chain(&launch.arguments)
        .any(|word| word.contains(VARIABLE_REFERENCE))
    {
        return Err(rejected(Rejection::VariableReference { field: FIELD_ARGUMENTS }));
    }
    if launch.is_address() {
        checked_address(launch)?;
    } else {
        checked_command(&launch.target, from_file)?;
    }
    McpServerDefinition {
        id: name.to_owned(),
        transport: McpServerTransport::GuestStdio,
        executable: CHECKED_EXECUTABLE.to_owned(),
        args: launch.arguments.clone(),
        env_refs: Vec::new(),
        workdir: None,
    }
    .validate()
    .map_err(rejected)?;
    if launch.variables.len() > MAX_VARIABLES {
        return Err(invalid(FIELD_VARIABLES));
    }
    launch.variables.iter().try_for_each(|variable| checked_variable(variable))
}

fn named_value(argument: &str) -> &str {
    match argument.split_once('=') {
        Some((flag, value)) if flag.starts_with('-') => value,
        _ => argument,
    }
}

fn is_relative_path(word: &str) -> bool {
    let dotted = word == "." || word == ".." || word.starts_with("./") || word.starts_with('~');
    let climbs = word.split('/').any(|part| part == "..");
    let attached_to_flag = word.starts_with('-') && word.contains("./");
    let plain_word = !word.starts_with('/') && !word.starts_with('@') && !word.contains("://");
    let looks_like_file =
        word.contains('/') || SCRIPT_SUFFIXES.iter().any(|suffix| word.ends_with(suffix));
    dotted
        || climbs
        || attached_to_flag
        || word.starts_with(FILE_SCHEME)
        || plain_word && !word.starts_with('-') && looks_like_file
}

fn attached_path(word: &str) -> Option<&str> {
    let at = word.starts_with('-').then(|| word.find('/'))??;
    word.get(at..)
}

fn repository_folders(common: &Path, worktree: &Path) -> Vec<PathBuf> {
    let checkout = common.parent().filter(|_| common.ends_with(GIT_FOLDER_NAME));
    let folders: Vec<&Path> =
        [Some(worktree), Some(common), checkout].into_iter().flatten().collect();
    folders
        .iter()
        .map(|folder| folder.to_path_buf())
        .chain(folders.iter().filter_map(|folder| folder.canonicalize().ok()))
        .collect()
}

fn is_inside(word: &str, folders: &[PathBuf]) -> bool {
    let path = Path::new(word);
    path.is_absolute()
        && folders.iter().any(|folder| {
            path.starts_with(folder)
                || path.canonicalize().is_ok_and(|real| real.starts_with(folder))
        })
}

pub(crate) fn checked_places(launch: &ServerLaunch, common: &Path, worktree: &Path) -> Result<()> {
    if launch.is_address() {
        return Ok(());
    }
    let folders = repository_folders(common, worktree);
    let command = std::iter::once((FIELD_COMMAND, launch.target.as_str()));
    let arguments =
        launch.arguments.iter().map(|argument| (FIELD_ARGUMENTS, named_value(argument)));
    for (field, word) in command.chain(arguments) {
        let attached = attached_path(word).is_some_and(|path| is_inside(path, &folders));
        if is_relative_path(word) || is_inside(word, &folders) || attached {
            return Err(rejected(Rejection::PathInRepository { field }));
        }
    }
    Ok(())
}

fn encoded<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| invalid(FIELD_COMMAND))
}

fn digest(name: &str, launch: &ServerLaunch) -> Result<String> {
    let text = encoded(&(name, launch))?;
    Ok(format!("{:x}", Sha256::digest(text.as_bytes())))
}

fn kept(rule: &ConfigurationRule) -> Option<(&str, StoredServer)> {
    let name = rule.id.strip_prefix(SERVER_RULE_PREFIX)?;
    let server = serde_json::from_str(&rule.value).ok()?;
    Some((name, server))
}

fn variable_of(value: &Value) -> Option<&str> {
    value.as_str()?.strip_prefix("${")?.strip_suffix('}')
}

fn file_launch(entry: &Value) -> Option<ServerLaunch> {
    let entry = entry.as_object()?;
    let kind = match entry.get("type") {
        Some(kind) => Some(kind.as_str()?),
        None => None,
    };
    let target = match (kind, entry.get("command"), entry.get("url")) {
        (None | Some("stdio"), Some(command), None) => command.as_str()?,
        (Some("http" | "streamable-http"), None, Some(url)) => url.as_str()?,
        _ => return None,
    };
    let mut arguments = Vec::new();
    let mut variables = Vec::new();
    for (key, value) in entry {
        match key.as_str() {
            "type" | "command" | "url" => {}
            "args" => {
                for argument in value.as_array()? {
                    arguments.push(argument.as_str()?.to_owned());
                }
            }
            "env" => {
                for (name, value) in value.as_object()? {
                    if value.as_str() != Some("") && variable_of(value) != Some(name.as_str()) {
                        return None;
                    }
                    variables.push(name.clone());
                }
            }
            "headers" => {
                for (header, value) in value.as_object()? {
                    let bearer = value.as_str()?.strip_prefix("Bearer ${")?.strip_suffix('}')?;
                    if header != "Authorization" || !target.starts_with(URL_PREFIX) {
                        return None;
                    }
                    variables.push(bearer.to_owned());
                }
            }
            _ => return None,
        }
    }
    Some(ServerLaunch { target: target.to_owned(), arguments, variables })
}

fn refused(name: &str) -> RepositoryServer {
    RepositoryServer {
        name: name.escape_default().take(MAX_SERVER_NAME_BYTES).collect(),
        from_file: true,
        launch: None,
        digest: None,
        state: SwitchState::Refused,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerFile {
    mcp_servers: BTreeMap<String, Value>,
}

fn file_servers(common: &Path, worktree: &Path) -> Result<Vec<RepositoryServer>> {
    let text = match repository_file(worktree, &[], SERVER_FILE_NAME, MAX_SERVER_FILE_BYTES) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(Vec::new()),
        Err(Error::RepositoryConfiguration { .. }) => return Ok(vec![refused(SERVER_FILE_NAME)]),
        Err(error) => return Err(error),
    };
    let file = match serde_json::from_str::<ServerFile>(&text) {
        Ok(file) if file.mcp_servers.len() <= MAX_FILE_SERVERS => file,
        _ => return Ok(vec![refused(SERVER_FILE_NAME)]),
    };
    file.mcp_servers
        .iter()
        .map(|(name, entry)| {
            let launch = file_launch(entry).filter(|launch| {
                checked_launch(name, launch, true).is_ok()
                    && checked_places(launch, common, worktree).is_ok()
            });
            let Some(launch) = launch else { return Ok(refused(name)) };
            Ok(RepositoryServer {
                name: name.clone(),
                from_file: true,
                digest: Some(digest(name, &launch)?),
                launch: Some(launch),
                state: SwitchState::Off,
            })
        })
        .collect()
}

fn switched(server: &mut RepositoryServer, enabled: bool, confirmed: Option<&String>) {
    if !enabled || server.state == SwitchState::Refused {
        return;
    }
    server.state = match (&server.digest, confirmed) {
        (Some(current), Some(confirmed)) if current == confirmed => SwitchState::On,
        (_, Some(_)) => SwitchState::Changed,
        (_, None) => SwitchState::Off,
    };
}

pub(crate) fn found(
    rules: &[ConfigurationRule],
    common: &Path,
    worktree: &Path,
) -> Result<Vec<RepositoryServer>> {
    let mut servers: BTreeMap<String, RepositoryServer> = file_servers(common, worktree)?
        .into_iter()
        .map(|server| (server.name.clone(), server))
        .collect();
    for rule in rules {
        let Some((name, server)) = kept(rule) else { continue };
        if let Some(launch) = server.launch {
            let usable = checked_launch(name, &launch, false).is_ok()
                && checked_places(&launch, common, worktree).is_ok();
            let mut own = RepositoryServer {
                name: name.to_owned(),
                from_file: false,
                digest: if usable { Some(digest(name, &launch)?) } else { None },
                launch: Some(launch),
                state: if usable { SwitchState::Off } else { SwitchState::Refused },
            };
            switched(&mut own, rule.enabled, server.confirmed.as_ref());
            servers.insert(name.to_owned(), own);
        } else if let Some(file) = servers.get_mut(name) {
            switched(file, rule.enabled, server.confirmed.as_ref());
        } else {
            let missing = RepositoryServer { state: SwitchState::Missing, ..refused(name) };
            servers.insert(name.to_owned(), missing);
        }
    }
    Ok(servers.into_values().collect())
}

fn position(rules: &[ConfigurationRule], name: &str) -> Option<usize> {
    let id = format!("{SERVER_RULE_PREFIX}{name}");
    rules.iter().position(|rule| rule.id == id)
}

fn own_at(rules: &[ConfigurationRule], name: &str) -> Option<usize> {
    position(rules, name)
        .filter(|at| kept(&rules[*at]).is_some_and(|(_, server)| server.launch.is_some()))
}

fn rule(name: &str, enabled: bool, server: &StoredServer) -> Result<ConfigurationRule> {
    let id = format!("{SERVER_RULE_PREFIX}{name}");
    Ok(ConfigurationRule { id, enabled, value: encoded(server)? })
}

fn forget(rules: &mut Vec<ConfigurationRule>, name: &str) {
    if let Some(at) = position(rules, name) {
        rules.remove(at);
    }
}

pub(crate) fn add(
    rules: &mut Vec<ConfigurationRule>,
    name: &str,
    launch: &ServerLaunch,
) -> Result<()> {
    checked_launch(name, launch, false)?;
    if own_at(rules, name).is_some() {
        return Err(rejected(Rejection::DuplicateEntry { field: FIELD_NAME }));
    }
    forget(rules, name);
    let server = StoredServer { launch: Some(launch.clone()), confirmed: None };
    rules.push(rule(name, false, &server)?);
    Ok(())
}

pub(crate) fn set(
    rules: &mut [ConfigurationRule],
    name: &str,
    launch: &ServerLaunch,
) -> Result<()> {
    checked_launch(name, launch, false)?;
    let at = own_at(rules, name).ok_or_else(|| invalid(FIELD_NAME))?;
    let server = StoredServer { launch: Some(launch.clone()), confirmed: None };
    rules[at] = rule(name, false, &server)?;
    Ok(())
}

pub(crate) fn remove(rules: &mut Vec<ConfigurationRule>, name: &str) -> Result<()> {
    let at = position(rules, name).ok_or_else(|| invalid(FIELD_NAME))?;
    rules.remove(at);
    Ok(())
}

pub(crate) fn switch(
    rules: &mut Vec<ConfigurationRule>,
    name: &str,
    shown_digest: Option<&String>,
) -> Result<()> {
    checked_name(name)?;
    let launch =
        position(rules, name).and_then(|at| kept(&rules[at])).and_then(|(_, server)| server.launch);
    forget(rules, name);
    let enabled = shown_digest.is_some();
    if enabled || launch.is_some() {
        let server = StoredServer { launch, confirmed: shown_digest.cloned() };
        rules.push(rule(name, enabled, &server)?);
    }
    Ok(())
}

pub fn passed_to(kind: RunKind, isolation: IsolationClass) -> bool {
    kind == RunKind::Author && isolation == IsolationClass::Host
}

pub fn switched_on(store: &SqlStore, common: &Path, worktree: &Path) -> Result<Vec<HostMcpServer>> {
    let Some(configuration) = stored(store, common)? else { return Ok(Vec::new()) };
    let any = configuration
        .rules()
        .iter()
        .any(|rule| rule.enabled && rule.id.starts_with(SERVER_RULE_PREFIX));
    if !any {
        return Ok(Vec::new());
    }
    let servers = found(configuration.rules(), common, worktree)?
        .into_iter()
        .filter(|server| server.state == SwitchState::On)
        .filter_map(|server| {
            let launch = server.launch?;
            let denied_tools = configuration
                .mcp_policy()
                .entries
                .iter()
                .filter(|entry| entry.server == server.name && entry.decision == McpDecision::Deny)
                .map(|entry| entry.tool.clone())
                .collect();
            let endpoint = if launch.is_address() {
                HostMcpEndpoint::Url(launch.target)
            } else {
                HostMcpEndpoint::Command { program: launch.target, arguments: launch.arguments }
            };
            Some(HostMcpServer {
                name: server.name,
                endpoint,
                variables: launch.variables,
                denied_tools,
            })
        })
        .collect();
    Ok(servers)
}

pub(crate) fn added(
    store: &SqlStore,
    common: &Path,
    worktree: &Path,
    launch: PreparedLaneLaunch,
) -> Result<PreparedLaneLaunch> {
    let servers = switched_on(store, common, worktree)?;
    let program = launch.command().program;
    let server_environment = agents::host_server_environment(program, &servers)?;
    let command = agents::add_host_mcp_servers(launch.command().clone(), &servers)?;
    Ok(PreparedLaneLaunch { server_environment, ..launch.with_command(command) })
}
