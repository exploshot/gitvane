use shared_types::{
    DependencyIdentity, DependencyPolicy, DependencyPolicyDraft, DependencyWaiverDraft,
    EXTEND_DAYS, MAX_POLICY_HORIZON_DAYS, PolicyKind, PolicyScope, WAIVER_MAX_DAYS,
};

use super::day_label;
use super::dependency_explore::ExploreView;
use super::dependency_facets::PolicyExpiry;
use gitvane_core::dependency_policy::SeverityBand;

use crate::atoms::BadgeTone;
use crate::copy;

pub const POLICY_DURATIONS: [i64; 4] = [7, 14, 30, 90];
const POLICY_DEFAULT_DAYS: i64 = 14;
pub const POLICY_MIN_DAYS: i64 = 1;
pub const POLICY_DAYS_STEP: i64 = 1;
pub const POLICY_KINDS: [PolicyKind; 3] = [PolicyKind::Defer, PolicyKind::Skip, PolicyKind::Stay];
pub const POLICY_SCOPES: [PolicyScope; 2] = [PolicyScope::Repository, PolicyScope::Manifest];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyField {
    Reason,
    WaiverReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyDraft {
    pub kind: PolicyKind,
    pub scope: PolicyScope,
    pub days: i64,
    pub reason: String,
    pub waiver_reason: String,
    pub accepted: bool,
}

pub struct PolicyTarget<'a> {
    pub identity: &'a DependencyIdentity,
    pub manifest: &'a str,
    pub current: &'a str,
    pub latest: &'a str,
    pub advisories: &'a [AdvisoryCardView],
}

impl PolicyDraft {
    pub fn open(kind: PolicyKind) -> Self {
        Self {
            kind,
            scope: PolicyScope::Repository,
            days: POLICY_DEFAULT_DAYS,
            reason: String::new(),
            waiver_reason: String::new(),
            accepted: false,
        }
    }

    pub fn set_days(&mut self, days: i64) {
        self.days = days.clamp(POLICY_MIN_DAYS, MAX_POLICY_HORIZON_DAYS);
    }

    pub fn text(&self, field: PolicyField) -> &str {
        match field {
            PolicyField::Reason => &self.reason,
            PolicyField::WaiverReason => &self.waiver_reason,
        }
    }

    pub fn write(&mut self, field: PolicyField, text: String) {
        match field {
            PolicyField::Reason => self.reason = text,
            PolicyField::WaiverReason => self.waiver_reason = text,
        }
    }

    fn expires(&self, advisories: bool) -> bool {
        self.kind == PolicyKind::Defer || advisories
    }

