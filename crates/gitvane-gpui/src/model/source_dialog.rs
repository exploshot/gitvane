use crate::symbols;
use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::endpoint::{RepositoryEndpoint, repository_endpoint_uri};
use shared_types::forge_repository::{ForgeKind, detect_forge};
use shared_types::remote_clone::{
    CloneCredentialMode, CloneDepthMode, CloneDestination, CloneTransport, CloneUrl,
    RemoteCloneRequest,
};
use shared_types::remote_connect::{
    REMOTE_HOME_ALIAS, RemoteDirectoryEntry, RemoteDirectoryListing, RemoteDirectoryRequest,
    RemoteEntryKind, SSH_CONFIG_PORT, SshConfigHost, USER_BYTES, ssh_label, valid_ssh_host,
};
use shared_types::remote_consent::RemoteDeploymentTarget;
use shared_types::remote_path::is_valid_ssh_absolute_path;
use shared_types::remote_protocol::ProtocolText;

use shared_types::remote_clone::CloneFailure;
use workspace_runtime::local_clone::clone_folder_is_missing;
use workspace_runtime::recent_repositories::ReconnectableRemoteRecent;

use crate::copy;

const PATH_SEPARATOR: char = '/';
const URL_PATH_SEPARATORS: [char; 2] = ['/', ':'];
const GIT_SUFFIX: &str = ".git";
const CURRENT_SEGMENT: &str = ".";
const PARENT_SEGMENT: &str = "..";
const EMPTY: &str = "";
const USER_PARAMETER: &str = "?user=";
const LABEL_PARAMETER: &str = "&label=";
const LABEL_QUERY: &str = "?label=";
const UNRESERVED: [char; 4] = ['-', '_', '.', '~'];
const FIELD_COUNT: usize = 9;
const HOME_VARIABLE: &str = "HOME";
const HOST_FIELDS: [SourceField; 1] = [SourceField::Search];
const DETAIL_FIELDS: [SourceField; 2] = [SourceField::Path, SourceField::Label];
const ROOT_PATH: &str = "/";
const HOME_PREFIX: &str = "~/";
const LABEL_MAX_CHARACTERS: usize = 256;
const CLONE_FIELDS: [SourceField; 3] =
    [SourceField::Url, SourceField::Destination, SourceField::Name];
const REMOTE_FIELDS: [SourceField; 5] = [
    SourceField::Host,
    SourceField::User,
    SourceField::Port,
    SourceField::Path,
    SourceField::Label,
];

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SourceKind {
        Clone => (copy::COMMON_CLONE_A_REPOSITORY.as_str(), copy::COMMON_CLONE.as_str()),
        Remote => (copy::REMOTE_TITLE.as_str(), copy::COMMON_CONNECT.as_str()),
    }
    title: &'static str = 0;
    submit_label: &'static str = 1;
}

impl SourceKind {
    pub fn fields(self) -> &'static [SourceField] {
        match self {
            Self::Clone => &CLONE_FIELDS,
            Self::Remote => &REMOTE_FIELDS,
        }
    }
}

const TARGET_SLUG_LOCAL: &str = "local";
const TARGET_SLUG_REMOTE: &str = "remote";

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CloneTarget {
        Local => (copy::COMMON_LOCAL.as_str(), TARGET_SLUG_LOCAL),
        Remote => (copy::COMMON_REMOTE.as_str(), TARGET_SLUG_REMOTE),
    }
    label: &'static str = 0;
    slug: &'static str = 1;
}

