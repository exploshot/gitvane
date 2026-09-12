use super::parse;
use serde_json::json;

#[test]
fn configured_agent_is_absolute_versioned_bounded_and_strict() {
    let valid = json!({"version":1,"sshAgentSocket":"/run/user/1000/gitvane-agent/socket"});
    assert_eq!(
        parse(&serde_json::to_vec(&valid).unwrap()).unwrap().ssh_agent_socket,
        std::path::Path::new("/run/user/1000/gitvane-agent/socket")
    );
    let mut checked = 0;
    for invalid in [
        json!({"version":2,"sshAgentSocket":"/socket"}),
        json!({"version":1,"sshAgentSocket":"relative/socket"}),
        json!({"version":1,"sshAgentSocket":"/socket\n"}),
        json!({"version":1,"sshAgentSocket":"/socket","token":"unsupported"}),
        json!({"version":1}),
        json!({"version":1,"sshAgentSocket":format!("/{}", "x".repeat(4096))}),
    ] {
        assert!(parse(&serde_json::to_vec(&invalid).unwrap()).is_err());
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, 6);
}
