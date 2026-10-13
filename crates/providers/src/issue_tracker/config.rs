use reqwest::Url;
use sha2::{Digest, Sha256};
use shared_errors::Result;
use shared_types::{TrackerConnection, TrackerSource};

use crate::wire::invalid;

const MAX_BASE_BYTES: usize = 2048;
const MAX_CONNECTION_ID_BYTES: usize = 64;
const MAX_LABEL_BYTES: usize = 128;
pub const MAX_PROJECT_KEY_BYTES: usize = 16;
const MAX_ISSUE_NUMBER_BYTES: usize = 10;
const JIRA_CLOUD_HOST_SUFFIX: &str = ".atlassian.net";

#[derive(Clone)]
pub struct ValidatedTrackerConnection {
    connection: TrackerConnection,
    base: Url,
}

impl ValidatedTrackerConnection {
    pub fn new(connection: &TrackerConnection) -> Result<Self> {
        let id = &connection.connection_id;
        if id.is_empty()
            || id.len() > MAX_CONNECTION_ID_BYTES
            || !id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
            || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || connection.label.is_empty()
            || connection.label.trim() != connection.label
            || connection.label.len() > MAX_LABEL_BYTES
            || connection.label.chars().any(char::is_control)
        {
            return Err(invalid("invalid issue tracker connection identity"));
        }
        let raw = &connection.base_url;
        if raw.is_empty()
            || raw.len() > MAX_BASE_BYTES
            || raw.chars().any(|c| c.is_control() || c.is_whitespace())
            || raw.contains(['\\', '%'])
        {
            return Err(invalid("invalid issue tracker base URL"));
        }
        let mut base = Url::parse(raw).map_err(|_| invalid("invalid issue tracker base URL"))?;
        if base.scheme() != "https"
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(invalid(
                "issue tracker requires an HTTPS base without credentials or query",
            ));
        }
        let authority_end =
            raw.find("://").ok_or_else(|| invalid("invalid issue tracker base URL"))? + 3;
        let path = match raw[authority_end..].find('/') {
            Some(offset) => &raw[authority_end + offset..],
            None => "",
        };
        if path.split('/').any(|segment| matches!(segment, "." | ".."))
            || path.contains("//")
            || !path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~'))
        {
            return Err(invalid("invalid issue tracker context path"));
        }
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        if connection.source == TrackerSource::Jira
            && !base.host_str().is_some_and(|host| host.ends_with(JIRA_CLOUD_HOST_SUFFIX))
        {
            return Err(invalid("Jira Cloud requires an Atlassian site"));
        }
        let mut connection = connection.clone();
        connection.base_url = base.as_str().to_owned();
        Ok(Self { connection, base })
    }

    pub fn connection(&self) -> &TrackerConnection {
        &self.connection
    }

    pub fn issue_url(&self, issue_id: &str) -> Result<String> {
        validate_issue_id(issue_id)?;
        let path = match self.connection.source {
            TrackerSource::YouTrack => format!("issue/{issue_id}"),
            TrackerSource::Jira => format!("browse/{issue_id}"),
        };
        Ok(self.endpoint(&path)?.to_string())
    }

    pub(crate) fn endpoint(&self, suffix: &str) -> Result<Url> {
        let url = self.base.join(suffix).map_err(|_| invalid("invalid issue tracker endpoint"))?;
        if url.origin() != self.base.origin() || !within_base_path(&self.base, &url) {
            return Err(invalid("issue tracker endpoint escaped its connection"));
        }
        Ok(url)
    }

    pub(crate) fn host(&self) -> Result<String> {
        self.base.host_str().map(str::to_owned).ok_or_else(|| invalid("issue tracker host missing"))
    }

    pub fn credential_account(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(self.connection.connection_id.as_bytes());
        digest.update([0]);
        digest.update(self.base.as_str().as_bytes());
        format!("{:x}", digest.finalize())
    }
}

pub(super) fn within_base_path(base: &Url, url: &Url) -> bool {
    let base_path = base.path().trim_end_matches('/');
    url.path() == base_path
        || url.path().strip_prefix(base_path).is_some_and(|remainder| remainder.starts_with('/'))
}

pub fn validate_prefix(prefix: &str) -> Result<()> {
    if prefix.is_empty()
        || prefix.len() > MAX_PROJECT_KEY_BYTES
        || !prefix.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
        || !prefix.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(invalid("invalid issue tracker project prefix"));
    }
    Ok(())
}

pub fn validate_issue_id(issue_id: &str) -> Result<()> {
    let (prefix, number) = issue_id.split_once('-').ok_or_else(|| invalid("invalid issue key"))?;
    validate_prefix(prefix)?;
    if number.is_empty()
        || number.len() > MAX_ISSUE_NUMBER_BYTES
        || !number.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(invalid("invalid issue key"));
    }
    Ok(())
}
