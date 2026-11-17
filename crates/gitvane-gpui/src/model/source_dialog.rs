use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::endpoint::{RepositoryEndpoint, repository_endpoint_uri};
use shared_types::remote_clone::{
    CloneCredentialMode, CloneDepthMode, CloneDestination, CloneUrl, RemoteCloneRequest,
};
use shared_types::remote_connect::{
    REMOTE_HOME_ALIAS, RemoteDirectoryEntry, RemoteDirectoryListing, RemoteDirectoryRequest,
    RemoteEntryKind, SSH_CONFIG_PORT, SshConfigHost, USER_BYTES, ssh_label, valid_ssh_host,
};
use shared_types::remote_path::is_valid_ssh_absolute_path;

use super::form_focus::FieldFocus;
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
const PERCENT_PREFIX: char = '%';
const UNRESERVED: [char; 4] = ['-', '_', '.', '~'];
const FIELD_COUNT: usize = 8;
const HOST_FIELDS: [SourceField; 1] = [SourceField::Search];
const DETAIL_FIELDS: [SourceField; 2] = [SourceField::Path, SourceField::Label];
const ROOT_PATH: &str = "/";
const CLONE_FIELDS: [SourceField; 2] = [SourceField::Url, SourceField::Destination];
const REMOTE_FIELDS: [SourceField; 5] = [
    SourceField::Host,
    SourceField::User,
    SourceField::Port,
    SourceField::Path,
    SourceField::Label,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Clone,
    Remote,
}

