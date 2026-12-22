use crate::common;

use common::{assert_success, commit_file, gv_in_isolated, json_in_isolated};

#[test]
fn code_search_indexes_on_first_use_and_names_a_missing_match() {
    let fixture = common::repository();
    commit_file(&fixture, "graph.rs", "fn load_commit_graph() -> usize {\n    1\n}\n");
    let (exit, reply) = json_in_isolated(&fixture.path, ["code", "search", "commit graph"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "code.search", "code.search");
    let data = &reply["result"]["data"];
    assert_eq!(data["complete"], true);
    assert_eq!(data["hits"].as_array().unwrap().len(), 1);
    let hit = &data["hits"][0];
    assert_eq!(hit["path"], "graph.rs");
    assert_eq!(hit["firstLine"], 1);
    assert_eq!(hit["lastLine"], 3);
    assert!(hit["score"].as_f64().unwrap() > 0.0);

    let missing = gv_in_isolated(&fixture.path, ["code", "search", "absentword"]);
    assert_eq!(missing.status.code(), Some(0));
    assert_eq!(String::from_utf8(missing.stdout).unwrap(), "no matching code\n");
}
