use std::net::SocketAddr;

use shared_types::agent_runtime::AgentRunId;
use shared_types::companion::{
    COMPANION_PROTOCOL, CompanionCapability, CompanionPullRequest, CompanionReply,
    CompanionRequest, CompanionReviewSummary, CompanionRewrite, MAX_DEVICE_ADDRESSES,
    MAX_PAIRING_ADDRESSES, bounded_host_addresses, pairing_addresses, valid_relay_scheme,
};
use shared_types::text_safety::revealed;

fn addresses(list: &[&str]) -> Vec<SocketAddr> {
    list.iter().map(|address| address.parse().unwrap()).collect()
}

#[test]
fn hidden_characters_are_shown_and_emoji_stay_whole() {
    let shown = |text: &str| revealed(text, 200, |_| false).0;
    let emoji = "\u{2764}\u{fe0f} \u{1f469}\u{200d}\u{1f4bb} \u{1f3f3}\u{fe0f}\u{200d}\u{1f308} 1\u{fe0f}\u{20e3}";
    assert_eq!(shown(emoji), emoji);
    assert_eq!(shown("a\u{fe0f}b\u{34f}c"), "a\\u{fe0f}b\\u{34f}c");
    assert_eq!(shown("x\u{200d}y 1\u{fe0f}"), "x\\u{200d}y 1\\u{fe0f}");
    assert_eq!(shown("\u{2764}\u{fe0f}\u{fe0f}"), "\u{2764}\u{fe0f}\\u{fe0f}");
}

#[test]
fn only_addresses_of_use_are_sent_and_the_most_useful_come_first() {
    let found = addresses(&[
        "127.0.0.1:1",
        "169.254.10.2:1",
        "0.0.0.0:1",
        "[::]:1",
        "[::1]:1",
        "[fe80::1]:1",
        "[::ffff:127.0.0.1]:1",
        "203.0.113.7:1",
        "[fd00::7]:1",
        "192.168.1.117:1",
        "100.101.102.103:1",
        "[fd7a:115c:a1e0::5]:1",
        "100.128.0.1:1",
    ]);
    let ordered = addresses(&[
        "100.101.102.103:1",
        "[fd7a:115c:a1e0::5]:1",
        "192.168.1.117:1",
        "[fd00::7]:1",
        "203.0.113.7:1",
        "100.128.0.1:1",
    ]);
    assert_eq!(bounded_host_addresses(found.clone()), ordered);
    let code = addresses(&[
        "100.101.102.103:1",
        "[fd7a:115c:a1e0::5]:1",
        "192.168.1.117:1",
        "203.0.113.7:1",
    ]);
    assert_eq!(pairing_addresses(found), code);

    let crowded = addresses(&[
        "100.64.0.1:1",
        "100.64.0.2:1",
        "100.64.0.3:1",
        "100.64.0.4:1",
        "192.168.1.2:1",
        "[::ffff:192.168.1.2]:1",
        "203.0.113.7:1",
    ]);
    let one_of_each =
        addresses(&["100.64.0.1:1", "100.64.0.2:1", "192.168.1.2:1", "203.0.113.7:1"]);
    assert_eq!(pairing_addresses(crowded), one_of_each);
    assert_eq!(one_of_each.len(), MAX_PAIRING_ADDRESSES);

    let many = (1..=20).map(|host| SocketAddr::from(([10, 0, 0, host], 1))).collect();
    assert_eq!(bounded_host_addresses(many).len(), MAX_DEVICE_ADDRESSES);
}

