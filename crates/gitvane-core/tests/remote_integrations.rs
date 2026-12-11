use std::collections::BTreeSet;

use gitvane_core::remote_integrations::{RemoteIntegrationStatus, remote_integrations};
use shared_types::RemoteEntry;
use shared_types::provider::{ProviderAccount, ProviderDeployment, ProviderKind};

const GITHUB_ORIGIN: &str = "https://github.com";
const SELF_MANAGED_ORIGIN: &str = "https://git.example.org";
const GITHUB_LOGIN: &str = "octo";
const SELF_MANAGED_LOGIN: &str = "ada";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Category {
    Ssh,
    Scp,
    PortMismatch,
    SelfManaged,
    UppercaseHost,
    Malformed,
}

const CATEGORIES: [Category; 6] = [
    Category::Ssh,
    Category::Scp,
    Category::PortMismatch,
    Category::SelfManaged,
    Category::UppercaseHost,
    Category::Malformed,
];

struct Case {
    category: Category,
    url: &'static str,
    expected: RemoteIntegrationStatus,
}

fn account(kind: ProviderKind, login: &str, origin: &str) -> ProviderAccount {
    ProviderAccount {
        connection_id: format!("{login}-connection"),
        kind,
        deployment: ProviderDeployment::Cloud,
        account_id: format!("{login}-id"),
        login: login.to_owned(),
        api_origin: origin.to_owned(),
        web_origin: origin.to_owned(),
        server_version: None,
    }
}

fn accounts() -> Vec<ProviderAccount> {
    vec![
        account(ProviderKind::GitHub, GITHUB_LOGIN, GITHUB_ORIGIN),
        account(ProviderKind::GitLab, SELF_MANAGED_LOGIN, SELF_MANAGED_ORIGIN),
    ]
}

fn connected(kind: ProviderKind, login: &str) -> RemoteIntegrationStatus {
    RemoteIntegrationStatus::Connected { kind, logins: vec![login.to_owned()] }
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            category: Category::Ssh,
            url: "ssh://git@github.com/acme/repo.git",
            expected: connected(ProviderKind::GitHub, GITHUB_LOGIN),
        },
        Case {
            category: Category::Scp,
            url: "git@github.com:acme/repo.git",
            expected: connected(ProviderKind::GitHub, GITHUB_LOGIN),
        },
        Case {
            category: Category::PortMismatch,
            url: "https://github.com:8443/acme/repo.git",
            expected: RemoteIntegrationStatus::NotConnected(ProviderKind::GitHub),
        },
        Case {
            category: Category::SelfManaged,
            url: "https://git.example.org/acme/repo.git",
            expected: connected(ProviderKind::GitLab, SELF_MANAGED_LOGIN),
        },
        Case {
            category: Category::UppercaseHost,
            url: "git@GitHub.COM:acme/repo.git",
            expected: connected(ProviderKind::GitHub, GITHUB_LOGIN),
        },
        Case {
            category: Category::Malformed,
            url: "not a url",
            expected: RemoteIntegrationStatus::Unknown,
        },
    ]
}

fn remote(url: &str) -> RemoteEntry {
    RemoteEntry { name: "origin".to_owned(), sanitized_url: url.to_owned() }
}

#[test]
fn every_remote_form_resolves_to_its_expected_status() {
    let accounts = accounts();
    let cases = cases();
    let mut checked = 0;
    for case in &cases {
        let integrations = remote_integrations(&[remote(case.url)], Some(&accounts)).unwrap();
        assert_eq!(integrations.len(), 1, "{:?}", case.category);
        assert_eq!(integrations[0].status, case.expected, "{:?}: {}", case.category, case.url);
        checked += 1;
    }
    assert_eq!(checked, cases.len());
    let covered: BTreeSet<Category> = cases.iter().map(|case| case.category).collect();
    assert_eq!(covered.len(), CATEGORIES.len());
}

#[test]
fn without_accounts_a_known_host_is_unchecked_and_an_unknown_host_stays_unknown() {
    let cases = cases();
    let statuses: Vec<RemoteIntegrationStatus> = cases
        .iter()
        .map(|case| remote_integrations(&[remote(case.url)], None).unwrap().remove(0).status)
        .collect();
    assert_eq!(statuses.len(), cases.len());
    assert_eq!(statuses[0], RemoteIntegrationStatus::Unchecked(ProviderKind::GitHub));
    assert_eq!(statuses[3], RemoteIntegrationStatus::Unknown);
    assert_eq!(statuses[5], RemoteIntegrationStatus::Unknown);
}
