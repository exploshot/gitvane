use agent_mcp::broker::{ReadCheckpoint, ToolBroker, ToolReadSource, dispatch_tool_call};
use agent_mcp::retrieval::{MAX_RETRIEVAL_ENTRIES, RETRIEVAL_REVISION};
use serde_json::json;
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::AgentRunId;
use shared_types::agent_tooling::{
    GitVaneTool, RetrievalTrust, RunToolGrant, ToolCallInput, ToolDecision, ToolResult,
};
use std::path::Path;
use std::time::Duration;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const DIGEST: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const FENCE: u64 = 7;
const DEADLINE: Duration = Duration::from_secs(5);
const REPOSITORY_IDENTITY: &str = "fixture-repository";
const FLOODED_LINES: usize = 600;

struct RepositorySource {
    path: String,
}

impl ToolReadSource for RepositorySource {
    async fn authorize(&self, _grant: &RunToolGrant, _tool: GitVaneTool) -> Result<ToolDecision> {
        Ok(ToolDecision::Allowed)
    }

    async fn repository_identity(&self, _grant: &RunToolGrant) -> Result<String> {
        Ok(REPOSITORY_IDENTITY.to_owned())
    }

    async fn read(
        &self,
        _grant: &RunToolGrant,
        operation: ReadOperation,
        _checkpoint: ReadCheckpoint,
    ) -> Result<ReadResult> {
        match operation {
            ReadOperation::ListTree { revision, path, recursive } => Ok(ReadResult::ListTree(
                git_engine::list_tree(&self.path, &revision, path.as_deref(), recursive)?,
            )),
            ReadOperation::GrepTree { pattern, revision, pathspecs } => {
                Ok(ReadResult::GrepTree(git_engine::grep_tree(
                    &self.path,
                    &pattern,
                    revision.as_deref(),
                    &pathspecs,
                    &|| Ok(()),
                )?))
            }
            ReadOperation::ReadObject { object, content } => {
                Ok(ReadResult::ReadObject(git_engine::read_object(&self.path, &object, content)?))
            }
            _ => Err(Error::AgentTooling { reason: AgentToolingRejection::Denied }),
        }
    }
}

fn fixture(files: &[(&str, String)]) -> (tempfile::TempDir, RepositorySource) {
    let directory = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(directory.path()).unwrap();
    for (name, content) in files {
        let target = directory.path().join(name);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, content).unwrap();
    }
    let mut index = repository.index().unwrap();
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let path = directory.path().to_str().unwrap().to_owned();
    assert!(Path::new(&path).exists());
    (directory, RepositorySource { path })
}

fn grant(tools: Vec<GitVaneTool>) -> RunToolGrant {
    RunToolGrant::new(AgentRunId::from_bytes([5; 16]), FENCE, DIGEST.to_owned(), tools, i64::MAX)
        .unwrap()
}

fn input(name: &str, arguments: serde_json::Value) -> ToolCallInput {
    serde_json::from_value(json!({"name": name, "arguments": arguments})).unwrap()
}

fn retrieval_grant() -> RunToolGrant {
    grant(vec![GitVaneTool::CodeGrep, GitVaneTool::CodeTree, GitVaneTool::BlobRead])
}

#[tokio::test]
async fn code_grep_returns_untrusted_hits_for_the_committed_tree() {
    let (_directory, source) = fixture(&[
        ("src/a.txt", "needle one\nplain\nneedle two\n".to_owned()),
        ("src/b.txt", "needle three\n".to_owned()),
        ("docs/c.txt", "nothing here\n".to_owned()),
    ]);
    let broker = ToolBroker::new(source, DEADLINE).unwrap();
    let output = dispatch_tool_call(
        &broker,
        &retrieval_grant(),
        input("code_grep", json!({"pattern": "needle", "path": null})),
    )
    .await
    .unwrap();
    let expected_hits = 3;
    let ToolResult::CodeGrep { excerpts, truncated } = output.content() else {
        panic!("not a code_grep result");
    };
    assert!(expected_hits >= 1);
    assert_eq!(excerpts.len(), expected_hits);
    assert!(!truncated);
    assert!(excerpts.iter().all(|excerpt| excerpt.trust == RetrievalTrust::Untrusted));
    assert!(excerpts.iter().all(|excerpt| excerpt.repository.as_str() == REPOSITORY_IDENTITY));
    assert!(excerpts.iter().any(|excerpt| excerpt.path.as_str() == "src/b.txt"));
}

