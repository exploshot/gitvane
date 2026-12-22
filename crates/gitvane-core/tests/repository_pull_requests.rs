use gitvane_core::repository_pull_requests::{LinkPlan, plan_link};
use shared_types::{ForwardRepositoryLinkResolution, LinkedProviderRepository};

const ACCOUNT: &str = "account";
const HOST: &str = "example.test";
const FIRST_PATH: &str = "octo/widgets";
const REMOTE_ID: &str = "remote";

fn repository(full_path: &str) -> LinkedProviderRepository {
    LinkedProviderRepository {
        provider_account_id: ACCOUNT.to_owned(),
        host: HOST.to_owned(),
        full_path: full_path.to_owned(),
    }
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
