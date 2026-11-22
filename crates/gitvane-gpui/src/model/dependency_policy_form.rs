use shared_types::{
    DependencyIdentity, DependencyPolicy, DependencyPolicyDraft, DependencyWaiverDraft, PolicyKind,
    PolicyScope, WAIVER_MAX_DAYS,
};

use super::day_label;
use super::dependency_facets::PolicyExpiry;
use crate::copy;

pub const POLICY_DURATIONS: [i64; 4] = [7, 14, 30, 90];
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
    pub field: PolicyField,
}

pub struct PolicyTarget<'a> {
    pub identity: &'a DependencyIdentity,
    pub manifest: &'a str,
    pub latest: &'a str,
    pub advisories: &'a [String],
}

impl PolicyDraft {
    pub fn open(kind: PolicyKind) -> Self {
        Self {
            kind,
            scope: PolicyScope::Repository,
            days: POLICY_DURATIONS[0],
            reason: String::new(),
            waiver_reason: String::new(),
            accepted: false,
            field: PolicyField::Reason,
        }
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

    pub fn next_field(&mut self, advisories: bool) {
        self.field = match (self.field, advisories) {
            (PolicyField::Reason, true) => PolicyField::WaiverReason,
            _ => PolicyField::Reason,
        };
    }

    fn waiver_started(&self, advisories: bool) -> bool {
        advisories && (self.accepted || !self.waiver_reason.trim().is_empty())
    }

    fn expires(&self, advisories: bool) -> bool {
        self.kind == PolicyKind::Defer || advisories
    }

    pub fn ready(&self, advisories: bool) -> bool {
        let waiver_ready = !self.waiver_started(advisories)
            || (self.accepted
                && !self.waiver_reason.trim().is_empty()
                && self.days <= WAIVER_MAX_DAYS);
        !self.reason.trim().is_empty() && waiver_ready
    }

    pub fn build(
        &self,
        target: &PolicyTarget<'_>,
        today: i64,
        set_by: &str,
    ) -> DependencyPolicyDraft {
        let advisories = !target.advisories.is_empty();
        let manifest = (self.scope == PolicyScope::Manifest).then(|| target.manifest.to_owned());
        DependencyPolicyDraft {
            kind: self.kind,
            ecosystem: target.identity.ecosystem,
            package: target.identity.name.clone(),
            manifest,
            version: target.latest.to_owned(),
            until_day: self.expires(advisories).then(|| today + self.days),
            reason: self.reason.trim().to_owned(),
            scope: self.scope,
            set_by: set_by.to_owned(),
            next_version: None,
            waiver: self.waiver_started(advisories).then(|| DependencyWaiverDraft {
                reason: self.waiver_reason.trim().to_owned(),
                advisories: target.advisories.to_vec(),
                acknowledged: self.accepted,
            }),
        }
    }

    pub fn view(&self, advisories: &[String], today: i64) -> PolicyFormView {
        let has_advisories = !advisories.is_empty();
        let shows_days = self.expires(has_advisories);
        PolicyFormView {
            kind: self.kind,
            scope: self.scope,
            days: self.days,
            reason: self.reason.clone(),
            waiver_reason: self.waiver_reason.clone(),
            accepted: self.accepted,
            field: self.field,
            until: shows_days.then(|| until_label(today, self.days)),
            advisories: advisories.to_vec(),
            ready: self.ready(has_advisories),
        }
    }
}

fn until_label(today: i64, days: i64) -> String {
    day_label(today + days).map_or_else(
        || copy::dependency_policy_days_left(days),
        |date| copy::dependency_policy_until(&date, days),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyFormView {
    pub kind: PolicyKind,
    pub scope: PolicyScope,
    pub days: i64,
    pub reason: String,
    pub waiver_reason: String,
    pub accepted: bool,
    pub field: PolicyField,
    pub until: Option<String>,
    pub advisories: Vec<String>,
    pub ready: bool,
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
    pub version: String,
    pub tags: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageFactsView {
    pub versions: Vec<VersionRowView>,
    pub advisories: Vec<String>,
    pub why: Vec<String>,
    pub cards: Vec<PolicyCardView>,
    pub can_set: bool,
    pub form: Option<PolicyFormView>,
}

pub fn policy_card(index: usize, policy: &DependencyPolicy, today: i64) -> PolicyCardView {
    let expiry = match policy.until_day {
        None => PolicyExpiry::Never,
        Some(until) if until > today => PolicyExpiry::DaysLeft(until - today),
        Some(_) => PolicyExpiry::Expired,
    };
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
        expiry,
        extendable: policy.until_day.is_some(),
    }
}
