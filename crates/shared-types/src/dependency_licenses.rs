use serde::{Deserialize, Serialize};

use crate::DependencyIdentity;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LicenseKind {
    Permissive,
    WeakCopyleft,
    StrongCopyleft,
    NotOpenSource,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LicenseChange {
    Unchanged,
    Changed,
    Stricter,
    UnknownSide,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum LicenseConcern {
    RefusedByDenyToml,
    NotOpenSource,
    StrongerThanRepository { repository: String },
    RepositoryUnknown,
    RulesUnread,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyLicense {
    pub before: Option<String>,
    pub after: Option<String>,
    pub kind: LicenseKind,
    pub change: Option<LicenseChange>,
    pub concern: Option<LicenseConcern>,
    pub through: Vec<DependencyIdentity>,
}

impl LicenseConcern {
    pub fn does_not_fit(&self) -> bool {
        matches!(
            self,
            Self::RefusedByDenyToml | Self::NotOpenSource | Self::StrongerThanRepository { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackageLicenseConcern {
    pub identity: DependencyIdentity,
    pub version: String,
    pub concern: LicenseConcern,
}

impl DependencyLicense {
    pub fn is_noteworthy(&self) -> bool {
        self.concern.is_some()
            || self.change.is_some_and(|change| change != LicenseChange::Unchanged)
    }
}