#[test]
fn a_device_answer_and_request_with_an_unknown_right_are_still_read() {
    let device = r#"{"type":"device","device":{"host":"Desk",
        "capabilities":["cancelRuns","flyKites"],"relay":null,"addresses":[]}}"#;
    let CompanionReply::Device { device } = serde_json::from_str(device).unwrap() else {
        panic!("not a device answer");
    };
    assert_eq!(Vec::from_iter(device.capabilities), [CompanionCapability::CancelRuns]);

    let asked = |json: &str| match serde_json::from_str(json).unwrap() {
        CompanionRequest::Device { knows, .. } => Vec::from_iter(knows),
        _ => panic!("not a device request"),
    };
    assert_eq!(asked(r#"{"type":"device"}"#), []);
    let newer = r#"{"type":"device","knows":["writeReviews","flyKites"]}"#;
    assert_eq!(asked(newer), [CompanionCapability::WriteReviews]);
}

#[test]
fn overwriting_the_remote_needs_a_right_of_its_own() {
    let own = CompanionCapability::OverwriteRemote;
    assert_eq!(CompanionRewrite::LeasePush.capability(), own);
    assert_eq!(CompanionRewrite::Restack.capability(), CompanionCapability::RewriteRepository);
    assert!(CompanionCapability::ALL.contains(&own));
    assert!(!CompanionCapability::UNANNOUNCED.contains(&own));
}

#[test]
fn a_newer_computers_names_are_left_out_and_nothing_else_fails() {
    let paired = r#"{"type":"paired","host":"Desk","capabilities":["cancelRuns","flyKites"]}"#;
    let CompanionReply::Paired { capabilities, .. } = serde_json::from_str(paired).unwrap() else {
        panic!("not a pairing answer");
    };
    assert_eq!(Vec::from_iter(capabilities), [CompanionCapability::CancelRuns]);

    let id = AgentRunId::generate().unwrap();
    let run = |state: &str| {
        format!(
            r#"{{"id":"{id}","title":null,"kind":"author","state":"{state}","revision":1,
                "createdAtMs":1,"updatedAtMs":2}}"#
        )
    };
    let listed = format!(r#"{{"type":"runs","runs":[{},{}]}}"#, run("running"), run("dreaming"));
    let CompanionReply::Runs { runs } = serde_json::from_str(&listed).unwrap() else {
        panic!("not a run list");
    };
    assert_eq!((runs.runs.len(), runs.unknown), (1, 1));
    let broken = listed.replace("\"revision\":1", "\"revision\":\"one\"");
    assert!(serde_json::from_str::<CompanionReply>(&broken).is_err());
}

#[test]
fn a_summary_without_a_description_is_still_read() {
    let older = r#"{"review":{"number":1,"title":"t","author":null,"state":"open",
        "decision":null,"updatedAt":null},"head":"a","fileCount":0,"files":[],
        "commentCount":0,"comments":[]}"#;
    let summary: CompanionReviewSummary = serde_json::from_str(older).unwrap();
    assert_eq!(summary.description, None);
    assert!(!summary.files_loading);
}

#[test]
fn a_pull_request_without_its_text_is_still_read() {
    let older = r#"{"head":"a","state":"open","draft":false,"sourceBranch":"topic",
        "targetBranch":"main","autoMerge":false,"mayManage":true,"mayMerge":false,
        "canRerun":false,"checksGreen":true,"checkCount":0,"checks":[],"reviewers":[],
        "labels":[],"mergeMethods":[],"mergeBlocker":null}"#;
    let pull_request: CompanionPullRequest = serde_json::from_str(older).unwrap();
    assert_eq!(pull_request.text, None);
}

#[test]
fn only_a_plain_https_relay_is_taken() {
    assert!(valid_relay_scheme("https://relay.example./"));
    for relay in [
        "http://relay.example",
        "https://user@relay.example",
        "https://relay.example/path",
        "https://relay.example/?query",
        "https://relay.example/#fragment",
    ] {
        assert!(!valid_relay_scheme(relay), "{relay}");
    }
}

#[test]
fn a_side_without_a_version_is_read_as_the_oldest_and_refused_nothing() {
    let asked = serde_json::from_str(r#"{"type":"device"}"#).unwrap();
    assert!(matches!(asked, CompanionRequest::Device { protocol: 0, .. }));
    let answer = r#"{"type":"device","device":{"host":"Desk",
        "capabilities":[],"relay":null,"addresses":[]}}"#;
    let CompanionReply::Device { device } = serde_json::from_str(answer).unwrap() else {
        panic!("not a device answer");
    };
    assert_eq!(device.protocol, 0);
    let mut newer = device;
    newer.protocol = COMPANION_PROTOCOL;
    let sent = serde_json::to_value(CompanionReply::Device { device: newer }).unwrap();
    assert_eq!(sent["device"]["protocol"], COMPANION_PROTOCOL);
}