impl CloneTarget {
    pub const ALL: [Self; 2] = [Self::Local, Self::Remote];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteStep {
    Hosts,
    Details,
    Manual,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SourceField {
        Url => (copy::CLONE_URL.as_str(), symbols::CLONE_URL_PLACEHOLDER, "url"),
        Destination => (
            copy::CLONE_DESTINATION.as_str(),
            copy::CLONE_DESTINATION_PLACEHOLDER.as_str(),
            "destination",
        ),
        Host => (copy::COMMON_HOST.as_str(), symbols::REMOTE_HOST_PLACEHOLDER, "host"),
        User => (copy::COMMON_USER.as_str(), copy::REMOTE_USER_PLACEHOLDER.as_str(), "user"),
        Port => (copy::COMMON_PORT.as_str(), copy::REMOTE_PORT_PLACEHOLDER.as_str(), "port"),
        Path => (copy::COMMON_REPOSITORY_PATH.as_str(), copy::REMOTE_PATH_PLACEHOLDER.as_str(), "path"),
        Label => (copy::COMMON_LABEL.as_str(), copy::COMMON_REPOSITORY_NAME.as_str(), "label"),
        Search => (copy::REMOTE_SEARCH.as_str(), copy::REMOTE_SEARCH_PLACEHOLDER.as_str(), "search"),
        Name => (copy::COMMON_REPOSITORY_NAME.as_str(), copy::CLONE_NAME_PLACEHOLDER.as_str(), "name"),
    }
    label: &'static str = 0;
    placeholder: &'static str = 1;
    slug: &'static str = 2;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceDialogAction {
    Type(SourceField, String),
    Browse,
    Submit,
    Enter,
    Cancel,
    SelectHost(usize),
    EnterManual,
    BackToHosts,
    ListDirectory,
    OpenDirectory(usize),
    ParentDirectory,
    SelectTarget(CloneTarget),
    BrowseForge,
    ConnectRemote,
    SelectSession(usize),
    SelectDepth(CloneDepthMode),
}

#[derive(Debug, Clone)]
pub struct SourceForm {
    kind: SourceKind,
    step: RemoteStep,
    target: CloneTarget,
    remote_endpoints: Vec<String>,
    remote_endpoint: Option<String>,
    texts: [String; FIELD_COUNT],
    hosts: Option<Vec<SshConfigHost>>,
    listing: Option<RemoteDirectoryListing>,
    effective_user: Option<String>,
    listing_generation: u64,
    completion_parent: Option<String>,
    completing: Option<u64>,
    invalid: Option<SourceField>,
    label_touched: bool,
    name_touched: bool,
    depth: CloneDepthMode,
}

#[derive(Debug, Clone, Copy)]
struct FieldViolation {
    field: SourceField,
    message: &'static str,
}

struct RemoteDraft<'a> {
    host: &'a str,
    port: Option<u16>,
    path: &'a str,
    user: Option<&'a str>,
    label: String,
}

fn split_browsable(path: &str) -> Option<(&str, &str)> {
    if path == REMOTE_HOME_ALIAS {
        return Some((REMOTE_HOME_ALIAS, EMPTY));
    }
    if !path.starts_with(PATH_SEPARATOR) && !path.starts_with(HOME_PREFIX) {
        return None;
    }
    if let Some(trimmed) = path.strip_suffix(PATH_SEPARATOR) {
        return Some((if trimmed.is_empty() { ROOT_PATH } else { trimmed }, EMPTY));
    }
    let (parent, prefix) = path.rsplit_once(PATH_SEPARATOR)?;
    Some((if parent.is_empty() { ROOT_PATH } else { parent }, prefix))
}

fn directory_text(path: &str) -> String {
    if path == ROOT_PATH {
        ROOT_PATH.to_owned()
    } else {
        format!("{}{PATH_SEPARATOR}", path.trim_end_matches(PATH_SEPARATOR))
    }
}

fn encoded(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || UNRESERVED.contains(&char::from(byte)) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
        out
    })
}

fn last_segment(path: &str) -> Option<&str> {
    path.rsplit(URL_PATH_SEPARATORS).find(|segment| !segment.is_empty())
}

fn derived_label(path: &str) -> String {
    let trimmed = path.trim_end_matches(PATH_SEPARATOR);
    if trimmed == REMOTE_HOME_ALIAS {
        return String::new();
    }
    let mut label: String = trimmed.rsplit(PATH_SEPARATOR).take(1).map(str::trim).collect();
    if label.ends_with(GIT_SUFFIX) {
        label.truncate(label.len() - GIT_SUFFIX.len());
    }
    label.chars().take(LABEL_MAX_CHARACTERS).collect()
}

pub fn clone_directory_name(url: &str) -> Option<String> {
    let segment = last_segment(url.trim())?;
    let name = segment.trim_end_matches(GIT_SUFFIX);
    (!name.is_empty() && name != CURRENT_SEGMENT && name != PARENT_SEGMENT).then(|| name.to_owned())
}

impl SourceForm {
    pub fn new(kind: SourceKind) -> Self {
        let step = match kind {
            SourceKind::Clone => RemoteStep::Manual,
            SourceKind::Remote => RemoteStep::Hosts,
        };
        Self {
            kind,
            step,
            target: CloneTarget::Local,
            remote_endpoints: Vec::new(),
            remote_endpoint: None,
            texts: Default::default(),
            hosts: None,
            listing: None,
            effective_user: None,
            listing_generation: 0,
            completion_parent: None,
            completing: None,
            invalid: None,
            label_touched: false,
            name_touched: false,
            depth: CloneDepthMode::Full,
        }
    }

