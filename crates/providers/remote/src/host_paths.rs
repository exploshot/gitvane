use crate::connection::transport;
use shared_errors::{Error, Result};
use shared_types::remote_catalog::RepositoryGrants;
use std::cmp::Reverse;
use std::env::VarError;
use std::io::ErrorKind;
use std::path::Path;

const REDACTED_REPOSITORY: &str = "<repository>";
const REDACTED_HOME: &str = "<home>";
const HOME_VARIABLE: &str = "HOME";
const PATH_SEPARATOR: char = '/';

pub(crate) struct HostPaths {
    roots: Vec<String>,
    home: Option<String>,
}

fn root_form(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(PATH_SEPARATOR);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn canonical_root(path: &str) -> Result<Option<String>> {
    match std::fs::canonicalize(path) {
        Ok(canonical) => canonical
            .into_os_string()
            .into_string()
            .map(|text| root_form(&text))
            .map_err(|_| transport("repository root is not valid UTF-8")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(transport("repository root canonicalisation failed")),
    }
}

fn host_home() -> Result<Option<String>> {
    match std::env::var(HOME_VARIABLE) {
        Ok(home) => Ok(root_form(&home)),
        Err(VarError::NotPresent) => Ok(None),
        Err(VarError::NotUnicode(_)) => Err(transport("host home is not valid UTF-8")),
    }
}

impl HostPaths {
    pub(crate) fn from_catalog(catalog: &RepositoryGrants) -> Result<Self> {
        let mut roots = Vec::new();
        for repository in &catalog.repositories {
            roots.extend(root_form(&repository.repository_path));
            roots.extend(canonical_root(&repository.repository_path)?);
        }
        roots.sort_by(|left, right| {
            Reverse(left.len()).cmp(&Reverse(right.len())).then(left.cmp(right))
        });
        roots.dedup();
        Ok(Self { roots, home: host_home()? })
    }

    pub(crate) fn redact(&self, text: &str) -> String {
        let mut redacted = text.to_owned();
        for root in &self.roots {
            redacted = redacted
                .replace(&format!("{root}{PATH_SEPARATOR}"), "")
                .replace(root.as_str(), REDACTED_REPOSITORY);
        }
        match &self.home {
            Some(home) => redacted.replace(home.as_str(), REDACTED_HOME),
            None => redacted,
        }
    }

    pub(crate) fn relative_worktree(&self, worktree: &str) -> Result<String> {
        let path = Path::new(worktree);
        let below_root = self
            .roots
            .iter()
            .find_map(|root| path.strip_prefix(root).ok())
            .filter(|relative| !relative.as_os_str().is_empty());
        below_root
            .or_else(|| path.file_name().map(Path::new))
            .ok_or_else(|| transport("occupied worktree path has no final component"))?
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::RemoteTransport {
                reason: "occupied worktree path is not valid UTF-8",
            })
    }
}