    pub fn missing(&self, advisories: bool) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if self.reason.trim().is_empty() {
            missing.push(copy::DEPENDENCY_POLICY_MISSING_REASON);
        }
        if advisories {
            if self.days > WAIVER_MAX_DAYS {
                missing.push(copy::DEPENDENCY_POLICY_MISSING_EXPIRY_CAP);
            }
            if self.waiver_reason.trim().is_empty() {
                missing.push(copy::DEPENDENCY_POLICY_MISSING_WAIVER_REASON);
            }
            if !self.accepted {
                missing.push(copy::DEPENDENCY_POLICY_MISSING_ACK);
            }
        }
        missing
    }

    pub fn build(
        &self,
        target: &PolicyTarget<'_>,
        today: i64,
        set_by: &str,
    ) -> DependencyPolicyDraft {
        let advisories = !target.advisories.is_empty();
        let manifest = (self.scope == PolicyScope::Manifest).then(|| target.manifest.to_owned());
        let version = match self.kind {
            PolicyKind::Stay => target.current,
            _ => target.latest,
        };
        DependencyPolicyDraft {
            kind: self.kind,
            ecosystem: target.identity.ecosystem,
            package: target.identity.name.clone(),
            manifest,
            version: version.to_owned(),
            until_day: self.expires(advisories).then(|| today + self.days),
            reason: self.reason.trim().to_owned(),
            scope: self.scope,
            set_by: set_by.to_owned(),
            next_version: None,
            waiver: advisories.then(|| DependencyWaiverDraft {
                reason: self.waiver_reason.trim().to_owned(),
                advisories: target.advisories.iter().map(|card| card.id.clone()).collect(),
                acknowledged: self.accepted,
            }),
        }
    }

    pub fn view(
        &self,
        advisories: &[AdvisoryCardView],
        kinds: Vec<(PolicyKind, String)>,
        stay_enabled: bool,
        today: i64,
    ) -> PolicyFormView {
        let has_advisories = !advisories.is_empty();
        let missing = self.missing(has_advisories);
        PolicyFormView {
            draft: self.clone(),
            shows_days: self.expires(has_advisories),
            until: day_label(today + self.days)
                .map(|date| copy::dependency_policy_until(&date, self.days)),
            advisories: advisories.iter().map(|card| card.id.clone()).collect(),
            kinds,
            stay_enabled,
            max_days: if has_advisories { WAIVER_MAX_DAYS } else { MAX_POLICY_HORIZON_DAYS },
            ready: missing.is_empty(),
            hint: copy::dependency_policy_hint(&missing),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyFormView {
    pub draft: PolicyDraft,
    pub shows_days: bool,
    pub until: Option<String>,
    pub advisories: Vec<String>,
    pub kinds: Vec<(PolicyKind, String)>,
    pub stay_enabled: bool,
    pub max_days: i64,
    pub ready: bool,
    pub hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyCardView {
    pub index: usize,
    pub kind: PolicyKind,
    pub headline: String,
    pub reason: String,
    pub meta: String,
    pub expiry: PolicyExpiry,
    pub extendable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRowView {
    pub tag: &'static str,
    pub version: String,
    pub age_days: Option<i64>,
    pub requirement: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineEntryView {
    pub version: String,
    pub released: Option<String>,
    pub age_days: Option<i64>,
    pub tags: Vec<(String, BadgeTone)>,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvisoryCardView {
    pub id: String,
    pub band: Option<SeverityBand>,
    pub summary: String,
    pub fixed_in: Vec<String>,
    pub link: Option<AdvisoryLink>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvisoryLink {
    pub address: String,
    pub host: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogLineView {
    pub text: String,
    pub security: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageFactsView {
    pub manifests: Vec<String>,
    pub hidden_manifests: usize,
    pub versions: Vec<VersionRowView>,
    pub advisories: Vec<AdvisoryCardView>,
    pub why: Vec<String>,
    pub cards: Vec<PolicyCardView>,
    pub timeline: Vec<TimelineEntryView>,
    pub changelog: Vec<ChangelogLineView>,
    pub actions: Vec<(PolicyKind, String)>,
    pub stay_enabled: bool,
    pub form: Option<PolicyFormView>,
    pub explore: ExploreView,
}

pub fn policy_card(
    index: usize,
    policy: &DependencyPolicy,
    cap: Option<i64>,
    today: i64,
) -> PolicyCardView {
    let scope = match (&policy.scope, &policy.manifest) {
        (PolicyScope::Manifest, Some(manifest)) => manifest.clone(),
        _ => copy::DEPENDENCY_POLICY_SCOPE_REPOSITORY.to_owned(),
    };
    let headline = match &policy.advisory {
        Some(advisory) => copy::dependency_policy_waiver_headline(advisory),
        None => copy::dependency_policy_label(&policy.package, &policy.version),
    };
    PolicyCardView {
        index,
        kind: policy.kind,
        headline,
        reason: policy.reason.clone(),
        meta: copy::dependency_policy_meta(&policy.set_by, &scope),
        expiry: PolicyExpiry::of(policy.until_day, today),
        extendable: policy.until_day.is_some_and(|until| {
            cap.is_none_or(|cap| until.max(today).saturating_add(EXTEND_DAYS) <= cap)
        }),
    }
}