    pub fn kind(&self) -> SourceKind {
        self.kind
    }

    pub fn step(&self) -> RemoteStep {
        self.step
    }

    pub fn target(&self) -> CloneTarget {
        self.target
    }

    pub fn remote_endpoint(&self) -> Option<&str> {
        self.remote_endpoint.as_deref()
    }

    pub fn awaiting_connection(&self) -> bool {
        self.kind == SourceKind::Clone
            && self.target == CloneTarget::Remote
            && self.remote_endpoint.is_none()
    }

    pub fn depth(&self) -> CloneDepthMode {
        self.depth
    }

    pub fn select_depth(&mut self, depth: CloneDepthMode) {
        self.depth = depth;
    }

    pub fn url_hint(&self) -> String {
        let text = self.text(SourceField::Url).trim();
        if text.is_empty() {
            return copy::CLONE_URL_HINT.to_owned();
        }
        let url = match CloneUrl::try_from(text.to_owned()) {
            Ok(url) => url,
            Err(error) => return error.to_string(),
        };
        let transport = match url.transport() {
            CloneTransport::Ssh => copy::CLONE_HINT_SSH,
            CloneTransport::Https => copy::CLONE_HINT_HTTPS,
            CloneTransport::Local => return copy::CLONE_HINT_LOCAL.to_owned(),
            CloneTransport::Lore => return copy::CLONE_HINT_LORE.to_owned(),
        };
        match detect_forge(&url, &[]) {
            Ok(target) => match target.kind {
                ForgeKind::GitHub => {
                    copy::clone_hint(copy::COMMON_GITHUB.as_str(), transport.as_str())
                }
                ForgeKind::GitLab => {
                    copy::clone_hint(copy::COMMON_GITLAB.as_str(), transport.as_str())
                }
                ForgeKind::Forgejo => {
                    copy::clone_hint(copy::COMMON_FORGEJO.as_str(), transport.as_str())
                }
                ForgeKind::Unknown => transport.to_owned(),
            },
            Err(_) => copy::clone_hint_forge_unrecognised(transport),
        }
    }

    pub fn select_target(&mut self, target: CloneTarget) {
        self.target = target;
    }

    pub fn remote_endpoints(&self) -> &[String] {
        &self.remote_endpoints
    }

    pub fn set_remote_endpoints(&mut self, mut endpoints: Vec<String>, preferred: Option<&str>) {
        endpoints.sort();
        self.remote_endpoint = preferred
            .into_iter()
            .chain(self.remote_endpoint.as_deref())
            .find_map(|candidate| endpoints.iter().find(|known| known.as_str() == candidate))
            .or_else(|| endpoints.first())
            .cloned();
        self.remote_endpoints = endpoints;
    }

    pub fn select_session(&mut self, index: usize) {
        if let Some(endpoint) = self.remote_endpoints.get(index) {
            self.remote_endpoint = Some(endpoint.clone());
        }
    }