#[tokio::test]
async fn oversized_code_grep_is_truncated_with_the_flag_set() {
    let flooded: String = (0..FLOODED_LINES).map(|index| format!("needle {index}\n")).collect();
    let (_directory, source) = fixture(&[("flood.txt", flooded)]);
    let broker = ToolBroker::new(source, DEADLINE).unwrap();
    let output = dispatch_tool_call(
        &broker,
        &retrieval_grant(),
        input("code_grep", json!({"pattern": "needle", "path": null})),
    )
    .await
    .unwrap();
    let ToolResult::CodeGrep { excerpts, truncated } = output.content() else {
        panic!("not a code_grep result");
    };
    assert!(!excerpts.is_empty());
    assert!(excerpts.len() <= MAX_RETRIEVAL_ENTRIES);
    assert!(excerpts.len() < FLOODED_LINES);
    assert!(truncated);
}

#[tokio::test]
async fn code_tree_and_blob_read_return_the_committed_blob() {
    let (_directory, source) = fixture(&[("src/a.txt", "first\nsecond\nthird\n".to_owned())]);
    let broker = ToolBroker::new(source, DEADLINE).unwrap();
    let tree =
        dispatch_tool_call(&broker, &retrieval_grant(), input("code_tree", json!({"path": null})))
            .await
            .unwrap();
    let ToolResult::CodeTree { entries, truncated } = tree.content() else {
        panic!("not a code_tree result");
    };
    assert_eq!(entries.len(), 1);
    assert!(!truncated);
    let blob = dispatch_tool_call(
        &broker,
        &retrieval_grant(),
        input(
            "blob_read",
            json!({
                "blobOid": entries[0].blob_oid.as_str(),
                "path": entries[0].path.as_str(),
                "lineRange": {"start": 2, "end": 3},
            }),
        ),
    )
    .await
    .unwrap();
    let ToolResult::BlobRead { excerpt } = blob.content() else {
        panic!("not a blob_read result");
    };
    assert_eq!(excerpt.text.as_str(), "second\nthird\n");
    assert_eq!(excerpt.line_range.start(), 2);
    assert_eq!(excerpt.trust, RetrievalTrust::Untrusted);
    assert!(!excerpt.truncated);
    assert_eq!(RETRIEVAL_REVISION, "HEAD");
}

#[tokio::test]
async fn grant_without_retrieval_scope_is_refused() {
    let (_directory, source) = fixture(&[("a.txt", "needle\n".to_owned())]);
    let broker = ToolBroker::new(source, DEADLINE).unwrap();
    let result = dispatch_tool_call(
        &broker,
        &grant(vec![GitVaneTool::RepositoryStatus]),
        input("code_grep", json!({"pattern": "needle", "path": null})),
    )
    .await;
    assert!(matches!(result, Err(Error::AgentTooling { reason: AgentToolingRejection::Denied })));
}

#[test]
fn retrieval_cannot_coexist_with_team_document_edge() {
    let result = RunToolGrant::new(
        AgentRunId::from_bytes([5; 16]),
        FENCE,
        DIGEST.to_owned(),
        vec![GitVaneTool::CodeGrep, GitVaneTool::TeamDocumentEdge],
        i64::MAX,
    );
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::RetrievalWithDocumentEdge })
    ));
}
