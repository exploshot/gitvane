use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::endpoint::{RepositoryEndpoint, repository_endpoint_uri};
use shared_types::remote_clone::{
    CloneCredentialMode, CloneDepthMode, CloneDestination, CloneUrl, RemoteCloneRequest,
};

use super::form_focus::FieldFocus;
use crate::copy;

const PATH_SEPARATOR: char = '/';
const URL_PATH_SEPARATORS: [char; 2] = ['/', ':'];
const GIT_SUFFIX: &str = ".git";
const CURRENT_SEGMENT: &str = ".";
const PARENT_SEGMENT: &str = "..";
const HOST_MAX_BYTES: usize = 253;
const HOST_EXTRA_CHARACTERS: [char; 3] = ['.', '_', '-'];
const HOST_FORBIDDEN_START: char = '-';
const USER_PARAMETER: &str = "?user=";
const LABEL_PARAMETER: &str = "&label=";
const PERCENT_PREFIX: char = '%';
const UNRESERVED: [char; 4] = ['-', '_', '.', '~'];
const FIELD_COUNT: usize = 7;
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
            Self::Clone => copy::CLONE_START,
            Self::Remote => copy::REMOTE_CONNECT,
        }
    }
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
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceDialogAction {
    Focus(SourceField),
    Browse,
    Submit,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct SourceForm {
    kind: SourceKind,
    focus: FieldFocus<SourceField>,
    texts: [String; FIELD_COUNT],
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

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= HOST_MAX_BYTES
        && !host.starts_with(HOST_FORBIDDEN_START)
        && host.chars().all(|c| c.is_ascii_alphanumeric() || HOST_EXTRA_CHARACTERS.contains(&c))
}

fn last_segment(path: &str) -> Option<&str> {
    path.rsplit(URL_PATH_SEPARATORS).find(|segment| !segment.is_empty())
}

pub fn clone_directory_name(url: &str) -> Option<String> {
    let segment = last_segment(url.trim())?;
    let name = segment.strip_suffix(GIT_SUFFIX).unwrap_or(segment);
    (!name.is_empty() && name != CURRENT_SEGMENT && name != PARENT_SEGMENT).then(|| name.to_owned())
}

impl SourceForm {
    pub fn new(kind: SourceKind) -> Self {
        let mut focus = FieldFocus::default();
        focus.set(kind.fields().first().copied());
        Self { kind, focus, texts: Default::default() }
    }

    pub fn kind(&self) -> SourceKind {
        self.kind
    }

    pub fn focused(&self) -> Option<SourceField> {
        self.focus.current()
    }

    pub fn focus(&mut self, field: SourceField) {
        self.focus.set(Some(field));
    }

    pub fn focus_next(&mut self) {
        self.focus.advance(self.kind.fields());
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
        if !valid_host(host) {
            return Err(validation(copy::REMOTE_HOST_INVALID));
        }
        let path = self.text(SourceField::Path).trim();
        if !path.starts_with(PATH_SEPARATOR) {
            return Err(validation(copy::REMOTE_PATH_INVALID));
        }
        let port = match self.text(SourceField::Port).trim() {
            "" => None,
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
        let base = repository_endpoint_uri(&RepositoryEndpoint::Remote {
            host: host.to_owned(),
            port,
            path: path.to_owned(),
        })?;
        let user = encoded(self.text(SourceField::User).trim());
        Ok(format!("{base}{USER_PARAMETER}{user}{LABEL_PARAMETER}{}", encoded(&encoded(label))))
    }
}