    pub fn fields(&self) -> &'static [SourceField] {
        match (self.kind, self.step) {
            (SourceKind::Remote, RemoteStep::Hosts) => &HOST_FIELDS,
            (SourceKind::Remote, RemoteStep::Details) => &DETAIL_FIELDS,
            _ => self.kind.fields(),
        }
    }

    pub fn hosts_loaded(&self) -> bool {
        self.hosts.is_some()
    }

    pub fn set_hosts(&mut self, hosts: Vec<SshConfigHost>) {
        self.hosts = Some(hosts);
    }

    pub fn visible_hosts(&self) -> Vec<&SshConfigHost> {
        let needle = self.text(SourceField::Search).trim().to_lowercase();
        self.hosts
            .iter()
            .flatten()
            .filter(|host| {
                host.alias.to_lowercase().contains(&needle)
                    || host
                        .hostname
                        .as_ref()
                        .is_some_and(|name| name.to_lowercase().contains(&needle))
            })
            .collect()
    }

    pub fn select_host(&mut self, index: usize) -> bool {
        let Some(host) = self.visible_hosts().get(index).copied().cloned() else {
            return false;
        };
        self.set_text(SourceField::Host, host.alias);
        self.set_text(SourceField::User, host.user.into_iter().collect());
        self.set_text(SourceField::Port, String::new());
        self.set_text(SourceField::Path, REMOTE_HOME_ALIAS.to_owned());
        self.enter(RemoteStep::Details);
        true
    }

    pub fn preselect(&mut self, recent: &ReconnectableRemoteRecent) {
        let descriptor = &recent.descriptor;
        let user = match &recent.user {
            Some(user) => user.clone(),
            None => String::new(),
        };
        let port = match descriptor.port {
            Some(port) => port.to_string(),
            None => String::new(),
        };
        self.set_text(SourceField::Host, descriptor.host.clone());
        self.set_text(SourceField::User, user);
        self.set_text(SourceField::Port, port);
        self.set_text(SourceField::Path, descriptor.remote_path.clone());
        self.texts[SourceField::Label as usize] = descriptor.label.clone();
        self.enter(RemoteStep::Details);
    }

    pub fn enter_manual(&mut self) {
        self.enter(RemoteStep::Manual);
    }

    pub fn back_to_hosts(&mut self) {
        self.enter(RemoteStep::Hosts);
    }

    fn enter(&mut self, step: RemoteStep) {
        self.step = step;
        self.effective_user = None;
        self.dismiss_completion();
    }

    fn dismiss_completion(&mut self) {
        self.listing = None;
        self.completion_parent = None;
        self.completing = None;
        self.listing_generation += 1;
    }

    fn host_ready(&self) -> bool {
        let user = self.text(SourceField::User).trim();
        valid_ssh_host(self.text(SourceField::Host).trim())
            && (user.is_empty() || ssh_label(user, USER_BYTES))
            && match self.text(SourceField::Port).trim() {
                EMPTY => true,
                text => text.parse::<u16>().is_ok_and(|port| port > 0),
            }
    }

    pub fn begin_completion(&mut self) -> Option<(u64, String)> {
        let parent = split_browsable(self.text(SourceField::Path))
            .filter(|_| self.host_ready())
            .map(|(parent, _)| parent.to_owned());
        let Some(parent) = parent else {
            if self.completion_parent.is_some() {
                self.dismiss_completion();
            }
            return None;
        };
        if self.completion_parent.as_deref() == Some(parent.as_str()) {
            return None;
        }
        self.listing = None;
        self.completion_parent = Some(parent.clone());
        self.listing_generation += 1;
        self.completing = Some(self.listing_generation);
        Some((self.listing_generation, parent))
    }

    pub fn open_directory(&mut self, index: usize) -> Option<String> {
        let child = self.child_path(index)?;
        let repository = self.directories().get(index)?.is_git_repository;
        if !repository {
            return Some(child);
        }
        self.set_text(SourceField::Path, child);
        self.dismiss_completion();
        None
    }

    pub fn invalid(&self, field: SourceField) -> bool {
        self.invalid == Some(field)
    }

    pub fn validated_remote_uri(&mut self) -> Result<String> {
        self.invalid = self.check_remote().err().map(|violation| violation.field);
        self.remote_uri()
    }

    pub fn listing_path(&self) -> &str {
        match self.text(SourceField::Path).trim() {
            EMPTY => REMOTE_HOME_ALIAS,
            path => path,
        }
    }

    fn ssh_login(&self) -> Result<(String, Option<String>, u16)> {
        let user = self.text(SourceField::User).trim();
        let port = match self.text(SourceField::Port).trim() {
            EMPTY => SSH_CONFIG_PORT,
            text => text
                .parse::<u16>()
                .map_err(|_| super::invalid(copy::REMOTE_PORT_INVALID.as_str()))?,
        };
        let host = self.text(SourceField::Host).trim().to_owned();
        Ok((host, (!user.is_empty()).then(|| user.to_owned()), port))
    }

    pub fn directory_request(&self, path: &str) -> Result<RemoteDirectoryRequest> {
        let (host, user, port) = self.ssh_login()?;
        RemoteDirectoryRequest::new(host, user, port, path.to_owned())
            .map_err(|error| Error::RemoteConnection { message: error.to_string() })
    }

    pub fn ssh_target(&self) -> Result<RemoteDeploymentTarget> {
        let (host, user, port) = self.ssh_login()?;
        RemoteDeploymentTarget::new(host, user, port)
            .map_err(|error| Error::RemoteConnection { message: error.to_string() })
    }

    pub fn resolved_user(&mut self, target: &RemoteDeploymentTarget, user: String) {
        let current = self.ssh_target();
        if current.is_ok_and(|current| current == *target) {
            self.effective_user = Some(user);
        }
    }

    pub fn effective_user(&self) -> Option<&str> {
        self.effective_user.as_deref()
    }

    pub fn begin_listing(&mut self) -> u64 {
        self.listing_generation += 1;
        self.listing_generation
    }

    pub fn listed(&mut self, generation: u64, listing: RemoteDirectoryListing) {
        if generation != self.listing_generation {
            return;
        }
        if self.completing != Some(generation) {
            let text = directory_text(&listing.path);
            self.completion_parent = split_browsable(&text).map(|(parent, _)| parent.to_owned());
            self.set_text(SourceField::Path, text);
        }
        self.listing = Some(listing);
    }

    pub fn directories(&self) -> Vec<&RemoteDirectoryEntry> {
        let prefix = split_browsable(self.text(SourceField::Path)).map(|(_, prefix)| prefix);
        let mut directories: Vec<&RemoteDirectoryEntry> = self
            .listing
            .iter()
            .flat_map(|listing| listing.entries.iter())
            .filter(|entry| entry.kind == RemoteEntryKind::Directory)
            .filter(|entry| prefix.is_none_or(|prefix| entry.name.starts_with(prefix)))
            .collect();
        directories.sort_by(|left, right| left.name.cmp(&right.name));
        directories
    }

    pub fn has_listing(&self) -> bool {
        self.listing.is_some()
    }

    pub fn child_path(&self, index: usize) -> Option<String> {
        let listing = self.listing.as_ref()?;
        let name = self.directories().get(index)?.name.clone();
        Some(format!("{}{PATH_SEPARATOR}{name}", listing.path.trim_end_matches(PATH_SEPARATOR)))
    }

    pub fn parent_path(&self) -> Option<String> {
        let listing = self.listing.as_ref()?;
        let (parent, _) =
            listing.path.trim_end_matches(PATH_SEPARATOR).rsplit_once(PATH_SEPARATOR)?;
        Some(if parent.is_empty() { ROOT_PATH.to_owned() } else { parent.to_owned() })
    }

    pub fn text(&self, field: SourceField) -> &str {
        &self.texts[field as usize]
    }

    pub fn set_text(&mut self, field: SourceField, text: String) {
        match field {
            SourceField::Label => self.label_touched = !text.trim().is_empty(),
            SourceField::Path if !self.label_touched => {
                self.texts[SourceField::Label as usize] = derived_label(&text);
            }
            SourceField::Name => self.name_touched = !text.trim().is_empty(),
            SourceField::Url if !self.name_touched => {
                let derived = clone_directory_name(&text);
                let name = &mut self.texts[SourceField::Name as usize];
                name.clear();
                if let Some(derived) = derived {
                    *name = derived;
                }
            }
            _ => {}
        }
        self.texts[field as usize] = text;
        if self.invalid == Some(field) {
            self.invalid = None;
        }
        if matches!(field, SourceField::Host | SourceField::User | SourceField::Port) {
            self.effective_user = None;
            if self.completion_parent.is_some() {
                self.dismiss_completion();
            }
        }
    }

    pub fn browsed(&mut self, parent: &Path) {
        self.set_text(SourceField::Destination, parent.to_string_lossy().into_owned());
    }

    pub fn creates_folder(&self) -> bool {
        self.target == CloneTarget::Local
            && clone_folder_is_missing(self.text(SourceField::Destination).trim())
    }

    pub fn clone_request(&self) -> Result<RemoteCloneRequest> {
        let name = self.text(SourceField::Name).trim();
        if name.is_empty() || name.contains(PATH_SEPARATOR) {
            return Err(super::invalid(copy::CLONE_NAME_INVALID.as_str()));
        }
        RemoteCloneRequest::new(
            CloneUrl::try_from(self.text(SourceField::Url).trim().to_owned())?,
            clone_destination(self.text(SourceField::Destination), name)?,
            CloneCredentialMode::HostCredentials,
            self.depth,
        )
    }

    fn check_remote(&self) -> std::result::Result<RemoteDraft<'_>, FieldViolation> {
        let violation = |field, message| FieldViolation { field, message };
        let host = self.text(SourceField::Host).trim();
        if !valid_ssh_host(host) {
            return Err(violation(SourceField::Host, copy::REMOTE_HOST_INVALID.as_str()));
        }
        let user = self.text(SourceField::User).trim();
        if !user.is_empty() && !ssh_label(user, USER_BYTES) {
            return Err(violation(SourceField::User, copy::REMOTE_USER_INVALID.as_str()));
        }
        let port = match self.text(SourceField::Port).trim() {
            EMPTY => None,
            text => Some(
                text.parse::<u16>()
                    .ok()
                    .filter(|port| *port > 0)
                    .ok_or(violation(SourceField::Port, copy::REMOTE_PORT_INVALID.as_str()))?,
            ),
        };
        let path = self.text(SourceField::Path).trim();
        if !is_valid_ssh_absolute_path(path) {
            return Err(violation(SourceField::Path, copy::REMOTE_PATH_INVALID.as_str()));
        }
        let typed = self.text(SourceField::Label).trim();
        let label = match typed {
            "" => derived_label(path),
            typed => typed.to_owned(),
        };
        if ProtocolText::try_from(label.clone()).is_err() {
            return Err(violation(SourceField::Label, copy::REMOTE_LABEL_INVALID.as_str()));
        }
        Ok(RemoteDraft { host, port, path, user: (!user.is_empty()).then_some(user), label })
    }

    pub fn remote_uri(&self) -> Result<String> {
        let draft = self.check_remote().map_err(|violation| super::invalid(violation.message))?;
        remote_open_uri(draft.host, draft.port, draft.path, draft.user, &draft.label)
    }
}

