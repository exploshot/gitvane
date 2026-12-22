use crate::common::{json_in, repository};
use gitvane_cli::reply::EXIT_NOT_FOUND;
const TOKEN_SOURCE_MARKER: &str = "private-token-source-marker";

fn unconfigured_remote(arguments: &[&str]) {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, arguments);
    assert_eq!(exit, i32::from(EXIT_NOT_FOUND));
    assert_eq!(reply["status"], "failure", "{reply}");
    assert_eq!(reply["class"], "not_found", "{reply}");
    let message = reply["message"].as_str().unwrap();
    assert!(!message.contains(TOKEN_SOURCE_MARKER));
    assert!(!message.contains('\n'));
}

#[test]
fn fetch_unconfigured_remote_json_excludes_the_token_environment_source() {
    unconfigured_remote(&["fetch", "--token-env", TOKEN_SOURCE_MARKER]);
}
