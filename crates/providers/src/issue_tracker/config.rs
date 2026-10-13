use reqwest::Url;
use sha2::{Digest, Sha256};
use shared_errors::Result;
use shared_types::{TrackerConnection, TrackerSource, validate_tracker_connection};

use crate::wire::invalid;

pub const MAX_PROJECT_KEY_BYTES: usize = 16;
const MAX_ISSUE_NUMBER_BYTES: usize = 10;

#[derive(Clone)]
pub struct ValidatedTrackerConnection {
    connection: TrackerConnection,
    base: Url,
}

impl ValidatedTrackerConnection {
    pub fn new(connection: &TrackerConnection) -> Result<Self> {
        let base = validate_tracker_connection(connection)?;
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