fn remote_open_uri(
    host: &str,
    port: Option<u16>,
    path: &str,
    user: Option<&str>,
    label: &str,
) -> Result<String> {
    let base = repository_endpoint_uri(&RepositoryEndpoint::Remote {
        host: host.to_owned(),
        port,
        path: path.to_owned(),
    })?;
    let query = match user {
        Some(user) => format!("{USER_PARAMETER}{user}{LABEL_PARAMETER}"),
        None => LABEL_QUERY.to_owned(),
    };
    Ok(format!("{base}{query}{}", encoded(&encoded(label))))
}

pub fn cloned_remote_uri(
    host: &str,
    port: Option<u16>,
    user: Option<&str>,
    destination: &CloneDestination,
) -> Result<String> {
    remote_open_uri(host, port, destination.as_str(), user, destination.final_segment())
}

pub fn clone_offers_accounts(failure: CloneFailure, transport: CloneTransport) -> bool {
    failure == CloneFailure::AuthenticationRejected
        && !matches!(transport, CloneTransport::Ssh | CloneTransport::Lore)
}

pub fn default_clone_folder(last_used: Option<&str>) -> Result<String> {
    if let Some(folder) = last_used {
        return Ok(folder.to_owned());
    }
    match std::env::var(HOME_VARIABLE) {
        Ok(home) if !home.trim().is_empty() => {
            Ok(format!("{home}{PATH_SEPARATOR}{}", copy::CLONE_DEFAULT_FOLDER))
        }
        _ => Err(super::invalid(copy::CLONE_HOME_UNAVAILABLE.as_str())),
    }
}

