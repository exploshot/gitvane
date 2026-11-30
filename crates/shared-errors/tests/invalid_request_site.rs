use shared_errors::{AgentRunError, Error, InvalidRequestSite};
use std::collections::HashSet;

const EXPECTED_SITES: usize = 60;

#[test]
fn every_invalid_request_site_has_a_distinct_nonempty_name() {
    assert_eq!(InvalidRequestSite::ALL.len(), EXPECTED_SITES);
    let names: HashSet<&str> = InvalidRequestSite::ALL.iter().map(|site| site.name()).collect();
    assert_eq!(names.len(), EXPECTED_SITES);
    assert!(names.iter().all(|name| !name.is_empty()));
    assert!(InvalidRequestSite::ALL.iter().all(|site| site.to_string() == site.name()));
}

#[test]
fn invalid_agent_run_error_names_its_site_in_the_message() {
    let rendered: Vec<(InvalidRequestSite, String)> = InvalidRequestSite::ALL
        .iter()
        .map(|site| (*site, Error::invalid_agent_run(*site).to_string()))
        .collect();
    assert_eq!(rendered.len(), EXPECTED_SITES);
    for (site, message) in rendered {
        assert!(message.contains(site.name()), "{message}");
    }
}

#[test]
fn invalid_agent_run_keeps_the_site_in_the_typed_reason() {
    let error = Error::invalid_agent_run(InvalidRequestSite::PoolPackageInvalid);
    assert!(matches!(
        error,
        Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::PoolPackageInvalid }
        }
    ));
    assert_eq!(error.code(), "agent_run_invalid_request");
}
