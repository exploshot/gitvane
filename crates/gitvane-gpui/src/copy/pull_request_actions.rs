use super::{
    REPO_SETTINGS_PROVIDER_FORGEJO, REPO_SETTINGS_PROVIDER_GITHUB, REPO_SETTINGS_PROVIDER_GITLAB,
};

use shared_errors::PullRequestStartRejection;
use shared_types::provider::ProviderKind;

pub fn pr_action_subject(reference: &str, title: &str) -> String {
    format!("{reference} {title}")
}

pub fn provider_label(kind: ProviderKind) -> ::texts::Text {
    match kind {
        ProviderKind::GitHub => REPO_SETTINGS_PROVIDER_GITHUB,
        ProviderKind::GitLab => REPO_SETTINGS_PROVIDER_GITLAB,
        ProviderKind::Forgejo => REPO_SETTINGS_PROVIDER_FORGEJO,
    }
}

pub fn pr_merge_options_failed(kind: Option<ProviderKind>) -> &'static str {
    match kind {
        Some(ProviderKind::GitHub) => super::PR_MERGEGATE_OPTIONS_FAILED_GITHUB,
        Some(ProviderKind::GitLab) => super::PR_MERGEGATE_OPTIONS_FAILED_GITLAB,
        Some(ProviderKind::Forgejo) => super::PR_MERGEGATE_OPTIONS_FAILED_FORGEJO,
        None => super::PR_MERGEGATE_OPTIONS_FAILED,
    }
    .as_str()
}

pub fn pr_merge_unavailable(kind: Option<ProviderKind>) -> &'static str {
    match kind {
        Some(ProviderKind::GitHub) => super::PR_MERGEGATE_UNVERIFIED_GITHUB,
        Some(ProviderKind::GitLab) => super::PR_MERGEGATE_UNVERIFIED_GITLAB,
        Some(ProviderKind::Forgejo) => super::PR_MERGEGATE_UNVERIFIED_FORGEJO,
        None => super::PR_MERGEGATE_UNVERIFIED,
    }
    .as_str()
}

pub fn pr_merge_blocked(kind: Option<ProviderKind>) -> &'static str {
    match kind {
        Some(ProviderKind::GitHub) => super::PR_MERGEGATE_BLOCKED_GITHUB,
        Some(ProviderKind::GitLab) => super::PR_MERGEGATE_BLOCKED_GITLAB,
        Some(ProviderKind::Forgejo) => super::PR_MERGEGATE_BLOCKED_FORGEJO,
        None => super::PR_MERGEGATE_BLOCKED,
    }
    .as_str()
}

pub fn pr_start_refusal(reason: PullRequestStartRejection) -> String {
    match reason {
        PullRequestStartRejection::DisconnectedAccount => {
            super::PR_START_REFUSED_ACCOUNT.to_owned()
        }
        PullRequestStartRejection::RemoteNotLinked => super::PR_START_REFUSED_REMOTE.to_owned(),
        PullRequestStartRejection::UnsupportedHost => super::PR_START_REFUSED_HOST.to_owned(),
        PullRequestStartRejection::RemoteAmbiguous
        | PullRequestStartRejection::MissingDefaultBranch
        | PullRequestStartRejection::DefaultBranch
        | PullRequestStartRejection::StaleRemoteBranch => texts::errors::shown_reason(reason),
    }
}