pub fn clone_destination(folder: &str, name: &str) -> Result<CloneDestination> {
    let folder = folder.trim().trim_end_matches(PATH_SEPARATOR);
    if folder.is_empty() {
        return Err(super::invalid(copy::CLONE_FOLDER_INVALID.as_str()));
    }
    CloneDestination::try_from(format!("{folder}{PATH_SEPARATOR}{name}"))
}

const SCHEME_SEPARATOR: &str = "://";
const SSH_SCHEME: &str = "ssh";

pub fn without_credentials(address: &str) -> String {
    let Some((scheme, rest)) = address.split_once(SCHEME_SEPARATOR) else {
        let user_and_password = address.split_once('@').is_some_and(|(user, _)| user.contains(':'));
        return if user_and_password { String::new() } else { address.to_owned() };
    };
    let location: String = rest.chars().take_while(|next| !matches!(next, '?' | '#')).collect();
    let authority: String = location.chars().take_while(|next| *next != '/').collect();
    let path = &location[authority.len()..];
    match authority.rsplit_once('@') {
        Some((user, host)) if scheme == SSH_SCHEME => {
            let user: String = user.chars().take_while(|next| *next != ':').collect();
            format!("{scheme}{SCHEME_SEPARATOR}{user}@{host}{path}")
        }
        Some((_, host)) => format!("{scheme}{SCHEME_SEPARATOR}{host}{path}"),
        None if rest.contains('@') && authority.contains(':') => String::new(),
        None => format!("{scheme}{SCHEME_SEPARATOR}{location}"),
    }
}
