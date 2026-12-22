use crate::common;

use common::{assert_success, commit_file, gv_in_isolated, isolated_data_dir, json_in_isolated};
use gitvane_cli::target::Local;
use gitvane_core::conflict_host::{HostServices, RunHost, start};
use shared_errors::Error;
use std::sync::Arc;
use workspace_runtime::code_index::CodeIndexService;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::ReadServices;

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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn code_search_is_answered_by_the_running_app() {
    let fixture = common::repository();
    commit_file(&fixture, "graph.rs", "fn load_commit_graph() {}\n");
    let data_dir = isolated_data_dir(&fixture.path);
    let store = Arc::new(store::open_app_sql_store(&data_dir).unwrap());
    let path = fixture.path.clone();
    let local = Local::open(path.clone(), path.clone(), path, false, false, None).unwrap();
    let app_index = Arc::new(CodeIndexService::new(fixture.temp.path().join("app-index")));
    let host = start(
        &tokio::runtime::Handle::current(),
        &data_dir,
        None,
        HostServices {
            store,
            runs: RunHost {
                running: Box::new(|| None),
                start: Box::new(|| Err(Error::RepositoryNotInSession { path: None })),
            },
            scope: local.scope(),
            scheduler: GitScheduler::new(Default::default()).unwrap(),
            reads: ReadServices { code_index: Some(app_index), ..Default::default() },
        },
    )
    .unwrap();
    let (exit, reply) = json_in_isolated(&fixture.path, ["code", "search", "commit graph"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"]["data"]["hits"][0]["path"], "graph.rs");
    assert!(!data_dir.join(store::CODE_INDEX_FILE_NAME).exists());
    drop(host);
}
