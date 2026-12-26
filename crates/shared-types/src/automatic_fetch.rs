use serde::{Deserialize, Serialize};

pub const UNATTENDED_ENVIRONMENT: [(&str, &str); 4] = [
    ("GIT_ASKPASS", ""),
    ("SSH_ASKPASS", ""),
    ("SSH_ASKPASS_REQUIRE", "never"),
    ("GCM_INTERACTIVE", "never"),
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FetchScope {
    Off,
    #[default]
    Active,
    All,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FetchInterval {
    #[serde(rename = "5")]
    Five,
    #[default]
    #[serde(rename = "15")]
    Fifteen,
    #[serde(rename = "60")]
    Sixty,
}

impl FetchInterval {
    pub const fn seconds(self) -> i64 {
        match self {
            Self::Five => 300,
            Self::Fifteen => 900,
            Self::Sixty => 3_600,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutomaticFetchChoice {
    ByHand,
    Allowed { digest: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomaticFetchStatus {
    pub fetched_at: Option<i64>,
    pub remotes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AutomaticFetchSettings {
    pub scope: FetchScope,
    pub interval: FetchInterval,
    pub prune: bool,
}
