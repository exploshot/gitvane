use serde::{Deserialize, Serialize};

use crate::Ecosystem;

pub const WAIVER_MAX_DAYS: i64 = 30;
pub const EXTEND_DAYS: i64 = 7;
pub const COOLDOWN_MAX_DAYS: u32 = 90;
pub const COOLDOWN_DEFAULT_DAYS: u32 = 3;
pub const MAX_POLICY_REASON_BYTES: usize = 1_024;
pub const MAX_POLICY_FIELD_BYTES: usize = 512;
pub const MAX_POLICY_HORIZON_DAYS: i64 = 3_650;
pub const MAX_POLICIES_PER_REPOSITORY: usize = 1_024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicyKind {
    Defer,
    Skip,
    Stay,
    Waiver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicyScope {
    Repository,
    Manifest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyPolicy {
    pub head_kind: PolicyKind,
    pub kind: PolicyKind,
    pub ecosystem: Ecosystem,
    pub package: String,
    pub manifest: Option<String>,
    pub version: String,
    pub until_day: Option<i64>,
    pub reason: String,
    pub scope: PolicyScope,
    pub set_by: String,
    pub set_at_day: i64,
    pub next_version: Option<String>,
    pub advisory: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyGroup {
    pub kind: PolicyKind,
    pub ecosystem: Ecosystem,
    pub package: String,
    pub manifest: Option<String>,
    pub version: Option<String>,
}

pub fn waiver_cap<'a>(members: impl IntoIterator<Item = &'a DependencyPolicy>) -> Option<i64> {
    members
        .into_iter()
        .filter(|policy| policy.kind == PolicyKind::Waiver)
        .map(|policy| policy.set_at_day.saturating_add(WAIVER_MAX_DAYS))
        .min()
}

impl DependencyPolicy {
    pub fn in_group(&self, group: &PolicyGroup) -> bool {
        self.head_kind == group.kind
            && self.ecosystem == group.ecosystem
            && self.package == group.package
            && self.manifest == group.manifest
            && group.version.as_ref().is_none_or(|version| *version == self.version)
    }

    pub fn group(&self) -> PolicyGroup {
        PolicyGroup {
            kind: self.head_kind,
            ecosystem: self.ecosystem,
            package: self.package.clone(),
            manifest: self.manifest.clone(),
            version: (self.head_kind == PolicyKind::Waiver).then(|| self.version.clone()),
        }
    }
}

impl DependencyPolicyDraft {
    pub fn group(&self) -> PolicyGroup {
        PolicyGroup {
            kind: self.kind,
            ecosystem: self.ecosystem,
            package: self.package.clone(),
            manifest: self.manifest.clone(),
            version: (self.kind == PolicyKind::Waiver).then(|| self.version.clone()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyCooldown {
    pub global_days: u32,
    pub npm_days: Option<u32>,
    pub crates_io_days: Option<u32>,
    pub security_bypass: bool,
}

impl Default for DependencyCooldown {
    fn default() -> Self {
        Self {
            global_days: COOLDOWN_DEFAULT_DAYS,
            npm_days: None,
            crates_io_days: None,
            security_bypass: true,
        }
    }
}

impl DependencyCooldown {
    pub fn days_for(&self, ecosystem: Ecosystem) -> u32 {
        let override_days = match ecosystem {
            Ecosystem::Npm => self.npm_days,
            Ecosystem::CratesIo => self.crates_io_days,
            Ecosystem::NuGet
            | Ecosystem::PyPi
            | Ecosystem::Go
            | Ecosystem::Maven
            | Ecosystem::Conan
            | Ecosystem::Vcpkg
            | Ecosystem::Other => None,
        };
        match override_days {
            Some(days) => days,
            None => self.global_days,
        }
    }

    pub fn largest_days(&self) -> u32 {
        [self.npm_days, self.crates_io_days].into_iter().flatten().fold(self.global_days, u32::max)
    }

    pub fn is_valid(&self) -> bool {
        self.largest_days() <= COOLDOWN_MAX_DAYS
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyPolicyState {
    pub policies: Vec<DependencyPolicy>,
    pub cooldown: DependencyCooldown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyWaiverDraft {
    pub reason: String,
    pub advisories: Vec<String>,
    pub acknowledged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyPolicyDraft {
    pub kind: PolicyKind,
    pub ecosystem: Ecosystem,
    pub package: String,
    pub manifest: Option<String>,
    pub version: String,
    pub until_day: Option<i64>,
    pub reason: String,
    pub scope: PolicyScope,
    pub set_by: String,
    pub next_version: Option<String>,
    pub waiver: Option<DependencyWaiverDraft>,
}