impl SourceKind {
    pub fn fields(self) -> &'static [SourceField] {
        match self {
            Self::Clone => &CLONE_FIELDS,
            Self::Remote => &REMOTE_FIELDS,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Clone => copy::CLONE_TITLE,
            Self::Remote => copy::REMOTE_TITLE,
        }
    }

    pub fn submit_label(self) -> &'static str {
        match self {
            Self::Clone => copy::SOURCE_CLONE,
            Self::Remote => copy::REMOTE_CONNECT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneTarget {
    Local,
    Remote,
}

impl CloneTarget {
    pub const ALL: [Self; 2] = [Self::Local, Self::Remote];

    pub fn label(self) -> &'static str {
        match self {
            Self::Local => copy::CLONE_TARGET_LOCAL,
            Self::Remote => copy::CLONE_TARGET_REMOTE,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteStep {
    Hosts,
    Details,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceField {
    Url,
    Destination,
    Host,
    User,
    Port,
    Path,
    Label,
    Search,
}

impl SourceField {
    pub fn label(self) -> &'static str {
        match self {
            Self::Url => copy::CLONE_URL,
            Self::Destination => copy::CLONE_DESTINATION,
            Self::Host => copy::REMOTE_HOST,
            Self::User => copy::REMOTE_USER,
            Self::Port => copy::REMOTE_PORT,
            Self::Path => copy::REMOTE_PATH,
            Self::Label => copy::REMOTE_LABEL,
            Self::Search => copy::REMOTE_SEARCH,
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Url => copy::CLONE_URL_PLACEHOLDER,
            Self::Destination => copy::CLONE_DESTINATION_PLACEHOLDER,
            Self::Host => copy::REMOTE_HOST_PLACEHOLDER,
            Self::User => copy::REMOTE_USER_PLACEHOLDER,
            Self::Port => copy::REMOTE_PORT_PLACEHOLDER,
            Self::Path => copy::REMOTE_PATH_PLACEHOLDER,
            Self::Label => copy::REMOTE_LABEL_PLACEHOLDER,
            Self::Search => copy::REMOTE_SEARCH_PLACEHOLDER,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Url => "url",
            Self::Destination => "destination",
            Self::Host => "host",
            Self::User => "user",
            Self::Port => "port",
            Self::Path => "path",
            Self::Label => "label",
            Self::Search => "search",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceDialogAction {
    Focus(SourceField),
    Browse,
    Submit,
    Cancel,
    SelectHost(usize),
    EnterManual,
    BackToHosts,
    ListDirectory,
    OpenDirectory(usize),
    ParentDirectory,
    SelectTarget(CloneTarget),
    ConnectRemote,
}

#[derive(Debug, Clone)]
pub struct SourceForm {
    kind: SourceKind,
    step: RemoteStep,
    target: CloneTarget,
    remote_endpoint: Option<String>,
    focus: FieldFocus<SourceField>,
    texts: [String; FIELD_COUNT],
    hosts: Option<Vec<SshConfigHost>>,
    listing: Option<RemoteDirectoryListing>,
    listing_generation: u64,
}

fn validation(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn encoded(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || UNRESERVED.contains(&char::from(byte)) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("{PERCENT_PREFIX}{byte:02X}"));
        }
        out
    })
}

fn last_segment(path: &str) -> Option<&str> {
    path.rsplit(URL_PATH_SEPARATORS).find(|segment| !segment.is_empty())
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
        let mut form = Self {
            kind,
            step,
            target: CloneTarget::Local,
            remote_endpoint: None,
            focus: FieldFocus::default(),
            texts: Default::default(),
            hosts: None,
            listing: None,
            listing_generation: 0,
        };
        form.focus.set(form.fields().first().copied());
        form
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

    pub fn select_target(&mut self, target: CloneTarget) {
        self.target = target;
    }

    pub fn set_remote_endpoint(&mut self, endpoint: Option<String>) {
        self.remote_endpoint = endpoint;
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
        let Some(alias) = self.visible_hosts().get(index).map(|host| host.alias.clone()) else {
            return false;
        };
        self.set_text(SourceField::Host, alias);
        self.set_text(SourceField::User, String::new());
        self.set_text(SourceField::Port, String::new());
        self.set_text(SourceField::Path, REMOTE_HOME_ALIAS.to_owned());
        self.enter(RemoteStep::Details, SourceField::Path);
        true
    }

    pub fn enter_manual(&mut self) {
        self.enter(RemoteStep::Manual, SourceField::Host);
    }

    pub fn back_to_hosts(&mut self) {
        self.enter(RemoteStep::Hosts, SourceField::Search);
    }

    fn enter(&mut self, step: RemoteStep, focus: SourceField) {
        self.step = step;
        self.listing = None;
        self.listing_generation += 1;
        self.focus.set(Some(focus));
    }

    pub fn listing_path(&self) -> &str {
        match self.text(SourceField::Path).trim() {
            EMPTY => REMOTE_HOME_ALIAS,
            path => path,
        }
    }

    pub fn directory_request(&self, path: &str) -> Result<RemoteDirectoryRequest> {
        let user = self.text(SourceField::User).trim();
        let port = match self.text(SourceField::Port).trim() {
            EMPTY => SSH_CONFIG_PORT,
            text => text.parse::<u16>().map_err(|_| validation(copy::REMOTE_PORT_INVALID))?,
        };
        RemoteDirectoryRequest::new(
            self.text(SourceField::Host).trim().to_owned(),
            (!user.is_empty()).then(|| user.to_owned()),
            port,
            path.to_owned(),
        )
        .map_err(|error| Error::RemoteConnection { message: error.to_string() })
    }

    pub fn begin_listing(&mut self) -> u64 {
        self.listing_generation += 1;
        self.listing_generation
    }

    pub fn listed(&mut self, generation: u64, listing: RemoteDirectoryListing) {
        if generation != self.listing_generation {
            return;
        }
        self.set_text(SourceField::Path, listing.path.clone());
        self.listing = Some(listing);
    }

    pub fn directories(&self) -> Vec<&RemoteDirectoryEntry> {
        self.listing
            .iter()
            .flat_map(|listing| listing.entries.iter())
            .filter(|entry| entry.kind == RemoteEntryKind::Directory)
            .collect()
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

    pub fn focused(&self) -> Option<SourceField> {
        self.focus.current()
    }

    pub fn focus(&mut self, field: SourceField) {
        self.focus.set(Some(field));
    }

    pub fn focus_next(&mut self) {
        self.focus.advance(self.fields());
    }

    pub fn text(&self, field: SourceField) -> &str {
        &self.texts[field as usize]
    }

    pub fn set_text(&mut self, field: SourceField, text: String) {
        self.texts[field as usize] = text;
    }

    pub fn browsed(&mut self, parent: &Path) {
        let name = clone_directory_name(self.text(SourceField::Url));
        let parent = parent.to_string_lossy();
        let destination = match name {
            Some(name) => {
                format!("{}{PATH_SEPARATOR}{name}", parent.trim_end_matches(PATH_SEPARATOR))
            }
            None => parent.into_owned(),
        };
        self.set_text(SourceField::Destination, destination);
    }

    pub fn clone_request(&self) -> Result<RemoteCloneRequest> {
        RemoteCloneRequest::new(
            CloneUrl::try_from(self.text(SourceField::Url).trim().to_owned())?,
            CloneDestination::try_from(self.text(SourceField::Destination).trim().to_owned())?,
            CloneCredentialMode::HostCredentials,
            CloneDepthMode::Full,
        )
    }

    pub fn remote_uri(&self) -> Result<String> {
        let host = self.text(SourceField::Host).trim();
        if !valid_ssh_host(host) {
            return Err(validation(copy::REMOTE_HOST_INVALID));
        }
        let path = self.text(SourceField::Path).trim();
        if !is_valid_ssh_absolute_path(path) {
            return Err(validation(copy::REMOTE_PATH_INVALID));
        }
        let user = self.text(SourceField::User).trim();
        if !user.is_empty() && !ssh_label(user, USER_BYTES) {
            return Err(validation(copy::REMOTE_USER_INVALID));
        }
        let port = match self.text(SourceField::Port).trim() {
            EMPTY => None,
            text => Some(
                text.parse::<u16>()
                    .ok()
                    .filter(|port| *port > 0)
                    .ok_or_else(|| validation(copy::REMOTE_PORT_INVALID))?,
            ),
        };
        let typed = self.text(SourceField::Label).trim();
        let label = match (typed, last_segment(path)) {
            ("", Some(derived)) => derived,
            (typed, _) => typed,
        };
        remote_open_uri(host, port, path, (!user.is_empty()).then_some(user), label)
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
