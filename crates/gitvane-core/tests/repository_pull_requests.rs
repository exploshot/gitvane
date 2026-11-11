use std::collections::HashSet;
use std::path::PathBuf;

use gitvane_core::repository_pull_requests::{
    LinkPlan, NotLinkedReason, ci_unavailable_reason, plan_link, unavailable_reason,
};
use shared_errors::Error;
use shared_types::{
    CiInsightsUnavailableReason, ForwardRepositoryLinkResolution, LinkedProviderRepository,
};

const ACCOUNT: &str = "account";
const HOST: &str = "example.test";
const FIRST_PATH: &str = "octo/widgets";
const SECOND_PATH: &str = "octo/gadgets";
const REMOTE_ID: &str = "remote";
const REPLACEMENT_REMOTE_ID: &str = "replacement";
const MISSING_PATH: &str = "/gone";
const UNRELATED_REASON: &str = "unrelated";

fn repository(full_path: &str) -> LinkedProviderRepository {
    LinkedProviderRepository {
        provider_account_id: ACCOUNT.to_owned(),
        host: HOST.to_owned(),
        full_path: full_path.to_owned(),
    }
}

#[test]
fn unlinked_resolutions_map_to_distinct_reasons() {
    let cases = [
        (ForwardRepositoryLinkResolution::Unavailable, NotLinkedReason::Unavailable),
        (
            ForwardRepositoryLinkResolution::Superseded {
                full_path: FIRST_PATH.to_owned(),
                replacement_remote_id: Some(REPLACEMENT_REMOTE_ID.to_owned()),
            },
            NotLinkedReason::Superseded,
        ),
        (
            ForwardRepositoryLinkResolution::UnrecognizedRemotes,
            NotLinkedReason::UnrecognizedRemotes,
        ),
        (ForwardRepositoryLinkResolution::UnconnectedHost, NotLinkedReason::UnconnectedHost),
        (
            ForwardRepositoryLinkResolution::Unverified {
                repository: repository(FIRST_PATH),
                linked_remote_id: None,
            },
            NotLinkedReason::UnverifiedCandidate,
        ),
    ];
    let population = cases.len();
    let mut reasons = HashSet::new();
    for (resolution, expected) in cases {
        assert_eq!(plan_link(resolution), LinkPlan::NotLinked(expected));
        reasons.insert(expected as u8);
    }
    assert!(population > 0);
    assert_eq!(reasons.len(), population);
}

#[test]
fn linked_resolutions_connect_with_their_remote_id() {
    let cases = [
        (ForwardRepositoryLinkResolution::Resolved { repository: repository(FIRST_PATH) }, None),
        (
            ForwardRepositoryLinkResolution::AlreadyLinkedElsewhere {
                repository: repository(FIRST_PATH),
            },
            None,
        ),
        (
            ForwardRepositoryLinkResolution::ProviderRepositoryAlreadyLinked {
                repository: repository(FIRST_PATH),
            },
            None,
        ),
        (
            ForwardRepositoryLinkResolution::Unverified {
                repository: repository(FIRST_PATH),
                linked_remote_id: Some(REMOTE_ID.to_owned()),
            },
            Some(REMOTE_ID.to_owned()),
        ),
    ];
    let population = cases.len();
    let mut checked = 0;
    for (resolution, linked_remote_id) in cases {
        assert_eq!(
            plan_link(resolution),
            LinkPlan::Connect { repository: repository(FIRST_PATH), linked_remote_id }
        );
        checked += 1;
    }
    assert!(population > 0);
    assert_eq!(checked, population);
}

#[test]
fn no_remote_is_local_and_ambiguous_lists_candidate_paths() {
    assert_eq!(plan_link(ForwardRepositoryLinkResolution::NoRemote), LinkPlan::Local);
    let candidates = vec![repository(FIRST_PATH), repository(SECOND_PATH)];
    let plan = plan_link(ForwardRepositoryLinkResolution::Ambiguous { candidates });
    assert_eq!(plan, LinkPlan::Ambiguous(vec![FIRST_PATH.to_owned(), SECOND_PATH.to_owned()]));
}

#[test]
fn insight_unavailability_maps_to_not_linked_and_ci_reasons() {
    let cases = [
        (
            Error::RepositoryNotFound { path: PathBuf::from(MISSING_PATH) },
            Some(NotLinkedReason::Unavailable),
            Some(CiInsightsUnavailableReason::RepositoryUnavailable),
        ),
        (
            Error::RemoteSessionUnavailable,
            Some(NotLinkedReason::RemoteSession),
            Some(CiInsightsUnavailableReason::RemoteSession),
        ),
        (
            Error::RemotePeerClosed,
            Some(NotLinkedReason::RemoteSession),
            Some(CiInsightsUnavailableReason::RemoteSession),
        ),
        (Error::Validation { reason: UNRELATED_REASON.to_owned() }, None, None),
    ];
    let population = cases.len();
    let mut checked = 0;
    for (error, not_linked, ci) in cases {
        assert_eq!(unavailable_reason(&error), not_linked);
        assert_eq!(ci_unavailable_reason(&error), ci);
        checked += 1;
    }
    assert!(population > 0);
    assert_eq!(checked, population);
}
