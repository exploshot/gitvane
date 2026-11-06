use serde::{Deserialize, Serialize};

use crate::PullPolicy;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepositoryCommandOptions {
    pub fetch_remote: Option<String>,
    pub fetch_prune: bool,
    pub fetch_tags: bool,
    pub pull_policy: PullPolicy,
    pub push_remote: Option<String>,
}

impl Default for RepositoryCommandOptions {
    fn default() -> Self {
        Self {
            fetch_remote: None,
            fetch_prune: false,
            fetch_tags: true,
            pull_policy: PullPolicy::FastForwardOnly,
            push_remote: None,
        }
    }
}
